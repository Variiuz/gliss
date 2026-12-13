use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetMonitor {
    pub handle: HMONITOR,
    pub rect: RECT,
    pub work_rect: RECT,
    pub dpi: u32,
}

impl TargetMonitor {
    pub fn scale(&self) -> f32 {
        (self.dpi as f32 / 96.0).max(1.0)
    }

    /// Computes the physical top-center host window bounds on this monitor
    /// for a given logical host surface size in DIPs.
    pub fn host_window_rect(&self, host_width_dp: f32, host_height_dp: f32) -> RECT {
        let s = self.scale();
        let w = (host_width_dp * s).round() as i32;
        let h = (host_height_dp * s).round() as i32;
        let mon_w = self.rect.right - self.rect.left;
        let left = self.rect.left + (mon_w - w) / 2;
        let top = self.rect.top;
        RECT {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }
}

pub fn monitor_at_cursor() -> TargetMonitor {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);

        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(hmon, &mut info);

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err() || dpi_x == 0
        {
            dpi_x = 96;
        }

        TargetMonitor {
            handle: hmon,
            rect: info.rcMonitor,
            work_rect: info.rcWork,
            dpi: dpi_x,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_host_rect_on_negative_and_hidpi_monitors() {
        let left_1080p = TargetMonitor {
            handle: HMONITOR::default(),
            rect: RECT {
                left: -1920,
                top: 358,
                right: 0,
                bottom: 1438,
            },
            work_rect: RECT {
                left: -1920,
                top: 358,
                right: 0,
                bottom: 1390,
            },
            dpi: 96,
        };
        let r = left_1080p.host_window_rect(420.0, 124.0);
        assert_eq!(r.left, -1920 + (1920 - 420) / 2);
        assert_eq!(r.top, 358);
        assert_eq!(r.right - r.left, 420);
        assert_eq!(r.bottom - r.top, 124);

        let hidpi_1440p = TargetMonitor {
            handle: HMONITOR::default(),
            rect: RECT {
                left: 2560,
                top: 0,
                right: 5120,
                bottom: 1440,
            },
            work_rect: RECT {
                left: 2560,
                top: 0,
                right: 5120,
                bottom: 1392,
            },
            dpi: 144, // 150%
        };
        let r2 = hidpi_1440p.host_window_rect(420.0, 124.0);
        assert_eq!(r2.right - r2.left, 630);
        assert_eq!(r2.bottom - r2.top, 186);
        assert_eq!(r2.left, 2560 + (2560 - 630) / 2);
    }
}
