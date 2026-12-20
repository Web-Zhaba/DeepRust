//! Fan curve engine, persistence (`fans.toml`), and hardware PWM control.
//!
//! Zero external dependencies — pure Rust `std` with:
//! - **Demo mode**: realistic 5-channel software simulation for testing without hardware access.
//! - **Windows**: optional Nuvoton NCT677x/NCT679x Super I/O control via user-installed
//!   `PawnIOLib.dll` + `LpcIO.bin`, guarded by `Global\Access_ISABUS.HTP.Method`.
//! - **Linux**: native `/sys/class/hwmon/hwmon*/pwm[1-9]` control.
//!
//! Safety invariant: `FanControlConfig::default()` starts in motherboard/BIOS control mode
//! (`motherboard_control: true`). Before switching any hardware channel into manual PWM mode,
//! its original SmartFan / `pwm_enable` state is saved and always restored on
//! `restore_motherboard_control()`, switching back to BIOS control, or `Drop`.

use crate::telemetry::FanReading;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MAX_RAMP_STEP: u8 = 4;
const DEMO_CHANNEL_COUNT: usize = 5;
const MAX_CONFIG_CHANNELS: usize = 32;

// ---------------------------------------------------------------------------
// Data model & Curve Engine
// ---------------------------------------------------------------------------

/// Built-in fan curve presets plus user-editable custom curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanPreset {
    Silent,
    Standard,
    Performance,
    FullSpeed,
    Custom,
}

impl FanPreset {
    pub const ALL: [Self; 5] = [
        Self::Silent,
        Self::Standard,
        Self::Performance,
        Self::FullSpeed,
        Self::Custom,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::Standard => "standard",
            Self::Performance => "performance",
            Self::FullSpeed => "full_speed",
            Self::Custom => "custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Silent => "Silent",
            Self::Standard => "Standard",
            Self::Performance => "Performance",
            Self::FullSpeed => "Full Speed",
            Self::Custom => "Custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "silent" | "quiet" => Some(Self::Silent),
            "standard" | "normal" | "balanced" => Some(Self::Standard),
            "performance" | "perf" | "turbo" => Some(Self::Performance),
            "full_speed" | "fullspeed" | "full-speed" | "full" | "max" => Some(Self::FullSpeed),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    /// Return the 5-point curve associated with this preset.
    ///
    /// For [`FanPreset::Custom`], returns the `Standard` baseline curve.
    pub const fn preset_curve(self) -> [CurvePoint; 5] {
        match self {
            Self::Silent => [
                CurvePoint::new(30, 20),
                CurvePoint::new(50, 30),
                CurvePoint::new(65, 45),
                CurvePoint::new(80, 65),
                CurvePoint::new(95, 90),
            ],
            Self::Standard | Self::Custom => [
                CurvePoint::new(30, 25),
                CurvePoint::new(50, 40),
                CurvePoint::new(65, 55),
                CurvePoint::new(80, 75),
                CurvePoint::new(100, 100),
            ],
            Self::Performance => [
                CurvePoint::new(30, 35),
                CurvePoint::new(45, 50),
                CurvePoint::new(60, 70),
                CurvePoint::new(75, 88),
                CurvePoint::new(90, 100),
            ],
            Self::FullSpeed => [
                CurvePoint::new(0, 100),
                CurvePoint::new(30, 100),
                CurvePoint::new(60, 100),
                CurvePoint::new(80, 100),
                CurvePoint::new(100, 100),
            ],
        }
    }
}

/// Single `(temperature °C, PWM duty %)` control point on a fan curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurvePoint {
    pub temp_c: u8,
    pub pwm_pct: u8,
}

impl CurvePoint {
    pub const fn new(temp_c: u8, pwm_pct: u8) -> Self {
        Self { temp_c, pwm_pct }
    }
}

/// Evaluate a fan curve using piecewise-linear interpolation.
///
/// - Unsorted control points are sorted safely without mutating the input.
/// - Temperatures below the first point or above the last point clamp to those endpoints.
/// - Empty slices fall back to `50%` duty; `NaN` temperatures fail safe to `100%`.
pub fn evaluate_curve(points: &[CurvePoint], temp_c: f32) -> u8 {
    if points.is_empty() {
        return 50;
    }
    if temp_c.is_nan() {
        return 100;
    }
    if points.len() == 1 {
        return points[0].pwm_pct.min(100);
    }

    // Fast stack path for typical 5-point curves (up to 8 points) with zero heap allocation.
    let mut stack_buf = [CurvePoint::new(0, 0); 8];
    let mut heap_buf: Vec<CurvePoint>;
    let sorted: &mut [CurvePoint] = if points.len() <= stack_buf.len() {
        stack_buf[..points.len()].copy_from_slice(points);
        &mut stack_buf[..points.len()]
    } else {
        heap_buf = points.to_vec();
        heap_buf.as_mut_slice()
    };
    sorted.sort_unstable_by_key(|p| (p.temp_c, p.pwm_pct));

    let last = sorted[sorted.len() - 1];
    if temp_c >= last.temp_c as f32 {
        return last.pwm_pct.min(100);
    }
    let first = sorted[0];
    if temp_c <= first.temp_c as f32 {
        return first.pwm_pct.min(100);
    }

    for pair in sorted.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let ta = a.temp_c as f32;
        let tb = b.temp_c as f32;
        if temp_c <= tb {
            let span = tb - ta;
            if span <= 0.0 {
                return b.pwm_pct.min(100);
            }
            let pa = a.pwm_pct.min(100) as f32;
            let pb = b.pwm_pct.min(100) as f32;
            let t = (temp_c - ta) / span;
            return (pa + (pb - pa) * t).round().clamp(0.0, 100.0) as u8;
        }
    }

    last.pwm_pct.min(100)
}

const fn ramp_rate_pct_per_sec(step: u8) -> Option<f32> {
    match step {
        0 => Some(3.0),
        1 => Some(6.0),
        2 => Some(12.0),
        3 => Some(25.0),
        _ => None, // step 4 (and higher clamped to 4): instant
    }
}

/// Apply discrete ramp-up / ramp-down smoothness toward `target_pwm`.
///
/// Steps `0..=4`:
/// - `0`: smoothest/slowest (~3%/sec)
/// - `1`: ~6%/sec
/// - `2`: ~12%/sec
/// - `3`: ~25%/sec
/// - `4`: instant (jumps straight to `target_pwm`)
///
/// Output is always clamped to `0.0..=100.0`.
pub fn apply_smoothness(
    current_pwm: f32,
    target_pwm: u8,
    ramp_up_step: u8,
    ramp_down_step: u8,
    dt_secs: f32,
) -> f32 {
    let target = target_pwm.min(100) as f32;
    let current = if current_pwm.is_finite() {
        current_pwm.clamp(0.0, 100.0)
    } else {
        target
    };

    if (target - current).abs() < f32::EPSILON {
        return target;
    }

    let step = if target > current {
        ramp_up_step.min(MAX_RAMP_STEP)
    } else {
        ramp_down_step.min(MAX_RAMP_STEP)
    };

    let Some(rate) = ramp_rate_pct_per_sec(step) else {
        return target;
    };

    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return current;
    }

    let max_delta = rate * dt_secs;
    if target > current {
        (current + max_delta).min(target).clamp(0.0, 100.0)
    } else {
        (current - max_delta).max(target).clamp(0.0, 100.0)
    }
}

/// Per-channel fan control settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanChannelConfig {
    pub index: usize,
    pub name: String,
    pub preset: FanPreset,
    pub custom_curve: [CurvePoint; 5],
    pub ramp_up: u8,
    pub ramp_down: u8,
    pub synced: bool,
}

impl FanChannelConfig {
    pub fn default_for(index: usize) -> Self {
        Self {
            index,
            name: format!("Fan #{}", index + 1),
            preset: FanPreset::Standard,
            custom_curve: FanPreset::Standard.preset_curve(),
            ramp_up: 2,
            ramp_down: 2,
            synced: false,
        }
    }

    /// Return the curve actively governing this channel.
    pub fn active_curve(&self) -> [CurvePoint; 5] {
        if self.preset == FanPreset::Custom {
            self.custom_curve
        } else {
            self.preset.preset_curve()
        }
    }
}

/// Persisted fan control configuration (`fans.toml`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanControlConfig {
    /// When `true` (default), fans remain under motherboard BIOS / SmartFan control.
    pub motherboard_control: bool,
    pub channels: Vec<FanChannelConfig>,
}

impl Default for FanControlConfig {
    fn default() -> Self {
        Self {
            motherboard_control: true,
            channels: (0..DEMO_CHANNEL_COUNT)
                .map(FanChannelConfig::default_for)
                .collect(),
        }
    }
}

impl FanControlConfig {
    /// Resolve the default per-user fan configuration path (`fans.toml`).
    pub fn default_path() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                return PathBuf::from(appdata).join("DeepRust").join("fans.toml");
            }
            PathBuf::from("fans.toml")
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                return PathBuf::from(xdg).join("deeprust").join("fans.toml");
            }
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home)
                    .join(".config")
                    .join("deeprust")
                    .join("fans.toml");
            }
            PathBuf::from("fans.toml")
        }
    }

    /// Load fan config from `path`, returning safe defaults if missing or unreadable.
    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(txt) => Self::parse_toml(&txt),
            Err(_) => Self::default(),
        }
    }

    /// Save fan config to `path`, creating parent directories if needed.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, self.to_toml())
    }

    /// Parse the flat key-value `fans.toml` format without external dependencies.
    pub fn parse_toml(input: &str) -> Self {
        let mut cfg = Self::default();
        let mut explicit_count: Option<usize> = None;
        let mut max_seen_idx: Option<usize> = None;

        for raw_line in input.lines() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((k, v_raw)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = unquote_toml(v_raw.trim());

            if key == "motherboard_control" {
                cfg.motherboard_control = parse_bool(&val, cfg.motherboard_control);
                continue;
            }
            if key == "channel_count" {
                if let Ok(n) = val.parse::<usize>() {
                    explicit_count = Some(n.min(MAX_CONFIG_CHANNELS));
                }
                continue;
            }

            if let Some((idx, field)) = parse_fan_key(key) {
                if idx >= MAX_CONFIG_CHANNELS {
                    continue;
                }
                max_seen_idx = Some(max_seen_idx.map_or(idx, |m| m.max(idx)));
                let ch = cfg.ensure_channel(idx);
                match field {
                    "name" => {
                        if !val.is_empty() {
                            ch.name = val;
                        }
                    }
                    "preset" => {
                        if let Some(preset) = FanPreset::parse(&val) {
                            ch.preset = preset;
                        }
                    }
                    "curve" => {
                        if let Some(curve) = parse_curve(&val) {
                            ch.custom_curve = curve;
                        }
                    }
                    "ramp_up" => {
                        if let Ok(step) = val.parse::<u8>() {
                            ch.ramp_up = step.min(MAX_RAMP_STEP);
                        }
                    }
                    "ramp_down" => {
                        if let Ok(step) = val.parse::<u8>() {
                            ch.ramp_down = step.min(MAX_RAMP_STEP);
                        }
                    }
                    "synced" => {
                        ch.synced = parse_bool(&val, ch.synced);
                    }
                    _ => {}
                }
            }
        }

        if let Some(count) = explicit_count {
            let target = count.max(max_seen_idx.map_or(0, |m| m + 1));
            if cfg.channels.len() > target {
                cfg.channels.truncate(target);
            } else {
                while cfg.channels.len() < target {
                    let next_idx = cfg.channels.len();
                    let _ = cfg.ensure_channel(next_idx);
                }
            }
        }

        for ch in &mut cfg.channels {
            ch.ramp_up = ch.ramp_up.min(MAX_RAMP_STEP);
            ch.ramp_down = ch.ramp_down.min(MAX_RAMP_STEP);
            for pt in &mut ch.custom_curve {
                pt.pwm_pct = pt.pwm_pct.min(100);
            }
        }

        cfg
    }

    /// Serialize fan config as clean, human-editable flat TOML.
    pub fn to_toml(&self) -> String {
        let mut out = format!(
            "# DeepRust fan control configuration\nmotherboard_control = {}\nchannel_count = {}\n",
            self.motherboard_control,
            self.channels.len()
        );

        for ch in &self.channels {
            let idx = ch.index;
            out.push('\n');
            out.push_str(&format!(
                "fan{idx}_name = \"{}\"\n\
                 fan{idx}_preset = \"{}\"\n\
                 fan{idx}_curve = \"{}\"\n\
                 fan{idx}_ramp_up = {}\n\
                 fan{idx}_ramp_down = {}\n\
                 fan{idx}_synced = {}\n",
                escape_toml(&ch.name),
                ch.preset.as_str(),
                format_curve(&ch.custom_curve),
                ch.ramp_up.min(MAX_RAMP_STEP),
                ch.ramp_down.min(MAX_RAMP_STEP),
                ch.synced,
            ));
        }

        out
    }

    /// Return a mutable reference to the channel with `index`, creating defaults up to `index` if absent.
    pub fn ensure_channel(&mut self, index: usize) -> &mut FanChannelConfig {
        if let Some(pos) = self.channels.iter().position(|c| c.index == index) {
            return &mut self.channels[pos];
        }
        for i in 0..=index {
            if !self.channels.iter().any(|c| c.index == i) {
                self.channels.push(FanChannelConfig::default_for(i));
            }
        }
        let pos = self
            .channels
            .iter()
            .position(|c| c.index == index)
            .expect("channel was just inserted");
        &mut self.channels[pos]
    }

    /// Copy `preset`, `custom_curve`, `ramp_up`, and `ramp_down` from `source_idx` to all channels.
    ///
    /// Marks `synced = true` on all non-source channels and `synced = false` on the source channel.
    pub fn sync_channel_to_all(&mut self, source_idx: usize) {
        let Some(src) = self.channels.iter().find(|c| c.index == source_idx) else {
            return;
        };
        let preset = src.preset;
        let custom_curve = src.custom_curve;
        let ramp_up = src.ramp_up.min(MAX_RAMP_STEP);
        let ramp_down = src.ramp_down.min(MAX_RAMP_STEP);

        for ch in &mut self.channels {
            ch.preset = preset;
            ch.custom_curve = custom_curve;
            ch.ramp_up = ramp_up;
            ch.ramp_down = ramp_down;
            ch.synced = ch.index != source_idx;
        }
    }

    fn channel_by_index(&self, index: usize) -> Option<&FanChannelConfig> {
        self.channels.iter().find(|c| c.index == index)
    }
}

// ---------------------------------------------------------------------------
// Zero-dependency TOML helpers (quote-aware so `#` in "Fan #1" is preserved)
// ---------------------------------------------------------------------------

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

fn unquote_toml(raw: &str) -> String {
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return raw.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn parse_bool(s: &str, default: bool) -> bool {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => true,
        "false" | "0" | "no" | "off" => false,
        _ => default,
    }
}

fn format_curve(curve: &[CurvePoint; 5]) -> String {
    let mut out = String::new();
    for (i, pt) in curve.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("{}:{}", pt.temp_c, pt.pwm_pct.min(100)));
    }
    out
}

fn parse_curve(s: &str) -> Option<[CurvePoint; 5]> {
    let mut pts = [CurvePoint::new(0, 0); 5];
    let mut count = 0usize;
    for item in s.split(',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return None;
        }
        if count >= 5 {
            return None;
        }
        let (t_str, p_str) = trimmed.split_once(':')?;
        let temp_c = t_str.trim().parse::<u8>().ok()?;
        let pwm_pct = p_str.trim().parse::<u8>().ok()?.min(100);
        pts[count] = CurvePoint::new(temp_c, pwm_pct);
        count += 1;
    }
    if count == 5 {
        Some(pts)
    } else {
        None
    }
}

fn parse_fan_key(key: &str) -> Option<(usize, &str)> {
    let rest = key.strip_prefix("fan")?;
    let (idx_str, field) = rest.split_once('_')?;
    if idx_str.is_empty() || !idx_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let idx = idx_str.parse::<usize>().ok()?;
    Some((idx, field))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn raw_to_pct(raw: u8) -> u8 {
    ((raw as f32) * 100.0 / 255.0).round().clamp(0.0, 100.0) as u8
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn pct_to_raw(pct: u8) -> u8 {
    ((pct.min(100) as f32) * 255.0 / 100.0).round().clamp(0.0, 255.0) as u8
}

// ---------------------------------------------------------------------------
// Hardware PWM Controller
// ---------------------------------------------------------------------------

/// Live state reported for a single fan header/channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanChannelState {
    pub index: usize,
    pub name: String,
    pub rpm: u32,
    pub pwm_pct: u8,
    pub controllable: bool,
}

/// Diagnostic status of the active fan-control backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanControllerStatus {
    pub backend_name: &'static str,
    pub available: bool,
    pub needs_admin: bool,
    pub note: String,
}

struct DemoBackend {
    current_pwm: [f32; DEMO_CHANNEL_COUNT],
    saved_bios_pwm: [Option<u8>; DEMO_CHANNEL_COUNT],
    manual_active: bool,
}

impl DemoBackend {
    fn new() -> Self {
        Self {
            current_pwm: [39.0; DEMO_CHANNEL_COUNT],
            saved_bios_pwm: [None; DEMO_CHANNEL_COUNT],
            manual_active: false,
        }
    }

    fn simulated_bios_pwm(cpu_temp_c: f32) -> u8 {
        let t = if cpu_temp_c.is_finite() {
            cpu_temp_c
        } else {
            52.0
        };
        (30.0 + (t - 30.0).clamp(0.0, 60.0) * (25.0 / 60.0))
            .round()
            .clamp(30.0, 55.0) as u8
    }

    fn simulated_rpm(channel_idx: usize, pwm_pct: u8) -> u32 {
        if pwm_pct == 0 {
            return 0;
        }
        match channel_idx {
            0 => 356 + (pwm_pct as u32) * 14, // ~902 RPM at 39% (~52°C)
            1 => 628 + (pwm_pct as u32) * 14, // ~1174 RPM at 39% (~52°C)
            _ => 0,
        }
    }

    fn update(&mut self, cfg: &FanControlConfig, cpu_temp_c: f32, dt_secs: f32) -> Vec<FanChannelState> {
        let bios_pwm = Self::simulated_bios_pwm(cpu_temp_c);
        if cfg.motherboard_control {
            self.restore_motherboard_control();
        } else {
            self.manual_active = true;
        }

        let mut states = Vec::with_capacity(DEMO_CHANNEL_COUNT);
        for i in 0..DEMO_CHANNEL_COUNT {
            let ch_cfg = cfg.channel_by_index(i);
            let name = ch_cfg
                .map(|c| c.name.clone())
                .unwrap_or_else(|| format!("Fan #{}", i + 1));

            let pwm_pct = if cfg.motherboard_control {
                self.current_pwm[i] = bios_pwm as f32;
                bios_pwm
            } else {
                if self.saved_bios_pwm[i].is_none() {
                    self.saved_bios_pwm[i] = Some(bios_pwm);
                }
                let (target, ramp_up, ramp_down) = if let Some(c) = ch_cfg {
                    (
                        evaluate_curve(&c.active_curve(), cpu_temp_c),
                        c.ramp_up,
                        c.ramp_down,
                    )
                } else {
                    (
                        evaluate_curve(&FanPreset::Standard.preset_curve(), cpu_temp_c),
                        2,
                        2,
                    )
                };
                let next = apply_smoothness(self.current_pwm[i], target, ramp_up, ramp_down, dt_secs);
                self.current_pwm[i] = next;
                next.round().clamp(0.0, 100.0) as u8
            };

            states.push(FanChannelState {
                index: i,
                name,
                rpm: Self::simulated_rpm(i, pwm_pct),
                pwm_pct,
                controllable: true,
            });
        }
        states
    }

    fn restore_motherboard_control(&mut self) {
        self.manual_active = false;
        for (i, slot) in self.saved_bios_pwm.iter_mut().enumerate() {
            if let Some(bios_pwm) = slot.take() {
                self.current_pwm[i] = bios_pwm as f32;
            }
        }
    }
}

enum FanBackend {
    Demo(DemoBackend),
    #[cfg(target_os = "windows")]
    Windows(win_backend::PawnIoFanBackend),
    #[cfg(target_os = "linux")]
    Linux(linux_backend::HwmonFanBackend),
    Unavailable,
}

/// Cross-platform fan controller with automatic BIOS/motherboard failsafe restoration.
pub struct FanController {
    status: FanControllerStatus,
    backend: FanBackend,
}

impl FanController {
    /// Create a new fan controller. Pass `demo = true` to simulate 5 channels without hardware access.
    pub fn new(demo: bool) -> Self {
        if demo {
            return Self {
                status: FanControllerStatus {
                    backend_name: "demo",
                    available: true,
                    needs_admin: false,
                    note: "Simulated 5-channel fan controller".to_string(),
                },
                backend: FanBackend::Demo(DemoBackend::new()),
            };
        }

        #[cfg(target_os = "windows")]
        {
            let (backend_opt, status) = win_backend::PawnIoFanBackend::open();
            let backend = match backend_opt {
                Some(b) => FanBackend::Windows(b),
                None => FanBackend::Unavailable,
            };
            Self { status, backend }
        }

        #[cfg(target_os = "linux")]
        {
            let (backend_opt, status) = linux_backend::HwmonFanBackend::discover();
            let backend = match backend_opt {
                Some(b) => FanBackend::Linux(b),
                None => FanBackend::Unavailable,
            };
            Self { status, backend }
        }

        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Self {
                status: FanControllerStatus {
                    backend_name: "none",
                    available: false,
                    needs_admin: false,
                    note: "Hardware PWM fan control is not supported on this platform".to_string(),
                },
                backend: FanBackend::Unavailable,
            }
        }
    }

    pub fn status(&self) -> &FanControllerStatus {
        &self.status
    }

    /// Update fan speeds according to `cfg` and return the latest channel readings.
    ///
    /// When `cfg.motherboard_control` is `true`, any previously taken-over channels are
    /// immediately restored to their original BIOS SmartFan / `pwm_enable` state.
    pub fn update(
        &mut self,
        cfg: &FanControlConfig,
        cpu_temp_c: f32,
        external_fans: &[FanReading],
        dt_secs: f32,
    ) -> Vec<FanChannelState> {
        match &mut self.backend {
            FanBackend::Demo(demo) => demo.update(cfg, cpu_temp_c, dt_secs),
            #[cfg(target_os = "windows")]
            FanBackend::Windows(win) => win.update(cfg, cpu_temp_c, dt_secs),
            #[cfg(target_os = "linux")]
            FanBackend::Linux(linux) => linux.update(cfg, cpu_temp_c, dt_secs),
            FanBackend::Unavailable => fallback_states(cfg, external_fans),
        }
    }

    /// Restore all saved hardware SmartFan / `pwm_enable` registers back to motherboard control.
    pub fn restore_motherboard_control(&mut self) {
        match &mut self.backend {
            FanBackend::Demo(demo) => demo.restore_motherboard_control(),
            #[cfg(target_os = "windows")]
            FanBackend::Windows(win) => win.restore_motherboard_control(),
            #[cfg(target_os = "linux")]
            FanBackend::Linux(linux) => linux.restore_motherboard_control(),
            FanBackend::Unavailable => {}
        }
    }
}

impl Drop for FanController {
    fn drop(&mut self) {
        self.restore_motherboard_control();
    }
}

fn fallback_states(cfg: &FanControlConfig, external_fans: &[FanReading]) -> Vec<FanChannelState> {
    if !external_fans.is_empty() {
        return external_fans
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = cfg
                    .channel_by_index(i)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| {
                        if f.label.is_empty() {
                            format!("Fan #{}", i + 1)
                        } else {
                            f.label.clone()
                        }
                    });
                FanChannelState {
                    index: i,
                    name,
                    rpm: f.rpm,
                    pwm_pct: 0,
                    controllable: false,
                }
            })
            .collect();
    }

    cfg.channels
        .iter()
        .map(|ch| FanChannelState {
            index: ch.index,
            name: ch.name.clone(),
            rpm: 0,
            pwm_pct: 0,
            controllable: false,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Windows backend: Nuvoton NCT677x / NCT679x via PawnIO LpcIO.bin
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod win_backend {
    use super::{
        apply_smoothness, evaluate_curve, pct_to_raw, raw_to_pct, FanChannelState,
        FanControlConfig, FanControllerStatus,
    };
    use std::ffi::{c_char, c_void};
    use std::fs;
    use std::mem;
    use std::path::PathBuf;
    use std::ptr;

    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_ABANDONED: u32 = 0x80;
    const E_ACCESSDENIED: i32 = 0x8007_0005u32 as i32;
    const MAX_NUVOTON_FANS: usize = 7;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn CreateMutexW(attrs: *mut c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
        fn ReleaseMutex(handle: *mut c_void) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }

    type PawnOpenFn = unsafe extern "system" fn(*mut *mut c_void) -> i32;
    type PawnLoadFn = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
    type PawnExecFn = unsafe extern "system" fn(
        *mut c_void,
        *const c_char,
        *const u64,
        usize,
        *mut u64,
        usize,
        *mut usize,
    ) -> i32;
    type PawnCloseFn = unsafe extern "system" fn(*mut c_void) -> i32;

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn load_lib(name: &str) -> *mut c_void {
        let w = wide_z(name);
        LoadLibraryW(w.as_ptr())
    }

    unsafe fn load_sym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Option<T> {
        debug_assert_eq!(name.last().copied(), Some(0));
        let p = GetProcAddress(lib, name.as_ptr() as *const c_char);
        if p.is_null() {
            return None;
        }
        Some(mem::transmute_copy::<*mut c_void, T>(&p))
    }

    fn find_pawnio_module(name: &str) -> Option<PathBuf> {
        let mut dirs = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(p) = exe.parent() {
                dirs.push(p.join("pawnio"));
            }
        }
        if let Ok(pd) = std::env::var("ProgramData") {
            dirs.push(PathBuf::from(pd).join("deeprust").join("pawnio"));
        }
        if let Ok(ad) = std::env::var("APPDATA") {
            dirs.push(PathBuf::from(ad).join("DeepRust").join("pawnio"));
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            let base = PathBuf::from(pf).join("PawnIO");
            dirs.push(base.join("modules"));
            dirs.push(base);
        }
        dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
    }

    struct ScopedMutex(*mut c_void, bool);

    impl ScopedMutex {
        fn lock(handle: *mut c_void, timeout_ms: u32) -> Self {
            if handle.is_null() {
                return Self(ptr::null_mut(), false);
            }
            let rc = unsafe { WaitForSingleObject(handle, timeout_ms) };
            let acquired = rc == WAIT_OBJECT_0 || rc == WAIT_ABANDONED;
            Self(handle, acquired)
        }

        fn is_acquired_or_absent(&self) -> bool {
            self.0.is_null() || self.1
        }
    }

    impl Drop for ScopedMutex {
        fn drop(&mut self) {
            if self.1 && !self.0.is_null() {
                unsafe {
                    ReleaseMutex(self.0);
                }
            }
        }
    }

    pub struct PawnIoFanBackend {
        lib: *mut c_void,
        handle: *mut c_void,
        isa_mutex: *mut c_void,
        exec: PawnExecFn,
        close: PawnCloseFn,
        hwm_base: u16,
        fan_count: usize,
        saved_modes: [Option<u8>; MAX_NUVOTON_FANS],
        current_pwm: [f32; MAX_NUVOTON_FANS],
        pwm_initialized: [bool; MAX_NUVOTON_FANS],
        last_good_rpm: [u32; MAX_NUVOTON_FANS],
        miss_count: [u8; MAX_NUVOTON_FANS],
    }

    // SAFETY: `lib`, `handle`, and `isa_mutex` are exclusively owned behind `&mut self`,
    // and the named ISA mutex is only ever acquired and released within a single synchronous call.
    unsafe impl Send for PawnIoFanBackend {}

    impl PawnIoFanBackend {
        pub fn open() -> (Option<Self>, FanControllerStatus) {
            let Some(mod_path) = find_pawnio_module("LpcIO.bin") else {
                return (
                    None,
                    FanControllerStatus {
                        backend_name: "pawnio-lpcio",
                        available: false,
                        needs_admin: false,
                        note: "PawnIO LpcIO.bin module not found".to_string(),
                    },
                );
            };
            let Ok(blob) = fs::read(&mod_path) else {
                return (
                    None,
                    FanControllerStatus {
                        backend_name: "pawnio-lpcio",
                        available: false,
                        needs_admin: false,
                        note: format!("Failed to read {}", mod_path.display()),
                    },
                );
            };
            if blob.is_empty() {
                return (
                    None,
                    FanControllerStatus {
                        backend_name: "pawnio-lpcio",
                        available: false,
                        needs_admin: false,
                        note: "PawnIO LpcIO.bin module is empty".to_string(),
                    },
                );
            }

            let dll_candidates = [
                std::env::var("ProgramFiles")
                    .ok()
                    .map(|pf| format!(r"{pf}\PawnIO\PawnIOLib.dll")),
                Some("PawnIOLib.dll".to_string()),
            ];

            unsafe {
                let mut lib: *mut c_void = ptr::null_mut();
                for cand in dll_candidates.into_iter().flatten() {
                    let h = load_lib(&cand);
                    if !h.is_null() {
                        lib = h;
                        break;
                    }
                }
                if lib.is_null() {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "PawnIOLib.dll not found (install PawnIO driver)".to_string(),
                        },
                    );
                }

                let (Some(open), Some(load), Some(exec), Some(close)) = (
                    load_sym::<PawnOpenFn>(lib, b"pawnio_open\0"),
                    load_sym::<PawnLoadFn>(lib, b"pawnio_load\0"),
                    load_sym::<PawnExecFn>(lib, b"pawnio_execute\0"),
                    load_sym::<PawnCloseFn>(lib, b"pawnio_close\0"),
                ) else {
                    FreeLibrary(lib);
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "PawnIOLib.dll is missing expected exports".to_string(),
                        },
                    );
                };

                let mut handle: *mut c_void = ptr::null_mut();
                let hr = open(&mut handle);
                if hr != 0 || handle.is_null() {
                    FreeLibrary(lib);
                    let note = if hr == E_ACCESSDENIED {
                        "PawnIO requires Administrator privileges for fan control".to_string()
                    } else {
                        format!(
                            "PawnIO LpcIO open failed (hr=0x{:08X}); Administrator privileges may be required",
                            hr as u32
                        )
                    };
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: true,
                            note,
                        },
                    );
                }

                if load(handle, blob.as_ptr(), blob.len()) != 0 {
                    let _ = close(handle);
                    FreeLibrary(lib);
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "Failed to load PawnIO LpcIO.bin module".to_string(),
                        },
                    );
                }

                let mtx_name = wide_z(r"Global\Access_ISABUS.HTP.Method");
                let isa_mutex = CreateMutexW(ptr::null_mut(), 0, mtx_name.as_ptr());

                let mut backend = Self {
                    lib,
                    handle,
                    isa_mutex,
                    exec,
                    close,
                    hwm_base: 0,
                    fan_count: 0,
                    saved_modes: [None; MAX_NUVOTON_FANS],
                    current_pwm: [0.0; MAX_NUVOTON_FANS],
                    pwm_initialized: [false; MAX_NUVOTON_FANS],
                    last_good_rpm: [0; MAX_NUVOTON_FANS],
                    miss_count: [0; MAX_NUVOTON_FANS],
                };

                let found = {
                    let guard = ScopedMutex::lock(backend.isa_mutex, 150);
                    if guard.is_acquired_or_absent() {
                        backend.probe_nuvoton()
                    } else {
                        false
                    }
                };

                if found {
                    let status = FanControllerStatus {
                        backend_name: "pawnio-lpcio",
                        available: true,
                        needs_admin: false,
                        note: format!(
                            "Nuvoton Super I/O ({} channels, HWM 0x{:04X})",
                            backend.fan_count, backend.hwm_base
                        ),
                    };
                    (Some(backend), status)
                } else {
                    (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "No supported Nuvoton NCT677x/NCT679x Super I/O chip detected"
                                .to_string(),
                        },
                    )
                }
            }
        }

        unsafe fn exec_n(&self, fn_name: &[u8], args: &[u64], want_out: bool) -> Option<u64> {
            let mut out = 0u64;
            let mut ret = 0usize;
            let in_ptr = if args.is_empty() {
                ptr::null()
            } else {
                args.as_ptr()
            };
            let out_ptr = if want_out { &mut out } else { ptr::null_mut() };
            let rc = (self.exec)(
                self.handle,
                fn_name.as_ptr() as *const c_char,
                in_ptr,
                args.len(),
                out_ptr,
                usize::from(want_out),
                &mut ret,
            );
            if rc == 0 {
                Some(out)
            } else {
                None
            }
        }

        unsafe fn pio_inb(&self, port: u16) -> Option<u8> {
            self.exec_n(b"ioctl_pio_inb\0", &[port as u64], true)
                .map(|v| (v & 0xFF) as u8)
        }

        unsafe fn pio_outb(&self, port: u16, val: u8) -> bool {
            self.exec_n(b"ioctl_pio_outb\0", &[port as u64, val as u64], false)
                .is_some()
        }

        unsafe fn sio_inb(&self, reg: u8) -> Option<u8> {
            self.exec_n(b"ioctl_superio_inb\0", &[reg as u64], true)
                .map(|v| (v & 0xFF) as u8)
        }

        unsafe fn sio_outb(&self, reg: u8, val: u8) {
            let _ = self.exec_n(b"ioctl_superio_outb\0", &[reg as u64, val as u64], false);
        }

        unsafe fn select_bank(&self, addr: u16, data: u16, bank: u8) -> bool {
            self.pio_outb(addr, 0x4E) && self.pio_outb(data, bank)
        }

        unsafe fn read_reg(&self, addr: u16, data: u16, reg: u8) -> Option<u8> {
            if !self.pio_outb(addr, reg) {
                return None;
            }
            self.pio_inb(data)
        }

        unsafe fn write_reg(&self, addr: u16, data: u16, reg: u8, val: u8) -> bool {
            self.pio_outb(addr, reg) && self.pio_outb(data, val)
        }

        unsafe fn probe_nuvoton(&mut self) -> bool {
            for (slot, port) in [(0u64, 0x2Eu16), (1u64, 0x4Eu16)] {
                if self.exec_n(b"ioctl_select_slot\0", &[slot], false).is_none() {
                    continue;
                }
                // Nuvoton/Winbond extended function entry sequence.
                let _ = self.pio_outb(port, 0x87);
                let _ = self.pio_outb(port, 0x87);
                let hi = self.sio_inb(0x20).unwrap_or(0);
                let lo = self.sio_inb(0x21).unwrap_or(0);
                let supported = matches!(
                    hi,
                    0xC3 | 0xC5 | 0xC8 | 0xC9 | 0xD1 | 0xD3 | 0xD4 | 0xD5 | 0xD8
                );
                if supported
                    && lo != 0xFF
                    && self.exec_n(b"ioctl_find_bars\0", &[], false).is_some()
                {
                    self.sio_outb(0x07, 0x0B); // LDN 0x0B = Hardware Monitor
                    let b_hi = self.sio_inb(0x60).unwrap_or(0) as u16;
                    let b_lo = self.sio_inb(0x61).unwrap_or(0) as u16;
                    let bar = ((b_hi << 8) | b_lo) & 0xFFF8;
                    let _ = self.pio_outb(port, 0xAA);
                    if bar >= 0x100 {
                        self.hwm_base = bar;
                        self.fan_count = if matches!(hi, 0xD1 | 0xD3 | 0xD4 | 0xD5 | 0xD8) {
                            7
                        } else {
                            5
                        };
                        return true;
                    }
                    continue;
                }
                let _ = self.pio_outb(port, 0xAA);
            }
            false
        }

        unsafe fn restore_channel_locked(&mut self, addr: u16, data: u16, i: usize) {
            if let Some(orig_mode) = self.saved_modes[i] {
                if self.select_bank(addr, data, (i + 1) as u8) {
                    let _ = self.write_reg(addr, data, 0x02, orig_mode);
                }
                self.saved_modes[i] = None;
            }
        }

        fn restore_with_timeout(&mut self, timeout_ms: u32) {
            if self.hwm_base < 0x100 || !self.saved_modes.iter().any(Option::is_some) {
                return;
            }
            unsafe {
                let guard = ScopedMutex::lock(self.isa_mutex, timeout_ms);
                if !guard.is_acquired_or_absent() {
                    return;
                }
                let addr = self.hwm_base + 5;
                let data = self.hwm_base + 6;
                let old_bank = self.read_reg(addr, data, 0x4E);

                for i in 0..self.fan_count {
                    self.restore_channel_locked(addr, data, i);
                }

                if let Some(b) = old_bank {
                    let _ = self.select_bank(addr, data, b);
                }
            }
        }

        pub fn restore_motherboard_control(&mut self) {
            self.restore_with_timeout(80);
        }

        pub fn update(
            &mut self,
            cfg: &FanControlConfig,
            cpu_temp_c: f32,
            dt_secs: f32,
        ) -> Vec<FanChannelState> {
            let mut out = Vec::with_capacity(self.fan_count);
            if self.hwm_base < 0x100 || self.fan_count == 0 {
                return out;
            }

            unsafe {
                let guard = ScopedMutex::lock(self.isa_mutex, 80);
                if !guard.is_acquired_or_absent() {
                    for i in 0..self.fan_count {
                        let name = cfg
                            .channel_by_index(i)
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| format!("Fan #{}", i + 1));
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm: self.last_good_rpm[i],
                            pwm_pct: self.current_pwm[i].round().clamp(0.0, 100.0) as u8,
                            controllable: true,
                        });
                    }
                    return out;
                }

                let addr = self.hwm_base + 5;
                let data = self.hwm_base + 6;
                let old_bank = self.read_reg(addr, data, 0x4E);

                // Read live RPMs from bank 4.
                let mut rpms = [0u32; MAX_NUVOTON_FANS];
                if self.select_bank(addr, data, 4) {
                    for (i, slot) in rpms.iter_mut().enumerate().take(self.fan_count) {
                        let reg_hi = 0xC0 + (i as u8) * 2;
                        let reg_lo = reg_hi + 1;
                        let hi = self.read_reg(addr, data, reg_hi);
                        let lo = self.read_reg(addr, data, reg_lo);
                        let rpm = match (hi, lo) {
                            (Some(0xFF), Some(0xFF)) | (None, _) | (_, None) => {
                                self.miss_count[i] = self.miss_count[i].saturating_add(1);
                                if self.miss_count[i] <= 2 {
                                    self.last_good_rpm[i]
                                } else {
                                    0
                                }
                            }
                            (Some(h), Some(l)) => {
                                let raw = ((h as u32) << 8) | (l as u32);
                                if (1..=15_000).contains(&raw) {
                                    self.last_good_rpm[i] = raw;
                                    self.miss_count[i] = 0;
                                    raw
                                } else {
                                    self.last_good_rpm[i] = 0;
                                    self.miss_count[i] = 0;
                                    0
                                }
                            }
                        };
                        *slot = rpm;
                    }
                }

                // Read current PWM and apply manual duty (or restore BIOS mode) on banks 1..=fan_count.
                for (i, &rpm) in rpms.iter().enumerate().take(self.fan_count) {
                    let ch_cfg = cfg.channel_by_index(i);
                    let name = ch_cfg
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Fan #{}", i + 1));
                    let bank = (i + 1) as u8;

                    if !self.select_bank(addr, data, bank) {
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: self.current_pwm[i].round().clamp(0.0, 100.0) as u8,
                            controllable: false,
                        });
                        continue;
                    }

                    let cur_raw = self.read_reg(addr, data, 0x01);
                    let cur_pct = cur_raw.map(raw_to_pct).unwrap_or_else(|| {
                        self.current_pwm[i].round().clamp(0.0, 100.0) as u8
                    });

                    if cfg.motherboard_control || ch_cfg.is_none() {
                        if self.saved_modes[i].is_some() {
                            self.restore_channel_locked(addr, data, i);
                        }
                        if let Some(raw) = cur_raw {
                            self.current_pwm[i] = raw_to_pct(raw) as f32;
                            self.pwm_initialized[i] = true;
                        }
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: true,
                        });
                        continue;
                    }

                    if !self.pwm_initialized[i] {
                        self.current_pwm[i] = cur_pct as f32;
                        self.pwm_initialized[i] = true;
                    }

                    let c = ch_cfg.expect("checked is_some above");
                    let mode_opt = self.read_reg(addr, data, 0x02);
                    let Some(cur_mode) = mode_opt.filter(|&m| m != 0xFF) else {
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: false,
                        });
                        continue;
                    };

                    let target_pwm = evaluate_curve(&c.active_curve(), cpu_temp_c);
                    let next_pwm = apply_smoothness(
                        self.current_pwm[i],
                        target_pwm,
                        c.ramp_up,
                        c.ramp_down,
                        dt_secs,
                    );
                    let out_pct = next_pwm.round().clamp(0.0, 100.0) as u8;
                    let out_raw = pct_to_raw(out_pct);

                    // Write target duty before switching SmartFan off to prevent a 0% glitch.
                    let wrote_duty = self.write_reg(addr, data, 0x09, out_raw);
                    let mut mode_ok = true;
                    if wrote_duty {
                        if self.saved_modes[i].is_none() {
                            self.saved_modes[i] = Some(cur_mode);
                        }
                        if (cur_mode & 0xF0) != 0 {
                            mode_ok = self.write_reg(addr, data, 0x02, cur_mode & 0x0F);
                        }
                    }

                    if wrote_duty && mode_ok {
                        self.current_pwm[i] = next_pwm;
                    }

                    out.push(FanChannelState {
                        index: i,
                        name,
                        rpm,
                        pwm_pct: if wrote_duty && mode_ok { out_pct } else { cur_pct },
                        controllable: wrote_duty && mode_ok,
                    });
                }

                if let Some(b) = old_bank {
                    let _ = self.select_bank(addr, data, b);
                }
            }

            out
        }
    }

    impl Drop for PawnIoFanBackend {
        fn drop(&mut self) {
            self.restore_with_timeout(500);
            unsafe {
                if !self.isa_mutex.is_null() {
                    CloseHandle(self.isa_mutex as isize);
                }
                if !self.handle.is_null() {
                    let _ = (self.close)(self.handle);
                }
                if !self.lib.is_null() {
                    FreeLibrary(self.lib);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Linux backend: /sys/class/hwmon/hwmon*/pwm[1-9]
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux_backend {
    use super::{
        apply_smoothness, evaluate_curve, pct_to_raw, raw_to_pct, FanChannelState,
        FanControlConfig, FanControllerStatus,
    };
    use std::fs::{self, OpenOptions};
    use std::path::{Path, PathBuf};

    struct HwmonFanChannel {
        index: usize,
        label: String,
        pwm_path: PathBuf,
        enable_path: PathBuf,
        fan_input_path: Option<PathBuf>,
        writable: bool,
        saved_enable: Option<String>,
        current_pwm: f32,
        pwm_initialized: bool,
    }

    impl HwmonFanChannel {
        fn read_rpm(&self) -> u32 {
            self.fan_input_path
                .as_ref()
                .and_then(|p| fs::read_to_string(p).ok())
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(0)
        }

        fn read_pwm_pct(&self) -> Option<u8> {
            fs::read_to_string(&self.pwm_path)
                .ok()
                .and_then(|s| s.trim().parse::<u8>().ok())
                .map(raw_to_pct)
        }

        fn restore(&mut self) {
            if let Some(orig) = self.saved_enable.take() {
                let _ = fs::write(&self.enable_path, orig);
            }
        }
    }

    pub struct HwmonFanBackend {
        channels: Vec<HwmonFanChannel>,
    }

    impl HwmonFanBackend {
        pub fn discover() -> (Option<Self>, FanControllerStatus) {
            let root = Path::new("/sys/class/hwmon");
            let Ok(entries) = fs::read_dir(root) else {
                return (
                    None,
                    FanControllerStatus {
                        backend_name: "hwmon",
                        available: false,
                        needs_admin: false,
                        note: "/sys/class/hwmon is unavailable".to_string(),
                    },
                );
            };

            let mut hwmon_dirs: Vec<(u32, String, PathBuf)> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .map(|p| {
                    let name = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                    let num = name
                        .strip_prefix("hwmon")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(u32::MAX);
                    (num, name, p)
                })
                .collect();
            hwmon_dirs.sort();

            let mut channels = Vec::new();
            let mut writable_count = 0usize;

            for (_, dir_name, dir) in hwmon_dirs {
                let chip = fs::read_to_string(dir.join("name"))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(dir_name);

                for n in 1u8..=9 {
                    let pwm_path = dir.join(format!("pwm{n}"));
                    let enable_path = dir.join(format!("pwm{n}_enable"));
                    if !pwm_path.is_file() || !enable_path.is_file() {
                        continue;
                    }
                    if fs::read_to_string(&pwm_path).is_err()
                        || fs::read_to_string(&enable_path).is_err()
                    {
                        continue;
                    }
                    let fan_input = dir.join(format!("fan{n}_input"));
                    let fan_input_path = fan_input.is_file().then_some(fan_input);
                    let writable = is_read_writable(&pwm_path) && is_read_writable(&enable_path);
                    if writable {
                        writable_count += 1;
                    }
                    let index = channels.len();
                    channels.push(HwmonFanChannel {
                        index,
                        label: format!("{chip}/fan{n}"),
                        pwm_path,
                        enable_path,
                        fan_input_path,
                        writable,
                        saved_enable: None,
                        current_pwm: 0.0,
                        pwm_initialized: false,
                    });
                }
            }

            if channels.is_empty() {
                return (
                    None,
                    FanControllerStatus {
                        backend_name: "hwmon",
                        available: false,
                        needs_admin: false,
                        note: "No hwmon PWM fan control interfaces found".to_string(),
                    },
                );
            }

            let status = if writable_count > 0 {
                FanControllerStatus {
                    backend_name: "hwmon",
                    available: true,
                    needs_admin: false,
                    note: format!(
                        "{writable_count}/{} hwmon PWM channels writable",
                        channels.len()
                    ),
                }
            } else {
                FanControllerStatus {
                    backend_name: "hwmon",
                    available: false,
                    needs_admin: true,
                    note: "hwmon PWM interfaces found but not writable (run as root or add a udev rule)"
                        .to_string(),
                }
            };

            (Some(Self { channels }), status)
        }

        pub fn restore_motherboard_control(&mut self) {
            for ch in &mut self.channels {
                ch.restore();
            }
        }

        pub fn update(
            &mut self,
            cfg: &FanControlConfig,
            cpu_temp_c: f32,
            dt_secs: f32,
        ) -> Vec<FanChannelState> {
            let mut out = Vec::with_capacity(self.channels.len());

            for ch in &mut self.channels {
                let ch_cfg = cfg.channel_by_index(ch.index);
                let name = ch_cfg
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| ch.label.clone());
                let rpm = ch.read_rpm();
                let cur_pct = ch.read_pwm_pct().unwrap_or_else(|| {
                    ch.current_pwm.round().clamp(0.0, 100.0) as u8
                });

                if cfg.motherboard_control || !ch.writable || ch_cfg.is_none() {
                    if ch.saved_enable.is_some() {
                        ch.restore();
                    }
                    ch.current_pwm = cur_pct as f32;
                    ch.pwm_initialized = true;
                    out.push(FanChannelState {
                        index: ch.index,
                        name,
                        rpm,
                        pwm_pct: cur_pct,
                        controllable: ch.writable,
                    });
                    continue;
                }

                if !ch.pwm_initialized {
                    ch.current_pwm = cur_pct as f32;
                    ch.pwm_initialized = true;
                }

                let c = ch_cfg.expect("checked is_some above");
                if ch.saved_enable.is_none() {
                    let Ok(orig) = fs::read_to_string(&ch.enable_path) else {
                        out.push(FanChannelState {
                            index: ch.index,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: false,
                        });
                        continue;
                    };
                    if fs::write(&ch.enable_path, "1").is_err() {
                        out.push(FanChannelState {
                            index: ch.index,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: false,
                        });
                        continue;
                    }
                    ch.saved_enable = Some(orig.trim().to_string());
                }

                let target_pwm = evaluate_curve(&c.active_curve(), cpu_temp_c);
                let next_pwm =
                    apply_smoothness(ch.current_pwm, target_pwm, c.ramp_up, c.ramp_down, dt_secs);
                let out_pct = next_pwm.round().clamp(0.0, 100.0) as u8;
                let out_raw = pct_to_raw(out_pct);

                let wrote = fs::write(&ch.pwm_path, out_raw.to_string()).is_ok();
                if wrote {
                    ch.current_pwm = next_pwm;
                }

                out.push(FanChannelState {
                    index: ch.index,
                    name,
                    rpm,
                    pwm_pct: if wrote { out_pct } else { cur_pct },
                    controllable: wrote,
                });
            }

            out
        }
    }

    impl Drop for HwmonFanBackend {
        fn drop(&mut self) {
            self.restore_motherboard_control();
        }
    }

    fn is_read_writable(path: &Path) -> bool {
        OpenOptions::new().read(true).write(true).open(path).is_ok()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_curves_match_exact_anchors_and_clamp() {
        let silent = FanPreset::Silent.preset_curve();
        assert_eq!(evaluate_curve(&silent, 10.0), 20);
        assert_eq!(evaluate_curve(&silent, 30.0), 20);
        assert_eq!(evaluate_curve(&silent, 50.0), 30);
        assert_eq!(evaluate_curve(&silent, 65.0), 45);
        assert_eq!(evaluate_curve(&silent, 80.0), 65);
        assert_eq!(evaluate_curve(&silent, 95.0), 90);
        assert_eq!(evaluate_curve(&silent, 110.0), 90);

        let standard = FanPreset::Standard.preset_curve();
        assert_eq!(evaluate_curve(&standard, 30.0), 25);
        assert_eq!(evaluate_curve(&standard, 50.0), 40);
        assert_eq!(evaluate_curve(&standard, 65.0), 55);
        assert_eq!(evaluate_curve(&standard, 80.0), 75);
        assert_eq!(evaluate_curve(&standard, 100.0), 100);

        let perf = FanPreset::Performance.preset_curve();
        assert_eq!(evaluate_curve(&perf, 30.0), 35);
        assert_eq!(evaluate_curve(&perf, 45.0), 50);
        assert_eq!(evaluate_curve(&perf, 60.0), 70);
        assert_eq!(evaluate_curve(&perf, 75.0), 88);
        assert_eq!(evaluate_curve(&perf, 90.0), 100);
        assert_eq!(evaluate_curve(&perf, 105.0), 100);

        let full = FanPreset::FullSpeed.preset_curve();
        assert_eq!(evaluate_curve(&full, 0.0), 100);
        assert_eq!(evaluate_curve(&full, 30.0), 100);
        assert_eq!(evaluate_curve(&full, 60.0), 100);
        assert_eq!(evaluate_curve(&full, 80.0), 100);
        assert_eq!(evaluate_curve(&full, 100.0), 100);
    }

    #[test]
    fn evaluate_curve_interpolates_unsorted_and_custom_and_edges() {
        let unsorted = [
            CurvePoint::new(80, 90),
            CurvePoint::new(20, 10),
            CurvePoint::new(60, 70),
            CurvePoint::new(40, 30),
            CurvePoint::new(100, 100),
        ];
        assert_eq!(evaluate_curve(&unsorted, 5.0), 10);
        assert_eq!(evaluate_curve(&unsorted, 30.0), 20);
        assert_eq!(evaluate_curve(&unsorted, 50.0), 50);
        assert_eq!(evaluate_curve(&unsorted, 70.0), 80);
        assert_eq!(evaluate_curve(&unsorted, 90.0), 95);
        assert_eq!(evaluate_curve(&unsorted, 120.0), 100);

        let dup = [CurvePoint::new(50, 30), CurvePoint::new(50, 70)];
        assert_eq!(evaluate_curve(&dup, 50.0), 70);

        let single = [CurvePoint::new(40, 130)];
        assert_eq!(evaluate_curve(&single, 10.0), 100);
        assert_eq!(evaluate_curve(&single, 90.0), 100);

        assert_eq!(evaluate_curve(&[], 50.0), 50);
        assert_eq!(evaluate_curve(&unsorted, f32::NAN), 100);
    }

    #[test]
    fn apply_smoothness_ramps_up_and_down_across_all_steps() {
        // Ramp up for 1.0s from 40% to 80%.
        assert!((apply_smoothness(40.0, 80, 0, 0, 1.0) - 43.0).abs() < 1e-4);
        assert!((apply_smoothness(40.0, 80, 1, 1, 1.0) - 46.0).abs() < 1e-4);
        assert!((apply_smoothness(40.0, 80, 2, 2, 1.0) - 52.0).abs() < 1e-4);
        assert!((apply_smoothness(40.0, 80, 3, 3, 1.0) - 65.0).abs() < 1e-4);
        assert!((apply_smoothness(40.0, 80, 4, 4, 1.0) - 80.0).abs() < 1e-4);

        // Ramp down for 1.0s from 80% to 40%.
        assert!((apply_smoothness(80.0, 40, 4, 0, 1.0) - 77.0).abs() < 1e-4);
        assert!((apply_smoothness(80.0, 40, 4, 1, 1.0) - 74.0).abs() < 1e-4);
        assert!((apply_smoothness(80.0, 40, 4, 2, 1.0) - 68.0).abs() < 1e-4);
        assert!((apply_smoothness(80.0, 40, 4, 3, 1.0) - 55.0).abs() < 1e-4);
        assert!((apply_smoothness(80.0, 40, 4, 4, 1.0) - 40.0).abs() < 1e-4);

        // Asymmetric ramp: fast up (4), slow down (0).
        assert!((apply_smoothness(30.0, 60, 4, 0, 0.5) - 60.0).abs() < 1e-4);
        assert!((apply_smoothness(60.0, 30, 4, 0, 0.5) - 58.5).abs() < 1e-4);

        // Clamping and edge cases.
        assert!((apply_smoothness(-20.0, 200, 4, 4, 1.0) - 100.0).abs() < 1e-4);
        assert!((apply_smoothness(120.0, 0, 4, 4, 1.0) - 0.0).abs() < 1e-4);
        assert!((apply_smoothness(50.0, 52, 3, 3, 1.0) - 52.0).abs() < 1e-4);
        assert!((apply_smoothness(50.0, 80, 2, 2, 0.0) - 50.0).abs() < 1e-4);
        assert!((apply_smoothness(50.0, 80, 9, 9, 0.0) - 80.0).abs() < 1e-4);
    }

    #[test]
    fn config_defaults_and_toml_round_trip() {
        let def = FanControlConfig::default();
        assert!(def.motherboard_control);
        assert_eq!(def.channels.len(), 5);
        for (i, ch) in def.channels.iter().enumerate() {
            assert_eq!(ch.index, i);
            assert_eq!(ch.name, format!("Fan #{}", i + 1));
            assert_eq!(ch.preset, FanPreset::Standard);
            assert_eq!(ch.ramp_up, 2);
            assert_eq!(ch.ramp_down, 2);
            assert!(!ch.synced);
        }

        let mut cfg = def.clone();
        cfg.motherboard_control = false;
        cfg.channels[0].name = "AIO Pump #1 \"Top\" \\ Front".to_string();
        cfg.channels[0].preset = FanPreset::Performance;
        cfg.channels[0].ramp_up = 4;
        cfg.channels[0].ramp_down = 1;
        cfg.channels[1].preset = FanPreset::Custom;
        cfg.channels[1].custom_curve = [
            CurvePoint::new(25, 15),
            CurvePoint::new(45, 35),
            CurvePoint::new(60, 55),
            CurvePoint::new(75, 80),
            CurvePoint::new(90, 100),
        ];
        cfg.channels[1].synced = true;
        cfg.channels[2].preset = FanPreset::Silent;
        cfg.channels[3].preset = FanPreset::FullSpeed;

        let toml = cfg.to_toml();
        let parsed = FanControlConfig::parse_toml(&toml);
        assert_eq!(parsed, cfg);

        // File save + load round-trip.
        let tmp_dir = std::env::temp_dir().join(format!(
            "deeprust-fan-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = tmp_dir.join("nested").join("fans.toml");
        cfg.save(&path).expect("save fans.toml");
        assert_eq!(FanControlConfig::load_or_default(&path), cfg);
        assert_eq!(
            FanControlConfig::load_or_default(&tmp_dir.join("missing.toml")),
            FanControlConfig::default()
        );
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn config_parse_clamps_malformed_values_and_sync_channel_to_all() {
        let raw = r#"
            # Header comment
            motherboard_control = false
            fan0_name = "Intake #1" # inline comment
            fan0_preset = "bogus"
            fan0_curve = "bad_curve"
            fan0_ramp_up = 99
            fan0_ramp_down = 0
            fan5_preset = "full_speed"
        "#;
        let mut cfg = FanControlConfig::parse_toml(raw);
        assert!(!cfg.motherboard_control);
        assert_eq!(cfg.channels.len(), 6);
        assert_eq!(cfg.channels[0].name, "Intake #1");
        assert_eq!(cfg.channels[0].preset, FanPreset::Standard);
        assert_eq!(cfg.channels[0].ramp_up, 4);
        assert_eq!(cfg.channels[0].ramp_down, 0);
        assert_eq!(cfg.channels[5].preset, FanPreset::FullSpeed);

        let custom = [
            CurvePoint::new(20, 20),
            CurvePoint::new(40, 40),
            CurvePoint::new(60, 65),
            CurvePoint::new(75, 85),
            CurvePoint::new(90, 100),
        ];
        cfg.channels[2].preset = FanPreset::Custom;
        cfg.channels[2].custom_curve = custom;
        cfg.channels[2].ramp_up = 3;
        cfg.channels[2].ramp_down = 1;
        cfg.sync_channel_to_all(2);

        for ch in &cfg.channels {
            assert_eq!(ch.preset, FanPreset::Custom);
            assert_eq!(ch.custom_curve, custom);
            assert_eq!(ch.ramp_up, 3);
            assert_eq!(ch.ramp_down, 1);
            assert_eq!(ch.synced, ch.index != 2);
        }
        // Names remain untouched when syncing curves.
        assert_eq!(cfg.channels[0].name, "Intake #1");
    }

    #[test]
    fn preset_parse_and_as_str_round_trip() {
        for preset in FanPreset::ALL {
            assert_eq!(FanPreset::parse(preset.as_str()), Some(preset));
        }
        assert_eq!(FanPreset::parse("FullSpeed"), Some(FanPreset::FullSpeed));
        assert_eq!(FanPreset::parse("unknown"), None);
    }

    #[test]
    fn demo_controller_bios_manual_restore_and_drop() {
        let mut ctrl = FanController::new(true);
        assert_eq!(ctrl.status().backend_name, "demo");
        assert!(ctrl.status().available);
        assert!(!ctrl.status().needs_admin);

        let mut cfg = FanControlConfig::default();
        let bios_states = ctrl.update(&cfg, 52.0, &[], 1.0);
        assert_eq!(bios_states.len(), 5);
        assert!(bios_states.iter().all(|s| s.controllable));
        assert_eq!(bios_states[0].pwm_pct, 39);
        assert_eq!(bios_states[0].rpm, 902);
        assert_eq!(bios_states[1].rpm, 1174);
        assert_eq!(bios_states[2].rpm, 0);
        assert_eq!(bios_states[3].rpm, 0);
        assert_eq!(bios_states[4].rpm, 0);

        // Switch to manual control with instant FullSpeed on Fan #1 and Silent (step 0) on Fan #2.
        cfg.motherboard_control = false;
        cfg.channels[0].preset = FanPreset::FullSpeed;
        cfg.channels[0].ramp_up = 4;
        cfg.channels[1].preset = FanPreset::Performance;
        cfg.channels[1].ramp_up = 0;

        let manual = ctrl.update(&cfg, 60.0, &[], 1.0);
        assert_eq!(manual[0].pwm_pct, 100);
        assert_eq!(manual[0].rpm, 356 + 100 * 14);
        // Performance @ 60°C targets 70%, ramping from BIOS 39% at 3%/sec for 1s => 42%.
        assert_eq!(manual[1].pwm_pct, 42);
        assert!(manual[1].rpm > bios_states[1].rpm);
        assert_eq!(manual[2].rpm, 0);

        if let FanBackend::Demo(ref d) = ctrl.backend {
            assert!(d.manual_active);
            assert!(d.saved_bios_pwm.iter().all(Option::is_some));
        } else {
            panic!("expected demo backend");
        }

        // Explicit restore clears manual mode and saved BIOS values.
        ctrl.restore_motherboard_control();
        if let FanBackend::Demo(ref d) = ctrl.backend {
            assert!(!d.manual_active);
            assert!(d.saved_bios_pwm.iter().all(Option::is_none));
        }

        // Switching motherboard_control back on also restores BIOS tracking.
        let _ = ctrl.update(&cfg, 60.0, &[], 1.0);
        cfg.motherboard_control = true;
        let restored = ctrl.update(&cfg, 52.0, &[], 1.0);
        assert_eq!(restored[0].pwm_pct, 39);
        assert_eq!(restored[0].rpm, 902);
        if let FanBackend::Demo(ref d) = ctrl.backend {
            assert!(!d.manual_active);
            assert!(d.saved_bios_pwm.iter().all(Option::is_none));
        }

        // Dropping while in manual control invokes restore cleanly without panicking.
        cfg.motherboard_control = false;
        let _ = ctrl.update(&cfg, 75.0, &[], 1.0);
        drop(ctrl);
    }
}
