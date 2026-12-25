//! Fan curve engine, persistence (`fans.toml`), and hardware PWM control.
//!
//! Zero external dependencies — pure Rust `std` with:
//! - **Demo mode**: realistic 5-channel software simulation for testing without hardware access.
//! - **Windows**: optional Nuvoton NCT677x/NCT679x (RPM + PWM) & NCT6683D/6686D/6687D
//!   (read-only RPM) and ITE IT86xx/IT87xx (16-bit RPM + PWM) Super I/O control via
//!   user-installed `PawnIOLib.dll` + `LpcIO.bin`, guarded by `Global\Access_ISABUS.HTP.Method`.
//! - **Linux**: native `/sys/class/hwmon/hwmon*/pwm[1-9]` control.
//!
//! Safety invariant: `FanControlConfig::default()` starts in motherboard/BIOS control mode
//! (`motherboard_control: true`). Before switching any hardware channel into manual PWM mode,
//! its original SmartFan / `pwm_enable` state is saved and always restored on
//! `restore_motherboard_control()`, switching back to BIOS control, or `Drop`.

use crate::telemetry::FanReading;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_RAMP_STEP: u8 = 4;
const DEMO_CHANNEL_COUNT: usize = 5;
const MAX_CONFIG_CHANNELS: usize = 32;
const INVALID_TEMP_DEBOUNCE: u8 = 3;
const FAILSAFE_PWM_PCT: u8 = 90;
const TEMP_HYSTERESIS_C: f32 = 2.0;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Maximum fan channels tracked across a single Windows Super I/O session.
#[cfg(any(target_os = "windows", test))]
pub(crate) const MAX_SUPERIO_FANS: usize = 7;

/// Maximum fan/PWM channels exposed by supported ITE IT86xx/IT87xx chips (`it87.c`).
#[cfg(any(target_os = "windows", test))]
pub(crate) const MAX_ITE_FANS: usize = 6;

/// Super I/O chip family detected via PawnIO `LpcIO.bin`.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SuperIoKind {
    NuvotonNct677x,
    NuvotonNct668x,
    Ite,
}

/// Metadata for a detected Super I/O chip.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SuperIoChipInfo {
    pub kind: SuperIoKind,
    pub chip_id: u16,
    pub name: &'static str,
    pub fan_count: usize,
    pub pwm_count: usize,
}

/// Classify a Nuvoton Super I/O device ID (`reg 0x20` = `hi`, `reg 0x21` = `lo`).
///
/// Checks `NCT6683D` (`0xC73x`), `NCT6686D` (`0xD44x`), and `NCT6687D` (`0xD59x`) first using a
/// `0xFFF0` mask so they never collide with `NCT679x` chips sharing high bytes `0xD4`/`0xD5`.
/// `NCT668x` chips expose read-only RPM (`pwm_count = 0`) because their EC PWM curve layouts vary
/// across motherboard firmware revisions.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn classify_nuvoton_chip(hi: u8, lo: u8) -> Option<SuperIoChipInfo> {
    if lo == 0xFF {
        return None;
    }
    let id = ((hi as u16) << 8) | (lo as u16);
    match id & 0xFFF0 {
        0xC730 => {
            return Some(SuperIoChipInfo {
                kind: SuperIoKind::NuvotonNct668x,
                chip_id: id,
                name: "NCT6683D",
                fan_count: MAX_SUPERIO_FANS,
                pwm_count: 0,
            });
        }
        0xD440 => {
            return Some(SuperIoChipInfo {
                kind: SuperIoKind::NuvotonNct668x,
                chip_id: id,
                name: "NCT6686D",
                fan_count: MAX_SUPERIO_FANS,
                pwm_count: 0,
            });
        }
        0xD590 => {
            return Some(SuperIoChipInfo {
                kind: SuperIoKind::NuvotonNct668x,
                chip_id: id,
                name: "NCT6687D",
                fan_count: MAX_SUPERIO_FANS,
                pwm_count: 0,
            });
        }
        _ => {}
    }

    let (name, fan_count, pwm_count) = match hi {
        0xC3 => ("NCT6776", 5, 3), // NCT6776 only exposes 3 PWM control banks safely.
        0xC5 => ("NCT6779", 5, 5),
        0xC8 => ("NCT6791", 5, 5),
        0xC9 => ("NCT6792", 5, 5),
        0xD1 => ("NCT6793", 7, 7),
        0xD3 => ("NCT6795", 7, 7),
        0xD4 => {
            if (id & 0xFFF8) == 0xD428 {
                ("NCT6798", 7, 7)
            } else if (id & 0xFFF0) == 0xD450 {
                ("NCT6797", 7, 7)
            } else {
                ("NCT6796", 7, 7)
            }
        }
        0xD5 => ("NCT679x", 7, 7),
        0xD8 => ("NCT6799", 7, 7),
        _ => return None,
    };

    Some(SuperIoChipInfo {
        kind: SuperIoKind::NuvotonNct677x,
        chip_id: id,
        name,
        fan_count,
        pwm_count,
    })
}

/// Classify a supported ITE IT86xx/IT87xx Super I/O device ID (`reg 0x20` = `hi`, `reg 0x21` = `lo`).
#[cfg(any(target_os = "windows", test))]
pub(crate) fn classify_ite_chip(hi: u8, lo: u8) -> Option<SuperIoChipInfo> {
    let id = ((hi as u16) << 8) | (lo as u16);
    let (name, fan_count, pwm_count) = match id {
        0x8721 => ("IT8721F", 3, 3),
        0x8728 => ("IT8728F", 5, 3),
        0x8771 => ("IT8771E", 3, 3),
        0x8772 => ("IT8772E", 3, 3),
        0x8620 => ("IT8620E", 5, 5),
        0x8625 => ("IT8625E", 6, 6),
        0x8628 => ("IT8628E", 5, 5),
        0x8655 => ("IT8655E", 5, 3),
        0x8665 => ("IT8665E", 6, 6),
        0x8686 => ("IT8686E", 6, 6),
        0x8688 => ("IT8688E", 6, 6),
        0x8689 => ("IT8689E", 6, 6),
        0x8696 => ("IT8696E", 6, 6),
        0x8733 | 0x8792 => ("IT8792E", 3, 3),
        0x8695 => ("IT8795E", 3, 3),
        _ => return None,
    };
    Some(SuperIoChipInfo {
        kind: SuperIoKind::Ite,
        chip_id: id,
        name,
        fan_count,
        pwm_count,
    })
}

/// Nuvoton NCT677x/NCT679x Super I/O control register banks for FAN1..FAN7.
#[cfg(any(target_os = "windows", test))]
pub(crate) const FAN_CTRL_BANKS: [u8; 7] = [0x01, 0x02, 0x03, 0x08, 0x09, 0x0A, 0x0B];

/// Nuvoton NCT677x/NCT679x live PWM output registers in bank `0x00` for FAN1..FAN7.
#[cfg(any(target_os = "windows", test))]
pub(crate) const FAN_PWM_OUT_REG: [u8; 7] = [0x01, 0x03, 0x11, 0x13, 0x15, 0x17, 0x29];

/// ITE Environment Controller 16-bit fan tachometer low-byte registers (`IT87_REG_FAN`).
#[cfg(any(target_os = "windows", test))]
pub(crate) const ITE_REG_FAN: [u8; MAX_ITE_FANS] = [0x0D, 0x0E, 0x0F, 0x80, 0x82, 0x4C];

/// ITE Environment Controller 16-bit fan tachometer high-byte registers (`IT87_REG_FANX`).
#[cfg(any(target_os = "windows", test))]
pub(crate) const ITE_REG_FANX: [u8; MAX_ITE_FANS] = [0x18, 0x19, 0x1A, 0x81, 0x83, 0x4D];

/// Standard ITE PWM control registers (`IT87_REG_PWM`).
#[cfg(any(target_os = "windows", test))]
pub(crate) const ITE_REG_PWM: [u8; MAX_ITE_FANS] = [0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF];

/// Alternate ITE PWM control registers for IT8655E / IT8665E (`IT87_REG_PWM_8665`).
#[cfg(any(target_os = "windows", test))]
pub(crate) const ITE_REG_PWM_8665: [u8; MAX_ITE_FANS] = [0x15, 0x16, 0x17, 0x1E, 0x1F, 0x92];

/// ITE manual PWM duty-cycle registers for `FEAT_NEWER_AUTOPWM` chips (`IT87_REG_PWM_DUTY`).
#[cfg(any(target_os = "windows", test))]
pub(crate) const ITE_REG_PWM_DUTY: [u8; MAX_ITE_FANS] = [0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB];

/// Base EC register offset for NCT6683D / NCT6686D / NCT6687D fan RPMs (`NCT6683_REG_FAN_RPM`).
#[cfg(any(target_os = "windows", test))]
pub(crate) const NCT668X_REG_FAN_RPM_BASE: u16 = 0x0140;

#[cfg(any(target_os = "windows", test))]
pub(crate) fn nuvoton_ctrl_bank(channel_idx: usize) -> Option<u8> {
    FAN_CTRL_BANKS.get(channel_idx).copied()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn nuvoton_pwm_out_reg(channel_idx: usize) -> Option<u8> {
    FAN_PWM_OUT_REG.get(channel_idx).copied()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn ite_pwm_ctrl_reg(chip_id: u16, channel_idx: usize) -> Option<u8> {
    let table = if matches!(chip_id, 0x8655 | 0x8665) {
        &ITE_REG_PWM_8665
    } else {
        &ITE_REG_PWM
    };
    table.get(channel_idx).copied()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn ite_pwm_duty_reg(channel_idx: usize) -> Option<u8> {
    ITE_REG_PWM_DUTY.get(channel_idx).copied()
}

/// Compute the manual software-PWM control register value for an ITE chip.
///
/// Clears bit 7 (SmartGuardian automatic mode). On `IT8689E` (`0x8689`), matching Linux
/// `frankcrawford/it87` #96 and LibreHardwareMonitor, all low 7 bits must be set (`0x7F`) so the
/// chip unlinks its internal thermal source map and honors `IT87_REG_PWM_DUTY`.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn ite_manual_pwm_ctrl(chip_id: u16, cur_ctrl: u8) -> u8 {
    if chip_id == 0x8689 {
        0x7F
    } else {
        cur_ctrl & 0x7F
    }
}

/// Convert an ITE 16-bit tachometer reading (`lo` from `IT87_REG_FAN`, `hi` from `IT87_REG_FANX`)
/// into RPM using Linux `it87.c`'s `FAN16_FROM_REG(val) = 1350000 / (val * 2)`.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn ite_fan16_rpm(lo: u8, hi: u8) -> u32 {
    let raw = ((hi as u16) << 8) | (lo as u16);
    if raw == 0 || raw == 0xFFFF {
        return 0;
    }
    let rpm = 1_350_000u32 / (u32::from(raw) * 2);
    if (1..=15_000).contains(&rpm) {
        rpm
    } else {
        0
    }
}

/// Convert a Nuvoton big-endian RPM register pair (`hi`, `lo`) into RPM.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn nuvoton_rpm_raw(hi: u8, lo: u8) -> u32 {
    let raw = ((hi as u32) << 8) | (lo as u32);
    if (1..=15_000).contains(&raw) {
        raw
    } else {
        0
    }
}

fn is_valid_cpu_temp(temp_c: f32) -> bool {
    temp_c.is_finite() && temp_c > 0.0
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TempAction {
    Control(f32),
    Hold,
    Failsafe,
}

#[derive(Debug, Clone, Copy, Default)]
struct TempGuard {
    effective_temp_c: Option<f32>,
    invalid_streak: u8,
}

impl TempGuard {
    fn reset(&mut self) {
        self.effective_temp_c = None;
        self.invalid_streak = 0;
    }

    fn step(&mut self, raw_temp_c: f32, deadband_c: f32) -> TempAction {
        if !is_valid_cpu_temp(raw_temp_c) {
            self.invalid_streak = self.invalid_streak.saturating_add(1);
            if self.invalid_streak >= INVALID_TEMP_DEBOUNCE {
                self.effective_temp_c = None;
                return TempAction::Failsafe;
            }
            return TempAction::Hold;
        }
        self.invalid_streak = 0;
        let eff = match self.effective_temp_c {
            None => raw_temp_c,
            Some(prev) if raw_temp_c >= prev => raw_temp_c,
            Some(prev) if prev - raw_temp_c >= deadband_c => raw_temp_c,
            Some(prev) => prev,
        };
        self.effective_temp_c = Some(eff);
        TempAction::Control(eff)
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn install_emergency_panic_hook() {
    static HOOK_ONCE: std::sync::Once = std::sync::Once::new();
    HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            emergency_restore_all();
            prev(info);
        }));
    });
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn emergency_restore_all() {
    #[cfg(target_os = "windows")]
    win_backend::emergency_restore();
    #[cfg(target_os = "linux")]
    linux_backend::emergency_restore();
}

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

    // Deduplicate identical temp_c points by keeping the highest PWM among ties so every
    // boundary (first, interior, last) behaves consistently and never under-cools.
    let mut unique_len = 0usize;
    for i in 0..sorted.len() {
        let pt = CurvePoint::new(sorted[i].temp_c, sorted[i].pwm_pct.min(100));
        if unique_len > 0 && sorted[unique_len - 1].temp_c == pt.temp_c {
            sorted[unique_len - 1].pwm_pct = sorted[unique_len - 1].pwm_pct.max(pt.pwm_pct);
        } else {
            sorted[unique_len] = pt;
            unique_len += 1;
        }
    }
    let curve = &sorted[..unique_len];
    if curve.len() == 1 {
        return curve[0].pwm_pct;
    }

    let last = curve[curve.len() - 1];
    if temp_c >= last.temp_c as f32 {
        return last.pwm_pct;
    }
    let first = curve[0];
    if temp_c <= first.temp_c as f32 {
        return first.pwm_pct;
    }

    for pair in curve.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let ta = a.temp_c as f32;
        let tb = b.temp_c as f32;
        if temp_c <= tb {
            let span = tb - ta;
            if span <= 0.0 {
                return a.pwm_pct.max(b.pwm_pct);
            }
            let pa = a.pwm_pct as f32;
            let pb = b.pwm_pct as f32;
            let t = (temp_c - ta) / span;
            return (pa + (pb - pa) * t).round().clamp(0.0, 100.0) as u8;
        }
    }

    last.pwm_pct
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
            if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
                return PathBuf::from(appdata).join("DeepRust").join("fans.toml");
            }
            PathBuf::from("fans.toml")
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                let p = PathBuf::from(xdg);
                if p.is_absolute() {
                    return p.join("deeprust").join("fans.toml");
                }
            }
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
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

    /// Atomically save fan config to `path` (temp file + `sync_all` + `rename`), creating parent
    /// directories if needed.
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
            .unwrap_or("fans.toml");
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{fname}.tmp-{}-{seq}", std::process::id()));
        let content = self.to_toml();

        let write_res = (|| -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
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

    /// Return a mutable reference to the channel with `index`, creating defaults up to `index`
    /// if absent. Indices at or above `MAX_CONFIG_CHANNELS` are clamped to `MAX_CONFIG_CHANNELS - 1`.
    pub fn ensure_channel(&mut self, index: usize) -> &mut FanChannelConfig {
        let clamped = index.min(MAX_CONFIG_CHANNELS - 1);
        if let Some(pos) = self.channels.iter().position(|c| c.index == clamped) {
            return &mut self.channels[pos];
        }
        let mut present = [false; MAX_CONFIG_CHANNELS];
        for c in &self.channels {
            if c.index < MAX_CONFIG_CHANNELS {
                present[c.index] = true;
            }
        }
        for (i, is_present) in present.iter().enumerate().take(clamped + 1) {
            if !is_present {
                self.channels.push(FanChannelConfig::default_for(i));
            }
        }
        let pos = self
            .channels
            .iter()
            .position(|c| c.index == clamped)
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
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        if let Some(h) = chars.next() {
                            hex.push(h);
                        }
                    }
                    if hex.len() == 4 {
                        if let Some(decoded) =
                            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                        {
                            out.push(decoded);
                            continue;
                        }
                    }
                    out.push_str("\\u");
                    out.push_str(&hex);
                }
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
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7F' => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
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
    ((pct.min(100) as f32) * 255.0 / 100.0)
        .round()
        .clamp(0.0, 255.0) as u8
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

/// Windows PawnIO installation/migration state used by the GUI to offer one-click setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PawnIoSetupState {
    NotApplicable,
    Ready,
    DllMissing,
    LegacyModulesFound { from: PathBuf, files: Vec<String> },
    ModulesMissing,
}

/// Inspect `%ProgramFiles%\PawnIO` and legacy v0.3.x module directories without loading from them.
pub fn detect_pawnio_setup() -> PawnIoSetupState {
    #[cfg(target_os = "windows")]
    {
        crate::win_util::detect_pawnio_setup()
    }
    #[cfg(not(target_os = "windows"))]
    {
        PawnIoSetupState::NotApplicable
    }
}

/// Explicitly copy allowlisted PawnIO modules (`AMDFamily17.bin`, `IntelMSR.bin`, `LpcIO.bin`)
/// from legacy v0.3.x folders into `%ProgramFiles%\PawnIO\modules`.
#[cfg(target_os = "windows")]
pub fn migrate_legacy_pawnio_modules() -> Result<usize, String> {
    crate::win_util::migrate_legacy_pawnio_modules()
}

struct DemoBackend {
    current_pwm: [f32; DEMO_CHANNEL_COUNT],
    saved_bios_pwm: [Option<u8>; DEMO_CHANNEL_COUNT],
    manual_active: bool,
    temp_guard: TempGuard,
}

impl DemoBackend {
    fn new() -> Self {
        Self {
            current_pwm: [39.0; DEMO_CHANNEL_COUNT],
            saved_bios_pwm: [None; DEMO_CHANNEL_COUNT],
            manual_active: false,
            temp_guard: TempGuard::default(),
        }
    }

    fn simulated_bios_pwm(cpu_temp_c: f32) -> u8 {
        let t = if is_valid_cpu_temp(cpu_temp_c) {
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

    fn update(
        &mut self,
        cfg: &FanControlConfig,
        cpu_temp_c: f32,
        dt_secs: f32,
    ) -> Vec<FanChannelState> {
        let bios_pwm = Self::simulated_bios_pwm(cpu_temp_c);
        let temp_action = if cfg.motherboard_control {
            self.restore_motherboard_control();
            TempAction::Control(cpu_temp_c)
        } else {
            self.manual_active = true;
            self.temp_guard.step(cpu_temp_c, TEMP_HYSTERESIS_C)
        };

        let mut states = Vec::with_capacity(DEMO_CHANNEL_COUNT);
        for i in 0..DEMO_CHANNEL_COUNT {
            let ch_cfg = cfg.channel_by_index(i);
            let name = ch_cfg
                .map(|c| c.name.clone())
                .unwrap_or_else(|| format!("Fan #{}", i + 1));

            let pwm_pct = if let Some(c) = ch_cfg.filter(|_| !cfg.motherboard_control) {
                if self.saved_bios_pwm[i].is_none() {
                    self.saved_bios_pwm[i] = Some(bios_pwm);
                }
                let next = match temp_action {
                    TempAction::Hold => self.current_pwm[i],
                    TempAction::Failsafe => FAILSAFE_PWM_PCT as f32,
                    TempAction::Control(eff_temp) => {
                        let target = evaluate_curve(&c.active_curve(), eff_temp);
                        apply_smoothness(
                            self.current_pwm[i],
                            target,
                            c.ramp_up,
                            c.ramp_down,
                            dt_secs,
                        )
                    }
                };
                self.current_pwm[i] = next;
                next.round().clamp(0.0, 100.0) as u8
            } else {
                if let Some(saved) = self.saved_bios_pwm[i].take() {
                    self.current_pwm[i] = saved as f32;
                } else {
                    self.current_pwm[i] = bios_pwm as f32;
                }
                bios_pwm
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
        self.temp_guard.reset();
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
// Windows backend: Nuvoton NCT677x/NCT679x/NCT668x & ITE IT86xx/IT87xx via PawnIO LpcIO.bin
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod win_backend {
    use super::{
        apply_smoothness, evaluate_curve, install_emergency_panic_hook, ite_fan16_rpm,
        ite_manual_pwm_ctrl, ite_pwm_ctrl_reg, ite_pwm_duty_reg, nuvoton_ctrl_bank,
        nuvoton_pwm_out_reg, nuvoton_rpm_raw, pct_to_raw, raw_to_pct, FanChannelState,
        FanControlConfig, FanControllerStatus, SuperIoKind, TempAction, TempGuard,
        FAILSAFE_PWM_PCT, ITE_REG_FAN, ITE_REG_FANX, MAX_ITE_FANS, NCT668X_REG_FAN_RPM_BASE,
        TEMP_HYSTERESIS_C,
    };
    use crate::logger::log_warn;
    use crate::win_util::{LpcIoAccess, LpcIoOpenError, SharedLpcIo, MAX_NUVOTON_FANS};
    use std::sync::{Arc, Mutex, Weak};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct IteSavedState {
        ctrl: u8,
        duty: u8,
    }

    struct EmergencyWinState {
        lpc: Weak<SharedLpcIo>,
        chip_kind: SuperIoKind,
        chip_id_full: u16,
        saved_modes: [Option<u8>; MAX_NUVOTON_FANS],
        saved_ite: [Option<IteSavedState>; MAX_ITE_FANS],
    }

    static EMERGENCY_WIN: Mutex<Option<EmergencyWinState>> = Mutex::new(None);

    fn sync_emergency(
        lpc: &Arc<SharedLpcIo>,
        saved_modes: &[Option<u8>; MAX_NUVOTON_FANS],
        saved_ite: &[Option<IteSavedState>; MAX_ITE_FANS],
    ) {
        if let Ok(mut slot) = EMERGENCY_WIN.try_lock() {
            if saved_modes.iter().any(Option::is_some) || saved_ite.iter().any(Option::is_some) {
                *slot = Some(EmergencyWinState {
                    lpc: Arc::downgrade(lpc),
                    chip_kind: lpc.chip_kind,
                    chip_id_full: lpc.chip_id_full,
                    saved_modes: *saved_modes,
                    saved_ite: *saved_ite,
                });
            } else {
                *slot = None;
            }
        }
    }

    pub(super) fn emergency_restore() {
        let Ok(mut slot) = EMERGENCY_WIN.try_lock() else {
            return;
        };
        let Some(mut state) = slot.take() else {
            return;
        };
        let Some(lpc) = state.lpc.upgrade() else {
            return;
        };
        let _ = lpc.try_with_locked(|io| match state.chip_kind {
            SuperIoKind::NuvotonNct677x => {
                for (i, slot) in state
                    .saved_modes
                    .iter_mut()
                    .enumerate()
                    .take(lpc.pwm_count.min(MAX_NUVOTON_FANS))
                {
                    if let Some(orig_mode) = *slot {
                        if let Some(bank) = nuvoton_ctrl_bank(i) {
                            if io.select_bank(bank) && io.write_reg(0x02, orig_mode) {
                                *slot = None;
                            }
                        }
                    }
                }
            }
            SuperIoKind::Ite => {
                for (i, slot) in state
                    .saved_ite
                    .iter_mut()
                    .enumerate()
                    .take(lpc.pwm_count.min(MAX_ITE_FANS))
                {
                    if let Some(saved) = *slot {
                        if let (Some(ctrl_reg), Some(duty_reg)) =
                            (ite_pwm_ctrl_reg(state.chip_id_full, i), ite_pwm_duty_reg(i))
                        {
                            let duty_ok = io.write_reg(duty_reg, saved.duty);
                            let ctrl_ok = io.write_reg(ctrl_reg, saved.ctrl);
                            if duty_ok && ctrl_ok {
                                *slot = None;
                            }
                        }
                    }
                }
            }
            SuperIoKind::NuvotonNct668x => {}
        });
    }

    pub struct PawnIoFanBackend {
        lpc: Arc<SharedLpcIo>,
        saved_modes: [Option<u8>; MAX_NUVOTON_FANS],
        saved_ite: [Option<IteSavedState>; MAX_ITE_FANS],
        current_pwm: [f32; MAX_NUVOTON_FANS],
        pwm_initialized: [bool; MAX_NUVOTON_FANS],
        last_good_rpm: [u32; MAX_NUVOTON_FANS],
        miss_count: [u8; MAX_NUVOTON_FANS],
        temp_guard: TempGuard,
    }

    impl PawnIoFanBackend {
        pub fn open() -> (Option<Self>, FanControllerStatus) {
            let lpc = match SharedLpcIo::open_shared() {
                Ok(s) => s,
                Err(LpcIoOpenError::ModuleNotFound) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "PawnIO LpcIO.bin module not found in %ProgramFiles%\\PawnIO"
                                .to_string(),
                        },
                    );
                }
                Err(LpcIoOpenError::ModuleReadFailed(p)) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: format!("Failed to read {}", p.display()),
                        },
                    );
                }
                Err(LpcIoOpenError::ModuleEmpty) => {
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
                Err(LpcIoOpenError::DllNotFound) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "PawnIOLib.dll not found in %ProgramFiles%\\PawnIO (install PawnIO driver)"
                                .to_string(),
                        },
                    );
                }
                Err(LpcIoOpenError::MissingExports) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "PawnIOLib.dll is missing expected exports".to_string(),
                        },
                    );
                }
                Err(LpcIoOpenError::AccessDenied) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: true,
                            note: "PawnIO requires Administrator privileges for fan control"
                                .to_string(),
                        },
                    );
                }
                Err(LpcIoOpenError::OpenFailed(hr)) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: true,
                            note: format!(
                                "PawnIO LpcIO open failed (hr=0x{:08X}); Administrator privileges may be required",
                                hr as u32
                            ),
                        },
                    );
                }
                Err(LpcIoOpenError::ModuleLoadFailed) => {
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
                Err(LpcIoOpenError::MutexUnavailable(needs_admin)) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin,
                            note: "Unable to create/open Global\\Access_ISABUS.HTP.Method mutex"
                                .to_string(),
                        },
                    );
                }
                Err(LpcIoOpenError::NoSupportedChip) => {
                    return (
                        None,
                        FanControllerStatus {
                            backend_name: "pawnio-lpcio",
                            available: false,
                            needs_admin: false,
                            note: "No supported Nuvoton (NCT677x/NCT679x/NCT668x) or ITE (IT86xx/IT87xx) Super I/O chip detected"
                                .to_string(),
                        },
                    );
                }
            };

            let status = match lpc.chip_kind {
                SuperIoKind::NuvotonNct677x => FanControllerStatus {
                    backend_name: "pawnio-lpcio",
                    available: lpc.pwm_count > 0,
                    needs_admin: false,
                    note: format!(
                        "Nuvoton {} (0x{:04X}, {} fan / {} PWM channels, HWM 0x{:04X})",
                        lpc.chip_name, lpc.chip_id_full, lpc.fan_count, lpc.pwm_count, lpc.hwm_base
                    ),
                },
                SuperIoKind::NuvotonNct668x => FanControllerStatus {
                    backend_name: "pawnio-lpcio",
                    available: false,
                    needs_admin: false,
                    note: format!(
                        "Nuvoton {} (0x{:04X}, {} fan RPM channels, EC 0x{:04X}; read-only RPM — PWM control disabled for board safety)",
                        lpc.chip_name, lpc.chip_id_full, lpc.fan_count, lpc.hwm_base
                    ),
                },
                SuperIoKind::Ite => FanControllerStatus {
                    backend_name: "pawnio-lpcio",
                    available: lpc.pwm_count > 0,
                    needs_admin: false,
                    note: format!(
                        "ITE {} (0x{:04X}, {} fan / {} PWM channels, EC 0x{:04X})",
                        lpc.chip_name, lpc.chip_id_full, lpc.fan_count, lpc.pwm_count, lpc.hwm_base
                    ),
                },
            };
            let backend = Self {
                lpc,
                saved_modes: [None; MAX_NUVOTON_FANS],
                saved_ite: [None; MAX_ITE_FANS],
                current_pwm: [0.0; MAX_NUVOTON_FANS],
                pwm_initialized: [false; MAX_NUVOTON_FANS],
                last_good_rpm: [0; MAX_NUVOTON_FANS],
                miss_count: [0; MAX_NUVOTON_FANS],
                temp_guard: TempGuard::default(),
            };
            (Some(backend), status)
        }

        fn restore_channel_locked(
            saved_modes: &mut [Option<u8>; MAX_NUVOTON_FANS],
            io: &LpcIoAccess<'_>,
            i: usize,
        ) -> bool {
            let Some(orig_mode) = saved_modes[i] else {
                return true;
            };
            let Some(bank) = nuvoton_ctrl_bank(i) else {
                log_warn(&format!(
                    "fan_control: channel index {i} exceeds Nuvoton FAN_CTRL_BANKS"
                ));
                return false;
            };
            let ok = io.select_bank(bank) && io.write_reg(0x02, orig_mode);
            if ok {
                saved_modes[i] = None;
            } else {
                log_warn(&format!(
                    "fan_control: failed to restore Nuvoton fan{} (bank 0x{bank:02X}, mode 0x{orig_mode:02X})",
                    i + 1
                ));
            }
            ok
        }

        fn restore_ite_channel_locked(
            chip_id_full: u16,
            saved_ite: &mut [Option<IteSavedState>; MAX_ITE_FANS],
            io: &LpcIoAccess<'_>,
            i: usize,
        ) -> bool {
            let Some(saved) = saved_ite[i] else {
                return true;
            };
            let (Some(ctrl_reg), Some(duty_reg)) =
                (ite_pwm_ctrl_reg(chip_id_full, i), ite_pwm_duty_reg(i))
            else {
                log_warn(&format!(
                    "fan_control: channel index {i} exceeds ITE PWM register table"
                ));
                return false;
            };
            let duty_ok = io.write_reg(duty_reg, saved.duty);
            let ctrl_ok = io.write_reg(ctrl_reg, saved.ctrl);
            if duty_ok && ctrl_ok {
                saved_ite[i] = None;
                true
            } else {
                log_warn(&format!(
                    "fan_control: failed to restore ITE fan{} (ctrl 0x{ctrl_reg:02X}=0x{:02X}, duty 0x{duty_reg:02X}=0x{:02X})",
                    i + 1,
                    saved.ctrl,
                    saved.duty
                ));
                false
            }
        }

        fn restore_with_timeout(&mut self, total_ms: u32, step_ms: u32) {
            let has_saved = self.saved_modes.iter().any(Option::is_some)
                || self.saved_ite.iter().any(Option::is_some);
            if self.lpc.hwm_base < 0x100 || !has_saved {
                return;
            }
            let chip_kind = self.lpc.chip_kind;
            let chip_id_full = self.lpc.chip_id_full;
            let pwm_count = self.lpc.pwm_count;
            let saved_modes = &mut self.saved_modes;
            let saved_ite = &mut self.saved_ite;
            let locked = self
                .lpc
                .with_locked(total_ms, step_ms, |io| match chip_kind {
                    SuperIoKind::NuvotonNct677x => {
                        for i in 0..pwm_count.min(MAX_NUVOTON_FANS) {
                            Self::restore_channel_locked(saved_modes, io, i);
                        }
                    }
                    SuperIoKind::Ite => {
                        for i in 0..pwm_count.min(MAX_ITE_FANS) {
                            Self::restore_ite_channel_locked(chip_id_full, saved_ite, io, i);
                        }
                    }
                    SuperIoKind::NuvotonNct668x => {}
                });
            if locked.is_none() {
                log_warn(&format!(
                    "fan_control: timed out acquiring ISA mutex after {total_ms}ms during restore"
                ));
            }
            self.temp_guard.reset();
            sync_emergency(&self.lpc, &self.saved_modes, &self.saved_ite);
        }

        pub fn restore_motherboard_control(&mut self) {
            self.restore_with_timeout(250, 50);
        }

        pub fn update(
            &mut self,
            cfg: &FanControlConfig,
            cpu_temp_c: f32,
            dt_secs: f32,
        ) -> Vec<FanChannelState> {
            match self.lpc.chip_kind {
                SuperIoKind::NuvotonNct677x => self.update_nuvoton(cfg, cpu_temp_c, dt_secs),
                SuperIoKind::NuvotonNct668x => self.update_nct668x_readonly(cfg),
                SuperIoKind::Ite => self.update_ite(cfg, cpu_temp_c, dt_secs),
            }
        }

        fn update_nct668x_readonly(&mut self, cfg: &FanControlConfig) -> Vec<FanChannelState> {
            let fan_count = self.lpc.fan_count.min(MAX_NUVOTON_FANS);
            let mut out = Vec::with_capacity(fan_count);
            if self.lpc.hwm_base < 0x100 || fan_count == 0 {
                return out;
            }
            let last_good_rpm = &mut self.last_good_rpm;
            let miss_count = &mut self.miss_count;
            let updated = self.lpc.with_locked(80, 0, |io| {
                // Read sequentially from 0x140 upward to avoid NCT6687D's isolated-read zero quirk.
                let mut raw_bytes = [None; MAX_NUVOTON_FANS * 2];
                for (idx, b) in raw_bytes.iter_mut().enumerate().take(fan_count * 2) {
                    *b = io.read_ec_byte(NCT668X_REG_FAN_RPM_BASE + idx as u16);
                }
                for i in 0..fan_count {
                    let rpm = match (raw_bytes[i * 2], raw_bytes[i * 2 + 1]) {
                        (Some(0xFF), Some(0xFF)) | (None, _) | (_, None) => {
                            miss_count[i] = miss_count[i].saturating_add(1);
                            if miss_count[i] <= 2 {
                                last_good_rpm[i]
                            } else {
                                0
                            }
                        }
                        (Some(h), Some(l)) => {
                            let val = nuvoton_rpm_raw(h, l);
                            last_good_rpm[i] = val;
                            miss_count[i] = 0;
                            val
                        }
                    };
                    let name = cfg
                        .channel_by_index(i)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Fan #{}", i + 1));
                    out.push(FanChannelState {
                        index: i,
                        name,
                        rpm,
                        pwm_pct: 0,
                        controllable: false,
                    });
                }
            });
            if updated.is_none() {
                for (i, &rpm) in self.last_good_rpm.iter().enumerate().take(fan_count) {
                    let name = cfg
                        .channel_by_index(i)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Fan #{}", i + 1));
                    out.push(FanChannelState {
                        index: i,
                        name,
                        rpm,
                        pwm_pct: 0,
                        controllable: false,
                    });
                }
            }
            out
        }

        fn update_ite(
            &mut self,
            cfg: &FanControlConfig,
            cpu_temp_c: f32,
            dt_secs: f32,
        ) -> Vec<FanChannelState> {
            let fan_count = self.lpc.fan_count.min(MAX_ITE_FANS);
            let pwm_count = self.lpc.pwm_count.min(MAX_ITE_FANS);
            let chip_id_full = self.lpc.chip_id_full;
            let mut out = Vec::with_capacity(fan_count);
            if self.lpc.hwm_base < 0x100 || fan_count == 0 {
                return out;
            }

            let temp_action = if cfg.motherboard_control {
                self.temp_guard.reset();
                TempAction::Control(cpu_temp_c)
            } else {
                self.temp_guard.step(cpu_temp_c, TEMP_HYSTERESIS_C)
            };

            let saved_ite = &mut self.saved_ite;
            let current_pwm = &mut self.current_pwm;
            let pwm_initialized = &mut self.pwm_initialized;
            let last_good_rpm = &mut self.last_good_rpm;
            let miss_count = &mut self.miss_count;
            let mut took_over_any = false;

            let updated = self.lpc.with_locked(80, 0, |io| {
                let mut rpms = [0u32; MAX_ITE_FANS];
                for (i, slot) in rpms.iter_mut().enumerate().take(fan_count) {
                    let lo = io.read_reg(ITE_REG_FAN[i]);
                    let hi = io.read_reg(ITE_REG_FANX[i]);
                    *slot = match (lo, hi) {
                        (None, _) | (_, None) => {
                            miss_count[i] = miss_count[i].saturating_add(1);
                            if miss_count[i] <= 2 {
                                last_good_rpm[i]
                            } else {
                                0
                            }
                        }
                        (Some(l), Some(h)) => {
                            let val = ite_fan16_rpm(l, h);
                            last_good_rpm[i] = val;
                            miss_count[i] = 0;
                            val
                        }
                    };
                }

                for (i, &rpm) in rpms.iter().enumerate().take(fan_count) {
                    let ch_cfg = cfg.channel_by_index(i);
                    let name = ch_cfg
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Fan #{}", i + 1));

                    let (Some(ctrl_reg), Some(duty_reg)) = (
                        ite_pwm_ctrl_reg(chip_id_full, i).filter(|_| i < pwm_count),
                        ite_pwm_duty_reg(i).filter(|_| i < pwm_count),
                    ) else {
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: 0,
                            controllable: false,
                        });
                        continue;
                    };

                    let cur_raw = io.read_reg(duty_reg);
                    let cur_pct = cur_raw
                        .map(raw_to_pct)
                        .unwrap_or_else(|| current_pwm[i].round().clamp(0.0, 100.0) as u8);

                    let Some(c) = ch_cfg.filter(|_| !cfg.motherboard_control) else {
                        if saved_ite[i].is_some() {
                            Self::restore_ite_channel_locked(chip_id_full, saved_ite, io, i);
                        }
                        if let Some(raw) = cur_raw {
                            current_pwm[i] = raw_to_pct(raw) as f32;
                            pwm_initialized[i] = true;
                        }
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: true,
                        });
                        continue;
                    };

                    if !pwm_initialized[i] {
                        current_pwm[i] = cur_pct as f32;
                        pwm_initialized[i] = true;
                    }
                    let next_pwm = match temp_action {
                        TempAction::Hold => {
                            out.push(FanChannelState {
                                index: i,
                                name,
                                rpm,
                                pwm_pct: current_pwm[i].round().clamp(0.0, 100.0) as u8,
                                controllable: true,
                            });
                            continue;
                        }
                        TempAction::Failsafe => FAILSAFE_PWM_PCT as f32,
                        TempAction::Control(eff_temp) => {
                            let target_pwm = evaluate_curve(&c.active_curve(), eff_temp);
                            apply_smoothness(
                                current_pwm[i],
                                target_pwm,
                                c.ramp_up,
                                c.ramp_down,
                                dt_secs,
                            )
                        }
                    };

                    let Some(cur_ctrl) = io.read_reg(ctrl_reg).filter(|&m| m != 0xFF) else {
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: false,
                        });
                        continue;
                    };
                    let Some(cur_duty) = cur_raw else {
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: false,
                        });
                        continue;
                    };

                    let out_pct = next_pwm.round().clamp(0.0, 100.0) as u8;
                    let out_raw = pct_to_raw(out_pct);
                    let manual_ctrl = ite_manual_pwm_ctrl(chip_id_full, cur_ctrl);

                    // Write target duty before switching SmartGuardian off to prevent a 0% glitch.
                    let wrote_duty = io.write_reg(duty_reg, out_raw);
                    let mut ctrl_ok = true;
                    if wrote_duty {
                        let newly_saved = saved_ite[i].is_none();
                        if newly_saved {
                            saved_ite[i] = Some(IteSavedState {
                                ctrl: cur_ctrl,
                                duty: cur_duty,
                            });
                            took_over_any = true;
                        }
                        if cur_ctrl != manual_ctrl {
                            ctrl_ok = io.write_reg(ctrl_reg, manual_ctrl);
                            if !ctrl_ok && newly_saved && io.write_reg(duty_reg, cur_duty) {
                                saved_ite[i] = None;
                            }
                        }
                    }

                    if wrote_duty && ctrl_ok {
                        current_pwm[i] = next_pwm;
                    }

                    out.push(FanChannelState {
                        index: i,
                        name,
                        rpm,
                        pwm_pct: if wrote_duty && ctrl_ok {
                            out_pct
                        } else {
                            cur_pct
                        },
                        controllable: wrote_duty && ctrl_ok,
                    });
                }
            });

            if took_over_any {
                install_emergency_panic_hook();
            }
            sync_emergency(&self.lpc, &self.saved_modes, &self.saved_ite);

            if updated.is_none() {
                for i in 0..fan_count {
                    let name = cfg
                        .channel_by_index(i)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Fan #{}", i + 1));
                    out.push(FanChannelState {
                        index: i,
                        name,
                        rpm: self.last_good_rpm[i],
                        pwm_pct: self.current_pwm[i].round().clamp(0.0, 100.0) as u8,
                        controllable: i < pwm_count,
                    });
                }
            }

            out
        }

        fn update_nuvoton(
            &mut self,
            cfg: &FanControlConfig,
            cpu_temp_c: f32,
            dt_secs: f32,
        ) -> Vec<FanChannelState> {
            let fan_count = self.lpc.fan_count.min(MAX_NUVOTON_FANS);
            let pwm_count = self.lpc.pwm_count.min(MAX_NUVOTON_FANS);
            let mut out = Vec::with_capacity(fan_count);
            if self.lpc.hwm_base < 0x100 || fan_count == 0 {
                return out;
            }

            let temp_action = if cfg.motherboard_control {
                self.temp_guard.reset();
                TempAction::Control(cpu_temp_c)
            } else {
                self.temp_guard.step(cpu_temp_c, TEMP_HYSTERESIS_C)
            };

            let saved_modes = &mut self.saved_modes;
            let current_pwm = &mut self.current_pwm;
            let pwm_initialized = &mut self.pwm_initialized;
            let last_good_rpm = &mut self.last_good_rpm;
            let miss_count = &mut self.miss_count;
            let mut took_over_any = false;

            let updated = self.lpc.with_locked(80, 0, |io| {
                // Read live RPMs from bank 4.
                let mut rpms = [0u32; MAX_NUVOTON_FANS];
                if io.select_bank(4) {
                    for (i, slot) in rpms.iter_mut().enumerate().take(fan_count) {
                        let reg_hi = 0xC0 + (i as u8) * 2;
                        let reg_lo = reg_hi + 1;
                        let hi = io.read_reg(reg_hi);
                        let lo = io.read_reg(reg_lo);
                        *slot = match (hi, lo) {
                            (Some(0xFF), Some(0xFF)) | (None, _) | (_, None) => {
                                miss_count[i] = miss_count[i].saturating_add(1);
                                if miss_count[i] <= 2 {
                                    last_good_rpm[i]
                                } else {
                                    0
                                }
                            }
                            (Some(h), Some(l)) => {
                                let raw = nuvoton_rpm_raw(h, l);
                                last_good_rpm[i] = raw;
                                miss_count[i] = 0;
                                raw
                            }
                        };
                    }
                }

                // Read live PWM output duty from bank 0 (`FAN_PWM_OUT_REG`).
                let mut cur_raws = [None; MAX_NUVOTON_FANS];
                if io.select_bank(0) {
                    for (i, slot) in cur_raws.iter_mut().enumerate().take(pwm_count) {
                        if let Some(reg) = nuvoton_pwm_out_reg(i) {
                            *slot = io.read_reg(reg);
                        }
                    }
                }

                // Apply manual duty (or restore BIOS mode) on `FAN_CTRL_BANKS[i]`.
                for (i, &rpm) in rpms.iter().enumerate().take(fan_count) {
                    let ch_cfg = cfg.channel_by_index(i);
                    let name = ch_cfg
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Fan #{}", i + 1));

                    let cur_raw = cur_raws[i];
                    let cur_pct = cur_raw
                        .map(raw_to_pct)
                        .unwrap_or_else(|| current_pwm[i].round().clamp(0.0, 100.0) as u8);

                    let Some(bank) = nuvoton_ctrl_bank(i).filter(|_| i < pwm_count) else {
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: false,
                        });
                        continue;
                    };

                    if !io.select_bank(bank) {
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: false,
                        });
                        continue;
                    }

                    let Some(c) = ch_cfg.filter(|_| !cfg.motherboard_control) else {
                        if saved_modes[i].is_some() {
                            Self::restore_channel_locked(saved_modes, io, i);
                        }
                        if let Some(raw) = cur_raw {
                            current_pwm[i] = raw_to_pct(raw) as f32;
                            pwm_initialized[i] = true;
                        }
                        out.push(FanChannelState {
                            index: i,
                            name,
                            rpm,
                            pwm_pct: cur_pct,
                            controllable: true,
                        });
                        continue;
                    };

                    if !pwm_initialized[i] {
                        current_pwm[i] = cur_pct as f32;
                        pwm_initialized[i] = true;
                    }
                    let next_pwm = match temp_action {
                        TempAction::Hold => {
                            out.push(FanChannelState {
                                index: i,
                                name,
                                rpm,
                                pwm_pct: current_pwm[i].round().clamp(0.0, 100.0) as u8,
                                controllable: true,
                            });
                            continue;
                        }
                        TempAction::Failsafe => FAILSAFE_PWM_PCT as f32,
                        TempAction::Control(eff_temp) => {
                            let target_pwm = evaluate_curve(&c.active_curve(), eff_temp);
                            apply_smoothness(
                                current_pwm[i],
                                target_pwm,
                                c.ramp_up,
                                c.ramp_down,
                                dt_secs,
                            )
                        }
                    };

                    let mode_opt = io.read_reg(0x02);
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

                    let out_pct = next_pwm.round().clamp(0.0, 100.0) as u8;
                    let out_raw = pct_to_raw(out_pct);

                    // Write target duty before switching SmartFan off to prevent a 0% glitch.
                    let wrote_duty = io.write_reg(0x09, out_raw);
                    let mut mode_ok = true;
                    if wrote_duty {
                        if saved_modes[i].is_none() {
                            saved_modes[i] = Some(cur_mode);
                            took_over_any = true;
                        }
                        if (cur_mode & 0xF0) != 0 {
                            mode_ok = io.write_reg(0x02, cur_mode & 0x0F);
                        }
                    }

                    if wrote_duty && mode_ok {
                        current_pwm[i] = next_pwm;
                    }

                    out.push(FanChannelState {
                        index: i,
                        name,
                        rpm,
                        pwm_pct: if wrote_duty && mode_ok {
                            out_pct
                        } else {
                            cur_pct
                        },
                        controllable: wrote_duty && mode_ok,
                    });
                }
            });

            if took_over_any {
                install_emergency_panic_hook();
            }
            sync_emergency(&self.lpc, &self.saved_modes, &self.saved_ite);

            if updated.is_none() {
                for i in 0..fan_count {
                    let name = cfg
                        .channel_by_index(i)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Fan #{}", i + 1));
                    out.push(FanChannelState {
                        index: i,
                        name,
                        rpm: self.last_good_rpm[i],
                        pwm_pct: self.current_pwm[i].round().clamp(0.0, 100.0) as u8,
                        controllable: i < pwm_count,
                    });
                }
            }

            out
        }
    }

    impl Drop for PawnIoFanBackend {
        fn drop(&mut self) {
            self.restore_with_timeout(2000, 100);
        }
    }
}

// ---------------------------------------------------------------------------
// Linux backend: /sys/class/hwmon/hwmon*/pwm<N>
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_gpu_hwmon_chip(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "amdgpu" | "radeon" | "nouveau" | "i915" | "xe"
    )
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn discover_pwm_indices(dir: &Path) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut indices = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(s) = fname.to_str() else {
            continue;
        };
        let Some(num_s) = s.strip_prefix("pwm") else {
            continue;
        };
        if num_s.is_empty() || !num_s.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(n) = num_s.parse::<u32>() {
            if n > 0 {
                indices.push(n);
            }
        }
    }
    indices.sort_unstable();
    indices.dedup();
    indices
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn hwmon_stable_id(chip: &str, device_link: Option<&Path>, pwm_n: u32) -> String {
    let dev_key = device_link
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty());
    match dev_key {
        Some(dev) => format!("{chip}@{dev}/pwm{pwm_n}"),
        None => format!("{chip}/pwm{pwm_n}"),
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn restore_hwmon_enable(path: &Path, orig: &str) -> bool {
    let trimmed = orig.trim();
    if !trimmed.is_empty() && fs::write(path, trimmed).is_ok() {
        return true;
    }
    let fallback = if trimmed == "5" { "5" } else { "2" };
    fs::write(path, fallback).is_ok()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_SUPERIO_MODULES: &[&str] = &[
    "nct6775",
    "nct6683",
    "nct6687",
    "it87",
    "f71882fg",
    "w83627ehf",
    "asus_ec_sensors",
    "asus_wmi_sensors",
];

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_known_fan_hwmon_chip(name: &str) -> bool {
    let norm = name.trim().to_ascii_lowercase().replace('-', "_");
    if norm.is_empty() {
        return false;
    }
    norm.starts_with("nct67")
        || norm.starts_with("nct668")
        || norm.starts_with("it8")
        || norm.starts_with("f718")
        || norm.starts_with("w836")
        || norm.starts_with("farbwerk")
        || matches!(
            norm.as_str(),
            "asus_ec_sensors"
                | "asus_wmi_ec_sensors"
                | "asus_wmi_sensors"
                | "corsaircpro"
                | "corsair_cpro"
                | "nzxt_smart2"
                | "nzxtsmart2"
                | "nzxt_kraken2"
                | "nzxtkraken2"
                | "nzxt_kraken3"
                | "nzxtkraken3"
                | "aquacomputer_d5next"
                | "d5next"
                | "quadro"
                | "octo"
                | "highflownext"
                | "aquaero"
                | "gigabyte_waterforce"
        )
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_hwmon_fan_label(dir: &Path, chip: &str, fan_n: u32) -> String {
    let label_path = dir.join(format!("fan{fan_n}_label"));
    if let Ok(raw) = fs::read_to_string(&label_path) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format!("{chip}/fan{fan_n}")
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_no_pwm_hint(
    gpu_pwm_seen: bool,
    seen_chips: &[String],
    loaded_modules: &[&str],
) -> String {
    let known_seen: Vec<&str> = seen_chips
        .iter()
        .map(String::as_str)
        .filter(|name| is_known_fan_hwmon_chip(name))
        .collect();
    if !loaded_modules.is_empty() {
        return format!(
            "Super I/O / board hwmon loaded ({}), but no PWM headers exposed. Check BIOS fan control settings or board support.",
            loaded_modules.join(", ")
        );
    }
    let driver_list = "nct6775, nct6683/nct6687, it87, f71882fg, w83627ehf, asus_ec_sensors, asus_wmi_sensors, corsaircpro, nzxt_smart2, nzxt_kraken2/3, aquacomputer_d5next, gigabyte_waterforce";
    if !known_seen.is_empty() {
        return format!(
            "Detected hwmon ({}) with no writable PWM headers. Check BIOS settings or supported drivers ({driver_list}).",
            known_seen.join(", ")
        );
    }
    if gpu_pwm_seen {
        format!(
            "No motherboard PWM hwmon found (GPU fans are skipped). Run: sudo sensors-detect; load a supported driver ({driver_list}); restart."
        )
    } else {
        format!(
            "No motherboard PWM hwmon found. Run: sudo sensors-detect; load a supported driver ({driver_list}); restart."
        )
    }
}

#[cfg(target_os = "linux")]
mod linux_backend {
    use super::{
        apply_smoothness, discover_pwm_indices, evaluate_curve, hwmon_stable_id,
        install_emergency_panic_hook, is_gpu_hwmon_chip, linux_no_pwm_hint, pct_to_raw, raw_to_pct,
        resolve_hwmon_fan_label, restore_hwmon_enable, FanChannelState, FanControlConfig,
        FanControllerStatus, TempAction, TempGuard, FAILSAFE_PWM_PCT, LINUX_SUPERIO_MODULES,
        TEMP_HYSTERESIS_C,
    };
    use crate::logger::log_warn;
    use std::fs::{self, OpenOptions};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static EMERGENCY_LINUX: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

    fn register_emergency_linux(path: &Path, orig: &str) {
        if let Ok(mut list) = EMERGENCY_LINUX.try_lock() {
            if let Some(entry) = list.iter_mut().find(|(p, _)| p == path) {
                entry.1 = orig.to_string();
            } else {
                list.push((path.to_path_buf(), orig.to_string()));
            }
        }
    }

    fn unregister_emergency_linux(path: &Path) {
        if let Ok(mut list) = EMERGENCY_LINUX.try_lock() {
            list.retain(|(p, _)| p != path);
        }
    }

    pub(super) fn emergency_restore() {
        let Ok(mut list) = EMERGENCY_LINUX.try_lock() else {
            return;
        };
        let entries = std::mem::take(&mut *list);
        for (path, orig) in entries {
            let _ = restore_hwmon_enable(&path, &orig);
        }
    }

    struct HwmonFanChannel {
        index: usize,
        stable_id: String,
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

        fn restore(&mut self) -> bool {
            let Some(orig) = self.saved_enable.clone() else {
                return true;
            };
            if restore_hwmon_enable(&self.enable_path, &orig) {
                self.saved_enable = None;
                unregister_emergency_linux(&self.enable_path);
                true
            } else {
                log_warn(&format!(
                    "fan_control: failed to restore {} ({}, orig={orig:?})",
                    self.stable_id,
                    self.enable_path.display()
                ));
                false
            }
        }
    }

    pub struct HwmonFanBackend {
        channels: Vec<HwmonFanChannel>,
        temp_guard: TempGuard,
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
            let mut seen_chips: Vec<String> = Vec::new();
            let mut gpu_pwm_seen = false;

            for (_, dir_name, dir) in hwmon_dirs {
                let chip = fs::read_to_string(dir.join("name"))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(dir_name);
                seen_chips.push(chip.clone());

                // Never let CPU temperature throttle discrete/integrated GPU fans.
                if is_gpu_hwmon_chip(&chip) {
                    if !discover_pwm_indices(&dir).is_empty() {
                        gpu_pwm_seen = true;
                    }
                    continue;
                }

                let resolved_device = fs::canonicalize(dir.join("device")).ok();
                for n in discover_pwm_indices(&dir) {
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
                    let stable_id = hwmon_stable_id(&chip, resolved_device.as_deref(), n);
                    let label = resolve_hwmon_fan_label(&dir, &chip, n);
                    channels.push(HwmonFanChannel {
                        index,
                        stable_id,
                        label,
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
                log_warn(&format!(
                    "fan_control: no motherboard hwmon PWM interface (hwmon chips: {}; gpu_pwm={})",
                    if seen_chips.is_empty() {
                        "none".to_string()
                    } else {
                        seen_chips.join(", ")
                    },
                    gpu_pwm_seen
                ));
                let loaded_modules: Vec<&str> = LINUX_SUPERIO_MODULES
                    .iter()
                    .copied()
                    .filter(|m| Path::new("/sys/module").join(m).exists())
                    .collect();
                let note = linux_no_pwm_hint(gpu_pwm_seen, &seen_chips, &loaded_modules);
                return (
                    None,
                    FanControllerStatus {
                        backend_name: "hwmon",
                        available: false,
                        needs_admin: false,
                        note,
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
                    needs_admin: false,
                    note: "hwmon PWM found but not writable: install/update udev rules (packaging/70-deeprust.rules) and reload"
                        .to_string(),
                }
            };

            (
                Some(Self {
                    channels,
                    temp_guard: TempGuard::default(),
                }),
                status,
            )
        }

        pub fn restore_motherboard_control(&mut self) {
            self.temp_guard.reset();
            for ch in &mut self.channels {
                let _ = ch.restore();
            }
        }

        pub fn update(
            &mut self,
            cfg: &FanControlConfig,
            cpu_temp_c: f32,
            dt_secs: f32,
        ) -> Vec<FanChannelState> {
            let mut out = Vec::with_capacity(self.channels.len());
            let temp_action = if cfg.motherboard_control {
                self.temp_guard.reset();
                TempAction::Control(cpu_temp_c)
            } else {
                self.temp_guard.step(cpu_temp_c, TEMP_HYSTERESIS_C)
            };

            for ch in &mut self.channels {
                let ch_cfg = cfg.channel_by_index(ch.index);
                let name = ch_cfg
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| ch.label.clone());
                let rpm = ch.read_rpm();
                let cur_pct = ch
                    .read_pwm_pct()
                    .unwrap_or_else(|| ch.current_pwm.round().clamp(0.0, 100.0) as u8);

                let Some(c) = ch_cfg.filter(|_| !cfg.motherboard_control && ch.writable) else {
                    if ch.saved_enable.is_some() {
                        let _ = ch.restore();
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
                };

                if !ch.pwm_initialized {
                    ch.current_pwm = cur_pct as f32;
                    ch.pwm_initialized = true;
                }
                let next_pwm = match temp_action {
                    TempAction::Hold => {
                        out.push(FanChannelState {
                            index: ch.index,
                            name,
                            rpm,
                            pwm_pct: ch.current_pwm.round().clamp(0.0, 100.0) as u8,
                            controllable: true,
                        });
                        continue;
                    }
                    TempAction::Failsafe => FAILSAFE_PWM_PCT as f32,
                    TempAction::Control(eff_temp) => {
                        let target_pwm = evaluate_curve(&c.active_curve(), eff_temp);
                        apply_smoothness(
                            ch.current_pwm,
                            target_pwm,
                            c.ramp_up,
                            c.ramp_down,
                            dt_secs,
                        )
                    }
                };
                let out_pct = next_pwm.round().clamp(0.0, 100.0) as u8;
                let out_raw = pct_to_raw(out_pct);

                let pending_orig = if ch.saved_enable.is_none() {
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
                    Some(orig.trim().to_string())
                } else {
                    None
                };

                let wrote = fs::write(&ch.pwm_path, out_raw.to_string()).is_ok();
                if wrote {
                    if let Some(orig) = pending_orig {
                        ch.saved_enable = Some(orig.clone());
                        register_emergency_linux(&ch.enable_path, &orig);
                        install_emergency_panic_hook();
                    }
                    ch.current_pwm = next_pwm;
                } else if let Some(orig) = pending_orig {
                    // Roll back enable mode immediately if initial PWM write failed.
                    if !restore_hwmon_enable(&ch.enable_path, &orig) {
                        log_warn(&format!(
                            "fan_control: rollback failed for {} after PWM write error (orig={orig:?})",
                            ch.stable_id
                        ));
                        ch.saved_enable = Some(orig.clone());
                        register_emergency_linux(&ch.enable_path, &orig);
                        install_emergency_panic_hook();
                    }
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

    #[test]
    fn nuvoton_bank_and_pwm_tables_match_nct679x_layout() {
        assert_eq!(FAN_CTRL_BANKS, [0x01, 0x02, 0x03, 0x08, 0x09, 0x0A, 0x0B]);
        assert_eq!(FAN_PWM_OUT_REG, [0x01, 0x03, 0x11, 0x13, 0x15, 0x17, 0x29]);
        for i in 0..7 {
            assert_eq!(nuvoton_ctrl_bank(i), Some(FAN_CTRL_BANKS[i]));
            assert_eq!(nuvoton_pwm_out_reg(i), Some(FAN_PWM_OUT_REG[i]));
        }
        assert_eq!(nuvoton_ctrl_bank(7), None);
        assert_eq!(nuvoton_pwm_out_reg(7), None);
    }

    #[test]
    fn invalid_cpu_temp_debounces_then_failsafes_high() {
        let mut ctrl = FanController::new(true);
        let mut cfg = FanControlConfig {
            motherboard_control: false,
            ..FanControlConfig::default()
        };
        cfg.channels[0].preset = FanPreset::Silent;
        cfg.channels[0].ramp_up = 4;
        cfg.channels[0].ramp_down = 4;

        // Valid 50°C Silent => 30%.
        let ok = ctrl.update(&cfg, 50.0, &[], 1.0);
        assert_eq!(ok[0].pwm_pct, 30);

        // Two invalid reads hold previous PWM (do NOT drop to idle minimum).
        assert_eq!(ctrl.update(&cfg, 0.0, &[], 1.0)[0].pwm_pct, 30);
        assert_eq!(ctrl.update(&cfg, f32::NAN, &[], 1.0)[0].pwm_pct, 30);

        // Third consecutive invalid read drives safe high duty (90%).
        assert_eq!(
            ctrl.update(&cfg, -5.0, &[], 1.0)[0].pwm_pct,
            FAILSAFE_PWM_PCT
        );

        // Valid reading resumes curve control.
        assert_eq!(ctrl.update(&cfg, 50.0, &[], 1.0)[0].pwm_pct, 30);
    }

    #[test]
    fn temp_hysteresis_responds_instantly_up_and_deadbands_down() {
        let mut guard = TempGuard::default();
        assert_eq!(guard.step(60.0, 2.0), TempAction::Control(60.0));
        assert_eq!(guard.step(64.0, 2.0), TempAction::Control(64.0));
        assert_eq!(guard.step(62.5, 2.0), TempAction::Control(64.0));
        assert_eq!(guard.step(62.0, 2.0), TempAction::Control(62.0));
    }

    #[test]
    fn evaluate_curve_duplicate_temps_consistent_max_pwm() {
        let dup_first = [
            CurvePoint::new(30, 20),
            CurvePoint::new(30, 60),
            CurvePoint::new(80, 90),
        ];
        assert_eq!(evaluate_curve(&dup_first, 30.0), 60);
        assert_eq!(evaluate_curve(&dup_first, 10.0), 60);

        let dup_mid = [
            CurvePoint::new(20, 10),
            CurvePoint::new(50, 30),
            CurvePoint::new(50, 70),
            CurvePoint::new(80, 90),
        ];
        assert_eq!(evaluate_curve(&dup_mid, 50.0), 70);

        let dup_last = [
            CurvePoint::new(20, 10),
            CurvePoint::new(50, 30),
            CurvePoint::new(50, 70),
        ];
        assert_eq!(evaluate_curve(&dup_last, 50.0), 70);
    }

    #[test]
    fn toml_escape_unquote_handles_newlines_hashes_and_backslashes() {
        let mut cfg = FanControlConfig::default();
        cfg.channels[0].name = "Fan #1\nLine2\r\t\"Quoted\" \\ End".to_string();
        let toml = cfg.to_toml();
        assert!(toml.contains(r#""Fan #1\nLine2\r\t\"Quoted\" \\ End""#));
        let parsed = FanControlConfig::parse_toml(&toml);
        assert_eq!(parsed.channels[0].name, cfg.channels[0].name);
        assert_eq!(
            strip_toml_comment(r#"fan0_name = "A # B\nC" # trailing"#),
            r#"fan0_name = "A # B\nC" "#
        );
        assert_eq!(escape_toml("a\\b\"c\nd\re\tf"), "a\\\\b\\\"c\\nd\\re\\tf");
        assert_eq!(unquote_toml(r#""a\\b\"c\nd\re\tf""#), "a\\b\"c\nd\re\tf");
    }

    #[test]
    fn ensure_channel_caps_at_max_config_channels() {
        let mut cfg = FanControlConfig::default();
        let ch = cfg.ensure_channel(10_000);
        assert_eq!(ch.index, MAX_CONFIG_CHANNELS - 1);
        assert_eq!(cfg.channels.len(), MAX_CONFIG_CHANNELS);
    }

    #[test]
    fn hwmon_helpers_filter_gpus_parse_pwm10_and_fallback_restore() {
        assert!(is_gpu_hwmon_chip("amdgpu"));
        assert!(is_gpu_hwmon_chip("radeon"));
        assert!(is_gpu_hwmon_chip("XE"));
        assert!(is_gpu_hwmon_chip("i915"));
        assert!(is_gpu_hwmon_chip("nouveau"));
        assert!(!is_gpu_hwmon_chip("nct6798"));
        assert!(!is_gpu_hwmon_chip("zenpower"));

        assert_eq!(
            hwmon_stable_id(
                "nct6798",
                Some(Path::new("/sys/devices/platform/nct6775.656")),
                12
            ),
            "nct6798@nct6775.656/pwm12"
        );

        let tmp_dir = std::env::temp_dir().join(format!(
            "deeprust-hwmon-test-{}-{}",
            std::process::id(),
            TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&tmp_dir).unwrap();
        fs::write(tmp_dir.join("pwm1"), "128").unwrap();
        fs::write(tmp_dir.join("pwm10"), "128").unwrap();
        fs::write(tmp_dir.join("pwm2_enable"), "2").unwrap();
        fs::write(tmp_dir.join("pwm0"), "0").unwrap();
        assert_eq!(discover_pwm_indices(&tmp_dir), vec![1, 10]);

        let en = tmp_dir.join("pwm1_enable");
        assert!(restore_hwmon_enable(&en, ""));
        assert_eq!(fs::read_to_string(&en).unwrap(), "2");
        assert!(restore_hwmon_enable(&en, "5"));
        assert_eq!(fs::read_to_string(&en).unwrap(), "5");
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn demo_backend_leaves_missing_channel_on_bios_pwm() {
        let mut ctrl = FanController::new(true);
        let mut cfg = FanControlConfig {
            motherboard_control: false,
            ..FanControlConfig::default()
        };
        cfg.channels.truncate(1);
        cfg.channels[0].preset = FanPreset::FullSpeed;
        cfg.channels[0].ramp_up = 4;

        let states = ctrl.update(&cfg, 52.0, &[], 1.0);
        assert_eq!(states[0].pwm_pct, 100);
        assert_eq!(states[1].pwm_pct, 39);
    }

    #[test]
    fn classify_nuvoton_distinguishes_nct668x_from_nct679x() {
        // NCT6683D / NCT6686D / NCT6687D must be read-only RPM (pwm_count == 0).
        let n6683 = classify_nuvoton_chip(0xC7, 0x32).expect("NCT6683D");
        assert_eq!(n6683.kind, SuperIoKind::NuvotonNct668x);
        assert_eq!(n6683.name, "NCT6683D");
        assert_eq!(n6683.chip_id, 0xC732);
        assert_eq!(n6683.fan_count, MAX_SUPERIO_FANS);
        assert_eq!(n6683.pwm_count, 0);

        let n6686 = classify_nuvoton_chip(0xD4, 0x41).expect("NCT6686D");
        assert_eq!(n6686.kind, SuperIoKind::NuvotonNct668x);
        assert_eq!(n6686.name, "NCT6686D");
        assert_eq!(n6686.pwm_count, 0);

        let n6687 = classify_nuvoton_chip(0xD5, 0x92).expect("NCT6687D");
        assert_eq!(n6687.kind, SuperIoKind::NuvotonNct668x);
        assert_eq!(n6687.name, "NCT6687D");
        assert_eq!(n6687.pwm_count, 0);

        // NCT679x chips sharing high bytes 0xD4 / 0xD5 must remain controllable NCT677x family.
        let n6796 = classify_nuvoton_chip(0xD4, 0x23).expect("NCT6796");
        assert_eq!(n6796.kind, SuperIoKind::NuvotonNct677x);
        assert_eq!(n6796.pwm_count, 7);

        let n6797 = classify_nuvoton_chip(0xD4, 0x51).expect("NCT6797");
        assert_eq!(n6797.kind, SuperIoKind::NuvotonNct677x);
        assert_eq!(n6797.name, "NCT6797");
        assert_eq!(n6797.pwm_count, 7);

        let n6798 = classify_nuvoton_chip(0xD4, 0x2B).expect("NCT6798");
        assert_eq!(n6798.kind, SuperIoKind::NuvotonNct677x);
        assert_eq!(n6798.name, "NCT6798");
        assert_eq!(n6798.pwm_count, 7);

        let n679x_d5 = classify_nuvoton_chip(0xD5, 0x20).expect("NCT679x D5");
        assert_eq!(n679x_d5.kind, SuperIoKind::NuvotonNct677x);
        assert_eq!(n679x_d5.pwm_count, 7);

        let n6776 = classify_nuvoton_chip(0xC3, 0x33).expect("NCT6776");
        assert_eq!(n6776.kind, SuperIoKind::NuvotonNct677x);
        assert_eq!(n6776.fan_count, 5);
        assert_eq!(n6776.pwm_count, 3);

        assert_eq!(classify_nuvoton_chip(0xD4, 0xFF), None);
        assert_eq!(classify_nuvoton_chip(0x86, 0x89), None);
        assert_eq!(nuvoton_rpm_raw(0x04, 0xB0), 1200);
        assert_eq!(nuvoton_rpm_raw(0xFF, 0xFF), 0);
        assert_eq!(nuvoton_rpm_raw(0x00, 0x00), 0);
        assert_eq!(NCT668X_REG_FAN_RPM_BASE, 0x0140);
    }

    #[test]
    fn classify_ite_chips_and_register_tables() {
        let cases = [
            (0x87, 0x21, "IT8721F", 3, 3),
            (0x87, 0x28, "IT8728F", 5, 3),
            (0x87, 0x71, "IT8771E", 3, 3),
            (0x87, 0x72, "IT8772E", 3, 3),
            (0x86, 0x20, "IT8620E", 5, 5),
            (0x86, 0x25, "IT8625E", 6, 6),
            (0x86, 0x28, "IT8628E", 5, 5),
            (0x86, 0x55, "IT8655E", 5, 3),
            (0x86, 0x65, "IT8665E", 6, 6),
            (0x86, 0x86, "IT8686E", 6, 6),
            (0x86, 0x88, "IT8688E", 6, 6),
            (0x86, 0x89, "IT8689E", 6, 6),
            (0x86, 0x96, "IT8696E", 6, 6),
            (0x87, 0x33, "IT8792E", 3, 3),
            (0x87, 0x92, "IT8792E", 3, 3),
            (0x86, 0x95, "IT8795E", 3, 3),
        ];
        for (hi, lo, name, fans, pwms) in cases {
            let info = classify_ite_chip(hi, lo).expect(name);
            assert_eq!(info.kind, SuperIoKind::Ite);
            assert_eq!(info.name, name);
            assert_eq!(info.fan_count, fans);
            assert_eq!(info.pwm_count, pwms);
        }
        assert_eq!(classify_ite_chip(0xC7, 0x30), None);
        assert_eq!(classify_ite_chip(0xFF, 0xFF), None);

        assert_eq!(ITE_REG_FAN, [0x0D, 0x0E, 0x0F, 0x80, 0x82, 0x4C]);
        assert_eq!(ITE_REG_FANX, [0x18, 0x19, 0x1A, 0x81, 0x83, 0x4D]);
        assert_eq!(ITE_REG_PWM, [0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF]);
        assert_eq!(ITE_REG_PWM_8665, [0x15, 0x16, 0x17, 0x1E, 0x1F, 0x92]);
        assert_eq!(ITE_REG_PWM_DUTY, [0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB]);

        assert_eq!(ite_pwm_ctrl_reg(0x8689, 3), Some(0x7F));
        assert_eq!(ite_pwm_ctrl_reg(0x8689, 4), Some(0xA7));
        assert_eq!(ite_pwm_ctrl_reg(0x8665, 3), Some(0x1E));
        assert_eq!(ite_pwm_ctrl_reg(0x8655, 4), Some(0x1F));
        assert_eq!(ite_pwm_ctrl_reg(0x8665, 5), Some(0x92));
        assert_eq!(ite_pwm_ctrl_reg(0x8689, 6), None);
        assert_eq!(ite_pwm_duty_reg(0), Some(0x63));
        assert_eq!(ite_pwm_duty_reg(5), Some(0xAB));
        assert_eq!(ite_pwm_duty_reg(6), None);

        // IT8689E requires 0x7F in manual mode; other ITE chips clear bit 7 only.
        assert_eq!(ite_manual_pwm_ctrl(0x8689, 0xD0), 0x7F);
        assert_eq!(ite_manual_pwm_ctrl(0x8688, 0xD0), 0x50);
        assert_eq!(ite_manual_pwm_ctrl(0x8686, 0x83), 0x03);
    }

    #[test]
    fn ite_fan16_rpm_calculates_and_guards_edges() {
        assert_eq!(ite_fan16_rpm(0x00, 0x00), 0);
        assert_eq!(ite_fan16_rpm(0xFF, 0xFF), 0);
        // 1_350_000 / (675 * 2) = 1000 RPM
        let val = 675u16;
        assert_eq!(ite_fan16_rpm((val & 0xFF) as u8, (val >> 8) as u8), 1000);
        // Raw count 1 => 675000 RPM > 15000 sanity cap => 0.
        assert_eq!(ite_fan16_rpm(0x01, 0x00), 0);
        // 1_350_000 / (300 * 2) = 2250 RPM
        assert_eq!(
            ite_fan16_rpm((300u16 & 0xFF) as u8, (300u16 >> 8) as u8),
            2250
        );
    }

    #[test]
    fn linux_fan_labels_and_known_hwmon_hints() {
        for chip in [
            "nct6798",
            "nct6683",
            "nct6687",
            "it8689",
            "f71882fg",
            "w83627ehf",
            "asus_ec_sensors",
            "asus-wmi-ec-sensors",
            "asus_wmi_sensors",
            "corsaircpro",
            "nzxt_smart2",
            "nzxtsmart2",
            "nzxt_kraken2",
            "nzxtkraken3",
            "aquacomputer_d5next",
            "d5next",
            "quadro",
            "octo",
            "gigabyte_waterforce",
        ] {
            assert!(is_known_fan_hwmon_chip(chip), "expected known chip: {chip}");
        }
        assert!(!is_known_fan_hwmon_chip("amdgpu"));
        assert!(!is_known_fan_hwmon_chip("nvme"));

        let tmp_dir = std::env::temp_dir().join(format!(
            "deeprust-fan-label-test-{}-{}",
            std::process::id(),
            TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&tmp_dir).unwrap();
        fs::write(tmp_dir.join("fan1_label"), "CPU Fan\n").unwrap();
        fs::write(tmp_dir.join("fan2_label"), "   \n").unwrap();
        assert_eq!(resolve_hwmon_fan_label(&tmp_dir, "it8689", 1), "CPU Fan");
        assert_eq!(
            resolve_hwmon_fan_label(&tmp_dir, "it8689", 2),
            "it8689/fan2"
        );
        assert_eq!(
            resolve_hwmon_fan_label(&tmp_dir, "it8689", 3),
            "it8689/fan3"
        );
        let _ = fs::remove_dir_all(&tmp_dir);

        let loaded_hint = linux_no_pwm_hint(false, &[], &["nct6687"]);
        assert!(loaded_hint.contains("nct6687"));
        for m in [
            "nct6775",
            "nct6683",
            "nct6687",
            "it87",
            "f71882fg",
            "w83627ehf",
            "asus_ec_sensors",
            "asus_wmi_sensors",
        ] {
            assert!(LINUX_SUPERIO_MODULES.contains(&m), "missing module: {m}");
        }
        let known_hint = linux_no_pwm_hint(false, &["gigabyte_waterforce".to_string()], &[]);
        assert!(known_hint.contains("gigabyte_waterforce"));
        let gpu_hint = linux_no_pwm_hint(true, &["amdgpu".to_string()], &[]);
        assert!(gpu_hint.contains("GPU fans are skipped"));
        assert!(gpu_hint.contains("asus_ec_sensors"));
    }
}
