use std::env;
use std::fs;
use std::path::PathBuf;

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows_core::w;

use crate::media::AccentColor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentMode {
    Album,
    System,
    Custom,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub is_light: bool,
    pub blur_radius: f32,
    pub tint_rgb: (f32, f32, f32),
    pub tint_alpha: f32,
    pub menu_tint_alpha: f32,
    pub corner_radius: f32,
    pub menu_corner_radius: f32,
    pub album_flow: bool,
    pub album_flow_opacity: f32,
    pub album_aura_opacity: f32,
    pub accent_mode: AccentMode,
    pub custom_accent: (f32, f32, f32),
    pub text_primary: (f32, f32, f32),
    pub text_secondary: (f32, f32, f32),
    pub text_shadow_alpha: f32,
    pub rim_top_alpha: f32,
    pub rim_bottom_alpha: f32,
    pub sheen_alpha: f32,
    pub progress_dot: bool,
}

impl Theme {
    pub fn liquid_glass() -> Self {
        Self {
            id: "liquid-glass".into(),
            name: "Liquid Glass".into(),
            builtin: true,
            is_light: false,
            blur_radius: 9.0,
            tint_rgb: (0.04, 0.05, 0.08),
            tint_alpha: 0.18,
            menu_tint_alpha: 0.28,
            corner_radius: 22.0,
            menu_corner_radius: 20.0,
            album_flow: true,
            album_flow_opacity: 0.36,
            album_aura_opacity: 0.12,
            accent_mode: AccentMode::Album,
            custom_accent: (0.36, 0.84, 0.66),
            text_primary: (0.97, 0.98, 1.0),
            text_secondary: (0.78, 0.82, 0.89),
            text_shadow_alpha: 0.48,
            rim_top_alpha: 0.44,
            rim_bottom_alpha: 0.12,
            sheen_alpha: 0.15,
            progress_dot: true,
        }
    }

    pub fn glassed_og() -> Self {
        Self {
            id: "glassed-og".into(),
            name: "Glassed OG".into(),
            builtin: true,
            is_light: false,
            blur_radius: 18.0,
            tint_rgb: (0.052, 0.058, 0.078),
            tint_alpha: 0.56,
            menu_tint_alpha: 0.64,
            corner_radius: 18.0,
            menu_corner_radius: 18.0,
            album_flow: false,
            album_flow_opacity: 0.0,
            album_aura_opacity: 0.18,
            accent_mode: AccentMode::Album,
            custom_accent: (0.36, 0.80, 0.62),
            text_primary: (0.96, 0.97, 0.99),
            text_secondary: (0.65, 0.69, 0.77),
            text_shadow_alpha: 0.18,
            rim_top_alpha: 0.26,
            rim_bottom_alpha: 0.06,
            sheen_alpha: 0.08,
            progress_dot: false,
        }
    }

    pub fn windows_11() -> Self {
        Self {
            id: "windows-11".into(),
            name: "Windows 11".into(),
            builtin: true,
            is_light: false,
            blur_radius: 24.0,
            tint_rgb: (0.125, 0.125, 0.125), // #202020 Win11 Dark Acrylic
            tint_alpha: 0.72,
            menu_tint_alpha: 0.78,
            corner_radius: 8.0, // Native Win11 DWMWCP_ROUND radius
            menu_corner_radius: 8.0,
            album_flow: false,
            album_flow_opacity: 0.0,
            album_aura_opacity: 0.0,
            accent_mode: AccentMode::System,
            custom_accent: (0.376, 0.804, 1.0), // #60CDFF Fluent fallback
            text_primary: (1.0, 1.0, 1.0),
            text_secondary: (0.72, 0.72, 0.72),
            text_shadow_alpha: 0.0,
            rim_top_alpha: 0.14,
            rim_bottom_alpha: 0.09,
            sheen_alpha: 0.02,
            progress_dot: false,
        }
    }

    pub fn frost_light() -> Self {
        Self {
            id: "frost-light".into(),
            name: "Frosted Light".into(),
            builtin: true,
            is_light: true,
            blur_radius: 11.0,
            tint_rgb: (0.94, 0.96, 0.99),
            tint_alpha: 0.34,
            menu_tint_alpha: 0.44,
            corner_radius: 22.0,
            menu_corner_radius: 20.0,
            album_flow: true,
            album_flow_opacity: 0.26,
            album_aura_opacity: 0.12,
            accent_mode: AccentMode::Album,
            custom_accent: (0.14, 0.56, 0.78),
            text_primary: (0.07, 0.09, 0.13),
            text_secondary: (0.28, 0.32, 0.40),
            text_shadow_alpha: 0.0,
            rim_top_alpha: 0.65,
            rim_bottom_alpha: 0.24,
            sheen_alpha: 0.22,
            progress_dot: true,
        }
    }

    pub fn builtins() -> Vec<Self> {
        vec![
            Self::liquid_glass(),
            Self::glassed_og(),
            Self::windows_11(),
            Self::frost_light(),
        ]
    }

    pub fn resolve_accent(&self, album_accent: AccentColor) -> AccentColor {
        match self.accent_mode {
            AccentMode::Album => album_accent,
            AccentMode::System => read_windows_accent_color().unwrap_or(AccentColor {
                r: self.custom_accent.0,
                g: self.custom_accent.1,
                b: self.custom_accent.2,
            }),
            AccentMode::Custom => AccentColor {
                r: self.custom_accent.0,
                g: self.custom_accent.1,
                b: self.custom_accent.2,
            },
        }
    }

    pub fn tint_color(&self, alpha: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.tint_rgb.0,
            g: self.tint_rgb.1,
            b: self.tint_rgb.2,
            a: alpha,
        }
    }

    pub fn primary_color(&self, alpha: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.text_primary.0,
            g: self.text_primary.1,
            b: self.text_primary.2,
            a: alpha,
        }
    }

    pub fn secondary_color(&self, alpha: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.text_secondary.0,
            g: self.text_secondary.1,
            b: self.text_secondary.2,
            a: alpha,
        }
    }

    /// Parses a user-authored custom theme `.ini` file on top of `liquid_glass()` defaults.
    pub fn parse_custom(id: &str, input: &str) -> Self {
        let mut t = Self::liquid_glass();
        t.id = id.to_string();
        t.name = id.replace(['-', '_'], " ");
        t.builtin = false;

        for raw in input.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "name" if !val.is_empty() => t.name = val.to_string(),
                "is_light" => {
                    if let Some(b) = parse_bool(val) {
                        t.is_light = b;
                    }
                }
                "blur_radius" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.blur_radius = n.clamp(0.0, 48.0);
                    }
                }
                "tint_color" => {
                    if let Some(rgb) = parse_hex_rgb(val) {
                        t.tint_rgb = rgb;
                    }
                }
                "tint_alpha" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.tint_alpha = n.clamp(0.04, 0.96);
                    }
                }
                "menu_tint_alpha" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.menu_tint_alpha = n.clamp(0.08, 0.96);
                    }
                }
                "corner_radius" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.corner_radius = n.clamp(0.0, 34.0);
                    }
                }
                "menu_corner_radius" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.menu_corner_radius = n.clamp(0.0, 28.0);
                    }
                }
                "album_flow" => {
                    if let Some(b) = parse_bool(val) {
                        t.album_flow = b;
                    }
                }
                "album_flow_opacity" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.album_flow_opacity = n.clamp(0.0, 0.85);
                    }
                }
                "album_aura_opacity" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.album_aura_opacity = n.clamp(0.0, 0.60);
                    }
                }
                "accent_mode" => match val.to_ascii_lowercase().as_str() {
                    "album" => t.accent_mode = AccentMode::Album,
                    "system" => t.accent_mode = AccentMode::System,
                    "custom" => t.accent_mode = AccentMode::Custom,
                    _ => {}
                },
                "custom_accent" => {
                    if let Some(rgb) = parse_hex_rgb(val) {
                        t.custom_accent = rgb;
                    }
                }
                "text_primary" => {
                    if let Some(rgb) = parse_hex_rgb(val) {
                        t.text_primary = rgb;
                    }
                }
                "text_secondary" => {
                    if let Some(rgb) = parse_hex_rgb(val) {
                        t.text_secondary = rgb;
                    }
                }
                "text_shadow_alpha" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.text_shadow_alpha = n.clamp(0.0, 0.90);
                    }
                }
                "rim_top_alpha" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.rim_top_alpha = n.clamp(0.0, 0.95);
                    }
                }
                "rim_bottom_alpha" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.rim_bottom_alpha = n.clamp(0.0, 0.80);
                    }
                }
                "sheen_alpha" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.sheen_alpha = n.clamp(0.0, 0.50);
                    }
                }
                "progress_dot" => {
                    if let Some(b) = parse_bool(val) {
                        t.progress_dot = b;
                    }
                }
                _ => {}
            }
        }
        t
    }
}

pub fn themes_dir() -> PathBuf {
    let base = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    base.join("Gliss").join("themes")
}

/// Ensures `%APPDATA%\Gliss\themes\` exists with a documented sample template so anyone
/// can drop custom `.ini` themes right into the folder.
pub fn ensure_themes_dir() -> PathBuf {
    let dir = themes_dir();
    let _ = fs::create_dir_all(&dir);
    let example = dir.join("_custom_theme_template.ini.txt");
    if !example.exists() {
        let sample = "\
# Rename this file to `my-theme.ini` (remove `.txt`) to load it in Gliss!\r\n\
# Then click Reload Config or restart Gliss — it appears automatically in the Theme switcher.\r\n\
name = Crystal Clear\r\n\
is_light = false\r\n\
blur_radius = 8.0\r\n\
tint_color = #0A0D14\r\n\
tint_alpha = 0.14\r\n\
menu_tint_alpha = 0.22\r\n\
corner_radius = 24.0\r\n\
menu_corner_radius = 20.0\r\n\
album_flow = true\r\n\
album_flow_opacity = 0.34\r\n\
album_aura_opacity = 0.10\r\n\
accent_mode = album\r\n\
custom_accent = #60CDFF\r\n\
text_primary = #F7F9FC\r\n\
text_secondary = #C4CDDC\r\n\
text_shadow_alpha = 0.52\r\n\
rim_top_alpha = 0.48\r\n\
rim_bottom_alpha = 0.14\r\n\
sheen_alpha = 0.18\r\n\
progress_dot = true\r\n";
        let _ = fs::write(example, sample);
    }
    dir
}

/// Loads all built-in themes plus any user `.ini` files in `%APPDATA%\Gliss\themes\`.
pub fn load_all_themes() -> Vec<Theme> {
    let mut themes = Theme::builtins();
    let dir = ensure_themes_dir();
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut custom: Vec<Theme> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ini"))
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && let Ok(text) = fs::read_to_string(&path)
            {
                let id = stem.to_ascii_lowercase();
                let parsed = Theme::parse_custom(&id, &text);
                // Allow overriding a built-in by matching id, otherwise append cleanly.
                if let Some(slot) = themes.iter_mut().find(|b| b.id == id) {
                    *slot = parsed;
                } else {
                    custom.push(parsed);
                }
            }
        }
        custom.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        themes.extend(custom);
    }
    themes
}

pub fn find_theme<'a>(themes: &'a [Theme], id: &str) -> &'a Theme {
    themes
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(id))
        .unwrap_or(&themes[0])
}

/// Reads the live Windows 11 DWM AccentColor (`HKCU\Software\Microsoft\Windows\DWM\AccentColor`).
fn read_windows_accent_color() -> Option<AccentColor> {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\DWM"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }
        let mut abgr: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            w!("AccentColor"),
            None,
            None,
            Some(&mut abgr as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok {
            return None;
        }
        let r = (abgr & 0xFF) as f32 / 255.0;
        let g = ((abgr >> 8) & 0xFF) as f32 / 255.0;
        let b = ((abgr >> 16) & 0xFF) as f32 / 255.0;
        // Lift slightly if very dark so Win11 accents stay crisp on dark Acrylic.
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if lum < 0.35 && lum > 1e-3 {
            let lift = (0.45 / lum).min(1.8);
            Some(AccentColor {
                r: (r * lift).min(0.95),
                g: (g * lift).min(0.95),
                b: (b * lift).min(0.95),
            })
        } else {
            Some(AccentColor { r, g, b })
        }
    }
}

pub fn parse_hex_rgb(s: &str) -> Option<(f32, f32, f32)> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
    Some((r, g, b))
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_custom_theme() {
        assert_eq!(parse_hex_rgb("#FFFFFF"), Some((1.0, 1.0, 1.0)));
        assert_eq!(parse_hex_rgb("000000"), Some((0.0, 0.0, 0.0)));
        assert_eq!(parse_hex_rgb("#12345"), None);

        let custom = Theme::parse_custom(
            "midnight-ice",
            "
            name = Midnight Ice
            blur_radius = 12.5
            tint_color = #0A1020
            tint_alpha = 0.16
            corner_radius = 24
            album_flow = false
            accent_mode = custom
            custom_accent = #60CDFF
            progress_dot = false
            ",
        );
        assert_eq!(custom.id, "midnight-ice");
        assert_eq!(custom.name, "Midnight Ice");
        assert!(!custom.builtin);
        assert_eq!(custom.blur_radius, 12.5);
        assert_eq!(custom.tint_alpha, 0.16);
        assert_eq!(custom.corner_radius, 24.0);
        assert!(!custom.album_flow);
        assert_eq!(custom.accent_mode, AccentMode::Custom);
        assert!(!custom.progress_dot);
    }
}
