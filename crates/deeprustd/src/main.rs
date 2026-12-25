//! `deeprustd` — Ultra-lightweight CLI and background daemon for DeepCool Digital displays.
//!
//! Designed for near-zero RAM (~1.5–3 MB RSS on Linux), instant startup (<10 ms),
//! and near-zero CPU (<0.05%) with zero external runtime dependencies.

mod mcp;

use deeprust_core::config::{Config, DisplayMode, RotateInterval, TempUnit};
use deeprust_core::devices::{lookup_device, DEEPCOOL_VID};
use deeprust_core::hid::{list_devices, HidDeviceHandle, HidError};
use deeprust_core::ipc;
use deeprust_core::logger;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_init_report, build_update_report_with_alert,
    format_hex,
};
use deeprust_core::telemetry::TelemetryCollector;
use deeprust_core::{DeviceInfo, ProtocolFamily};
use std::env;
use std::ffi::OsString;
#[cfg(any(target_os = "linux", test))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Fallible console output used by the print macros below.
///
/// Rust's standard `print!`/`println!` panic when stdout disappears, and this
/// binary is built with `panic = "abort"`, so something as ordinary as
/// `deeprustd --list-supported | head` turns into SIGABRT and a core dump.
/// Treat a closed stdout pipe as a normal early exit instead.
mod out {
    use std::fmt;
    use std::io::{self, Write};

    pub fn stdout(args: fmt::Arguments<'_>, newline: bool) {
        let mut out = io::stdout().lock();
        let res = out
            .write_fmt(args)
            .and_then(|()| {
                if newline {
                    out.write_all(b"\n")
                } else {
                    Ok(())
                }
            })
            .and_then(|()| out.flush());
        if let Err(err) = res {
            if err.kind() == io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
            let _ = writeln!(io::stderr(), "error: failed printing to stdout: {err}");
            std::process::exit(1);
        }
    }

    pub fn stderr(args: fmt::Arguments<'_>, newline: bool) {
        let mut err = io::stderr().lock();
        let _ = err
            .write_fmt(args)
            .and_then(|()| {
                if newline {
                    err.write_all(b"\n")
                } else {
                    Ok(())
                }
            })
            .and_then(|()| err.flush());
    }
}

macro_rules! print {
    ($($arg:tt)*) => {
        $crate::out::stdout(format_args!($($arg)*), false)
    };
}

macro_rules! println {
    () => {
        $crate::out::stdout(format_args!(""), true)
    };
    ($($arg:tt)*) => {
        $crate::out::stdout(format_args!($($arg)*), true)
    };
}

macro_rules! eprint {
    ($($arg:tt)*) => {
        $crate::out::stderr(format_args!($($arg)*), false)
    };
}

macro_rules! eprintln {
    () => {
        $crate::out::stderr(format_args!(""), true)
    };
    ($($arg:tt)*) => {
        $crate::out::stderr(format_args!($($arg)*), true)
    };
}

static RUNNING: AtomicBool = AtomicBool::new(true);
#[cfg(windows)]
static SHUTDOWN_DONE: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "linux")]
const MAX_IPC_LINE: usize = 4096;

#[cfg(unix)]
extern "C" fn handle_signal(_sig: i32) {
    RUNNING.store(false, Ordering::SeqCst);
}

#[cfg(target_os = "linux")]
fn install_signal_handlers() {
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIG_IGN: usize = 1;

    // Matches both glibc (<bits/sigaction.h>) and musl (<signal.h>) on Linux.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SigSet {
        #[allow(dead_code)]
        val: [usize; 128 / std::mem::size_of::<usize>()],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SigAction {
        sa_handler: usize,
        #[allow(dead_code)]
        sa_mask: SigSet,
        #[allow(dead_code)]
        sa_flags: i32,
        #[allow(dead_code)]
        sa_restorer: usize,
    }

    extern "C" {
        fn sigemptyset(set: *mut SigSet) -> i32;
        fn sigaction(sig: i32, act: *const SigAction, oldact: *mut SigAction) -> i32;
    }

    for sig in [SIGINT, SIGTERM] {
        let mut old = SigAction {
            sa_handler: 0,
            sa_mask: SigSet {
                val: [0; 128 / std::mem::size_of::<usize>()],
            },
            sa_flags: 0,
            sa_restorer: 0,
        };
        if unsafe { sigaction(sig, std::ptr::null(), &mut old) } != 0 {
            logger::log_warn(&format!("sigaction query failed for signal {sig}"));
            continue;
        }
        if old.sa_handler == SIG_IGN {
            continue;
        }
        let mut act = SigAction {
            sa_handler: handle_signal as *const () as usize,
            sa_mask: SigSet {
                val: [0; 128 / std::mem::size_of::<usize>()],
            },
            sa_flags: 0,
            sa_restorer: 0,
        };
        if unsafe { sigemptyset(&mut act.sa_mask) } != 0 {
            logger::log_warn(&format!("sigemptyset failed for signal {sig}"));
        }
        if unsafe { sigaction(sig, &act, std::ptr::null_mut()) } != 0 {
            logger::log_warn(&format!("sigaction install failed for signal {sig}"));
        }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn install_signal_handlers() {
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIG_IGN: usize = 1;
    const SIG_ERR: usize = usize::MAX;

    extern "C" {
        fn signal(sig: i32, handler: usize) -> usize;
    }
    for sig in [SIGINT, SIGTERM] {
        unsafe {
            let prev = signal(sig, handle_signal as *const () as usize);
            if prev == SIG_IGN {
                let _ = signal(sig, SIG_IGN);
            } else if prev == SIG_ERR {
                logger::log_warn(&format!("signal({sig}) install failed"));
            }
        }
    }
}

#[cfg(windows)]
fn install_signal_handlers() {
    const CTRL_CLOSE_EVENT: u32 = 2;
    const CTRL_LOGOFF_EVENT: u32 = 5;
    const CTRL_SHUTDOWN_EVENT: u32 = 6;

    extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    extern "system" fn ctrl_handler(ctrl_type: u32) -> i32 {
        RUNNING.store(false, Ordering::SeqCst);
        if matches!(
            ctrl_type,
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
        ) {
            let start = Instant::now();
            while !SHUTDOWN_DONE.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(3)
            {
                thread::sleep(Duration::from_millis(20));
            }
        }
        1
    }
    if unsafe { SetConsoleCtrlHandler(ctrl_handler, 1) } == 0 {
        logger::log_warn("SetConsoleCtrlHandler registration failed");
    }
}

#[cfg(not(any(unix, windows)))]
fn install_signal_handlers() {}

fn apply_process_priority(high_priority: bool) {
    #[cfg(target_os = "windows")]
    {
        const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
        const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn SetPriorityClass(process: isize, class: u32) -> i32;
        }
        let class = if high_priority {
            ABOVE_NORMAL_PRIORITY_CLASS
        } else {
            NORMAL_PRIORITY_CLASS
        };
        if unsafe { SetPriorityClass(GetCurrentProcess(), class) } == 0 {
            logger::log_warn(&format!(
                "SetPriorityClass(high_priority={high_priority}) failed"
            ));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = high_priority;
    }
}

pub(crate) fn select_device<'a>(
    devices: &'a [DeviceInfo],
    serial: &str,
    pid: Option<u16>,
) -> Option<&'a DeviceInfo> {
    devices.iter().find(|d| {
        let sn_ok = serial.is_empty() || d.serial.eq_ignore_ascii_case(serial);
        let pid_ok = pid.is_none_or(|p| d.pid == p);
        sn_ok && pid_ok
    })
}

pub(crate) fn resolve_protocol(
    devices: &[DeviceInfo],
    serial: &str,
    pid: Option<u16>,
) -> ProtocolFamily {
    if let Some(d) = select_device(devices, serial, pid) {
        return d.protocol;
    }
    if let Some(p) = pid {
        if let Some(spec) = lookup_device(DEEPCOOL_VID, p) {
            return spec.protocol;
        }
    }
    ProtocolFamily::ChDigital06
}

struct DisplayCycleState {
    cycle_mode: DisplayMode,
    alt_phase: bool,
    last_rotate: Instant,
    prev_auto_cycle: bool,
}

impl DisplayCycleState {
    fn new(cfg: &Config, now: Instant) -> Self {
        let mut cycle_mode = cfg.mode;
        if cfg.auto_cycle && !cfg.is_cycle_enabled(cycle_mode) {
            cycle_mode = cfg.next_cycle_mode(cycle_mode);
        }
        Self {
            cycle_mode,
            alt_phase: false,
            last_rotate: now,
            prev_auto_cycle: cfg.auto_cycle,
        }
    }

    fn step(
        &mut self,
        cfg: &Config,
        proto: ProtocolFamily,
        fan_rpm: u16,
        now: Instant,
    ) -> (DisplayMode, bool) {
        if cfg.auto_cycle != self.prev_auto_cycle {
            self.prev_auto_cycle = cfg.auto_cycle;
            self.alt_phase = false;
            self.last_rotate = now;
            if cfg.auto_cycle && !cfg.is_cycle_enabled(self.cycle_mode) {
                self.cycle_mode = cfg.next_cycle_mode(self.cycle_mode);
            }
        }

        let rot = Duration::from_secs(cfg.rotate_interval.secs());
        if cfg.auto_cycle {
            if !cfg.is_cycle_enabled(self.cycle_mode) {
                self.cycle_mode = cfg.next_cycle_mode(self.cycle_mode);
                self.alt_phase = false;
                self.last_rotate = now;
            } else if now.saturating_duration_since(self.last_rotate) >= rot {
                if proto == ProtocolFamily::AkClassic {
                    self.alt_phase = !self.alt_phase;
                } else if self.cycle_mode == DisplayMode::Cpu && !self.alt_phase && fan_rpm > 0 {
                    self.alt_phase = true;
                } else {
                    self.alt_phase = false;
                    self.cycle_mode = cfg.next_cycle_mode(self.cycle_mode);
                }
                self.last_rotate = now;
            }
        } else if self.cycle_mode != cfg.mode {
            self.cycle_mode = cfg.mode;
            self.alt_phase = false;
            self.last_rotate = now;
        } else if now.saturating_duration_since(self.last_rotate) >= rot {
            self.alt_phase = !self.alt_phase;
            self.last_rotate = now;
        }

        if proto == ProtocolFamily::AkClassic {
            // protocol.rs shows CPU usage only when alt_phase && mode != Cpu.
            if cfg.auto_cycle && self.alt_phase && self.cycle_mode == DisplayMode::Cpu {
                (DisplayMode::Gpu, true)
            } else {
                (self.cycle_mode, self.alt_phase)
            }
        } else {
            let effective_alt = if self.cycle_mode == DisplayMode::Cpu && fan_rpm == 0 {
                false
            } else {
                self.alt_phase
            };
            (self.cycle_mode, effective_alt)
        }
    }
}

struct CliOptions {
    config_path: PathBuf,
    config_overridden: bool,
    list: bool,
    list_rgb: bool,
    list_supported: bool,
    status: bool,
    dump_log: bool,
    toggle_power: bool,
    next_mode: bool,
    mcp: bool,
    once: bool,
    off: bool,
    save: bool,
    demo: bool,
    dry_run: bool,
    packet_hex: bool,
    pid_filter: Option<u16>,
    mode: Option<DisplayMode>,
    auto_cycle: Option<bool>,
    cycle_modes: Option<(bool, bool, bool)>,
    unit: Option<TempUnit>,
    rotate_secs: Option<u64>,
    poll_ms: Option<u64>,
    fan_sensor: Option<String>,
    device_serial: Option<String>,
    psu_rated_w: Option<u16>,
    blank_on_exit: Option<bool>,
    rgb_status: bool,
    rgb_on: bool,
    rgb_off: bool,
    rgb_save_mcu: bool,
    rgb_mode: Option<deeprust_core::RgbMode>,
    rgb_color: Option<[u8; 3]>,
    rgb_brightness: Option<u8>,
    rgb_speed: Option<u8>,
    rgb_scene: Option<deeprust_core::RgbSceneId>,
    rgb_channel: Option<u8>,
}

impl CliOptions {
    fn has_rgb_flag(&self) -> bool {
        self.rgb_status
            || self.rgb_on
            || self.rgb_off
            || self.rgb_save_mcu
            || self.rgb_mode.is_some()
            || self.rgb_color.is_some()
            || self.rgb_brightness.is_some()
            || self.rgb_speed.is_some()
            || self.rgb_scene.is_some()
            || self.rgb_channel.is_some()
    }
}

fn parse_cycle_modes(csv: &str) -> Result<(bool, bool, bool), String> {
    let trimmed = csv.trim();
    if trimmed.is_empty() {
        return Err(
            "empty value for --cycle-modes (expected comma-separated cpu,gpu,psu)".to_string(),
        );
    }
    let (mut cpu, mut gpu, mut psu) = (false, false, false);
    for raw in trimmed.split(',') {
        let tok = raw.trim().to_ascii_lowercase();
        match tok.as_str() {
            "cpu" => cpu = true,
            "gpu" => gpu = true,
            "psu" => psu = true,
            "" => {
                return Err(
                    "empty mode token in --cycle-modes (expected comma-separated cpu,gpu,psu)"
                        .to_string(),
                );
            }
            other => {
                return Err(format!(
                    "invalid mode '{other}' in --cycle-modes (expected cpu, gpu, or psu)"
                ));
            }
        }
    }
    Ok((cpu, gpu, psu))
}

fn parse_hex_pid(v: &str) -> Result<u16, String> {
    let s = v.trim();
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if hex.is_empty() || hex.len() > 4 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid hex PID (expected e.g. 0x0016)".to_string());
    }
    u16::from_str_radix(hex, 16).map_err(|_| "invalid hex PID (expected e.g. 0x0016)".to_string())
}

fn next_utf8_arg<I>(args: &mut I, flag: &str) -> Result<String, String>
where
    I: Iterator<Item = OsString>,
{
    let val = args
        .next()
        .ok_or_else(|| format!("missing value after {flag}"))?;
    val.into_string()
        .map_err(|_| format!("non-UTF-8 value after {flag}"))
}

fn parse_args() -> Result<Option<CliOptions>, String> {
    parse_args_from(env::args_os().skip(1))
}

fn parse_args_from<I>(args: I) -> Result<Option<CliOptions>, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = CliOptions {
        config_path: Config::default_path(),
        config_overridden: false,
        list: false,
        list_rgb: false,
        list_supported: false,
        status: false,
        dump_log: false,
        toggle_power: false,
        next_mode: false,
        mcp: false,
        once: false,
        off: false,
        save: false,
        demo: false,
        dry_run: false,
        packet_hex: false,
        pid_filter: None,
        mode: None,
        auto_cycle: None,
        cycle_modes: None,
        unit: None,
        rotate_secs: None,
        poll_ms: None,
        fan_sensor: None,
        device_serial: None,
        psu_rated_w: None,
        blank_on_exit: None,
        rgb_status: false,
        rgb_on: false,
        rgb_off: false,
        rgb_save_mcu: false,
        rgb_mode: None,
        rgb_color: None,
        rgb_brightness: None,
        rgb_speed: None,
        rgb_scene: None,
        rgb_channel: None,
    };
    let mut config_overridden = false;

    let mut args = args.into_iter();
    while let Some(arg_os) = args.next() {
        let Some(arg) = arg_os.to_str() else {
            return Err(format!(
                "unknown non-UTF-8 argument: {}",
                arg_os.to_string_lossy()
            ));
        };
        match arg {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("deeprustd {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--list" => opts.list = true,
            "--list-rgb" => opts.list_rgb = true,
            "--list-supported" => opts.list_supported = true,
            "--status" => opts.status = true,
            "--dump-log" => opts.dump_log = true,
            "--toggle-power" => opts.toggle_power = true,
            "--next-mode" => opts.next_mode = true,
            "--mcp" => opts.mcp = true,
            "--once" => opts.once = true,
            "--off" => opts.off = true,
            "--save" => opts.save = true,
            "--demo" => opts.demo = true,
            "--dry-run" => opts.dry_run = true,
            "--packet-hex" => opts.packet_hex = true,
            "--blank-on-exit" => opts.blank_on_exit = Some(true),
            "--no-blank-on-exit" => opts.blank_on_exit = Some(false),
            "--cycle-modes" => {
                let v = next_utf8_arg(&mut args, "--cycle-modes")?;
                opts.cycle_modes = Some(parse_cycle_modes(&v)?);
            }
            "--config" => {
                let p = args.next().ok_or("missing path after --config")?;
                opts.config_path = PathBuf::from(p);
                config_overridden = true;
            }
            "--auto" => opts.auto_cycle = Some(true),
            "--mode" => {
                let v = next_utf8_arg(&mut args, "--mode")?;
                if v.trim().eq_ignore_ascii_case("auto") {
                    opts.auto_cycle = Some(true);
                } else {
                    opts.mode =
                        Some(DisplayMode::parse(&v).ok_or("expected cpu, gpu, psu, or auto")?);
                    opts.auto_cycle = Some(false);
                }
            }
            "--unit" => {
                let v = next_utf8_arg(&mut args, "--unit")?;
                opts.unit = Some(TempUnit::parse(&v).ok_or("expected c or f")?);
            }
            "--interval" => {
                let v = next_utf8_arg(&mut args, "--interval")?;
                let n = v.parse::<u64>().map_err(|_| "invalid --interval number")?;
                match n {
                    3 | 5 | 7 => opts.rotate_secs = Some(n),
                    _ => return Err("invalid --interval value (expected 3, 5, or 7)".to_string()),
                }
            }
            "--poll-ms" => {
                let v = next_utf8_arg(&mut args, "--poll-ms")?;
                let n = v.parse::<u64>().map_err(|_| "invalid --poll-ms number")?;
                opts.poll_ms = Some(n.clamp(250, 10_000));
            }
            "--fan" => {
                let v = next_utf8_arg(&mut args, "--fan")?;
                opts.fan_sensor = Some(v);
            }
            "--device-sn" => {
                let v = next_utf8_arg(&mut args, "--device-sn")?;
                opts.device_serial = Some(v);
            }
            "--psu-watts" => {
                let v = next_utf8_arg(&mut args, "--psu-watts")?;
                let w = v
                    .parse::<u16>()
                    .map_err(|_| "invalid --psu-watts value (expected e.g. 750)")?;
                opts.psu_rated_w = Some(w);
            }
            "--pid" => {
                let v = next_utf8_arg(&mut args, "--pid")?;
                opts.pid_filter = Some(parse_hex_pid(&v)?);
            }
            "--rgb-status" => opts.rgb_status = true,
            "--rgb-on" => {
                opts.rgb_on = true;
                opts.rgb_off = false;
            }
            "--rgb-off" => {
                opts.rgb_off = true;
                opts.rgb_on = false;
            }
            "--rgb-save-mcu" => opts.rgb_save_mcu = true,
            "--rgb-mode" => {
                let v = next_utf8_arg(&mut args, "--rgb-mode")?;
                opts.rgb_mode = Some(
                    deeprust_core::RgbMode::parse(&v)
                        .ok_or_else(|| format!("invalid --rgb-mode: {v}"))?,
                );
            }
            "--rgb-color" => {
                let v = next_utf8_arg(&mut args, "--rgb-color")?;
                opts.rgb_color = Some(
                    deeprust_core::rgb::parse_hex_color(&v)
                        .ok_or_else(|| format!("invalid --rgb-color (expected #RRGGBB): {v}"))?,
                );
            }
            "--rgb-brightness" => {
                let v = next_utf8_arg(&mut args, "--rgb-brightness")?;
                let n = v
                    .parse::<u8>()
                    .map_err(|_| format!("invalid --rgb-brightness: {v}"))?;
                opts.rgb_brightness = Some(n.min(100));
            }
            "--rgb-speed" => {
                let v = next_utf8_arg(&mut args, "--rgb-speed")?;
                let n = v
                    .parse::<u8>()
                    .map_err(|_| format!("invalid --rgb-speed: {v}"))?;
                opts.rgb_speed = Some(n.clamp(1, 10));
            }
            "--rgb-scene" => {
                let v = next_utf8_arg(&mut args, "--rgb-scene")?;
                opts.rgb_scene = Some(
                    deeprust_core::RgbSceneId::parse(&v)
                        .ok_or_else(|| format!("invalid --rgb-scene (work|game|night): {v}"))?,
                );
            }
            "--rgb-channel" => {
                let v = next_utf8_arg(&mut args, "--rgb-channel")?;
                opts.rgb_channel = Some(if v.eq_ignore_ascii_case("all") {
                    deeprust_core::CHANNEL_ALL
                } else {
                    let n = v
                        .parse::<u8>()
                        .map_err(|_| format!("invalid --rgb-channel (all|0..3): {v}"))?;
                    if n <= 3 {
                        n
                    } else {
                        return Err(format!("invalid --rgb-channel (all|0..3): {v}"));
                    }
                });
            }
            other => return Err(format!("unknown argument: {other} (try --help)")),
        }
    }

    let has_other_mode = opts.list
        || opts.list_rgb
        || opts.list_supported
        || opts.status
        || opts.dump_log
        || opts.off
        || opts.once
        || opts.save
        || opts.dry_run
        || opts.packet_hex;
    let has_cfg_override = opts.mode.is_some()
        || opts.auto_cycle.is_some()
        || opts.cycle_modes.is_some()
        || opts.unit.is_some()
        || opts.rotate_secs.is_some()
        || opts.poll_ms.is_some()
        || opts.fan_sensor.is_some()
        || opts.device_serial.is_some()
        || opts.psu_rated_w.is_some()
        || opts.blank_on_exit.is_some();

    let exclusive_count =
        usize::from(opts.mcp) + usize::from(opts.toggle_power) + usize::from(opts.next_mode);
    if exclusive_count > 1 {
        return Err("--mcp, --toggle-power, and --next-mode are mutually exclusive".to_string());
    }
    if opts.mcp && (has_other_mode || has_cfg_override || opts.has_rgb_flag()) {
        return Err("--mcp only accepts --config, --demo, and --pid".to_string());
    }
    if (opts.toggle_power || opts.next_mode)
        && (has_other_mode
            || has_cfg_override
            || opts.has_rgb_flag()
            || opts.demo
            || opts.pid_filter.is_some()
            || config_overridden)
    {
        return Err(
            "--toggle-power and --next-mode cannot be combined with other options".to_string(),
        );
    }

    opts.config_overridden = config_overridden;
    Ok(Some(opts))
}

fn print_help() {
    println!(
        "deeprustd {} — ultra-lightweight DeepCool Digital driver (CH270 Digital first)\n\
         \n\
         USAGE:\n\
         \tdeeprustd [OPTIONS]\n\
         \n\
         OPTIONS:\n\
         \t--list                 List connected DeepCool Digital HID devices (VID 0x3633)\n\
         \t--list-rgb             List connected USB RGB controllers (ASUS/MSI/Gigabyte/ASRock)\n\
         \t--list-supported       Print known DeepCool Digital USB PID catalog & protocols\n\
         \t--status               Print current telemetry snapshot & discovered fans\n\
         \t--dump-log             Print diagnostic report (devices, sensors, packet, log tail)\n\
         \t--mode <cpu|gpu|psu|auto> Select display mode (auto cycles enabled modes)\n\
         \t--auto                 Auto-cycle enabled modes every --interval seconds\n\
         \t--cycle-modes <csv>    Modes included in auto-cycle (e.g. cpu,gpu,psu)\n\
         \t--rgb-status           Print RGB lighting config and controller vendor/name/firmware\n\
         \t--rgb-on / --rgb-off   Turn motherboard RGB lighting on or off\n\
         \t--rgb-mode <mode>      Set RGB mode (static, breathing, rainbow_wave, hw_rainbow, ...)\n\
         \t--rgb-color <#RRGGBB>  Set primary RGB color\n\
         \t--rgb-brightness <%>   Set RGB brightness (0..100)\n\
         \t--rgb-speed <1..10>    Set RGB animation speed\n\
         \t--rgb-scene <id>       Apply RGB scene (work, game, night)\n\
         \t--rgb-channel <all|0..3> Target RGB header / zone\n\
         \t--rgb-save-mcu         Commit current static/MCU effect to RGB controller\n\
         \t--toggle-power         Toggle display power via running Linux daemon IPC\n\
         \t--next-mode            Advance display mode via running Linux daemon IPC\n\
         \t--mcp                  Run stdio JSON-RPC 2.0 MCP server\n\
         \t--unit <c|f>           Temperature unit (Celsius or Fahrenheit)\n\
         \t--interval <3|5|7>     Secondary metric rotation interval in seconds\n\
         \t--poll-ms <ms>         Polling interval in milliseconds (default 1000, min 250)\n\
         \t--fan <sensor-id>      Select hwmon fan header for RPM display\n\
         \t--psu-watts <W>        Rated PSU wattage (computes PSU load % in PSU mode)\n\
         \t--pid <hex>            Filter USB PID (e.g. 0x0016 for CH270-DIGITAL)\n\
         \t--device-sn <serial>   Filter device by USB serial number\n\
         \t--off                  Turn off (blank) the digital display and exit\n\
         \t--once                 Send a single telemetry packet and exit\n\
         \t--packet-hex           Print outgoing packet hex bytes (works with --demo/--once)\n\
         \t--demo                 Use animated synthetic telemetry (no sensors required)\n\
         \t--dry-run              Do not open or write to physical HID hardware\n\
         \t--blank-on-exit        Blank display when receiving SIGINT/SIGTERM\n\
         \t--no-blank-on-exit     Do not blank display on exit (overrides config)\n\
         \t--config <path>        Override config file path\n\
         \t--save                 Persist CLI options into config file\n\
         \t-V, --version          Print version\n\
         \t-h, --help             Print this help",
        env!("CARGO_PKG_VERSION")
    );
}

#[cfg(any(target_os = "linux", test))]
fn handle_ipc_command(
    cmd: &str,
    shared: &Mutex<Config>,
    save_lock: &Mutex<()>,
    config_path: &Path,
) -> String {
    if cmd == "GET" {
        let cfg = shared.lock().unwrap_or_else(|e| e.into_inner());
        ipc::format_state_reply(&cfg)
    } else if let Some(rest) = cmd.strip_prefix("SET ") {
        // Lock ordering: always acquire save_lock before shared, and release
        // shared before disk I/O or logging.
        let _save_guard = save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (changed, snapshot) = {
            let mut cfg = shared.lock().unwrap_or_else(|e| e.into_inner());
            let changed = ipc::apply_set_command(&mut cfg, rest);
            (changed, cfg.clone())
        };
        let save_err = if changed {
            snapshot.save(config_path).err()
        } else {
            None
        };
        drop(_save_guard);
        if changed {
            if let Some(e) = save_err {
                logger::log_warn(&format!("IPC SET save failed: {e}"));
                return format!("ERR save_failed: {e}\n");
            }
            logger::log_info(&format!(
                "IPC SET applied: screen_on={} mode={} auto_cycle={} unit={}",
                snapshot.screen_on,
                snapshot.mode.as_str(),
                snapshot.auto_cycle,
                snapshot.unit.as_str()
            ));
        }
        ipc::format_state_reply(&snapshot)
    } else if matches!(cmd, "TOGGLE_POWER" | "NEXT_MODE") {
        let _save_guard = save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (changed, snapshot) = {
            let mut cfg = shared.lock().unwrap_or_else(|e| e.into_inner());
            let changed = ipc::apply_action_command(&mut cfg, cmd);
            (changed, cfg.clone())
        };
        let save_err = if changed {
            snapshot.save(config_path).err()
        } else {
            None
        };
        drop(_save_guard);
        if changed {
            if let Some(e) = save_err {
                logger::log_warn(&format!("IPC {cmd} save failed: {e}"));
                return format!("ERR save_failed: {e}\n");
            }
            logger::log_info(&format!(
                "IPC {cmd}: screen_on={} mode={} auto_cycle={}",
                snapshot.screen_on,
                snapshot.mode.as_str(),
                snapshot.auto_cycle
            ));
        }
        ipc::format_state_reply(&snapshot)
    } else if cmd == "SAVE" {
        let _save_guard = save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = { shared.lock().unwrap_or_else(|e| e.into_inner()).clone() };
        match snapshot.save(config_path) {
            Ok(()) => "OK saved\n".to_string(),
            Err(e) => format!("ERR save_failed: {e}\n"),
        }
    } else {
        "ERR unknown_command\n".to_string()
    }
}

#[cfg(target_os = "linux")]
fn spawn_ipc_server(
    shared: Arc<Mutex<Config>>,
    config_path: PathBuf,
) -> Option<thread::JoinHandle<()>> {
    use std::fs::{self, File, OpenOptions, Permissions};
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
        fn geteuid() -> u32;
        fn getsockopt(
            sockfd: i32,
            level: i32,
            optname: i32,
            optval: *mut std::ffi::c_void,
            optlen: *mut u32,
        ) -> i32;
        fn umask(mask: u32) -> u32;
    }

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
    const O_NOFOLLOW: i32 = 0o100000;
    #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
    const O_NOFOLLOW: i32 = 0o400000;

    fn acquire_ipc_lock(socket_path: &Path) -> std::io::Result<Option<File>> {
        let mut lock_os = socket_path.as_os_str().to_os_string();
        lock_os.push(".lock");
        let lock_path = PathBuf::from(lock_os);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(O_NOFOLLOW)
            .open(&lock_path)?;
        loop {
            let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
            if rc == 0 {
                return Ok(Some(file));
            }
            let err = std::io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            if err.kind() == ErrorKind::WouldBlock {
                return Ok(None);
            }
            return Err(err);
        }
    }

    fn peer_uid_matches_euid(stream: &UnixStream) -> bool {
        #[repr(C)]
        struct UCred {
            #[allow(dead_code)]
            pid: i32,
            uid: u32,
            #[allow(dead_code)]
            gid: u32,
        }
        const SOL_SOCKET: i32 = 1;
        const SO_PEERCRED: i32 = 17;
        let mut cred = UCred {
            pid: 0,
            uid: u32::MAX,
            gid: 0,
        };
        let mut len = std::mem::size_of::<UCred>() as u32;
        let rc = unsafe {
            getsockopt(
                stream.as_raw_fd(),
                SOL_SOCKET,
                SO_PEERCRED,
                (&mut cred as *mut UCred).cast::<std::ffi::c_void>(),
                &mut len,
            )
        };
        rc == 0 && len as usize == std::mem::size_of::<UCred>() && cred.uid == unsafe { geteuid() }
    }

    enum IpcRead {
        Eof,
        Line(Vec<u8>),
        TooLong,
        Timeout,
    }

    fn read_ipc_line_bounded(
        stream: &mut UnixStream,
        max_bytes: usize,
        deadline: Instant,
    ) -> IpcRead {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return IpcRead::Timeout;
            };
            if remaining.is_zero() {
                return IpcRead::Timeout;
            }
            let _ = stream.set_read_timeout(Some(remaining));
            match stream.read(&mut tmp) {
                Ok(0) => {
                    return if buf.is_empty() {
                        IpcRead::Eof
                    } else {
                        IpcRead::Line(buf)
                    };
                }
                Ok(n) => {
                    let chunk = &tmp[..n];
                    if let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
                        if buf.len() + nl > max_bytes {
                            return IpcRead::TooLong;
                        }
                        buf.extend_from_slice(&chunk[..nl]);
                        return IpcRead::Line(buf);
                    }
                    if buf.len() + n > max_bytes {
                        return IpcRead::TooLong;
                    }
                    buf.extend_from_slice(chunk);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    return IpcRead::Timeout;
                }
                Err(_) => return IpcRead::Eof,
            }
        }
    }

    let path = ipc::socket_path();
    if let Err(e) = ipc::ensure_socket_parent_dir(&path) {
        logger::log_warn(&format!(
            "IPC parent dir check failed for {}: {e}",
            path.display()
        ));
        return None;
    }

    let lock_file = match acquire_ipc_lock(&path) {
        Ok(Some(f)) => f,
        Ok(None) => {
            logger::log_warn(&format!(
                "IPC lock held by another deeprustd instance ({}); skipping IPC listener",
                path.display()
            ));
            return None;
        }
        Err(e) => {
            logger::log_warn(&format!(
                "IPC lock failed for {}: {e}; skipping IPC listener",
                path.display()
            ));
            return None;
        }
    };

    // Guard against older deeprustd instances that did not hold a .lock file,
    // and never unlink non-socket files or symlinks.
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if !meta.file_type().is_socket() {
                logger::log_warn(&format!(
                    "IPC path {} exists and is not a socket; skipping IPC listener",
                    path.display()
                ));
                return None;
            }
            if UnixStream::connect(&path).is_ok() {
                logger::log_warn(&format!(
                    "another deeprustd is already listening on {}; skipping IPC listener",
                    path.display()
                ));
                return None;
            }
            if let Err(e) = fs::remove_file(&path) {
                if e.kind() != ErrorKind::NotFound {
                    logger::log_warn(&format!(
                        "failed to remove stale IPC socket {}: {e}",
                        path.display()
                    ));
                    return None;
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            logger::log_warn(&format!(
                "IPC metadata check failed for {}: {e}; skipping IPC listener",
                path.display()
            ));
            return None;
        }
    }

    // Bind under restrictive umask so the socket is never momentarily world-accessible.
    // spawn_ipc_server runs before the main loop spawns any other threads.
    let old_umask = unsafe { umask(0o177) };
    let bind_res = UnixListener::bind(&path);
    unsafe {
        umask(old_umask);
    }
    let listener = match bind_res {
        Ok(l) => l,
        Err(e) => {
            logger::log_warn(&format!("IPC bind failed for {}: {e}", path.display()));
            return None;
        }
    };
    if let Err(e) = fs::set_permissions(&path, Permissions::from_mode(0o600)) {
        logger::log_warn(&format!(
            "IPC chmod 0600 failed for {}: {e}; aborting IPC listener",
            path.display()
        ));
        let _ = fs::remove_file(&path);
        return None;
    }
    if let Err(e) = listener.set_nonblocking(true) {
        logger::log_warn(&format!("IPC set_nonblocking failed: {e}"));
    }

    let save_lock = Arc::new(Mutex::new(()));
    Some(thread::spawn(move || {
        let _lock_guard = lock_file;
        while RUNNING.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
                    if !peer_uid_matches_euid(&stream) {
                        logger::log_warn("IPC rejected connection from mismatched peer UID");
                        continue;
                    }
                    let deadline = Instant::now() + Duration::from_millis(500);
                    let reply = match read_ipc_line_bounded(&mut stream, MAX_IPC_LINE, deadline) {
                        IpcRead::Eof | IpcRead::Timeout => continue,
                        IpcRead::TooLong => "ERR line_too_long\n".to_string(),
                        IpcRead::Line(bytes) => match std::str::from_utf8(&bytes) {
                            Ok(s) => {
                                let cmd = s.trim();
                                if cmd.is_empty() {
                                    continue;
                                }
                                handle_ipc_command(cmd, &shared, &save_lock, &config_path)
                            }
                            Err(_) => "ERR invalid_utf8\n".to_string(),
                        },
                    };
                    let _ = stream.write_all(reply.as_bytes());
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(120));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::Interrupted
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::ConnectionReset
                    ) =>
                {
                    continue;
                }
                Err(e) => {
                    logger::log_warn(&format!("IPC accept error (retrying): {e}"));
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
        let _ = fs::remove_file(&path);
    }))
}

#[cfg(not(target_os = "linux"))]
fn spawn_ipc_server(
    _shared: Arc<Mutex<Config>>,
    _config_path: PathBuf,
) -> Option<thread::JoinHandle<()>> {
    None
}

fn is_ipc_error(reply: &str) -> bool {
    reply.trim_start().starts_with("ERR")
}

fn send_ipc_action(cmd: &str) {
    match ipc::send_command(cmd) {
        Some(reply) => {
            if is_ipc_error(&reply) {
                eprint!("{reply}");
                if !reply.ends_with('\n') {
                    eprintln!();
                }
                std::process::exit(1);
            }
            print!("{reply}");
            if !reply.ends_with('\n') {
                println!();
            }
        }
        None => {
            eprintln!(
                "error: could not send {cmd} to deeprustd (Linux daemon IPC socket unavailable; is deeprustd running?)"
            );
            std::process::exit(1);
        }
    }
}

fn log_discovered_devices(devices: &[deeprust_core::DeviceInfo]) {
    if devices.is_empty() {
        logger::log_info("USB devices found: none (VID 0x3633)");
        return;
    }
    for d in devices {
        let serial = if d.serial.is_empty() { "-" } else { &d.serial };
        logger::log_info(&format!(
            "USB device: {} {:04x}:{:04x} serial={} proto={} path={}",
            d.display_name(),
            d.vid,
            d.pid,
            serial,
            d.protocol.as_str(),
            d.path
        ));
    }
}

fn resolve_rgb_config_path(opts: &CliOptions) -> PathBuf {
    if opts.config_overridden && opts.config_path.file_name().is_some() {
        opts.config_path.with_file_name("rgb.toml")
    } else {
        deeprust_core::RgbConfig::default_path()
    }
}

fn apply_rgb_cli_options(rcfg: &mut deeprust_core::RgbConfig, opts: &CliOptions) -> bool {
    let mut changed = false;
    if let Some(sc) = opts.rgb_scene {
        rcfg.apply_scene(sc);
        changed = true;
    }
    // Apply --rgb-mode before --rgb-on/--rgb-off so explicit --rgb-off always wins.
    if let Some(m) = opts.rgb_mode {
        rcfg.mode = m;
        rcfg.enabled = m != deeprust_core::RgbMode::Off;
        rcfg.active_scene = None;
        changed = true;
    }
    if opts.rgb_on {
        rcfg.enabled = true;
        changed = true;
    }
    if opts.rgb_off {
        rcfg.enabled = false;
        changed = true;
    }
    if let Some(c) = opts.rgb_color {
        rcfg.primary_color = c;
        rcfg.active_scene = None;
        changed = true;
    }
    if let Some(b) = opts.rgb_brightness {
        rcfg.brightness = b;
        changed = true;
    }
    if let Some(sp) = opts.rgb_speed {
        rcfg.speed = sp;
        changed = true;
    }
    if let Some(ch) = opts.rgb_channel {
        rcfg.target_channel = ch;
        changed = true;
    }
    changed
}

fn run_rgb_cli(opts: &CliOptions) -> Result<String, (i32, String)> {
    let rgb_path = resolve_rgb_config_path(opts);
    let mut rcfg = deeprust_core::RgbConfig::load_or_default(&rgb_path);
    let changed = apply_rgb_cli_options(&mut rcfg, opts);
    if changed && !opts.demo {
        if let Err(e) = rcfg.save(&rgb_path) {
            return Err((1, format!("error saving rgb.toml: {e}")));
        }
    }
    let mut ctrl = deeprust_core::RgbController::new(opts.demo);
    if changed {
        let cfg = Config::load_or_default(&opts.config_path);
        let temp_c = if rcfg.effective_mode() == deeprust_core::RgbMode::TempReactive {
            let mut collector = TelemetryCollector::new(opts.demo);
            let _ = collector.sample();
            if !opts.demo {
                thread::sleep(Duration::from_millis(200));
            }
            let snap = collector.sample();
            match rcfg.temp_source {
                deeprust_core::rgb::RgbTempSource::Cpu => snap.cpu_temp_c,
                deeprust_core::rgb::RgbTempSource::Gpu => snap.gpu_temp_c,
            }
        } else {
            0.0
        };
        ctrl.apply_now(&rcfg, temp_c, cfg.crit_temp_c);
    }
    if opts.rgb_save_mcu {
        if let Err(e) = ctrl.save_to_mcu(&rcfg) {
            return Err((1, format!("error committing RGB to MCU: {e}")));
        }
    }
    let st = ctrl.status();
    if !opts.demo && changed && !st.connected && !st.last_error.is_empty() {
        eprintln!(
            "warning: RGB config saved, but controller apply failed: {}",
            st.last_error
        );
    }
    let ch_s = if rcfg.target_channel == deeprust_core::CHANNEL_ALL {
        "all".to_string()
    } else {
        rcfg.target_channel.to_string()
    };
    Ok(format!(
        "RGB: enabled={} mode={} color={} brightness={}% speed={} channel={} scene={} vendor={} controller={} ({})",
        rcfg.enabled,
        rcfg.mode.as_str(),
        deeprust_core::rgb::format_hex_color(rcfg.primary_color),
        rcfg.brightness,
        rcfg.speed,
        ch_s,
        rcfg.active_scene.map(|s| s.as_str()).unwrap_or("none"),
        if st.connected { st.vendor.as_str() } else { "none" },
        if st.connected { &st.device_name } else { "disconnected" },
        if st.firmware.is_empty() { "-" } else { &st.firmware }
    ))
}

fn format_rgb_device_list(demo: bool) -> String {
    if demo {
        let ctrl = deeprust_core::RgbController::new(true);
        let st = ctrl.status();
        return format!(
            "{}  vendor={}  fw={}  headers={}",
            st.device_name,
            st.vendor.as_str(),
            if st.firmware.is_empty() {
                "-"
            } else {
                &st.firmware
            },
            st.argb_headers
        );
    }
    let rgb_devs = deeprust_core::list_rgb_devices();
    if rgb_devs.is_empty() {
        "No supported USB RGB controllers found (ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome).".to_string()
    } else {
        rgb_devs
            .into_iter()
            .map(|d| {
                format!(
                    "{}  {:04x}:{:04x}  vendor={}  fw={}  headers={}  path={}",
                    d.name,
                    d.vid,
                    d.pid,
                    d.vendor.as_str(),
                    if d.firmware.is_empty() {
                        "-"
                    } else {
                        &d.firmware
                    },
                    d.argb_headers,
                    d.path
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn main() {
    let opts = match parse_args() {
        Ok(Some(o)) => o,
        Ok(None) => return,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };

    if opts.mcp {
        mcp::run_stdio_mcp(opts.config_path, opts.demo, opts.pid_filter);
        return;
    }

    if opts.list_rgb {
        println!("{}", format_rgb_device_list(opts.demo));
        return;
    }

    if opts.has_rgb_flag() {
        match run_rgb_cli(&opts) {
            Ok(line) => println!("{line}"),
            Err((code, msg)) => {
                eprintln!("{msg}");
                std::process::exit(code);
            }
        }
        return;
    }

    if opts.toggle_power {
        send_ipc_action("TOGGLE_POWER");
        return;
    }

    if opts.next_mode {
        send_ipc_action("NEXT_MODE");
        return;
    }

    if opts.list_supported {
        for spec in deeprust_core::devices::KNOWN_DEVICES {
            println!(
                "{:04x}:{:04x}  {:<24}  proto={:<14}  {}",
                spec.vid,
                spec.pid,
                spec.name,
                spec.protocol.as_str(),
                spec.category
            );
        }
        return;
    }

    if opts.list {
        let devs = list_devices();
        if devs.is_empty() {
            println!("No DeepCool Digital HID devices found (VID 0x3633).");
        } else {
            for d in devs {
                println!(
                    "{}  {:04x}:{:04x}  proto={}  sn={}  path={}",
                    d.display_name(),
                    d.vid,
                    d.pid,
                    d.protocol.as_str(),
                    if d.serial.is_empty() { "-" } else { &d.serial },
                    d.path
                );
            }
        }
        return;
    }

    let mut cfg = Config::load_or_default(&opts.config_path);
    if let Some(m) = opts.mode {
        cfg.mode = m;
    }
    if let Some(ac) = opts.auto_cycle {
        cfg.auto_cycle = ac;
    }
    if let Some((cpu, gpu, psu)) = opts.cycle_modes {
        cfg.cycle_cpu = cpu;
        cfg.cycle_gpu = gpu;
        cfg.cycle_psu = psu;
    }
    if let Some(u) = opts.unit {
        cfg.unit = u;
    }
    if let Some(r) = opts.rotate_secs {
        cfg.rotate_interval = RotateInterval::parse_secs(r);
    }
    if let Some(p) = opts.poll_ms {
        cfg.poll_ms = p;
    }
    if let Some(f) = opts.fan_sensor {
        cfg.fan_sensor = f;
    }
    if let Some(sn) = opts.device_serial {
        cfg.device_serial = sn;
    }
    if let Some(w) = opts.psu_rated_w {
        cfg.psu_rated_w = w;
    }
    if let Some(b) = opts.blank_on_exit {
        cfg.blank_on_exit = b;
    }
    if opts.save {
        if let Err(e) = cfg.save(&opts.config_path) {
            eprintln!("failed to save config {}: {e}", opts.config_path.display());
            std::process::exit(1);
        }
    }
    let mut applied_high_priority = cfg.high_priority;
    if cfg.high_priority {
        apply_process_priority(true);
    }

    let mut collector = TelemetryCollector::new(opts.demo);
    if opts.dump_log {
        let devices = list_devices();
        let _ = collector.sample();
        if !opts.demo {
            thread::sleep(Duration::from_millis(200));
        }
        let mut snap = collector.sample();
        snap.apply_psu_rating(cfg.psu_rated_w);
        let proto = resolve_protocol(&devices, &cfg.device_serial, opts.pid_filter);
        let fan_rpm = snap.fan_rpm(&cfg.fan_sensor);
        let pkt = if cfg.screen_on {
            build_update_report_with_alert(
                proto,
                &snap,
                cfg.mode,
                cfg.unit,
                false,
                fan_rpm,
                cfg.crit_temp_c as f32,
            )
        } else {
            build_close_report(proto)
        };
        let last_pkt_hex = format_hex(&pkt[..active_frame_len(proto)]);
        print!(
            "{}",
            logger::format_diagnostic_report(
                env!("CARGO_PKG_VERSION"),
                &cfg,
                &devices,
                &snap,
                &last_pkt_hex,
                80
            )
        );
        return;
    }

    if opts.status {
        // Take a second sample after 250ms in live mode so CPU usage delta is non-zero.
        let mut s = if opts.demo {
            collector.sample()
        } else {
            let _ = collector.sample();
            thread::sleep(Duration::from_millis(250));
            collector.sample()
        };
        s.apply_psu_rating(cfg.psu_rated_w);
        let cpu_name_part = if s.cpu_name.trim().is_empty() {
            String::new()
        } else {
            format!(" ({})", s.cpu_name.trim())
        };
        let ram_speed_part = if s.ram_speed_mhz > 0 {
            format!(" {}MHz", s.ram_speed_mhz)
        } else {
            String::new()
        };
        println!(
            "source={} | CPU{} {:.0}C {:.0}% {:.0}W {:.0}MHz | GPU {:.0}C {:.0}% {:.0}W {:.0}MHz VRAM {}/{} MB | PSU {:.0}C {:.0}% {:.0}W {}RPM ({}) | RAM {:.0}% ({}/{} MB{}) | Disk I/O R {:.1} / W {:.1} MB/s | Net up {:.1} / down {:.1} KB/s",
            s.source_note,
            cpu_name_part,
            s.cpu_temp_c,
            s.cpu_usage_pct,
            s.cpu_power_w,
            s.cpu_clock_mhz,
            s.gpu_temp_c,
            s.gpu_usage_pct,
            s.gpu_power_w,
            s.gpu_clock_mhz,
            s.gpu_vram_used_mb,
            s.gpu_vram_total_mb,
            s.psu_temp_c,
            s.psu_usage_pct,
            s.psu_power_w,
            s.psu_fan_rpm,
            if s.psu_source.is_empty() { "est" } else { s.psu_source },
            s.ram_usage_pct,
            s.ram_used_mb,
            s.ram_total_mb,
            ram_speed_part,
            s.disk_read_mb_s,
            s.disk_write_mb_s,
            s.net_up_kb_s,
            s.net_down_kb_s
        );
        if s.needs_admin {
            println!("note: PawnIO module found but Administrator rights are required for CPU temp/power/fan RPM (or enable HWiNFO64 Shared Memory).");
        }
        if !s.fans.is_empty() {
            println!("fans:");
            for f in &s.fans {
                println!("  {} ({}) = {} RPM", f.id, f.label, f.rpm);
            }
        }
        return;
    }

    if opts.off {
        if opts.dry_run {
            let proto = resolve_protocol(&[], &cfg.device_serial, opts.pid_filter);
            let pkt = build_close_report(proto);
            if opts.packet_hex {
                println!(
                    "close [{}]: {}",
                    proto.as_str(),
                    format_hex(&pkt[..active_frame_len(proto)])
                );
            }
            eprintln!("deeprustd: dry-run (hardware untouched)");
            return;
        }
        match HidDeviceHandle::open_matching(&cfg.device_serial, opts.pid_filter) {
            Ok(mut dev) => {
                let pkt = build_close_report(dev.info.protocol);
                if opts.packet_hex {
                    println!(
                        "close [{}]: {}",
                        dev.info.protocol.as_str(),
                        format_hex(&pkt[..active_frame_len(dev.info.protocol)])
                    );
                }
                if let Err(e) = dev.write_report(&pkt) {
                    eprintln!("failed to send close report: {e}");
                    std::process::exit(1);
                }
            }
            Err(HidError::NotFound) if opts.demo => {
                let proto = resolve_protocol(&[], &cfg.device_serial, opts.pid_filter);
                let pkt = build_close_report(proto);
                if opts.packet_hex {
                    println!(
                        "close [{}]: {}",
                        proto.as_str(),
                        format_hex(&pkt[..active_frame_len(proto)])
                    );
                }
                eprintln!("deeprustd: no device found, demo dry-run (hardware untouched)");
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    install_signal_handlers();

    let discovered = list_devices();
    logger::log_info(&format!(
        "deeprustd {} starting (os={}, arch={}, demo={}, dry_run={}, once={})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        opts.demo,
        opts.dry_run,
        opts.once
    ));
    log_discovered_devices(&discovered);

    let mut device = if opts.dry_run {
        eprintln!("deeprustd: dry-run mode (HID hardware untouched)");
        None
    } else {
        let open_res = select_device(&discovered, &cfg.device_serial, opts.pid_filter)
            .cloned()
            .ok_or(HidError::NotFound)
            .and_then(HidDeviceHandle::open);
        match open_res {
            Ok(mut dev) => {
                if let Some(init_pkt) = build_init_report(dev.info.protocol) {
                    if let Err(e) = dev.write_report(&init_pkt) {
                        logger::log_warn(&format!("HID init write failed: {e}"));
                    }
                }
                eprintln!(
                    "deeprustd: connected {} ({:04x}:{:04x}, proto={}, path={})",
                    dev.info.display_name(),
                    dev.info.vid,
                    dev.info.pid,
                    dev.info.protocol.as_str(),
                    dev.info.path
                );
                logger::log_info(&format!(
                    "HID connected: {} ({:04x}:{:04x}, proto={}, path={})",
                    dev.info.display_name(),
                    dev.info.vid,
                    dev.info.pid,
                    dev.info.protocol.as_str(),
                    dev.info.path
                ));
                Some(dev)
            }
            Err(HidError::NotFound) if opts.demo => {
                eprintln!("deeprustd: no device found, running in demo dry-run mode");
                logger::log_info("HID not found; running in demo dry-run mode");
                None
            }
            Err(e) if opts.once && opts.packet_hex => {
                eprintln!("deeprustd: dry-run ({e})");
                logger::log_warn(&format!("HID open failed (dry-run once): {e}"));
                None
            }
            Err(e) => {
                logger::log_error(&format!("HID open failed: {e}"));
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
    };

    let shared_cfg = Arc::new(Mutex::new(cfg.clone()));
    let ipc_handle = if !opts.once {
        spawn_ipc_server(Arc::clone(&shared_cfg), opts.config_path.clone())
    } else {
        None
    };

    let mut last_packet = [0u8; deeprust_core::HID_REPORT_SIZE];
    let mut has_sent = false;
    let mut last_send = Instant::now();
    // CH270-DIGITAL auto-blanks if it receives no reports for several seconds.
    const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
    let mut cycle_state = DisplayCycleState::new(&cfg, Instant::now());
    let mut reconnect_at = Instant::now();

    // Warm up delta-based sensors (CPU usage / RAPL power) before sending first packet.
    let warmup = collector.sample();
    logger::log_info(&format!(
        "telemetry backend initialized: source={} psu_source={}",
        if warmup.source_note.is_empty() {
            "-"
        } else {
            warmup.source_note
        },
        if warmup.psu_source.is_empty() {
            "estimated"
        } else {
            warmup.psu_source
        }
    ));
    if !opts.demo {
        thread::sleep(Duration::from_millis(200));
    }

    while RUNNING.load(Ordering::Relaxed) {
        let cur_cfg = shared_cfg.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if cur_cfg.high_priority != applied_high_priority {
            apply_process_priority(cur_cfg.high_priority);
            applied_high_priority = cur_cfg.high_priority;
        }
        let mut snap = collector.sample();
        snap.apply_psu_rating(cur_cfg.psu_rated_w);
        let fan_rpm = snap.fan_rpm(&cur_cfg.fan_sensor);

        let proto = device
            .as_ref()
            .map(|d| d.info.protocol)
            .unwrap_or_else(|| resolve_protocol(&[], &cur_cfg.device_serial, opts.pid_filter));

        let (effective_mode, effective_alt) =
            cycle_state.step(&cur_cfg, proto, fan_rpm, Instant::now());
        let pkt = if cur_cfg.screen_on {
            build_update_report_with_alert(
                proto,
                &snap,
                effective_mode,
                cur_cfg.unit,
                effective_alt,
                fan_rpm,
                cur_cfg.crit_temp_c as f32,
            )
        } else {
            build_close_report(proto)
        };

        if opts.packet_hex {
            let active = active_frame_len(proto);
            println!(
                "{} [{}] {}",
                if cur_cfg.screen_on { "TX" } else { "OFF" },
                proto.as_str(),
                format_hex(&pkt[..active])
            );
        }

        if let Some(ref mut dev) = device {
            if !has_sent || pkt != last_packet || last_send.elapsed() >= KEEPALIVE_INTERVAL {
                match dev.write_report(&pkt) {
                    Ok(()) => {
                        last_packet = pkt;
                        has_sent = true;
                        last_send = Instant::now();
                    }
                    Err(e) => {
                        logger::log_error(&format!("HID write failed ({e}), will retry reconnect"));
                        eprintln!("HID write failed ({e}), will retry reconnect");
                        device = None;
                        has_sent = false;
                        reconnect_at = Instant::now() + Duration::from_secs(2);
                    }
                }
            }
        } else if !opts.once && !opts.demo && !opts.dry_run && Instant::now() >= reconnect_at {
            if let Ok(mut dev) =
                HidDeviceHandle::open_matching(&cur_cfg.device_serial, opts.pid_filter)
            {
                if let Some(init_pkt) = build_init_report(dev.info.protocol) {
                    if let Err(e) = dev.write_report(&init_pkt) {
                        logger::log_warn(&format!("HID init write failed on reconnect: {e}"));
                    }
                }
                eprintln!(
                    "deeprustd: reconnected {} ({})",
                    dev.info.display_name(),
                    dev.info.path
                );
                logger::log_info(&format!(
                    "HID reconnected: {} ({:04x}:{:04x}, proto={}, path={})",
                    dev.info.display_name(),
                    dev.info.vid,
                    dev.info.pid,
                    dev.info.protocol.as_str(),
                    dev.info.path
                ));
                device = Some(dev);
                has_sent = false;
            } else {
                reconnect_at = Instant::now() + Duration::from_secs(2);
            }
        }

        if opts.once {
            break;
        }

        let sleep_ms = cur_cfg.poll_ms.clamp(250, 10_000);
        let deadline = Instant::now() + Duration::from_millis(sleep_ms);
        while RUNNING.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            thread::sleep((deadline - now).min(Duration::from_millis(100)));
        }
    }

    if let Some(handle) = ipc_handle {
        let _ = handle.join();
    }

    let final_cfg = shared_cfg.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut blanked = false;
    if !opts.once && final_cfg.blank_on_exit {
        if let Some(ref mut dev) = device {
            match dev.write_report(&build_close_report(dev.info.protocol)) {
                Ok(()) => blanked = true,
                Err(e) => logger::log_warn(&format!("HID close write failed on exit: {e}")),
            }
        }
    }
    logger::log_info(&format!(
        "deeprustd shutting down (blank_on_exit={}, blanked={blanked})",
        final_cfg.blank_on_exit
    ));
    #[cfg(windows)]
    SHUTDOWN_DONE.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn os_args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn temp_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "deeprustd-test-{tag}-{}-{nanos}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn parse_cycle_modes_valid_and_invalid() {
        assert_eq!(parse_cycle_modes("cpu"), Ok((true, false, false)));
        assert_eq!(parse_cycle_modes("CPU, Psu"), Ok((true, false, true)));
        assert_eq!(parse_cycle_modes("gpu,psu,cpu"), Ok((true, true, true)));
        assert!(parse_cycle_modes("").is_err());
        assert!(parse_cycle_modes("   ").is_err());
        assert!(parse_cycle_modes("cpu,").is_err());
        assert!(parse_cycle_modes("cpu,ram").is_err());
    }

    #[test]
    fn parse_hex_pid_strict() {
        assert_eq!(parse_hex_pid("0x0016"), Ok(0x0016));
        assert_eq!(parse_hex_pid("0X1a"), Ok(0x001a));
        assert_eq!(parse_hex_pid("0016"), Ok(0x0016));
        assert_eq!(parse_hex_pid(" ffff "), Ok(0xffff));
        assert!(parse_hex_pid("").is_err());
        assert!(parse_hex_pid("0x").is_err());
        assert!(parse_hex_pid("0x0x16").is_err());
        assert!(parse_hex_pid("+0016").is_err());
        assert!(parse_hex_pid("0x+16").is_err());
        assert!(parse_hex_pid("0x10000").is_err());
        assert!(parse_hex_pid("0x00zz").is_err());
    }

    #[test]
    fn parse_args_validates_interval_blank_and_conflicts() {
        let o = parse_args_from(os_args(&[
            "--interval",
            "5",
            "--no-blank-on-exit",
            "--pid",
            "0x0016",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(o.rotate_secs, Some(5));
        assert_eq!(o.blank_on_exit, Some(false));
        assert_eq!(o.pid_filter, Some(0x0016));

        let o2 = parse_args_from(os_args(&["--blank-on-exit"]))
            .unwrap()
            .unwrap();
        assert_eq!(o2.blank_on_exit, Some(true));

        assert!(parse_args_from(os_args(&["--interval", "4"])).is_err());
        assert!(parse_args_from(os_args(&["--interval", "10"])).is_err());

        // Allowed flags with --mcp.
        assert!(parse_args_from(os_args(&[
            "--mcp", "--demo", "--pid", "0x0016", "--config", "a.toml"
        ]))
        .unwrap()
        .is_some());
        // Conflicting flags rejected.
        assert!(parse_args_from(os_args(&["--mcp", "--status"])).is_err());
        assert!(parse_args_from(os_args(&["--mcp", "--mode", "gpu"])).is_err());
        assert!(parse_args_from(os_args(&["--mcp", "--toggle-power"])).is_err());
        assert!(parse_args_from(os_args(&["--toggle-power", "--demo"])).is_err());
        assert!(parse_args_from(os_args(&["--next-mode", "--config", "x.toml"])).is_err());
        assert!(parse_args_from(os_args(&["--toggle-power", "--next-mode"])).is_err());
    }

    #[test]
    fn select_device_and_resolve_protocol_match_filters() {
        let devs = vec![
            DeviceInfo {
                path: "p1".to_string(),
                vid: DEEPCOOL_VID,
                pid: 0x0016,
                product: "CH270".to_string(),
                manufacturer: "DC".to_string(),
                serial: "SN-A".to_string(),
                protocol: ProtocolFamily::ChDigital06,
            },
            DeviceInfo {
                path: "p2".to_string(),
                vid: DEEPCOOL_VID,
                pid: 0x0001,
                product: "AK400".to_string(),
                manufacturer: "DC".to_string(),
                serial: "SN-B".to_string(),
                protocol: ProtocolFamily::AkClassic,
            },
        ];

        assert_eq!(
            select_device(&devs, "sn-b", None).map(|d| d.path.as_str()),
            Some("p2")
        );
        assert_eq!(
            select_device(&devs, "", Some(0x0001)).map(|d| d.path.as_str()),
            Some("p2")
        );
        assert!(select_device(&devs, "SN-A", Some(0x0001)).is_none());
        assert_eq!(
            resolve_protocol(&devs, "SN-B", None),
            ProtocolFamily::AkClassic
        );
        // Disconnected fallback uses catalog lookup by PID.
        assert_eq!(
            resolve_protocol(&[], "", Some(0x0001)),
            ProtocolFamily::AkClassic
        );
        assert_eq!(resolve_protocol(&[], "", None), ProtocolFamily::ChDigital06);
    }

    #[test]
    fn display_cycle_state_startup_toggle_and_ak_classic() {
        let base = Instant::now();
        let mut cfg = Config {
            mode: DisplayMode::Cpu,
            auto_cycle: true,
            cycle_cpu: false,
            cycle_gpu: true,
            cycle_psu: true,
            rotate_interval: RotateInterval::ThreeSec,
            ..Config::default()
        };

        // Disabled initial mode advances immediately on startup.
        let mut st = DisplayCycleState::new(&cfg, base);
        assert_eq!(st.cycle_mode, DisplayMode::Gpu);
        assert_eq!(
            st.step(&cfg, ProtocolFamily::ChDigital06, 1200, base),
            (DisplayMode::Gpu, false)
        );

        // Switching auto_cycle off resets alt_phase and adopts cfg.mode.
        cfg.cycle_cpu = true;
        cfg.mode = DisplayMode::Cpu;
        st.alt_phase = true;
        cfg.auto_cycle = false;
        assert_eq!(
            st.step(&cfg, ProtocolFamily::ChDigital06, 1200, base),
            (DisplayMode::Cpu, false)
        );
        assert!(!st.alt_phase);

        // AkClassic auto_cycle alternates temp (Cpu, false) and usage (Gpu, true).
        cfg.auto_cycle = true;
        let mut ak = DisplayCycleState::new(&cfg, base);
        assert_eq!(
            ak.step(&cfg, ProtocolFamily::AkClassic, 0, base),
            (DisplayMode::Cpu, false)
        );
        assert_eq!(
            ak.step(
                &cfg,
                ProtocolFamily::AkClassic,
                0,
                base + Duration::from_secs(3)
            ),
            (DisplayMode::Gpu, true)
        );
        assert_eq!(
            ak.step(
                &cfg,
                ProtocolFamily::AkClassic,
                0,
                base + Duration::from_secs(6)
            ),
            (DisplayMode::Cpu, false)
        );

        // All cycle modes disabled does not loop or panic.
        cfg.cycle_cpu = false;
        cfg.cycle_gpu = false;
        cfg.cycle_psu = false;
        let mut none_enabled = DisplayCycleState::new(&cfg, base);
        assert_eq!(
            none_enabled.step(
                &cfg,
                ProtocolFamily::ChDigital06,
                0,
                base + Duration::from_secs(10)
            ),
            (DisplayMode::Cpu, false)
        );
    }

    #[test]
    fn handle_ipc_command_and_save_error_reporting() {
        let cfg_path = temp_path("ipc");
        let _ = fs::remove_file(&cfg_path);
        let shared = Mutex::new(Config::default());
        let save_lock = Mutex::new(());

        let get_reply = handle_ipc_command("GET", &shared, &save_lock, &cfg_path);
        assert!(get_reply.starts_with("OK "));
        assert!(!is_ipc_error(&get_reply));

        let set_reply = handle_ipc_command(
            "SET auto_cycle=0 mode=gpu screen_on=0",
            &shared,
            &save_lock,
            &cfg_path,
        );
        assert!(set_reply.starts_with("OK screen_on=0 mode=gpu auto_cycle=0"));
        assert!(!Config::load_or_default(&cfg_path).screen_on);

        let tog_reply = handle_ipc_command("TOGGLE_POWER", &shared, &save_lock, &cfg_path);
        assert!(tog_reply.starts_with("OK screen_on=1"));

        let next_reply = handle_ipc_command("NEXT_MODE", &shared, &save_lock, &cfg_path);
        assert!(next_reply.starts_with("OK screen_on=1 mode=psu"));

        let save_reply = handle_ipc_command("SAVE", &shared, &save_lock, &cfg_path);
        assert_eq!(save_reply, "OK saved\n");

        let unk_reply = handle_ipc_command("BOGUS", &shared, &save_lock, &cfg_path);
        assert_eq!(unk_reply, "ERR unknown_command\n");
        assert!(is_ipc_error(&unk_reply));

        // Point config_path at an existing directory to force save failure deterministically.
        let dir_path = temp_path("ipc-dir");
        fs::create_dir_all(&dir_path).unwrap();
        let err_set = handle_ipc_command("SET unit=f", &shared, &save_lock, &dir_path);
        assert!(err_set.starts_with("ERR save_failed: "), "got {err_set}");
        assert!(is_ipc_error(&err_set));

        let err_tog = handle_ipc_command("TOGGLE_POWER", &shared, &save_lock, &dir_path);
        assert!(err_tog.starts_with("ERR save_failed: "), "got {err_tog}");

        let err_next = handle_ipc_command("NEXT_MODE", &shared, &save_lock, &dir_path);
        assert!(err_next.starts_with("ERR save_failed: "), "got {err_next}");

        let err_save = handle_ipc_command("SAVE", &shared, &save_lock, &dir_path);
        assert!(err_save.starts_with("ERR save_failed: "), "got {err_save}");

        let _ = fs::remove_file(&cfg_path);
        let _ = fs::remove_dir(&dir_path);
    }

    #[test]
    fn rgb_cli_parsing_ordering_paths_and_demo_safety() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("deeprustd-rgb-cli-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let cfg_str = cfg_path.to_str().unwrap();
        let rgb_path = dir.join("rgb.toml");

        // Default config path falls back to RgbConfig::default_path().
        let default_opts = parse_args_from(os_args(&["--rgb-status"]))
            .unwrap()
            .unwrap();
        assert!(default_opts.rgb_status);
        assert!(!default_opts.config_overridden);
        assert_eq!(
            resolve_rgb_config_path(&default_opts),
            deeprust_core::RgbConfig::default_path()
        );

        // Custom --config resolves rgb.toml alongside it.
        let custom_opts =
            parse_args_from(os_args(&["--config", cfg_str, "--rgb-status", "--demo"]))
                .unwrap()
                .unwrap();
        assert!(custom_opts.config_overridden);
        assert_eq!(resolve_rgb_config_path(&custom_opts), rgb_path);

        // Relative --config filename resolves alongside it in current directory.
        let rel_opts = parse_args_from(os_args(&["--config", "custom.toml", "--rgb-status"]))
            .unwrap()
            .unwrap();
        assert_eq!(
            resolve_rgb_config_path(&rel_opts),
            PathBuf::from("rgb.toml")
        );

        // --rgb-status in demo mode reports Demo ARGB Controller and vendor.
        let status_line = run_rgb_cli(&custom_opts).unwrap();
        assert!(
            status_line.contains("vendor=demo controller=Demo ARGB Controller (SIM-1.0)"),
            "unexpected status line: {status_line}"
        );
        assert!(!rgb_path.exists());

        // --list-rgb parsing, conflict checking, and demo output.
        let list_rgb_opts = parse_args_from(os_args(&["--list-rgb", "--demo"]))
            .unwrap()
            .unwrap();
        assert!(list_rgb_opts.list_rgb);
        let list_rgb_out = format_rgb_device_list(true);
        assert!(
            list_rgb_out.contains("Demo ARGB Controller") && list_rgb_out.contains("vendor=demo"),
            "unexpected --list-rgb output: {list_rgb_out}"
        );
        assert!(parse_args_from(os_args(&["--mcp", "--list-rgb"])).is_err());
        assert!(parse_args_from(os_args(&["--toggle-power", "--list-rgb"])).is_err());
        assert!(parse_args_from(os_args(&["--next-mode", "--list-rgb"])).is_err());

        // --rgb-on, --rgb-off, --rgb-mode, --rgb-color, --rgb-brightness, --rgb-speed,
        // --rgb-scene, --rgb-channel, and --rgb-save-mcu.
        let full_opts = parse_args_from(os_args(&[
            "--config",
            cfg_str,
            "--demo",
            "--rgb-scene",
            "game",
            "--rgb-on",
            "--rgb-mode",
            "temp_reactive",
            "--rgb-color",
            "#11AA22",
            "--rgb-brightness",
            "150",
            "--rgb-speed",
            "0",
            "--rgb-channel",
            "3",
            "--rgb-save-mcu",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(full_opts.rgb_scene, Some(deeprust_core::RgbSceneId::Game));
        assert!(full_opts.rgb_on);
        assert!(!full_opts.rgb_off);
        assert_eq!(
            full_opts.rgb_mode,
            Some(deeprust_core::RgbMode::TempReactive)
        );
        assert_eq!(full_opts.rgb_color, Some([0x11, 0xAA, 0x22]));
        assert_eq!(full_opts.rgb_brightness, Some(100));
        assert_eq!(full_opts.rgb_speed, Some(1));
        assert_eq!(full_opts.rgb_channel, Some(3));
        assert!(full_opts.rgb_save_mcu);

        let full_line = run_rgb_cli(&full_opts).unwrap();
        assert!(
            full_line.contains("enabled=true mode=temp_reactive color=#11AA22 brightness=100% speed=1 channel=3 scene=none"),
            "unexpected output: {full_line}"
        );
        // Demo mode MUST NOT create rgb.toml on disk.
        assert!(!rgb_path.exists());

        // Explicit --rgb-off wins over --rgb-mode static regardless of flag order.
        let off_mode_opts = parse_args_from(os_args(&[
            "--config",
            cfg_str,
            "--demo",
            "--rgb-off",
            "--rgb-mode",
            "static",
            "--rgb-channel",
            "0",
        ]))
        .unwrap()
        .unwrap();
        let off_line = run_rgb_cli(&off_mode_opts).unwrap();
        assert!(
            off_line.contains("enabled=false mode=static"),
            "expected enabled=false mode=static, got: {off_line}"
        );
        assert!(off_line.contains("channel=0"));
        assert!(!rgb_path.exists());

        // Channel "all" and scene alone.
        let scene_all_opts = parse_args_from(os_args(&[
            "--config",
            cfg_str,
            "--demo",
            "--rgb-scene",
            "night",
            "--rgb-channel",
            "all",
        ]))
        .unwrap()
        .unwrap();
        let scene_all_line = run_rgb_cli(&scene_all_opts).unwrap();
        assert!(
            scene_all_line.contains("channel=all scene=night"),
            "unexpected output: {scene_all_line}"
        );

        // Invalid RGB flag values rejected.
        let ch4_err = parse_args_from(os_args(&["--rgb-channel", "4"]))
            .err()
            .expect("--rgb-channel 4 must fail");
        assert!(ch4_err.contains("all|0..3"), "got {ch4_err}");
        let ch_bad_err = parse_args_from(os_args(&["--rgb-channel", "bad"]))
            .err()
            .expect("--rgb-channel bad must fail");
        assert!(ch_bad_err.contains("all|0..3"), "got {ch_bad_err}");
        assert!(parse_args_from(os_args(&["--rgb-mode", "invalid"])).is_err());
        assert!(parse_args_from(os_args(&["--rgb-color", "#GGGGGG"])).is_err());
        assert!(parse_args_from(os_args(&["--rgb-brightness", "nope"])).is_err());
        assert!(parse_args_from(os_args(&["--rgb-speed", "nope"])).is_err());
        assert!(parse_args_from(os_args(&["--rgb-scene", "party"])).is_err());

        // RGB flags conflict with --mcp, --toggle-power, and --next-mode.
        assert!(parse_args_from(os_args(&["--mcp", "--rgb-on"])).is_err());
        assert!(parse_args_from(os_args(&["--toggle-power", "--rgb-status"])).is_err());
        assert!(parse_args_from(os_args(&["--next-mode", "--rgb-off"])).is_err());

        // Also check direct apply_rgb_cli_options mutation for --rgb-on after --rgb-off.
        let mut rcfg = deeprust_core::RgbConfig {
            enabled: false,
            mode: deeprust_core::RgbMode::Breathing,
            ..deeprust_core::RgbConfig::default()
        };
        let on_opts = parse_args_from(os_args(&["--rgb-off", "--rgb-on"]))
            .unwrap()
            .unwrap();
        assert!(apply_rgb_cli_options(&mut rcfg, &on_opts));
        assert!(rcfg.enabled);

        let _ = fs::remove_dir(&dir);
    }
}
