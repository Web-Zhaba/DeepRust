# DeepRust

![DeepRust](assets/deeprust.png)

Ultra-lightweight, universal Rust controller for **DeepCool Digital** displays (Windows & native Linux), replacing the ~750 MB Electron suite with a ~230 KB daemon and ~540 KB software-rendered GUI.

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
| `deeprust-gui` | Universal adaptive display preview, device switcher, Windows tray, autostart & priority mode | `winit`, `softbuffer`, `fontdue` |

## Supported Devices

Verified target:
- **CH270-DIGITAL** (`3633:0016`) — CPU / GPU / PSU mode, temperature (°C / °F), power (W), usage (%), rotating clock (GHz) / fan RPM (3s / 5s / 7s), display ON/OFF.

Mapped from the same DeepCool 1.2.18 dispatch table:
- `CH170-DIGITAL` (`3633:0013`), `CH160-DIGITAL` (`3633:001b`), `CH760-DIGITAL` (`3633:001c`), `CH690-DIGITAL` (`3633:0020`)
- `AK400-DIGITAL-PRO` (`3633:0010`), `AK500-DIGITAL-PRO` (`3633:0011`), `AK620-DIGITAL-PRO` (`3633:0012`)
- `AK400-DIGITAL` (`3633:0001`, `3633:003b`), `Nebula AK400 DIGITAL SE` (`3633:003f`)
- `LQ-Series` (`3633:000d`)

Classic series (experimental, mapped from `WorkerService` constructor/dispatch order; untested on physical units):
- `AK620-DIGITAL` (`3633:0002`), `AK500-DIGITAL` (`3633:0003`), `AK500S-DIGITAL` (`3633:0004`)
- `LD-Series` (`3633:0005`), `CH560-DIGITAL` (`3633:0006`), `CH360-DIGITAL` (`3633:0007`), `MORPHEUS-DIGITAL` (`3633:0008`), `LS-SE-DIGITAL` (`3633:000a`)

Run `deeprustd --list-supported` to print the full catalog.

> **PSU mode note:** CH270-DIGITAL PSU mode (`0x05`/`0x06`, bytes `[28..38]`) works with **any** PSU — it does not require a DeepCool PSU. On Linux, DeepRust reads `/sys/class/hwmon/*` for digital PSU sensors (`corsairpsu`, `dr_power`, `power_supply`, etc.: power, temp, fan RPM); on Windows, it reads digital PSU sensors from HWiNFO64 Shared Memory when active. When no digital PSU sensor is exposed, it falls back to `cpu_power + gpu_power` and computes PSU load `%` if you pass `--psu-watts <W>` (or set `psu_rated_w` in config).

> **Keepalive note:** CH270-DIGITAL auto-blanks if no HID report arrives for several seconds. Keep `deeprustd` (or `deeprust-gui`) running — `deeprustd` sends a lightweight keepalive every `2s` even when sensor values are unchanged.

See [docs/PROTOCOL.md](docs/PROTOCOL.md) for wire-protocol details.

## Prebuilt Releases

Download ready-to-run Linux (`x86_64`) and Windows (`x86_64`) archives plus SHA-256 checksums from the [GitHub Releases](https://github.com/Web-Zhaba/DeepRust/releases) page.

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
deeprustd --list-supported                 # Print full supported PID catalog
deeprustd --status                         # Inspect live sensors, PSU & hwmon fans
deeprustd --mode cpu --unit c --interval 3 # Run in CPU mode, °C, 3s clock/fan rotation
deeprustd --mode psu --psu-watts 750       # PSU mode with rated wattage for load %
deeprustd --demo --dry-run --once --packet-hex # Inspect packets without writing HID
deeprustd --off                            # Blank the display and exit
```

### 5. Launch GUI

```bash
deeprust-gui        # Auto-connect to daemon, USB device, or Demo mode
deeprust-gui --demo # Launch with synthetic telemetry (does not touch HID)
```

If `deeprustd` is already running, `deeprust-gui` automatically communicates with it over `$XDG_RUNTIME_DIR/deeprust.sock` without contending on `/dev/hidraw*`. If no daemon or device is active, the GUI seamlessly falls back to direct USB mode or Demo telemetry mode.

## Configuration

Stored at `~/.config/deeprust/config.toml` (Linux) or `%APPDATA%\DeepRust\config.toml` (Windows):

```toml
screen_on = true
mode = "cpu"
auto_cycle = true
unit = "c"
rotate_secs = 3
poll_ms = 1000
fan_sensor = ""
blank_on_exit = false
device_serial = ""
psu_rated_w = 0
hide_to_tray = true
high_priority = false
```

## Note on Clean-Room & Licensing

DeepRust is licensed under the **MIT License** ([LICENSE](LICENSE)). All code is written independently from scratch. Protocol notes were verified against DeepCool 1.2.18 static analysis and read-only HID descriptors; no proprietary assets, fonts, or GPL-licensed source code are included.

## Windows Notes

Both `deeprustd` and `deeprust-gui` run natively on Windows with **zero external crates** and **zero DeepCool service dependencies** using dynamic Win32 FFI (`hid.dll`, `setupapi.dll`, `kernel32.dll`, `powrprof.dll`, `pdh.dll`):

- **Out of the box (no extra drivers or files):**
  - **CPU**: live usage (`GetSystemTimes`) and live boost frequency (`pdh.dll` via `PdhAddEnglishCounterW`, works on all locales).
  - **RAM**: live usage %, used/total MB (`GlobalMemoryStatusEx`).
  - **AMD GPUs (`amdadlx64.dll` / ADLX)**: prefers discrete GPUs (tested on RX 9070 XT) — live temperature, usage %, total board power (W), clock (MHz), and fan RPM.
  - **NVIDIA GPUs (`nvml.dll` / NVML)**: live temperature, usage %, power (W), and clock (MHz).
  - **Other GPUs**: fallback 3D utilization % via PDH (`\GPU Engine(*)\Utilization Percentage`).
  - **PSU estimate**: `cpu_power + gpu_power` and load `%` with `--psu-watts <W>`.
- **Optional CPU temperature, CPU package power, motherboard fans & digital PSU on Windows:**
  - **PawnIO** (optional, not bundled in DeepRust; **requires Administrator rights**): if [PawnIO](https://pawnio.eu) is installed (`%ProgramFiles%\PawnIO\PawnIOLib.dll`), place official signed modules from [`namazso/PawnIO.Modules`](https://github.com/namazso/PawnIO.Modules/releases) — `AMDFamily17.bin` (Ryzen 17h–1Ah `Tctl/Tdie` + RAPL PPT), `IntelMSR.bin` (Intel DTS + RAPL), and/or `LpcIO.bin` (Nuvoton NCT677x/679x motherboard fan RPMs) — into `%ProgramData%\deeprust\pawnio\`, `%APPDATA%\DeepRust\pawnio\`, `%ProgramFiles%\PawnIO\modules\`, or `<exe_dir>\pawnio\`.
  - When `PawnIO` needs elevation, `deeprust-gui` shows a one-click **Run as Admin** button (standard Windows UAC prompt).
  - **HWiNFO64 Shared Memory** (optional): enable *Shared Memory Support* in HWiNFO64 to expose CPU temp/power, motherboard/case fan RPMs, and digital PSU sensors (`Global\HWiNFO_SENS_SM2`).
  - **Auto-cycle (`AUTO` / `--auto` / `--mode auto`)**: enabled by default in `v0.1.0` — automatically rotates through `CPU (GHz) → CPU (RPM, when > 0) → GPU → PSU`. Without a fan RPM sensor (`fan_rpm == 0`), CPU mode stays on clock speed (`0x02`) instead of alternating to `0 RPM`.
  - **System Tray, Autostart & Fast Priority**: `deeprust-gui` includes a native Win32 system tray icon (`Shell_NotifyIconW`, supports `--minimized`), close-to-tray, one-click Autostart (`schtasks /RL HIGHEST` when elevated or `HKCU\Run`), and `ABOVE_NORMAL` priority mode. On Linux, autostart writes `~/.config/autostart/deeprust.desktop` and background operation runs cleanly via `deeprustd.service`.

On **Linux**, all CPU/GPU/motherboard/PSU sensors work natively out of the box through `hwmon`/`RAPL`/`drm` with no extra setup.
