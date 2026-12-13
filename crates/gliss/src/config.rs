use std::env;
use std::fs;
use std::path::PathBuf;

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
        let base = env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        base.join("Gliss")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.ini")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(_) => {
                let cfg = Self::default();
                let _ = cfg.save();
                cfg
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = Self::config_dir();
        fs::create_dir_all(&dir)?;
        let path = dir.join("config.ini");
        let tmp = dir.join("config.ini.tmp");
        fs::write(&tmp, self.serialize())?;
        fs::rename(&tmp, &path).or_else(|_| {
            let _ = fs::remove_file(&path);
            fs::rename(&tmp, &path)
        })
    }

    pub fn parse(input: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in input.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "theme" if !val.is_empty() => {
                    cfg.theme = val.to_string();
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
            self.theme,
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
    fn resilient_to_malformed_and_clamped_values() {
        let text = "
            # comment
            ; semicolon comment
            not_a_pair
            theme = glassed-og
            spotify_only = off
            click_through = invalid
            display_duration_ms = 50
            unknown_key = hello
        ";
        let parsed = Config::parse(text);
        assert_eq!(parsed.theme, "glassed-og");
        assert!(!parsed.spotify_only);
        assert!(parsed.click_through);
        assert_eq!(parsed.display_duration_ms, 1000);
    }
}
