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

/// UI language for `deeprust-gui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    System,
    En,
    Ru,
    Zh,
}

impl Language {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::En => "en",
            Self::Ru => "ru",
            Self::Zh => "zh",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" | "auto" => Some(Self::System),
            "en" | "english" => Some(Self::En),
            "ru" | "russian" => Some(Self::Ru),
            "zh" | "zh-cn" | "zh_cn" | "chinese" => Some(Self::Zh),
            _ => None,
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::System => Self::En,
            Self::En => Self::Ru,
            Self::Ru => Self::Zh,
            Self::Zh => Self::System,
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
    pub warn_temp_c: u8,
    pub crit_temp_c: u8,
    pub blank_on_sleep: bool,
    pub blank_on_lock: bool,
    pub cycle_cpu: bool,
    pub cycle_gpu: bool,
    pub cycle_psu: bool,
    pub hotkeys_enabled: bool,
    pub compact_mode: bool,
    pub always_on_top: bool,
    pub language: Language,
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
            warn_temp_c: 75,
            crit_temp_c: 88,
            blank_on_sleep: true,
            blank_on_lock: false,
            cycle_cpu: true,
            cycle_gpu: true,
            cycle_psu: true,
            hotkeys_enabled: true,
            compact_mode: false,
            always_on_top: false,
            language: Language::System,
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
                "warn_temp_c" => {
                    if let Ok(n) = val.parse::<u8>() {
                        cfg.warn_temp_c = n.clamp(40, 110);
                    }
                }
                "crit_temp_c" => {
                    if let Ok(n) = val.parse::<u8>() {
                        cfg.crit_temp_c = n.clamp(45, 115);
                    }
                }
                "blank_on_sleep" => cfg.blank_on_sleep = parse_bool(val, cfg.blank_on_sleep),
                "blank_on_lock" => cfg.blank_on_lock = parse_bool(val, cfg.blank_on_lock),
                "cycle_cpu" => cfg.cycle_cpu = parse_bool(val, cfg.cycle_cpu),
                "cycle_gpu" => cfg.cycle_gpu = parse_bool(val, cfg.cycle_gpu),
                "cycle_psu" => cfg.cycle_psu = parse_bool(val, cfg.cycle_psu),
                "cycle_modes" => {
                    cfg.cycle_cpu = false;
                    cfg.cycle_gpu = false;
                    cfg.cycle_psu = false;
                    for item in val.split(',') {
                        match item.trim().to_ascii_lowercase().as_str() {
                            "cpu" => cfg.cycle_cpu = true,
                            "gpu" => cfg.cycle_gpu = true,
                            "psu" => cfg.cycle_psu = true,
                            _ => {}
                        }
                    }
                }
                "hotkeys_enabled" => cfg.hotkeys_enabled = parse_bool(val, cfg.hotkeys_enabled),
                "compact_mode" => cfg.compact_mode = parse_bool(val, cfg.compact_mode),
                "always_on_top" => cfg.always_on_top = parse_bool(val, cfg.always_on_top),
                "language" => {
                    if let Some(lang) = Language::parse(val) {
                        cfg.language = lang;
                    }
                }
                _ => {}
            }
        }
        cfg.warn_temp_c = cfg.warn_temp_c.clamp(40, 110);
        cfg.crit_temp_c = cfg.crit_temp_c.clamp(45, 115).max(cfg.warn_temp_c);
        cfg
    }

    /// Serialize config as clean, human-editable TOML.
    pub fn to_toml(&self) -> String {
        let warn = self.warn_temp_c.clamp(40, 110);
        let crit = self.crit_temp_c.clamp(45, 115).max(warn);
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
             theme = \"{}\"\n\
             warn_temp_c = {}\n\
             crit_temp_c = {}\n\
             blank_on_sleep = {}\n\
             blank_on_lock = {}\n\
             cycle_cpu = {}\n\
             cycle_gpu = {}\n\
             cycle_psu = {}\n\
             hotkeys_enabled = {}\n\
             compact_mode = {}\n\
             always_on_top = {}\n\
             language = \"{}\"\n",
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
            warn,
            crit,
            self.blank_on_sleep,
            self.blank_on_lock,
            self.cycle_cpu,
            self.cycle_gpu,
            self.cycle_psu,
            self.hotkeys_enabled,
            self.compact_mode,
            self.always_on_top,
            self.language.as_str(),
        )
    }

    /// Return whether `mode` is included in auto-cycling.
    pub fn is_cycle_enabled(&self, mode: DisplayMode) -> bool {
        match mode {
            DisplayMode::Cpu => self.cycle_cpu,
            DisplayMode::Gpu => self.cycle_gpu,
            DisplayMode::Psu => self.cycle_psu,
        }
    }

    /// Advance to the next enabled display mode in `CPU -> GPU -> PSU` order.
    /// Falls back to `self.mode` if no modes are enabled.
    pub fn next_cycle_mode(&self, current: DisplayMode) -> DisplayMode {
        let start = match current {
            DisplayMode::Cpu => 0,
            DisplayMode::Gpu => 1,
            DisplayMode::Psu => 2,
        };
        for offset in 1..=DisplayMode::ALL.len() {
            let candidate = DisplayMode::ALL[(start + offset) % DisplayMode::ALL.len()];
            if self.is_cycle_enabled(candidate) {
                return candidate;
            }
        }
        self.mode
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
            warn_temp_c: 70,
            crit_temp_c: 92,
            blank_on_sleep: false,
            blank_on_lock: true,
            cycle_cpu: true,
            cycle_gpu: false,
            cycle_psu: true,
            hotkeys_enabled: false,
            compact_mode: true,
            always_on_top: true,
            language: Language::Ru,
        };
        let text = orig.to_toml();
        let parsed = Config::parse_toml(&text);
        assert_eq!(orig, parsed);
    }

    #[test]
    fn old_toml_uses_backwards_compatible_defaults() {
        let old = "screen_on = true\nmode = \"gpu\"\nunit = \"c\"\n";
        let cfg = Config::parse_toml(old);
        assert_eq!(cfg.mode, DisplayMode::Gpu);
        assert_eq!(cfg.warn_temp_c, 75);
        assert_eq!(cfg.crit_temp_c, 88);
        assert!(cfg.blank_on_sleep);
        assert!(!cfg.blank_on_lock);
        assert!(cfg.cycle_cpu);
        assert!(cfg.cycle_gpu);
        assert!(cfg.cycle_psu);
        assert!(cfg.hotkeys_enabled);
        assert!(!cfg.compact_mode);
        assert!(!cfg.always_on_top);
        assert_eq!(cfg.language, Language::System);
    }

    #[test]
    fn cycle_modes_alias_and_next_cycle_mode() {
        let cfg = Config::parse_toml("mode = \"psu\"\ncycle_modes = \"cpu, GPU\"\n");
        assert!(cfg.cycle_cpu);
        assert!(cfg.cycle_gpu);
        assert!(!cfg.cycle_psu);
        assert!(cfg.is_cycle_enabled(DisplayMode::Cpu));
        assert!(cfg.is_cycle_enabled(DisplayMode::Gpu));
        assert!(!cfg.is_cycle_enabled(DisplayMode::Psu));
        assert_eq!(cfg.next_cycle_mode(DisplayMode::Cpu), DisplayMode::Gpu);
        assert_eq!(cfg.next_cycle_mode(DisplayMode::Gpu), DisplayMode::Cpu);
        assert_eq!(cfg.next_cycle_mode(DisplayMode::Psu), DisplayMode::Cpu);

        let none = Config::parse_toml("mode = \"gpu\"\ncycle_modes = \"\"\n");
        assert!(!none.cycle_cpu && !none.cycle_gpu && !none.cycle_psu);
        assert_eq!(none.next_cycle_mode(DisplayMode::Cpu), DisplayMode::Gpu);
    }

    #[test]
    fn temp_thresholds_are_clamped_and_ordered() {
        let low = Config::parse_toml("warn_temp_c = 10\ncrit_temp_c = 20\n");
        assert_eq!(low.warn_temp_c, 40);
        assert_eq!(low.crit_temp_c, 45);

        let inverted = Config::parse_toml("warn_temp_c = 95\ncrit_temp_c = 80\n");
        assert_eq!(inverted.warn_temp_c, 95);
        assert_eq!(inverted.crit_temp_c, 95);

        let high = Config::parse_toml("warn_temp_c = 200\ncrit_temp_c = 250\n");
        assert_eq!(high.warn_temp_c, 110);
        assert_eq!(high.crit_temp_c, 115);
    }

    #[test]
    fn language_parse_and_toggle() {
        assert_eq!(Language::parse("SYSTEM"), Some(Language::System));
        assert_eq!(Language::parse("en"), Some(Language::En));
        assert_eq!(Language::parse("ru"), Some(Language::Ru));
        assert_eq!(Language::parse("zh"), Some(Language::Zh));
        assert_eq!(Language::parse("xx"), None);

        assert_eq!(Language::System.toggled(), Language::En);
        assert_eq!(Language::En.toggled(), Language::Ru);
        assert_eq!(Language::Ru.toggled(), Language::Zh);
        assert_eq!(Language::Zh.toggled(), Language::System);
        assert_eq!(Language::Zh.as_str(), "zh");
    }
}
