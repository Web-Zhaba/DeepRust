//! Zero-dependency fan / chassis RGB LED controller (`rgb.toml`).
//!
//! Directly speaks the ASUS Aura USB HID protocol (`VID 0x0B05`, 65-byte reports,
//! report ID `0xEC`) with pure `std` + built-in OS APIs:
//! - **Windows**: `setupapi.dll`, `hid.dll`, and `kernel32.dll` (no Admin required).
//! - **Linux**: `/sys/class/hidraw/hidraw*` + `/dev/hidrawX`.
//!
//! Performance design:
//! - `Off`, `Static`, and all native MCU modes (`HwBreathing`, `HwFlashing`,
//!   `HwColorCycle`, `HwRainbow`, `HwChaseFade`) send packets **only on change**
//!   (0.00% idle CPU, keep running after app exit).
//! - `TempReactive` updates only when temperature changes the mapped RGB by >= 1 LSB
//!   and piggybacks on existing telemetry polling (zero extra timers or sensors).
//! - Animated Direct modes (`Breathing`, `RainbowWave`, `ColorCycle`, `Comet`,
//!   `DualGradient`, `Pulse`) stream into a single stack-allocated `[u8; 65]` packet
//!   with zero heap allocation (~20 Hz LEDs, 10 Hz throttled UI preview).

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Official USB Vendor ID for ASUSTeK Computer Inc.
pub const ASUS_VID: u16 = 0x0B05;

/// Known ASUS Aura USB motherboard LED controller PIDs (`UP=0xFF72`, `U=0x00A1`, 65B reports).
pub const KNOWN_AURA_PIDS: &[u16] = &[
    0x19AF, // TUF / ROG / Prime 600/700/AM5 series (verified on TUF GAMING A620M-PLUS WIFI)
    0x18F3, // X570 / B550 / Z490 / Z590 series
    0x1939, // Z590 / B560 variants
    0x18A3, // Early Aura USB controller
    0x1A52, // Newer Aura USB variants
    0x1B08, 0x1B2D, 0x1B62,
];

pub const AURA_REPORT_SIZE: usize = 65;
pub const AURA_REPORT_ID: u8 = 0xEC;
pub const MAX_DIRECT_LEDS_PER_PKT: usize = 20;
pub const MAX_CONFIG_LEDS: u8 = 60;
pub const MAX_ANIM_FPS_INTERVAL: Duration = Duration::from_millis(50); // 20 Hz

/// Channel selector representing all addressable headers on the controller.
pub const CHANNEL_ALL: u8 = 0xFF;

/// Number of user-editable favorite color slots.
pub const FAVORITE_COUNT: usize = 6;

/// DeepCool brand cyan-teal color (`#00D8F5`, hue ~188° calibrated from live CH270-DIGITAL logo halo).
pub const DEEPCOOL_BRAND_RGB: [u8; 3] = [0x00, 0xD8, 0xF5];

/// Convert RGB (`0..=255`) to HSV (`h` in `0.0..360.0`, `s` and `v` in `0.0..=1.0`).
pub fn rgb_to_hsv(c: [u8; 3]) -> (f32, f32, f32) {
    let r = c[0] as f32 / 255.0;
    let g = c[1] as f32 / 255.0;
    let b = c[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= f32::EPSILON {
        0.0
    } else if (max - r).abs() <= f32::EPSILON {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() <= f32::EPSILON {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= f32::EPSILON { 0.0 } else { d / max };
    (h, s, max)
}

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Built-in quick color swatches (Rust Orange first, matching DeepRust palette).
pub const COLOR_PRESETS: [([u8; 3], &str); 10] = [
    ([217, 88, 38], "Rust"),
    ([255, 45, 0], "Flame"),
    ([255, 170, 0], "Amber"),
    ([255, 225, 40], "Gold"),
    ([46, 210, 110], "Emerald"),
    ([0, 210, 255], "Cyan"),
    ([35, 115, 255], "Cobalt"),
    ([150, 55, 255], "Violet"),
    ([255, 40, 140], "Rose"),
    ([242, 236, 228], "Ice"),
];

/// Default user favorite color slots.
pub const DEFAULT_FAVORITES: [[u8; 3]; FAVORITE_COUNT] = [
    [217, 88, 38],   // DeepRust Orange
    [0, 210, 255],   // Electric Cyan
    [46, 210, 110],  // Emerald
    [150, 55, 255],  // Violet
    [255, 40, 140],  // Rose
    [242, 236, 228], // Warm Ice
];

/// Default 4-stop thermal curve `(temp_c, rgb)`.
pub const DEFAULT_TEMP_STOPS: [(u8, [u8; 3]); 4] = [
    (35, [0, 175, 255]),  // Cool cyan
    (55, [40, 220, 110]), // Normal green
    (72, [245, 175, 20]), // Warm amber
    (86, [235, 30, 30]),  // Critical red
];

/// Built-in lighting scenes / profiles (`Work`, `Game`, `Night`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RgbSceneId {
    Work,
    Game,
    Night,
}

impl RgbSceneId {
    pub const ALL: [Self; 3] = [Self::Work, Self::Game, Self::Night];

    pub const fn index(self) -> usize {
        match self {
            Self::Work => 0,
            Self::Game => 1,
            Self::Night => 2,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::Game => "game",
            Self::Night => "night",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "work" | "office" | "calm" => Some(Self::Work),
            "game" | "gaming" | "play" => Some(Self::Game),
            "night" | "sleep" | "dim" => Some(Self::Night),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Work => Self::Game,
            Self::Game => Self::Night,
            Self::Night => Self::Work,
        }
    }
}

/// Saved snapshot of lighting settings for a scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbScene {
    pub mode: RgbMode,
    pub primary_color: [u8; 3],
    pub secondary_color: [u8; 3],
    pub brightness: u8,
    pub speed: u8,
    pub reverse: bool,
}

impl RgbScene {
    pub const fn defaults() -> [Self; 3] {
        [
            // Work: calm static DeepRust Orange, 70% brightness, 0% CPU
            Self {
                mode: RgbMode::Static,
                primary_color: [217, 88, 38],
                secondary_color: [0, 190, 255],
                brightness: 70,
                speed: 4,
                reverse: false,
            },
            // Game: vibrant Cyan <-> Rose dual wave
            Self {
                mode: RgbMode::DualGradient,
                primary_color: [0, 210, 255],
                secondary_color: [255, 40, 140],
                brightness: 90,
                speed: 6,
                reverse: false,
            },
            // Night: subtle warm amber breathing, low 20% brightness
            Self {
                mode: RgbMode::Static,
                primary_color: [217, 88, 38],
                secondary_color: [180, 70, 20],
                brightness: 20,
                speed: 2,
                reverse: false,
            },
        ]
    }
}

/// Lighting mode for PC fans / ARGB headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RgbMode {
    /// LEDs off (hardware mode `0x00`, 0% CPU).
    Off,
    /// Solid single color scaled by brightness (0% CPU after apply).
    Static,
    /// Smooth breathing fade in primary color (speed adjustable).
    Breathing,
    /// Per-LED flowing rainbow wave around the fan ring (speed + direction).
    RainbowWave,
    /// Smooth full-ring HSV hue cycling (speed adjustable).
    ColorCycle,
    /// Spinning glowing comet tail around the fan ring (color + speed + direction).
    Comet,
    /// Smooth rotating gradient between primary and secondary colors (speed + direction).
    DualGradient,
    /// Crisp rhythmic pulse in primary color (speed adjustable).
    Pulse,
    /// Color smoothly tracks live CPU or GPU temperature (uses existing telemetry).
    TempReactive,
    /// Native motherboard MCU Breathing (`0x02`, 0% CPU, persists after exit).
    HwBreathing,
    /// Native motherboard MCU Flashing (`0x03`, 0% CPU, persists after exit).
    HwFlashing,
    /// Native motherboard MCU Color Cycle (`0x04`, 0% CPU, persists after exit).
    HwColorCycle,
    /// Native motherboard MCU Rainbow (`0x05`, 0% CPU, persists after exit).
    HwRainbow,
    /// Native motherboard MCU Chase Fade (`0x06`, 0% CPU, persists after exit).
    HwChaseFade,
}

impl RgbMode {
    pub const ALL: [Self; 14] = [
        Self::Static,
        Self::Breathing,
        Self::RainbowWave,
        Self::ColorCycle,
        Self::Comet,
        Self::DualGradient,
        Self::Pulse,
        Self::TempReactive,
        Self::HwBreathing,
        Self::HwFlashing,
        Self::HwColorCycle,
        Self::HwRainbow,
        Self::HwChaseFade,
        Self::Off,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Static => "static",
            Self::Breathing => "breathing",
            Self::RainbowWave => "rainbow_wave",
            Self::ColorCycle => "color_cycle",
            Self::Comet => "comet",
            Self::DualGradient => "dual_gradient",
            Self::Pulse => "pulse",
            Self::TempReactive => "temp_reactive",
            Self::HwBreathing => "hw_breathing",
            Self::HwFlashing => "hw_flashing",
            Self::HwColorCycle => "hw_color_cycle",
            Self::HwRainbow => "hw_rainbow",
            Self::HwChaseFade => "hw_chase_fade",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "static" | "solid" => Some(Self::Static),
            "breathing" | "breath" => Some(Self::Breathing),
            "rainbow_wave" | "rainbow" | "wave" => Some(Self::RainbowWave),
            "color_cycle" | "cycle" | "spectrum" => Some(Self::ColorCycle),
            "comet" | "chase" => Some(Self::Comet),
            "dual_gradient" | "gradient" | "dual" => Some(Self::DualGradient),
            "pulse" | "strobe" | "heartbeat" => Some(Self::Pulse),
            "temp_reactive" | "temp" | "temperature" => Some(Self::TempReactive),
            "hw_breathing" | "mcu_breathing" => Some(Self::HwBreathing),
            "hw_flashing" | "mcu_flashing" | "hw_strobe" => Some(Self::HwFlashing),
            "hw_color_cycle" | "hw_cycle" | "mcu_cycle" => Some(Self::HwColorCycle),
            "hw_rainbow" | "hardware_rainbow" | "mcu_rainbow" => Some(Self::HwRainbow),
            "hw_chase_fade" | "hw_chase" | "mcu_chase" => Some(Self::HwChaseFade),
            _ => None,
        }
    }

    /// Native MCU opcode (`0xEC 0x35`) if this mode executes directly on the motherboard controller.
    pub const fn mcu_opcode(self) -> Option<u8> {
        match self {
            Self::Off => Some(0x00),
            Self::HwBreathing => Some(0x02),
            Self::HwFlashing => Some(0x03),
            Self::HwColorCycle => Some(0x04),
            Self::HwRainbow => Some(0x05),
            Self::HwChaseFade => Some(0x06),
            _ => None,
        }
    }

    /// True if this mode executes entirely on the motherboard MCU with 0% CPU.
    pub const fn is_mcu_mode(self) -> bool {
        self.mcu_opcode().is_some()
    }

    /// True if this mode runs continuously on a lightweight Direct-mode animation timer.
    pub const fn is_animated(self) -> bool {
        matches!(
            self,
            Self::Breathing
                | Self::RainbowWave
                | Self::ColorCycle
                | Self::Comet
                | Self::DualGradient
                | Self::Pulse
        )
    }

    /// True if this mode uses the primary color picker.
    pub const fn uses_primary_color(self) -> bool {
        matches!(
            self,
            Self::Static
                | Self::Breathing
                | Self::Comet
                | Self::DualGradient
                | Self::Pulse
                | Self::HwBreathing
                | Self::HwFlashing
                | Self::HwChaseFade
        )
    }

    /// True if this mode uses the secondary color picker.
    pub const fn uses_secondary_color(self) -> bool {
        matches!(self, Self::DualGradient)
    }

    /// True if this mode respects the animation speed slider.
    pub const fn uses_speed(self) -> bool {
        self.is_animated()
    }

    /// True if this mode respects animation direction (clockwise / CCW).
    pub const fn uses_direction(self) -> bool {
        matches!(self, Self::RainbowWave | Self::Comet | Self::DualGradient)
    }

    /// True if this mode uses the brightness slider in software.
    pub const fn uses_brightness(self) -> bool {
        !matches!(self, Self::Off | Self::HwRainbow | Self::HwColorCycle)
    }
}

/// Temperature source for [`RgbMode::TempReactive`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RgbTempSource {
    Cpu,
    Gpu,
}

impl RgbTempSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            _ => None,
        }
    }
}

/// Persisted RGB lighting configuration (`rgb.toml`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbConfig {
    pub enabled: bool,
    pub mode: RgbMode,
    pub primary_color: [u8; 3],
    pub secondary_color: [u8; 3],
    /// Global brightness percentage (`0..=100`).
    pub brightness: u8,
    /// Animation speed step (`1..=10`).
    pub speed: u8,
    /// Reverse ring animation direction.
    pub reverse: bool,
    /// LED count per fan / ring (`1..=60`). Default `16` matches standard ARGB fan rings.
    pub led_count: u8,
    /// Target channel (`CHANNEL_ALL = 0xFF` or `0..=3`).
    pub target_channel: u8,
    /// Sensor for `TempReactive` mode.
    pub temp_source: RgbTempSource,
    /// Customizable 4-stop thermal gradient `(temp_c, [r,g,b])`.
    pub temp_stops: [(u8, [u8; 3]); 4],
    /// Flash red alert when CPU/GPU temp reaches or exceeds `crit_temp_c`.
    pub crit_alert_flash: bool,
    /// Automatically follow DeepRust theme accent color.
    pub sync_accent: bool,
    /// Automatically dim lighting during night hours.
    pub night_enabled: bool,
    /// Night schedule start hour (`0..=23`, default 23).
    pub night_start_hour: u8,
    /// Night schedule end hour (`0..=23`, default 7).
    pub night_end_hour: u8,
    /// Brightness cap (`0..=100`) applied during night hours.
    pub night_brightness: u8,
    /// Automatically turn LEDs off when PC enters sleep and restore on wake.
    pub off_on_sleep: bool,
    /// Automatically turn LEDs off when exiting DeepRust.
    pub off_on_exit: bool,
    /// Currently selected quick scene (`None` if modified manually).
    pub active_scene: Option<RgbSceneId>,
    /// Stored snapshots for `Work`, `Game`, and `Night`.
    pub scenes: [RgbScene; 3],
    /// 6 user-editable favorite color swatches.
    pub favorites: [[u8; 3]; FAVORITE_COUNT],
}

impl Default for RgbConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: RgbMode::Static,
            primary_color: [217, 88, 38], // DeepRust Orange (#D95826)
            secondary_color: [0, 190, 255],
            brightness: 80,
            speed: 5,
            reverse: false,
            led_count: 16,
            target_channel: CHANNEL_ALL,
            temp_source: RgbTempSource::Cpu,
            temp_stops: DEFAULT_TEMP_STOPS,
            crit_alert_flash: true,
            sync_accent: false,
            night_enabled: false,
            night_start_hour: 23,
            night_end_hour: 7,
            night_brightness: 25,
            off_on_sleep: true,
            off_on_exit: false,
            active_scene: Some(RgbSceneId::Work),
            scenes: RgbScene::defaults(),
            favorites: DEFAULT_FAVORITES,
        }
    }
}

impl RgbConfig {
    pub fn default_path() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
                return PathBuf::from(appdata).join("DeepRust").join("rgb.toml");
            }
            PathBuf::from("rgb.toml")
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                let p = PathBuf::from(xdg);
                if p.is_absolute() {
                    return p.join("deeprust").join("rgb.toml");
                }
            }
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                return PathBuf::from(home)
                    .join(".config")
                    .join("deeprust")
                    .join("rgb.toml");
            }
            PathBuf::from("rgb.toml")
        }
    }

    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(txt) => Self::parse_toml(&txt),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                crate::logger::log_warn(&format!(
                    "failed to load rgb config {}: {e}; using defaults",
                    path.display()
                ));
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => {
                fs::create_dir_all(p)?;
                p
            }
            _ => Path::new("."),
        };
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("rgb.toml");
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{fname}.tmp-{}-{seq}", std::process::id()));
        let content = self.to_toml();

        let write_res = (|| -> io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_res
    }

    /// Apply a stored scene snapshot to the active settings.
    pub fn apply_scene(&mut self, id: RgbSceneId) {
        let sc = self.scenes[id.index()];
        self.mode = sc.mode;
        self.enabled = sc.mode != RgbMode::Off;
        self.primary_color = sc.primary_color;
        self.secondary_color = sc.secondary_color;
        self.brightness = sc.brightness.min(100);
        self.speed = sc.speed.clamp(1, 10);
        self.reverse = sc.reverse;
        self.active_scene = Some(id);
    }

    /// Store the current active settings back into the selected scene slot.
    pub fn save_current_to_scene(&mut self, id: RgbSceneId) {
        self.scenes[id.index()] = RgbScene {
            mode: self.effective_mode(),
            primary_color: self.primary_color,
            secondary_color: self.secondary_color,
            brightness: self.brightness.min(100),
            speed: self.speed.clamp(1, 10),
            reverse: self.reverse,
        };
        self.active_scene = Some(id);
    }

    /// Return true if `hour` (`0..=23`) falls inside the night dim schedule.
    pub fn is_night_hour(&self, hour: u8) -> bool {
        if !self.night_enabled {
            return false;
        }
        let h = hour % 24;
        let s = self.night_start_hour % 24;
        let e = self.night_end_hour % 24;
        if s == e {
            true
        } else if s < e {
            h >= s && h < e
        } else {
            h >= s || h < e
        }
    }

    /// Effective brightness accounting for the night schedule cap.
    pub fn effective_brightness(&self, hour: u8) -> u8 {
        let b = self.brightness.min(100);
        if self.is_night_hour(hour) {
            b.min(self.night_brightness.min(100))
        } else {
            b
        }
    }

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
            let val = v_raw.trim().trim_matches('"');
            match key {
                "enabled" => cfg.enabled = parse_bool(val, cfg.enabled),
                "mode" => {
                    if let Some(m) = RgbMode::parse(val) {
                        cfg.mode = m;
                    }
                }
                "primary_color" => {
                    if let Some(c) = parse_hex_color(val) {
                        cfg.primary_color = c;
                    }
                }
                "secondary_color" => {
                    if let Some(c) = parse_hex_color(val) {
                        cfg.secondary_color = c;
                    }
                }
                "brightness" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.brightness = v.min(100);
                    }
                }
                "speed" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.speed = v.clamp(1, 10);
                    }
                }
                "reverse" => cfg.reverse = parse_bool(val, cfg.reverse),
                "led_count" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.led_count = v.clamp(1, MAX_CONFIG_LEDS);
                    }
                }
                "target_channel" => {
                    if val.eq_ignore_ascii_case("all") {
                        cfg.target_channel = CHANNEL_ALL;
                    } else if let Ok(v) = val.parse::<u8>() {
                        cfg.target_channel = if v < 4 { v } else { CHANNEL_ALL };
                    }
                }
                "temp_source" => {
                    if let Some(s) = RgbTempSource::parse(val) {
                        cfg.temp_source = s;
                    }
                }
                "temp_stops" => {
                    if let Some(stops) = parse_temp_stops(val) {
                        cfg.temp_stops = stops;
                    }
                }
                "crit_alert_flash" => cfg.crit_alert_flash = parse_bool(val, cfg.crit_alert_flash),
                "sync_accent" => cfg.sync_accent = parse_bool(val, cfg.sync_accent),
                "night_enabled" => cfg.night_enabled = parse_bool(val, cfg.night_enabled),
                "night_start_hour" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.night_start_hour = v % 24;
                    }
                }
                "night_end_hour" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.night_end_hour = v % 24;
                    }
                }
                "night_brightness" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.night_brightness = v.min(100);
                    }
                }
                "off_on_sleep" => cfg.off_on_sleep = parse_bool(val, cfg.off_on_sleep),
                "off_on_exit" => cfg.off_on_exit = parse_bool(val, cfg.off_on_exit),
                "active_scene" => {
                    cfg.active_scene = if val.is_empty() || val.eq_ignore_ascii_case("none") {
                        None
                    } else {
                        RgbSceneId::parse(val)
                    };
                }
                "favorites" => {
                    if let Some(favs) = parse_favorites(val) {
                        cfg.favorites = favs;
                    }
                }
                other => {
                    for sc_id in RgbSceneId::ALL {
                        let prefix = format!("scene_{}_", sc_id.as_str());
                        if let Some(field) = other.strip_prefix(&prefix) {
                            let sc = &mut cfg.scenes[sc_id.index()];
                            match field {
                                "mode" => {
                                    if let Some(m) = RgbMode::parse(val) {
                                        sc.mode = m;
                                    }
                                }
                                "primary" => {
                                    if let Some(c) = parse_hex_color(val) {
                                        sc.primary_color = c;
                                    }
                                }
                                "secondary" => {
                                    if let Some(c) = parse_hex_color(val) {
                                        sc.secondary_color = c;
                                    }
                                }
                                "brightness" => {
                                    if let Ok(v) = val.parse::<u8>() {
                                        sc.brightness = v.min(100);
                                    }
                                }
                                "speed" => {
                                    if let Ok(v) = val.parse::<u8>() {
                                        sc.speed = v.clamp(1, 10);
                                    }
                                }
                                "reverse" => sc.reverse = parse_bool(val, sc.reverse),
                                _ => {}
                            }
                            break;
                        }
                    }
                }
            }
        }
        cfg
    }

    pub fn to_toml(&self) -> String {
        let ch_str = if self.target_channel == CHANNEL_ALL {
            "all".to_string()
        } else {
            self.target_channel.to_string()
        };
        let active_scene_str = self.active_scene.map(RgbSceneId::as_str).unwrap_or("none");
        let mut out = format!(
            "# DeepRust RGB lighting configuration\n\
             enabled = {}\n\
             mode = \"{}\"\n\
             primary_color = \"{}\"\n\
             secondary_color = \"{}\"\n\
             brightness = {}\n\
             speed = {}\n\
             reverse = {}\n\
             led_count = {}\n\
             target_channel = \"{}\"\n\
             temp_source = \"{}\"\n\
             temp_stops = \"{}\"\n\
             crit_alert_flash = {}\n\
             sync_accent = {}\n\
             night_enabled = {}\n\
             night_start_hour = {}\n\
             night_end_hour = {}\n\
             night_brightness = {}\n\
             off_on_sleep = {}\n\
             off_on_exit = {}\n\
             active_scene = \"{}\"\n\
             favorites = \"{}\"\n",
            self.enabled,
            self.mode.as_str(),
            format_hex_color(self.primary_color),
            format_hex_color(self.secondary_color),
            self.brightness.min(100),
            self.speed.clamp(1, 10),
            self.reverse,
            self.led_count.clamp(1, MAX_CONFIG_LEDS),
            ch_str,
            self.temp_source.as_str(),
            format_temp_stops(&self.temp_stops),
            self.crit_alert_flash,
            self.sync_accent,
            self.night_enabled,
            self.night_start_hour % 24,
            self.night_end_hour % 24,
            self.night_brightness.min(100),
            self.off_on_sleep,
            self.off_on_exit,
            active_scene_str,
            format_favorites(&self.favorites),
        );
        for sc_id in RgbSceneId::ALL {
            let sc = &self.scenes[sc_id.index()];
            let p = sc_id.as_str();
            out.push_str(&format!(
                "\nscene_{p}_mode = \"{}\"\n\
                 scene_{p}_primary = \"{}\"\n\
                 scene_{p}_secondary = \"{}\"\n\
                 scene_{p}_brightness = {}\n\
                 scene_{p}_speed = {}\n\
                 scene_{p}_reverse = {}\n",
                sc.mode.as_str(),
                format_hex_color(sc.primary_color),
                format_hex_color(sc.secondary_color),
                sc.brightness.min(100),
                sc.speed.clamp(1, 10),
                sc.reverse,
            ));
        }
        out
    }

    pub fn effective_mode(&self) -> RgbMode {
        if !self.enabled {
            RgbMode::Off
        } else {
            self.mode
        }
    }
}

pub fn format_hex_color(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

pub fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

fn format_favorites(favs: &[[u8; 3]; FAVORITE_COUNT]) -> String {
    favs.iter()
        .map(|c| format_hex_color(*c))
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_favorites(s: &str) -> Option<[[u8; 3]; FAVORITE_COUNT]> {
    let mut out = DEFAULT_FAVORITES;
    let mut count = 0usize;
    for part in s.split(',') {
        if count >= FAVORITE_COUNT {
            break;
        }
        if let Some(c) = parse_hex_color(part) {
            out[count] = c;
            count += 1;
        }
    }
    if count > 0 {
        Some(out)
    } else {
        None
    }
}

fn format_temp_stops(stops: &[(u8, [u8; 3]); 4]) -> String {
    stops
        .iter()
        .map(|(t, c)| format!("{t}:{}", format_hex_color(*c)))
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_temp_stops(s: &str) -> Option<[(u8, [u8; 3]); 4]> {
    let mut out = DEFAULT_TEMP_STOPS;
    let mut count = 0usize;
    for part in s.split(',') {
        if count >= 4 {
            break;
        }
        let (t_s, c_s) = part.trim().split_once(':')?;
        let t = t_s.trim().parse::<u8>().ok()?.clamp(15, 115);
        let c = parse_hex_color(c_s)?;
        out[count] = (t, c);
        count += 1;
    }
    if count == 4 {
        out.sort_by_key(|(t, _)| *t);
        Some(out)
    } else {
        None
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..i],
            _ => {}
        }
    }
    line
}

fn parse_bool(s: &str, default: bool) -> bool {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => true,
        "false" | "0" | "no" | "off" => false,
        _ => default,
    }
}

/// Read the OS local hour (`0..=23`) with zero external dependencies.
pub fn current_local_hour() -> u8 {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct SystemTimeWin {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(st: *mut SystemTimeWin);
        }
        let mut st = SystemTimeWin {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            ms: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        (st.hour % 24) as u8
    }
    #[cfg(target_os = "linux")]
    {
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const i8,
        }
        extern "C" {
            fn time(t: *mut i64) -> i64;
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        let mut t = 0i64;
        unsafe {
            time(&mut t);
            let mut tm = std::mem::zeroed::<Tm>();
            if !localtime_r(&t, &mut tm).is_null() {
                return (tm.tm_hour.clamp(0, 23)) as u8;
            }
        }
        12
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        12
    }
}

/// Discovered RGB controller metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbDeviceInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub firmware: String,
    pub argb_headers: u8,
}

/// Live status reported to the GUI / CLI / MCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbStatus {
    pub connected: bool,
    pub demo: bool,
    pub device_name: String,
    pub firmware: String,
    pub argb_headers: u8,
    pub last_error: String,
    pub night_active: bool,
    pub crit_alert_active: bool,
}

impl Default for RgbStatus {
    fn default() -> Self {
        Self {
            connected: false,
            demo: false,
            device_name: String::new(),
            firmware: String::new(),
            argb_headers: 3,
            last_error: String::new(),
            night_active: false,
            crit_alert_active: false,
        }
    }
}

/// Errors from the RGB HID backend.
#[derive(Debug)]
pub enum RgbError {
    NotFound,
    Io(io::Error),
    UnsupportedOs,
}

impl fmt::Display for RgbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(
                f,
                "no compatible RGB controller found (ASUS Aura USB 0x0B05)"
            ),
            Self::Io(e) => write!(f, "RGB HID I/O error: {e}"),
            Self::UnsupportedOs => write!(f, "RGB HID backend is not supported on this OS"),
        }
    }
}

impl From<io::Error> for RgbError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

// ---------------------------------------------------------------------------
// Color & Animation Math (zero allocation)
// ---------------------------------------------------------------------------

#[inline]
pub fn scale_brightness(c: [u8; 3], brightness_pct: u8) -> [u8; 3] {
    let b = (brightness_pct.min(100) as u32) * 255 / 100;
    [
        ((c[0] as u32 * b) / 255) as u8,
        ((c[1] as u32 * b) / 255) as u8,
        ((c[2] as u32 * b) / 255) as u8,
    ]
}

#[inline]
pub fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    [
        (a[0] as f32 * inv + b[0] as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (a[1] as f32 * inv + b[1] as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (a[2] as f32 * inv + b[2] as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8,
    ]
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Map a live temperature (°C) using custom 4-stop thermal curve.
pub fn temp_to_rgb_stops(temp_c: f32, stops: &[(u8, [u8; 3]); 4]) -> [u8; 3] {
    if !temp_c.is_finite() || temp_c <= 0.0 {
        return stops[0].1;
    }
    if temp_c <= stops[0].0 as f32 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let (t0, c0) = (pair[0].0 as f32, pair[0].1);
        let (t1, c1) = (pair[1].0 as f32, pair[1].1);
        if temp_c <= t1 {
            let span = (t1 - t0).max(1.0);
            return lerp_rgb(c0, c1, (temp_c - t0) / span);
        }
    }
    stops[3].1
}

/// Map a live CPU/GPU temperature (°C) using the default thermal gradient.
pub fn temp_to_rgb(temp_c: f32) -> [u8; 3] {
    temp_to_rgb_stops(temp_c, &DEFAULT_TEMP_STOPS)
}

#[inline]
pub fn speed_to_hz(speed: u8) -> f32 {
    match speed.clamp(1, 10) {
        1 => 0.12,
        2 => 0.20,
        3 => 0.30,
        4 => 0.44,
        5 => 0.60,
        6 => 0.80,
        7 => 1.05,
        8 => 1.35,
        9 => 1.75,
        _ => 2.25,
    }
}

/// Compute per-LED colors for the current animation `phase` (0.0..1.0) into `out`.
pub fn render_led_frame(
    cfg: &RgbConfig,
    phase: f32,
    temp_c: f32,
    brightness_override: Option<u8>,
    crit_flash_on: bool,
    out: &mut [[u8; 3]],
) {
    let n = out.len();
    if n == 0 {
        return;
    }
    let mode = cfg.effective_mode();
    let bright = brightness_override.unwrap_or(cfg.brightness).min(100);

    if crit_flash_on && mode != RgbMode::Off {
        let flash = if phase.rem_euclid(1.0) < 0.5 {
            scale_brightness([255, 24, 16], bright.max(60))
        } else {
            scale_brightness([50, 4, 4], bright.max(30))
        };
        out.fill(flash);
        return;
    }

    let inv_n = 1.0 / n as f32;
    let p = phase.rem_euclid(1.0);
    let dir_p = if cfg.reverse {
        (1.0 - p).rem_euclid(1.0)
    } else {
        p
    };

    match mode {
        RgbMode::Off => {
            out.fill([0, 0, 0]);
        }
        RgbMode::Static => {
            out.fill(scale_brightness(cfg.primary_color, bright));
        }
        RgbMode::Breathing | RgbMode::HwBreathing => {
            let wave = 0.5 - 0.5 * (p * std::f32::consts::TAU).cos();
            let eased = 0.06 + 0.94 * (wave * wave * (3.0 - 2.0 * wave));
            let c = scale_brightness(
                [
                    (cfg.primary_color[0] as f32 * eased).round() as u8,
                    (cfg.primary_color[1] as f32 * eased).round() as u8,
                    (cfg.primary_color[2] as f32 * eased).round() as u8,
                ],
                bright,
            );
            out.fill(c);
        }
        RgbMode::HwFlashing => {
            let c = if p < 0.35 {
                scale_brightness(cfg.primary_color, bright)
            } else {
                [0, 0, 0]
            };
            out.fill(c);
        }
        RgbMode::RainbowWave | RgbMode::HwRainbow => {
            let eff_bright = if mode == RgbMode::HwRainbow {
                100
            } else {
                bright
            };
            let v = eff_bright as f32 / 100.0;
            for (i, slot) in out.iter_mut().enumerate() {
                let hue = ((i as f32 * inv_n) + dir_p) * 360.0;
                *slot = hsv_to_rgb(hue, 1.0, v);
            }
        }
        RgbMode::ColorCycle | RgbMode::HwColorCycle => {
            let eff_bright = if mode == RgbMode::HwColorCycle {
                100
            } else {
                bright
            };
            out.fill(hsv_to_rgb(p * 360.0, 1.0, eff_bright as f32 / 100.0));
        }
        RgbMode::Comet | RgbMode::HwChaseFade => {
            let base = scale_brightness(cfg.primary_color, bright);
            for (i, slot) in out.iter_mut().enumerate() {
                let pos = i as f32 * inv_n;
                let dist = (dir_p - pos).rem_euclid(1.0);
                let tail = (1.0 - dist * 1.45).clamp(0.0, 1.0);
                let intensity = 0.04 + 0.96 * tail * tail;
                *slot = [
                    (base[0] as f32 * intensity).round() as u8,
                    (base[1] as f32 * intensity).round() as u8,
                    (base[2] as f32 * intensity).round() as u8,
                ];
            }
        }
        RgbMode::DualGradient => {
            let c1 = scale_brightness(cfg.primary_color, bright);
            let c2 = scale_brightness(cfg.secondary_color, bright);
            for (i, slot) in out.iter_mut().enumerate() {
                let ang = ((i as f32 * inv_n) + dir_p) * std::f32::consts::TAU;
                let t = 0.5 + 0.5 * ang.sin();
                *slot = lerp_rgb(c1, c2, t);
            }
        }
        RgbMode::Pulse => {
            let a = if p < 0.14 {
                p / 0.14
            } else if p < 0.42 {
                (1.0 - (p - 0.14) / 0.28).powf(2.0)
            } else if p < 0.50 {
                (p - 0.42) / 0.08 * 0.75
            } else if p < 0.78 {
                (1.0 - (p - 0.50) / 0.28).powf(2.0) * 0.75
            } else {
                0.0
            };
            let intensity = (0.05 + 0.95 * a).clamp(0.0, 1.0);
            let c = scale_brightness(
                [
                    (cfg.primary_color[0] as f32 * intensity).round() as u8,
                    (cfg.primary_color[1] as f32 * intensity).round() as u8,
                    (cfg.primary_color[2] as f32 * intensity).round() as u8,
                ],
                bright,
            );
            out.fill(c);
        }
        RgbMode::TempReactive => {
            out.fill(scale_brightness(
                temp_to_rgb_stops(temp_c, &cfg.temp_stops),
                bright,
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// ASUS Aura USB Packet Encoders
// ---------------------------------------------------------------------------

pub fn build_aura_mode_packet(channel: u8, mode_byte: u8) -> [u8; AURA_REPORT_SIZE] {
    let mut pkt = [0u8; AURA_REPORT_SIZE];
    pkt[0] = AURA_REPORT_ID;
    pkt[1] = 0x35;
    pkt[2] = channel;
    pkt[5] = mode_byte;
    pkt
}

pub fn build_aura_effect_color_packet(color: [u8; 3]) -> [u8; AURA_REPORT_SIZE] {
    build_aura_effect_color_packet_for_channel(CHANNEL_ALL, color)
}

/// Build an ASUS Aura `0xEC 0x36` effect color packet scoped to all channels
/// (`CHANNEL_ALL` -> mask `0xFF, 0xFF`) or a single wire channel (`0..=3` -> `1 << ch`).
pub fn build_aura_effect_color_packet_for_channel(
    target_channel: u8,
    color: [u8; 3],
) -> [u8; AURA_REPORT_SIZE] {
    let mut pkt = [0u8; AURA_REPORT_SIZE];
    pkt[0] = AURA_REPORT_ID;
    pkt[1] = 0x36;
    pkt[2] = 0x00; // start channel
    if target_channel == CHANNEL_ALL {
        pkt[3] = 0xFF; // mask hi
        pkt[4] = 0xFF; // mask lo
    } else {
        let mask: u16 = 1u16 << target_channel.min(3);
        pkt[3] = (mask >> 8) as u8; // mask hi
        pkt[4] = (mask & 0xFF) as u8; // mask lo
    }
    for i in 0..16 {
        pkt[5 + i * 3] = color[0];
        pkt[6 + i * 3] = color[1];
        pkt[7 + i * 3] = color[2];
    }
    pkt
}

pub fn build_aura_commit_packet() -> [u8; AURA_REPORT_SIZE] {
    let mut pkt = [0u8; AURA_REPORT_SIZE];
    pkt[0] = AURA_REPORT_ID;
    pkt[1] = 0x3F;
    pkt[2] = 0x55;
    pkt
}

pub fn build_aura_direct_packet(
    channel: u8,
    start_led: u8,
    leds: &[[u8; 3]],
    apply: bool,
) -> [u8; AURA_REPORT_SIZE] {
    let count = leds.len().min(MAX_DIRECT_LEDS_PER_PKT);
    let mut pkt = [0u8; AURA_REPORT_SIZE];
    pkt[0] = AURA_REPORT_ID;
    pkt[1] = 0x40;
    pkt[2] = (channel & 0x7F) | if apply { 0x80 } else { 0x00 };
    pkt[3] = start_led;
    pkt[4] = count as u8;
    for (i, c) in leds.iter().take(count).enumerate() {
        pkt[5 + i * 3] = c[0];
        pkt[6 + i * 3] = c[1];
        pkt[7 + i * 3] = c[2];
    }
    pkt
}

pub fn parse_aura_firmware(rx: &[u8]) -> Option<String> {
    if rx.len() < 18 || rx[0] != AURA_REPORT_ID || rx[1] != 0x02 {
        return None;
    }
    let slice = &rx[2..18];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let s: String = slice[..end]
        .iter()
        .filter(|&&b| (0x20..0x7F).contains(&b))
        .map(|&b| b as char)
        .collect();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn parse_aura_argb_headers(rx: &[u8]) -> u8 {
    if rx.len() >= 7 && rx[0] == AURA_REPORT_ID && rx[1] == 0x30 {
        let count = rx[6];
        if (1..=6).contains(&count) {
            return count;
        }
    }
    3
}

pub fn is_aura_device(vid: u16, pid: u16) -> bool {
    vid == ASUS_VID && KNOWN_AURA_PIDS.contains(&pid)
}

// ---------------------------------------------------------------------------
// High-Level Stateful RGB Controller
// ---------------------------------------------------------------------------

pub struct RgbController {
    demo_mode: bool,
    status: RgbStatus,
    handle: Option<platform::AuraHandle>,
    direct_mode_active: bool,
    last_applied_mode: Option<RgbMode>,
    last_applied_channel: Option<u8>,
    last_applied_led_count: u8,
    last_static_rgb: Option<[u8; 3]>,
    last_temp_rgb: Option<[u8; 3]>,
    last_mcu_rgb: Option<[u8; 3]>,
    last_reconnect_try: Option<Instant>,
    last_anim_tick: Instant,
    phase: f32,
    frame_buf: [[u8; 3]; MAX_CONFIG_LEDS as usize],
}

impl RgbController {
    pub fn new(demo_mode: bool) -> Self {
        let mut ctrl = Self {
            demo_mode,
            status: RgbStatus {
                demo: demo_mode,
                device_name: if demo_mode {
                    "Demo ARGB Controller".to_string()
                } else {
                    String::new()
                },
                firmware: if demo_mode {
                    "SIM-1.0".to_string()
                } else {
                    String::new()
                },
                argb_headers: 3,
                connected: demo_mode,
                last_error: String::new(),
                night_active: false,
                crit_alert_active: false,
            },
            handle: None,
            direct_mode_active: false,
            last_applied_mode: None,
            last_applied_channel: None,
            last_applied_led_count: 0,
            last_static_rgb: None,
            last_temp_rgb: None,
            last_mcu_rgb: None,
            last_reconnect_try: None,
            last_anim_tick: Instant::now(),
            phase: 0.0,
            frame_buf: [[0; 3]; MAX_CONFIG_LEDS as usize],
        };
        if !demo_mode {
            ctrl.try_connect();
        }
        ctrl
    }

    pub fn status(&self) -> &RgbStatus {
        &self.status
    }

    pub fn phase(&self) -> f32 {
        self.phase
    }

    /// Clear cached hardware state so the next [`Self::update`] re-applies mode and color.
    pub fn invalidate_cache(&mut self) {
        self.last_applied_mode = None;
        self.last_applied_channel = None;
        self.last_applied_led_count = 0;
        self.last_static_rgb = None;
        self.last_temp_rgb = None;
        self.last_mcu_rgb = None;
        self.direct_mode_active = false;
    }

    pub fn rescan(&mut self) -> bool {
        if self.demo_mode {
            return true;
        }
        self.handle = None;
        self.invalidate_cache();
        self.last_reconnect_try = None;
        self.try_connect()
    }

    fn try_connect(&mut self) -> bool {
        if self.demo_mode {
            return true;
        }
        let now = Instant::now();
        if let Some(prev) = self.last_reconnect_try {
            if now.saturating_duration_since(prev) < Duration::from_secs(3) {
                return false;
            }
        }
        self.last_reconnect_try = Some(now);
        match platform::open_first_aura() {
            Ok((info, h)) => {
                self.status = RgbStatus {
                    connected: true,
                    demo: false,
                    device_name: info.name,
                    firmware: info.firmware,
                    argb_headers: info.argb_headers,
                    last_error: String::new(),
                    night_active: self.status.night_active,
                    crit_alert_active: self.status.crit_alert_active,
                };
                self.handle = Some(h);
                self.invalidate_cache();
                true
            }
            Err(e) => {
                self.status.connected = false;
                self.status.last_error = e.to_string();
                false
            }
        }
    }

    pub fn apply_now(&mut self, cfg: &RgbConfig, temp_c: f32, crit_temp_c: u8) {
        self.invalidate_cache();
        self.update(cfg, temp_c, crit_temp_c, false);
    }

    /// Explicitly persist the current color/effect into the ASUS Aura MCU (`0xEC 0x3F 0x55`).
    ///
    /// Note: only MCU-native modes and Static are committed directly to controller RAM/firmware.
    pub fn save_to_mcu(&mut self, cfg: &RgbConfig) -> Result<(), RgbError> {
        if self.demo_mode {
            return Ok(());
        }
        if self.handle.is_none() && !self.try_connect() {
            return Err(RgbError::NotFound);
        }
        let eff = cfg.effective_mode();
        let (mode_byte, color) = match eff {
            RgbMode::Off => (0x00, None),
            RgbMode::Static => (
                0x01,
                Some(scale_brightness(cfg.primary_color, cfg.brightness)),
            ),
            RgbMode::HwBreathing => (
                0x02,
                Some(scale_brightness(cfg.primary_color, cfg.brightness)),
            ),
            RgbMode::HwFlashing => (
                0x03,
                Some(scale_brightness(cfg.primary_color, cfg.brightness)),
            ),
            RgbMode::HwColorCycle => (0x04, None),
            RgbMode::HwRainbow => (0x05, None),
            RgbMode::HwChaseFade => (
                0x06,
                Some(scale_brightness(cfg.primary_color, cfg.brightness)),
            ),
            _ => (
                0x01,
                Some(scale_brightness(cfg.primary_color, cfg.brightness)),
            ),
        };
        self.send_hw_mode(
            cfg.target_channel,
            self.status.argb_headers,
            mode_byte,
            color,
        )?;
        self.update_cache_after_save_to_mcu(eff, cfg.target_channel, color);
        Ok(())
    }

    fn update_cache_after_save_to_mcu(
        &mut self,
        eff: RgbMode,
        target_channel: u8,
        color: Option<[u8; 3]>,
    ) {
        if eff == RgbMode::Off || eff == RgbMode::Static || eff.is_mcu_mode() {
            self.last_applied_mode = Some(eff);
            self.last_applied_channel = Some(target_channel);
            self.last_mcu_rgb = color;
            self.last_static_rgb = None;
            self.last_temp_rgb = None;
            self.direct_mode_active = false;
        } else {
            // Non-static/non-MCU modes (e.g. TempReactive, animations) must resume on next update.
            self.invalidate_cache();
        }
    }

    pub fn turn_off(&mut self) {
        if self.demo_mode {
            return;
        }
        if let Some(ref h) = self.handle {
            for ch in 0..=self.status.argb_headers.min(3) {
                let _ = h.write_report(&build_aura_mode_packet(ch, 0x00));
            }
            let _ = h.write_report(&build_aura_commit_packet());
        }
        self.direct_mode_active = false;
        self.last_applied_mode = Some(RgbMode::Off);
    }

    /// Advance animation phase (if animated or crit-alert flashing) and push updates ONLY when needed.
    pub fn update(
        &mut self,
        cfg: &RgbConfig,
        temp_c: f32,
        crit_temp_c: u8,
        suppressed_by_sleep: bool,
    ) -> Option<Instant> {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_anim_tick)
            .as_secs_f32()
            .clamp(0.0, 0.5);
        self.last_anim_tick = now;

        let hour = current_local_hour();
        let night_active = cfg.is_night_hour(hour);
        let eff_bright = cfg.effective_brightness(hour);
        self.status.night_active = night_active;

        let mode = if suppressed_by_sleep && cfg.off_on_sleep {
            RgbMode::Off
        } else {
            cfg.effective_mode()
        };

        let was_crit_active = self.status.crit_alert_active;
        let crit_active = cfg.crit_alert_flash
            && mode != RgbMode::Off
            && temp_c.is_finite()
            && temp_c >= crit_temp_c as f32;
        self.status.crit_alert_active = crit_active;
        if was_crit_active && !crit_active {
            // Restore configured mode and color on the next non-crit update after red flash.
            self.invalidate_cache();
        } else if !was_crit_active && crit_active {
            self.last_applied_mode = None;
            self.last_static_rgb = None;
            self.last_temp_rgb = None;
            self.last_mcu_rgb = None;
        }

        let needs_timer = mode.is_animated() || crit_active;
        if needs_timer {
            let hz = if crit_active {
                2.0
            } else {
                speed_to_hz(cfg.speed)
            };
            self.phase = (self.phase + dt * hz).rem_euclid(1.0);
        }

        if self.demo_mode {
            return if needs_timer {
                Some(now + MAX_ANIM_FPS_INTERVAL)
            } else {
                None
            };
        }

        if self.handle.is_none() && !self.try_connect() {
            return None;
        }

        let headers = self.status.argb_headers;
        let channel_changed = self.last_applied_channel != Some(cfg.target_channel)
            || self.last_applied_led_count != cfg.led_count;
        let mode_changed = self.last_applied_mode != Some(mode) || channel_changed;
        let led_count = cfg.led_count.clamp(1, MAX_CONFIG_LEDS) as usize;

        let write_result = if crit_active {
            render_led_frame(
                cfg,
                self.phase,
                temp_c,
                Some(eff_bright),
                true,
                &mut self.frame_buf[..led_count],
            );
            self.send_direct_frame(cfg.target_channel, headers, led_count)
        } else {
            match mode {
                RgbMode::Off => {
                    if mode_changed {
                        self.send_hw_mode(cfg.target_channel, headers, 0x00, None)
                    } else {
                        Ok(())
                    }
                }
                RgbMode::HwRainbow | RgbMode::HwColorCycle => {
                    if mode_changed {
                        let op = mode.mcu_opcode().unwrap_or(0x05);
                        self.send_hw_mode(cfg.target_channel, headers, op, None)
                    } else {
                        Ok(())
                    }
                }
                RgbMode::HwBreathing | RgbMode::HwFlashing | RgbMode::HwChaseFade => {
                    let rgb = scale_brightness(cfg.primary_color, eff_bright);
                    if mode_changed || self.last_mcu_rgb != Some(rgb) {
                        self.last_mcu_rgb = Some(rgb);
                        let op = mode.mcu_opcode().unwrap_or(0x02);
                        self.send_hw_mode(cfg.target_channel, headers, op, Some(rgb))
                    } else {
                        Ok(())
                    }
                }
                RgbMode::Static => {
                    let rgb = scale_brightness(cfg.primary_color, eff_bright);
                    if mode_changed || self.last_static_rgb != Some(rgb) {
                        self.last_static_rgb = Some(rgb);
                        self.frame_buf[..led_count].fill(rgb);
                        self.send_direct_frame(cfg.target_channel, headers, led_count)
                    } else {
                        Ok(())
                    }
                }
                RgbMode::TempReactive => {
                    let rgb =
                        scale_brightness(temp_to_rgb_stops(temp_c, &cfg.temp_stops), eff_bright);
                    if mode_changed || self.last_temp_rgb != Some(rgb) {
                        self.last_temp_rgb = Some(rgb);
                        self.frame_buf[..led_count].fill(rgb);
                        self.send_direct_frame(cfg.target_channel, headers, led_count)
                    } else {
                        Ok(())
                    }
                }
                anim if anim.is_animated() => {
                    render_led_frame(
                        cfg,
                        self.phase,
                        temp_c,
                        Some(eff_bright),
                        false,
                        &mut self.frame_buf[..led_count],
                    );
                    self.send_direct_frame(cfg.target_channel, headers, led_count)
                }
                _ => Ok(()),
            }
        };

        if let Err(e) = write_result {
            self.status.connected = false;
            self.status.last_error = e.to_string();
            self.handle = None;
            self.invalidate_cache();
            return None;
        }

        if crit_active {
            self.last_applied_mode = None;
            self.last_applied_channel = Some(cfg.target_channel);
            self.last_applied_led_count = cfg.led_count;
        } else {
            self.last_applied_mode = Some(mode);
            self.last_applied_channel = Some(cfg.target_channel);
            self.last_applied_led_count = cfg.led_count;
        }

        if needs_timer {
            Some(now + MAX_ANIM_FPS_INTERVAL)
        } else {
            None
        }
    }

    fn send_hw_mode(
        &mut self,
        target_channel: u8,
        headers: u8,
        mode_byte: u8,
        color: Option<[u8; 3]>,
    ) -> Result<(), RgbError> {
        let Some(ref h) = self.handle else {
            return Err(RgbError::NotFound);
        };
        let commit = build_aura_commit_packet();
        // Wire channels are 0..=3: 0 = mainboard/ch0, 1..=max_ch = addressable headers.
        let max_ch = headers.min(3);
        let ch_clamped = if target_channel == CHANNEL_ALL {
            CHANNEL_ALL
        } else {
            target_channel.min(3)
        };
        if ch_clamped == CHANNEL_ALL {
            for ch in 0..=max_ch {
                h.write_report(&build_aura_mode_packet(ch, mode_byte))?;
            }
        } else {
            h.write_report(&build_aura_mode_packet(ch_clamped, mode_byte))?;
        }
        h.write_report(&commit)?;
        if let Some(c) = color {
            h.write_report(&build_aura_effect_color_packet_for_channel(ch_clamped, c))?;
            h.write_report(&commit)?;
        }
        self.direct_mode_active = false;
        Ok(())
    }

    fn send_direct_frame(
        &mut self,
        target_channel: u8,
        headers: u8,
        led_count: usize,
    ) -> Result<(), RgbError> {
        let Some(ref h) = self.handle else {
            return Err(RgbError::NotFound);
        };
        // Wire channels are 0..=3: 0 = mainboard/ch0, 1..=max_ch = addressable headers.
        let max_ch = headers.min(3);
        let need_enter =
            !self.direct_mode_active || self.last_applied_channel != Some(target_channel);
        if target_channel == CHANNEL_ALL {
            for ch in 0..=max_ch {
                if need_enter {
                    h.write_report(&build_aura_mode_packet(ch, 0xFF))?;
                }
                let mut start = 0usize;
                while start < led_count {
                    let end = (start + MAX_DIRECT_LEDS_PER_PKT).min(led_count);
                    let apply = end == led_count;
                    let pkt = build_aura_direct_packet(
                        ch,
                        start as u8,
                        &self.frame_buf[start..end],
                        apply,
                    );
                    h.write_report(&pkt)?;
                    start = end;
                }
            }
        } else {
            let ch = target_channel.min(3);
            if need_enter {
                h.write_report(&build_aura_mode_packet(ch, 0xFF))?;
            }
            let mut start = 0usize;
            while start < led_count {
                let end = (start + MAX_DIRECT_LEDS_PER_PKT).min(led_count);
                let apply = end == led_count;
                let pkt =
                    build_aura_direct_packet(ch, start as u8, &self.frame_buf[start..end], apply);
                h.write_report(&pkt)?;
                start = end;
            }
        }
        self.direct_mode_active = true;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Zero-Dependency OS HID Backends
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod platform {
    use super::{
        is_aura_device, parse_aura_argb_headers, parse_aura_firmware, RgbDeviceInfo, RgbError,
        AURA_REPORT_ID, AURA_REPORT_SIZE,
    };
    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct HiddAttributes {
        size: u32,
        vendor_id: u16,
        product_id: u16,
        version_number: u16,
    }

    #[repr(C)]
    struct HidpCaps {
        usage: u16,
        usage_page: u16,
        input_report_byte_length: u16,
        output_report_byte_length: u16,
        feature_report_byte_length: u16,
        reserved: [u16; 17],
        number_link_collection_nodes: u16,
        number_input_button_caps: u16,
        number_input_value_caps: u16,
        number_input_data_indices: u16,
        number_output_button_caps: u16,
        number_output_value_caps: u16,
        number_output_data_indices: u16,
        number_feature_button_caps: u16,
        number_feature_value_caps: u16,
        number_feature_data_indices: u16,
    }

    const HIDP_STATUS_SUCCESS: i32 = 0x0011_0000;
    const DIGCF_PRESENT: u32 = 0x02;
    const DIGCF_DEVICEINTERFACE: u32 = 0x10;
    const INVALID_HANDLE_VALUE: isize = -1;
    const OPEN_EXISTING: u32 = 3;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x01;
    const FILE_SHARE_WRITE: u32 = 0x02;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const ERROR_IO_PENDING: u32 = 997;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    const READ_TIMEOUT_MS: u32 = 200;
    const WRITE_TIMEOUT_MS: u32 = 250;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: isize,
    }

    #[link(name = "hid")]
    extern "system" {
        fn HidD_GetHidGuid(hid_guid: *mut Guid);
        fn HidD_GetAttributes(handle: isize, attrs: *mut HiddAttributes) -> u8;
        fn HidD_GetProductString(handle: isize, buf: *mut u16, buf_len: u32) -> u8;
        fn HidD_GetPreparsedData(handle: isize, preparsed_data: *mut *mut c_void) -> u8;
        fn HidD_FreePreparsedData(preparsed_data: *mut c_void) -> u8;
        fn HidP_GetCaps(preparsed_data: *mut c_void, caps: *mut HidpCaps) -> i32;
    }

    #[link(name = "setupapi")]
    extern "system" {
        fn SetupDiGetClassDevsW(
            class_guid: *const Guid,
            enumerator: *const u16,
            hwnd_parent: isize,
            flags: u32,
        ) -> isize;
        fn SetupDiEnumDeviceInterfaces(
            dev_info_set: isize,
            dev_info_data: *const c_void,
            interface_class_guid: *const Guid,
            member_index: u32,
            interface_data: *mut SpDeviceInterfaceData,
        ) -> i32;
        fn SetupDiGetDeviceInterfaceDetailW(
            dev_info_set: isize,
            interface_data: *const SpDeviceInterfaceData,
            detail_data: *mut c_void,
            detail_size: u32,
            required_size: *mut u32,
            dev_info_data: *mut c_void,
        ) -> i32;
        fn SetupDiDestroyDeviceInfoList(dev_info_set: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attrs: *const c_void,
            creation_disposition: u32,
            flags_and_attrs: u32,
            template_file: isize,
        ) -> isize;
        fn WriteFile(
            file: isize,
            buf: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn ReadFile(
            file: isize,
            buf: *mut u8,
            len: u32,
            read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CreateEventW(
            security_attrs: *const c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> isize;
        fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
        fn GetOverlappedResult(
            file: isize,
            overlapped: *mut Overlapped,
            bytes_transferred: *mut u32,
            wait: i32,
        ) -> i32;
        fn CancelIoEx(file: isize, overlapped: *mut Overlapped) -> i32;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: isize) -> i32;
    }

    struct OwnedEvent(isize);

    impl OwnedEvent {
        fn new_manual_reset() -> Result<Self, RgbError> {
            let h = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if h == 0 || h == INVALID_HANDLE_VALUE {
                return Err(RgbError::Io(io::Error::last_os_error()));
            }
            Ok(Self(h))
        }
    }

    impl Drop for OwnedEvent {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn wait_overlapped(
        file: isize,
        ov: &mut Overlapped,
        timeout_ms: u32,
        op_name: &str,
    ) -> Result<usize, RgbError> {
        let wait_rc = unsafe { WaitForSingleObject(ov.event as *mut c_void, timeout_ms) };
        if wait_rc != WAIT_OBJECT_0 {
            let wait_err = io::Error::last_os_error();
            unsafe {
                CancelIoEx(file, ov);
                let mut drained = 0u32;
                // Wait for cancellation before the stack Overlapped and I/O buffer drop.
                let _ = GetOverlappedResult(file, ov, &mut drained, 1);
            }
            return if wait_rc == WAIT_TIMEOUT {
                Err(RgbError::Io(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("Aura HID {op_name} timed out after {timeout_ms}ms"),
                )))
            } else {
                Err(RgbError::Io(wait_err))
            };
        }
        let mut transferred = 0u32;
        let ok = unsafe { GetOverlappedResult(file, ov, &mut transferred, 0) };
        if ok == 0 {
            return Err(RgbError::Io(io::Error::last_os_error()));
        }
        Ok(transferred as usize)
    }

    pub struct AuraHandle(isize);

    impl Drop for AuraHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && self.0 != 0 {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    impl AuraHandle {
        pub fn write_report(&self, report: &[u8; AURA_REPORT_SIZE]) -> Result<(), RgbError> {
            let event = OwnedEvent::new_manual_reset()?;
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: event.0,
            };
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.0,
                    report.as_ptr(),
                    report.len() as u32,
                    &mut written,
                    (&mut ov as *mut Overlapped).cast::<c_void>(),
                )
            };
            let transferred = if ok != 0 {
                if written != 0 {
                    written as usize
                } else {
                    let mut got = 0u32;
                    if unsafe { GetOverlappedResult(self.0, &mut ov, &mut got, 0) } != 0 {
                        got as usize
                    } else {
                        0
                    }
                }
            } else {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(RgbError::Io(io::Error::from_raw_os_error(err as i32)));
                }
                wait_overlapped(self.0, &mut ov, WRITE_TIMEOUT_MS, "write")?
            };
            if transferred != report.len() {
                return Err(RgbError::Io(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "short Aura HID write",
                )));
            }
            Ok(())
        }

        fn read_report(&self, buf: &mut [u8; AURA_REPORT_SIZE]) -> Result<usize, RgbError> {
            let event = OwnedEvent::new_manual_reset()?;
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: event.0,
            };
            let mut read = 0u32;
            let ok = unsafe {
                ReadFile(
                    self.0,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    (&mut ov as *mut Overlapped).cast::<c_void>(),
                )
            };
            if ok != 0 {
                if read != 0 {
                    Ok(read as usize)
                } else {
                    let mut got = 0u32;
                    if unsafe { GetOverlappedResult(self.0, &mut ov, &mut got, 0) } != 0 {
                        Ok(got as usize)
                    } else {
                        Ok(0)
                    }
                }
            } else {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(RgbError::Io(io::Error::from_raw_os_error(err as i32)));
                }
                wait_overlapped(self.0, &mut ov, READ_TIMEOUT_MS, "read")
            }
        }
    }

    struct OwnedDevInfo(isize);
    impl Drop for OwnedDevInfo {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && self.0 != 0 {
                unsafe {
                    SetupDiDestroyDeviceInfoList(self.0);
                }
            }
        }
    }

    struct OwnedPreparsedData(*mut c_void);
    impl Drop for OwnedPreparsedData {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    HidD_FreePreparsedData(self.0);
                }
            }
        }
    }

    pub fn open_first_aura() -> Result<(RgbDeviceInfo, AuraHandle), RgbError> {
        let mut guid = Guid {
            data1: 0,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        };
        unsafe { HidD_GetHidGuid(&mut guid) };

        let set = unsafe {
            SetupDiGetClassDevsW(&guid, ptr::null(), 0, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)
        };
        if set == INVALID_HANDLE_VALUE || set == 0 {
            return Err(RgbError::NotFound);
        }
        let dev_info = OwnedDevInfo(set);
        let cb_size: u32 = if cfg!(target_pointer_width = "64") {
            8
        } else {
            6
        };

        let mut idx = 0u32;
        loop {
            let mut iface = SpDeviceInterfaceData {
                cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
                interface_class_guid: Guid {
                    data1: 0,
                    data2: 0,
                    data3: 0,
                    data4: [0; 8],
                },
                flags: 0,
                reserved: 0,
            };
            if unsafe {
                SetupDiEnumDeviceInterfaces(dev_info.0, ptr::null(), &guid, idx, &mut iface)
            } == 0
            {
                break;
            }
            idx += 1;

            let mut required = 0u32;
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    dev_info.0,
                    &iface,
                    ptr::null_mut(),
                    0,
                    &mut required,
                    ptr::null_mut(),
                );
            }
            if required < cb_size {
                continue;
            }
            let mut buf = vec![0u32; (required as usize).div_ceil(4)];
            buf[0] = cb_size;
            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    dev_info.0,
                    &iface,
                    buf.as_mut_ptr() as *mut c_void,
                    required,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } == 0
            {
                continue;
            }

            let path_u16: &[u16] = unsafe {
                std::slice::from_raw_parts(
                    buf.as_ptr().add(1) as *const u16,
                    (required as usize - 4) / 2,
                )
            };
            let Some(end) = path_u16.iter().position(|&c| c == 0) else {
                continue;
            };
            let path = String::from_utf16_lossy(&path_u16[..end]);

            let q = unsafe {
                CreateFileW(
                    path_u16.as_ptr(),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    0,
                )
            };
            if q == INVALID_HANDLE_VALUE || q == 0 {
                continue;
            }
            let q_owned = AuraHandle(q);
            let mut attrs = HiddAttributes {
                size: std::mem::size_of::<HiddAttributes>() as u32,
                vendor_id: 0,
                product_id: 0,
                version_number: 0,
            };
            if unsafe { HidD_GetAttributes(q_owned.0, &mut attrs) } == 0 {
                continue;
            }
            if !is_aura_device(attrs.vendor_id, attrs.product_id) {
                continue;
            }
            let Some(caps) = read_hid_caps(q_owned.0) else {
                continue;
            };
            if caps.usage_page != 0xFF72 || caps.output_report_byte_length < AURA_REPORT_SIZE as u16
            {
                continue;
            }
            let name = read_product_string(q_owned.0);
            drop(q_owned);

            let rw = unsafe {
                CreateFileW(
                    path_u16.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    0,
                )
            };
            if rw == INVALID_HANDLE_VALUE || rw == 0 {
                return Err(RgbError::Io(io::Error::last_os_error()));
            }
            let handle = AuraHandle(rw);

            let mut tx = [0u8; AURA_REPORT_SIZE];
            let mut rx = [0u8; AURA_REPORT_SIZE];
            tx[0] = AURA_REPORT_ID;
            tx[1] = 0x82;
            let firmware =
                if handle.write_report(&tx).is_ok() && handle.read_report(&mut rx).is_ok() {
                    parse_aura_firmware(&rx).unwrap_or_default()
                } else {
                    String::new()
                };

            tx = [0u8; AURA_REPORT_SIZE];
            rx = [0u8; AURA_REPORT_SIZE];
            tx[0] = AURA_REPORT_ID;
            tx[1] = 0xB0;
            let argb_headers =
                if handle.write_report(&tx).is_ok() && handle.read_report(&mut rx).is_ok() {
                    parse_aura_argb_headers(&rx)
                } else {
                    3
                };

            let info = RgbDeviceInfo {
                path,
                vid: attrs.vendor_id,
                pid: attrs.product_id,
                name: if name.is_empty() {
                    "ASUS AURA LED Controller".to_string()
                } else {
                    name
                },
                firmware,
                argb_headers,
            };
            return Ok((info, handle));
        }

        Err(RgbError::NotFound)
    }

    fn read_hid_caps(handle: isize) -> Option<HidpCaps> {
        let mut raw_ppd: *mut c_void = ptr::null_mut();
        if unsafe { HidD_GetPreparsedData(handle, &mut raw_ppd) } == 0 || raw_ppd.is_null() {
            return None;
        }
        let ppd = OwnedPreparsedData(raw_ppd);
        let mut caps = HidpCaps {
            usage: 0,
            usage_page: 0,
            input_report_byte_length: 0,
            output_report_byte_length: 0,
            feature_report_byte_length: 0,
            reserved: [0; 17],
            number_link_collection_nodes: 0,
            number_input_button_caps: 0,
            number_input_value_caps: 0,
            number_input_data_indices: 0,
            number_output_button_caps: 0,
            number_output_value_caps: 0,
            number_output_data_indices: 0,
            number_feature_button_caps: 0,
            number_feature_value_caps: 0,
            number_feature_data_indices: 0,
        };
        if unsafe { HidP_GetCaps(ppd.0, &mut caps) } != HIDP_STATUS_SUCCESS {
            return None;
        }
        Some(caps)
    }

    fn read_product_string(handle: isize) -> String {
        let mut buf = [0u16; 128];
        if unsafe { HidD_GetProductString(handle, buf.as_mut_ptr(), (buf.len() * 2) as u32) } == 0 {
            return String::new();
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    #[cfg(test)]
    mod win_tests {
        use super::*;

        #[test]
        fn overlapped_size_matches_windows_abi() {
            let expected = if cfg!(target_pointer_width = "64") {
                32
            } else {
                20
            };
            assert_eq!(std::mem::size_of::<Overlapped>(), expected);
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn aura_descriptor_score(desc: &[u8]) -> u8 {
    let mut has_usage_page_ff72 = false;
    let mut has_report_id_ec = false;
    let mut i = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            if i + 2 >= desc.len() {
                break;
            }
            let data_len = desc[i + 1] as usize;
            i = i.saturating_add(3 + data_len);
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            s => s as usize,
        };
        let tag_type = prefix & 0xFC;
        if i + 1 + size > desc.len() {
            break;
        }
        let data = &desc[i + 1..i + 1 + size];
        if tag_type == 0x04 && size == 2 && data == [0x72, 0xFF] {
            has_usage_page_ff72 = true;
        } else if tag_type == 0x84 && size == 1 && data == [AURA_REPORT_ID] {
            has_report_id_ec = true;
        }
        i += 1 + size;
    }
    match (has_usage_page_ff72, has_report_id_ec) {
        (true, true) => 3,
        (true, false) | (false, true) => 2,
        (false, false) => 0,
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{aura_descriptor_score, is_aura_device, RgbDeviceInfo, RgbError, AURA_REPORT_SIZE};
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Write};

    pub struct AuraHandle(File);

    impl AuraHandle {
        pub fn write_report(&self, report: &[u8; AURA_REPORT_SIZE]) -> Result<(), RgbError> {
            (&self.0).write_all(report)?;
            (&self.0).flush()?;
            Ok(())
        }
    }

    struct Candidate {
        score: u8,
        dev_path: String,
        vid: u16,
        pid: u16,
        name: String,
    }

    pub fn open_first_aura() -> Result<(RgbDeviceInfo, AuraHandle), RgbError> {
        let entries = fs::read_dir("/sys/class/hidraw").map_err(|_| RgbError::NotFound)?;
        let mut candidates = Vec::new();
        for entry in entries.flatten() {
            let uevent = fs::read_to_string(entry.path().join("device/uevent")).unwrap_or_default();
            let mut vid = 0u16;
            let mut pid = 0u16;
            let mut name = String::new();
            for line in uevent.lines() {
                if let Some(id) = line.strip_prefix("HID_ID=") {
                    let parts: Vec<&str> = id.split(':').collect();
                    if parts.len() == 3 {
                        vid =
                            u16::from_str_radix(parts[1].trim_start_matches('0'), 16).unwrap_or(0);
                        pid =
                            u16::from_str_radix(parts[2].trim_start_matches('0'), 16).unwrap_or(0);
                    }
                } else if let Some(n) = line.strip_prefix("HID_NAME=") {
                    name = n.trim().to_string();
                }
            }
            if !is_aura_device(vid, pid) {
                continue;
            }
            // Prefer interfaces whose report descriptor advertises usage page 0xFF72 / report ID 0xEC.
            // Skip readable descriptors that match neither so we never probe unrelated HID interfaces;
            // fall back cleanly if descriptor is unreadable (score 1).
            let score = match fs::read(entry.path().join("device/report_descriptor")) {
                Ok(desc) => {
                    let s = aura_descriptor_score(&desc);
                    if s == 0 {
                        continue;
                    }
                    s
                }
                Err(_) => 1,
            };
            candidates.push(Candidate {
                score,
                dev_path: format!("/dev/{}", entry.file_name().to_string_lossy()),
                vid,
                pid,
                name,
            });
        }
        candidates.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.dev_path.cmp(&b.dev_path))
        });

        let mut last_err: Option<io::Error> = None;
        for cand in candidates {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .open(&cand.dev_path)
            {
                Ok(file) => {
                    return Ok((
                        RgbDeviceInfo {
                            path: cand.dev_path,
                            vid: cand.vid,
                            pid: cand.pid,
                            name: if cand.name.is_empty() {
                                "ASUS AURA LED Controller".to_string()
                            } else {
                                cand.name
                            },
                            firmware: String::new(),
                            argb_headers: 3,
                        },
                        AuraHandle(file),
                    ));
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }
        Err(match last_err {
            Some(e) => RgbError::Io(e),
            None => RgbError::NotFound,
        })
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod platform {
    use super::{RgbDeviceInfo, RgbError, AURA_REPORT_SIZE};
    pub struct AuraHandle;
    impl AuraHandle {
        pub fn write_report(&self, _report: &[u8; AURA_REPORT_SIZE]) -> Result<(), RgbError> {
            Err(RgbError::UnsupportedOs)
        }
    }
    pub fn open_first_aura() -> Result<(RgbDeviceInfo, AuraHandle), RgbError> {
        Err(RgbError::UnsupportedOs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_config_toml_round_trip_full() {
        let mut orig = RgbConfig {
            enabled: false,
            mode: RgbMode::HwChaseFade,
            primary_color: [217, 88, 38],
            secondary_color: [0, 210, 255],
            brightness: 72,
            speed: 8,
            reverse: true,
            led_count: 24,
            target_channel: 1,
            temp_source: RgbTempSource::Gpu,
            temp_stops: [
                (30, [0, 100, 255]),
                (50, [0, 255, 100]),
                (70, [255, 180, 0]),
                (85, [255, 0, 0]),
            ],
            crit_alert_flash: false,
            sync_accent: true,
            night_enabled: true,
            night_start_hour: 22,
            night_end_hour: 6,
            night_brightness: 15,
            off_on_sleep: false,
            off_on_exit: true,
            active_scene: Some(RgbSceneId::Game),
            scenes: RgbScene::defaults(),
            favorites: DEFAULT_FAVORITES,
        };
        orig.favorites[2] = [12, 34, 56];
        orig.scenes[RgbSceneId::Work.index()].brightness = 55;
        let toml = orig.to_toml();
        let parsed = RgbConfig::parse_toml(&toml);
        assert_eq!(orig, parsed);
    }

    #[test]
    fn night_schedule_wrapping_midnight() {
        let cfg = RgbConfig {
            night_enabled: true,
            night_start_hour: 23,
            night_end_hour: 7,
            brightness: 80,
            night_brightness: 20,
            ..RgbConfig::default()
        };
        assert!(cfg.is_night_hour(23));
        assert!(cfg.is_night_hour(0));
        assert!(cfg.is_night_hour(6));
        assert!(!cfg.is_night_hour(7));
        assert!(!cfg.is_night_hour(14));
        assert_eq!(cfg.effective_brightness(2), 20);
        assert_eq!(cfg.effective_brightness(14), 80);
    }

    #[test]
    fn scenes_apply_and_save() {
        let mut cfg = RgbConfig::default();
        cfg.apply_scene(RgbSceneId::Game);
        assert_eq!(cfg.mode, RgbMode::DualGradient);
        assert_eq!(cfg.active_scene, Some(RgbSceneId::Game));
        cfg.primary_color = [10, 20, 30];
        cfg.save_current_to_scene(RgbSceneId::Game);
        assert_eq!(
            cfg.scenes[RgbSceneId::Game.index()].primary_color,
            [10, 20, 30]
        );
    }

    #[test]
    fn mcu_opcodes_and_packet_encoders() {
        assert_eq!(RgbMode::Off.mcu_opcode(), Some(0x00));
        assert_eq!(RgbMode::HwBreathing.mcu_opcode(), Some(0x02));
        assert_eq!(RgbMode::HwFlashing.mcu_opcode(), Some(0x03));
        assert_eq!(RgbMode::HwColorCycle.mcu_opcode(), Some(0x04));
        assert_eq!(RgbMode::HwRainbow.mcu_opcode(), Some(0x05));
        assert_eq!(RgbMode::HwChaseFade.mcu_opcode(), Some(0x06));
        assert_eq!(RgbMode::Static.mcu_opcode(), None);

        let mode_pkt = build_aura_mode_packet(1, 0xFF);
        assert_eq!(&mode_pkt[0..6], &[0xEC, 0x35, 1, 0, 0, 0xFF]);
        let col_pkt = build_aura_effect_color_packet([0x12, 0x34, 0x56]);
        assert_eq!(
            &col_pkt[0..8],
            &[0xEC, 0x36, 0x00, 0xFF, 0xFF, 0x12, 0x34, 0x56]
        );
        let commit = build_aura_commit_packet();
        assert_eq!(&commit[0..3], &[0xEC, 0x3F, 0x55]);
    }

    #[test]
    fn temp_stops_and_hex_helpers() {
        assert_eq!(parse_hex_color("#D95826"), Some([217, 88, 38]));
        assert_eq!(format_hex_color([217, 88, 38]), "#D95826");
        assert_eq!(temp_to_rgb_stops(30.0, &DEFAULT_TEMP_STOPS), [0, 175, 255]);
        assert_eq!(temp_to_rgb_stops(95.0, &DEFAULT_TEMP_STOPS), [235, 30, 30]);
    }

    #[test]
    fn effect_color_packet_channel_masking() {
        let all = build_aura_effect_color_packet_for_channel(CHANNEL_ALL, [0xAA, 0xBB, 0xCC]);
        assert_eq!(all, build_aura_effect_color_packet([0xAA, 0xBB, 0xCC]));
        assert_eq!(
            &all[0..8],
            &[0xEC, 0x36, 0x00, 0xFF, 0xFF, 0xAA, 0xBB, 0xCC]
        );

        for (ch, lo_mask) in [(0u8, 0x01u8), (1, 0x02), (2, 0x04), (3, 0x08), (9, 0x08)] {
            let pkt = build_aura_effect_color_packet_for_channel(ch, [1, 2, 3]);
            assert_eq!(&pkt[0..8], &[0xEC, 0x36, 0x00, 0x00, lo_mask, 1, 2, 3]);
            assert_eq!(&pkt[50..53], &[1, 2, 3]);
        }
    }

    #[test]
    fn parse_toml_ignores_section_keys() {
        let input = "\
            enabled = true\n\
            mode = \"static\"\n\
            brightness = 65\n\
            [other_section]\n\
            enabled = false\n\
            mode = \"off\"\n\
            brightness = 10\n\
            scene_work_brightness = 5\n";
        let cfg = RgbConfig::parse_toml(input);
        assert!(cfg.enabled);
        assert_eq!(cfg.mode, RgbMode::Static);
        assert_eq!(cfg.brightness, 65);
        assert_eq!(cfg.scenes[RgbSceneId::Work.index()].brightness, 70);
    }

    #[test]
    fn invalidate_cache_clears_all_applied_state() {
        let mut ctrl = RgbController::new(true);
        ctrl.direct_mode_active = true;
        ctrl.last_applied_mode = Some(RgbMode::Static);
        ctrl.last_applied_channel = Some(1);
        ctrl.last_applied_led_count = 24;
        ctrl.last_static_rgb = Some([1, 2, 3]);
        ctrl.last_temp_rgb = Some([4, 5, 6]);
        ctrl.last_mcu_rgb = Some([7, 8, 9]);

        ctrl.invalidate_cache();

        assert!(!ctrl.direct_mode_active);
        assert_eq!(ctrl.last_applied_mode, None);
        assert_eq!(ctrl.last_applied_channel, None);
        assert_eq!(ctrl.last_applied_led_count, 0);
        assert_eq!(ctrl.last_static_rgb, None);
        assert_eq!(ctrl.last_temp_rgb, None);
        assert_eq!(ctrl.last_mcu_rgb, None);
    }

    #[test]
    fn crit_active_recovery_invalidates_cached_mode_and_colors() {
        for mode in [RgbMode::Static, RgbMode::TempReactive, RgbMode::HwBreathing] {
            let mut ctrl = RgbController::new(true);
            let cfg = RgbConfig {
                mode,
                crit_alert_flash: true,
                ..RgbConfig::default()
            };
            ctrl.direct_mode_active = true;
            ctrl.last_applied_mode = Some(mode);
            ctrl.last_applied_channel = Some(CHANNEL_ALL);
            ctrl.last_applied_led_count = cfg.led_count;
            ctrl.last_static_rgb = Some([217, 88, 38]);
            ctrl.last_temp_rgb = Some([40, 220, 110]);
            ctrl.last_mcu_rgb = Some([217, 88, 38]);

            ctrl.update(&cfg, 95.0, 88, false);
            assert!(ctrl.status().crit_alert_active);
            assert_eq!(ctrl.last_applied_mode, None);
            assert_eq!(ctrl.last_static_rgb, None);
            assert_eq!(ctrl.last_temp_rgb, None);
            assert_eq!(ctrl.last_mcu_rgb, None);

            ctrl.update(&cfg, 55.0, 88, false);
            assert!(!ctrl.status().crit_alert_active);
            assert!(!ctrl.direct_mode_active);
            assert_eq!(ctrl.last_applied_mode, None);
            assert_eq!(ctrl.last_applied_channel, None);
            assert_eq!(ctrl.last_applied_led_count, 0);
            assert_eq!(ctrl.last_static_rgb, None);
            assert_eq!(ctrl.last_temp_rgb, None);
            assert_eq!(ctrl.last_mcu_rgb, None);
        }
    }

    #[test]
    fn save_to_mcu_cache_state_matches_mode_kind() {
        let mut ctrl = RgbController::new(true);

        // Off/Static/MCU modes record accurate MCU state and clear direct-mode RGB caches.
        ctrl.direct_mode_active = true;
        ctrl.last_static_rgb = Some([1, 2, 3]);
        ctrl.last_temp_rgb = Some([4, 5, 6]);
        ctrl.update_cache_after_save_to_mcu(RgbMode::Static, 2, Some([10, 20, 30]));
        assert_eq!(ctrl.last_applied_mode, Some(RgbMode::Static));
        assert_eq!(ctrl.last_applied_channel, Some(2));
        assert_eq!(ctrl.last_mcu_rgb, Some([10, 20, 30]));
        assert_eq!(ctrl.last_static_rgb, None);
        assert_eq!(ctrl.last_temp_rgb, None);
        assert!(!ctrl.direct_mode_active);

        ctrl.update_cache_after_save_to_mcu(RgbMode::Off, CHANNEL_ALL, None);
        assert_eq!(ctrl.last_applied_mode, Some(RgbMode::Off));
        assert_eq!(ctrl.last_applied_channel, Some(CHANNEL_ALL));
        assert_eq!(ctrl.last_mcu_rgb, None);
        assert_eq!(ctrl.last_static_rgb, None);
        assert_eq!(ctrl.last_temp_rgb, None);
        assert!(!ctrl.direct_mode_active);

        ctrl.update_cache_after_save_to_mcu(RgbMode::HwBreathing, 1, Some([9, 8, 7]));
        assert_eq!(ctrl.last_applied_mode, Some(RgbMode::HwBreathing));
        assert_eq!(ctrl.last_applied_channel, Some(1));
        assert_eq!(ctrl.last_mcu_rgb, Some([9, 8, 7]));

        // Live/animated modes invalidate cache so updates resume immediately.
        for live_mode in [RgbMode::TempReactive, RgbMode::RainbowWave] {
            ctrl.direct_mode_active = true;
            ctrl.last_applied_mode = Some(RgbMode::Static);
            ctrl.last_applied_channel = Some(1);
            ctrl.last_static_rgb = Some([1, 2, 3]);
            ctrl.last_temp_rgb = Some([4, 5, 6]);
            ctrl.last_mcu_rgb = Some([7, 8, 9]);
            ctrl.update_cache_after_save_to_mcu(live_mode, 1, Some([10, 20, 30]));
            assert_eq!(ctrl.last_applied_mode, None);
            assert_eq!(ctrl.last_applied_channel, None);
            assert_eq!(ctrl.last_static_rgb, None);
            assert_eq!(ctrl.last_temp_rgb, None);
            assert_eq!(ctrl.last_mcu_rgb, None);
            assert!(!ctrl.direct_mode_active);
        }
    }

    #[test]
    fn aura_report_descriptor_scoring() {
        assert_eq!(aura_descriptor_score(&[0x06, 0x72, 0xFF, 0x85, 0xEC]), 3);
        assert_eq!(aura_descriptor_score(&[0x06, 0x72, 0xFF]), 2);
        assert_eq!(aura_descriptor_score(&[0x85, 0xEC]), 2);
        assert_eq!(aura_descriptor_score(&[0x05, 0x01, 0x09, 0x06]), 0);
        // Bytes inside a long item must not falsely match.
        assert_eq!(
            aura_descriptor_score(&[0xFE, 0x05, 0x00, 0x06, 0x72, 0xFF, 0x85, 0xEC]),
            0
        );
    }
}
