use crate::monitor::TargetMonitor;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONULL, MonitorFromWindow};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetDesktopWindow, GetForegroundWindow,
    GetLayeredWindowAttributes, GetShellWindow, GetWindowLongPtrW, GetWindowRect, IsIconic,
    IsWindowVisible, IsZoomed, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_CAPTION,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_THICKFRAME,
};
use windows::core::BOOL;

/// Returns `true` if `target` monitor currently has an active fullscreen app, game
/// (exclusive or borderless), presentation, or fullscreen media/browser video.
pub fn is_monitor_fullscreen(target: TargetMonitor, self_hwnd: HWND) -> bool {
    unsafe {
        let quns = SHQueryUserNotificationState().ok();
        let quns_exclusive = matches!(
            quns,
            Some(QUNS_RUNNING_D3D_FULL_SCREEN) | Some(QUNS_PRESENTATION_MODE)
        );
        let quns_busy = matches!(quns, Some(QUNS_BUSY)) || quns_exclusive;

        // Fast path: exclusive D3D / presentation mode active on the target monitor.
        let fg = GetForegroundWindow();
        if quns_exclusive {
            if fg.0.is_null() {
                return true;
            }
            let fg_mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONULL);
            if fg_mon == target.handle {
                return true;
            }
        }

        // Walk visible top-level windows in Z-order (front to back) on `target.handle`.
        struct ScanCtx {
            target_hmon: HMONITOR,
            target_rect: RECT,
            target_work_equals_monitor: bool,
            self_hwnd: HWND,
            desktop_hwnd: HWND,
            shell_hwnd: HWND,
            fg_hwnd: HWND,
            quns_busy: bool,
            found_fullscreen: bool,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = unsafe { &mut *(lparam.0 as *mut ScanCtx) };

            if hwnd == ctx.self_hwnd || hwnd == ctx.desktop_hwnd || hwnd == ctx.shell_hwnd {
                return BOOL(1);
            }
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
                return BOOL(1);
            }

            // Skip cloaked Windows 11 apps (inactive virtual desktops, suspended UWP frames).
            let mut cloaked: u32 = 0;
            if unsafe {
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    &mut cloaked as *mut u32 as *mut _,
                    std::mem::size_of::<u32>() as u32,
                )
            }
            .is_ok()
                && cloaked != 0
            {
                return BOOL(1);
            }

            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            // Ignore transparent HUD/overlay windows (NVIDIA/Discord/screen dimmers/tool overlays).
            if (ex_style & WS_EX_TRANSPARENT.0) != 0
                && ((ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_LAYERED.0) != 0)
            {
                return BOOL(1);
            }
            if (ex_style & WS_EX_LAYERED.0) != 0 {
                let mut alpha: u8 = 255;
                let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                if unsafe {
                    GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags))
                }
                .is_ok()
                    && (flags.0 & LWA_ALPHA.0) != 0
                    && alpha == 0
                {
                    return BOOL(1);
                }
            }

            // Check window bounds on target monitor.
            let mut rect = RECT::default();
            let got_dwm = unsafe {
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    &mut rect as *mut RECT as *mut _,
                    std::mem::size_of::<RECT>() as u32,
                )
            }
            .is_ok();
            if !got_dwm && unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
                return BOOL(1);
            }

            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 100 || h < 100 {
                return BOOL(1);
            }

            let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
            if mon != ctx.target_hmon {
                return BOOL(1);
            }

            // Skip shell/desktop/overlay widget chrome classes.
            let mut class_buf = [0u16; 128];
            let len = (unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize).min(class_buf.len());
            let class_name = String::from_utf16_lossy(&class_buf[..len]);
            if is_shell_or_desktop_class(&class_name) {
                return BOOL(1);
            }

            let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
            let has_caption_frame =
                (style & WS_CAPTION.0) == WS_CAPTION.0 && (style & WS_THICKFRAME.0) != 0;
            let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            let is_fg_busy = hwnd == ctx.fg_hwnd && ctx.quns_busy;

            // On taskbar-less secondary monitors (rcWork == rcMonitor), maximized custom-chrome
            // apps (IsZoomed == true) cover the full monitor without being a fullscreen game.
            let treat_as_maximized_app =
                has_caption_frame || (is_zoomed && ctx.target_work_equals_monitor && !is_fg_busy);

            if rect_is_fullscreen(rect, ctx.target_rect, treat_as_maximized_app, is_fg_busy) {
                ctx.found_fullscreen = true;
                return BOOL(0);
            }

            // First substantive non-topmost normal window on this monitor sits above anything behind it.
            // Ignore floating WS_EX_TOPMOST PiP / mini-players so fullscreen games behind them are still caught.
            let is_topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
            if !is_topmost && (ex_style & WS_EX_TOOLWINDOW.0) == 0 && w >= 400 && h >= 300 {
                return BOOL(0);
            }

            BOOL(1)
        }

        let mut ctx = ScanCtx {
            target_hmon: target.handle,
            target_rect: target.rect,
            target_work_equals_monitor: target.work_rect == target.rect,
            self_hwnd,
            desktop_hwnd: GetDesktopWindow(),
            shell_hwnd: GetShellWindow(),
            fg_hwnd: fg,
            quns_busy,
            found_fullscreen: false,
        };

        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut ScanCtx as isize));
        ctx.found_fullscreen
    }
}

fn is_shell_or_desktop_class(name: &str) -> bool {
    matches!(
        name,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "EdgeUiInputTopWndClass"
            | "NativeHWNDHost"
            | "ForegroundStaging"
            | "MultitaskingViewFrame"
            | "Windows.UI.Core.CoreWindow"
            | "XamlExplorerHostIslandWindow"
            | "Windows.UI.Input.InputSite.WindowClass"
            | "RainmeterMeterWindow"
            | "WPWindow"
            | "CEF-OSC-WIDGET"
    )
}

/// Pure geometry + window-style rule determining whether a window covers the entire monitor
/// as a fullscreen app/game/video rather than a normal maximized window.
pub fn rect_is_fullscreen(
    window: RECT,
    monitor: RECT,
    has_caption_frame: bool,
    quns_fullscreen_fg: bool,
) -> bool {
    const TOLERANCE: i32 = 2;
    let covers_entire_monitor = window.left <= monitor.left + TOLERANCE
        && window.top <= monitor.top + TOLERANCE
        && window.right >= monitor.right - TOLERANCE
        && window.bottom >= monitor.bottom - TOLERANCE;

    if !covers_entire_monitor {
        return false;
    }

    !has_caption_frame || quns_fullscreen_fg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn primary_1440p() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        }
    }

    #[test]
    fn normal_and_maximized_windows_are_not_fullscreen() {
        let mon = primary_1440p();
        let normal = RECT {
            left: 200,
            top: 100,
            right: 1600,
            bottom: 900,
        };
        assert!(!rect_is_fullscreen(normal, mon, true, false));

        let maximized = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1392,
        };
        assert!(!rect_is_fullscreen(maximized, mon, true, false));

        let autohide_max = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        assert!(!rect_is_fullscreen(autohide_max, mon, true, false));
    }

    #[test]
    fn borderless_games_and_fullscreen_videos_are_detected() {
        let mon = primary_1440p();
        let borderless = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        assert!(rect_is_fullscreen(borderless, mon, false, false));
        assert!(rect_is_fullscreen(borderless, mon, true, true));

        let left_mon = RECT {
            left: -1920,
            top: 358,
            right: 0,
            bottom: 1438,
        };
        let left_video = RECT {
            left: -1920,
            top: 358,
            right: 0,
            bottom: 1438,
        };
        assert!(rect_is_fullscreen(left_video, left_mon, false, false));
    }
}
