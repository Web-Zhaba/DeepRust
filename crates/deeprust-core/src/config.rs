//! Zero-dependency configuration storage (`~/.config/deeprust/config.toml`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Primary display mode supported by CH270-DIGITAL (and CH170/CH160/CH690/CH760).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    Cpu,
    Gpu,
    Psu,
}

impl DisplayMode {
    pub const ALL: [Self; 3] = [Self::Cpu, Self::Gpu, Self::Psu];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Psu => "psu",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Psu => "PSU",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cpu" | "1" => Some(Self::Cpu),
            "gpu" | "2" => Some(Self::Gpu),
            "psu" | "3" => Some(Self::Psu),
            _ => None,
        }
    }
}

/// Temperature unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempUnit {
    Celsius,
    Fahrenheit,
}

impl TempUnit {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Celsius => "c",
            Self::Fahrenheit => "f",
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Celsius => "°C",
            Self::Fahrenheit => "°F",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "c" | "celsius" | "0" => Some(Self::Celsius),
            "f" | "fahrenheit" | "1" => Some(Self::Fahrenheit),
            _ => None,
        }
    }
}

/// Secondary metric rotation interval (matches DeepCool's 3s / 5s / 7s selector).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateInterval {
    ThreeSec,
    FiveSec,
    SevenSec,
}

impl RotateInterval {
    pub const ALL: [Self; 3] = [Self::ThreeSec, Self::FiveSec, Self::SevenSec];

    pub const fn secs(self) -> u64 {
        match self {
            Self::ThreeSec => 3,
            Self::FiveSec => 5,
            Self::SevenSec => 7,
        }
    }

    pub fn parse_secs(v: u64) -> Self {
        match v {
            0..=4 => Self::ThreeSec,
            5..=6 => Self::FiveSec,
            _ => Self::SevenSec,
        }
    }
}

/// UI color theme for `deeprust-gui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    System,
    Dark,
    Light,
}

impl Theme {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "Theme: Auto",
            Self::Dark => "Theme: Dark",
            Self::Light => "Theme: Light",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" | "auto" => Some(Self::System),
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::System => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::System,
        }
    }
}

/// Persisted DeepRust settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub screen_on: bool,
    pub mode: DisplayMode,
    pub auto_cycle: bool,
    pub unit: TempUnit,
    pub rotate_interval: RotateInterval,
    pub poll_ms: u64,
    pub fan_sensor: String,
    pub blank_on_exit: bool,
    pub device_serial: String,
    pub psu_rated_w: u16,
    pub hide_to_tray: bool,
    pub high_priority: bool,
    pub theme: Theme,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            screen_on: true,
            mode: DisplayMode::Cpu,
            auto_cycle: true,
            unit: TempUnit::Celsius,
            rotate_interval: RotateInterval::ThreeSec,
            poll_ms: 1000,
            fan_sensor: String::new(),
            blank_on_exit: false,
            device_serial: String::new(),
            psu_rated_w: 0,
            hide_to_tray: cfg!(target_os = "windows"),
            high_priority: false,
            theme: Theme::System,
        }
    }
}

impl Config {
    /// Resolve the default per-user configuration file path.
    pub fn default_path() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                return PathBuf::from(appdata).join("DeepRust").join("config.toml");
            }
            PathBuf::from("deeprust.toml")
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                return PathBuf::from(xdg).join("deeprust").join("config.toml");
            }
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home)
                    .join(".config")
                    .join("deeprust")
                    .join("config.toml");
            }
            PathBuf::from("deeprust.toml")
        }
    }

    /// Load config from `path`, returning defaults if the file does not exist.
    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(txt) => Self::parse_toml(&txt),
            Err(_) => Self::default(),
        }
    }

    /// Parse our flat key-value TOML config without pulling in `serde`/`toml`.
    pub fn parse_toml(input: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in input.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((k, v_raw)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v_raw.trim().trim_matches('"');
            match key {
                "screen_on" => cfg.screen_on = parse_bool(val, cfg.screen_on),
                "mode" => {
                    if val.trim().eq_ignore_ascii_case("auto") {
                        cfg.auto_cycle = true;
                    } else if let Some(m) = DisplayMode::parse(val) {
                        cfg.mode = m;
                    }
                }
                "auto_cycle" => cfg.auto_cycle = parse_bool(val, cfg.auto_cycle),
                "unit" => {
                    if let Some(u) = TempUnit::parse(val) {
                        cfg.unit = u;
                    }
                }
                "rotate_secs" => {
                    if let Ok(n) = val.parse::<u64>() {
                        cfg.rotate_interval = RotateInterval::parse_secs(n);
                    }
                }
                "poll_ms" => {
                    if let Ok(n) = val.parse::<u64>() {
                        cfg.poll_ms = n.clamp(250, 10_000);
                    }
                }
                "fan_sensor" => cfg.fan_sensor = val.to_string(),
                "blank_on_exit" => cfg.blank_on_exit = parse_bool(val, cfg.blank_on_exit),
                "device_serial" => cfg.device_serial = val.to_string(),
                "psu_rated_w" => {
                    if let Ok(w) = val.parse::<u16>() {
                        cfg.psu_rated_w = w;
                    }
                }
                "hide_to_tray" => cfg.hide_to_tray = parse_bool(val, cfg.hide_to_tray),
                "high_priority" => cfg.high_priority = parse_bool(val, cfg.high_priority),
                "theme" => {
                    if let Some(t) = Theme::parse(val) {
                        cfg.theme = t;
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    /// Serialize config as clean, human-editable TOML.
    pub fn to_toml(&self) -> String {
        format!(
            "# DeepRust configuration\n\
             screen_on = {}\n\
             mode = \"{}\"\n\
             auto_cycle = {}\n\
             unit = \"{}\"\n\
             rotate_secs = {}\n\
             poll_ms = {}\n\
             fan_sensor = \"{}\"\n\
             blank_on_exit = {}\n\
             device_serial = \"{}\"\n\
             psu_rated_w = {}\n\
             hide_to_tray = {}\n\
             high_priority = {}\n\
             theme = \"{}\"\n",
            self.screen_on,
            self.mode.as_str(),
            self.auto_cycle,
            self.unit.as_str(),
            self.rotate_interval.secs(),
            self.poll_ms.clamp(250, 10_000),
            escape_toml(&self.fan_sensor),
            self.blank_on_exit,
            escape_toml(&self.device_serial),
            self.psu_rated_w,
            self.hide_to_tray,
            self.high_priority,
            self.theme.as_str(),
        )
    }

    /// Save config atomically-ish (create parent dir, write file).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, self.to_toml())
    }
}

fn parse_bool(s: &str, default: bool) -> bool {
    match s.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => true,
        "false" | "0" | "no" | "off" => false,
        _ => default,
    }
}

fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip() {
        let orig = Config {
            screen_on: false,
            mode: DisplayMode::Gpu,
            auto_cycle: true,
            unit: TempUnit::Fahrenheit,
            rotate_interval: RotateInterval::FiveSec,
            poll_ms: 750,
            fan_sensor: "nct6799/fan1".to_string(),
            blank_on_exit: true,
            device_serial: "1F88F14005A6".to_string(),
            psu_rated_w: 750,
            hide_to_tray: true,
            high_priority: true,
            theme: Theme::Light,
        };
        let text = orig.to_toml();
        let parsed = Config::parse_toml(&text);
        assert_eq!(orig, parsed);
    }
}
