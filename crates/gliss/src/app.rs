use std::cell::RefCell;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, KEY_QUERY_VALUE, RegCloseKey, RegOpenKeyExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWL_EXSTYLE, GetMessageW, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW, LoadIconW, MA_NOACTIVATE, MSG, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST,
    WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::{BOOL, PCWSTR, Result, w};

use crate::autostart;
use crate::compositor::{GlassCompositor, LayoutMetrics};
use crate::config::{Config, sanitize_theme_id};
use crate::fullscreen::is_monitor_fullscreen;
use crate::media::{MediaController, TrackSnapshot, TriggerKind, WM_APP_MEDIA_EVENT};
use crate::menu_window::{MenuHit, MenuMetrics, MenuWindowRenderer};
use crate::metadata::{
    MetadataEnricher, TrackMetaKey, WM_APP_META_EVENT, percent_encode_uri_component,
};
use crate::monitor::{TargetMonitor, monitor_at_cursor};
use crate::renderer::{OverlayHit, OverlayHitRects, PillRenderer, TimelineAnim, TimelineRender};
use crate::theme::{
    Theme, ensure_themes_dir, find_theme, invalidate_windows_accent_cache, load_all_themes,
};
use crate::tray::{
    CMD_ANIMATIONS, CMD_AUTO_UPDATE, CMD_AUTOSTART, CMD_CHECK_UPDATE, CMD_CLICK_THROUGH,
    CMD_DURATION_BASE, CMD_OPEN_CONFIG, CMD_OPEN_MENU, CMD_OPEN_THEMES, CMD_PAUSED, CMD_PREVIEW,
    CMD_QUIT, CMD_RELOAD_CONFIG, CMD_SPOTIFY_ONLY, CMD_THEME_BASE, CMD_TIME_REMAINING,
    CMD_VOLUME_OSD, DURATION_PRESETS_MS, OwnedTrayMenuState, TrayIcon, WM_APP_TRAY,
    enable_native_dark_menus,
};
use crate::updater::{AutoUpdater, UpdateStatus, WM_APP_UPDATE_EVENT};
use crate::volume::{VolumeController, VolumeSnapshot, WM_APP_VOLUME_EVENT, WM_APP_VOLUME_KEY};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_DWMCOLORIZATIONCOLORCHANGED: u32 = 0x0320;
const HTCAPTION_WPARAM: usize = 2;

pub const TRAY_HOST_CLASS: PCWSTR = w!("GlissTrayHostWindow");
const OVERLAY_CLASS: PCWSTR = w!("GlissOverlayWindow");
const MENU_CLASS: PCWSTR = w!("GlissMenuWindow");

pub const WM_APP_EXTERNAL_PREVIEW: u32 = 0x8000 + 201;
pub const WM_APP_EXTERNAL_QUIT: u32 = 0x8000 + 202;
pub const WM_APP_EXTERNAL_MENU: u32 = 0x8000 + 203;

const TIMER_FRAME: usize = 1;
const TIMER_AUTO_HIDE: usize = 2;
const TIMER_FINISH_HIDE: usize = 3;
const TIMER_MENU_TICK: usize = 4;
const TIMER_UPDATE_INIT: usize = 5;
const TIMER_UPDATE_PERIODIC: usize = 6;
const TIMER_VOLUME_REVERT: usize = 7;

const UPDATE_INIT_DELAY_MS: u32 = 8_000;
const UPDATE_PERIODIC_MS: u32 = 6 * 60 * 60 * 1000; // 6 hours

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayPhase {
    Hidden,
    Visible,
    Hiding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayContent {
    Media,
    MediaWithVolume,
    VolumeOnly,
}

struct AppState {
    tray_hwnd: HWND,
    overlay_hwnd: HWND,
    menu_hwnd: HWND,
    taskbar_created_msg: u32,

    config: Config,
    autostart_enabled: bool,
    themes: Vec<Theme>,
    tray: TrayIcon,
    media: MediaController,
    metadata: MetadataEnricher,
    enriched_artists: Option<(TrackMetaKey, String)>,
    volume: VolumeController,
    updater: AutoUpdater,
    auto_update_installed_tag: Option<String>,
    compositor: GlassCompositor,
    renderer: PillRenderer,
    menu_renderer: MenuWindowRenderer,

    current_track: Option<TrackSnapshot>,
    active_volume: Option<VolumeSnapshot>,
    overlay_content: OverlayContent,
    force_volume_idle_preview: bool,
    pending_volume_media_preview: bool,
    active_monitor: TargetMonitor,
    phase: OverlayPhase,
    marquee_started_at: Instant,
    last_marquee_key: (String, String),
    last_fs_check: Instant,
    timeline_anim: TimelineAnim,
    frame_interval_ms: u32,
    menu_tick_fast: bool,
    wheel_volume_until: Option<Instant>,
    overlay_wheel_accum: i32,
    menu_wheel_accum: i32,

    mouse_inside: bool,
    tracking_mouse_leave: bool,
    hovered_hit: Option<OverlayHit>,
    pressed_hit: Option<OverlayHit>,
    swipe_tracking: bool,
    swipe_active: bool,
    swipe_start_screen_y: i32,
    swipe_last_screen_y: i32,
    swipe_last_time: Instant,
    swipe_velocity_y: f32,
    swipe_offset_px: f32,

    menu_visible: bool,
    menu_tracking_leave: bool,
    menu_hovered: Option<MenuHit>,
    menu_pressed: Option<MenuHit>,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

#[inline]
fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 as i16) as i32, ((lparam.0 >> 16) as i16) as i32)
}

pub fn run(
    initial_preview: bool,
    initial_preview_vol: bool,
    initial_preview_vol_idle: bool,
    initial_menu: bool,
    theme_override: Option<String>,
) -> Result<()> {
    enable_native_dark_menus();
    let mut config = Config::load();
    let themes = load_all_themes();
    if let Some(tid) = theme_override {
        let clean = sanitize_theme_id(&tid);
        if !clean.is_empty() {
            config.theme = clean;
            let _ = config.save();
        }
    }
    let autostart_enabled = autostart::is_enabled();
    let active_theme = find_theme(&themes, &config.theme).clone();
    let initial_mon = monitor_at_cursor();
    let initial_metrics = LayoutMetrics::compute(
        initial_mon.dpi,
        config.top_margin_dp,
        !config.click_through,
        &active_theme,
    );

    let hinstance = unsafe { GetModuleHandleW(None)? };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let icon = unsafe { LoadIconW(Some(hinstance.into()), PCWSTR(1usize as *const u16)).ok() };

    let tray_wc = WNDCLASSW {
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: TRAY_HOST_CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassW(&tray_wc) };

    let overlay_wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(overlay_wnd_proc),
        hInstance: hinstance.into(),
        hCursor: cursor,
        lpszClassName: OVERLAY_CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassW(&overlay_wc) };

    let menu_wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(menu_wnd_proc),
        hInstance: hinstance.into(),
        hIcon: icon.unwrap_or_default(),
        hCursor: cursor,
        lpszClassName: MENU_CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassW(&menu_wc) };

    let tray_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            TRAY_HOST_CLASS,
            w!("Gliss"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    let host_rect =
        initial_mon.host_window_rect(initial_metrics.host_w_dp, initial_metrics.host_h_dp);
    let mut overlay_ex =
        WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    if config.click_through {
        overlay_ex |= WS_EX_TRANSPARENT;
    }

    let overlay_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            OVERLAY_CLASS,
            w!("Gliss Overlay"),
            WS_POPUP,
            host_rect.left,
            host_rect.top,
            host_rect.right - host_rect.left,
            host_rect.bottom - host_rect.top,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    let menu_metrics = MenuMetrics::compute(initial_mon.dpi);
    let menu_rect = menu_metrics.centered_rect(initial_mon);
    let menu_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW,
            MENU_CLASS,
            w!("Gliss"),
            WS_POPUP,
            menu_rect.left,
            menu_rect.top,
            menu_rect.right - menu_rect.left,
            menu_rect.bottom - menu_rect.top,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    // Authorize DWM HostBackdropBrush sampling on BOTH frosted glass windows before showing.
    unsafe {
        let enable = BOOL(1);
        for h in [overlay_hwnd, menu_hwnd] {
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                &enable as *const BOOL as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
    }

    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let compositor = GlassCompositor::new(
        overlay_hwnd,
        initial_metrics,
        active_theme.blur_radius,
        active_theme.corner_radius,
    )?;
    let renderer = PillRenderer::new(compositor.d2d_factory().clone())?;
    let menu_renderer = MenuWindowRenderer::new(
        menu_hwnd,
        compositor.compositor().clone(),
        compositor.graphics_device(),
        compositor.d2d_factory().clone(),
        initial_mon.dpi,
        &active_theme,
    )?;
    let tray = TrayIcon::new(tray_hwnd, config.paused);
    let media = MediaController::start(tray_hwnd, config.spotify_only);
    let metadata = MetadataEnricher::start(tray_hwnd);
    let volume = VolumeController::start(tray_hwnd, config.replace_volume_osd && !config.paused);
    let updater = AutoUpdater::new(tray_hwnd);

    let state = AppState {
        tray_hwnd,
        overlay_hwnd,
        menu_hwnd,
        taskbar_created_msg,
        config,
        autostart_enabled,
        themes,
        tray,
        media,
        metadata,
        enriched_artists: None,
        volume,
        updater,
        auto_update_installed_tag: None,
        compositor,
        renderer,
        menu_renderer,
        current_track: None,
        active_volume: None,
        overlay_content: OverlayContent::Media,
        force_volume_idle_preview: initial_preview_vol_idle,
        pending_volume_media_preview: initial_preview_vol && !initial_preview_vol_idle,
        active_monitor: initial_mon,
        phase: OverlayPhase::Hidden,
        marquee_started_at: Instant::now(),
        last_marquee_key: (String::new(), String::new()),
        last_fs_check: Instant::now(),
        timeline_anim: TimelineAnim::new(),
        frame_interval_ms: 0,
        menu_tick_fast: false,
        wheel_volume_until: None,
        overlay_wheel_accum: 0,
        menu_wheel_accum: 0,
        mouse_inside: false,
        tracking_mouse_leave: false,
        hovered_hit: None,
        pressed_hit: None,
        swipe_tracking: false,
        swipe_active: false,
        swipe_start_screen_y: 0,
        swipe_last_screen_y: 0,
        swipe_last_time: Instant::now(),
        swipe_velocity_y: 0.0,
        swipe_offset_px: 0.0,
        menu_visible: false,
        menu_tracking_leave: false,
        menu_hovered: None,
        menu_pressed: None,
    };

    APP.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });

    unsafe {
        let _ = SetTimer(Some(tray_hwnd), TIMER_UPDATE_INIT, UPDATE_INIT_DELAY_MS, None);
        let _ = SetTimer(
            Some(tray_hwnd),
            TIMER_UPDATE_PERIODIC,
            UPDATE_PERIODIC_MS,
            None,
        );
    }

    if initial_preview {
        APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                app.media.request_preview();
            }
        });
    }
    if initial_preview_vol || initial_preview_vol_idle {
        APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                if initial_preview_vol && !initial_preview_vol_idle {
                    app.media.request_preview();
                }
                app.volume.request_preview();
            }
        });
    }
    if initial_menu {
        APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                app.show_menu_window();
            }
        });
    }

    let mut msg = MSG::default();
    unsafe {
        // Strictly check `> 0` so a `-1` Win32 error never spins forever.
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Proper Win32 teardown order: join background threads -> drop AppState (so TrayIcon::drop
    // deletes tray icon on live tray_hwnd & DesktopWindowTargets close cleanly) -> DestroyWindow.
    let hwnds = APP.with(|cell| {
        if let Some(mut app) = cell.borrow_mut().take() {
            let ids = (app.menu_hwnd, app.overlay_hwnd, app.tray_hwnd);
            app.updater.shutdown();
            app.metadata.shutdown();
            app.volume.shutdown();
            app.media.shutdown();
            drop(app);
            Some(ids)
        } else {
            None
        }
    });
    if let Some((menu_h, overlay_h, tray_h)) = hwnds {
        unsafe {
            let _ = DestroyWindow(menu_h);
            let _ = DestroyWindow(overlay_h);
            let _ = DestroyWindow(tray_h);
        }
    }

    Ok(())
}

impl AppState {
    fn active_theme(&self) -> Theme {
        find_theme(&self.themes, &self.config.theme).clone()
    }

    fn current_tooltip(&self) -> String {
        let base = self
            .current_track
            .as_ref()
            .map(format_tooltip)
            .unwrap_or_else(|| "Gliss — Now Playing".to_string());
        if self.config.paused {
            format!("{base} (Paused)")
        } else {
            base
        }
    }

    fn sync_volume_hook(&mut self) {
        self.volume
            .set_enabled(self.config.replace_volume_osd && !self.config.paused);
    }

    fn toggle_paused(&mut self) {
        self.config.paused = !self.config.paused;
        let _ = self.config.save();
        self.sync_volume_hook();
        let tip = self.current_tooltip();
        self.tray.set_paused_visual(self.config.paused, &tip);
        if self.config.paused {
            self.force_hide_immediately();
        }
    }

    fn select_theme_by_id(&mut self, theme_id: &str) {
        let clean = sanitize_theme_id(theme_id);
        if clean.is_empty() {
            return;
        }
        self.config.theme = clean;
        let _ = self.config.save();
        let theme = self.active_theme();

        let _ = self
            .menu_renderer
            .update_for_theme_and_dpi(self.menu_renderer.metrics.dpi, &theme);

        if self.menu_visible {
            self.redraw_menu();
        }
        // Trigger fly-in preview which updates overlay_hwnd & compositor together cleanly.
        self.media.request_preview();
    }

    fn cycle_theme(&mut self, delta: isize) {
        self.themes = load_all_themes();
        if self.themes.is_empty() {
            return;
        }
        let cur = self
            .themes
            .iter()
            .position(|t| t.id.eq_ignore_ascii_case(&self.config.theme))
            .unwrap_or(0) as isize;
        let len = self.themes.len() as isize;
        let next = ((cur + delta) % len + len) % len;
        let id = self.themes[next as usize].id.clone();
        self.select_theme_by_id(&id);
    }

    fn step_duration(&mut self, delta: isize) {
        let cur = self.config.display_duration_ms;
        let next = if delta >= 0 {
            DURATION_PRESETS_MS
                .iter()
                .copied()
                .find(|&ms| ms > cur)
                .unwrap_or(DURATION_PRESETS_MS[0])
        } else {
            DURATION_PRESETS_MS
                .iter()
                .rev()
                .copied()
                .find(|&ms| ms < cur)
                .unwrap_or(*DURATION_PRESETS_MS.last().unwrap_or(&3200))
        };
        self.set_duration_ms(next);
        self.media.request_preview();
    }

    fn set_duration_ms(&mut self, ms: u32) {
        self.config.display_duration_ms = ms.clamp(1000, 15000);
        let _ = self.config.save();
        if self.menu_visible {
            self.redraw_menu();
        }
        if self.phase == OverlayPhase::Visible && !self.mouse_inside {
            let dur = if self.overlay_content == OverlayContent::VolumeOnly {
                self.config.display_duration_ms.min(2000)
            } else {
                self.config.display_duration_ms
            };
            unsafe {
                let _ = SetTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE, dur, None);
            }
        }
    }

    fn handle_update_event(&mut self) {
        if matches!(self.updater.status(), UpdateStatus::Error(_)) {
            self.auto_update_installed_tag = None;
        }
        if self.menu_visible {
            self.redraw_menu();
        }
        self.maybe_run_deferred_auto_update();
    }

    fn maybe_run_deferred_auto_update(&mut self) {
        if self.config.auto_update
            && let Some(info) = self.updater.available_release()
            && self.auto_update_installed_tag.as_deref() != Some(info.tag.as_str())
            && !is_monitor_fullscreen(monitor_at_cursor(), self.overlay_hwnd)
        {
            self.auto_update_installed_tag = Some(info.tag.clone());
            self.updater.download_and_install(info);
        }
    }

    fn trigger_manual_update_action(&mut self) {
        if let Some(info) = self.updater.available_release() {
            self.auto_update_installed_tag = Some(info.tag.clone());
            self.updater.download_and_install(info);
        } else {
            self.auto_update_installed_tag = None;
            self.updater.check_now(false);
        }
        if self.menu_visible {
            self.redraw_menu();
        }
    }

    fn open_themes_folder(&self) {
        let dir = ensure_themes_dir();
        if !dir.is_dir() {
            return;
        }
        spawn_shell_open(dir, true);
    }

    fn open_config_file(&self) {
        let path = Config::config_path();
        if !path.exists() {
            let _ = self.config.save();
        }
        if !path.is_file() {
            return;
        }
        spawn_shell_open(path, false);
    }

    fn handle_media_events(&mut self) {
        let updates = self.media.drain_updates();
        for update in updates {
            if update.trigger == TriggerKind::Cleared {
                self.current_track = None;
                let tip = self.current_tooltip();
                self.tray.add_or_update(&tip);
                if self.phase != OverlayPhase::Hidden
                    && self.overlay_content != OverlayContent::VolumeOnly
                {
                    self.force_hide_immediately();
                }
                if self.menu_visible {
                    self.redraw_menu();
                }
                continue;
            }

            let Some(mut snap) = update.snapshot else {
                continue;
            };
            let meta_key = TrackMetaKey {
                title: snap.title.trim().to_string(),
                primary_artist: snap.primary_artist.trim().to_string(),
                album: snap.album.trim().to_string(),
            };
            if let Some((ref cached_key, ref full_artists)) = self.enriched_artists
                && *cached_key == meta_key
            {
                snap.artist = full_artists.clone();
            } else if !snap.artist.contains(',') {
                self.metadata.request_artists(
                    &snap.title,
                    &snap.primary_artist,
                    &snap.album,
                    snap.timeline.duration_secs().round() as u32,
                );
            }

            let track_key = (snap.title.clone(), snap.artist.clone());
            if track_key != self.last_marquee_key {
                self.last_marquee_key = track_key;
                self.marquee_started_at = Instant::now();
            }

            let now = Instant::now();
            let target_prog = snap.timeline.progress(now);
            match update.trigger {
                TriggerKind::TrackChanged | TriggerKind::TrackRestarted => {
                    self.timeline_anim
                        .start_glide(target_prog, self.config.animations, now);
                }
                TriggerKind::Preview if self.current_track.is_none() => {
                    self.timeline_anim.snap(target_prog);
                }
                _ => {}
            }

            self.current_track = Some(snap);
            let tip = self.current_tooltip();
            self.tray.add_or_update(&tip);

            self.sync_menu_tick_rate();
            if self.menu_visible {
                self.redraw_menu();
            }

            match update.trigger {
                TriggerKind::TrackChanged
                | TriggerKind::TrackRestarted
                | TriggerKind::Played
                | TriggerKind::Paused => {
                    if !self.config.paused {
                        // Preserve integrated volume strip if the user adjusted volume < 800ms ago.
                        let recent_vol = self
                            .active_volume
                            .filter(|v| v.changed_at.elapsed() < Duration::from_millis(800));
                        if let Some(vol) = recent_vol {
                            self.trigger_volume_flyin(vol, OverlayContent::MediaWithVolume);
                        } else {
                            self.active_volume = None;
                            self.overlay_content = OverlayContent::Media;
                            unsafe {
                                let _ = KillTimer(Some(self.tray_hwnd), TIMER_VOLUME_REVERT);
                            }
                            self.trigger_flyin(false);
                        }
                    }
                }
                TriggerKind::Preview => {
                    if self.pending_volume_media_preview {
                        self.pending_volume_media_preview = false;
                        let snap_vol = self
                            .active_volume
                            .unwrap_or_else(|| self.volume.latest_snapshot());
                        self.trigger_volume_flyin(snap_vol, OverlayContent::MediaWithVolume);
                    } else {
                        self.active_volume = None;
                        self.overlay_content = OverlayContent::Media;
                        unsafe {
                            let _ = KillTimer(Some(self.tray_hwnd), TIMER_VOLUME_REVERT);
                        }
                        self.trigger_flyin(true);
                    }
                }
                TriggerKind::ArtworkOnly | TriggerKind::Silent => {
                    if self.phase == OverlayPhase::Visible
                        && self.overlay_content != OverlayContent::VolumeOnly
                    {
                        self.sync_frame_timer();
                        self.redraw_now();
                    }
                }
                TriggerKind::Cleared => {}
            }
        }
    }

    fn handle_meta_event(&mut self) {
        let Some(ev) = self.metadata.take_result() else {
            return;
        };
        self.enriched_artists = Some((ev.key.clone(), ev.artists_display.clone()));
        let mut updated = false;
        if let Some(ref mut track) = self.current_track {
            let cur_key = TrackMetaKey {
                title: track.title.trim().to_string(),
                primary_artist: track.primary_artist.trim().to_string(),
                album: track.album.trim().to_string(),
            };
            if cur_key == ev.key && track.artist != ev.artists_display {
                track.artist = ev.artists_display;
                self.last_marquee_key = (track.title.clone(), track.artist.clone());
                updated = true;
            }
        }
        if updated {
            let tip = self.current_tooltip();
            self.tray.add_or_update(&tip);
            // Update displayed artists seamlessly without altering fly-in stay timing.
            if self.phase == OverlayPhase::Visible
                && self.overlay_content != OverlayContent::VolumeOnly
            {
                self.sync_frame_timer();
                self.redraw_now();
            }
            if self.menu_visible {
                self.redraw_menu();
            }
        }
    }

    fn open_current_track_in_spotify(&self) {
        let Some(ref track) = self.current_track else {
            return;
        };
        let uri = build_spotify_track_uri(track, spotify_uri_scheme_installed());
        spawn_shell_open_uri(uri);
    }

    fn seek_track_to_secs(&mut self, target_secs: f64) {
        let now = Instant::now();
        let clamped = {
            let Some(ref mut track) = self.current_track else {
                return;
            };
            if !track.timeline.has_duration() {
                return;
            }
            let c = track.timeline.seek_optimistic(target_secs, now);
            let target_prog = track.timeline.progress(now);
            self.timeline_anim
                .start_glide(target_prog, self.config.animations, now);
            c
        };
        self.media.seek_to_secs(clamped);

        if self.phase == OverlayPhase::Visible {
            self.sync_frame_timer();
            self.redraw_now();
            if !self.mouse_inside {
                unsafe {
                    let _ = SetTimer(
                        Some(self.tray_hwnd),
                        TIMER_AUTO_HIDE,
                        self.config.display_duration_ms,
                        None,
                    );
                }
            }
        }
        self.sync_menu_tick_rate();
        if self.menu_visible {
            self.redraw_menu();
        }
    }

    fn seek_track_by_delta(&mut self, delta_secs: f64) {
        let Some(ref track) = self.current_track else {
            return;
        };
        if !track.timeline.has_duration() {
            return;
        }
        let now = Instant::now();
        let cur = track.timeline.current_position(now);
        self.seek_track_to_secs(cur + delta_secs);
    }

    fn seek_track_to_fraction(&mut self, frac: f32) {
        let Some(ref track) = self.current_track else {
            return;
        };
        if !track.timeline.has_duration() {
            return;
        }
        let target = track.timeline.start_secs + track.timeline.duration_secs() * frac.clamp(0.0, 1.0) as f64;
        self.seek_track_to_secs(target);
    }

    fn adjust_volume_by_wheel(&mut self, steps: i32) {
        if steps == 0 {
            return;
        }
        self.wheel_volume_until = Some(Instant::now() + Duration::from_millis(750));
        let count = steps.unsigned_abs().min(5);
        for _ in 0..count {
            if steps > 0 {
                self.volume.step_up();
            } else {
                self.volume.step_down();
            }
        }
    }

    fn handle_volume_events(&mut self) {
        let Some(ev) = self.volume.take_event() else {
            return;
        };
        if !ev.trigger_osd {
            return;
        }
        let forced_idle = self.force_volume_idle_preview;
        self.force_volume_idle_preview = false;
        let wheel_recent = self
            .wheel_volume_until
            .is_some_and(|until| Instant::now() <= until);

        if !forced_idle
            && !wheel_recent
            && (!self.config.replace_volume_osd || self.config.paused)
        {
            return;
        }

        let desired = if forced_idle {
            OverlayContent::VolumeOnly
        } else {
            let media_open = self.phase == OverlayPhase::Visible
                && self.overlay_content != OverlayContent::VolumeOnly
                && self.current_track.is_some();
            if media_open {
                OverlayContent::MediaWithVolume
            } else {
                OverlayContent::VolumeOnly
            }
        };

        self.trigger_volume_flyin(ev.snapshot, desired);
    }

    fn trigger_volume_flyin(&mut self, vol: VolumeSnapshot, content: OverlayContent) {
        let target = monitor_at_cursor();
        if is_monitor_fullscreen(target, self.overlay_hwnd) {
            if self.phase != OverlayPhase::Hidden {
                self.force_hide_immediately();
            }
            return;
        }

        let monitor_changed = target.handle != self.active_monitor.handle
            || target.dpi != self.active_monitor.dpi
            || target.rect != self.active_monitor.rect;
        self.active_monitor = target;

        let theme = self.active_theme();
        let prev_metrics = self.compositor.metrics;
        let metrics = match content {
            OverlayContent::VolumeOnly => {
                LayoutMetrics::compute_volume_pill(target.dpi, self.config.top_margin_dp, &theme)
            }
            OverlayContent::MediaWithVolume | OverlayContent::Media => LayoutMetrics::compute(
                target.dpi,
                self.config.top_margin_dp,
                !self.config.click_through,
                &theme,
            ),
        };
        let form_changed = (prev_metrics.pill_w_dp - metrics.pill_w_dp).abs() > 0.5
            || (prev_metrics.pill_h_dp - metrics.pill_h_dp).abs() > 0.5
            || prev_metrics.dock_top != metrics.dock_top;
        let _ = self
            .compositor
            .update_layout(metrics, theme.blur_radius, theme.corner_radius);

        let host_rect = target.host_window_rect(metrics.host_w_dp, metrics.host_h_dp);
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_FINISH_HIDE);
            let _ = SetWindowPos(
                self.overlay_hwnd,
                Some(HWND_TOPMOST),
                host_rect.left,
                host_rect.top,
                host_rect.right - host_rect.left,
                host_rect.bottom - host_rect.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }

        let was_hiding = self.phase == OverlayPhase::Hiding && !monitor_changed && !form_changed;
        let was_visible =
            self.phase == OverlayPhase::Visible && !monitor_changed && !form_changed;
        self.phase = OverlayPhase::Visible;
        self.overlay_content = content;
        self.active_volume = Some(vol);
        self.last_fs_check = Instant::now();

        self.redraw_now();

        if was_visible || !self.config.animations {
            let _ = self.compositor.snap_to_visible();
        } else {
            let _ = self.compositor.animate_in(was_hiding);
        }

        let frame_ms = self.desired_frame_interval_ms();
        self.frame_interval_ms = frame_ms;
        let hide_ms = if content == OverlayContent::VolumeOnly {
            self.config.display_duration_ms.min(2000)
        } else {
            self.config.display_duration_ms
        };
        let revert_ms = 1800u32.min(self.config.display_duration_ms.saturating_sub(400).max(500));

        unsafe {
            let _ = SetTimer(Some(self.tray_hwnd), TIMER_FRAME, frame_ms, None);
            if content == OverlayContent::MediaWithVolume {
                let _ = SetTimer(Some(self.tray_hwnd), TIMER_VOLUME_REVERT, revert_ms, None);
            } else {
                let _ = KillTimer(Some(self.tray_hwnd), TIMER_VOLUME_REVERT);
            }
            if !self.mouse_inside || (content == OverlayContent::VolumeOnly && self.config.click_through) {
                let _ = SetTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE, hide_ms, None);
            }
        }
    }

    fn trigger_flyin(&mut self, bypass_pause: bool) {
        if self.config.paused && !bypass_pause {
            return;
        }
        if self.current_track.is_none() {
            self.current_track = Some(TrackSnapshot::sample_preview());
            self.marquee_started_at = Instant::now();
        }

        let target = monitor_at_cursor();
        if is_monitor_fullscreen(target, self.overlay_hwnd) {
            if self.phase != OverlayPhase::Hidden {
                self.force_hide_immediately();
            }
            return;
        }

        let monitor_changed = target.handle != self.active_monitor.handle
            || target.dpi != self.active_monitor.dpi
            || target.rect != self.active_monitor.rect;
        self.active_monitor = target;

        let interactive = !self.config.click_through;
        let theme = self.active_theme();
        let prev_metrics = self.compositor.metrics;
        let metrics = LayoutMetrics::compute(
            target.dpi,
            self.config.top_margin_dp,
            interactive,
            &theme,
        );
        let form_changed = (prev_metrics.pill_w_dp - metrics.pill_w_dp).abs() > 0.5
            || (prev_metrics.pill_h_dp - metrics.pill_h_dp).abs() > 0.5
            || prev_metrics.dock_top != metrics.dock_top;
        let _ = self
            .compositor
            .update_layout(metrics, theme.blur_radius, theme.corner_radius);

        let host_rect = target.host_window_rect(metrics.host_w_dp, metrics.host_h_dp);
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_FINISH_HIDE);
            let _ = SetWindowPos(
                self.overlay_hwnd,
                Some(HWND_TOPMOST),
                host_rect.left,
                host_rect.top,
                host_rect.right - host_rect.left,
                host_rect.bottom - host_rect.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }

        let was_hiding = self.phase == OverlayPhase::Hiding && !monitor_changed && !form_changed;
        let was_visible =
            self.phase == OverlayPhase::Visible && !monitor_changed && !form_changed;
        self.phase = OverlayPhase::Visible;
        self.last_fs_check = Instant::now();
        if !was_visible {
            self.marquee_started_at = Instant::now();
        }

        self.redraw_now();

        if was_visible || !self.config.animations {
            let _ = self.compositor.snap_to_visible();
        } else {
            let _ = self.compositor.animate_in(was_hiding);
        }

        let frame_ms = self.desired_frame_interval_ms();
        self.frame_interval_ms = frame_ms;
        unsafe {
            let _ = SetTimer(Some(self.tray_hwnd), TIMER_FRAME, frame_ms, None);
            if !self.mouse_inside {
                let _ = SetTimer(
                    Some(self.tray_hwnd),
                    TIMER_AUTO_HIDE,
                    self.config.display_duration_ms,
                    None,
                );
            }
        }
    }

    fn desired_frame_interval_ms(&self) -> u32 {
        if self.overlay_content == OverlayContent::VolumeOnly || !self.config.animations {
            return 450;
        }
        if self.timeline_anim.is_gliding() {
            return 16;
        }
        let is_playing = self.current_track.as_ref().is_some_and(|t| t.is_playing);
        let long_text = self
            .current_track
            .as_ref()
            .is_some_and(|t| t.title.len() > 24 || t.artist.len() > 26);
        if is_playing || long_text { 33 } else { 450 }
    }

    fn sync_frame_timer(&mut self) {
        if self.phase == OverlayPhase::Hidden {
            return;
        }
        let want = self.desired_frame_interval_ms();
        if want != self.frame_interval_ms {
            self.frame_interval_ms = want;
            unsafe {
                let _ = SetTimer(Some(self.tray_hwnd), TIMER_FRAME, want, None);
            }
        }
    }

    fn sync_menu_tick_rate(&mut self) {
        if !self.menu_visible {
            self.menu_tick_fast = false;
            return;
        }
        let want_fast = self.config.animations && self.timeline_anim.is_gliding();
        if want_fast != self.menu_tick_fast {
            self.menu_tick_fast = want_fast;
            unsafe {
                let _ = SetTimer(
                    Some(self.tray_hwnd),
                    TIMER_MENU_TICK,
                    if want_fast { 16 } else { 500 },
                    None,
                );
            }
        }
    }

    fn begin_hide(&mut self) {
        if self.phase != OverlayPhase::Visible {
            return;
        }
        if self.mouse_inside && !self.config.click_through {
            return;
        }
        if !self.config.animations {
            self.finish_hide();
            return;
        }
        self.phase = OverlayPhase::Hiding;
        self.hovered_hit = None;
        self.pressed_hit = None;
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE);
        }
        let _ = self.compositor.animate_out();
        unsafe {
            let _ = SetTimer(Some(self.tray_hwnd), TIMER_FINISH_HIDE, 290, None);
        }
    }

    fn finish_hide(&mut self) {
        if self.swipe_tracking {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        self.phase = OverlayPhase::Hidden;
        self.overlay_content = OverlayContent::Media;
        self.active_volume = None;
        self.mouse_inside = false;
        self.tracking_mouse_leave = false;
        self.hovered_hit = None;
        self.pressed_hit = None;
        self.swipe_tracking = false;
        self.swipe_active = false;
        self.swipe_offset_px = 0.0;
        self.swipe_velocity_y = 0.0;
        self.frame_interval_ms = 0;
        self.overlay_wheel_accum = 0;
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_FRAME);
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE);
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_FINISH_HIDE);
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_VOLUME_REVERT);
            let _ = ShowWindow(self.overlay_hwnd, SW_HIDE);
        }
    }

    fn force_hide_immediately(&mut self) {
        self.finish_hide();
    }

    fn on_frame_tick(&mut self) {
        if self.phase == OverlayPhase::Hidden {
            unsafe {
                let _ = KillTimer(Some(self.tray_hwnd), TIMER_FRAME);
            }
            return;
        }

        let now = Instant::now();
        if now.duration_since(self.last_fs_check).as_millis() >= 400 {
            self.last_fs_check = now;
            if is_monitor_fullscreen(self.active_monitor, self.overlay_hwnd) {
                self.force_hide_immediately();
                return;
            }
        }

        // Static standalone VolumeOnly pill doesn't need redundant D2D redraws on fullscreen-poll ticks.
        if self.overlay_content == OverlayContent::VolumeOnly {
            return;
        }

        self.redraw_now();
        self.sync_frame_timer();
    }

    fn recover_graphics_device(&mut self) -> bool {
        if self.compositor.recover_device().is_err() {
            return false;
        }
        self.renderer.invalidate_gpu_cache();
        self.menu_renderer.invalidate_gpu_cache();
        let _ = self.menu_renderer.redraw_shadow();
        true
    }

    fn redraw_now(&mut self) {
        let theme = self.active_theme();
        if self.overlay_content == OverlayContent::VolumeOnly {
            let vol = self
                .active_volume
                .unwrap_or_else(|| self.volume.latest_snapshot());
            let res = self.compositor.draw_ui(|dc, metrics, has_backdrop| {
                self.renderer
                    .render_volume_only(dc, metrics, has_backdrop, vol, &theme)
            });
            if res.is_err() && self.recover_graphics_device() {
                let _ = self.compositor.draw_ui(|dc, metrics, has_backdrop| {
                    self.renderer
                        .render_volume_only(dc, metrics, has_backdrop, vol, &theme)
                });
                if self.menu_visible {
                    let _ = self.redraw_menu_inner();
                }
            }
            return;
        }

        if self.current_track.is_none() {
            return;
        }
        let now = Instant::now();
        let anim_secs = if self.config.animations {
            now.saturating_duration_since(self.marquee_started_at)
                .as_secs_f32()
        } else {
            -1.0
        };
        let interactive = !self.config.click_through;
        let show_time_remaining = self.config.show_time_remaining;
        let stay_secs = self.config.display_duration_ms as f32 / 1000.0;
        let volume_overlay = if self.overlay_content == OverlayContent::MediaWithVolume {
            self.active_volume
        } else {
            None
        };
        let hovered = self.hovered_hit;
        let pressed = self.pressed_hit;
        let target_prog = self
            .current_track
            .as_ref()
            .map(|t| t.timeline.progress(now))
            .unwrap_or(0.0);
        let (display_prog, glide_glow) =
            self.timeline_anim
                .sample(target_prog, self.config.animations, now);
        let tl_render = TimelineRender {
            progress: display_prog,
            glide_glow,
            hovered: interactive && hovered == Some(OverlayHit::ProgressBar),
        };

        let res = {
            let track = self.current_track.as_ref().unwrap();
            self.compositor.draw_ui(|dc, metrics, has_backdrop| {
                self.renderer.render(
                    dc,
                    metrics,
                    has_backdrop,
                    track,
                    &theme,
                    volume_overlay,
                    show_time_remaining,
                    interactive,
                    hovered,
                    pressed,
                    tl_render,
                    anim_secs,
                    stay_secs,
                    now,
                )
            })
        };

        if res.is_err() && self.recover_graphics_device() {
            if let Some(ref track) = self.current_track {
                let _ = self.compositor.draw_ui(|dc, metrics, has_backdrop| {
                    self.renderer.render(
                        dc,
                        metrics,
                        has_backdrop,
                        track,
                        &theme,
                        volume_overlay,
                        show_time_remaining,
                        interactive,
                        hovered,
                        pressed,
                        tl_render,
                        anim_secs,
                        stay_secs,
                        now,
                    )
                });
            }
            if self.menu_visible {
                let _ = self.redraw_menu_inner();
            }
        }
    }

    fn show_menu_window(&mut self) {
        self.themes = load_all_themes();
        self.autostart_enabled = autostart::is_enabled();
        let mon = monitor_at_cursor();
        let theme = self.active_theme();
        let _ = self.menu_renderer.update_for_theme_and_dpi(mon.dpi, &theme);
        let rect = self.menu_renderer.metrics.centered_rect(mon);
        self.menu_visible = true;
        self.menu_hovered = None;
        self.menu_pressed = None;
        self.menu_wheel_accum = 0;
        self.menu_tick_fast = self.config.animations && self.timeline_anim.is_gliding();
        self.redraw_menu();

        unsafe {
            let _ = SetWindowPos(
                self.menu_hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(self.menu_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.menu_hwnd);
            let _ = SetTimer(
                Some(self.tray_hwnd),
                TIMER_MENU_TICK,
                if self.menu_tick_fast { 16 } else { 500 },
                None,
            );
        }
    }

    fn hide_menu_window(&mut self) {
        self.menu_visible = false;
        self.menu_tracking_leave = false;
        self.menu_hovered = None;
        self.menu_pressed = None;
        self.menu_tick_fast = false;
        self.menu_wheel_accum = 0;
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_MENU_TICK);
            let _ = ShowWindow(self.menu_hwnd, SW_HIDE);
        }
    }

    fn toggle_menu_window(&mut self) {
        if self.menu_visible {
            self.hide_menu_window();
        } else {
            self.show_menu_window();
        }
    }

    fn redraw_menu(&mut self) {
        if self.redraw_menu_inner().is_err() && self.recover_graphics_device() {
            let _ = self.redraw_menu_inner();
        }
    }

    fn redraw_menu_inner(&mut self) -> Result<()> {
        let now = Instant::now();
        let theme = self.active_theme();
        let update_status = self.updater.status();
        let target_prog = self
            .current_track
            .as_ref()
            .map(|t| t.timeline.progress(now))
            .unwrap_or(0.0);
        let (display_prog, glide_glow) =
            self.timeline_anim
                .sample(target_prog, self.config.animations, now);
        let tl_render = TimelineRender {
            progress: display_prog,
            glide_glow,
            hovered: self.menu_hovered == Some(MenuHit::ProgressBar),
        };
        self.menu_renderer.render(
            self.current_track.as_ref(),
            &self.config,
            &theme,
            self.autostart_enabled,
            &update_status,
            self.menu_hovered,
            self.menu_pressed,
            tl_render,
            now,
        )
    }

    fn apply_click_through_style(&mut self) {
        unsafe {
            let raw = GetWindowLongPtrW(self.overlay_hwnd, GWL_EXSTYLE);
            if raw != 0 {
                let mut ex = raw as u32;
                if self.config.click_through {
                    ex |= WS_EX_TRANSPARENT.0;
                    self.mouse_inside = false;
                    self.hovered_hit = None;
                    self.pressed_hit = None;
                } else {
                    ex &= !WS_EX_TRANSPARENT.0;
                }
                SetWindowLongPtrW(self.overlay_hwnd, GWL_EXSTYLE, ex as isize);
                let _ = SetWindowPos(
                    self.overlay_hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }

        let theme = self.active_theme();
        let metrics = if self.overlay_content == OverlayContent::VolumeOnly {
            LayoutMetrics::compute_volume_pill(
                self.active_monitor.dpi,
                self.config.top_margin_dp,
                &theme,
            )
        } else {
            LayoutMetrics::compute(
                self.active_monitor.dpi,
                self.config.top_margin_dp,
                !self.config.click_through,
                &theme,
            )
        };
        let _ = self
            .compositor
            .update_layout(metrics, theme.blur_radius, theme.corner_radius);
        let host_rect = self
            .active_monitor
            .host_window_rect(metrics.host_w_dp, metrics.host_h_dp);
        unsafe {
            let _ = SetWindowPos(
                self.overlay_hwnd,
                Some(HWND_TOPMOST),
                host_rect.left,
                host_rect.top,
                host_rect.right - host_rect.left,
                host_rect.bottom - host_rect.top,
                SWP_NOACTIVATE,
            );
        }
        if self.phase == OverlayPhase::Visible {
            let _ = self.compositor.snap_to_visible();
            self.redraw_now();
        }
    }

    fn handle_tray_command(&mut self, cmd_id: u32) {
        match cmd_id {
            CMD_OPEN_MENU => self.show_menu_window(),
            CMD_PREVIEW => self.media.request_preview(),
            CMD_SPOTIFY_ONLY => {
                self.config.spotify_only = !self.config.spotify_only;
                let _ = self.config.save();
                self.media.set_spotify_only(self.config.spotify_only);
            }
            CMD_VOLUME_OSD => {
                self.config.replace_volume_osd = !self.config.replace_volume_osd;
                let _ = self.config.save();
                self.sync_volume_hook();
            }
            CMD_CLICK_THROUGH => {
                self.config.click_through = !self.config.click_through;
                let _ = self.config.save();
                self.apply_click_through_style();
                if !self.config.click_through {
                    self.media.request_preview();
                }
            }
            CMD_ANIMATIONS => {
                self.config.animations = !self.config.animations;
                let _ = self.config.save();
                if self.phase == OverlayPhase::Visible {
                    let frame_ms = self.desired_frame_interval_ms();
                    unsafe {
                        let _ = SetTimer(Some(self.tray_hwnd), TIMER_FRAME, frame_ms, None);
                    }
                    self.redraw_now();
                }
            }
            CMD_TIME_REMAINING => {
                self.config.show_time_remaining = !self.config.show_time_remaining;
                let _ = self.config.save();
                if self.phase == OverlayPhase::Visible {
                    self.redraw_now();
                }
            }
            CMD_PAUSED => self.toggle_paused(),
            CMD_AUTOSTART => {
                let target = !self.autostart_enabled;
                if autostart::set_enabled(target) {
                    self.autostart_enabled = target;
                }
            }
            CMD_AUTO_UPDATE => {
                self.config.auto_update = !self.config.auto_update;
                let _ = self.config.save();
                if self.config.auto_update && matches!(self.updater.status(), UpdateStatus::Idle) {
                    self.updater.check_now(true);
                }
            }
            CMD_CHECK_UPDATE => self.trigger_manual_update_action(),
            CMD_OPEN_CONFIG => self.open_config_file(),
            CMD_OPEN_THEMES => self.open_themes_folder(),
            CMD_RELOAD_CONFIG => {
                let old_spotify = self.config.spotify_only;
                let old_ct = self.config.click_through;
                self.config = Config::load();
                self.themes = load_all_themes();
                self.autostart_enabled = autostart::is_enabled();
                let theme = self.active_theme();
                if self.config.spotify_only != old_spotify {
                    self.media.set_spotify_only(self.config.spotify_only);
                }
                self.sync_volume_hook();
                let tip = self.current_tooltip();
                self.tray.set_paused_visual(self.config.paused, &tip);
                if self.config.click_through != old_ct {
                    self.apply_click_through_style();
                }
                let _ = self
                    .menu_renderer
                    .update_for_theme_and_dpi(self.menu_renderer.metrics.dpi, &theme);
                self.trigger_flyin(true);
            }
            CMD_QUIT => unsafe {
                PostQuitMessage(0);
            },
            id if id >= CMD_THEME_BASE && (id - CMD_THEME_BASE) < 64 => {
                let idx = (id - CMD_THEME_BASE) as usize;
                if let Some(t) = self.themes.get(idx) {
                    let tid = t.id.clone();
                    self.select_theme_by_id(&tid);
                }
            }
            id if id >= CMD_DURATION_BASE
                && ((id - CMD_DURATION_BASE) as usize) < DURATION_PRESETS_MS.len() =>
            {
                let idx = (id - CMD_DURATION_BASE) as usize;
                self.set_duration_ms(DURATION_PRESETS_MS[idx]);
                self.media.request_preview();
            }
            _ => {}
        }
        if self.menu_visible {
            self.redraw_menu();
        }
    }

    fn handle_menu_click(&mut self, zone: MenuHit, card_x: f32) {
        match zone {
            MenuHit::BtnMinimize | MenuHit::BtnClose => {
                self.hide_menu_window();
                return;
            }
            MenuHit::PausedBadge => self.toggle_paused(),
            MenuHit::MediaPrev => self.media.skip_previous(),
            MenuHit::MediaPlayPause => self.media.toggle_play_pause(),
            MenuHit::MediaNext => self.media.skip_next(),
            MenuHit::OpenTrack => {
                self.open_current_track_in_spotify();
                return;
            }
            MenuHit::ProgressBar => {
                let frac = MenuWindowRenderer::progress_fraction_at(card_x);
                self.seek_track_to_fraction(frac);
                return;
            }
            MenuHit::ThemePrev => {
                self.cycle_theme(-1);
                return;
            }
            MenuHit::ThemeNext => {
                self.cycle_theme(1);
                return;
            }
            MenuHit::DurationPrev => {
                self.step_duration(-1);
                return;
            }
            MenuHit::DurationNext => {
                self.step_duration(1);
                return;
            }
            MenuHit::ToggleSpotifyOnly => {
                self.config.spotify_only = !self.config.spotify_only;
                let _ = self.config.save();
                self.media.set_spotify_only(self.config.spotify_only);
            }
            MenuHit::ToggleVolumeOsd => {
                self.config.replace_volume_osd = !self.config.replace_volume_osd;
                let _ = self.config.save();
                self.sync_volume_hook();
            }
            MenuHit::ToggleClickThrough => {
                self.config.click_through = !self.config.click_through;
                let _ = self.config.save();
                self.apply_click_through_style();
                if !self.config.click_through {
                    self.media.request_preview();
                }
            }
            MenuHit::ToggleAnimations => {
                self.config.animations = !self.config.animations;
                let _ = self.config.save();
                if self.phase == OverlayPhase::Visible {
                    let frame_ms = self.desired_frame_interval_ms();
                    unsafe {
                        let _ = SetTimer(Some(self.tray_hwnd), TIMER_FRAME, frame_ms, None);
                    }
                    self.redraw_now();
                }
            }
            MenuHit::ToggleTimeRemaining => {
                self.config.show_time_remaining = !self.config.show_time_remaining;
                let _ = self.config.save();
                if self.phase == OverlayPhase::Visible {
                    self.redraw_now();
                }
            }
            MenuHit::ToggleAutostart => {
                let target = !self.autostart_enabled;
                if autostart::set_enabled(target) {
                    self.autostart_enabled = target;
                }
            }
            MenuHit::ToggleAutoUpdate => {
                self.config.auto_update = !self.config.auto_update;
                let _ = self.config.save();
                if self.config.auto_update && matches!(self.updater.status(), UpdateStatus::Idle) {
                    self.updater.check_now(true);
                }
            }
            MenuHit::ActionPreview => {
                self.media.request_preview();
            }
            MenuHit::ActionThemesFolder => {
                self.open_themes_folder();
            }
            MenuHit::ActionUpdate => {
                self.trigger_manual_update_action();
                return;
            }
            MenuHit::ActionQuit => {
                unsafe { PostQuitMessage(0) };
                return;
            }
            MenuHit::TitleDrag => return,
        }
        if self.menu_visible {
            self.redraw_menu();
        }
    }

    fn build_tray_menu_state(&mut self) -> OwnedTrayMenuState {
        self.themes = load_all_themes();
        self.autostart_enabled = autostart::is_enabled();
        let status_line = match self.current_track {
            Some(ref t) if !t.artist.is_empty() => format!("{} — {}", t.title, t.artist),
            Some(ref t) => t.title.clone(),
            None => {
                if self.config.spotify_only {
                    "Gliss · Waiting for Spotify".to_string()
                } else {
                    "Gliss · Waiting for media".to_string()
                }
            }
        };
        let themes: Vec<(String, String)> = self
            .themes
            .iter()
            .map(|t| (t.id.clone(), t.name.clone()))
            .collect();
        let update_menu_label = match self.updater.status() {
            UpdateStatus::Available(info) => format!("Install Update ({})", info.tag),
            UpdateStatus::Checking => "Checking for Updates...".to_string(),
            UpdateStatus::Downloading(tag) => format!("Downloading {}...", tag),
            UpdateStatus::Installing(tag) => format!("Installing {}...", tag),
            UpdateStatus::UpToDate => format!("Up to Date (v{})", env!("CARGO_PKG_VERSION")),
            UpdateStatus::Error(_) => "Update Failed · Retry".to_string(),
            UpdateStatus::Idle => "Check for Updates".to_string(),
        };
        OwnedTrayMenuState {
            hwnd: self.tray_hwnd,
            status_line,
            spotify_only: self.config.spotify_only,
            replace_volume_osd: self.config.replace_volume_osd,
            click_through: self.config.click_through,
            animations: self.config.animations,
            show_time_remaining: self.config.show_time_remaining,
            paused: self.config.paused,
            autostart: self.autostart_enabled,
            auto_update: self.config.auto_update,
            display_duration_ms: self.config.display_duration_ms,
            update_menu_label,
            active_theme_id: self.config.theme.clone(),
            themes,
        }
    }

    fn client_point_to_pill_dp(&self, client_x: i32, client_y: i32) -> Option<(f32, f32)> {
        let (l, t, r, b) = self.compositor.pill_rect_in_client_px();
        if client_x < l || client_x > r || client_y < t || client_y > b {
            return None;
        }
        let s = self.compositor.metrics.scale;
        Some(((client_x - l) as f32 / s, (client_y - t) as f32 / s))
    }

    fn overlay_hit_rects(&self) -> OverlayHitRects {
        let theme = self.active_theme();
        OverlayHitRects::for_layout(
            self.compositor.metrics,
            &theme,
            !self.config.click_through,
            self.config.show_time_remaining,
        )
    }

    fn hit_test_overlay(&self, client_x: i32, client_y: i32) -> Option<(OverlayHit, f32)> {
        if self.overlay_content == OverlayContent::VolumeOnly {
            return None;
        }
        let has_timeline = self
            .current_track
            .as_ref()
            .is_some_and(|t| t.timeline.has_duration());
        let has_vol = self.overlay_content == OverlayContent::MediaWithVolume;
        let rects = self.overlay_hit_rects();
        self.client_point_to_pill_dp(client_x, client_y)
            .and_then(|(x, y)| rects.hit_test(x, y, has_timeline, has_vol).map(|h| (h, x)))
    }

    fn on_overlay_mouse_move(&mut self, client_x: i32, client_y: i32) {
        if self.config.click_through || self.phase != OverlayPhase::Visible {
            return;
        }
        if self.swipe_tracking {
            let mut pt = POINT { x: client_x, y: client_y };
            let _ = unsafe { ClientToScreen(self.overlay_hwnd, &mut pt) };
            let now = Instant::now();
            let dt = now.saturating_duration_since(self.swipe_last_time).as_secs_f32();
            if dt >= 0.001 {
                let inst_vel = (pt.y - self.swipe_last_screen_y) as f32 / dt;
                self.swipe_velocity_y = self.swipe_velocity_y * 0.45 + inst_vel * 0.55;
                self.swipe_last_screen_y = pt.y;
                self.swipe_last_time = now;
            }
            let dy = pt.y - self.swipe_start_screen_y;
            let engage_px = (6.0 * self.compositor.metrics.scale).round() as i32;
            if !self.swipe_active && dy <= -engage_px {
                self.swipe_active = true;
                self.pressed_hit = None;
                self.hovered_hit = None;
                unsafe {
                    let _ = KillTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE);
                }
                self.redraw_now();
            }
            if self.swipe_active {
                let offset_px = compute_swipe_visual_offset(dy, self.compositor.metrics.scale);
                self.swipe_offset_px = offset_px;
                let _ = self.compositor.set_swipe_offset(offset_px);
                return;
            }
        }
        if !self.tracking_mouse_leave {
            self.tracking_mouse_leave = true;
            unsafe {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.overlay_hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
        }
        if !self.mouse_inside {
            self.mouse_inside = true;
            unsafe {
                let _ = KillTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE);
            }
        }

        let new_hover = self.hit_test_overlay(client_x, client_y).map(|(h, _)| h);
        if new_hover != self.hovered_hit {
            self.hovered_hit = new_hover;
            self.redraw_now();
        }
    }

    fn on_overlay_mouse_leave(&mut self) {
        self.tracking_mouse_leave = false;
        if self.swipe_tracking {
            return;
        }
        self.mouse_inside = false;
        self.hovered_hit = None;
        self.pressed_hit = None;
        self.overlay_wheel_accum = 0;
        if self.phase == OverlayPhase::Visible {
            self.redraw_now();
            unsafe {
                let _ = SetTimer(
                    Some(self.tray_hwnd),
                    TIMER_AUTO_HIDE,
                    self.config.display_duration_ms.min(2000),
                    None,
                );
            }
        }
    }

    fn on_overlay_lbutton_down(&mut self, client_x: i32, client_y: i32) {
        if self.config.click_through || self.phase != OverlayPhase::Visible {
            return;
        }
        let mut pt = POINT { x: client_x, y: client_y };
        let _ = unsafe { ClientToScreen(self.overlay_hwnd, &mut pt) };
        self.swipe_tracking = true;
        self.swipe_active = false;
        self.swipe_start_screen_y = pt.y;
        self.swipe_last_screen_y = pt.y;
        self.swipe_last_time = Instant::now();
        self.swipe_velocity_y = 0.0;
        self.swipe_offset_px = 0.0;
        unsafe {
            let _ = SetCapture(self.overlay_hwnd);
        }

        if self.overlay_content != OverlayContent::VolumeOnly {
            self.pressed_hit = self.hit_test_overlay(client_x, client_y).map(|(h, _)| h);
            if self.pressed_hit.is_some() {
                self.redraw_now();
            }
        }
    }

    fn on_overlay_lbutton_up(&mut self, client_x: i32, client_y: i32) {
        if self.swipe_tracking {
            self.swipe_tracking = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            if self.swipe_active {
                self.swipe_active = false;
                let offset = self.swipe_offset_px;
                let vel = self.swipe_velocity_y;
                self.swipe_offset_px = 0.0;
                self.swipe_velocity_y = 0.0;

                if should_dismiss_swipe(
                    offset,
                    vel,
                    self.compositor.metrics.pill_h_px,
                    self.compositor.metrics.scale,
                ) {
                    self.dismiss_from_swipe(offset);
                } else {
                    self.snap_back_from_swipe(client_x, client_y);
                }
                return;
            }
        }

        if self.config.click_through
            || self.phase != OverlayPhase::Visible
            || self.overlay_content == OverlayContent::VolumeOnly
        {
            return;
        }
        let target = self.hit_test_overlay(client_x, client_y);
        let fired = self.pressed_hit.take();
        if let Some(hit_zone) = fired
            && let Some((rel_zone, x_dp)) = target
            && hit_zone == rel_zone
        {
            match hit_zone {
                OverlayHit::Prev => self.media.skip_previous(),
                OverlayHit::PlayPause => self.media.toggle_play_pause(),
                OverlayHit::Next => self.media.skip_next(),
                OverlayHit::OpenTrack => self.open_current_track_in_spotify(),
                OverlayHit::ProgressBar => {
                    let frac = self.overlay_hit_rects().progress_fraction_at(x_dp);
                    self.seek_track_to_fraction(frac);
                    return;
                }
            }
        }
        self.redraw_now();
    }

    fn on_overlay_capture_changed(&mut self) {
        if !self.swipe_tracking {
            return;
        }
        let was_active = self.swipe_active;
        self.swipe_tracking = false;
        self.swipe_active = false;
        self.swipe_offset_px = 0.0;
        self.swipe_velocity_y = 0.0;
        self.pressed_hit = None;
        if was_active && self.phase == OverlayPhase::Visible {
            if self.config.animations {
                let _ = self.compositor.animate_swipe_snap_back();
            } else {
                let _ = self.compositor.snap_to_visible();
            }
        }
    }

    fn dismiss_from_swipe(&mut self, current_offset_px: f32) {
        if self.phase != OverlayPhase::Visible {
            return;
        }
        if !self.config.animations {
            self.finish_hide();
            return;
        }
        self.phase = OverlayPhase::Hiding;
        self.mouse_inside = false;
        self.hovered_hit = None;
        self.pressed_hit = None;
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE);
        }
        let dur_ms = self
            .compositor
            .animate_swipe_dismiss(current_offset_px)
            .unwrap_or(190);
        unsafe {
            let _ = SetTimer(Some(self.tray_hwnd), TIMER_FINISH_HIDE, dur_ms + 25, None);
        }
    }

    fn snap_back_from_swipe(&mut self, client_x: i32, client_y: i32) {
        if self.phase != OverlayPhase::Visible {
            return;
        }
        if self.config.animations {
            let _ = self.compositor.animate_swipe_snap_back();
        } else {
            let _ = self.compositor.snap_to_visible();
        }
        let still_inside = self.client_point_to_pill_dp(client_x, client_y).is_some();
        self.mouse_inside = still_inside;
        if !still_inside {
            self.hovered_hit = None;
            unsafe {
                let _ = SetTimer(
                    Some(self.tray_hwnd),
                    TIMER_AUTO_HIDE,
                    self.config.display_duration_ms.min(2000),
                    None,
                );
            }
        }
    }

    fn on_overlay_wheel(&mut self, screen_x: i32, screen_y: i32, delta: i16) {
        if self.config.click_through || self.phase != OverlayPhase::Visible {
            return;
        }
        self.overlay_wheel_accum = self.overlay_wheel_accum.saturating_add(delta as i32);
        let steps = self.overlay_wheel_accum / 120;
        if steps == 0 {
            return;
        }
        self.overlay_wheel_accum -= steps * 120;

        let mut pt = POINT { x: screen_x, y: screen_y };
        let _ = unsafe { ScreenToClient(self.overlay_hwnd, &mut pt) };
        let over_progress = self
            .hit_test_overlay(pt.x, pt.y)
            .is_some_and(|(h, _)| h == OverlayHit::ProgressBar);

        if over_progress {
            self.seek_track_by_delta(steps as f64 * 5.0);
        } else {
            self.adjust_volume_by_wheel(steps);
        }
    }

    fn on_menu_wheel(&mut self, screen_x: i32, screen_y: i32, delta: i16) {
        self.menu_wheel_accum = self.menu_wheel_accum.saturating_add(delta as i32);
        let steps = self.menu_wheel_accum / 120;
        if steps == 0 {
            return;
        }
        self.menu_wheel_accum -= steps * 120;

        let mut pt = POINT { x: screen_x, y: screen_y };
        let _ = unsafe { ScreenToClient(self.menu_hwnd, &mut pt) };
        let Some((dx, dy)) = self.menu_renderer.client_to_card_dp(pt.x, pt.y) else {
            return;
        };
        if !MenuWindowRenderer::is_in_now_playing_card(dx, dy) {
            return;
        }
        let has_track = self.current_track.is_some();
        let has_tl = self
            .current_track
            .as_ref()
            .is_some_and(|t| t.timeline.has_duration());
        let hit = MenuWindowRenderer::hit_test_card_dp(dx, dy, self.config.paused, has_track, has_tl);
        if hit == Some(MenuHit::ProgressBar) {
            self.seek_track_by_delta(steps as f64 * 5.0);
        } else {
            self.adjust_volume_by_wheel(steps);
        }
    }
}

fn spotify_uri_scheme_installed() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            w!("spotify"),
            Some(0),
            KEY_QUERY_VALUE,
            &mut hkey,
        )
        .is_ok()
        {
            let _ = RegCloseKey(hkey);
            return true;
        }
        false
    }
}

fn build_spotify_track_uri(track: &TrackSnapshot, has_desktop_scheme: bool) -> String {
    let title = track.title.trim();
    let artist = if !track.primary_artist.trim().is_empty() {
        track.primary_artist.trim()
    } else {
        track.artist.trim()
    };
    let raw_query = match (title.is_empty(), artist.is_empty()) {
        (false, false) => format!("{title} {artist}"),
        (false, true) => title.to_string(),
        (true, false) => artist.to_string(),
        (true, true) => String::new(),
    };
    let capped: String = raw_query.chars().take(120).collect();
    let encoded = percent_encode_uri_component(&capped);
    if has_desktop_scheme {
        if encoded.is_empty() {
            "spotify:".to_string()
        } else {
            format!("spotify:search:{encoded}")
        }
    } else if encoded.is_empty() {
        "https://open.spotify.com/".to_string()
    } else {
        format!("https://open.spotify.com/search/{encoded}")
    }
}

/// Opens a strictly validated `spotify:` or `https://open.spotify.com/` URI off the UI thread.
fn spawn_shell_open_uri(uri: String) {
    let allowed = uri.starts_with("spotify:") || uri.starts_with("https://open.spotify.com/");
    if !allowed
        || uri.bytes().any(|b| {
            !(b.is_ascii_alphanumeric() || matches!(b, b':' | b'/' | b'.' | b'%' | b'-' | b'_' | b'~'))
        })
    {
        return;
    }
    let _ = thread::Builder::new().name("gliss-uri".into()).spawn(move || {
        let wide: Vec<u16> = uri.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    });
}

/// Runs ShellExecuteW off the UI thread with proper UTF-16 `OsStrExt::encode_wide`.
fn spawn_shell_open(path: PathBuf, explore_dir: bool) {
    let _ = thread::Builder::new().name("gliss-open".into()).spawn(move || {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let verb = if explore_dir { w!("explore") } else { w!("open") };
        unsafe {
            ShellExecuteW(
                None,
                verb,
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    });
}

fn format_tooltip(track: &TrackSnapshot) -> String {
    let icon = if track.is_playing { "▶" } else { "⏸" };
    if track.artist.is_empty() {
        format!("Gliss · {} {}", icon, track.title)
    } else {
        format!("Gliss · {} {} — {}", icon, track.title, track.artist)
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Prepare modal tray popup state OUTSIDE APP borrow so messages keep flowing while open.
    let mut pending_tray_menu: Option<OwnedTrayMenuState> = None;

    let handled = APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(app) = borrow.as_mut() else {
            return None;
        };

        if msg == app.taskbar_created_msg && app.taskbar_created_msg != 0 {
            let tip = app.current_tooltip();
            app.tray.recreate_after_explorer_restart(&tip);
            return Some(LRESULT(0));
        }

        match msg {
            WM_APP_MEDIA_EVENT => {
                app.handle_media_events();
                Some(LRESULT(0))
            }
            WM_APP_META_EVENT => {
                app.handle_meta_event();
                Some(LRESULT(0))
            }
            WM_APP_VOLUME_KEY => {
                app.volume.handle_swallowed_vk(wparam.0 as u32);
                Some(LRESULT(0))
            }
            WM_APP_VOLUME_EVENT => {
                app.handle_volume_events();
                Some(LRESULT(0))
            }
            WM_APP_UPDATE_EVENT => {
                app.handle_update_event();
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                match mouse_msg {
                    WM_RBUTTONUP => {
                        pending_tray_menu = Some(app.build_tray_menu_state());
                    }
                    WM_LBUTTONUP => app.toggle_menu_window(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_APP_EXTERNAL_PREVIEW => {
                app.media.request_preview();
                Some(LRESULT(0))
            }
            WM_APP_EXTERNAL_MENU => {
                app.show_menu_window();
                Some(LRESULT(0))
            }
            WM_APP_EXTERNAL_QUIT => {
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_FRAME => app.on_frame_tick(),
                    TIMER_AUTO_HIDE => app.begin_hide(),
                    TIMER_FINISH_HIDE => app.finish_hide(),
                    TIMER_MENU_TICK => {
                        if app.menu_visible
                            && (app.timeline_anim.is_gliding()
                                || app.current_track.as_ref().is_some_and(|t| t.is_playing))
                        {
                            app.redraw_menu();
                            app.sync_menu_tick_rate();
                        }
                    }
                    TIMER_UPDATE_INIT => {
                        unsafe {
                            let _ = KillTimer(Some(app.tray_hwnd), TIMER_UPDATE_INIT);
                        }
                        if app.config.auto_update {
                            app.updater.check_now(true);
                        }
                    }
                    TIMER_UPDATE_PERIODIC => {
                        if app.config.auto_update {
                            if app.updater.available_release().is_some() {
                                app.maybe_run_deferred_auto_update();
                            } else {
                                app.updater.check_now(true);
                            }
                        }
                    }
                    TIMER_VOLUME_REVERT => {
                        unsafe {
                            let _ = KillTimer(Some(app.tray_hwnd), TIMER_VOLUME_REVERT);
                        }
                        if app.overlay_content == OverlayContent::MediaWithVolume {
                            app.overlay_content = OverlayContent::Media;
                            app.active_volume = None;
                            if app.phase == OverlayPhase::Visible {
                                app.redraw_now();
                            }
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                // Only rebuild tray icon & accent cache on Windows theme/color changes.
                let is_color_set = if lparam.0 != 0 {
                    let s = unsafe { PCWSTR(lparam.0 as *const u16).to_string().unwrap_or_default() };
                    s.eq_ignore_ascii_case("ImmersiveColorSet")
                } else {
                    false
                };
                if is_color_set {
                    invalidate_windows_accent_cache();
                    let tip = app.current_tooltip();
                    app.tray.refresh_theme(&tip);
                    if app.menu_visible {
                        app.redraw_menu();
                    }
                    if app.phase == OverlayPhase::Visible {
                        app.redraw_now();
                    }
                }
                Some(LRESULT(0))
            }
            WM_DWMCOLORIZATIONCOLORCHANGED | WM_DISPLAYCHANGE => {
                invalidate_windows_accent_cache();
                let tip = app.current_tooltip();
                app.tray.refresh_theme(&tip);
                if app.menu_visible {
                    app.redraw_menu();
                }
                if app.phase == OverlayPhase::Visible {
                    app.redraw_now();
                }
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    // Execute modal TrackPopupMenuEx strictly OUTSIDE APP borrow!
    if let Some(menu_state) = pending_tray_menu {
        if let Some(cmd_id) = TrayIcon::show_context_menu_blocking(&menu_state) {
            APP.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut()
                    && let Some(app) = borrow.as_mut()
                {
                    app.handle_tray_command(cmd_id);
                }
            });
        }
        return LRESULT(0);
    }

    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if !matches!(
        msg,
        WM_MOUSEACTIVATE
            | WM_NCHITTEST
            | WM_SETCURSOR
            | WM_MOUSEMOVE
            | WM_MOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_CAPTURECHANGED
            | WM_MOUSEWHEEL
    ) {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let handled = APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(app) = borrow.as_mut() else {
            return None;
        };

        match msg {
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_NCHITTEST => {
                if app.config.click_through || app.phase != OverlayPhase::Visible {
                    return Some(LRESULT(HTTRANSPARENT as isize));
                }
                let (sx, sy) = lparam_xy(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
                if app.client_point_to_pill_dp(pt.x, pt.y).is_some() {
                    Some(LRESULT(HTCLIENT as isize))
                } else {
                    Some(LRESULT(HTTRANSPARENT as isize))
                }
            }
            WM_SETCURSOR => {
                let hit_code = (lparam.0 & 0xFFFF) as u32;
                if hit_code == HTCLIENT {
                    let cur = if app.hovered_hit.is_some() {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    };
                    unsafe {
                        if let Ok(c) = LoadCursorW(None, cur) {
                            SetCursor(Some(c));
                        }
                    }
                    return Some(LRESULT(1));
                }
                None
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(lparam);
                app.on_overlay_mouse_move(x, y);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                app.on_overlay_mouse_leave();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lparam);
                app.on_overlay_lbutton_down(x, y);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_xy(lparam);
                app.on_overlay_lbutton_up(x, y);
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                app.on_overlay_capture_changed();
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                let (sx, sy) = lparam_xy(lparam);
                app.on_overlay_wheel(sx, sy, delta);
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

unsafe extern "system" fn menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if !matches!(
        msg,
        WM_CLOSE
            | WM_DPICHANGED
            | WM_NCHITTEST
            | WM_SETCURSOR
            | WM_MOUSEMOVE
            | WM_MOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_MOUSEWHEEL
            | WM_KEYDOWN
    ) {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let mut start_drag = false;

    let handled = APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(app) = borrow.as_mut() else {
            return None;
        };

        match msg {
            WM_CLOSE => {
                // Alt+F4 hides cleanly instead of destroying menu_hwnd permanently.
                app.hide_menu_window();
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as u32;
                let theme = app.active_theme();
                if new_dpi >= 96 && app.menu_renderer.update_for_theme_and_dpi(new_dpi, &theme).is_ok() {
                    let m = app.menu_renderer.metrics;
                    let (left, top) = if lparam.0 != 0 {
                        let suggested = unsafe { &*(lparam.0 as *const RECT) };
                        (suggested.left, suggested.top)
                    } else {
                        let r = m.centered_rect(monitor_at_cursor());
                        (r.left, r.top)
                    };
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            left,
                            top,
                            m.host_w_px.round() as i32,
                            m.host_h_px.round() as i32,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    app.redraw_menu();
                }
                Some(LRESULT(0))
            }
            WM_NCHITTEST => {
                let (sx, sy) = lparam_xy(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
                if app.menu_renderer.client_to_card_dp(pt.x, pt.y).is_some() {
                    Some(LRESULT(HTCLIENT as isize))
                } else {
                    Some(LRESULT(HTTRANSPARENT as isize))
                }
            }
            WM_SETCURSOR => {
                let hit_code = (lparam.0 & 0xFFFF) as u32;
                if hit_code == HTCLIENT {
                    let cur = match app.menu_hovered {
                        Some(MenuHit::TitleDrag) | None => IDC_ARROW,
                        Some(_) => IDC_HAND,
                    };
                    unsafe {
                        if let Ok(c) = LoadCursorW(None, cur) {
                            SetCursor(Some(c));
                        }
                    }
                    return Some(LRESULT(1));
                }
                None
            }
            WM_MOUSEMOVE => {
                if !app.menu_tracking_leave {
                    app.menu_tracking_leave = true;
                    unsafe {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                let (x, y) = lparam_xy(lparam);
                let paused = app.config.paused;
                let has_track = app.current_track.is_some();
                let has_tl = app
                    .current_track
                    .as_ref()
                    .is_some_and(|t| t.timeline.has_duration());
                let zone = app
                    .menu_renderer
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| {
                        MenuWindowRenderer::hit_test_card_dp(dx, dy, paused, has_track, has_tl)
                    });
                if zone != app.menu_hovered {
                    app.menu_hovered = zone;
                    app.redraw_menu();
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                app.menu_tracking_leave = false;
                app.menu_hovered = None;
                app.menu_pressed = None;
                app.menu_wheel_accum = 0;
                app.redraw_menu();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lparam);
                let paused = app.config.paused;
                let has_track = app.current_track.is_some();
                let has_tl = app
                    .current_track
                    .as_ref()
                    .is_some_and(|t| t.timeline.has_duration());
                let zone = app
                    .menu_renderer
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| {
                        MenuWindowRenderer::hit_test_card_dp(dx, dy, paused, has_track, has_tl)
                    });
                if zone == Some(MenuHit::TitleDrag) {
                    start_drag = true;
                } else {
                    app.menu_pressed = zone;
                    app.redraw_menu();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_xy(lparam);
                let paused = app.config.paused;
                let has_track = app.current_track.is_some();
                let has_tl = app
                    .current_track
                    .as_ref()
                    .is_some_and(|t| t.timeline.has_duration());
                let hit_info = app.menu_renderer.client_to_card_dp(x, y).and_then(|(dx, dy)| {
                    MenuWindowRenderer::hit_test_card_dp(dx, dy, paused, has_track, has_tl)
                        .map(|z| (z, dx))
                });
                if let Some(pressed) = app.menu_pressed.take()
                    && let Some((zone, card_x)) = hit_info
                    && pressed == zone
                {
                    app.handle_menu_click(pressed, card_x);
                } else {
                    app.redraw_menu();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                let (sx, sy) = lparam_xy(lparam);
                app.on_menu_wheel(sx, sy, delta);
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if wparam.0 as u16 == VK_ESCAPE.0 {
                    app.hide_menu_window();
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    if start_drag {
        unsafe {
            let _ = ReleaseCapture();
            SendMessageW(
                hwnd,
                WM_NCLBUTTONDOWN,
                Some(WPARAM(HTCAPTION_WPARAM)),
                Some(LPARAM(0)),
            );
        }
        return LRESULT(0);
    }

    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

fn compute_swipe_visual_offset(dy_px: i32, scale: f32) -> f32 {
    if dy_px <= 0 {
        dy_px as f32
    } else {
        // Gentle downward rubber-band resistance if pulled slightly past resting position.
        ((dy_px as f32).sqrt() * 2.0 * scale.min(1.5)).min(8.0 * scale)
    }
}

fn should_dismiss_swipe(offset_px: f32, velocity_y: f32, pill_h_px: f32, scale: f32) -> bool {
    let dist_threshold = pill_h_px * 0.28;
    let flick_vel = -260.0 * scale;
    let min_flick_dist = 6.0 * scale;
    offset_px <= -dist_threshold || (velocity_y <= flick_vel && offset_px <= -min_flick_dist)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_safe_spotify_desktop_and_web_uris() {
        let mut snap = TrackSnapshot::sample_preview();
        snap.title = "Exit 2.0".into();
        snap.primary_artist = "Lil Lano".into();
        snap.artist = "Lil Lano, Trippie Boi".into();

        assert_eq!(
            build_spotify_track_uri(&snap, true),
            "spotify:search:Exit%202.0%20Lil%20Lano"
        );
        assert_eq!(
            build_spotify_track_uri(&snap, false),
            "https://open.spotify.com/search/Exit%202.0%20Lil%20Lano"
        );
    }

    #[test]
    fn swipe_dismiss_thresholds_feel_responsive() {
        // Dragging past 28% of a 68px pill (~19px) dismisses even at zero velocity.
        assert!(should_dismiss_swipe(-22.0, 0.0, 68.0, 1.0));
        // Small slow drag snaps back instead of dismissing accidentally.
        assert!(!should_dismiss_swipe(-10.0, -80.0, 68.0, 1.0));
        // Quick upward flick dismisses effortlessly even on short travel.
        assert!(should_dismiss_swipe(-9.0, -340.0, 68.0, 1.0));
        // Downward pull has soft rubber-band clamping.
        let rb = compute_swipe_visual_offset(40, 1.0);
        assert!(rb > 0.0 && rb <= 8.0);
    }
}
