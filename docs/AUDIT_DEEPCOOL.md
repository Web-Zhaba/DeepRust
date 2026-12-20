# DeepCool 1.2.18 Clean-Room UI & Action Logic Audit

> **Clean-room notice:** This document records **observed UI structure, control ordering, and user action logic** from a static inspection of `DeepCool-1.2.18-setup.exe` for interoperability with DeepRust. It contains **zero copied source code, zero proprietary media, and zero bundled assets**. Monitoring graphs (`/`) and profile/preset switching are **explicitly excluded** per Stage 1 scope.

---

## 0. Target & Evidence Ledger

| Item | Value |
|---|---|
| Target Installer | `DeepCool-1.2.18-setup.exe` (PE32 x86, 440,222,464 bytes, NSIS-3 Unicode) |
| Installer SHA-256 | `482afac80190f57472fcf471b8ee11e4c4c8c1b48442fd6005892b5e54ac9880` |
| Unpacked App Bundle | Electron `app.asar` (293,775,543 bytes, 27,449 files, integrity verified) |
| `app.asar` SHA-256 | `98787b9244f1ba8382df58998400583b11783fdf20c3da9ba4a68a4545923072` |
| Product Version | `1.2.18` (`cn.deepcool.com`, Copyright © 2026) |
| Renderer Stack | Electron + Vue 3 + Pinia + Vue Router 4 (hash history) + Element Plus + Vite |
| Main Process Stack | V8 bytecode-compiled (`out/main/index.jsc` loaded via `out/main/bytecode-loader.js`) |
| Extraction Boundary | Scratch directory only (`.../scratch/deepcool_audit/`); no proprietary files extracted into `f:\DeepRust`. |

### Craft Anything Evidence IDs

| Evidence ID | Operation | Confidence | Summary |
|---|---|---|---|
| `ev_207d3656515ac8faf6c550b43afad72870daba8a5c4751689e96a78a8784848f` | `core_target_triage` | inferred | Identified PE32 x86 installer with MSVC stub and Nullsoft (`nsis`) marker. |
| `ev_4d570244677e359b073c8b62a7dbfa023736a2bedefedd74ff24fa456a87110a` | `core_archive_show` (installer) | observed | Confirmed Craft Anything treats PE/NSIS installers as a single opaque file (extraction done via host `7-Zip 26.06` to scratch dir). |
| `ev_8703dc1f4518c256851175d26851d6641f314c92f702b6821edc08f5383c5c5c` | `native_pe_resources_list` | observed | 28 PE resources, 1 icon group, version `1.2.18.0`, product `"DeepCool"`, company `"cn.deepcool.com"`. |
| `ev_ca7bb8015ebc19a96614ec23faaee3f776d7c06a1c25e6998b362248ebe58fcc` | `core_archive_show` (`app.asar`) | observed | Verified `app.asar` integrity (30,855 entries / 27,449 files, zero contradictions). |
| `ev_1394b6fbe19cd377ce407a77c1540d50aad22cf78a80a1679789c5621b71f72a` | `js_app_map` (`app.asar`) | derived | Mapped 108 source files, Vite bundler, 7 top-level routes, `localStorage`/`sessionStorage` keys, and IPC calls. |

> **Container unpacking note:** Craft Anything's `core_archive_extract` only supports ZIP-based packages and Electron ASAR directly (not NSIS). The NSIS container's inner `$PLUGINSDIR\app-64.7z` -> `resources\app.asar` was extracted statically into the scratch directory using `7-Zip 26.06`, and `app.asar` was then opened and mapped directly inside Craft Anything.

---

## A. Screen & Flow Breakdown of DeepCool 1.2.18

### A.1 First-Run & Startup Flow

Observed in `out/renderer/launch.html`, `out/preload/worker.js` (lines 1996–2054), and `out/renderer/assets/index-81d53aea.js` (`App`, lines 44690–44771; `ev_1394b6fbe19cd377ce407a77c1540d50aad22cf78a80a1679789c5621b71f72a`):

1. **Splash window (`launch.html`):** Full-bleed dark draggable window with centered brand logo, hidden 212×3 px teal progress bar (`#0acdcd`), and bottom status prompt.
2. **One-shot load guard:** On `window.load`, `worker.js` checks `sessionStorage.getItem("firstLoad") === null`; if unset, marks it `"true"` and invokes `checkUpdate()`.
3. **Pending-update gate:** Calls `ipcRenderer.invoke("worker/check-unupdate")`. If a pending update requires exit, calls `sys/exit`. Otherwise displays `"Loading App..."`, waits 200 ms, and invokes `worker/ready`.
   - On error, hides progress bar, displays `"<error>, app will load..."`, waits 2,000 ms, then proceeds to `worker/ready`.
4. **Main window initialization (`App`):**
   - `onBeforeMount`: starts USB hotplug listener (`useUsb()`) and fetches persisted settings via `api.app.getSetting()` (`launch`, `temperatureDisplay`, `language`, `version`), then applies `locale.value = settingStore.language`.
   - `onMounted`: calls `api.sys.checkMediaComponents()`. If missing components flag is returned, shows a warning dialog offering **Yes** (`restartSystem()`) or **No** (`exitApp()`).
   - Suppresses `Ctrl+Shift+R`, `Tab`, and `F11` keyboard shortcuts globally in the renderer.
5. **No onboarding wizard / no login / no EULA modal:** First launch lands directly on `/` (home dashboard — excluded monitoring view). Newer LCD devices invoke per-device `checkFirstEnter` / `completeGuide` IPC calls for first-time contextual tips (only referenced once in the renderer for `L086`; classic digital coolers have none).

### A.2 Window Chrome & Navigation Structure

Observed in `out/renderer/assets/index-81d53aea.js` (Header lines 38739–38822, Sidebar Menu lines 24570–24833, Router lines 44828–44980; `ev_1394b6fbe19cd377ce407a77c1540d50aad22cf78a80a1679789c5621b71f72a`) and `out/renderer/assets/Layout-938023e2.js`:

- **Top Header Bar (custom frameless chrome):**
  - Left: Brand logo mark (+ optional regional co-branding emblem when `coBrandStatus` is true).
  - Center: Draggable window region.
  - Right: Three standard window buttons — Minimize (`sys/minimize-window`), Maximize/Restore toggle (`sys/maximize-window` / `sys/unmaximize-window`, synced via `window-change` IPC event), and Close (`sys/close-window`).
- **Left Icon-Only Navigation Rail:**
  - Active item displays a vertical accent bar on its left edge; every icon shows a hover tooltip with the localized section title.
  - **Primary group (top-to-bottom):**
    1. `/` — Home Dashboard *(monitoring graphs excluded from audit)*
    2. `/spec` — Computer Configuration (system specs)
    3. `/devices` — Device list & nested device control pages
    4. `/fan-control` — Global Fan Control *(out of scope for DeepRust's display controller)*
  - **Divider**
  - **Bottom utility item:**
    5. `/setting` — Settings (shows a small notification dot when `isNeedUpdate` is true)
- **Subpage Breadcrumb Shell (`Layout`):**
  - Top title/breadcrumb (`title`, optional `/ subtitle` for active device model). Clicking the root breadcrumb navigates back to `/devices/?productName=<name>`.
  - Below: scrollable `content` slot and optional pinned `content-no-scroll` slot.
- **No theme toggle, no compact/mini mode, no always-on-top pin button** in either the header or sidebar.

### A.3 Multi-Device Behavior (`/devices`)

Observed in `out/renderer/assets/index-cc7e32c6.js` and `index-81d53aea.js` (`useDeviceStore` lines 38703–38738, `useUsb` lines 44582–44645):

- **Device List Card Layout:**
  - Vertical stack of full-width clickable cards.
  - **Left section:** 2-digit zero-padded SVG index (`01`, `02`, …), product name + localized category subheading (e.g., *Digital Air Cooler*, *Digital Smart Case*, *Digital Liquid Cooler*), and product thumbnail image.
  - **Right section:** Model-dependent live telemetry KPI strip (CPU Temp in global °C/°F unit, CPU Usage %, CPU Freq GHz, CPU Power W, GPU Temp, Fan/Pump RPM, RAM Used %) + right chevron arrow.
  - **Empty state:** Centered text `"Device Not Found"` when `deviceList.length === 0`. No inline rescan button or demo mode toggle.
- **Device Discovery & Aliasing:**
  - Calls `api.app.getDeviceList()` on mount and on every `usb-change` IPC event.
  - Normalizes legacy product name `"A400-DIGITAL"` to `"AK400-DIGITAL"`.
- **Navigation Dispatch:**
  - Clicking a card looks up `item.productName` in a hardcoded `routerMap` and navigates to `/devices/<family>/<serialNumber>?productName=<name>` (serial number scopes all per-device IPC calls, enabling simultaneous control of multiple connected coolers/cases).
- **Hotplug Disconnect Behavior:**
  - On any `usb-change` event, refreshes the device list; if the user is currently viewing any device detail route, forces `router.replace("/devices")` immediately (even if a different device changed).
- **Device Orientation Event:**
  - Listens for `worker/rotate-change` (re-inits device detail store) and `worker/rotate-focus-change` (modal alert warning the user the installation angle changed).

### A.4 Digital Display Control Screens & Action Logic

Focusing on the 7-segment / digital display product families relevant to DeepRust (excluding LCD media upload/cropper/theme-store flows and fan curves):

#### Family 1: `CH170/CH270/CH690/CH760-DIGITAL` & `AK400/AK500/AK620-DIGITAL-PRO` (`index-520ffd9c.js`)

Two-column split layout (`details_left` stacked controls + `details_right` live display preview).

**Exact control order (`CH170Active`, lines 1660–1790):**
1. **Display (`digitalDisplaySwitch`):** Boolean switch bound to `options.screenStatus` (`1` = On, `0` = Off). Immediately persists via `setDeviceInfo()`.
2. **Mode Selection (`modeSelection`):** Radio group bound to `mode.value` (`1` = `CPU`, `2` = `GPU`, `3` = `PSU`). Immediately persists via `setDeviceInfo()`.
3. **Interval between rotations (`ntervalBetweenRotations`):** Radio group bound to `motionMode.duration` with fixed options `3s` / `5s` / `7s`. Note: `onUpdated` coerces `0` to `3` automatically. Immediately persists via `setDeviceInfo()`.
4. **I/O Interface Settings (`ioInterfaceSettings`):** Dropdown for `CPU Fan I/O` (`options.cpuFanIOInterface`), listing `N/A` (`""`) plus headers returned by `api.app.getFanInterface()`. Immediately persists via `setDeviceInfo()`.

*(Note: On `AK400/500/620-DIGITAL-PRO`, only items 1 and 4 appear in the left column — `AkDisplay` and `AkActive` — while `RightActive400/500/620` renders the 7-segment preview.)*

#### Family 2: `AK400/AK500/AK620-DIGITAL`, `LS-SE-DIGITAL`, `AG-DIGITAL` (`index-ecc39007.js`, `index-bdd52a74.js`, `index-c84c8e8f.js`)

Two-column split: left controls card + right 7-segment bezel preview with ghost `888` backdrop (`#191919`), unit icons (°C / °F / %), 10-segment usage bar (`clamp(round(usage / 10), 1..10)`), and bottom numeric telemetry row.

**Control order (`AkDisplay`, lines 175–295):**
1. **Display Mode Settings:**
   - Note: *"Only one mode can be selected at a time"*.
   - **Regular Mode** switch (`mode.value` in `[1, 2]` -> turning off sets `3`; turning on sets `1`). When active, reveals nested radio group:
     - `1`: Display CPU temperature only (°C/°F)
     - `2`: Display CPU usage only (%) *(or CPU power W on `LS-SE-DIGITAL`)*
   - **Dynamic Mode** switch (`mode.value === 3` — *"temperature and usage change every 5 seconds"*). Mutually exclusive with Regular Mode.
2. **Warning Control (`AK` only):**
   - Switch bound to `options.rgbOptical` (`1` / `0`).
   - Hardcoded threshold copy: *"An alert will be triggered if the temperature exceeds 90°C/194°F"*.
   - Preview digits blink (`isBlink` CSS class) when temperature exceeds `90°C` / `194°F`.
3. **No Display Power switch** on classic `AK`/`LS`/`AG` pages (power-off is absent from these renderer views).

#### Family 3: `LD-Series` (`index-3f05b213.js`)

Two-column split: left single toggle card + right 3-row stacked 7-segment preview (CPU Power W / CPU Temp °C or °F / CPU Usage %) + bottom telemetry summary.
- **Digital Display Settings:** Single switch for **Leading Zero Display** (`mode.value` `1`/`0`). Immediately persists via `setDeviceInfo()`.

#### Family 4: `ASSASSIN IV` (`index-fbee6a9f.js`) & `AK620 GEN2` (`index-3cdd12b6.js`)

- **`ASSASSIN IV` control order (`ASSASSIN4Display`, lines 168–222):**
  1. Digital Display Settings — Leading Zero Display switch (`mode.value`).
  2. Display Settings — Turn Off Display switch (`options.screenStatus`).
  3. Temperature Alert — warning blink switch (`options.temperatureDisplay`; preview highlights `> 90°C`).
- **`AK620 GEN2` (`index-3cdd12b6.js`):**
  - Screen On / Off toggle (`ScreenClose` -> `api.AKG2.closeDisplay()`).
  - Temperature Alert toggle (`TempAlert` -> `api.AKG2.setTempAlert()`; preview blinks when `temperature > 90 && TempAlert`, plus a separate hardcoded fan-alert banner at `80°C` / `176°F`).

#### Common Persistence Pattern
- **Immediate apply, no Save button:** Every switch, radio, and dropdown calls `setDeviceInfo()` (or device-specific IPC setter) directly on `onChange`.
- **Global Fahrenheit formula:** `Math.floor(tempC * 1.8 + 32)` (applied uniformly across directives `v-temp`, `v-tempnum`, and `utils.toFahrenheit()`).

### A.5 Settings Screen (`/setting`) Order & Action Logic

Observed in `out/renderer/assets/index-b277ab68.js` (lines 83–687):

Vertical stack of **exactly 4 setting blocks**, in this order:

| # | Section | Control Type | State Key & Values | Action Logic |
|---|---|---|---|---|
| 1 | **Startup Settings** | Single toggle switch | `settingStore.launch` (`bool`, default `false`) | `onChange` -> `api.app.setSetting({ launch })`. Label: *"Start DeepCreative automatically"*. |
| 2 | **Temperature Unit** | Radio group | `settingStore.temperatureDisplay` (`0` = Celsius ℃, `1` = Fahrenheit ℉) | `onChange` -> `api.app.setSetting({ temperatureDisplay })`. Immediately updates all `v-temp` readouts & previews. |
| 3 | **Language** | Dropdown select | `settingStore.language` (11 values: `en`, `de`, `es`, `fr`, `it`, `pt`, `ru`, `ko`, `ja`, `zh-CN`, `zh-TW`) | `onChange` -> sets `vue-i18n` `locale.value`, calls `api.app.setSetting({ language })`, and on success writes `localStorage.setItem("lang", language)`. |
| 4 | **Update Settings** | Version text + 2 buttons + modal dialog | `version`, `isNeedUpdate`, `updateType[]` | Displays `Version : <x.y.z>`. **Check for Updates** opens 540 px modal -> calls `checkSoftwareUpdate()` + `checkFwUpdate()`, lists checkboxes with release notes, supports **Update Now**, **Update Later**, **Cancel Download**, **Close**. **Official Website** opens `https://www.deepcool.com` externally via `shell.openExternal`. |

**Controls explicitly ABSENT from `/setting` in DeepCool 1.2.18 renderer:**
- Theme selector (Light / Dark / System) — zero matches in `index-81d53aea.js`.
- Custom warning / critical temperature thresholds (hardcoded at `90°C` / `80°C` inside device views).
- Auto-blank on OS sleep / lock screen / app exit toggles.
- Close-to-tray preference toggle.
- Global hotkey toggles / bindings.
- Diagnostic logs viewer, copy-report button, or packet hex inspector.
- Polling rate selector.
- Compact / mini window or always-on-top toggle.
- Cycle-mode inclusion checkboxes (e.g., skip PSU in rotation).

### A.6 Computer Configuration Screen (`/spec`)

Observed in `out/renderer/assets/index-5a74e624.js`:
- Calls `api.app.getSystemInfo()` on mount.
- Renders a single vertical read-only card with 7 sections in order:
  1. Device Name
  2. System (OS)
  3. CPU
  4. GPU (list)
  5. Motherboard
  6. Memory (list)
  7. Storage Drives (list)

### A.7 Unknowns & Search Boundaries

Because `out/main/index.js` is a 71-byte stub loading V8 bytecode (`out/main/index.jsc`), static inspection of the renderer/preload JS cannot determine:
1. **System tray & close button semantics:** Whether `sys/close-window` hides to a Windows tray icon, shows a native dialog, or quits the process, and what items exist in any native tray menu. *(Search boundary: `out/renderer/**` and `out/preload/**`; `out/main/*.jsc` not decompiled.)*
2. **OS sleep/suspend/lock behavior:** Whether Electron `powerMonitor` blanks connected displays on system suspend or screen lock. *(Same boundary.)*
3. **Backend auto-cycle timer:** Whether `CH170`/digital auto-rotation runs in the main worker process and whether `mode.value` persists across restarts or resets on unplug. *(Same boundary.)*

*(These 3 open questions are recorded in the Craft Anything project ledger.)*

---

## B. Mapping to DeepRust `docs/DESIGN.md` & 3-Tab Architecture

### B.1 Visual System Translation

| Dimension | DeepCool 1.2.18 (Observed) | DeepRust Target (`docs/DESIGN.md`) |
|---|---|---|
| Color Philosophy | Dark charcoal + teal (`#008c8c` switches/radios, `#0acdcd` splash bar, `#000` splash bg, `#191919` ghost digits) | **Industrial matte, zero gradients, zero neon glows**; warm-tinted neutrals (`~42°` OKLCH hue), **no pure `#000000` or `#FFFFFF`** |
| Accent Color | DeepCool Teal (`#008c8c` / `#12807f`) | **Rust Orange**: `#d95826` (Dark), `#c44818` (Light), `#ef6c34` active digits / hover |
| Theme Modes | Single fixed dark appearance (no switcher) | **3 themes**: `Auto` (`system`, default), `Dark`, `Light` — persisted in `config.toml` |
| LCD Preview Bezel | Fixed dark bezel (`#191919` ghost segments) | Recessed `#0c0a09` (Dark) / **matte light LCD bezel `#e6dfd9` (Light)**; crisp 7-segment SDF renderer |
| Typography | `Roboto` + bundled icon-font glyphs + Element Plus defaults | **`Barlow`** (system lookup, zero bundled bytes) + tabular monospace (`Cascadia Mono` / `Consolas`) with `tabular-nums` for telemetry |
| Brand & Status Copy | `"DeepCreative"` / `"DeepCool HUB"`, regional co-branding | Plain, zero-duplication copy; semantic status colors (`#e08e26`/`#b86a0c` amber, `#d9483b`/`#c23429` red, `#2e9e6e`/`#1c7d54` green) |

### B.2 Navigation Consolidation (5 Routes → 3 Flat Tabs)

DeepCool scatters controls across 5 sidebar routes plus 20+ per-model subroutes. DeepRust consolidates all display-controller workflows into **3 flat top-level tabs** (plus compact/pin header toggles):

1. **`Device / Display`** — absorbs DeepCool's `/devices` (multi-device selector + empty state + hotplug) AND the core digital display controls from `/devices/akdigitalpro/*`, `akdigital/*`, `ls/*`, `ld-series/*`, `AG/*`, `ASSASSIN4/*`, `AK620G2/*` (live 7-segment SDF preview, display power, mode selection, auto-cycle mode filter, rotation interval, temperature unit, PSU rated W, fan header binding).
2. **`Settings`** — absorbs DeepCool's `/setting` (startup launch, temperature unit, language) AND promotes DeepRust's missing essentials (poll rate, configurable Warn/Crit alert thresholds replacing hardcoded 90°C, sleep/lock/exit auto-blanking, global hotkeys, tray behavior, theme switcher `Auto / Dark / Light`, language `Auto / EN / RU / ZH`).
3. **`Diagnostics & Logs`** — replaces DeepCool's read-only `/spec` page and omits DeepCool's cloud firmware updater, instead delivering actionable local observability (daemon/IPC backend status, discovered USB VID/PID/serial/protocol, config & log file paths, Live/Demo telemetry mode toggle, last TX packet hex, copy diagnostic report, open log file, Save confirmation, elevation notice).

*(Explicitly NOT ported: `/` monitoring graphs, `/fan-control` curves, cloud update checker/downloader, regional co-branding, LCD media upload/cropper/D-Cast.)*

### B.3 Design Decisions & Intentional Deviations

- **Dual-surface temperature unit:** Keep `°C / °F` prominent on `Device / Display` (fast access next to the preview) synced with the same config key (`unit`) rather than burying it exclusively inside Settings.
- **Explicit cycle filter & `AUTO` mode:** DeepCool `CH170` hardcodes `CPU -> GPU -> PSU` rotation at `3s / 5s / 7s`. DeepRust adds per-mode cycle checkboxes (`cycle_cpu`, `cycle_gpu`, `cycle_psu`) so users can skip unused rails (e.g., PSU), plus manual `CPU / GPU / PSU / AUTO` chips.
- **Configurable alert thresholds:** Replace DeepCool's hardcoded `90°C` / `80°C` thresholds with user-adjustable `warn_temp_c` (default `75`, clamp `40..=110`) and `crit_temp_c` (default `88`, clamp `45..=115`, `crit >= warn`), driving both preview amber/red states and `ProtocolFamily::AkClassic` hardware alert byte `[6]`.
- **Save vs immediate IPC apply:** Controls apply immediately over IPC when daemon is connected (matching DeepCool's live feel), while an explicit **Save** button persists `config.toml` and confirms with green saved state.
- **Compact & always-on-top window controls:** Add lightweight `Compact`/`Expand` and `Pin`/`Pinned` toggles in the header for desk-corner monitoring — a direct ergonomic upgrade over DeepCool's fixed large Electron window.

---

## C. Verification Checklist: Original Screen → DeepRust Screen → Action Logic Parity

Use this table for **Stage 4 (Implementation)** and **Stage 7 (Verification)**:

| # | Original DeepCool 1.2.18 Screen / Control | DeepRust Screen / Control | Action Logic Parity & Notes | Status (Stage 4/7) |
|---|---|---|---|---|
| 1 | Splash (`launch.html` + `worker.js`) -> direct landing (no EULA/login) | Immediate native window launch (`deeprust-gui`) | Opens directly to `Device / Display` with zero onboarding wall or login prompt. | ☐ Verify |
| 2 | Header window chrome (min/max/close) | Native titlebar + `Compact`/`Pin` toggles | Minimize/close work; adds compact mini view + always-on-top pin; respects tray setting when configured. | ☐ Verify |
| 3 | Left rail navigation (5 routes) | 3 flat tabs: `Device / Display`, `Settings`, `Diagnostics & Logs` | Single-click tab switching; zero hidden subroutes; monitoring graphs & fan-control excluded. | ☐ Verify |
| 4 | `/devices` list cards + empty state (`"Device Not Found"`) | `Device / Display` header device selector + badge (`Daemon Live` / `Demo` / `Rescan`) | Shows discovered USB devices with model/serial; empty state falls back clearly with rescan + Demo toggle. | ☐ Verify |
| 5 | `usb-change` hotplug listener (redirects to `/devices`) | Daemon hotplug / rescan handling | Re-enumerates devices cleanly without crashing or leaving stale handle state. | ☐ Verify |
| 6 | Live 7-segment preview (`RightActive*`) + ghost `888` + bottom telemetry strip | `Device / Display` SDF 7-segment preview bezel | Crisp digits, ghost backdrop, unit icon, active mode label, standby state when screen off; light matte bezel `#e6dfd9` in Light theme. | ☐ Verify |
| 7 | `CH170` / `AK Pro`: Digital Display Switch (`options.screenStatus`) | `Device / Display` → `Power: On / Off` | Immediately toggles `cfg.screen_on` via IPC (`SET screen_on=...` / `TOGGLE_POWER`). | ☐ Verify |
| 8 | `CH170`: Mode Selection (`CPU` / `GPU` / `PSU`) + `AK`/`LS`/`AG` Dynamic mode | `Device / Display` → `Mode: CPU / GPU / PSU / AUTO` | Mutually exclusive selection; `AUTO` enables cycling; manual stops cycling; hotkey `NEXT_MODE` rotates `CPU -> GPU -> PSU -> AUTO -> CPU`. | ☐ Verify |
| 9 | `AK`/`LS`/`AG` dynamic 5s toggle + `CH170` rotation interval (`3s` / `5s` / `7s`, default `3s`) | `Device / Display` → `Interval` + `Cycle Filter` (`CPU`/`GPU`/`PSU`) | Rotates only enabled modes in `CPU -> GPU -> PSU` order; fallback to `cfg.mode` if all unchecked. | ☐ Verify |
| 10 | `/setting` → Temperature Unit (`0`=°C / `1`=°F, `floor(C*1.8+32)`) | `Device / Display` → `Unit: °C / °F` | Updates preview, hardware payload, and config immediately using identical `C -> F` conversion. | ☐ Verify |
| 11 | `CH170` PSU / `AK Pro` CPU Fan I/O (`options.cpuFanIOInterface`, `N/A` + headers) | `Device / Display` → `PSU Rated` + `Fan Header: Auto / ...` | Binds rated PSU wattage (or `Off`) and selected fan header RPM readout. | ☐ Verify |
| 12 | `AK` Warning Control / `ASSASSIN4` & `AK620G2` Temp Alert (hardcoded 90°C blink) | `Settings` → `Alerts: Warn / Crit` (`75°C` / `88°C` defaults) | Clamps Warn `40..=110`, Crit `45..=115`, enforces `crit >= warn`; drives preview warning + `AkClassic` byte `[6] = 1` when `cpu_temp_c >= crit_temp_c`. | ☐ Verify |
| 13 | `/setting` → Startup Settings (`launch` bool) | `Settings` → `System: Start on login` | Toggles OS autostart entry and persists in config. | ☐ Verify |
| 14 | *(Opaque in `main.jsc`)* Close-to-tray / background behavior | `Settings` → `System: Tray` + tray menu | Tray menu exposes Open, CPU/GPU/PSU, Auto toggle, Power toggle, Quit; localized in EN/RU/ZH. | ☐ Verify |
| 15 | *(Opaque in `main.jsc`)* OS sleep/lock screen blanking | `Settings` → `Auto-Blank: Sleep / Lock / Exit` | Configurable `blank_on_sleep` (default `true`), `blank_on_lock` (default `false`), `blank_on_exit`. | ☐ Verify |
| 16 | *(Not in DeepCool)* Global hotkeys | `Settings` → `Hotkeys` (`Ctrl+Alt+D / M`) | Enables/disables global shortcuts for `TOGGLE_POWER` and `NEXT_MODE`. | ☐ Verify |
| 17 | *(Not in DeepCool)* UI Theme (fixed dark) | `Settings` → `Theme: Auto / Dark / Light` | Live-switches full `DESIGN.md` palette (including `#e6dfd9` light LCD bezel); persists `theme = "system"|"dark"|"light"`. | ☐ Verify |
| 18 | `/setting` → Language (11 options, persisted + `localStorage.lang`) | `Settings` → `Language: Auto / EN / RU / ZH` | Live-switches all UI strings & tray labels using multi-tier font fallback (Barlow → System Sans Cyrillic → System CJK). | ☐ Verify |
| 19 | `/spec` System specs read-only card | `Diagnostics & Logs` tab | Displays version, OS/arch, backend status, USB VID/PID/serial/protocol, config/log paths, Live/Demo switch, last TX packet hex, copy report, open log. | ☐ Verify |
| 20 | `UpdateDialog` (cloud firmware/hub updater) | *(Intentionally omitted)* | DeepRust stays zero-bloat, offline-first, and local-only; no remote telemetry or auto-updater calls. | ☐ N/A (excluded) |
| 21 | `/` Dashboard graphs & `/fan-control` curves | *(Explicitly excluded from audit & scope)* | Out of scope per project brief. | ☐ N/A (excluded) |
