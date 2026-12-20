//! Minimal plain-text Unix domain socket IPC between `deeprustd` and `deeprust-gui`.
//!
//! Uses zero external dependencies and < 1 KB of buffer memory per command.
//! Socket path: `$XDG_RUNTIME_DIR/deeprust.sock` (fallback: `/tmp/deeprust-<uid>.sock`).

use crate::config::{Config, DisplayMode, RotateInterval, TempUnit};
use std::path::PathBuf;

/// Default IPC socket path on Linux.
pub fn socket_path() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
            return PathBuf::from(rt).join("deeprust.sock");
        }
        PathBuf::from("/tmp/deeprust.sock")
    }
    #[cfg(not(target_os = "linux"))]
    {
        PathBuf::from("deeprust.sock")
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
                let dec = v.replace("%20", " ");
                if cfg.fan_sensor != dec {
                    cfg.fan_sensor = dec;
                    changed = true;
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
            "high_priority" => changed |= set_bool(&mut cfg.high_priority, v),
            "warn_temp_c" => {
                if let Ok(n) = v.parse::<u8>() {
                    warn_temp_c = n.clamp(40, 110);
                }
            }
            "crit_temp_c" => {
                if let Ok(n) = v.parse::<u8>() {
                    crit_temp_c = n.clamp(45, 115);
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
    let on = matches!(v, "1" | "true" | "on");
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
        "OK screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={} fan_sensor={} psu_rated_w={} warn_temp_c={} crit_temp_c={} blank_on_sleep={} blank_on_lock={} blank_on_exit={} cycle_cpu={} cycle_gpu={} cycle_psu={} hotkeys_enabled={}\n",
        u8::from(cfg.screen_on),
        cfg.mode.as_str(),
        u8::from(cfg.auto_cycle),
        cfg.unit.as_str(),
        cfg.rotate_interval.secs(),
        cfg.poll_ms,
        cfg.fan_sensor.replace(' ', "%20"),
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
    )
}

/// Try sending a `SET` command to a running Linux `deeprustd` daemon.
#[cfg(target_os = "linux")]
pub fn send_command(cmd: &str) -> Option<String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let mut stream = UnixStream::connect(socket_path()).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    stream.write_all(cmd.as_bytes()).ok()?;
    if !cmd.ends_with('\n') {
        stream.write_all(b"\n").ok()?;
    }
    let mut buf = [0u8; 512];
    let n = stream.read(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf[..n]).to_string())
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
        assert!(rep.starts_with("OK screen_on=0 mode=gpu auto_cycle=1 unit=f rotate_secs=7 poll_ms=500"));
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

        assert!(!apply_set_command(&mut cfg, "warn_temp_c=95 crit_temp_c=80"));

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
}
