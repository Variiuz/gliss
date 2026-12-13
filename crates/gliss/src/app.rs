use std::cell::RefCell;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWL_EXSTYLE, GetMessageW, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW, LoadIconW, MA_NOACTIVATE, MSG, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::{BOOL, PCWSTR, Result, w};

use crate::autostart;
use crate::compositor::{GlassCompositor, LayoutMetrics};
use crate::config::Config;
use crate::fullscreen::is_monitor_fullscreen;
use crate::media::{MediaController, TrackSnapshot, TriggerKind, WM_APP_MEDIA_EVENT};
use crate::menu_window::{MenuHit, MenuMetrics, MenuWindowRenderer};
use crate::monitor::{TargetMonitor, monitor_at_cursor};
use crate::renderer::{ButtonRects, ControlButton, PillRenderer};
use crate::theme::{Theme, ensure_themes_dir, find_theme, load_all_themes};
use crate::tray::{
    CMD_AUTOSTART, CMD_CLICK_THROUGH, CMD_OPEN_CONFIG, CMD_OPEN_MENU, CMD_OPEN_THEMES, CMD_PAUSED,
    CMD_PREVIEW, CMD_QUIT, CMD_RELOAD_CONFIG, CMD_SPOTIFY_ONLY, CMD_THEME_BASE, TrayIcon,
    TrayMenuState, WM_APP_TRAY, enable_native_dark_menus,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayPhase {
    Hidden,
    Visible,
    Hiding,
}

struct AppState {
    tray_hwnd: HWND,
    overlay_hwnd: HWND,
    menu_hwnd: HWND,
    taskbar_created_msg: u32,

    config: Config,
    themes: Vec<Theme>,
    tray: TrayIcon,
    media: MediaController,
    compositor: GlassCompositor,
    renderer: PillRenderer,
    menu_renderer: MenuWindowRenderer,

    current_track: Option<TrackSnapshot>,
    active_monitor: TargetMonitor,
    phase: OverlayPhase,
    shown_at: Instant,
    last_fs_check: Instant,

    mouse_inside: bool,
    tracking_mouse_leave: bool,
    hovered_btn: Option<ControlButton>,
    pressed_btn: Option<ControlButton>,

    menu_visible: bool,
    menu_tracking_leave: bool,
    menu_hovered: Option<MenuHit>,
    menu_pressed: Option<MenuHit>,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

pub fn run(initial_preview: bool, initial_menu: bool, theme_override: Option<String>) -> Result<()> {
    enable_native_dark_menus();
    let mut config = Config::load();
    let themes = load_all_themes();
    if let Some(tid) = theme_override {
        config.theme = tid;
        let _ = config.save();
    }
    let active_theme = find_theme(&themes, &config.theme).clone();
    let initial_mon = monitor_at_cursor();
    let initial_metrics =
        LayoutMetrics::compute(initial_mon.dpi, config.top_margin_dp, !config.click_through);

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

    let host_rect = initial_mon.host_window_rect(initial_metrics.host_w_dp, initial_metrics.host_h_dp);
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
    let tray = TrayIcon::new(tray_hwnd);
    let media = MediaController::start(tray_hwnd, config.spotify_only);

    let state = AppState {
        tray_hwnd,
        overlay_hwnd,
        menu_hwnd,
        taskbar_created_msg,
        config,
        themes,
        tray,
        media,
        compositor,
        renderer,
        menu_renderer,
        current_track: None,
        active_monitor: initial_mon,
        phase: OverlayPhase::Hidden,
        shown_at: Instant::now(),
        last_fs_check: Instant::now(),
        mouse_inside: false,
        tracking_mouse_leave: false,
        hovered_btn: None,
        pressed_btn: None,
        menu_visible: false,
        menu_tracking_leave: false,
        menu_hovered: None,
        menu_pressed: None,
    };

    APP.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });

    if initial_preview {
        APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                app.media.request_preview();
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
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    APP.with(|cell| {
        if let Some(app) = cell.borrow_mut().take() {
            app.media.shutdown();
            let _ = unsafe { DestroyWindow(app.menu_hwnd) };
            let _ = unsafe { DestroyWindow(app.overlay_hwnd) };
            let _ = unsafe { DestroyWindow(app.tray_hwnd) };
        }
    });

    Ok(())
}

impl AppState {
    fn active_theme(&self) -> Theme {
        find_theme(&self.themes, &self.config.theme).clone()
    }

    fn select_theme_by_id(&mut self, theme_id: &str) {
        self.config.theme = theme_id.to_string();
        let _ = self.config.save();
        let theme = self.active_theme();

        let metrics = LayoutMetrics::compute(
            self.active_monitor.dpi,
            self.config.top_margin_dp,
            !self.config.click_through,
        );
        let _ = self
            .compositor
            .update_layout(metrics, theme.blur_radius, theme.corner_radius);
        let _ = self
            .menu_renderer
            .update_for_theme_and_dpi(self.menu_renderer.metrics.dpi, &theme);

        if self.menu_visible {
            self.redraw_menu();
        }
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

    fn open_themes_folder(&self) {
        let dir = ensure_themes_dir();
        let wide: Vec<u16> = dir
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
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
    }

    fn handle_media_events(&mut self) {
        let updates = self.media.drain_updates();
        for update in updates {
            let status_tip = format_tooltip(&update.snapshot);
            self.tray.add_or_update(&status_tip);
            self.current_track = Some(update.snapshot);

            if self.menu_visible {
                self.redraw_menu();
            }

            match update.trigger {
                TriggerKind::TrackChanged
                | TriggerKind::TrackRestarted
                | TriggerKind::Played
                | TriggerKind::Paused => {
                    if !self.config.paused {
                        self.trigger_flyin(false);
                    }
                }
                TriggerKind::Preview => {
                    self.trigger_flyin(true);
                }
                TriggerKind::ArtworkOnly | TriggerKind::Silent => {
                    if self.phase == OverlayPhase::Visible {
                        self.redraw_now();
                    }
                }
            }
        }
    }

    fn trigger_flyin(&mut self, bypass_pause: bool) {
        if self.config.paused && !bypass_pause {
            return;
        }
        if self.current_track.is_none() {
            self.current_track = Some(TrackSnapshot::sample_preview());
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
        let metrics = LayoutMetrics::compute(target.dpi, self.config.top_margin_dp, interactive);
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

        let was_visible = self.phase == OverlayPhase::Visible && !monitor_changed;
        self.phase = OverlayPhase::Visible;
        self.last_fs_check = Instant::now();
        if !was_visible {
            self.shown_at = Instant::now();
        }

        self.redraw_now();

        if was_visible {
            let _ = self.compositor.snap_to_visible();
        } else {
            let _ = self.compositor.animate_in();
        }

        unsafe {
            let _ = SetTimer(Some(self.tray_hwnd), TIMER_FRAME, 33, None);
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

    fn begin_hide(&mut self) {
        if self.phase != OverlayPhase::Visible {
            return;
        }
        if self.mouse_inside && !self.config.click_through {
            return;
        }
        self.phase = OverlayPhase::Hiding;
        self.hovered_btn = None;
        self.pressed_btn = None;
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE);
        }
        let _ = self.compositor.animate_out();
        unsafe {
            let _ = SetTimer(Some(self.tray_hwnd), TIMER_FINISH_HIDE, 290, None);
        }
    }

    fn finish_hide(&mut self) {
        self.phase = OverlayPhase::Hidden;
        self.mouse_inside = false;
        self.tracking_mouse_leave = false;
        self.hovered_btn = None;
        self.pressed_btn = None;
        unsafe {
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_FRAME);
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_AUTO_HIDE);
            let _ = KillTimer(Some(self.tray_hwnd), TIMER_FINISH_HIDE);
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

        self.redraw_now();
    }

    fn redraw_now(&mut self) {
        let Some(ref track) = self.current_track else {
            return;
        };
        let now = Instant::now();
        let anim_secs = now.saturating_duration_since(self.shown_at).as_secs_f32();
        let interactive = !self.config.click_through;
        let theme = self.active_theme();
        let show_time_remaining = self.config.show_time_remaining;
        let hovered = self.hovered_btn;
        let pressed = self.pressed_btn;

        let res = self.compositor.draw_ui(|dc, metrics, has_backdrop| {
            self.renderer.render(
                dc,
                metrics,
                has_backdrop,
                track,
                &theme,
                show_time_remaining,
                interactive,
                hovered,
                pressed,
                anim_secs,
                now,
            )
        });

        if res.is_err() && self.compositor.recover_device().is_ok() {
            self.renderer.invalidate_gpu_cache();
            self.menu_renderer.invalidate_gpu_cache();
            let _ = self.compositor.draw_ui(|dc, metrics, has_backdrop| {
                self.renderer.render(
                    dc,
                    metrics,
                    has_backdrop,
                    track,
                    &theme,
                    show_time_remaining,
                    interactive,
                    hovered,
                    pressed,
                    anim_secs,
                    now,
                )
            });
        }
    }

    fn show_menu_window(&mut self) {
        self.themes = load_all_themes();
        let mon = monitor_at_cursor();
        let theme = self.active_theme();
        let _ = self.menu_renderer.update_for_theme_and_dpi(mon.dpi, &theme);
        let rect = self.menu_renderer.metrics.centered_rect(mon);
        self.menu_visible = true;
        self.menu_hovered = None;
        self.menu_pressed = None;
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
            let _ = SetTimer(Some(self.tray_hwnd), TIMER_MENU_TICK, 500, None);
        }
    }

    fn hide_menu_window(&mut self) {
        self.menu_visible = false;
        self.menu_tracking_leave = false;
        self.menu_hovered = None;
        self.menu_pressed = None;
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
        let auto = autostart::is_enabled();
        let theme = self.active_theme();
        let _ = self.menu_renderer.render(
            self.current_track.as_ref(),
            &self.config,
            &theme,
            auto,
            self.menu_hovered,
            self.menu_pressed,
            Instant::now(),
        );
    }

    fn apply_click_through_style(&mut self) {
        unsafe {
            let mut ex = GetWindowLongPtrW(self.overlay_hwnd, GWL_EXSTYLE) as u32;
            if self.config.click_through {
                ex |= WS_EX_TRANSPARENT.0;
                self.mouse_inside = false;
                self.hovered_btn = None;
                self.pressed_btn = None;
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

        let metrics = LayoutMetrics::compute(
            self.active_monitor.dpi,
            self.config.top_margin_dp,
            !self.config.click_through,
        );
        let theme = self.active_theme();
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

    fn open_config_file(&self) {
        let _ = self.config.save();
        let path = Config::config_path();
        let wide: Vec<u16> = path
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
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
            CMD_CLICK_THROUGH => {
                self.config.click_through = !self.config.click_through;
                let _ = self.config.save();
                self.apply_click_through_style();
                if !self.config.click_through {
                    self.media.request_preview();
                }
            }
            CMD_PAUSED => {
                self.config.paused = !self.config.paused;
                let _ = self.config.save();
                if self.config.paused {
                    self.force_hide_immediately();
                }
            }
            CMD_AUTOSTART => {
                let target = !autostart::is_enabled();
                let _ = autostart::set_enabled(target);
            }
            CMD_OPEN_CONFIG => self.open_config_file(),
            CMD_OPEN_THEMES => self.open_themes_folder(),
            CMD_RELOAD_CONFIG => {
                let old_spotify = self.config.spotify_only;
                let old_ct = self.config.click_through;
                self.config = Config::load();
                self.themes = load_all_themes();
                let theme = self.active_theme();
                if self.config.spotify_only != old_spotify {
                    self.media.set_spotify_only(self.config.spotify_only);
                }
                if self.config.click_through != old_ct {
                    self.apply_click_through_style();
                }
                let metrics = LayoutMetrics::compute(
                    self.active_monitor.dpi,
                    self.config.top_margin_dp,
                    !self.config.click_through,
                );
                let _ = self
                    .compositor
                    .update_layout(metrics, theme.blur_radius, theme.corner_radius);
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
            _ => {}
        }
        if self.menu_visible {
            self.redraw_menu();
        }
    }

    fn handle_menu_click(&mut self, zone: MenuHit) {
        match zone {
            MenuHit::BtnMinimize | MenuHit::BtnClose => {
                self.hide_menu_window();
                return;
            }
            MenuHit::MediaPrev => self.media.skip_previous(),
            MenuHit::MediaPlayPause => self.media.toggle_play_pause(),
            MenuHit::MediaNext => self.media.skip_next(),
            MenuHit::ThemePrev => {
                self.cycle_theme(-1);
                return;
            }
            MenuHit::ThemeNext => {
                self.cycle_theme(1);
                return;
            }
            MenuHit::ToggleSpotifyOnly => {
                self.config.spotify_only = !self.config.spotify_only;
                let _ = self.config.save();
                self.media.set_spotify_only(self.config.spotify_only);
            }
            MenuHit::ToggleClickThrough => {
                self.config.click_through = !self.config.click_through;
                let _ = self.config.save();
                self.apply_click_through_style();
            }
            MenuHit::ToggleTimeRemaining => {
                self.config.show_time_remaining = !self.config.show_time_remaining;
                let _ = self.config.save();
                if self.phase == OverlayPhase::Visible {
                    self.redraw_now();
                }
            }
            MenuHit::TogglePaused => {
                self.config.paused = !self.config.paused;
                let _ = self.config.save();
                if self.config.paused {
                    self.force_hide_immediately();
                }
            }
            MenuHit::ToggleAutostart => {
                let target = !autostart::is_enabled();
                let _ = autostart::set_enabled(target);
            }
            MenuHit::ActionPreview => {
                self.media.request_preview();
            }
            MenuHit::ActionThemesFolder => {
                self.open_themes_folder();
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

    fn show_tray_menu(&mut self) {
        self.themes = load_all_themes();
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
        let theme_items: Vec<(String, String)> = self
            .themes
            .iter()
            .map(|t| (t.id.clone(), t.name.clone()))
            .collect();
        let state = TrayMenuState {
            status_line: &status_line,
            spotify_only: self.config.spotify_only,
            click_through: self.config.click_through,
            paused: self.config.paused,
            autostart: autostart::is_enabled(),
            active_theme_id: &self.config.theme,
            themes: &theme_items,
        };
        self.tray.show_context_menu(&state);
    }

    fn client_point_to_pill_dp(&self, client_x: i32, client_y: i32) -> Option<(f32, f32)> {
        let (l, t, r, b) = self.compositor.pill_rect_in_client_px();
        if client_x < l || client_x > r || client_y < t || client_y > b {
            return None;
        }
        let s = self.compositor.metrics.scale;
        Some(((client_x - l) as f32 / s, (client_y - t) as f32 / s))
    }

    fn on_overlay_mouse_move(&mut self, client_x: i32, client_y: i32) {
        if self.config.click_through || self.phase != OverlayPhase::Visible {
            return;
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

        let new_hover = self
            .client_point_to_pill_dp(client_x, client_y)
            .and_then(|(x, y)| ButtonRects::for_metrics(self.compositor.metrics).hit_test(x, y));
        if new_hover != self.hovered_btn {
            self.hovered_btn = new_hover;
            self.redraw_now();
        }
    }

    fn on_overlay_mouse_leave(&mut self) {
        self.mouse_inside = false;
        self.tracking_mouse_leave = false;
        self.hovered_btn = None;
        self.pressed_btn = None;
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
        self.pressed_btn = self
            .client_point_to_pill_dp(client_x, client_y)
            .and_then(|(x, y)| ButtonRects::for_metrics(self.compositor.metrics).hit_test(x, y));
        if self.pressed_btn.is_some() {
            self.redraw_now();
        }
    }

    fn on_overlay_lbutton_up(&mut self, client_x: i32, client_y: i32) {
        if self.config.click_through || self.phase != OverlayPhase::Visible {
            return;
        }
        let target = self
            .client_point_to_pill_dp(client_x, client_y)
            .and_then(|(x, y)| ButtonRects::for_metrics(self.compositor.metrics).hit_test(x, y));
        let fired = self.pressed_btn.take();
        if let Some(btn) = fired
            && Some(btn) == target
        {
            match btn {
                ControlButton::Prev => self.media.skip_previous(),
                ControlButton::PlayPause => self.media.toggle_play_pause(),
                ControlButton::Next => self.media.skip_next(),
            }
        }
        self.redraw_now();
    }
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
    let handled = APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(app) = borrow.as_mut() else {
            return None;
        };

        if msg == app.taskbar_created_msg && app.taskbar_created_msg != 0 {
            let tip = app
                .current_track
                .as_ref()
                .map(format_tooltip)
                .unwrap_or_else(|| "Gliss — Now Playing".to_string());
            app.tray.recreate_after_explorer_restart(&tip);
            return Some(LRESULT(0));
        }

        match msg {
            WM_APP_MEDIA_EVENT => {
                app.handle_media_events();
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                match mouse_msg {
                    WM_RBUTTONUP => app.show_tray_menu(),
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
            WM_COMMAND => {
                let cmd_id = (wparam.0 & 0xFFFF) as u32;
                app.handle_tray_command(cmd_id);
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_FRAME => app.on_frame_tick(),
                    TIMER_AUTO_HIDE => app.begin_hide(),
                    TIMER_FINISH_HIDE => app.finish_hide(),
                    TIMER_MENU_TICK => {
                        if app.menu_visible {
                            app.redraw_menu();
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                let tip = app
                    .current_track
                    .as_ref()
                    .map(format_tooltip)
                    .unwrap_or_else(|| "Gliss — Now Playing".to_string());
                app.tray.refresh_theme(&tip);
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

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
            | WM_MOUSEMOVE
            | WM_MOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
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
                let mut pt = POINT {
                    x: (lparam.0 as i32) << 16 >> 16,
                    y: (lparam.0 as i32) >> 16,
                };
                let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
                if app.client_point_to_pill_dp(pt.x, pt.y).is_some() {
                    Some(LRESULT(HTCLIENT as isize))
                } else {
                    Some(LRESULT(HTTRANSPARENT as isize))
                }
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                app.on_overlay_mouse_move(x, y);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                app.on_overlay_mouse_leave();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                app.on_overlay_lbutton_down(x, y);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                app.on_overlay_lbutton_up(x, y);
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
        WM_NCHITTEST | WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_KEYDOWN
    ) {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // Handle drag trigger outside the RefCell borrow so WM_MOVE/WM_WINDOWPOSCHANGING never conflict.
    let mut start_drag = false;

    let handled = APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(app) = borrow.as_mut() else {
            return None;
        };

        match msg {
            WM_NCHITTEST => {
                let mut pt = POINT {
                    x: (lparam.0 as i32) << 16 >> 16,
                    y: (lparam.0 as i32) >> 16,
                };
                let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
                if app.menu_renderer.client_to_card_dp(pt.x, pt.y).is_some() {
                    Some(LRESULT(HTCLIENT as isize))
                } else {
                    Some(LRESULT(HTTRANSPARENT as isize))
                }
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
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                let zone = app
                    .menu_renderer
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| MenuWindowRenderer::hit_test_card_dp(dx, dy));
                let cur = match zone {
                    Some(MenuHit::TitleDrag) | None => IDC_ARROW,
                    Some(_) => IDC_HAND,
                };
                unsafe {
                    if let Ok(c) = LoadCursorW(None, cur) {
                        SetCursor(Some(c));
                    }
                }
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
                app.redraw_menu();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                let zone = app
                    .menu_renderer
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| MenuWindowRenderer::hit_test_card_dp(dx, dy));
                if zone == Some(MenuHit::TitleDrag) {
                    start_drag = true;
                } else {
                    app.menu_pressed = zone;
                    app.redraw_menu();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                let zone = app
                    .menu_renderer
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| MenuWindowRenderer::hit_test_card_dp(dx, dy));
                if let Some(pressed) = app.menu_pressed.take()
                    && Some(pressed) == zone
                {
                    app.handle_menu_click(pressed);
                } else {
                    app.redraw_menu();
                }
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
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION_WPARAM)), Some(LPARAM(0)));
        }
        return LRESULT(0);
    }

    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}
