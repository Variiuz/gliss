use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub spotify_only: bool,
    pub click_through: bool,
    pub display_duration_ms: u32,
    pub top_margin_dp: f32,
    pub blur_radius: f32,
    pub dark_tint_alpha: f32,
    pub show_time_remaining: bool,
    pub paused: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            spotify_only: true,
            click_through: true,
            display_duration_ms: 3200,
            top_margin_dp: 14.0,
            blur_radius: 22.0,
            dark_tint_alpha: 0.64,
            show_time_remaining: true,
            paused: false,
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
                "blur_radius" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        cfg.blur_radius = n.clamp(0.0, 48.0);
                    }
                }
                "dark_tint_alpha" => {
                    if let Ok(n) = val.parse::<f32>()
                        && n.is_finite()
                    {
                        cfg.dark_tint_alpha = n.clamp(0.35, 0.96);
                    }
                }
                "show_time_remaining" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_time_remaining = b;
                    }
                }
                "paused" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.paused = b;
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    pub fn serialize(&self) -> String {
        format!(
            "# Gliss configuration — edit and save, or toggle via the system tray menu\r\n\
             spotify_only = {}\r\n\
             click_through = {}\r\n\
             display_duration_ms = {}\r\n\
             top_margin_dp = {:.0}\r\n\
             blur_radius = {:.1}\r\n\
             dark_tint_alpha = {:.2}\r\n\
             show_time_remaining = {}\r\n\
             paused = {}\r\n",
            self.spotify_only,
            self.click_through,
            self.display_duration_ms,
            self.top_margin_dp,
            self.blur_radius,
            self.dark_tint_alpha,
            self.show_time_remaining,
            self.paused,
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
            spotify_only: false,
            click_through: false,
            display_duration_ms: 4500,
            top_margin_dp: 24.0,
            blur_radius: 26.5,
            dark_tint_alpha: 0.80,
            show_time_remaining: true,
            paused: true,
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
            spotify_only = off
            click_through = invalid
            display_duration_ms = 50
            blur_radius = 999.0
            dark_tint_alpha = 0.05
            unknown_key = hello
        ";
        let parsed = Config::parse(text);
        assert!(!parsed.spotify_only);
        assert!(parsed.click_through); // fell back to default
        assert_eq!(parsed.display_duration_ms, 1000);
        assert_eq!(parsed.blur_radius, 48.0);
        assert_eq!(parsed.dark_tint_alpha, 0.35);
    }
}
