**[English](README.md) | [Русский](README.ru.md) | [中文](README.zh-CN.md)**

# DeepRust

![DeepRust](assets/deeprust.png)

[![Latest Release](https://img.shields.io/github/v/release/Web-Zhaba/DeepRust?style=flat-square)](https://github.com/Web-Zhaba/DeepRust/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/Web-Zhaba/DeepRust/ci.yml?branch=main&style=flat-square)](https://github.com/Web-Zhaba/DeepRust/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-00b894?style=flat-square)](#quick-start)
[![Rust](https://img.shields.io/badge/written%20in-Rust-orange?style=flat-square)](https://www.rust-lang.org/)

Ultra-lightweight, open-source **Rust driver and software-rendered GUI suite (`v0.7.0`)** for **DeepCool Digital** displays (smart cases, air coolers, and AIO liquid coolers) on **Windows** and **native Linux** — replacing the ~750 MB official DeepCool Electron suite with a ~1.4 MB native binary suite and full 7-screen control panel (including multi-vendor motherboard ARGB lighting, broad Super I/O & `hwmon` fan support, and built-in auto-updates).

> **Linux one-command install:** `curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash`

> **Hardware verification status:** Only **CH270-DIGITAL (`3633:0016`)** is currently **confirmed working** on physical hardware. All other DeepCool Digital models listed below are implemented from static protocol analysis and remain **unconfirmed** until tested by users on real hardware. Have one of them? Please open a [Device Compatibility Report](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml)!

> **Windows dependency note (PawnIO):** DeepRust's Rust binaries themselves have **no bundled runtime frameworks** (no Electron, WebView2, or external crates in `deeprust-core`/`deeprustd`). On **Linux**, everything works natively out of the box via `hwmon`, `RAPL`, and `/dev/hidraw*`. On **Windows**, full functionality is **not strictly zero-dependency**: reading **CPU temperature/package power** and controlling **motherboard fans** requires a kernel-mode sensor driver — DeepRust uses the optional, third-party **[PawnIO](https://pawnio.eu)** signed driver + official modules (`AMDFamily17.bin`, `IntelMSR.bin`, `LpcIO.bin`) in `%ProgramFiles%\PawnIO\modules\` (**not bundled**, requires Admin/UAC), or **HWiNFO64 Shared Memory** as an alternative. The Fan Control tab includes one-click **Install PawnIO**, **Install modules**, and **Move modules** buttons. Basic CPU usage/clock, RAM, GPU (ADLX/NVML), and estimated PSU telemetry work without PawnIO.

## Project Completion

DeepRust reaches **100%** only when **all three** of the following criteria are met:

1. All 20 DeepCool Digital catalog devices are confirmed working on physical hardware.
2. Full feature parity with the official DeepCool 1.2.18 suite — including Monitoring Dashboard, Computer Configuration (PC Specs), Devices List, Device Detail, Smart Fan Control, and Settings & Diagnostics.
3. Confirmed stable real-hardware operation on native Linux (not just CI builds).

```text
Overall:                 [██████████████░░░░░░]  68%  (avg of 3 criteria: 5% / 100% / 100%)

Device Verification      [█░░░░░░░░░░░░░░░░░░░]   5%  (1 / 20 devices confirmed on hardware)
Full App Parity (v0.7.0) [████████████████████] 100%  (Monitoring, Specs, Devices, Fan Control, RGB, Settings)
Linux Hardware Testing   [████████████████████] 100%  (verified on real hardware; CH270-DIGITAL, hwmon fans, SMBIOS RAM)
Windows Suite (v0.7.0)   [███████████████████░]  95%  (verified on hardware; CH270-DIGITAL)
```

> **Note:** Previous releases excluded monitoring graphs and fan control from the parity bar. Starting with `v0.3.0`, the progress bar measures the **full 100% criterion** across all three release gates (20-device hardware verification, full DeepCool 1.2.18 suite parity, and native Linux real-hardware testing). See [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md) for the clean-room audit against DeepCool 1.2.18.

## What's New in v0.7.0

- **Multi-vendor USB HID motherboard RGB lighting (0 external crates)** — expanded `deeprust-core` beyond ASUS Aura (`0x0B05`, now 14 PIDs — ✅ verified on hardware) to **MSI Mystic Light USB** (`0x1462`, 185-byte feature report `0x52` with read-modify-write preserving untouched zones and safe `save_data` handling), **Gigabyte RGB Fusion 2.0 USB** (`0x048D`, PIDs `8297`/`5702`/`5711`), and **ASRock Polychrome USB** (`0x26CE`, PID `01a2`) (MSI/Gigabyte/ASRock awaiting community hardware confirmation).
- **Broad Windows Super I/O & Linux `hwmon` fan/sensor support** — Windows PawnIO `LpcIO.bin` now supports **15 ITE IT86xx/IT87xx chips** (`IT8721F`, `IT8728F`, `IT8771E`, `IT8772E`, `IT8620E`, `IT8625E`, `IT8628E`, `IT8655E`, `IT8665E`, `IT8686E`, `IT8688E`, `IT8689E`, `IT8696E`, `IT8792E`, `IT8795E` — 16-bit tach RPM + PWM with SmartGuardian BIOS save/restore) and **Nuvoton `NCT6683D`/`NCT6686D`/`NCT6687D`** (safe read-only RPM) alongside `NCT677x`/`NCT679x`; Linux `hwmon` adds `fanN_label` names, expanded Super I/O & USB fan/AIO hub support (`nct6683`/`nct6687`, `it87`, `f71882fg`, `w83627ehf`, `asus_ec_sensors`, `corsaircpro`, `nzxt_smart2`, `nzxt_kraken2/3`, `aquacomputer_d5next`, `gigabyte_waterforce`, `zenpower`, `gigabyte_wmi`, `msi-ec`), and strict GPU fan exclusion (`amdgpu`/`radeon`/`nouveau`/`i915`/`xe`).
- **GUI, CLI, MCP & Linux installer upgrades** — vendor/controller readout in RGB & Settings Diagnostics (EN/RU/ZH), new `deeprustd --list-rgb` flag, `vendor` fields in `--rgb-status` and MCP `get_rgb_status` / `set_rgb_lighting`, multi-vendor RGB + hwmon udev rules in `packaging/70-deeprust.rules`, non-failing `hardware_hints()` diagnostics in `packaging/install.sh`, and **157 passing unit tests**.

### Earlier (`v0.6.0`)

- **Fan / ARGB Lighting Control** — 7th screen in `deeprust-gui` with live LED ring preview, Basic (2D SV/Hue color picker, #HEX copy/paste, presets, favorites, Work/Game/Night scenes, 14 software + hardware MCU modes) and Advanced (channel `all`/`0..3`, LED count, temperature-reactive curve, night dim schedule, accent sync, critical flash, sleep/exit off) tabs, plus Windows global hotkeys (`Ctrl+Alt+L` / `Ctrl+Alt+S`), tray actions, `deeprustd --rgb-*` CLI flags, and `get_rgb_status` / `set_rgb_lighting` MCP tools.
- **Built-in SHA-256 verified auto-updater** — `deeprust-gui` checks GitHub Releases in the background, verifies archive and extracted binary SHA-256 digests using a zero-dependency pure-Rust implementation, and applies updates safely with `.old` backup/rollback on Windows (including UAC elevation for read-only install folders) and atomic replacement on Linux.
- **Native Linux tray & single-instance guard** — StatusNotifierItem tray integration (`ksni`) with hidden `--minimized` autostart, single-instance window activation via abstract Unix socket, and a **Tray Icon** toggle on Windows and Linux.
- **Security & reliability hardening** — overlapped Windows Aura HID I/O with timeouts, strict CPU PawnIO module detection, `WM_QUERYENDSESSION`/`SIGINT`/`SIGTERM` clean shutdown handling, and broken stdout pipe handling in `deeprustd`.

### Earlier (`v0.5.0`)

- **Native Linux release, verified on real hardware** — confirmed on physical hardware (CH270-DIGITAL, CPU/GPU/PSU telemetry, SMBIOS memory modules, `pci.ids` GPU names, and motherboard fan control via `hwmon` on an ASUS `nct6799` board). One-command Linux install:

  ```bash
  curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash
  ```

  It installs the udev rules (hidraw, RAPL power, hwmon PWM), the DMI tmpfiles rule, binaries, desktop entry, and `deeprustd.service`.
- **Linux specs & fan control fixes** — System Configuration now reads real DDR5 modules from SMBIOS (with `/proc/meminfo` fallback) and resolves GPU names from `pci.ids` instead of showing PCI IDs. Smart Fan Control gets actionable hwmon diagnostics and udev permissions for Nuvoton/ITE/Fintek/Winbond Super I/O PWM channels, plus a clear notice when channels are not writable.
- **Linux startup settings** — global hotkeys and elevated priority are disabled on Linux; Settings exposes **Autostart** and **Tray**. Autostart writes `--minimized` and starts hidden in the StatusNotifierItem tray, like on Windows (if no tray host is available it falls back to a visible window). Super I/O fan drivers (`nct6775`, `it87`, etc.) can be persisted at boot via `/etc/modules-load.d/deeprust-sensors.conf`.
- **MCP server** — all 7 `deeprustd --mcp` tools verified end-to-end, with OpenCode V2 client configuration documented in [docs/MCP.md](docs/MCP.md).

### Earlier (`v0.4.2`)

- **Single-instance guard on Windows** — `deeprust-gui` now acquires a per-session named mutex (`Local\DeepRustGuiSingleInstance`) so two GUI processes can no longer open the same HID display simultaneously and fight over `CPU`/`GPU`/`PSU` modes. Launching a second copy brings the existing window to the front (unless started with `--minimized`), and **Run as Admin** performs a clean mutex handoff via `--wait-instance`.

### Earlier (`v0.4.1`)

- **One-click PawnIO setup & migration on Windows** — the Fan Control screen now detects whether `PawnIOLib.dll` and the signed modules (`AMDFamily17.bin`, `IntelMSR.bin`, `LpcIO.bin`) are installed in `%ProgramFiles%\PawnIO\modules\`, and offers **Install PawnIO** (via `winget` + official release download), **Install modules**, or **Move modules** (for upgrading from legacy `v0.3.x` module folders) with a standard UAC prompt.
- **Security & reliability hardening (`v0.4.0`–`v0.4.1`)** — stricter PawnIO module lookup (only `%ProgramFiles%\PawnIO\modules\` / `%ProgramFiles%\PawnIO\`), allowlisted legacy migration, IPC reuse, and CI/systemd hardening.
- **Honest dependency docs** — clearly documents that Windows CPU temp/power and motherboard fan control require external PawnIO (or HWiNFO64 Shared Memory).

### Earlier Highlights (`v0.3.0`)

`v0.3.0` expands DeepRust from a display control panel into a **full 6-screen suite** matching DeepCool 1.2.18 — still zero-GPU software-rendered and zero external runtime bloat:

1. **Monitoring Dashboard** — CPU/GPU dual radial gauges, multi-GPU selector (discrete & integrated), VRAM usage, RAM speed (`MHz`), Storage drive cards + read/write throughput (`MB/s`), and Network RX/TX rates (`KB/s`).
2. **Computer Configuration** — Zero-WMI hardware & OS specifications collected directly from SMBIOS Type 2/17, Registry, OS APIs, and Linux DMI/sysfs (device name, OS, CPU, GPUs, motherboard, memory DIMMs, storage drives).
3. **Devices List** — Connected DeepCool catalog cards with live KPI readouts and a clean empty state when no USB `0x3633` device is attached.
4. **Device Detail** — Authentic wide horizontal CH270-DIGITAL 7-segment display panel, power toggle, mode selector, `AUTO` cycle filter (`cycle_cpu`/`cycle_gpu`/`cycle_psu`), rotation interval (`3s`/`5s`/`7s`), fan I/O header selector, and rated PSU wattage.
5. **Smart Fan Control** — `Motherboard : ON/OFF` failsafe (defaults to BIOS/SmartFan control and restores original state on exit/drop), 5 profiles (`Silent`, `Standard`, `Performance`, `Full Speed`, `Custom`), 5-step ramp-up/ramp-down smoothness sliders, and an interactive PWM curve editor backed by PawnIO `LpcIO.bin` on Windows or native `/sys/class/hwmon/hwmon*/pwm*` on Linux, persisted in `fans.toml`.
6. **Settings & Diagnostics** — Autostart, close-to-tray, `ABOVE_NORMAL` priority, `°C`/`°F`, `EN`/`RU`/`ZH` i18n, Auto/Light/Dark themes, Warn/Crit overheat alerts, sleep/lock/exit display blanking, global hotkeys, rolling log viewer with **Copy Log** / **Open Log**, TX Hex inspector, and Demo/Live toggle.

Plus:
- **Compact / Always-on-Top mini-widget** (`compact_mode`, `always_on_top`) with quick Pin, Expand, Power, and mode cycle controls.
- **Optional stdio JSON-RPC MCP server** (`deeprustd --mcp`) — now with **7 tools**, including the new `get_specs` tool and enriched `get_status` payload (CPU name, multi-GPU/VRAM, RAM MHz, disk capacity & I/O, network rates). See [docs/MCP.md](docs/MCP.md).

## Screenshots & Demo

![DeepRust v0.3.0 Demo](assets/screenshots/demo.gif)

| | |
|---|---|
| ![Monitoring Dashboard (Dark)](assets/screenshots/dashboard-dark.png)<br>**Monitoring Dashboard (Dark)** | ![Monitoring Dashboard (Light)](assets/screenshots/dashboard-light.png)<br>**Monitoring Dashboard (Light)** |
| ![CH270-DIGITAL Display Control](assets/screenshots/device-ch270.png)<br>**Device Detail — CH270-DIGITAL** | ![Smart Fan Control](assets/screenshots/fan-control.png)<br>**Smart Fan Control & PWM Curve** |
| ![System Configuration](assets/screenshots/specs.png)<br>**Computer Configuration (Zero-WMI)** | ![Settings & Diagnostics](assets/screenshots/settings.png)<br>**Settings & Diagnostics** |

## Why DeepRust?

On Windows, the official DeepCool 1.2.18 Electron app plus its background services (`FanControlService`, `JZFSDisplayService`, `JZFSSensorBridgeServer`, `SensorWorker`) consumes **~750 MB of RAM** just to stream telemetry to a segment display. On Linux, there is no official DeepCool client at all.

**DeepRust** is engineered from scratch in Rust as a minimal, zero-bloat alternative:

- **Zero external dependencies in `deeprust-core` and `deeprustd`** — no `tokio`, no `serde`, no `sysinfo`, no `libhidapi`, no `libudev`, no `libusb`.
- **Direct OS interfaces**:
  - **Linux**: `/dev/hidraw*` for HID writes, persistent `/proc/stat` + `/proc/meminfo` handles, cached `/sys/class/hwmon/*` sensors, RAPL CPU watts, and `/sys/class/drm/*` GPU metrics (with optional lazy `nvidia-smi` fallback only if an NVIDIA GPU is present).
  - **Windows**: dynamic Win32 FFI (`hid.dll`, `setupapi.dll`, `kernel32.dll`, `powrprof.dll`, `pdh.dll`, `wtsapi32.dll`), native **ADLX** (AMD) and **NVML** (NVIDIA) GPU telemetry, plus optional **PawnIO** (`AMDFamily17`, `IntelMSR`, `LpcIO`) and **HWiNFO64 Shared Memory**.
- **Zero-GPU software GUI (`deeprust-gui`)**: `winit` + `softbuffer` + `fontdue` with an anti-aliased SDF / 7-segment display renderer and ordered `Barlow` + Cyrillic + CJK font fallback. No Electron, no WebKitGTK/WebView2, no OpenGL/Vulkan driver RSS.
- **Zero idle CPU spin**: sleeps in the OS event loop (`ControlFlow::WaitUntil`) between ticks and skips duplicate HID writes.
- **Tiny release builds**: Fat LTO, `opt-level = "z"`, `panic = "abort"`, stripped symbols.

| Component | Architecture | Dependencies |
|---|---|---|
| `deeprust-core` | Protocol encoders (`0x68` & classic), device table, config, fan curve engine (`fans.toml`/PWM, Nuvoton & ITE Super I/O), multi-vendor RGB (`rgb.toml`: ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome), sysinfo (SMBIOS/DMI), IPC, rolling logger, telemetry, HID | **0 crates** |
| `deeprustd` | Headless CLI (display + RGB) + background daemon + Linux Unix socket IPC + stdio MCP server (9 tools) | `deeprust-core` only |
| `deeprust-gui` | 7-screen suite (Monitoring, Specs, Devices, Detail, Fan Control, RGB Lighting, Settings & Diagnostics), auto-updater, mini-widget, EN/RU/ZH i18n, hotkeys, sleep/lock blanking, system tray | `winit`, `softbuffer`, `fontdue` (+ `ksni` on Linux) |

### Measured Resource Usage (Windows x86_64)

On **`v0.7.0`** release builds (`target/release/`): **398 KB** (`deeprustd.exe`, 407,040 B) and **1,014 KB** (`deeprust-gui.exe`, 1,037,824 B) — **1.38 MB total on disk**. Runtime memory below (measured on `v0.4.1`, same zero-GPU architecture) includes Windows OS DLLs (`pdh.dll`, GPU/HID libraries) and, for the GUI, the `softbuffer` framebuffer and `fontdue` font cache.

| Mode | Binary Size (`v0.7.0`) | Working Set (RAM) | Private Bytes | CPU (startup) |
|---|---:|---:|---:|---:|
| `deeprustd.exe --demo --dry-run` | 398 KB | 8.3 MB | 1.5 MB | 0.016 s |
| `deeprustd.exe --dry-run` *(live telemetry)* | 398 KB | **16.9 MB** | **3.7 MB** | 0.062 s |
| `deeprust-gui.exe --demo --minimized` *(EN)* | 1,014 KB | **31.8 MB** | **18.5 MB** | 0.062 s |
| `deeprust-gui.exe --demo` *(EN, dashboard)* | 1,014 KB | **39.2 MB** | **24.9 MB** | 0.094 s |
| `deeprust-gui.exe --minimized` *(live, EN)* | 1,014 KB | **31.8 MB** | **18.3 MB** | 0.078 s |

> Compared to the ~750 MB official DeepCool Electron suite and its background services on Windows, `deeprustd` uses **~3.7 MB private / ~16.9 MB working set**, and `deeprust-gui` uses only **~18.3–24.9 MB private / ~31.8–39.2 MB working set** (**~19–44× lighter!**). The system CJK font (`msyh.ttc`) is loaded lazily only when Simplified Chinese (`ZH`) is active.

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

> **Help verify your device!** If you test DeepRust on any unconfirmed or experimental model, please open a [Device Compatibility Report](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml) with the output of `deeprustd --list`, `deeprustd --dump-log`, and a quick photo or description of what the screen shows.

> **PSU mode note:** CH270-DIGITAL PSU mode (`0x05`/`0x06`, bytes `[28..38]`) works with **any** PSU — it does not require a DeepCool PSU. On Linux, DeepRust reads `/sys/class/hwmon/*` for digital PSU sensors (`corsairpsu`, `dr_power`, `power_supply`, etc.: power, temp, fan RPM); on Windows, it reads digital PSU sensors from HWiNFO64 Shared Memory when active. When no digital PSU sensor is exposed, it falls back to `cpu_power + gpu_power` and computes PSU load `%` if you pass `--psu-watts <W>` (or set `psu_rated_w` in config).

> **Keepalive note:** CH270-DIGITAL auto-blanks if no HID report arrives for several seconds. Keep `deeprustd` (or `deeprust-gui`) running — `deeprustd` sends a lightweight keepalive every `2s` even when sensor values are unchanged.

Documentation: [docs/PROTOCOL.md](docs/PROTOCOL.md) (wire protocol) · [docs/DESIGN.md](docs/DESIGN.md) (palette & typography) · [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md) (clean-room feature audit) · [docs/MCP.md](docs/MCP.md) (MCP server & Linux hotkeys).

### Motherboard Compatibility (Displays, Fan Control & RGB)

| Feature | Windows | Linux |
|---|---|---|
| **DeepCool Digital displays & telemetry** | **Any motherboard** (standard USB HID `0x3633:*`) | **Any motherboard** (`/dev/hidraw*`, `hwmon`, `RAPL`, `drm`) |
| **Smart Fan Control (PWM curves)** | Via PawnIO `LpcIO.bin`: **Nuvoton `NCT677x`/`NCT679x`** — RPM + PWM with BIOS SmartFan restore (✅ verified on an ASUS `NCT6799D` board); **ITE `IT8620E`/`IT8625E`/`IT8628E`/`IT8655E`/`IT8665E`/`IT8686E`/`IT8688E`/`IT8689E`/`IT8696E`/`IT8721F`/`IT8728F`/`IT8771E`/`IT8772E`/`IT8792E`/`IT8795E`** (most Gigabyte boards, many ASRock/ASUS/MSI) — 16-bit RPM + PWM with SmartGuardian restore (❓ awaiting community hardware confirmation); **Nuvoton `NCT6683D`/`NCT6686D`/`NCT6687D`** (common on MSI) — **read-only RPM** (❓ unconfirmed). HWiNFO64 Shared Memory remains an RPM-only alternative. | **Any board with a kernel `hwmon` PWM driver** — `nct6775`, `nct6683`, `nct6687`, `it87`, `f71882fg`, `w83627ehf`, `asus_ec_sensors`/`asus_wmi_sensors` (✅ verified with `nct6775` on an ASUS `nct6799` board), plus USB fan/AIO hubs exposed via `hwmon` (`corsaircpro`, `nzxt_smart2`, `nzxt_kraken2/3`, `aquacomputer_d5next`, `gigabyte_waterforce`). Channels use the driver's `fanN_label` names when available. |
| **ARGB / Fan RGB Lighting** | Zero-admin USB HID: **ASUS Aura** (`0x0B05`, 14 PIDs — ✅ verified on hardware); **MSI Mystic Light** (`0x1462`, 185-byte report `0x52`, known MS-7xxx PIDs + `7a00..=7eff` report-verified), **Gigabyte RGB Fusion 2.0** (`0x048D`, PIDs `8297`/`5702`/`5711`), **ASRock Polychrome** (`0x26CE`, PID `01a2`) — ❓ awaiting community hardware confirmation | Same 4 USB HID vendors via `/dev/hidraw*` (udev rules included in `70-deeprust.rules`; ASUS Aura ✅ verified, MSI/Gigabyte/ASRock ❓ awaiting community confirmation) |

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
  - **PawnIO** (optional, not bundled in DeepRust; **requires Administrator rights**): if [PawnIO](https://pawnio.eu) is installed (`%ProgramFiles%\PawnIO\PawnIOLib.dll`), place official signed modules from [`namazso/PawnIO.Modules`](https://github.com/namazso/PawnIO.Modules/releases) — `AMDFamily17.bin` (Ryzen 17h–1Ah `Tctl/Tdie` + RAPL PPT), `IntelMSR.bin` (Intel DTS + RAPL), and/or `LpcIO.bin` (Super I/O motherboard fans: Nuvoton NCT677x/679x RPM + PWM, ITE IT86xx/IT87xx RPM + PWM, Nuvoton NCT6683D/6686D/6687D read-only RPM) — into `%ProgramFiles%\PawnIO\modules\` or `%ProgramFiles%\PawnIO\`.
  - When PawnIO needs elevation, `deeprust-gui` shows a one-click **Run as Admin** button (standard Windows UAC prompt).
  - **HWiNFO64 Shared Memory** (optional): enable *Shared Memory Support* in HWiNFO64 to expose CPU temp/power, motherboard/case fan RPMs, and digital PSU sensors (`Global\HWiNFO_SENS_SM2`).
- **System Tray, Global Hotkeys, Sleep/Lock, Auto-Update & Autostart**: `deeprust-gui` provides a native Win32 system tray icon (`Shell_NotifyIconW`, supports `--minimized` and a **Tray Icon** toggle), close-to-tray, global hotkeys (`Ctrl+Alt+D` power, `Ctrl+Alt+M` mode, `Ctrl+Alt+L` RGB toggle, `Ctrl+Alt+S` RGB scene), sleep/lock display blanking (`WM_POWERBROADCAST` / `WM_WTSSESSION_CHANGE`), one-click Autostart (`schtasks /RL HIGHEST` when elevated or `HKCU\Run`), built-in SHA-256 verified auto-updates from GitHub Releases, and `ABOVE_NORMAL` priority mode.

### Linux

All CPU, GPU, motherboard, and digital PSU sensors work natively out of the box through `hwmon` / `RAPL` / `drm` with no extra setup.

#### 1. One-command install

```bash
# latest prebuilt release
curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash

# or from a git clone (builds with cargo, then installs)
./packaging/install.sh

# or from an extracted release tarball
./install.sh
```

The installer handles everything: udev rules (non-root `/dev/hidraw*` access for DeepCool displays and ASUS Aura / MSI Mystic Light / Gigabyte RGB Fusion 2.0 / ASRock Polychrome RGB controllers, readable RAPL CPU power, and writable motherboard hwmon PWM), a tmpfiles rule making the SMBIOS/DMI table readable for RAM module specs, binaries into `~/.local/bin`, the desktop entry and icon, the `deeprustd.service` user unit, and starts the daemon. Uninstall with `./packaging/install.sh --uninstall`.

#### 2. Launch GUI

```bash
deeprust-gui        # Auto-connect to daemon, USB device, or Demo mode
deeprust-gui --demo # Launch with synthetic telemetry (does not touch HID)
```

If `deeprustd` is already running, `deeprust-gui` communicates with it over `$XDG_RUNTIME_DIR/deeprust.sock` without contending on `/dev/hidraw*`. If no daemon or device is active, the GUI seamlessly falls back to direct USB mode or Demo telemetry mode. On Linux, bind your desktop environment's global shortcuts to `deeprustd --toggle-power` and `deeprustd --next-mode` (examples in [docs/MCP.md](docs/MCP.md)).

On Linux, `deeprust-gui` provides a native StatusNotifierItem system tray (KDE/GNOME AppIndicator, Waybar, Quickshell, etc.): clicking the icon opens the window and the context menu mirrors the Windows tray. Global hotkeys are off by default (`hotkeys_enabled` is forced to `false`) — use desktop environment shortcuts as shown above. **Autostart** writes `~/.config/autostart/deeprust.desktop` with `--minimized`, so login starts hidden in the tray instead of popping up the window; launching `deeprust-gui` again shows the existing window through the single-instance socket, and closing the window hides it back to the tray. If no tray host is running, `--minimized` falls back to a visible window. For motherboard fan control, load your board's Super I/O driver (`nct6775`, `it87`, etc.) via `sudo sensors-detect` / `sudo modprobe nct6775`, and persist it across reboots with e.g. `echo nct6775 | sudo tee /etc/modules-load.d/deeprust-sensors.conf`; the installer's udev rule makes the exposed `pwm*` channels writable by the user daemon.

## CLI Usage

### `deeprustd`

```bash
deeprustd --list                               # List connected DeepCool devices
deeprustd --list-rgb                           # List detected USB RGB controllers (ASUS/MSI/Gigabyte/ASRock)
deeprustd --list-supported                     # Print full supported PID catalog
deeprustd --status                             # Inspect live sensors, PSU & hwmon fans
deeprustd --dump-log                           # Print diagnostic report + tail of deeprust.log
deeprustd --mode cpu --unit c --interval 3     # Run in CPU mode, °C, 3s clock/fan rotation
deeprustd --mode auto --cycle-modes cpu,gpu    # Cycle only CPU -> GPU automatically
deeprustd --mode psu --psu-watts 750           # PSU mode with rated wattage for load %
deeprustd --toggle-power                       # Toggle display power via Linux daemon IPC
deeprustd --next-mode                          # Cycle CPU -> GPU -> PSU -> AUTO via IPC
deeprustd --mcp                                # Run stdio JSON-RPC MCP server (9 tools, docs/MCP.md)
deeprustd --rgb-status                         # Show RGB lighting config & detected controller info
deeprustd --rgb-scene game --rgb-brightness 85 # Apply RGB scene & brightness
deeprustd --rgb-mode static --rgb-color #00D8F5 --rgb-save-mcu # Set color & commit to MCU
deeprustd --rgb-off                            # Turn off fan RGB lighting
deeprustd --demo --dry-run --once --packet-hex # Inspect packets without writing HID
deeprustd --off                                # Blank the display and exit
```

### `deeprust-gui`

```bash
deeprust-gui                                   # Launch 7-screen suite GUI (auto-detects theme & language)
deeprust-gui --demo --compact                  # Compact floating preview with synthetic telemetry
deeprust-gui --theme light --lang zh           # Session override: Light theme, Simplified Chinese
deeprust-gui --page rgb                        # Open directly on Fan / ARGB Lighting
deeprust-gui --tab diag                        # Open directly on Settings & Diagnostics
deeprust-gui --minimized                       # Start hidden in the system tray (Windows and Linux; falls back to visible without a tray)
```

## Configuration & Logs

- **Config file**: `~/.config/deeprust/config.toml` (Linux) or `%APPDATA%\DeepRust\config.toml` (Windows).
- **Fan control file**: `~/.config/deeprust/fans.toml` (Linux) or `%APPDATA%\DeepRust\fans.toml` (Windows).
- **RGB lighting file**: `~/.config/deeprust/rgb.toml` (Linux) or `%APPDATA%\DeepRust\rgb.toml` (Windows), hot-reloaded by `deeprust-gui` when edited via CLI or MCP.
- **Rolling log file**: `~/.config/deeprust/deeprust.log` (Linux) or `%APPDATA%\DeepRust\deeprust.log` (Windows), automatically rotated at ~512 KB to `deeprust.log.1`.

```toml
screen_on = true
mode = "cpu"
auto_cycle = true
unit = "c"
rotate_secs = 3
poll_ms = 1000
fan_sensor = ""
blank_on_exit = false
blank_on_sleep = true
blank_on_lock = false
device_serial = ""
psu_rated_w = 0
hide_to_tray = true
show_tray_icon = true
high_priority = false
theme = "system"        # "system", "dark", or "light"
language = "system"     # "system", "en", "ru", or "zh"
warn_temp_c = 75        # 40..=110 °C (preview warning color)
crit_temp_c = 88        # 45..=115 °C, >= warn_temp_c (preview + ak-classic HW alert)
cycle_cpu = true        # Include CPU in AUTO cycle (or alias: cycle_modes = "cpu,gpu")
cycle_gpu = true        # Include GPU in AUTO cycle
cycle_psu = true        # Include PSU in AUTO cycle
hotkeys_enabled = false  # Windows global hotkeys: Ctrl+Alt+D / M / L / S
compact_mode = false    # Compact mini-widget window
always_on_top = false   # Keep window pinned above other windows
auto_update = true      # Background SHA-256 verified GitHub Releases check
```

`fans.toml` (smart fan control, safe BIOS failsafe default):

```toml
motherboard_control = true              # true = keep BIOS/SmartFan control (safe default)
channel_count = 5

fan0_name = "Fan #1"
fan0_preset = "standard"                # silent, standard, performance, full_speed, custom
fan0_curve = "30:25,50:40,65:55,80:75,100:100"
fan0_ramp_up = 2                        # 0 (slowest/smoothest) ..= 4 (instant)
fan0_ramp_down = 2                      # 0 (slowest/smoothest) ..= 4 (instant)
fan0_synced = false
```

`rgb.toml` (multi-vendor USB motherboard/fan lighting — ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome):

```toml
enabled = true
mode = "static"                         # static, breathing, rainbow_wave, dual_gradient, temp_reactive, hw_rainbow, ...
primary_color = "#D95826"
secondary_color = "#00D8F5"
brightness = 80                         # 0..=100
speed = 5                               # 1..=10
target_channel = "all"                  # "all" or 0..=3
night_enabled = false                   # optional scheduled brightness cap
off_on_sleep = true
off_on_exit = false
```

- **Auto-cycle (`auto_cycle = true`)**: enabled by default — rotates through enabled modes in `CPU (GHz) → CPU (RPM, when > 0) → GPU → PSU` order. Without a fan RPM sensor (`fan_rpm == 0`), CPU mode stays on clock speed (`0x02`) instead of alternating to `0 RPM`. Use `cycle_cpu` / `cycle_gpu` / `cycle_psu` (or the shorthand `cycle_modes = "cpu,gpu"` / `--cycle-modes`) to restrict the rotation.
- **Diagnostics & bug reports**: open **Settings & Diagnostics** in `deeprust-gui` and click **Copy Log** or **Open Log**, or run `deeprustd --dump-log` to capture version, OS, config, USB VID/PID/serial/protocol, telemetry backend, last TX packet hex, and the tail of `deeprust.log`.

## MCP Server (Optional)

DeepRust includes a lightweight, zero-dependency stdio JSON-RPC 2.0 **MCP server** (`deeprustd --mcp`) exposing **9 tools** — `list_devices`, `get_status`, `get_config`, `set_mode`, `set_power`, `get_log`, `get_specs`, `get_rgb_status`, and `set_rgb_lighting` — so AI assistants and automation tools can inspect telemetry, hardware specs, and config or control your display and RGB lighting safely. See [docs/MCP.md](docs/MCP.md) for client configuration snippets and Linux hotkey examples.

## Contributing

Contributions, bug reports, and **hardware verification reports** for unconfirmed DeepCool Digital devices (especially native Linux real-hardware runs!) are very welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) for details.

## Clean-Room & Licensing

DeepRust is licensed under the **MIT License** ([LICENSE](LICENSE)). All code is written independently from scratch. Protocol notes and UI parity analysis were verified against DeepCool 1.2.18 static analysis (see [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md)) and read-only HID descriptors; no proprietary assets, fonts, or GPL-licensed source code are included.
