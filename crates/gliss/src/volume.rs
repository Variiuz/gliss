use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateGuid, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG,
    PeekMessageW, PM_NOREMOVE, PostMessageW, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows_core::{GUID, PCWSTR, Result, implement};

pub const WM_APP_VOLUME_KEY: u32 = 0x8000 + 106;
pub const WM_APP_VOLUME_EVENT: u32 = 0x8000 + 107;
const WM_HOOK_SET_ENABLED: u32 = 0x8000 + 301;

/// Per-process randomized GUID passed to CoreAudio when Gliss mutates volume so our own
/// `OnNotify` callback doesn't double-fire and external apps cannot spoof a hardcoded GUID.
fn audio_event_context() -> &'static GUID {
    static CTX: OnceLock<GUID> = OnceLock::new();
    CTX.get_or_init(|| {
        unsafe { CoCreateGuid() }.unwrap_or(GUID::from_u128(0x61a5_7c2e_94d1_4b8a_a3f7_0e2c91b48d01))
    })
}

static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static HOOK_NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static MUTE_KEY_DOWN: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeSnapshot {
    pub level: f32, // 0.0..=1.0
    pub muted: bool,
    pub changed_at: Instant,
}

impl VolumeSnapshot {
    pub fn percent(&self) -> u32 {
        (sanitize_level(self.level) * 100.0).round() as u32
    }
}

fn sanitize_level(raw: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

#[derive(Debug, Clone, Copy)]
pub struct VolumeEvent {
    pub snapshot: VolumeSnapshot,
    pub trigger_osd: bool,
}

#[derive(Debug, Clone, Copy)]
enum AudioCmd {
    StepUp,
    StepDown,
    ToggleMute,
    RebindEndpoint,
    PreviewCurrent,
    Shutdown,
}

/// Manages a dedicated minimal `WH_KEYBOARD_LL` hook thread (isolated from UI disk/GPU work so
/// keyboard input never stalls or triggers `LowLevelHooksTimeout`) plus a dedicated CoreAudio
/// MTA worker thread for instant volume stepping and external volume monitoring.
pub struct VolumeController {
    enabled: bool,
    hook_tid: Arc<AtomicU32>,
    hook_thread: Option<JoinHandle<()>>,
    tx: mpsc::Sender<AudioCmd>,
    pending: Arc<Mutex<Option<VolumeEvent>>>,
    latest: Arc<Mutex<VolumeSnapshot>>,
    worker: Option<JoinHandle<()>>,
}

impl VolumeController {
    pub fn start(notify_hwnd: HWND, replace_osd: bool) -> Self {
        HOOK_NOTIFY_HWND.store(notify_hwnd.0 as isize, Ordering::Release);
        MUTE_KEY_DOWN.store(false, Ordering::Release);

        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let pending = Arc::new(Mutex::new(None));
        let latest = Arc::new(Mutex::new(VolumeSnapshot {
            level: 0.5,
            muted: false,
            changed_at: Instant::now(),
        }));

        let tx_clone = tx.clone();
        let pending_bg = Arc::clone(&pending);
        let latest_bg = Arc::clone(&latest);
        let hwnd_raw = notify_hwnd.0 as isize;

        let worker = thread::Builder::new()
            .name("gliss-audio".into())
            .spawn(move || {
                audio_worker_loop(rx, tx_clone, hwnd_raw, pending_bg, latest_bg);
            })
            .ok();

        let hook_tid = Arc::new(AtomicU32::new(0));
        let (ready_tx, ready_rx) = mpsc::channel::<u32>();
        let initial_enable = replace_osd;
        let hook_thread = thread::Builder::new()
            .name("gliss-vol-hook".into())
            .spawn(move || {
                hook_thread_loop(initial_enable, ready_tx);
            })
            .ok();
        if let Ok(tid) = ready_rx.recv_timeout(std::time::Duration::from_millis(800)) {
            hook_tid.store(tid, Ordering::Release);
        }

        Self {
            enabled: replace_osd,
            hook_tid,
            hook_thread,
            tx,
            pending,
            latest,
            worker,
        }
    }

    pub fn set_enabled(&mut self, enable: bool) {
        self.enabled = enable;
        if !enable {
            HOOK_ENABLED.store(false, Ordering::Release);
            MUTE_KEY_DOWN.store(false, Ordering::Release);
        }
        let tid = self.hook_tid.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(
                    tid,
                    WM_HOOK_SET_ENABLED,
                    WPARAM(usize::from(enable)),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn handle_swallowed_vk(&self, vk: u32) {
        if !self.enabled {
            return;
        }
        let cmd = match vk {
            x if x == VK_VOLUME_UP.0 as u32 => AudioCmd::StepUp,
            x if x == VK_VOLUME_DOWN.0 as u32 => AudioCmd::StepDown,
            x if x == VK_VOLUME_MUTE.0 as u32 => AudioCmd::ToggleMute,
            _ => return,
        };
        let _ = self.tx.send(cmd);
    }

    pub fn step_up(&self) {
        let _ = self.tx.send(AudioCmd::StepUp);
    }

    pub fn step_down(&self) {
        let _ = self.tx.send(AudioCmd::StepDown);
    }

    pub fn request_preview(&self) {
        let _ = self.tx.send(AudioCmd::PreviewCurrent);
    }

    pub fn latest_snapshot(&self) -> VolumeSnapshot {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn take_event(&self) -> Option<VolumeEvent> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn shutdown(&mut self) {
        self.enabled = false;
        HOOK_ENABLED.store(false, Ordering::Release);
        HOOK_NOTIFY_HWND.store(0, Ordering::Release);
        MUTE_KEY_DOWN.store(false, Ordering::Release);

        let tid = self.hook_tid.swap(0, Ordering::AcqRel);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.hook_thread.take() {
            let _ = handle.join();
        }

        let _ = self.tx.send(AudioCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VolumeController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Dedicated minimal message-pump thread exclusively hosting `WH_KEYBOARD_LL`.
/// Never touches disk, COM, GPU, or shell APIs, so keystrokes return in microseconds.
fn hook_thread_loop(initial_enable: bool, ready_tx: mpsc::Sender<u32>) {
    unsafe {
        // Force creation of this thread's Win32 message queue before announcing TID.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let tid = GetCurrentThreadId();

        let mut hook: Option<HHOOK> = None;
        if initial_enable {
            if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
            {
                hook = Some(h);
                HOOK_ENABLED.store(true, Ordering::Release);
            }
        }
        let _ = ready_tx.send(tid);

        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_HOOK_SET_ENABLED {
                let want = msg.wParam.0 != 0;
                if want {
                    if hook.is_none() {
                        if let Ok(h) =
                            SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
                        {
                            hook = Some(h);
                            HOOK_ENABLED.store(true, Ordering::Release);
                        }
                    } else {
                        HOOK_ENABLED.store(true, Ordering::Release);
                    }
                } else {
                    HOOK_ENABLED.store(false, Ordering::Release);
                    MUTE_KEY_DOWN.store(false, Ordering::Release);
                    if let Some(h) = hook.take() {
                        let _ = UnhookWindowsHookEx(h);
                    }
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        HOOK_ENABLED.store(false, Ordering::Release);
        if let Some(h) = hook.take() {
            let _ = UnhookWindowsHookEx(h);
        }
    }
}

/// Ultra-fast lock-free `WH_KEYBOARD_LL` hook: swallows ONLY `VK_VOLUME_UP/DOWN/MUTE` when
/// enabled and posts a lightweight message to the UI thread, preventing Windows 11's default
/// `ShellExperienceHost` volume flyout from ever triggering.
unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 && HOOK_ENABLED.load(Ordering::Acquire) {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = kb.vkCode;
        let is_up = vk == VK_VOLUME_UP.0 as u32;
        let is_down = vk == VK_VOLUME_DOWN.0 as u32;
        let is_mute = vk == VK_VOLUME_MUTE.0 as u32;

        if is_up || is_down || is_mute {
            let msg = wparam.0 as u32;
            let is_keydown = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let is_keyup = msg == WM_KEYUP || msg == WM_SYSKEYUP;

            if is_mute && is_keyup {
                MUTE_KEY_DOWN.store(false, Ordering::Release);
            }

            if is_keydown {
                let should_post = if is_mute {
                    // Debounce key-repeat so holding Mute never strobes mute/unmute.
                    !MUTE_KEY_DOWN.swap(true, Ordering::AcqRel)
                } else {
                    true
                };
                if should_post {
                    let raw_hwnd = HOOK_NOTIFY_HWND.load(Ordering::Acquire);
                    if raw_hwnd != 0 {
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(raw_hwnd as *mut _)),
                                WM_APP_VOLUME_KEY,
                                WPARAM(vk as usize),
                                LPARAM(0),
                            );
                        }
                    }
                }
            }
            if is_keydown || is_keyup {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Computes Windows-11-identical 2% volume step increments/decrements.
pub fn step_volume_scalar(current: f32, delta_up: bool) -> f32 {
    let pct = (sanitize_level(current) * 100.0).round() as i32;
    let next = if delta_up {
        if pct % 2 == 0 { pct + 2 } else { pct + 1 }
    } else if pct % 2 == 0 {
        pct - 2
    } else {
        pct - 1
    };
    (next.clamp(0, 100) as f32) / 100.0
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    hwnd_raw: isize,
    pending: Arc<Mutex<Option<VolumeEvent>>>,
    latest: Arc<Mutex<VolumeSnapshot>>,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if pnotify.is_null() {
            return Ok(());
        }
        let data = unsafe { &*pnotify };
        if data.guidEventContext == *audio_event_context() {
            return Ok(());
        }

        let new_level = sanitize_level(data.fMasterVolume);
        let new_muted = data.bMuted.as_bool();

        let changed = {
            let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
            let old_pct = latest.percent();
            let new_pct = (new_level * 100.0).round() as u32;
            let diff = old_pct != new_pct || latest.muted != new_muted;
            *latest = VolumeSnapshot {
                level: new_level,
                muted: new_muted,
                changed_at: Instant::now(),
            };
            diff
        };

        if changed && HOOK_ENABLED.load(Ordering::Acquire) {
            let snap = VolumeSnapshot {
                level: new_level,
                muted: new_muted,
                changed_at: Instant::now(),
            };
            *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(VolumeEvent {
                snapshot: snap,
                trigger_osd: true,
            });
            let hwnd = HOOK_NOTIFY_HWND.load(Ordering::Acquire);
            if hwnd != 0 && hwnd == self.hwnd_raw {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd as *mut _)),
                        WM_APP_VOLUME_EVENT,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceChangeClient {
    tx: mpsc::Sender<AudioCmd>,
}

impl IMMNotificationClient_Impl for DeviceChangeClient_Impl {
    fn OnDeviceStateChanged(&self, _pwstrdeviceid: &PCWSTR, _dwnewstate: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> Result<()> {
        if flow == eRender && role == eConsole {
            let _ = self.tx.send(AudioCmd::RebindEndpoint);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _pwstrdeviceid: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

struct BoundEndpoint {
    endpoint: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl BoundEndpoint {
    fn bind(
        enumerator: &IMMDeviceEnumerator,
        hwnd_raw: isize,
        pending: &Arc<Mutex<Option<VolumeEvent>>>,
        latest: &Arc<Mutex<VolumeSnapshot>>,
    ) -> Option<Self> {
        unsafe {
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            let level = sanitize_level(endpoint.GetMasterVolumeLevelScalar().unwrap_or(0.5));
            let muted = endpoint.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            *latest.lock().unwrap_or_else(|e| e.into_inner()) = VolumeSnapshot {
                level,
                muted,
                changed_at: Instant::now(),
            };

            let cb: IAudioEndpointVolumeCallback = VolumeCallback {
                hwnd_raw,
                pending: Arc::clone(pending),
                latest: Arc::clone(latest),
            }
            .into();
            let _ = endpoint.RegisterControlChangeNotify(&cb);
            Some(Self {
                endpoint,
                callback: cb,
            })
        }
    }

    fn apply_step(&self, cmd: AudioCmd) -> Result<(f32, bool)> {
        let ctx = audio_event_context();
        unsafe {
            let cur_level = sanitize_level(self.endpoint.GetMasterVolumeLevelScalar()?);
            let cur_muted = self.endpoint.GetMute()?.as_bool();
            match cmd {
                AudioCmd::StepUp => {
                    let next = step_volume_scalar(cur_level, true);
                    if cur_muted {
                        self.endpoint.SetMute(false, ctx)?;
                    }
                    self.endpoint.SetMasterVolumeLevelScalar(next, ctx)?;
                    Ok((next, false))
                }
                AudioCmd::StepDown => {
                    let next = step_volume_scalar(cur_level, false);
                    let unmute = cur_muted && next > 0.0;
                    if unmute {
                        self.endpoint.SetMute(false, ctx)?;
                    }
                    self.endpoint.SetMasterVolumeLevelScalar(next, ctx)?;
                    Ok((next, if unmute { false } else { cur_muted }))
                }
                AudioCmd::ToggleMute => {
                    let next_mute = !cur_muted;
                    self.endpoint.SetMute(next_mute, ctx)?;
                    Ok((cur_level, next_mute))
                }
                _ => Ok((cur_level, cur_muted)),
            }
        }
    }
}

impl Drop for BoundEndpoint {
    fn drop(&mut self) {
        unsafe {
            let _ = self.endpoint.UnregisterControlChangeNotify(&self.callback);
        }
    }
}

struct CoInitGuard(bool);
impl Drop for CoInitGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn audio_worker_loop(
    rx: mpsc::Receiver<AudioCmd>,
    tx_self: mpsc::Sender<AudioCmd>,
    hwnd_raw: isize,
    pending: Arc<Mutex<Option<VolumeEvent>>>,
    latest: Arc<Mutex<VolumeSnapshot>>,
) {
    let _co_guard = CoInitGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    let enumerator: Option<IMMDeviceEnumerator> =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };

    let device_cb: Option<IMMNotificationClient> = enumerator.as_ref().map(|en| {
        let cb: IMMNotificationClient = DeviceChangeClient { tx: tx_self }.into();
        let _ = unsafe { en.RegisterEndpointNotificationCallback(&cb) };
        cb
    });

    let mut bound = enumerator
        .as_ref()
        .and_then(|en| BoundEndpoint::bind(en, hwnd_raw, &pending, &latest));

    while let Ok(cmd) = rx.recv() {
        match cmd {
            AudioCmd::Shutdown => break,
            AudioCmd::RebindEndpoint => {
                drop(bound.take());
                bound = enumerator
                    .as_ref()
                    .and_then(|en| BoundEndpoint::bind(en, hwnd_raw, &pending, &latest));
            }
            AudioCmd::StepUp | AudioCmd::StepDown | AudioCmd::ToggleMute => {
                if bound.is_none() {
                    bound = enumerator
                        .as_ref()
                        .and_then(|en| BoundEndpoint::bind(en, hwnd_raw, &pending, &latest));
                }

                // Attempt mutation; on endpoint invalidation (USB/BT unplug), rebind & retry once.
                let mut result = bound.as_ref().map(|b| b.apply_step(cmd));
                if matches!(result, Some(Err(_))) {
                    drop(bound.take());
                    bound = enumerator
                        .as_ref()
                        .and_then(|en| BoundEndpoint::bind(en, hwnd_raw, &pending, &latest));
                    result = bound.as_ref().map(|b| b.apply_step(cmd));
                }

                if let Some(Ok((new_level, new_muted))) = result {
                    let snap = VolumeSnapshot {
                        level: new_level,
                        muted: new_muted,
                        changed_at: Instant::now(),
                    };
                    *latest.lock().unwrap_or_else(|e| e.into_inner()) = snap;
                    *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(VolumeEvent {
                        snapshot: snap,
                        trigger_osd: true,
                    });
                    let hwnd = HOOK_NOTIFY_HWND.load(Ordering::Acquire);
                    if hwnd != 0 && hwnd == hwnd_raw {
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(hwnd as *mut _)),
                                WM_APP_VOLUME_EVENT,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            }
            AudioCmd::PreviewCurrent => {
                if bound.is_none() {
                    bound = enumerator
                        .as_ref()
                        .and_then(|en| BoundEndpoint::bind(en, hwnd_raw, &pending, &latest));
                }
                let snap = if let Some(ref b) = bound {
                    let level = sanitize_level(
                        unsafe { b.endpoint.GetMasterVolumeLevelScalar().unwrap_or(0.64) },
                    );
                    let muted =
                        unsafe { b.endpoint.GetMute().map(|m| m.as_bool()).unwrap_or(false) };
                    VolumeSnapshot {
                        level,
                        muted,
                        changed_at: Instant::now(),
                    }
                } else {
                    VolumeSnapshot {
                        level: 0.64,
                        muted: false,
                        changed_at: Instant::now(),
                    }
                };
                *latest.lock().unwrap_or_else(|e| e.into_inner()) = snap;
                *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(VolumeEvent {
                    snapshot: snap,
                    trigger_osd: true,
                });
                let hwnd = HOOK_NOTIFY_HWND.load(Ordering::Acquire);
                if hwnd != 0 && hwnd == hwnd_raw {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd as *mut _)),
                            WM_APP_VOLUME_EVENT,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        }
    }

    drop(bound);
    if let (Some(en), Some(cb)) = (enumerator, device_cb) {
        let _ = unsafe { en.UnregisterEndpointNotificationCallback(&cb) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_two_percent_volume_steps() {
        assert!((step_volume_scalar(0.0, true) - 0.02).abs() < 1e-4);
        assert!((step_volume_scalar(0.47, true) - 0.48).abs() < 1e-4);
        assert!((step_volume_scalar(0.48, true) - 0.50).abs() < 1e-4);
        assert!((step_volume_scalar(1.0, true) - 1.0).abs() < 1e-4);

        assert!((step_volume_scalar(0.48, false) - 0.46).abs() < 1e-4);
        assert!((step_volume_scalar(0.47, false) - 0.46).abs() < 1e-4);
        assert!((step_volume_scalar(0.01, false) - 0.0).abs() < 1e-4);
        assert!((step_volume_scalar(0.0, false) - 0.0).abs() < 1e-4);

        // NaN / infinite levels sanitize cleanly without panicking or propagating NaN.
        assert!((sanitize_level(f32::NAN) - 0.5).abs() < 1e-4);
        assert!((step_volume_scalar(f32::NAN, true) - 0.52).abs() < 1e-4);
    }
}
