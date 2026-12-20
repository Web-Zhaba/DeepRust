//! `deeprustd` — Ultra-lightweight CLI and background daemon for DeepCool Digital displays.
//!
//! Designed for near-zero RAM (~1.5–3 MB RSS on Linux), instant startup (<10 ms),
//! and near-zero CPU (<0.05%) with zero external runtime dependencies.

mod mcp;

use deeprust_core::config::{Config, DisplayMode, RotateInterval, TempUnit};
use deeprust_core::hid::{list_devices, HidDeviceHandle, HidError};
use deeprust_core::ipc;
use deeprust_core::logger;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_init_report, build_update_report_with_alert,
    format_hex,
};
use deeprust_core::telemetry::TelemetryCollector;
use std::env;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

static RUNNING: AtomicBool = AtomicBool::new(true);

#[cfg(unix)]
extern "C" fn handle_signal(_sig: i32) {
    RUNNING.store(false, Ordering::Relaxed);
}

#[cfg(unix)]
fn install_signal_handlers() {
    extern "C" {
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    unsafe {
        signal(2, handle_signal); // SIGINT
        signal(15, handle_signal); // SIGTERM
    }
}

#[cfg(windows)]
fn install_signal_handlers() {
    extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    extern "system" fn ctrl_handler(_ctrl_type: u32) -> i32 {
        RUNNING.store(false, Ordering::Relaxed);
        1
    }
    unsafe {
        SetConsoleCtrlHandler(ctrl_handler, 1);
    }
}

#[cfg(not(any(unix, windows)))]
fn install_signal_handlers() {}

struct CliOptions {
    config_path: PathBuf,
    list: bool,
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
}

fn parse_cycle_modes(csv: &str) -> Result<(bool, bool, bool), String> {
    let trimmed = csv.trim();
    if trimmed.is_empty() {
        return Err("empty value for --cycle-modes (expected comma-separated cpu,gpu,psu)".to_string());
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

fn parse_args() -> Result<Option<CliOptions>, String> {
    let mut opts = CliOptions {
        config_path: Config::default_path(),
        list: false,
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
    };

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("deeprustd {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--list" => opts.list = true,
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
            "--cycle-modes" => {
                let v = args.next().ok_or("missing csv after --cycle-modes")?;
                opts.cycle_modes = Some(parse_cycle_modes(&v)?);
            }
            "--config" => {
                let p = args.next().ok_or("missing path after --config")?;
                opts.config_path = PathBuf::from(p);
            }
            "--auto" => opts.auto_cycle = Some(true),
            "--mode" => {
                let v = args.next().ok_or("missing value after --mode")?;
                if v.trim().eq_ignore_ascii_case("auto") {
                    opts.auto_cycle = Some(true);
                } else {
                    opts.mode = Some(
                        DisplayMode::parse(&v).ok_or("expected cpu, gpu, psu, or auto")?,
                    );
                    opts.auto_cycle = Some(false);
                }
            }
            "--unit" => {
                let v = args.next().ok_or("missing value after --unit")?;
                opts.unit = Some(TempUnit::parse(&v).ok_or("expected c or f")?);
            }
            "--interval" => {
                let v = args.next().ok_or("missing seconds after --interval")?;
                let n = v.parse::<u64>().map_err(|_| "invalid --interval number")?;
                opts.rotate_secs = Some(n);
            }
            "--poll-ms" => {
                let v = args.next().ok_or("missing ms after --poll-ms")?;
                let n = v.parse::<u64>().map_err(|_| "invalid --poll-ms number")?;
                opts.poll_ms = Some(n.clamp(250, 10_000));
            }
            "--fan" => {
                let v = args.next().ok_or("missing sensor id after --fan")?;
                opts.fan_sensor = Some(v);
            }
            "--device-sn" => {
                let v = args.next().ok_or("missing serial after --device-sn")?;
                opts.device_serial = Some(v);
            }
            "--psu-watts" => {
                let v = args.next().ok_or("missing wattage after --psu-watts")?;
                let w = v.parse::<u16>().map_err(|_| "invalid --psu-watts value (expected e.g. 750)")?;
                opts.psu_rated_w = Some(w);
            }
            "--pid" => {
                let v = args.next().ok_or("missing hex PID after --pid")?;
                let trimmed = v.trim_start_matches("0x").trim_start_matches("0X");
                let pid = u16::from_str_radix(trimmed, 16)
                    .map_err(|_| "invalid hex PID (expected e.g. 0x0016)")?;
                opts.pid_filter = Some(pid);
            }
            other => return Err(format!("unknown argument: {other} (try --help)")),
        }
    }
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
         \t--list-supported       Print known DeepCool Digital USB PID catalog & protocols\n\
         \t--status               Print current telemetry snapshot & discovered fans\n\
         \t--dump-log             Print diagnostic report (devices, sensors, packet, log tail)\n\
         \t--mode <cpu|gpu|psu|auto> Select display mode (auto cycles enabled modes)\n\
         \t--auto                 Auto-cycle enabled modes every --interval seconds\n\
         \t--cycle-modes <csv>    Modes included in auto-cycle (e.g. cpu,gpu,psu)\n\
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
         \t--config <path>        Override config file path\n\
         \t--save                 Persist CLI options into config file\n\
         \t-V, --version          Print version\n\
         \t-h, --help             Print this help",
        env!("CARGO_PKG_VERSION")
    );
}

#[cfg(target_os = "linux")]
fn spawn_ipc_server(shared: Arc<Mutex<Config>>, config_path: PathBuf) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path = ipc::socket_path();
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else {
        return;
    };
    let _ = listener.set_nonblocking(true);

    thread::spawn(move || {
        while RUNNING.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                    let mut line = String::new();
                    if let Ok(mut reader) = stream.try_clone().map(BufReader::new) {
                        if reader.read_line(&mut line).is_ok() {
                            let cmd = line.trim();
                            let reply = if cmd == "GET" {
                                let cfg = shared.lock().unwrap();
                                ipc::format_state_reply(&cfg)
                            } else if let Some(rest) = cmd.strip_prefix("SET ") {
                                let mut cfg = shared.lock().unwrap();
                                if ipc::apply_set_command(&mut cfg, rest) {
                                    if let Err(e) = cfg.save(&config_path) {
                                        logger::log_warn(&format!("IPC SET save failed: {e}"));
                                    }
                                    logger::log_info(&format!(
                                        "IPC SET applied: screen_on={} mode={} auto_cycle={} unit={}",
                                        cfg.screen_on,
                                        cfg.mode.as_str(),
                                        cfg.auto_cycle,
                                        cfg.unit.as_str()
                                    ));
                                }
                                ipc::format_state_reply(&cfg)
                            } else if matches!(cmd, "TOGGLE_POWER" | "NEXT_MODE") {
                                let mut cfg = shared.lock().unwrap();
                                if ipc::apply_action_command(&mut cfg, cmd) {
                                    if let Err(e) = cfg.save(&config_path) {
                                        logger::log_warn(&format!("IPC {cmd} save failed: {e}"));
                                    }
                                    logger::log_info(&format!(
                                        "IPC {cmd}: screen_on={} mode={} auto_cycle={}",
                                        cfg.screen_on,
                                        cfg.mode.as_str(),
                                        cfg.auto_cycle
                                    ));
                                }
                                ipc::format_state_reply(&cfg)
                            } else if cmd == "SAVE" {
                                let cfg = shared.lock().unwrap();
                                match cfg.save(&config_path) {
                                    Ok(()) => "OK saved\n".to_string(),
                                    Err(e) => format!("ERR {e}\n"),
                                }
                            } else {
                                "ERR unknown_command\n".to_string()
                            };
                            let _ = stream.write_all(reply.as_bytes());
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(120));
                }
                Err(_) => break,
            }
        }
        let _ = std::fs::remove_file(&path);
    });
}

#[cfg(not(target_os = "linux"))]
fn spawn_ipc_server(_shared: Arc<Mutex<Config>>, _config_path: PathBuf) {}

fn send_ipc_action(cmd: &str) {
    match ipc::send_command(cmd) {
        Some(reply) => {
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
        mcp::run_stdio_mcp(opts.config_path, opts.demo);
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
    if cfg.high_priority {
        #[cfg(target_os = "windows")]
        {
            extern "system" {
                fn GetCurrentProcess() -> isize;
                fn SetPriorityClass(process: isize, class: u32) -> i32;
            }
            unsafe {
                let _ = SetPriorityClass(GetCurrentProcess(), 0x0000_8000);
            }
        }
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
        let proto = devices
            .first()
            .map(|d| d.protocol)
            .unwrap_or(deeprust_core::ProtocolFamily::ChDigital06);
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
        // Take a second sample after 250ms so CPU usage delta is non-zero.
        let _ = collector.sample();
        thread::sleep(Duration::from_millis(250));
        let mut s = collector.sample();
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
            let proto = deeprust_core::ProtocolFamily::ChDigital06;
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
            Err(e) if opts.demo && opts.packet_hex => {
                let proto = deeprust_core::ProtocolFamily::ChDigital06;
                let pkt = build_close_report(proto);
                println!(
                    "close [{}]: {}",
                    proto.as_str(),
                    format_hex(&pkt[..active_frame_len(proto)])
                );
                eprintln!("(dry-run: {e})");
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
        match HidDeviceHandle::open_matching(&cfg.device_serial, opts.pid_filter) {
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
    if !opts.once {
        spawn_ipc_server(Arc::clone(&shared_cfg), opts.config_path.clone());
    }

    let mut last_packet = [0u8; deeprust_core::HID_REPORT_SIZE];
    let mut has_sent = false;
    let mut last_send = Instant::now();
    // CH270-DIGITAL auto-blanks if it receives no reports for several seconds.
    const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
    let mut cycle_mode = cfg.mode;
    let mut alt_phase = false;
    let mut last_rotate = Instant::now();
    let mut reconnect_at = Instant::now();

    // Warm up delta-based sensors (CPU usage / RAPL power) before sending first packet.
    let warmup = collector.sample();
    logger::log_info(&format!(
        "telemetry backend initialized: source={} psu_source={}",
        if warmup.source_note.is_empty() { "-" } else { warmup.source_note },
        if warmup.psu_source.is_empty() { "estimated" } else { warmup.psu_source }
    ));
    if opts.once && !opts.demo {
        thread::sleep(Duration::from_millis(200));
    }

    while RUNNING.load(Ordering::Relaxed) {
        let cur_cfg = shared_cfg.lock().unwrap().clone();
        let mut snap = collector.sample();
        snap.apply_psu_rating(cur_cfg.psu_rated_w);
        let fan_rpm = snap.fan_rpm(&cur_cfg.fan_sensor);

        let rot = Duration::from_secs(cur_cfg.rotate_interval.secs());
        if cur_cfg.auto_cycle {
            if last_rotate.elapsed() >= rot {
                if cycle_mode == DisplayMode::Cpu && !alt_phase && fan_rpm > 0 {
                    alt_phase = true;
                } else {
                    alt_phase = false;
                    cycle_mode = cur_cfg.next_cycle_mode(cycle_mode);
                }
                last_rotate = Instant::now();
            }
        } else {
            cycle_mode = cur_cfg.mode;
            if last_rotate.elapsed() >= rot {
                alt_phase = !alt_phase;
                last_rotate = Instant::now();
            }
        }

        let proto = device
            .as_ref()
            .map(|d| d.info.protocol)
            .unwrap_or(deeprust_core::ProtocolFamily::ChDigital06);

        let effective_alt = if cycle_mode == DisplayMode::Cpu && fan_rpm == 0 {
            false
        } else {
            alt_phase
        };
        let pkt = if cur_cfg.screen_on {
            build_update_report_with_alert(
                proto,
                &snap,
                cycle_mode,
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
        } else if !opts.demo && !opts.dry_run && Instant::now() >= reconnect_at {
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

    let final_cfg = shared_cfg.lock().unwrap().clone();
    let mut blanked = false;
    if final_cfg.blank_on_exit {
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
}

#[cfg(test)]
mod tests {
    use super::parse_cycle_modes;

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
}
