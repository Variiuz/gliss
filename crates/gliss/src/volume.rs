use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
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
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows_core::{GUID, PCWSTR, Result, implement};

pub const WM_APP_VOLUME_KEY: u32 = 0x8000 + 106;
pub const WM_APP_VOLUME_EVENT: u32 = 0x8000 + 107;

/// Custom GUID passed to CoreAudio when Gliss mutates volume, so our own OnNotify callback
/// doesn't double-fire after our immediate key-response notification.
const GLISS_AUDIO_EVENT_CONTEXT: GUID = GUID::from_u128(0x61a5_7c2e_94d1_4b8a_a3f7_0e2c91b48d01);

static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static HOOK_NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeSnapshot {
    pub level: f32, // 0.0..=1.0
    pub muted: bool,
    pub changed_at: Instant,
}

impl VolumeSnapshot {
    pub fn percent(&self) -> u32 {
        (self.level.clamp(0.0, 1.0) * 100.0).round() as u32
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

/// Manages the optional `WH_KEYBOARD_LL` volume-key hijack (suppressing the native Windows 11
/// volume flyout) plus a dedicated background CoreAudio thread for zero-stall volume control
/// and external volume-change monitoring.
pub struct VolumeController {
    hook: Option<HHOOK>,
    enabled: bool,
    tx: mpsc::Sender<AudioCmd>,
    pending: Arc<Mutex<Vec<VolumeEvent>>>,
    latest: Arc<Mutex<VolumeSnapshot>>,
    worker: Option<JoinHandle<()>>,
}

impl VolumeController {
    pub fn start(notify_hwnd: HWND, replace_osd: bool) -> Self {
        HOOK_NOTIFY_HWND.store(notify_hwnd.0 as isize, Ordering::Release);
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let pending = Arc::new(Mutex::new(Vec::new()));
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

        let mut this = Self {
            hook: None,
            enabled: false,
            tx,
            pending,
            latest,
            worker,
        };
        this.set_enabled(replace_osd);
        this
    }

    pub fn set_enabled(&mut self, enable: bool) {
        self.enabled = enable;
        HOOK_ENABLED.store(enable, Ordering::Release);
        if enable {
            if self.hook.is_none() {
                let h = unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
                };
                if let Ok(hook) = h {
                    self.hook = Some(hook);
                }
            }
        } else if let Some(hook) = self.hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
    }

    pub fn handle_swallowed_vk(&self, vk: u16) {
        if !self.enabled {
            return;
        }
        let cmd = match vk {
            x if x == VK_VOLUME_UP.0 => AudioCmd::StepUp,
            x if x == VK_VOLUME_DOWN.0 => AudioCmd::StepDown,
            x if x == VK_VOLUME_MUTE.0 => AudioCmd::ToggleMute,
            _ => return,
        };
        let _ = self.tx.send(cmd);
    }

    pub fn request_preview(&self) {
        let _ = self.tx.send(AudioCmd::PreviewCurrent);
    }

    pub fn latest_snapshot(&self) -> VolumeSnapshot {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn drain_events(&self) -> Vec<VolumeEvent> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    pub fn shutdown(mut self) {
        self.set_enabled(false);
        let _ = self.tx.send(AudioCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VolumeController {
    fn drop(&mut self) {
        self.set_enabled(false);
        let _ = self.tx.send(AudioCmd::Shutdown);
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
    if code == HC_ACTION as i32 && HOOK_ENABLED.load(Ordering::Relaxed) {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = kb.vkCode as u16;
        if vk == VK_VOLUME_UP.0 || vk == VK_VOLUME_DOWN.0 || vk == VK_VOLUME_MUTE.0 {
            let msg = wparam.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let raw_hwnd = HOOK_NOTIFY_HWND.load(Ordering::Relaxed);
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
            if msg == WM_KEYDOWN || msg == WM_KEYUP || msg == WM_SYSKEYDOWN || msg == WM_SYSKEYUP {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Computes Windows-11-identical 2% volume step increments/decrements.
pub fn step_volume_scalar(current: f32, delta_up: bool) -> f32 {
    let pct = (current.clamp(0.0, 1.0) * 100.0).round() as i32;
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
    pending: Arc<Mutex<Vec<VolumeEvent>>>,
    latest: Arc<Mutex<VolumeSnapshot>>,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if pnotify.is_null() {
            return Ok(());
        }
        let data = unsafe { &*pnotify };
        // Ignore our own CoreAudio writes (we already emitted an instant event for them).
        if data.guidEventContext == GLISS_AUDIO_EVENT_CONTEXT {
            return Ok(());
        }

        let new_level = data.fMasterVolume.clamp(0.0, 1.0);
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

        if changed && HOOK_ENABLED.load(Ordering::Relaxed) {
            let snap = VolumeSnapshot {
                level: new_level,
                muted: new_muted,
                changed_at: Instant::now(),
            };
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(VolumeEvent {
                    snapshot: snap,
                    trigger_osd: true,
                });
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd_raw as *mut _)),
                    WM_APP_VOLUME_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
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
        pending: &Arc<Mutex<Vec<VolumeEvent>>>,
        latest: &Arc<Mutex<VolumeSnapshot>>,
    ) -> Option<Self> {
        unsafe {
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            let level = endpoint.GetMasterVolumeLevelScalar().unwrap_or(0.5);
            let muted = endpoint.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            *latest.lock().unwrap_or_else(|e| e.into_inner()) = VolumeSnapshot {
                level: level.clamp(0.0, 1.0),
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

    fn unbind(&self) {
        unsafe {
            let _ = self.endpoint.UnregisterControlChangeNotify(&self.callback);
        }
    }
}

fn audio_worker_loop(
    rx: mpsc::Receiver<AudioCmd>,
    tx_self: mpsc::Sender<AudioCmd>,
    hwnd_raw: isize,
    pending: Arc<Mutex<Vec<VolumeEvent>>>,
    latest: Arc<Mutex<VolumeSnapshot>>,
) {
    let co_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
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
                if let Some(old) = bound.take() {
                    old.unbind();
                }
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
                if let Some(ref b) = bound {
                    let cur_level = unsafe {
                        b.endpoint
                            .GetMasterVolumeLevelScalar()
                            .unwrap_or_else(|_| latest.lock().unwrap_or_else(|e| e.into_inner()).level)
                    };
                    let cur_muted = unsafe {
                        b.endpoint
                            .GetMute()
                            .map(|m| m.as_bool())
                            .unwrap_or_else(|_| latest.lock().unwrap_or_else(|e| e.into_inner()).muted)
                    };

                    let (new_level, new_muted) = match cmd {
                        AudioCmd::StepUp => {
                            let next = step_volume_scalar(cur_level, true);
                            unsafe {
                                if cur_muted {
                                    let _ = b.endpoint.SetMute(false, &GLISS_AUDIO_EVENT_CONTEXT);
                                }
                                let _ = b
                                    .endpoint
                                    .SetMasterVolumeLevelScalar(next, &GLISS_AUDIO_EVENT_CONTEXT);
                            }
                            (next, false)
                        }
                        AudioCmd::StepDown => {
                            let next = step_volume_scalar(cur_level, false);
                            let unmute = cur_muted && next > 0.0;
                            unsafe {
                                if unmute {
                                    let _ = b.endpoint.SetMute(false, &GLISS_AUDIO_EVENT_CONTEXT);
                                }
                                let _ = b
                                    .endpoint
                                    .SetMasterVolumeLevelScalar(next, &GLISS_AUDIO_EVENT_CONTEXT);
                            }
                            (next, if unmute { false } else { cur_muted })
                        }
                        AudioCmd::ToggleMute => {
                            let next_mute = !cur_muted;
                            unsafe {
                                let _ = b.endpoint.SetMute(next_mute, &GLISS_AUDIO_EVENT_CONTEXT);
                            }
                            (cur_level, next_mute)
                        }
                        _ => unreachable!(),
                    };

                    let snap = VolumeSnapshot {
                        level: new_level,
                        muted: new_muted,
                        changed_at: Instant::now(),
                    };
                    *latest.lock().unwrap_or_else(|e| e.into_inner()) = snap;
                    pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(VolumeEvent {
                            snapshot: snap,
                            trigger_osd: true,
                        });
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd_raw as *mut _)),
                            WM_APP_VOLUME_EVENT,
                            WPARAM(0),
                            LPARAM(0),
                        );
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
                    let level = unsafe { b.endpoint.GetMasterVolumeLevelScalar().unwrap_or(0.64) };
                    let muted = unsafe { b.endpoint.GetMute().map(|m| m.as_bool()).unwrap_or(false) };
                    VolumeSnapshot {
                        level: level.clamp(0.0, 1.0),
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
                pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(VolumeEvent {
                        snapshot: snap,
                        trigger_osd: true,
                    });
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        WM_APP_VOLUME_EVENT,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    if let Some(old) = bound.take() {
        old.unbind();
    }
    if let (Some(en), Some(cb)) = (enumerator, device_cb) {
        let _ = unsafe { en.UnregisterEndpointNotificationCallback(&cb) };
    }
    if co_ok {
        unsafe { CoUninitialize() };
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
    }
}
