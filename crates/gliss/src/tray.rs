use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, GetDC, ReleaseDC,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    HICON, ICONINFO, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    SM_CXSMICON, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenuEx,
};
use windows_core::{PCSTR, PCWSTR, w};

pub const WM_APP_TRAY: u32 = 0x8000 + 102;
const TRAY_ICON_ID: u32 = 1;

pub const CMD_OPEN_MENU: u32 = 1000;
pub const CMD_PREVIEW: u32 = 1001;
pub const CMD_SPOTIFY_ONLY: u32 = 1002;
pub const CMD_CLICK_THROUGH: u32 = 1003;
pub const CMD_PAUSED: u32 = 1004;
pub const CMD_AUTOSTART: u32 = 1005;
pub const CMD_OPEN_CONFIG: u32 = 1006;
pub const CMD_RELOAD_CONFIG: u32 = 1007;
pub const CMD_OPEN_THEMES: u32 = 1008;
pub const CMD_ANIMATIONS: u32 = 1009;
pub const CMD_AUTO_UPDATE: u32 = 1010;
pub const CMD_CHECK_UPDATE: u32 = 1011;
pub const CMD_VOLUME_OSD: u32 = 1012;
pub const CMD_QUIT: u32 = 1099;
pub const CMD_THEME_BASE: u32 = 2000;
pub const CMD_DURATION_BASE: u32 = 2100;

pub const DURATION_PRESETS_MS: &[u32] = &[1500, 2000, 2500, 3200, 4000, 5000, 7000, 10000];

/// Opts Win32 context menus into Windows 11 native dark theme via uxtheme ordinals 135 & 136.
pub fn enable_native_dark_menus() {
    unsafe {
        let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        // Ordinal 135: SetPreferredAppMode(PreferredAppMode::AllowDark = 1)
        if let Some(proc) = GetProcAddress(uxtheme, PCSTR(135usize as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(proc);
            let _ = set_mode(1); // AllowDark (follows Windows dark/light theme natively)
        }
        // Ordinal 136: FlushMenuThemes()
        if let Some(proc) = GetProcAddress(uxtheme, PCSTR(136usize as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(proc);
            flush();
        }
    }
}

pub struct TrayMenuState<'a> {
    pub status_line: &'a str,
    pub spotify_only: bool,
    pub replace_volume_osd: bool,
    pub click_through: bool,
    pub animations: bool,
    pub paused: bool,
    pub autostart: bool,
    pub auto_update: bool,
    pub display_duration_ms: u32,
    pub update_menu_label: &'a str,
    pub active_theme_id: &'a str,
    pub themes: &'a [(String, String)],
}

pub struct TrayIcon {
    hwnd: HWND,
    icon: HICON,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let icon = create_adaptive_tray_icon();
        let mut this = Self {
            hwnd,
            icon,
            added: false,
        };
        this.add_or_update("Gliss — Now Playing");
        this
    }

    pub fn add_or_update(&mut self, tooltip: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        write_wide_fixed(&mut nid.szTip, tooltip);

        unsafe {
            let action = if self.added { NIM_MODIFY } else { NIM_ADD };
            if Shell_NotifyIconW(action, &nid).as_bool() {
                self.added = true;
            }
        }
    }

    pub fn recreate_after_explorer_restart(&mut self, tooltip: &str) {
        self.added = false;
        self.refresh_theme(tooltip);
    }

    pub fn refresh_theme(&mut self, tooltip: &str) {
        enable_native_dark_menus();
        let new_icon = create_adaptive_tray_icon();
        if !new_icon.0.is_null() {
            let old = self.icon;
            self.icon = new_icon;
            self.add_or_update(tooltip);
            if !old.0.is_null() {
                unsafe {
                    let _ = DestroyIcon(old);
                }
            }
        }
    }

    pub fn show_context_menu(&self, state: &TrayMenuState<'_>) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };

            let header = to_wide(state.status_line);
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(header.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_MENU as usize, w!("Open Gliss"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_PREVIEW as usize, w!("Preview Fly-In"));

            if let Ok(theme_sub) = CreatePopupMenu() {
                for (idx, (id, name)) in state.themes.iter().take(64).enumerate() {
                    let label = to_wide(name);
                    let checked = id.eq_ignore_ascii_case(state.active_theme_id);
                    let _ = AppendMenuW(
                        theme_sub,
                        MF_STRING | check_flag(checked),
                        (CMD_THEME_BASE as usize) + idx,
                        PCWSTR(label.as_ptr()),
                    );
                }
                let _ = AppendMenuW(theme_sub, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(
                    theme_sub,
                    MF_STRING,
                    CMD_OPEN_THEMES as usize,
                    w!("Open Themes Folder..."),
                );
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    theme_sub.0 as usize,
                    w!("Theme"),
                );
            }

            if let Ok(dur_sub) = CreatePopupMenu() {
                for (idx, &ms) in DURATION_PRESETS_MS.iter().enumerate() {
                    let secs = ms as f32 / 1000.0;
                    let text = if (secs - secs.round()).abs() < 0.05 {
                        format!("{:.0} seconds", secs)
                    } else {
                        format!("{:.1} seconds", secs)
                    };
                    let label = to_wide(&text);
                    let checked = state.display_duration_ms == ms;
                    let _ = AppendMenuW(
                        dur_sub,
                        MF_STRING | check_flag(checked),
                        (CMD_DURATION_BASE as usize) + idx,
                        PCWSTR(label.as_ptr()),
                    );
                }
                let _ = AppendMenuW(menu, MF_POPUP, dur_sub.0 as usize, w!("Stay Duration"));
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag(state.spotify_only),
                CMD_SPOTIFY_ONLY as usize,
                w!("Spotify Only"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag(state.replace_volume_osd),
                CMD_VOLUME_OSD as usize,
                w!("Replace Volume OSD"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag(state.click_through),
                CMD_CLICK_THROUGH as usize,
                w!("Click-Through (Non-Obstructive)"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag(state.animations),
                CMD_ANIMATIONS as usize,
                w!("Animations"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag(state.paused),
                CMD_PAUSED as usize,
                w!("Pause Fly-Ins"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag(state.autostart),
                CMD_AUTOSTART as usize,
                w!("Start with Windows"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag(state.auto_update),
                CMD_AUTO_UPDATE as usize,
                w!("Auto-Update"),
            );

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let upd_w = to_wide(state.update_menu_label);
            let _ = AppendMenuW(menu, MF_STRING, CMD_CHECK_UPDATE as usize, PCWSTR(upd_w.as_ptr()));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_CONFIG as usize,
                w!("Open Config"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_RELOAD_CONFIG as usize,
                w!("Reload Config"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT as usize, w!("Quit Gliss"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: TRAY_ICON_ID,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if !self.icon.0.is_null() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

fn check_flag(checked: bool) -> windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS {
    if checked { MF_CHECKED } else { MF_UNCHECKED }
}

fn is_light_taskbar() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut val: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            w!("SystemUsesLightTheme"),
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && val != 0
    }
}

/// Renders a razor-sharp adaptive monochrome 3-bar Gliss waveform HICON sized for the taskbar DPI.
fn create_adaptive_tray_icon() -> HICON {
    unsafe {
        let dpi = GetDpiForSystem().max(96);
        let size = GetSystemMetricsForDpi(SM_CXSMICON, dpi).clamp(16, 64) as u32;
        let light = is_light_taskbar();
        let (fg_r, fg_g, fg_b) = if light {
            (0.08f32, 0.09f32, 0.12f32)
        } else {
            (0.95f32, 0.97f32, 1.0f32)
        };

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32), // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let hdc = GetDC(None);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(hbm_color) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = ReleaseDC(None, hdc);
            return HICON::default();
        };
        let _ = ReleaseDC(None, hdc);

        if !bits.is_null() {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
            let bars = [(-0.46f32, 0.36f32), (0.0f32, 0.68f32), (0.46f32, 0.48f32)];
            for row in 0..size {
                for col in 0..size {
                    let mut alpha_acc = 0.0f32;
                    for sy in 0..4 {
                        for sx in 0..4 {
                            let u = ((col as f32 + (sx as f32 + 0.5) * 0.25) / size as f32) * 2.0
                                - 1.0;
                            let v = ((row as f32 + (sy as f32 + 0.5) * 0.25) / size as f32) * 2.0
                                - 1.0;
                            let mut inside = false;
                            for &(bx, half_h) in &bars {
                                if sdf_capsule(u - bx, v, 0.145, half_h) <= 0.0 {
                                    inside = true;
                                    break;
                                }
                            }
                            if inside {
                                alpha_acc += 1.0;
                            }
                        }
                    }
                    let a = (alpha_acc / 16.0).clamp(0.0, 1.0);
                    let idx = ((row * size + col) * 4) as usize;
                    pixels[idx] = (fg_b * a * 255.0 + 0.5) as u8;
                    pixels[idx + 1] = (fg_g * a * 255.0 + 0.5) as u8;
                    pixels[idx + 2] = (fg_r * a * 255.0 + 0.5) as u8;
                    pixels[idx + 3] = (a * 255.0 + 0.5) as u8;
                }
            }
        }

        let hbm_mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&icon_info).unwrap_or_default();
        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());
        hicon
    }
}

fn sdf_capsule(px: f32, py: f32, r: f32, half_h: f32) -> f32 {
    let seg = (half_h - r).max(0.0);
    let qy = (py.abs() - seg).max(0.0);
    (px * px + qy * qy).sqrt() - r
}

fn write_wide_fixed(dst: &mut [u16], text: &str) {
    dst.fill(0);
    let max_len = dst.len().saturating_sub(1);
    for (slot, ch) in dst.iter_mut().take(max_len).zip(text.encode_utf16()) {
        *slot = ch;
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
