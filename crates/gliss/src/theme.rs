use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows_core::w;

use crate::config::{Config, is_reparse_point, read_bounded_utf8, strip_inline_comment};
use crate::media::AccentColor;

static CACHED_WIN_ACCENT: OnceLock<Mutex<Option<Option<AccentColor>>>> = OnceLock::new();

pub fn invalidate_windows_accent_cache() {
    if let Some(cell) = CACHED_WIN_ACCENT.get() {
        *cell.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentMode {
    Album,
    System,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyinLayout {
    /// Classic sleek horizontal pill (art + title/artist + progress/-M:SS + waveform).
    Standard,
    /// Seamless top-bezel docked notch (flat top, deep bottom corners, circular art).
    Notch,
    /// Whisper-thin single-line floating stadium ticker with bottom hairline progress.
    CompactBar,
    /// Showcase panoramic glass card (large album art, album subtitle, elapsed & remaining, 4-bar studio EQ).
    AlbumCard,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub is_light: bool,
    pub layout: FlyinLayout,
    pub pill_width: f32,
    pub pill_height: f32,
    pub interactive_width_extra: f32,
    pub art_size: f32,
    pub art_radius: f32,
    pub dock_top: bool,
    pub top_margin_override: Option<f32>,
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
            layout: FlyinLayout::Standard,
            pill_width: 358.0,
            pill_height: 68.0,
            interactive_width_extra: 42.0,
            art_size: 48.0,
            art_radius: 12.0,
            dock_top: false,
            top_margin_override: None,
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

    /// Seamless Dynamic Notch docked flush to the monitor's top bezel (flat top, deeply curved bottom, circular vinyl cover).
    pub fn dynamic_notch() -> Self {
        Self {
            id: "dynamic-notch".into(),
            name: "Dynamic Notch".into(),
            builtin: true,
            is_light: false,
            layout: FlyinLayout::Notch,
            pill_width: 332.0,
            pill_height: 58.0,
            interactive_width_extra: 48.0,
            art_size: 38.0,
            art_radius: 19.0, // crisp circle!
            dock_top: true,
            top_margin_override: Some(0.0),
            blur_radius: 12.0,
            tint_rgb: (0.025, 0.028, 0.038),
            tint_alpha: 0.72,
            menu_tint_alpha: 0.56,
            corner_radius: 24.0,
            menu_corner_radius: 22.0,
            album_flow: true,
            album_flow_opacity: 0.30,
            album_aura_opacity: 0.14,
            accent_mode: AccentMode::Album,
            custom_accent: (0.38, 0.86, 0.68),
            text_primary: (0.98, 0.99, 1.0),
            text_secondary: (0.70, 0.75, 0.84),
            text_shadow_alpha: 0.32,
            rim_top_alpha: 0.12,
            rim_bottom_alpha: 0.28,
            sheen_alpha: 0.07,
            progress_dot: true,
        }
    }

    /// Whisper-thin single-line floating stadium capsule ticker (44px tall, circular mini art, bottom hairline progress).
    pub fn micro_pill() -> Self {
        Self {
            id: "micro-pill".into(),
            name: "Micro Pill".into(),
            builtin: true,
            is_light: false,
            layout: FlyinLayout::CompactBar,
            pill_width: 318.0,
            pill_height: 44.0,
            interactive_width_extra: 52.0,
            art_size: 28.0,
            art_radius: 14.0, // crisp circle!
            dock_top: false,
            top_margin_override: Some(12.0),
            blur_radius: 9.0,
            tint_rgb: (0.04, 0.05, 0.08),
            tint_alpha: 0.22,
            menu_tint_alpha: 0.30,
            corner_radius: 22.0, // full stadium capsule
            menu_corner_radius: 20.0,
            album_flow: true,
            album_flow_opacity: 0.34,
            album_aura_opacity: 0.12,
            accent_mode: AccentMode::Album,
            custom_accent: (0.40, 0.85, 0.72),
            text_primary: (0.98, 0.99, 1.0),
            text_secondary: (0.78, 0.83, 0.90),
            text_shadow_alpha: 0.46,
            rim_top_alpha: 0.46,
            rim_bottom_alpha: 0.14,
            sheen_alpha: 0.16,
            progress_dot: false,
        }
    }

    /// Showcase panoramic frosted dark glass deck (tall 98px card, big 74x74 cover, album line, elapsed & remaining, 4-bar studio EQ).
    pub fn vinyl_deck() -> Self {
        Self {
            id: "vinyl-deck".into(),
            name: "Vinyl Deck".into(),
            builtin: true,
            is_light: false,
            layout: FlyinLayout::AlbumCard,
            pill_width: 404.0,
            pill_height: 98.0,
            interactive_width_extra: 24.0,
            art_size: 74.0,
            art_radius: 15.0,
            dock_top: false,
            top_margin_override: Some(18.0),
            blur_radius: 11.0,
            tint_rgb: (0.038, 0.044, 0.064),
            tint_alpha: 0.24,
            menu_tint_alpha: 0.32,
            corner_radius: 24.0,
            menu_corner_radius: 22.0,
            album_flow: true,
            album_flow_opacity: 0.44,
            album_aura_opacity: 0.16,
            accent_mode: AccentMode::Album,
            custom_accent: (0.45, 0.82, 0.96),
            text_primary: (0.98, 0.99, 1.0),
            text_secondary: (0.78, 0.83, 0.90),
            text_shadow_alpha: 0.48,
            rim_top_alpha: 0.44,
            rim_bottom_alpha: 0.14,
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
            layout: FlyinLayout::Standard,
            pill_width: 358.0,
            pill_height: 68.0,
            interactive_width_extra: 42.0,
            art_size: 48.0,
            art_radius: 11.0,
            dock_top: false,
            top_margin_override: None,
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
            layout: FlyinLayout::Standard,
            pill_width: 356.0,
            pill_height: 68.0,
            interactive_width_extra: 44.0,
            art_size: 48.0,
            art_radius: 6.0,
            dock_top: false,
            top_margin_override: None,
            blur_radius: 24.0,
            tint_rgb: (0.125, 0.125, 0.125),
            tint_alpha: 0.72,
            menu_tint_alpha: 0.78,
            corner_radius: 8.0,
            menu_corner_radius: 8.0,
            album_flow: false,
            album_flow_opacity: 0.0,
            album_aura_opacity: 0.0,
            accent_mode: AccentMode::System,
            custom_accent: (0.376, 0.804, 1.0),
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
            layout: FlyinLayout::Standard,
            pill_width: 358.0,
            pill_height: 68.0,
            interactive_width_extra: 42.0,
            art_size: 48.0,
            art_radius: 12.0,
            dock_top: false,
            top_margin_override: None,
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
            Self::dynamic_notch(),
            Self::micro_pill(),
            Self::vinyl_deck(),
            Self::glassed_og(),
            Self::windows_11(),
            Self::frost_light(),
        ]
    }

    pub fn effective_top_margin(&self, config_top_margin_dp: f32) -> f32 {
        if self.dock_top {
            0.0
        } else {
            self.top_margin_override.unwrap_or(config_top_margin_dp)
        }
    }

    pub fn effective_pill_width(&self, interactive: bool) -> f32 {
        if interactive {
            self.pill_width + self.interactive_width_extra
        } else {
            self.pill_width
        }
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

    /// Parses a user-authored custom theme `.ini` file on top of the matching layout preset.
    pub fn parse_custom(id: &str, input: &str) -> Self {
        // Pre-scan `layout` so custom notch/compact/card themes inherit sensible geometry defaults.
        let mut base_layout = FlyinLayout::Standard;
        for (idx, raw) in input.lines().enumerate() {
            let stripped = if idx == 0 {
                raw.trim_start_matches('\u{FEFF}')
            } else {
                raw
            };
            let line = stripped.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=')
                && k.trim() == "layout"
            {
                match strip_inline_comment(v.trim()).to_ascii_lowercase().as_str() {
                    "notch" | "dynamic-notch" => base_layout = FlyinLayout::Notch,
                    "compact" | "compact-bar" | "micro" => base_layout = FlyinLayout::CompactBar,
                    "card" | "album-card" | "vinyl" | "deck" => base_layout = FlyinLayout::AlbumCard,
                    _ => base_layout = FlyinLayout::Standard,
                }
            }
        }

        let mut t = match base_layout {
            FlyinLayout::Standard => Self::liquid_glass(),
            FlyinLayout::Notch => Self::dynamic_notch(),
            FlyinLayout::CompactBar => Self::micro_pill(),
            FlyinLayout::AlbumCard => Self::vinyl_deck(),
        };
        t.id = id.chars().take(64).collect();
        t.name = id.replace(['-', '_'], " ").chars().take(64).collect();
        t.builtin = false;

        for (idx, raw) in input.lines().enumerate() {
            let stripped = if idx == 0 {
                raw.trim_start_matches('\u{FEFF}')
            } else {
                raw
            };
            let line = stripped.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = strip_inline_comment(v.trim());
            match key {
                "name" if !val.is_empty() => {
                    let clean: String = val.chars().filter(|c| !c.is_control()).take(64).collect();
                    if !clean.is_empty() {
                        t.name = clean;
                    }
                }
                "is_light" => {
                    if let Some(b) = parse_bool(val) {
                        t.is_light = b;
                    }
                }
                "layout" => match val.to_ascii_lowercase().as_str() {
                    "standard" => t.layout = FlyinLayout::Standard,
                    "notch" | "dynamic-notch" => t.layout = FlyinLayout::Notch,
                    "compact" | "compact-bar" | "micro" => t.layout = FlyinLayout::CompactBar,
                    "card" | "album-card" | "vinyl" | "deck" => t.layout = FlyinLayout::AlbumCard,
                    _ => {}
                },
                "pill_width" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.pill_width = n.clamp(220.0, 560.0);
                    }
                }
                "pill_height" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.pill_height = n.clamp(40.0, 150.0);
                    }
                }
                "interactive_width_extra" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.interactive_width_extra = n.clamp(0.0, 120.0);
                    }
                }
                "art_size" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.art_size = n.clamp(24.0, 110.0);
                    }
                }
                "art_radius" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.art_radius = n.clamp(0.0, 55.0);
                    }
                }
                "dock_top" => {
                    if let Some(b) = parse_bool(val) {
                        t.dock_top = b;
                    }
                }
                "top_margin" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        t.top_margin_override = Some(n.clamp(0.0, 180.0));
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
                        t.corner_radius = n.clamp(0.0, 48.0);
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
    Config::config_dir().join("themes")
}

pub fn ensure_themes_dir() -> PathBuf {
    let dir = themes_dir();
    if dir.exists() && is_reparse_point(&dir) {
        return dir;
    }
    let _ = fs::create_dir_all(&dir);
    let example = dir.join("_custom_theme_template.ini.txt");
    // Only seed the template once so user edits to it are never overwritten.
    if !example.exists() {
        let sample = "\
# Rename this file to `my-theme.ini` (remove `.txt`) to load it in Gliss!\r\n\
# Layouts: standard | notch | compact | card\r\n\
name = Crystal Clear\r\n\
is_light = false\r\n\
layout = standard\r\n\
pill_width = 368\r\n\
pill_height = 68\r\n\
art_size = 48\r\n\
art_radius = 12\r\n\
dock_top = false\r\n\
top_margin = 14\r\n\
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

pub fn load_all_themes() -> Vec<Theme> {
    let mut themes = Theme::builtins();
    let dir = ensure_themes_dir();
    if is_reparse_point(&dir) {
        return themes;
    }
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut custom: Vec<Theme> = Vec::new();
        for entry in entries.flatten() {
            if custom.len() >= 64 {
                break;
            }
            let path = entry.path();
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ini"))
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && let Some(text) = read_bounded_utf8(&path)
            {
                let id = stem.to_ascii_lowercase();
                let parsed = Theme::parse_custom(&id, &text);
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

fn read_windows_accent_color() -> Option<AccentColor> {
    let cell = CACHED_WIN_ACCENT.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = *guard {
        return cached;
    }
    let fresh = query_windows_accent_color_reg();
    *guard = Some(fresh);
    fresh
}

fn query_windows_accent_color_reg() -> Option<AccentColor> {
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
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
        Some((r, g, b))
    } else if hex.len() == 3 {
        let r = (u8::from_str_radix(&hex[0..1], 16).ok()? * 17) as f32 / 255.0;
        let g = (u8::from_str_radix(&hex[1..2], 16).ok()? * 17) as f32 / 255.0;
        let b = (u8::from_str_radix(&hex[2..3], 16).ok()? * 17) as f32 / 255.0;
        Some((r, g, b))
    } else {
        None
    }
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
    fn parses_hex_and_custom_form_theme() {
        assert_eq!(parse_hex_rgb("#FFFFFF"), Some((1.0, 1.0, 1.0)));
        assert_eq!(parse_hex_rgb("#FFF"), Some((1.0, 1.0, 1.0)));
        assert_eq!(parse_hex_rgb("000000"), Some((0.0, 0.0, 0.0)));
        assert_eq!(parse_hex_rgb("#12345"), None);
        // Must never panic on 6-byte non-ASCII UTF-8 strings!
        assert_eq!(parse_hex_rgb("#日本"), None);
        assert_eq!(parse_hex_rgb("#1é234"), None);

        let custom = Theme::parse_custom(
            "midnight-notch",
            "\u{FEFF}
            name = Midnight Notch # trailing comment
            layout = notch ; top docked
            pill_width = 340
            pill_height = 56
            art_size = 38
            art_radius = 19
            dock_top = true
            blur_radius = 12.5
            tint_color = #0A1020 # navy
            tint_alpha = 0.20
            corner_radius = 24
            album_flow = true
            accent_mode = custom
            custom_accent = #60CDFF
            progress_dot = false
            ",
        );
        assert_eq!(custom.id, "midnight-notch");
        assert_eq!(custom.name, "Midnight Notch");
        assert_eq!(custom.layout, FlyinLayout::Notch);
        assert_eq!(custom.pill_width, 340.0);
        assert_eq!(custom.pill_height, 56.0);
        assert_eq!(custom.art_size, 38.0);
        assert_eq!(custom.art_radius, 19.0);
        assert!(custom.dock_top);
        assert_eq!(custom.effective_top_margin(14.0), 0.0);
        assert_eq!(custom.accent_mode, AccentMode::Custom);
    }
}
