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
    for pair in args.split_whitespace() {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "screen_on" => {
                let on = matches!(v, "1" | "true" | "on");
                if cfg.screen_on != on {
                    cfg.screen_on = on;
                    changed = true;
                }
            }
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
            "auto_cycle" => {
                let ac = matches!(v, "1" | "true" | "on");
                if cfg.auto_cycle != ac {
                    cfg.auto_cycle = ac;
                    changed = true;
                }
            }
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
            "hide_to_tray" => {
                let on = matches!(v, "1" | "true" | "on");
                if cfg.hide_to_tray != on {
                    cfg.hide_to_tray = on;
                    changed = true;
                }
            }
            "high_priority" => {
                let on = matches!(v, "1" | "true" | "on");
                if cfg.high_priority != on {
                    cfg.high_priority = on;
                    changed = true;
                }
            }
            _ => {}
        }
    }
    changed
}

/// Format config state for a `GET` IPC reply.
pub fn format_state_reply(cfg: &Config) -> String {
    format!(
        "OK screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={} fan_sensor={} psu_rated_w={}\n",
        if cfg.screen_on { 1 } else { 0 },
        cfg.mode.as_str(),
        if cfg.auto_cycle { 1 } else { 0 },
        cfg.unit.as_str(),
        cfg.rotate_interval.secs(),
        cfg.poll_ms,
        cfg.fan_sensor.replace(' ', "%20"),
        cfg.psu_rated_w,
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
}
