use std::ffi::c_void;
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_core::PCWSTR;

const MAX_INI_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub theme: String,
    pub spotify_only: bool,
    pub click_through: bool,
    pub display_duration_ms: u32,
    pub top_margin_dp: f32,
    pub show_time_remaining: bool,
    pub animations: bool,
    pub replace_volume_osd: bool,
    pub paused: bool,
    pub auto_update: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "liquid-glass".to_string(),
            spotify_only: true,
            click_through: true,
            display_duration_ms: 3200,
            top_margin_dp: 14.0,
            show_time_remaining: true,
            animations: true,
            replace_volume_osd: true,
            paused: false,
            auto_update: true,
        }
    }
}

impl Config {
    pub fn config_dir() -> PathBuf {
        known_roaming_appdata()
            .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public\AppData\Roaming"))
            .join("Gliss")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.ini")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        match read_bounded_utf8(&path) {
            Some(text) => Self::parse(&text),
            None => {
                let cfg = Self::default();
                if !path.exists() {
                    let _ = cfg.save();
                }
                cfg
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = Self::config_dir();
        if dir.exists() && is_reparse_point(&dir) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Refusing to write config into a reparse point",
            ));
        }
        fs::create_dir_all(&dir)?;
        let path = dir.join("config.ini");
        if path.exists() && is_reparse_point(&path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Refusing to overwrite symlink config.ini",
            ));
        }
        let tmp = dir.join("config.ini.tmp");
        fs::write(&tmp, self.serialize())?;
        fs::rename(&tmp, &path).or_else(|_| {
            let _ = fs::remove_file(&path);
            fs::rename(&tmp, &path)
        })
    }

    pub fn parse(input: &str) -> Self {
        let mut cfg = Self::default();
        for (idx, raw_line) in input.lines().enumerate() {
            let stripped = if idx == 0 {
                raw_line.trim_start_matches('\u{FEFF}')
            } else {
                raw_line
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
                "theme" => {
                    let clean = sanitize_theme_id(val);
                    if !clean.is_empty() {
                        cfg.theme = clean;
                    }
                }
                "spotify_only" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.spotify_only = b;
                    }
                }
                "click_through" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.click_through = b;
                    }
                }
                "display_duration_ms" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.display_duration_ms = n.clamp(1000, 15000);
                    }
                }
                "top_margin_dp" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        cfg.top_margin_dp = n.clamp(0.0, 200.0);
                    }
                }
                "show_time_remaining" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_time_remaining = b;
                    }
                }
                "animations" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.animations = b;
                    }
                }
                "replace_volume_osd" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.replace_volume_osd = b;
                    }
                }
                "paused" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.paused = b;
                    }
                }
                "auto_update" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.auto_update = b;
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    pub fn serialize(&self) -> String {
        let safe_theme = sanitize_theme_id(&self.theme);
        let theme_out = if safe_theme.is_empty() {
            "liquid-glass"
        } else {
            &safe_theme
        };
        format!(
            "# Gliss configuration — edit and save, or switch live in the Gliss Main Menu\r\n\
             # Built-in themes: liquid-glass | dynamic-notch | micro-pill | vinyl-deck | glassed-og | windows-11 | frost-light\r\n\
             # Add custom themes by dropping *.ini files into %APPDATA%\\Gliss\\themes\\\r\n\
             theme = {}\r\n\
             spotify_only = {}\r\n\
             click_through = {}\r\n\
             display_duration_ms = {}\r\n\
             top_margin_dp = {:.0}\r\n\
             show_time_remaining = {}\r\n\
             animations = {}\r\n\
             replace_volume_osd = {}\r\n\
             paused = {}\r\n\
             auto_update = {}\r\n",
            theme_out,
            self.spotify_only,
            self.click_through,
            self.display_duration_ms,
            self.top_margin_dp,
            self.show_time_remaining,
            self.animations,
            self.replace_volume_osd,
            self.paused,
            self.auto_update,
        )
    }
}

/// Strips control characters and newlines from a theme ID to prevent INI key injection.
pub fn sanitize_theme_id(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '=' && *c != '#' && *c != ';')
        .take(64)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Strips trailing inline `; comment` or ` # comment` while preserving leading `#RRGGBB` hex values.
pub fn strip_inline_comment(val: &str) -> &str {
    let mut end = val.len();
    if let Some(idx) = val.find(';') {
        end = end.min(idx);
    }
    let slice = &val[..end];
    if let Some(idx) = slice.find(" #").or_else(|| slice.find("\t#")) {
        end = end.min(idx);
    }
    val[..end].trim()
}

pub fn read_bounded_utf8(path: &Path) -> Option<String> {
    if is_reparse_point(path) {
        return None;
    }
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut buf = String::new();
    file.take(MAX_INI_BYTES).read_to_string(&mut buf).ok()?;
    Some(buf)
}

pub fn is_reparse_point(path: &Path) -> bool {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

fn known_roaming_appdata() -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        s.filter(|p| !p.is_empty()).map(PathBuf::from)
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
    fn round_trip_config() {
        let cfg = Config {
            theme: "windows-11".into(),
            spotify_only: false,
            click_through: false,
            display_duration_ms: 4500,
            top_margin_dp: 24.0,
            show_time_remaining: true,
            animations: false,
            replace_volume_osd: false,
            paused: true,
            auto_update: false,
        };
        let serialized = cfg.serialize();
        let parsed = Config::parse(&serialized);
        assert_eq!(cfg, parsed);
    }

    #[test]
    fn resilient_to_bom_inline_comments_and_injection() {
        let text = "\u{FEFF}theme = glassed-og # nice dark theme\r\n\
            spotify_only = off ; allow browser\r\n\
            click_through = invalid\r\n\
            display_duration_ms = 50\r\n\
            unknown_key = hello\r\n";
        let parsed = Config::parse(text);
        assert_eq!(parsed.theme, "glassed-og");
        assert!(!parsed.spotify_only);
        assert!(parsed.click_through);
        assert_eq!(parsed.display_duration_ms, 1000);
        assert_eq!(sanitize_theme_id("foo\r\npaused = true"), "foopaused  true");
    }
}
