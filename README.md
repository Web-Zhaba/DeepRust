# DeepRust

Ultra-lightweight, native Linux (and cross-platform) Rust rewrite of the DeepCool Digital software, focused on the **DeepCool CH270 Digital** chassis display (plus protocol support for CH170/CH160/CH690/CH760, AK Digital / Digital Pro, and LQ-Series).

## Why?

On Windows, the official DeepCool 1.2.18 Electron app plus its background services (`FanControlService`, `JZFSDisplayService`, `JZFSSensorBridgeServer`, `SensorWorker`) consumes **~750 MB of RAM** just to stream telemetry to a segment display.

**DeepRust** is engineered from scratch in Rust with:
- **Zero external dependencies in `deeprust-core` and `deeprustd`** (no `tokio`, no `serde`, no `sysinfo`, no `libhidapi`, no `libudev`, no `libusb`).
- **Direct Linux kernel interfaces**: `/dev/hidraw*` for HID writes, persistent `/proc/stat` + `/proc/meminfo` file handles, cached `/sys/class/hwmon/*` sensors, RAPL CPU watts, and `/sys/class/drm/*` GPU metrics (with optional lazy `nvidia-smi` fallback only if an NVIDIA GPU is present).
- **Zero-GPU software GUI (`deeprust-gui`)**: `winit` + `softbuffer` + `fontdue` using the OS system font and an anti-aliased SDF / 7-segment display renderer. No Electron, no WebKitGTK/WebView2, no OpenGL/Vulkan driver RSS.
- **Zero idle CPU spin**: sleeps in the OS event loop (`ControlFlow::WaitUntil`) between ticks and skips duplicate HID writes.
- **Fat LTO, `opt-level = "z"`, `panic = "abort"`, stripped symbols.**

| Component | Architecture | Dependencies |
|---|---|---|
| `deeprust-core` | Protocol encoders (`0x68` & classic), device table, config, IPC, telemetry, HID | **0 crates** |
| `deeprustd` | Headless CLI + background daemon + Linux Unix socket IPC | `deeprust-core` only |
| `deeprust-gui` | Live CH270 preview + interactive controls (Wayland/X11/Win32) | `winit`, `softbuffer`, `fontdue` |

## Supported Devices

Verified target:
- **CH270-DIGITAL** (`3633:0016`) — CPU / GPU / PSU mode, temperature (°C / °F), power (W), usage (%), rotating clock (GHz) / fan RPM (3s / 5s / 7s), display ON/OFF.

Mapped from the same DeepCool 1.2.18 dispatch table:
- `CH170-DIGITAL` (`3633:0013`), `CH160-DIGITAL` (`3633:001b`), `CH760-DIGITAL` (`3633:001c`), `CH690-DIGITAL` (`3633:0020`)
- `AK400-DIGITAL-PRO` (`3633:0010`), `AK500-DIGITAL-PRO` (`3633:0011`), `AK620-DIGITAL-PRO` (`3633:0012`)
- `AK400-DIGITAL` (`3633:0001`, `3633:003b`), `Nebula AK400 DIGITAL SE` (`3633:003f`)
- `LQ-Series` (`3633:000d`)

See [docs/PROTOCOL.md](docs/PROTOCOL.md) for wire-protocol details.

## Quick Start (Linux)

### 1. Build

```bash
cargo build --workspace --release
```

### 2. Install udev rules (non-root access to `/dev/hidraw*`)

```bash
sudo cp packaging/99-deeprust.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

### 3. Install binaries and systemd user daemon

```bash
install -Dm755 target/release/deeprustd ~/.local/bin/deeprustd
install -Dm755 target/release/deeprust-gui ~/.local/bin/deeprust-gui
install -Dm644 packaging/deeprustd.service ~/.config/systemd/user/deeprustd.service
install -Dm644 packaging/deeprust.desktop ~/.local/share/applications/deeprust.desktop

systemctl --user daemon-reload
systemctl --user enable --now deeprustd.service
```

### 4. CLI Usage

```bash
deeprustd --list                           # List connected DeepCool devices
deeprustd --status                         # Inspect live sensors & hwmon fan headers
deeprustd --mode cpu --unit c --interval 3 # Run in CPU mode, °C, 3s clock/fan rotation
deeprustd --demo --once --packet-hex       # Dry-run packet dump without hardware
deeprustd --off                            # Blank the display and exit
```

### 5. Launch GUI

```bash
deeprust-gui
```

If `deeprustd` is already running, `deeprust-gui` automatically communicates with it over `$XDG_RUNTIME_DIR/deeprust.sock` without contending on `/dev/hidraw*`. If no daemon or device is active, the GUI seamlessly falls back to direct USB mode or Demo telemetry mode.

## Configuration

Stored at `~/.config/deeprust/config.toml` (Linux) or `%APPDATA%\DeepRust\config.toml` (Windows):

```toml
screen_on = true
mode = "cpu"
unit = "c"
rotate_secs = 3
poll_ms = 1000
fan_sensor = ""
blank_on_exit = false
device_serial = ""
```

## Note on Clean-Room & Licensing

DeepRust is licensed under the **MIT License** ([LICENSE](LICENSE)). All code is written independently from scratch. Protocol notes were verified against DeepCool 1.2.18 static analysis and read-only HID descriptors; no proprietary assets, fonts, or GPL-licensed source code are included.

## Windows Notes

Both `deeprustd` and `deeprust-gui` compile and run on Windows using native Win32 (`hid.dll`, `setupapi.dll`, `kernel32.dll`, `powrprof.dll`). Because Windows does not expose standardized user-space CPU/GPU temperature/wattage APIs without kernel drivers, native temperature/power/fan sensors are full-featured on **Linux** (via `hwmon`/`RAPL`/`drm`), while Windows reports CPU usage, CPU frequency, RAM usage, and full USB HID communication (plus `--demo` mode).
