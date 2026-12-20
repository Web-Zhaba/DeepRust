//! Zero-dependency rolling file logger and diagnostic report formatter.
//!
//! Writes compact single-line timestamped entries (`[unix_secs] [LEVEL] message`)
//! to `deeprust.log` with size-based rotation at 512 KiB to a single backup
//! (`deeprust.log.1`). All I/O errors are ignored so logging can never panic
//! or disrupt telemetry updates.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::devices::DeviceInfo;
use crate::telemetry::TelemetrySnapshot;

/// Maximum size of the active log file before rotating to `.1` (512 KiB).
pub const MAX_LOG_BYTES: u64 = 512 * 1024;

/// Initial tail read window (64 KiB) to respect daemon memory limits.
const TAIL_INITIAL_BYTES: u64 = 64 * 1024;

/// Upper bound on bytes read by [`read_tail_from`] (512 KiB).
const TAIL_MAX_BYTES: u64 = 512 * 1024;

static LOG_MUTEX: Mutex<()> = Mutex::new(());

/// Resolve the default per-user log file path (`deeprust.log`).
pub fn log_path() -> PathBuf {
    log_path_from_env(
        std::env::var_os("APPDATA"),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("XDG_STATE_HOME"),
        std::env::var_os("HOME"),
    )
}

fn log_path_from_env(
    appdata: Option<std::ffi::OsString>,
    xdg_config_home: Option<std::ffi::OsString>,
    xdg_state_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let _ = (xdg_config_home, xdg_state_home, home);
        if let Some(appdata) = appdata.filter(|v| !v.is_empty()) {
            return PathBuf::from(appdata).join("DeepRust").join("deeprust.log");
        }
        PathBuf::from("deeprust.log")
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = appdata;
        if let Some(xdg) = xdg_config_home
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
        {
            return xdg.join("deeprust").join("deeprust.log");
        }
        if let Some(state) = xdg_state_home
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
        {
            return state.join("deeprust").join("deeprust.log");
        }
        if let Some(home) = home.filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join(".config")
                .join("deeprust")
                .join("deeprust.log");
        }
        PathBuf::from("deeprust.log")
    }
}

/// Append an `INFO` line to the default log file.
pub fn log_info(msg: &str) {
    log_to_path(&log_path(), "INFO", msg);
}

/// Append a `WARN` line to the default log file.
pub fn log_warn(msg: &str) {
    log_to_path(&log_path(), "WARN", msg);
}

/// Append an `ERROR` line to the default log file.
pub fn log_error(msg: &str) {
    log_to_path(&log_path(), "ERROR", msg);
}

/// Append a timestamped log line to `path`, rotating to `<path>.1` when the
/// active file reaches [`MAX_LOG_BYTES`]. Never panics on I/O errors.
pub fn log_to_path(path: &Path, level: &str, msg: &str) {
    let _guard = LOG_MUTEX.lock().unwrap_or_else(|e| e.into_inner());

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }

    if let Ok(meta) = fs::metadata(path) {
        if meta.len() >= MAX_LOG_BYTES {
            rotate_file(path);
        }
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let level_clean = sanitize_log_field(level);
    let msg_clean = sanitize_log_field(msg);
    let line = format!("[{ts}] [{level_clean}] {msg_clean}\n");

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Read up to the last `max_lines` lines from the default log file.
pub fn read_tail(max_lines: usize) -> String {
    read_tail_from(&log_path(), max_lines)
}

/// Read up to the last `max_lines` lines from `path` using a bounded tail window.
/// Returns an empty string if the file does not exist or cannot be read.
pub fn read_tail_from(path: &Path, max_lines: usize) -> String {
    if max_lines == 0 {
        return String::new();
    }
    let Ok(mut file) = fs::File::open(path) else {
        return String::new();
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return String::new();
    };
    if file_len == 0 {
        return String::new();
    }

    let mut window = TAIL_INITIAL_BYTES.min(file_len).min(TAIL_MAX_BYTES);
    let (truncated, raw) = loop {
        let seek_res = if window >= file_len {
            file.seek(SeekFrom::Start(0))
        } else {
            file.seek(SeekFrom::End(-(window as i64)))
        };
        if seek_res.is_err() {
            return String::new();
        }
        let mut buf = Vec::with_capacity(window as usize);
        if Read::by_ref(&mut file)
            .take(window)
            .read_to_end(&mut buf)
            .is_err()
        {
            return String::new();
        }
        let truncated = window < file_len;
        let body = if truncated {
            buf.iter()
                .position(|&b| b == b'\n')
                .map(|idx| &buf[idx + 1..])
                .unwrap_or(&[])
        } else {
            &buf[..]
        };
        let line_count = body
            .split(|&b| b == b'\n')
            .filter(|s| !s.is_empty())
            .count();
        if line_count >= max_lines || !truncated || window >= TAIL_MAX_BYTES {
            break (truncated, buf);
        }
        window = (window * 2).min(file_len).min(TAIL_MAX_BYTES);
    };

    let slice = if truncated {
        raw.iter()
            .position(|&b| b == b'\n')
            .map(|idx| &raw[idx + 1..])
            .unwrap_or(&raw[..])
    } else {
        &raw[..]
    };
    let content = String::from_utf8_lossy(slice);
    let mut lines: Vec<&str> = content.lines().rev().take(max_lines).collect();
    lines.reverse();
    lines.join("\n")
}

/// Build a plain-text diagnostic report suitable for clipboard export or bug reports.
pub fn format_diagnostic_report(
    version: &str,
    cfg: &Config,
    devices: &[DeviceInfo],
    snap: &TelemetrySnapshot,
    last_packet_hex: &str,
    tail_lines: usize,
) -> String {
    format_diagnostic_report_with_log(
        version,
        cfg,
        devices,
        snap,
        last_packet_hex,
        tail_lines,
        &log_path(),
    )
}

/// Build a diagnostic report reading the log tail from `log_file`.
pub fn format_diagnostic_report_with_log(
    version: &str,
    cfg: &Config,
    devices: &[DeviceInfo],
    snap: &TelemetrySnapshot,
    last_packet_hex: &str,
    tail_lines: usize,
    log_file: &Path,
) -> String {
    let mut out = String::with_capacity(2048);

    let _ = writeln!(out, "=== DeepRust Diagnostic Report ===");
    let _ = writeln!(out, "Version: {}", sanitize_log_field(version));
    let _ = writeln!(
        out,
        "OS/Arch: {}/{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(
        out,
        "Log Path: {}",
        sanitize_log_field(&log_file.display().to_string())
    );

    let _ = writeln!(out, "\n[Config]");
    let _ = writeln!(
        out,
        "screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={}",
        cfg.screen_on,
        cfg.mode.as_str(),
        cfg.auto_cycle,
        cfg.unit.as_str(),
        cfg.rotate_interval.secs(),
        cfg.poll_ms
    );
    let _ = writeln!(
        out,
        "cycle_cpu={} cycle_gpu={} cycle_psu={} warn_temp_c={} crit_temp_c={}",
        cfg.cycle_cpu, cfg.cycle_gpu, cfg.cycle_psu, cfg.warn_temp_c, cfg.crit_temp_c
    );
    let _ = writeln!(
        out,
        "blank_on_sleep={} blank_on_lock={} blank_on_exit={} hotkeys_enabled={} psu_rated_w={}",
        cfg.blank_on_sleep,
        cfg.blank_on_lock,
        cfg.blank_on_exit,
        cfg.hotkeys_enabled,
        cfg.psu_rated_w
    );
    let _ = writeln!(
        out,
        "fan_sensor=\"{}\" device_serial=\"{}\" hide_to_tray={} high_priority={} compact_mode={} always_on_top={} theme={} language={}",
        sanitize_log_field(&cfg.fan_sensor),
        sanitize_log_field(&cfg.device_serial),
        cfg.hide_to_tray,
        cfg.high_priority,
        cfg.compact_mode,
        cfg.always_on_top,
        cfg.theme.as_str(),
        cfg.language.as_str()
    );

    let _ = writeln!(out, "\n[Devices ({})]", devices.len());
    if devices.is_empty() {
        let _ = writeln!(out, "  (none detected)");
    } else {
        for dev in devices {
            let serial = if dev.serial.is_empty() {
                "-"
            } else {
                dev.serial.as_str()
            };
            let _ = writeln!(
                out,
                "  {} VID={:04x} PID={:04x} serial={} protocol={} path={}",
                sanitize_log_field(dev.display_name()),
                dev.vid,
                dev.pid,
                sanitize_log_field(serial),
                dev.protocol.as_str(),
                sanitize_log_field(&dev.path)
            );
        }
    }

    let _ = writeln!(out, "\n[Telemetry]");
    let source = if snap.source_note.is_empty() {
        "-"
    } else {
        snap.source_note
    };
    let psu_src = if snap.psu_source.is_empty() {
        "-"
    } else {
        snap.psu_source
    };
    let _ = writeln!(
        out,
        "source={} psu_source={} needs_admin={}",
        sanitize_log_field(source),
        sanitize_log_field(psu_src),
        snap.needs_admin
    );
    let _ = writeln!(
        out,
        "CPU: temp={:.1}C usage={:.1}% power={:.1}W clock={:.0}MHz",
        snap.cpu_temp_c, snap.cpu_usage_pct, snap.cpu_power_w, snap.cpu_clock_mhz
    );
    let _ = writeln!(
        out,
        "GPU: temp={:.1}C usage={:.1}% power={:.1}W clock={:.0}MHz",
        snap.gpu_temp_c, snap.gpu_usage_pct, snap.gpu_power_w, snap.gpu_clock_mhz
    );
    let _ = writeln!(
        out,
        "PSU: temp={:.1}C usage={:.1}% power={:.1}W fan={}RPM",
        snap.psu_temp_c, snap.psu_usage_pct, snap.psu_power_w, snap.psu_fan_rpm
    );
    let _ = writeln!(
        out,
        "RAM: usage={:.1}% used={}MB total={}MB fans={}",
        snap.ram_usage_pct,
        snap.ram_used_mb,
        snap.ram_total_mb,
        snap.fans.len()
    );
    for fan in &snap.fans {
        let _ = writeln!(
            out,
            "  fan {} ({}): {} RPM",
            sanitize_log_field(&fan.id),
            sanitize_log_field(&fan.label),
            fan.rpm
        );
    }

    let _ = writeln!(out, "\n[Last TX Packet]");
    if last_packet_hex.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        let _ = writeln!(out, "  {}", sanitize_log_field(last_packet_hex));
    }

    let _ = writeln!(out, "\n[Log Tail (last {tail_lines} lines)]");
    let tail = read_tail_from(log_file, tail_lines);
    if tail.is_empty() {
        let _ = writeln!(out, "  (empty)");
    } else {
        let _ = writeln!(out, "{}", sanitize_multiline_field(&tail));
    }

    out
}

fn sanitize_log_field(s: &str) -> String {
    let trimmed = s.trim_end_matches(['\r', '\n']);
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_ascii_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn sanitize_multiline_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch == '\n' {
            out.push('\n');
        } else if ch.is_ascii_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn backup_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

fn rotate_file(path: &Path) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() < MAX_LOG_BYTES {
        return;
    }
    let backup = backup_path(path);
    if fs::rename(path, &backup).is_ok() {
        return;
    }
    let _ = fs::remove_file(&backup);
    if fs::rename(path, &backup).is_ok() {
        return;
    }
    if fs::copy(path, &backup).is_ok() {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::ProtocolFamily;
    use crate::telemetry::FanReading;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "deeprust-logger-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn write_and_read_tail() {
        let dir = unique_temp_dir("tail");
        let log = dir.join("deeprust.log");

        log_to_path(&log, "INFO", "first line");
        log_to_path(&log, "WARN", "second\nline");
        log_to_path(&log, "ERROR", "third line");

        let tail = read_tail_from(&log, 2);
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("[WARN] second line"));
        assert!(lines[1].contains("[ERROR] third line"));
        assert!(read_tail_from(&log, 0).is_empty());
        assert!(read_tail_from(&dir.join("missing.log"), 5).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_at_512_kib_and_overwrites_old_backup() {
        let dir = unique_temp_dir("rotate");
        let log = dir.join("deeprust.log");
        let bak = backup_path(&log);

        // Seed an old backup and an active log right at the threshold.
        fs::write(&bak, b"old backup").unwrap();
        let big = vec![b'x'; MAX_LOG_BYTES as usize];
        fs::write(&log, &big).unwrap();

        log_to_path(&log, "INFO", "after rotation");

        assert!(bak.exists());
        assert_eq!(fs::metadata(&bak).unwrap().len(), MAX_LOG_BYTES);

        let current = fs::read_to_string(&log).unwrap();
        assert!(current.contains("[INFO] after rotation"));
        assert!(current.len() < 128);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn diagnostic_report_contains_all_sections() {
        let dir = unique_temp_dir("diag");
        let log = dir.join("deeprust.log");
        log_to_path(&log, "INFO\x1b[31m", "isolated\x1b[0m\nentry");

        let cfg = Config {
            warn_temp_c: 72,
            crit_temp_c: 86,
            fan_sensor: "fan\x1b[33m\n1".to_string(),
            ..Config::default()
        };
        let devices = vec![DeviceInfo {
            path: "/dev/hidraw0".to_string(),
            vid: 0x3633,
            pid: 0x0016,
            product: "CH270-DIGITAL".to_string(),
            manufacturer: "DeepCool".to_string(),
            serial: "ABC123".to_string(),
            protocol: ProtocolFamily::ChDigital06,
        }];
        let snap = TelemetrySnapshot {
            cpu_temp_c: 61.5,
            cpu_usage_pct: 33.0,
            cpu_power_w: 75.0,
            cpu_clock_mhz: 4800.0,
            gpu_temp_c: 50.0,
            gpu_usage_pct: 22.0,
            gpu_power_w: 120.0,
            gpu_clock_mhz: 2300.0,
            psu_power_w: 240.0,
            psu_temp_c: 37.0,
            psu_usage_pct: 32.0,
            psu_fan_rpm: 750,
            psu_source: "estimated",
            ram_usage_pct: 48.0,
            ram_used_mb: 16000,
            ram_total_mb: 32768,
            fans: vec![FanReading {
                id: "nct6799/fan1".to_string(),
                label: "CPU Fan".to_string(),
                rpm: 1200,
            }],
            source_note: "hwmon+nvml",
            needs_admin: false,
            ..Default::default()
        };

        let report = format_diagnostic_report_with_log(
            "1.2.3",
            &cfg,
            &devices,
            &snap,
            "10 68 01 06",
            10,
            &log,
        );
        assert!(report.contains("Version: 1.2.3"));
        assert!(report.contains(std::env::consts::OS));
        assert!(report.contains(std::env::consts::ARCH));
        assert!(report.contains("warn_temp_c=72 crit_temp_c=86"));
        assert!(
            report.contains("CH270-DIGITAL VID=3633 PID=0016 serial=ABC123 protocol=ch-digital-06")
        );
        assert!(report.contains("source=hwmon+nvml psu_source=estimated"));
        assert!(report.contains("10 68 01 06"));
        assert!(report.contains("[Log Tail (last 10 lines)]"));
        assert!(report.contains("isolated [0m entry"));
        assert!(!report.contains('\x1b'));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotate_preserves_active_log_when_backup_cannot_be_replaced() {
        let dir = unique_temp_dir("rotate-fail");
        let log = dir.join("deeprust.log");
        let bak = backup_path(&log);

        // Create a directory at the backup path so rename/remove_file/copy all fail.
        fs::create_dir_all(&bak).unwrap();
        let big = vec![b'z'; MAX_LOG_BYTES as usize + 16];
        fs::write(&log, &big).unwrap();

        rotate_file(&log);

        assert!(log.exists());
        assert_eq!(fs::metadata(&log).unwrap().len(), big.len() as u64);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotate_rechecks_file_size_before_rotating() {
        let dir = unique_temp_dir("rotate-small");
        let log = dir.join("deeprust.log");
        let bak = backup_path(&log);
        fs::write(&log, b"small log").unwrap();

        rotate_file(&log);

        assert!(log.exists());
        assert!(!bak.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_tail_is_bounded_and_handles_invalid_utf8() {
        let dir = unique_temp_dir("bounded-tail");
        let log = dir.join("deeprust.log");
        let mut data = Vec::with_capacity(200 * 1024);
        for i in 0..4000u32 {
            let _ = std::io::Write::write_fmt(
                &mut data,
                format_args!("line-{i:04}-payload-0123456789abcdef\n"),
            );
        }
        data.extend_from_slice(b"bad-utf8-\xff\xfe-final\n");
        fs::write(&log, &data).unwrap();

        let tail = read_tail_from(&log, 3);
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("line-3998-"));
        assert!(lines[1].starts_with("line-3999-"));
        assert!(lines[2].contains("bad-utf8-"));
        assert!(lines[2].contains('\u{FFFD}'));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_path_ignores_empty_and_relative_env() {
        let empty = Some(std::ffi::OsString::from(""));
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                log_path_from_env(empty, None, None, None),
                PathBuf::from("deeprust.log")
            );
            assert_eq!(
                log_path_from_env(Some(std::ffi::OsString::from(r"C:\App")), None, None, None),
                PathBuf::from(r"C:\App")
                    .join("DeepRust")
                    .join("deeprust.log")
            );
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert_eq!(
                log_path_from_env(
                    None,
                    Some(std::ffi::OsString::from("rel/cfg")),
                    Some(std::ffi::OsString::from("rel/state")),
                    Some(std::ffi::OsString::from("/home/alice")),
                ),
                PathBuf::from("/home/alice/.config/deeprust/deeprust.log")
            );
            assert_eq!(
                log_path_from_env(
                    None,
                    empty.clone(),
                    Some(std::ffi::OsString::from("/xdg/state")),
                    Some(std::ffi::OsString::from("/home/alice")),
                ),
                PathBuf::from("/xdg/state/deeprust/deeprust.log")
            );
            assert_eq!(
                log_path_from_env(None, empty.clone(), empty.clone(), empty),
                PathBuf::from("deeprust.log")
            );
        }
    }
}
