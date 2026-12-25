//! Zero-dependency configuration storage (`~/.config/deeprust/config.toml`).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    pub show_tray_icon: bool,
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
    pub auto_update: bool,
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
            hide_to_tray: cfg!(any(target_os = "windows", target_os = "linux")),
            show_tray_icon: cfg!(any(target_os = "windows", target_os = "linux")),
            high_priority: false,
            theme: Theme::System,
            warn_temp_c: 75,
            crit_temp_c: 88,
            blank_on_sleep: true,
            blank_on_lock: false,
            cycle_cpu: true,
            cycle_gpu: true,
            cycle_psu: true,
            hotkeys_enabled: cfg!(target_os = "windows"),
            compact_mode: false,
            always_on_top: false,
            language: Language::System,
            auto_update: true,
        }
    }
}

impl Config {
    /// Resolve the default per-user configuration file path.
    pub fn default_path() -> PathBuf {
        default_path_from_env(
            std::env::var_os("APPDATA"),
            std::env::var_os("XDG_CONFIG_HOME"),
            std::env::var_os("HOME"),
        )
    }

    /// Load config from `path`, returning defaults if the file does not exist.
    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(txt) => Self::parse_toml(&txt),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                crate::logger::log_warn(&format!(
                    "failed to load config {}: {e}; using defaults",
                    path.display()
                ));
                Self::default()
            }
        }
    }

    /// Parse our flat key-value TOML config without pulling in `serde`/`toml`.
    pub fn parse_toml(input: &str) -> Self {
        let mut cfg = Self::default();
        let mut in_root = true;
        for raw_line in input.lines() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                if line.ends_with(']') {
                    in_root = false;
                }
                continue;
            }
            if !in_root {
                continue;
            }
            let Some((k, v_raw)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val_owned = parse_toml_value(v_raw);
            let val = val_owned.as_str();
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
                "show_tray_icon" => cfg.show_tray_icon = parse_bool(val, cfg.show_tray_icon),
                "high_priority" => cfg.high_priority = parse_bool(val, cfg.high_priority),
                "theme" => {
                    if let Some(t) = Theme::parse(val) {
                        cfg.theme = t;
                    }
                }
                "warn_temp_c" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.warn_temp_c = n.clamp(40, 110) as u8;
                    }
                }
                "crit_temp_c" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.crit_temp_c = n.clamp(45, 115) as u8;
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
                "auto_update" => cfg.auto_update = parse_bool(val, cfg.auto_update),
                _ => {}
            }
        }
        cfg.warn_temp_c = cfg.warn_temp_c.clamp(40, 110);
        cfg.crit_temp_c = cfg.crit_temp_c.clamp(45, 115).max(cfg.warn_temp_c);
        // Global hotkeys and elevated process priority are implemented only on
        // Windows; Linux users bind the daemon IPC commands from their desktop
        // environment instead.
        if !cfg!(target_os = "windows") {
            cfg.hotkeys_enabled = false;
            cfg.high_priority = false;
        }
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
             show_tray_icon = {}\n\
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
             language = \"{}\"\n\
             auto_update = {}\n",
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
            self.show_tray_icon,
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
            self.auto_update,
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

    /// Save config atomically via a unique sibling temp file, `sync_all()`, and `rename`.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp_path = unique_temp_sibling(path);
        let content = self.to_toml();
        let result = (|| -> io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result
    }
}

fn default_path_from_env(
    appdata: Option<std::ffi::OsString>,
    xdg_config_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let _ = (xdg_config_home, home);
        if let Some(appdata) = appdata.filter(|v| !v.is_empty()) {
            return PathBuf::from(appdata).join("DeepRust").join("config.toml");
        }
        PathBuf::from("deeprust.toml")
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = appdata;
        if let Some(xdg) = xdg_config_home
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
        {
            return xdg.join("deeprust").join("config.toml");
        }
        if let Some(home) = home.filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join(".config")
                .join("deeprust")
                .join("config.toml");
        }
        PathBuf::from("deeprust.toml")
    }
}

fn unique_temp_sibling(path: &Path) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let tmp_name = format!(".{file_name}.{pid}.{seq}.tmp");
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

fn strip_toml_comment(raw_line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in raw_line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &raw_line[..idx],
                _ => {}
            }
        }
    }
    raw_line
}

fn parse_toml_value(v_raw: &str) -> String {
    let trimmed = v_raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        unescape_toml(&trimmed[1..trimmed.len() - 1])
    } else if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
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
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c.is_control() => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn unescape_toml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('b') => out.push('\u{08}'),
            Some('f') => out.push('\u{0c}'),
            Some('u') => {
                if let Some(decoded) = parse_unicode_escape(&mut chars, 4) {
                    out.push(decoded);
                } else {
                    out.push_str("\\u");
                }
            }
            Some('U') => {
                if let Some(decoded) = parse_unicode_escape(&mut chars, 8) {
                    out.push(decoded);
                } else {
                    out.push_str("\\U");
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn parse_unicode_escape(chars: &mut std::str::Chars<'_>, digits: usize) -> Option<char> {
    let rest = chars.as_str();
    if rest.len() < digits || !rest.is_char_boundary(digits) {
        return None;
    }
    let hex = &rest[..digits];
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let code = u32::from_str_radix(hex, 16).ok()?;
    let ch = char::from_u32(code)?;
    for _ in 0..digits {
        chars.next();
    }
    Some(ch)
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
            show_tray_icon: false,
            high_priority: cfg!(target_os = "windows"),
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
            auto_update: false,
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
        assert_eq!(cfg.hotkeys_enabled, cfg!(target_os = "windows"));
        assert!(!cfg.compact_mode);
        assert!(!cfg.always_on_top);
        assert_eq!(cfg.language, Language::System);
        assert!(cfg.auto_update);
        assert_eq!(
            cfg.show_tray_icon,
            cfg!(any(target_os = "windows", target_os = "linux"))
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn windows_only_startup_settings_are_disabled_on_non_windows() {
        let cfg = Config::parse_toml("hotkeys_enabled = true\nhigh_priority = true\n");
        assert!(!cfg.hotkeys_enabled);
        assert!(!cfg.high_priority);
        assert!(!Config::default().hotkeys_enabled);
        assert!(!Config::default().high_priority);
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

    #[test]
    fn toml_escaping_comments_sections_and_u32_clamp() {
        let orig = Config {
            fan_sensor: "chip #1 \"CPU\"\n\t\\path\r\x1b\u{0008}\u{000c}".to_string(),
            device_serial: "SN\"#\\1\x01".to_string(),
            ..Config::default()
        };
        let toml = orig.to_toml();
        assert!(!toml.contains("\n\t\\path"));
        assert!(toml.contains("\\u001B"));
        let parsed = Config::parse_toml(&toml);
        assert_eq!(parsed.fan_sensor, orig.fan_sensor);
        assert_eq!(parsed.device_serial, orig.device_serial);

        // Hash inside quotes preserved; trailing comment stripped; section keys ignored;
        // single quote pair stripped; values > 255 clamp instead of failing u8 parse.
        let tricky = "\
            fan_sensor = \"fan #2 \\\"main\\\"\" # trailing comment\n\
            device_serial = '\"quoted\"'\n\
            warn_temp_c = 300\n\
            crit_temp_c = 400\n\
            [unrelated]\n\
            mode = \"psu\"\n\
            warn_temp_c = 50\n";
        let cfg = Config::parse_toml(tricky);
        assert_eq!(cfg.fan_sensor, "fan #2 \"main\"");
        assert_eq!(cfg.device_serial, "\"quoted\"");
        assert_eq!(cfg.mode, DisplayMode::Cpu);
        assert_eq!(cfg.warn_temp_c, 110);
        assert_eq!(cfg.crit_temp_c, 115);

        // Only a single enclosing quote pair is stripped.
        assert_eq!(parse_toml_value("\"\"\""), "\"");
        assert_eq!(unescape_toml("\\u0041\\U00000042\\uZZZZ"), "AB\\uZZZZ");
    }

    #[test]
    fn atomic_save_replaces_file_without_leftover_temp() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("deeprust-cfg-save-{}-{nanos}", std::process::id()));
        let path = dir.join("config.toml");

        let first = Config {
            mode: DisplayMode::Gpu,
            fan_sensor: "fan #1".to_string(),
            ..Config::default()
        };
        first.save(&path).unwrap();
        assert_eq!(Config::load_or_default(&path), first);

        let second = Config {
            mode: DisplayMode::Psu,
            warn_temp_c: 82,
            ..first.clone()
        };
        second.save(&path).unwrap();
        assert_eq!(Config::load_or_default(&path), second);

        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["config.toml".to_string()]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_path_ignores_empty_and_relative_env() {
        let empty = Some(std::ffi::OsString::from(""));
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                default_path_from_env(empty, None, None),
                PathBuf::from("deeprust.toml")
            );
            assert_eq!(
                default_path_from_env(
                    Some(std::ffi::OsString::from(r"C:\Users\me\AppData")),
                    None,
                    None
                ),
                PathBuf::from(r"C:\Users\me\AppData")
                    .join("DeepRust")
                    .join("config.toml")
            );
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert_eq!(
                default_path_from_env(
                    None,
                    Some(std::ffi::OsString::from("relative/cfg")),
                    Some(std::ffi::OsString::from("/home/alice")),
                ),
                PathBuf::from("/home/alice/.config/deeprust/config.toml")
            );
            assert_eq!(
                default_path_from_env(None, empty.clone(), empty),
                PathBuf::from("deeprust.toml")
            );
            assert_eq!(
                default_path_from_env(
                    None,
                    Some(std::ffi::OsString::from("/xdg/cfg")),
                    Some(std::ffi::OsString::from("/home/alice")),
                ),
                PathBuf::from("/xdg/cfg/deeprust/config.toml")
            );
        }
    }
}
