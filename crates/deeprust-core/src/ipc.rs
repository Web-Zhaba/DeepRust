//! Minimal plain-text Unix domain socket IPC between `deeprustd` and `deeprust-gui`.
//!
//! Uses zero external dependencies and < 1 KB of buffer memory per command.
//! Socket path: `$XDG_RUNTIME_DIR/deeprust.sock` (fallback: `/tmp/deeprust-<uid>/deeprust.sock`).

use crate::config::{Config, DisplayMode, RotateInterval, TempUnit};
use std::io;
use std::path::{Path, PathBuf};

/// Maximum bytes accepted from an IPC reply.
pub const MAX_IPC_REPLY: usize = 8192;

/// Maximum decoded length (in bytes) accepted for `fan_sensor` over IPC.
const MAX_FAN_SENSOR_LEN: usize = 256;

/// Default IPC socket path on Linux.
pub fn socket_path() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
            let p = PathBuf::from(rt);
            if !p.as_os_str().is_empty() && p.is_absolute() {
                return p.join("deeprust.sock");
            }
        }
        let uid = current_euid();
        PathBuf::from(format!("/tmp/deeprust-{uid}/deeprust.sock"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        PathBuf::from("deeprust.sock")
    }
}

/// Ensure the parent directory for `path` exists with safe ownership and `0o700` permissions.
pub fn ensure_socket_parent_dir(path: &Path) -> io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        use std::fs::DirBuilder;
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

        let meta = match std::fs::symlink_metadata(parent) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match DirBuilder::new().recursive(true).mode(0o700).create(parent) {
                    Ok(()) => {}
                    Err(ce) if ce.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(ce) => return Err(ce),
                }
                std::fs::symlink_metadata(parent)?
            }
            Err(e) => return Err(e),
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "socket parent path is not a regular directory",
            ));
        }
        if meta.uid() != current_euid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "socket parent directory is not owned by current user",
            ));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::fs::create_dir_all(parent)
    }
}

#[cfg(target_os = "linux")]
fn current_euid() -> u32 {
    extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() }
}

/// Percent-encode an IPC value (`%`, whitespace, and ASCII control bytes).
pub fn encode_ipc_value(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    let mut utf8_buf = [0u8; 4];
    for ch in s.chars() {
        if ch == '%' || ch == ' ' || ch.is_ascii_control() || ch.is_whitespace() {
            for &b in ch.encode_utf8(&mut utf8_buf).as_bytes() {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Percent-decode an IPC value produced by [`encode_ipc_value`].
pub fn decode_ipc_value(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Apply a `SET key=val ...` command line to `cfg`. Returns `true` if anything changed.
pub fn apply_set_command(cfg: &mut Config, args: &str) -> bool {
    let mut changed = false;
    let mut warn_temp_c = cfg.warn_temp_c;
    let mut crit_temp_c = cfg.crit_temp_c;
    for pair in args.split_whitespace() {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "screen_on" => changed |= set_bool(&mut cfg.screen_on, v),
            "mode" => {
                if v.eq_ignore_ascii_case("auto") {
                    if !cfg.auto_cycle {
                        cfg.auto_cycle = true;
                        changed = true;
                    }
                } else if let Some(m) = DisplayMode::parse(v) {
                    if cfg.mode != m {
                        cfg.mode = m;
                        changed = true;
                    }
                }
            }
            "auto_cycle" => changed |= set_bool(&mut cfg.auto_cycle, v),
            "unit" => {
                if let Some(u) = TempUnit::parse(v) {
                    if cfg.unit != u {
                        cfg.unit = u;
                        changed = true;
                    }
                }
            }
            "rotate_secs" => {
                if let Ok(n) = v.parse::<u64>() {
                    let r = RotateInterval::parse_secs(n);
                    if cfg.rotate_interval != r {
                        cfg.rotate_interval = r;
                        changed = true;
                    }
                }
            }
            "poll_ms" => {
                if let Ok(n) = v.parse::<u64>() {
                    let clamped = n.clamp(250, 10_000);
                    if cfg.poll_ms != clamped {
                        cfg.poll_ms = clamped;
                        changed = true;
                    }
                }
            }
            "fan_sensor" => {
                if v.len() <= MAX_FAN_SENSOR_LEN * 3 {
                    let dec = decode_ipc_value(v);
                    if dec.len() <= MAX_FAN_SENSOR_LEN && cfg.fan_sensor != dec {
                        cfg.fan_sensor = dec;
                        changed = true;
                    }
                }
            }
            "psu_rated_w" => {
                if let Ok(w) = v.parse::<u16>() {
                    if cfg.psu_rated_w != w {
                        cfg.psu_rated_w = w;
                        changed = true;
                    }
                }
            }
            "hide_to_tray" => changed |= set_bool(&mut cfg.hide_to_tray, v),
            "show_tray_icon" => changed |= set_bool(&mut cfg.show_tray_icon, v),
            "high_priority" => changed |= set_bool(&mut cfg.high_priority, v),
            "warn_temp_c" => {
                if let Ok(n) = v.parse::<u32>() {
                    warn_temp_c = n.clamp(40, 110) as u8;
                }
            }
            "crit_temp_c" => {
                if let Ok(n) = v.parse::<u32>() {
                    crit_temp_c = n.clamp(45, 115) as u8;
                }
            }
            "blank_on_sleep" => changed |= set_bool(&mut cfg.blank_on_sleep, v),
            "blank_on_lock" => changed |= set_bool(&mut cfg.blank_on_lock, v),
            "blank_on_exit" => changed |= set_bool(&mut cfg.blank_on_exit, v),
            "cycle_cpu" => changed |= set_bool(&mut cfg.cycle_cpu, v),
            "cycle_gpu" => changed |= set_bool(&mut cfg.cycle_gpu, v),
            "cycle_psu" => changed |= set_bool(&mut cfg.cycle_psu, v),
            "hotkeys_enabled" => changed |= set_bool(&mut cfg.hotkeys_enabled, v),
            _ => {}
        }
    }
    crit_temp_c = crit_temp_c.max(warn_temp_c);
    if cfg.warn_temp_c != warn_temp_c {
        cfg.warn_temp_c = warn_temp_c;
        changed = true;
    }
    if cfg.crit_temp_c != crit_temp_c {
        cfg.crit_temp_c = crit_temp_c;
        changed = true;
    }
    changed
}

/// Apply a discrete action command (`TOGGLE_POWER`, `NEXT_MODE`) to `cfg`.
/// Returns `true` if the command was recognized and applied.
pub fn apply_action_command(cfg: &mut Config, cmd: &str) -> bool {
    match cmd.trim() {
        "TOGGLE_POWER" => {
            cfg.screen_on = !cfg.screen_on;
            true
        }
        "NEXT_MODE" => {
            if cfg.auto_cycle {
                cfg.auto_cycle = false;
                cfg.mode = DisplayMode::Cpu;
            } else {
                match cfg.mode {
                    DisplayMode::Cpu => cfg.mode = DisplayMode::Gpu,
                    DisplayMode::Gpu => cfg.mode = DisplayMode::Psu,
                    DisplayMode::Psu => cfg.auto_cycle = true,
                }
            }
            true
        }
        _ => false,
    }
}

fn set_bool(target: &mut bool, v: &str) -> bool {
    let on = match v.to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => true,
        "0" | "false" | "off" | "no" => false,
        _ => return false,
    };
    if *target != on {
        *target = on;
        true
    } else {
        false
    }
}

/// Format config state for a `GET` IPC reply.
pub fn format_state_reply(cfg: &Config) -> String {
    format!(
        "OK screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={} fan_sensor={} psu_rated_w={} warn_temp_c={} crit_temp_c={} blank_on_sleep={} blank_on_lock={} blank_on_exit={} cycle_cpu={} cycle_gpu={} cycle_psu={} hotkeys_enabled={} hide_to_tray={} show_tray_icon={} high_priority={}\n",
        u8::from(cfg.screen_on),
        cfg.mode.as_str(),
        u8::from(cfg.auto_cycle),
        cfg.unit.as_str(),
        cfg.rotate_interval.secs(),
        cfg.poll_ms,
        encode_ipc_value(&cfg.fan_sensor),
        cfg.psu_rated_w,
        cfg.warn_temp_c,
        cfg.crit_temp_c,
        u8::from(cfg.blank_on_sleep),
        u8::from(cfg.blank_on_lock),
        u8::from(cfg.blank_on_exit),
        u8::from(cfg.cycle_cpu),
        u8::from(cfg.cycle_gpu),
        u8::from(cfg.cycle_psu),
        u8::from(cfg.hotkeys_enabled),
        u8::from(cfg.hide_to_tray),
        u8::from(cfg.show_tray_icon),
        u8::from(cfg.high_priority),
    )
}

/// Try sending a `SET` command to a running Linux `deeprustd` daemon.
#[cfg(target_os = "linux")]
pub fn send_command(cmd: &str) -> Option<String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let mut stream = UnixStream::connect(socket_path()).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    stream.write_all(cmd.as_bytes()).ok()?;
    if !cmd.ends_with('\n') {
        stream.write_all(b"\n").ok()?;
    }
    let mut reply = Vec::new();
    let mut limited = stream.take(MAX_IPC_REPLY as u64);
    let mut chunk = [0u8; 512];
    loop {
        match limited.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                reply.extend_from_slice(&chunk[..n]);
                if chunk[..n].contains(&b'\n') {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if !reply.is_empty()
                    && matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
            {
                break;
            }
            Err(_) => return None,
        }
    }
    if reply.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&reply).into_owned())
}

#[cfg(not(target_os = "linux"))]
pub fn send_command(_cmd: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_set_and_format() {
        let mut cfg = Config::default();
        assert!(apply_set_command(
            &mut cfg,
            "screen_on=0 mode=gpu unit=f rotate_secs=7 poll_ms=500 fan_sensor=nct/fan1"
        ));
        assert!(!cfg.screen_on);
        assert_eq!(cfg.mode, DisplayMode::Gpu);
        assert_eq!(cfg.unit, TempUnit::Fahrenheit);
        assert_eq!(cfg.rotate_interval, RotateInterval::SevenSec);
        assert_eq!(cfg.poll_ms, 500);
        assert_eq!(cfg.fan_sensor, "nct/fan1");
        let rep = format_state_reply(&cfg);
        assert!(rep
            .starts_with("OK screen_on=0 mode=gpu auto_cycle=1 unit=f rotate_secs=7 poll_ms=500"));
    }

    #[test]
    fn ipc_set_extended_fields_and_clamp() {
        let mut cfg = Config::default();
        assert!(apply_set_command(
            &mut cfg,
            "warn_temp_c=95 crit_temp_c=80 blank_on_sleep=0 blank_on_lock=1 blank_on_exit=1 cycle_cpu=0 cycle_gpu=1 cycle_psu=0 hotkeys_enabled=0"
        ));
        assert_eq!(cfg.warn_temp_c, 95);
        assert_eq!(cfg.crit_temp_c, 95);
        assert!(!cfg.blank_on_sleep);
        assert!(cfg.blank_on_lock);
        assert!(cfg.blank_on_exit);
        assert!(!cfg.cycle_cpu);
        assert!(cfg.cycle_gpu);
        assert!(!cfg.cycle_psu);
        assert!(!cfg.hotkeys_enabled);

        assert!(!apply_set_command(
            &mut cfg,
            "warn_temp_c=95 crit_temp_c=80"
        ));

        let rep = format_state_reply(&cfg);
        assert!(rep.contains("warn_temp_c=95 crit_temp_c=95"));
        assert!(rep.contains("blank_on_sleep=0 blank_on_lock=1 blank_on_exit=1"));
        assert!(rep.contains("cycle_cpu=0 cycle_gpu=1 cycle_psu=0 hotkeys_enabled=0"));
    }

    #[test]
    fn ipc_action_commands() {
        let mut cfg = Config {
            screen_on: true,
            mode: DisplayMode::Cpu,
            auto_cycle: false,
            ..Config::default()
        };

        assert!(apply_action_command(&mut cfg, "TOGGLE_POWER"));
        assert!(!cfg.screen_on);
        assert!(apply_action_command(&mut cfg, "TOGGLE_POWER\n"));
        assert!(cfg.screen_on);

        assert!(apply_action_command(&mut cfg, "NEXT_MODE"));
        assert!(!cfg.auto_cycle);
        assert_eq!(cfg.mode, DisplayMode::Gpu);

        assert!(apply_action_command(&mut cfg, "NEXT_MODE"));
        assert!(!cfg.auto_cycle);
        assert_eq!(cfg.mode, DisplayMode::Psu);

        assert!(apply_action_command(&mut cfg, "NEXT_MODE"));
        assert!(cfg.auto_cycle);

        assert!(apply_action_command(&mut cfg, "NEXT_MODE"));
        assert!(!cfg.auto_cycle);
        assert_eq!(cfg.mode, DisplayMode::Cpu);

        assert!(!apply_action_command(&mut cfg, "UNKNOWN"));
    }

    #[test]
    fn ipc_percent_encoding_round_trip() {
        let raw = "nct/fan 1\t100%\nline2\r\x1b";
        let enc = encode_ipc_value(raw);
        assert_eq!(enc, "nct/fan%201%09100%25%0Aline2%0D%1B");
        assert_eq!(decode_ipc_value(&enc), raw);

        let literal_pct = "fan%20literal";
        let enc_pct = encode_ipc_value(literal_pct);
        assert_eq!(enc_pct, "fan%2520literal");
        assert_eq!(decode_ipc_value(&enc_pct), literal_pct);
        assert_eq!(decode_ipc_value("bad%ZZ%2"), "bad%ZZ%2");
    }

    #[test]
    fn ipc_set_bool_length_cap_u32_clamp_and_reply_fields() {
        let mut cfg = Config {
            screen_on: true,
            hide_to_tray: false,
            show_tray_icon: false,
            high_priority: true,
            hotkeys_enabled: true,
            ..Config::default()
        };

        // Invalid bool values must be ignored instead of coercing to false.
        assert!(!apply_set_command(
            &mut cfg,
            "screen_on=maybe hide_to_tray=nope"
        ));
        assert!(cfg.screen_on);
        assert!(!cfg.hide_to_tray);

        // Case-insensitive valid booleans apply cleanly.
        assert!(apply_set_command(
            &mut cfg,
            "screen_on=FALSE hide_to_tray=TRUE show_tray_icon=TRUE"
        ));
        assert!(!cfg.screen_on);
        assert!(cfg.hide_to_tray);
        assert!(cfg.show_tray_icon);

        // fan_sensor length cap (>256 decoded bytes ignored).
        let ok_sensor = "a".repeat(MAX_FAN_SENSOR_LEN);
        assert!(apply_set_command(
            &mut cfg,
            &format!("fan_sensor={ok_sensor}")
        ));
        assert_eq!(cfg.fan_sensor, ok_sensor);
        let too_long = "b".repeat(MAX_FAN_SENSOR_LEN + 1);
        assert!(!apply_set_command(
            &mut cfg,
            &format!("fan_sensor={too_long}")
        ));
        assert_eq!(cfg.fan_sensor, ok_sensor);

        // Values > u8::MAX clamp instead of failing parse.
        assert!(apply_set_command(
            &mut cfg,
            "warn_temp_c=300 crit_temp_c=500"
        ));
        assert_eq!(cfg.warn_temp_c, 110);
        assert_eq!(cfg.crit_temp_c, 115);

        let rep = format_state_reply(&cfg);
        assert!(rep.ends_with("hide_to_tray=1 show_tray_icon=1 high_priority=1\n"));
        assert!(rep.contains("hotkeys_enabled=1 hide_to_tray=1 show_tray_icon=1 high_priority=1\n"));
    }
}
