# DeepRust

![DeepRust](assets/deeprust.png)

[![Latest Release](https://img.shields.io/github/v/release/Web-Zhaba/DeepRust?style=flat-square)](https://github.com/Web-Zhaba/DeepRust/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/Web-Zhaba/DeepRust/ci.yml?branch=main&style=flat-square)](https://github.com/Web-Zhaba/DeepRust/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-00b894?style=flat-square)](#quick-start)
[![Rust](https://img.shields.io/badge/written%20in-Rust-orange?style=flat-square)](https://www.rust-lang.org/)

Ultra-lightweight, open-source **Rust driver and software-rendered GUI** for **DeepCool Digital** displays (smart cases, air coolers, and AIO liquid coolers) on **Windows** and **native Linux** — replacing the ~750 MB official DeepCool Electron suite with a **~225 KB daemon** and **~645 KB GUI**.

> **Hardware verification status:** Only **CH270-DIGITAL (`3633:0016`)** is currently **confirmed working** on physical hardware. All other DeepCool Digital models listed below are implemented from static protocol analysis and remain **unconfirmed** until tested by users on real hardware. Have one of them? Please open a [Device Compatibility Report](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml)!

## Project Completion

```text
Overall:              [██████████████░░░░░░]  72%

Core & CH270 Driver   [████████████████████] 100%  (verified on hardware)
Linux Telemetry       [██████████████████░░]  90%  (hwmon / RAPL / drm)
Windows Telemetry     [████████████████░░░░]  80%  (ADLX / NVML / PDH + optional PawnIO / HWiNFO)
GUI, Tray & Themes    [█████████████████░░░]  85%  (Auto / Dark / Light, hints, autostart)
Device Verification   [█░░░░░░░░░░░░░░░░░░░]   5%  (1 / 20 devices confirmed on hardware)
```

## Why DeepRust?

On Windows, the official DeepCool 1.2.18 Electron app plus its background services (`FanControlService`, `JZFSDisplayService`, `JZFSSensorBridgeServer`, `SensorWorker`) consumes **~750 MB of RAM** just to stream telemetry to a segment display. On Linux, there is no official DeepCool client at all.

**DeepRust** is engineered from scratch in Rust as a minimal, zero-bloat alternative:
- **Zero external dependencies in `deeprust-core` and `deeprustd`** — no `tokio`, no `serde`, no `sysinfo`, no `libhidapi`, no `libudev`, no `libusb`.
- **Direct OS interfaces**:
  - **Linux**: `/dev/hidraw*` for HID writes, persistent `/proc/stat` + `/proc/meminfo` handles, cached `/sys/class/hwmon/*` sensors, RAPL CPU watts, and `/sys/class/drm/*` GPU metrics (with optional lazy `nvidia-smi` fallback only if an NVIDIA GPU is present).
  - **Windows**: dynamic Win32 FFI (`hid.dll`, `setupapi.dll`, `kernel32.dll`, `powrprof.dll`, `pdh.dll`), native **ADLX** (AMD) and **NVML** (NVIDIA) GPU telemetry, plus optional **PawnIO** (`AMDFamily17`, `IntelMSR`, `LpcIO`) and **HWiNFO64 Shared Memory**.
- **Zero-GPU software GUI (`deeprust-gui`)**: `winit` + `softbuffer` + `fontdue` using the OS system font and an anti-aliased SDF / 7-segment display renderer. No Electron, no WebKitGTK/WebView2, no OpenGL/Vulkan driver RSS.
- **Zero idle CPU spin**: sleeps in the OS event loop (`ControlFlow::WaitUntil`) between ticks and skips duplicate HID writes.
- **Tiny release builds**: Fat LTO, `opt-level = "z"`, `panic = "abort"`, stripped symbols (`deeprustd.exe` ~225 KB, `deeprust-gui.exe` ~645 KB).

| Component | Architecture | Dependencies |
|---|---|---|
| `deeprust-core` | Protocol encoders (`0x68` & classic), device table, config, IPC, telemetry, HID | **0 crates** |
| `deeprustd` | Headless CLI + background daemon + Linux Unix socket IPC | `deeprust-core` only |
| `deeprust-gui` | Adaptive display preview, device switcher, system tray, autostart & priority mode | `winit`, `softbuffer`, `fontdue` |

### Measured Resource Usage (Windows x86_64)

Measured on release builds (`target/release/`): **225 KB** (`deeprustd.exe`) and **645 KB** (`deeprust-gui.exe`) are the **on-disk binary sizes**; runtime memory on Windows includes OS DLLs (`pdh.dll`, GPU/HID libraries) and, for the GUI, the `softbuffer` framebuffer and `fontdue` system font cache.

| Mode | Binary Size | Working Set (RAM) | Private Bytes | CPU (first 4–5s) |
|---|---:|---:|---:|---:|
| `deeprustd.exe --demo --dry-run` | 225 KB | 4.6 MB | 0.8 MB | 0.000 s |
| `deeprustd.exe --dry-run` *(live telemetry)* | 225 KB | **15.3 MB** | **3.4 MB** | 0.062 s |
| `deeprust-gui.exe --demo --minimized` | 645 KB | 36.0 MB | 23.1 MB | 0.062 s |
| `deeprust-gui.exe --demo` *(window open)* | 645 KB | 40.9 MB | 27.1 MB | 0.172 s |
| `deeprust-gui.exe --minimized` *(live)* | 645 KB | **36.0 MB** | **23.1 MB** | 0.031 s |
| `deeprust-gui.exe` *(live, window open)* | 645 KB | **41.0 MB** | **27.2 MB** | 0.156 s |

> Compared to the ~750 MB official DeepCool Electron suite and its background services on Windows, `deeprustd` uses **~3.4 MB private / ~15.3 MB working set** and `deeprust-gui` uses **~23–27 MB private / ~36–41 MB working set**.

## Supported Devices

Only **CH270-DIGITAL** (`3633:0016`) is confirmed working on physical hardware. Other devices share the same DeepCool `0x3633` USB Vendor ID and protocol families mapped from DeepCool 1.2.18 static analysis, and still need community testing.

| Device | Category | VID:PID | Protocol Family | Status | Notes |
|---|---|---|---|---|---|
| **CH270-DIGITAL** | Digital Smart Case | `3633:0016` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ✅ **Confirmed** | Verified on hardware: CPU / GPU / PSU modes, °C / °F, 3s/5s/7s rotation, 2s keepalive, display OFF |
| CH170-DIGITAL | Digital Smart Case | `3633:0013` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| CH160-DIGITAL | Digital Smart Case | `3633:001b` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| CH760-DIGITAL | Digital Smart Case | `3633:001c` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| CH690-DIGITAL | Digital Smart Case | `3633:0020` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| AK400-DIGITAL-PRO | Digital Air Cooler | `3633:0010` | `ak-pro-01` (`0x68 0x01 0x01 0x0b`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| AK500-DIGITAL-PRO | Digital Air Cooler | `3633:0011` | `ak-pro-02` (`0x68 0x01 0x02 0x0b`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| AK620-DIGITAL-PRO | Digital Air Cooler | `3633:0012` | `ak-pro-04` (`0x68 0x01 0x04 0x0d`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| AK400-DIGITAL | Digital Air Cooler | `3633:0001` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| AK400-DIGITAL | Digital Air Cooler | `3633:003b` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| Nebula AK400 DIGITAL SE | Digital Air Cooler | `3633:003f` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| LQ-Series | Digital Liquid Cooler | `3633:000d` | `lq-08` (`0x68 0x01 0x08 0x0c`) | ❓ Unconfirmed | Mapped from dispatch table; untested on physical hardware |
| AK620-DIGITAL | Digital Air Cooler | `3633:0002` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |
| AK500-DIGITAL | Digital Air Cooler | `3633:0003` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |
| AK500S-DIGITAL | Digital Air Cooler | `3633:0004` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |
| LD-Series | Digital Liquid Cooler | `3633:0005` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |
| CH560-DIGITAL | Digital Smart Case | `3633:0006` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |
| CH360-DIGITAL | Digital Smart Case | `3633:0007` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |
| MORPHEUS-DIGITAL | Digital Smart Case | `3633:0008` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |
| LS-SE-DIGITAL | Digital Liquid Cooler | `3633:000a` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Experimental | Constructor-order mapping; untested on physical hardware |

Run `deeprustd --list-supported` to print the full catalog from the binary.

> **Help verify your device!** If you test DeepRust on any unconfirmed or experimental model, please open a [Device Compatibility Report](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml) with the output of `deeprustd --list` and a quick photo or description of what the screen shows.

> **PSU mode note:** CH270-DIGITAL PSU mode (`0x05`/`0x06`, bytes `[28..38]`) works with **any** PSU — it does not require a DeepCool PSU. On Linux, DeepRust reads `/sys/class/hwmon/*` for digital PSU sensors (`corsairpsu`, `dr_power`, `power_supply`, etc.: power, temp, fan RPM); on Windows, it reads digital PSU sensors from HWiNFO64 Shared Memory when active. When no digital PSU sensor is exposed, it falls back to `cpu_power + gpu_power` and computes PSU load `%` if you pass `--psu-watts <W>` (or set `psu_rated_w` in config).

> **Keepalive note:** CH270-DIGITAL auto-blanks if no HID report arrives for several seconds. Keep `deeprustd` (or `deeprust-gui`) running — `deeprustd` sends a lightweight keepalive every `2s` even when sensor values are unchanged.

See [docs/PROTOCOL.md](docs/PROTOCOL.md) for wire-protocol details and [docs/DESIGN.md](docs/DESIGN.md) for the Dark/Light palette and typography guidelines.

## Prebuilt Releases

Download ready-to-run **Windows (`x86_64`)** and **Linux (`x86_64`)** archives plus SHA-256 checksums from the [GitHub Releases](https://github.com/Web-Zhaba/DeepRust/releases) page.

## Quick Start

### Windows

1. Download `deeprust-windows-x86_64.zip` from [Releases](https://github.com/Web-Zhaba/DeepRust/releases) (or build with `cargo build --workspace --release`).
2. Extract it anywhere and run `deeprust-gui.exe` (or `deeprustd.exe` in a terminal).
3. Close the official DeepCool app if it is running so it does not compete for the USB HID device.

**Telemetry on Windows:**
- **Out of the box (no extra drivers or files):**
  - **CPU**: live usage (`GetSystemTimes`) and live boost frequency (`pdh.dll` via `PdhAddEnglishCounterW`, works on all locales).
  - **RAM**: live usage %, used/total MB (`GlobalMemoryStatusEx`).
  - **AMD GPUs (`amdadlx64.dll` / ADLX)**: prefers discrete GPUs — live temperature, usage %, total board power (W), clock (MHz), and fan RPM.
  - **NVIDIA GPUs (`nvml.dll` / NVML)**: live temperature, usage %, power (W), and clock (MHz).
  - **Other GPUs**: fallback 3D utilization % via PDH (`\GPU Engine(*)\Utilization Percentage`).
  - **PSU estimate**: `cpu_power + gpu_power` and load `%` with `--psu-watts <W>`.
- **Optional CPU temperature, CPU package power, motherboard fans & digital PSU on Windows:**
  - **PawnIO** (optional, not bundled in DeepRust; **requires Administrator rights**): if [PawnIO](https://pawnio.eu) is installed (`%ProgramFiles%\PawnIO\PawnIOLib.dll`), place official signed modules from [`namazso/PawnIO.Modules`](https://github.com/namazso/PawnIO.Modules/releases) — `AMDFamily17.bin` (Ryzen 17h–1Ah `Tctl/Tdie` + RAPL PPT), `IntelMSR.bin` (Intel DTS + RAPL), and/or `LpcIO.bin` (Nuvoton NCT677x/679x motherboard fan RPMs) — into `%ProgramData%\deeprust\pawnio\`, `%APPDATA%\DeepRust\pawnio\`, `%ProgramFiles%\PawnIO\modules\`, or `<exe_dir>\pawnio\`.
  - When PawnIO needs elevation, `deeprust-gui` shows a one-click **Run as Admin** button (standard Windows UAC prompt).
  - **HWiNFO64 Shared Memory** (optional): enable *Shared Memory Support* in HWiNFO64 to expose CPU temp/power, motherboard/case fan RPMs, and digital PSU sensors (`Global\HWiNFO_SENS_SM2`).
- **System Tray, Autostart & Priority Mode**: `deeprust-gui` includes a native Win32 system tray icon (`Shell_NotifyIconW`, supports `--minimized`), close-to-tray, one-click Autostart (`schtasks /RL HIGHEST` when elevated or `HKCU\Run`), and `ABOVE_NORMAL` priority mode.

### Linux

All CPU, GPU, motherboard, and digital PSU sensors work natively out of the box through `hwmon` / `RAPL` / `drm` with no extra setup.

#### 1. Build from source (or extract the release tarball)

```bash
cargo build --workspace --release
```

#### 2. Install udev rules (non-root access to `/dev/hidraw*`)

```bash
sudo cp packaging/99-deeprust.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

#### 3. Install binaries and systemd user daemon

```bash
install -Dm755 target/release/deeprustd ~/.local/bin/deeprustd
install -Dm755 target/release/deeprust-gui ~/.local/bin/deeprust-gui
install -Dm644 packaging/deeprustd.service ~/.config/systemd/user/deeprustd.service
install -Dm644 packaging/deeprust.desktop ~/.local/share/applications/deeprust.desktop

systemctl --user daemon-reload
systemctl --user enable --now deeprustd.service
```

#### 4. Launch GUI

```bash
deeprust-gui        # Auto-connect to daemon, USB device, or Demo mode
deeprust-gui --demo # Launch with synthetic telemetry (does not touch HID)
```

If `deeprustd` is already running, `deeprust-gui` communicates with it over `$XDG_RUNTIME_DIR/deeprust.sock` without contending on `/dev/hidraw*`. If no daemon or device is active, the GUI seamlessly falls back to direct USB mode or Demo telemetry mode.

## CLI Usage

```bash
deeprustd --list                               # List connected DeepCool devices
deeprustd --list-supported                     # Print full supported PID catalog
deeprustd --status                             # Inspect live sensors, PSU & hwmon fans
deeprustd --mode cpu --unit c --interval 3     # Run in CPU mode, °C, 3s clock/fan rotation
deeprustd --mode auto                          # Cycle CPU -> GPU -> PSU automatically
deeprustd --mode psu --psu-watts 750           # PSU mode with rated wattage for load %
deeprustd --demo --dry-run --once --packet-hex # Inspect packets without writing HID
deeprustd --off                                # Blank the display and exit
```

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
theme = "system" # "system", "dark", or "light"
```

- **Auto-cycle (`auto_cycle = true`)**: enabled by default — rotates through `CPU (GHz) → CPU (RPM, when > 0) → GPU → PSU`. Without a fan RPM sensor (`fan_rpm == 0`), CPU mode stays on clock speed (`0x02`) instead of alternating to `0 RPM`.

## Contributing

Contributions, bug reports, and **hardware verification reports** for unconfirmed DeepCool Digital devices are very welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) for details.

## Clean-Room & Licensing

DeepRust is licensed under the **MIT License** ([LICENSE](LICENSE)). All code is written independently from scratch. Protocol notes were verified against DeepCool 1.2.18 static analysis and read-only HID descriptors; no proprietary assets, fonts, or GPL-licensed source code are included.
