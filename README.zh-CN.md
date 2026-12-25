**[English](README.md) | [Русский](README.ru.md) | [中文](README.zh-CN.md)**

# DeepRust

![DeepRust](assets/deeprust.png)

[![最新版本](https://img.shields.io/github/v/release/Web-Zhaba/DeepRust?style=flat-square)](https://github.com/Web-Zhaba/DeepRust/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/Web-Zhaba/DeepRust/ci.yml?branch=main&style=flat-square)](https://github.com/Web-Zhaba/DeepRust/actions/workflows/ci.yml)
[![许可证: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
[![平台](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-00b894?style=flat-square)](#快速开始)
[![Rust](https://img.shields.io/badge/written%20in-Rust-orange?style=flat-square)](https://www.rust-lang.org/)

超轻量、开源的 **Rust 驱动程序与纯软件渲染 GUI 套件（`v0.7.0`）**，支持 **Windows** 与 **原生 Linux** 上的 **DeepCool Digital（九州风神数显）** 设备（智能数显机箱、风冷散热器及一体式水冷）—— 以约 1.4 MB 的原生二进制套件和完整的 7 屏控制面板（含多厂商主板 ARGB 灯光、广泛的 Super I/O 与 `hwmon` 风扇支持以及内置自动更新）替代约 750 MB 的官方 DeepCool Electron 套件。

> **Linux 一键安装：** `curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash`

> **硬件验证状态：** 目前仅 **CH270-DIGITAL (`3633:0016`)** 已在实体硬件上**确认可用**。下文列出的其余 DeepCool Digital 型号均基于静态协议分析实现，在用户完成实机测试前仍标记为**未确认**。如果你拥有其中任意型号，欢迎提交 [设备兼容性报告](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml)！

> **Windows 依赖说明（PawnIO）：** DeepRust 本身不包含 Electron/WebView2 等运行时框架（`deeprust-core` 与 `deeprustd` 为零外部 crate）。在 **Linux** 上通过 `hwmon`、`RAPL` 和 `/dev/hidraw*` 开箱即用。但在 **Windows** 上，完整功能**并非完全零依赖**：读取 **CPU 温度/功耗** 及控制 **主板风扇** 需要内核级驱动 —— DeepRust 支持可选的第三方签名驱动 **[PawnIO](https://pawnio.eu)** 及官方模块（`AMDFamily17.bin`、`IntelMSR.bin`、`LpcIO.bin`，位于 `%ProgramFiles%\PawnIO\modules\`，**未内置**，需要管理员权限/UAC），或使用 **HWiNFO64 共享内存** 作为替代。风扇控制页面已提供一键 **安装 PawnIO**、**安装模块** 与 **迁移模块** 按钮。基础 CPU 占用/频率、内存、GPU（ADLX/NVML）及电源估算无需 PawnIO。

## 项目完成度

仅当以下**全部三项**标准同时满足时，项目才视为达到 **100%**：

1. DeepCool Digital 目录中的全部 20 款设备均已在实体硬件上验证可用。
2. 与官方 DeepCool 1.2.18 套件实现完整功能对等 —— 涵盖监控面板、电脑配置（硬件信息）、设备列表、设备详情、智能风扇控制与设置诊断。
3. 在原生 Linux 实体硬件上确认稳定运行（而不仅限于 CI 构建通过）。

```text
总体进度:                [██████████████░░░░░░]  68%  (三项标准均值: 5% / 100% / 100%)

设备硬件验证             [█░░░░░░░░░░░░░░░░░░░]   5%  (1 / 20 款设备已实机确认)
完整功能对等 (v0.7.0)    [████████████████████] 100%  (监控、配置、设备、风扇控制、RGB、设置)
Linux 实机测试           [████████████████████] 100%  (已在实体硬件确认；CH270-DIGITAL、hwmon、SMBIOS)
Windows 套件 (v0.7.0)    [███████████████████░]  95%  (已实机验证；CH270-DIGITAL)
```

> **说明：** 早期版本的进度条排除了监控图表与风扇控制。自 `v0.3.0` 起，进度条按**完整 100% 标准**如实评估上述三项发布门槛（20 款设备实机验证、DeepCool 1.2.18 全功能对等、原生 Linux 实机测试）。关于 DeepCool 1.2.18 的净室（clean-room）审计，请参阅 [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md)。

## v0.7.0 更新亮点

- **多厂商 USB HID 主板 ARGB 灯光控制（零外部依赖）** —— 在 **ASUS Aura USB**（`0x0B05`，扩展至 14 个 PID —— ✅ 已实机验证）之外，新增 **MSI Mystic Light USB**（`0x1462`，185 字节 Feature Report `0x52`，读-改-写保留未改动灯区并安全重置 `save_data`）、**Gigabyte RGB Fusion 2.0 USB**（`0x048D`，PID `8297`/`5702`/`5711`）及 **ASRock Polychrome USB**（`0x26CE`，PID `01a2`）（MSI/Gigabyte/ASRock 待社区实机确认）。
- **广泛的 Windows Super I/O 与 Linux `hwmon` 风扇/传感器支持** —— Windows PawnIO `LpcIO.bin` 新增 **15 款 ITE IT86xx/IT87xx 芯片**（`IT8721F`、`IT8728F`、`IT8771E`、`IT8772E`、`IT8620E`、`IT8625E`、`IT8628E`、`IT8655E`、`IT8665E`、`IT8686E`、`IT8688E`、`IT8689E`、`IT8696E`、`IT8792E`、`IT8795E` —— 16 位转速 + PWM 与 SmartGuardian BIOS 恢复）和 **Nuvoton `NCT6683D`/`NCT6686D`/`NCT6687D`**（安全只读转速），与 `NCT677x`/`NCT679x` 并列；Linux `hwmon` 支持 `fanN_label`、更多 Super I/O 与 USB 风扇/水冷集线器（`nct6683`/`nct6687`、`it87`、`f71882fg`、`w83627ehf`、`asus_ec_sensors`、`corsaircpro`、`nzxt_smart2`、`nzxt_kraken2/3`、`aquacomputer_d5next`、`gigabyte_waterforce`、`zenpower`、`gigabyte_wmi`、`msi-ec`），并严格排除 GPU 风扇（`amdgpu`/`radeon`/`nouveau`/`i915`/`xe`）。
- **GUI、CLI、MCP 与 Linux 安装脚本升级** —— RGB 页面与设置诊断卡片展示控制器厂商（EN/RU/ZH），新增 `deeprustd --list-rgb` 参数，在 `--rgb-status` 与 MCP `get_rgb_status`/`set_rgb_lighting` 中加入 `vendor` 字段，扩展 `packaging/70-deeprust.rules` 多厂商规则，在 `packaging/install.sh` 中新增硬件检测提示，并将单元测试扩展至 **157 项**。

### 早期版本（`v0.6.0`）

- **风扇 / ARGB 灯光控制** —— `deeprust-gui` 新增第 7 屏灯光页面，内置实时 LED 光环预览、基础页（2D SV/色相取色器、#HEX、预设色、收藏夹、工作/游戏/夜间场景、14 种软件与硬件 MCU 模式）与高级页（通道 `all`/`0..3`、灯珠数量、温度曲线、夜间降亮计划、主题色同步、高温闪烁、休眠/退出关闭），支持 Windows 全局快捷键（`Ctrl+Alt+L` / `Ctrl+Alt+S`）、托盘菜单、`deeprustd --rgb-*` CLI 与 MCP 工具 `get_rgb_status` / `set_rgb_lighting`。
- **内置 SHA-256 校验自动更新** —— `deeprust-gui` 在后台检查 GitHub Releases，使用零外部依赖的纯 Rust 实现校验压缩包和提取后可执行文件的 SHA-256，并在 Windows 上通过 `.old` 备份/回滚（只读目录支持 UAC 提权）、Linux 上通过原子替换安全完成更新。
- **原生 Linux 托盘与单实例守护** —— 集成 StatusNotifierItem 系统托盘（`ksni`）、`--minimized` 隐藏自启、基于抽象 Unix socket 的单实例窗口激活，以及 Windows/Linux 托盘图标显示开关。
- **安全与稳定性加固** —— Windows Aura HID 改用带超时的 overlapped I/O、PawnIO CPU 模块校验、处理 `WM_QUERYENDSESSION`/`SIGINT`/`SIGTERM` 优雅退出以及 `deeprustd` 管道断开容错。

### 早期版本（`v0.5.0`）

- **原生 Linux 正式版（实机验证）** —— 已在实体硬件上确认（CH270-DIGITAL、CPU/GPU/PSU 遥测、SMBIOS 内存模块、`pci.ids` GPU 名称，以及在 ASUS `nct6799` 主板上通过 `hwmon` 控制风扇）。Linux 一键安装：

  ```bash
  curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash
  ```

  脚本会安装 udev 规则（hidraw、RAPL、hwmon PWM）、DMI tmpfiles 规则、可执行文件、桌面快捷方式与 `deeprustd.service`。
- **Linux 硬件信息与风扇控制修复** —— “电脑配置”现在从 SMBIOS 读取真实 DDR5 内存条（并以 `/proc/meminfo` 作为回退），GPU 名称通过 `pci.ids` 解析而不再显示 PCI 代码。智能风扇控制改进了 hwmon 诊断，为 Nuvoton/ITE/Fintek/Winbond Super I/O 的 PWM 通道添加 udev 权限，并在通道不可写时显示明确提示。
- **Linux 启动设置** —— 全局快捷键与高优先级在 Linux 下禁用；设置页提供**开机自启**与**托盘**。开机自启写入 `--minimized`，登录后隐藏到 StatusNotifierItem 托盘（与 Windows 一致；若没有托盘宿主则回退为可见窗口）。Super I/O 风扇驱动（`nct6775`、`it87` 等）可通过 `/etc/modules-load.d/deeprust-sensors.conf` 设为开机加载。
- **MCP 服务器** —— `deeprustd --mcp` 的全部 7 个工具均已端到端验证，OpenCode V2 客户端配置记录在 [docs/MCP.md](docs/MCP.md)。

### 早期版本（`v0.3.0`）

`v0.3.0` 将 DeepRust 扩展为对标 DeepCool 1.2.18 的**完整 6 屏套件** —— 依然保持零 GPU 开销纯软件渲染与零冗余依赖：

1. **监控面板（Monitoring Dashboard）** —— CPU/GPU 双环形仪表盘、多 GPU 切换器（独显与核显）、显存 VRAM、内存频率（`MHz`）、存储磁盘卡片与读写速率（`MB/s`）、网络上下行速率（`KB/s`）。
2. **电脑配置（Computer Configuration）** —— 零 WMI/PowerShell 采集，直接读取 SMBIOS Type 2/17、注册表、OS API 与 Linux DMI/sysfs（设备名称、操作系统、CPU、GPU、主板、内存条、存储硬盘）。
3. **设备列表（Devices List）** —— 展示已连接的 DeepCool 目录设备卡片与实时 KPI 指标，无 USB `0x3633` 设备时呈现清晰的空状态提示。
4. **设备详情（Device Detail）** —— 还原 CH270-DIGITAL 宽幅横向 7 段数码管面板，支持电源开关、模式选择、`AUTO` 轮播筛选（`cycle_cpu`/`cycle_gpu`/`cycle_psu`）、轮播间隔（`3`/`5`/`7` 秒）、风扇 I/O 测速选择及电源额定功率设置。
5. **智能风扇控制（Smart Fan Control）** —— 默认启用 `Motherboard : ON/OFF` 安全回退（由 BIOS/SmartFan 接管并在退出时自动恢复原状），内置 5 种预设（`Silent`、`Standard`、`Performance`、`Full Speed`、`Custom`）、5 档升降速平滑滑块与交互式 PWM 曲线编辑器（Windows 通过 PawnIO `LpcIO.bin`、Linux 通过 `/sys/class/hwmon/hwmon*/pwm*`），配置持久化于 `fans.toml`。
6. **设置与诊断（Settings & Diagnostics）** —— 开机自启、最小化至托盘、`ABOVE_NORMAL` 优先级、`°C`/`°F`、`EN`/`RU`/`ZH` 多语言、Auto/Light/Dark 主题、Warn/Crit 过热告警、休眠/锁屏/退出自动熄屏、全局快捷键、滚动日志与 **Copy Log** / **Open Log** 按钮、TX Hex 查看器以及 Demo/Live 切换。

此外还包括：
- **紧凑 / 置顶迷你小组件**（`compact_mode`、`always_on_top`），内置快捷置顶、展开、电源与模式切换按钮。
- **可选 stdio JSON-RPC MCP 服务器**（`deeprustd --mcp`）—— 现已提供 **7 个工具**，新增 `get_specs` 并增强 `get_status`（CPU 型号、多 GPU/VRAM、内存频率、磁盘容量与 I/O、网络速率）。详见 [docs/MCP.md](docs/MCP.md)。

## 界面截图与演示

![DeepRust v0.3.0 演示](assets/screenshots/demo.gif)

| | |
|---|---|
| ![监控面板（深色主题）](assets/screenshots/dashboard-dark.png)<br>**监控面板（深色主题）** | ![监控面板（浅色主题）](assets/screenshots/dashboard-light.png)<br>**监控面板（浅色主题）** |
| ![CH270-DIGITAL 数显控制](assets/screenshots/device-ch270.png)<br>**设备详情 — CH270-DIGITAL** | ![智能风扇控制](assets/screenshots/fan-control.png)<br>**智能风扇控制与 PWM 曲线** |
| ![电脑配置](assets/screenshots/specs.png)<br>**电脑配置（零 WMI）** | ![设置与诊断](assets/screenshots/settings.png)<br>**设置与诊断** |

## 为什么选择 DeepRust？

在 Windows 上，官方 DeepCool 1.2.18 Electron 应用及其后台服务（`FanControlService`、`JZFSDisplayService`、`JZFSSensorBridgeServer`、`SensorWorker`）仅为了向数显屏推送遥测数据就会占用 **~750 MB 内存**；而在 Linux 上则完全没有官方客户端。

**DeepRust** 使用 Rust 从零构建，坚持极简、零冗余设计：

- **`deeprust-core` 与 `deeprustd` 零外部依赖** —— 不引入 `tokio`、`serde`、`sysinfo`、`libhidapi`、`libudev`、`libusb`。
- **直接调用系统接口**：
  - **Linux**：通过 `/dev/hidraw*` 写入 HID 报告，复用 `/proc/stat` + `/proc/meminfo` 文件句柄，缓存 `/sys/class/hwmon/*` 传感器，读取 RAPL CPU 功耗及 `/sys/class/drm/*` GPU 指标（仅在存在 NVIDIA GPU 时按需回退至 `nvidia-smi`）。
  - **Windows**：动态 Win32 FFI（`hid.dll`、`setupapi.dll`、`kernel32.dll`、`powrprof.dll`、`pdh.dll`、`wtsapi32.dll`），原生 **ADLX**（AMD）与 **NVML**（NVIDIA）GPU 遥测，并支持可选的 **PawnIO**（`AMDFamily17`、`IntelMSR`、`LpcIO`）与 **HWiNFO64 共享内存**。
- **零 GPU 开销软件渲染 GUI（`deeprust-gui`）**：基于 `winit` + `softbuffer` + `fontdue`，内置抗锯齿 SDF / 7 段数码管渲染器与 `Barlow` + 西里尔 + CJK 字体回退链。无 Electron、无 WebKitGTK/WebView2、无 OpenGL/Vulkan 显存常驻。
- **空闲零 CPU 自旋**：在系统事件循环中休眠（`ControlFlow::WaitUntil`），并跳过重复的 HID 写入。
- **极小发布体积**：启用 Fat LTO、`opt-level = "z"`、`panic = "abort"` 与符号剥离。

| 组件 | 架构职责 | 外部依赖 |
|---|---|---|
| `deeprust-core` | 协议编码器（`0x68` 与 classic）、设备表、配置、风扇曲线引擎（`fans.toml`/PWM，Nuvoton 与 ITE Super I/O）、多厂商 RGB（`rgb.toml`：ASUS Aura、MSI Mystic Light、Gigabyte RGB Fusion 2.0、ASRock Polychrome）、sysinfo（SMBIOS/DMI）、IPC、滚动日志、遥测、HID | **0 crate** |
| `deeprustd` | 无头 CLI（数显 + RGB）+ 后台守护进程 + Linux Unix socket IPC + stdio MCP 服务器（9 工具） | 仅 `deeprust-core` |
| `deeprust-gui` | 7 屏套件（监控、配置、设备、详情、风扇控制、RGB 灯光、设置与诊断）、自动更新、迷你小组件、EN/RU/ZH 多语言、快捷键、休眠/锁屏熄屏、系统托盘 | `winit`、`softbuffer`、`fontdue`（Linux 含 `ksni`） |

### 实测资源占用（Windows x86_64）

**`v0.7.0`** Release 构建体积（`target/release/`）：**398 KB**（`deeprustd.exe`，407,040 B）和 **1,014 KB**（`deeprust-gui.exe`，1,037,824 B），**磁盘合计 1.38 MB**。下表运行时内存测自 `v0.4.1`（同为零 GPU 架构），包含 Windows 系统 DLL（`pdh.dll`、GPU/HID 库），GUI 还包含 `softbuffer` 帧缓冲与 `fontdue` 字体缓存。

| 模式 | 文件大小（`v0.7.0`） | Working Set（内存） | Private Bytes | CPU（启动） |
|---|---:|---:|---:|---:|
| `deeprustd.exe --demo --dry-run` | 398 KB | 8.3 MB | 1.5 MB | 0.016 s |
| `deeprustd.exe --dry-run` *（实时遥测）* | 398 KB | **16.9 MB** | **3.7 MB** | 0.062 s |
| `deeprust-gui.exe --demo --minimized` *（EN）* | 1,014 KB | **31.8 MB** | **18.5 MB** | 0.062 s |
| `deeprust-gui.exe --demo` *（EN，监控面板）* | 1,014 KB | **39.2 MB** | **24.9 MB** | 0.094 s |
| `deeprust-gui.exe --minimized` *（实时，EN）* | 1,014 KB | **31.8 MB** | **18.3 MB** | 0.078 s |

> 相比 Windows 上约 750 MB 的官方 DeepCool Electron 套件及其后台服务，守护进程 `deeprustd` 占用 **~3.7 MB private / ~16.9 MB working set**，`deeprust-gui` 仅占用 **~18.3–24.9 MB private / ~31.8–39.2 MB working set**（**轻量约 19–44 倍！**）。系统中文字体（`msyh.ttc`）按需懒加载，仅在启用简体中文（`ZH`）时载入。

## 支持设备列表

目前仅 **CH270-DIGITAL**（`3633:0016`）在实体硬件上确认可用。其余设备共享 DeepCool 的 `0x3633` USB Vendor ID 与基于 DeepCool 1.2.18 静态分析映射的协议族，仍需社区实机测试验证。

| 设备型号 | 类别 | VID:PID | 协议族 | 状态 | 备注 |
|---|---|---|---|---|---|
| **CH270-DIGITAL** | 智能数显机箱 | `3633:0016` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ✅ **已确认** | 已实机验证：CPU / GPU / PSU 模式、°C / °F、3s/5s/7s 轮播、2s 保活、熄屏 |
| CH170-DIGITAL | 智能数显机箱 | `3633:0013` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| CH160-DIGITAL | 智能数显机箱 | `3633:001b` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| CH760-DIGITAL | 智能数显机箱 | `3633:001c` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| CH690-DIGITAL | 智能数显机箱 | `3633:0020` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| AK400-DIGITAL-PRO | 数显风冷散热器 | `3633:0010` | `ak-pro-01` (`0x68 0x01 0x01 0x0b`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| AK500-DIGITAL-PRO | 数显风冷散热器 | `3633:0011` | `ak-pro-02` (`0x68 0x01 0x02 0x0b`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| AK620-DIGITAL-PRO | 数显风冷散热器 | `3633:0012` | `ak-pro-04` (`0x68 0x01 0x04 0x0d`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| AK400-DIGITAL | 数显风冷散热器 | `3633:0001` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| AK400-DIGITAL | 数显风冷散热器 | `3633:003b` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| Nebula AK400 DIGITAL SE | 数显风冷散热器 | `3633:003f` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| LQ-Series | 数显水冷散热器 | `3633:000d` | `lq-08` (`0x68 0x01 0x08 0x0c`) | ❓ 未确认 | 来自派发表映射；未经实机测试 |
| AK620-DIGITAL | 数显风冷散热器 | `3633:0002` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |
| AK500-DIGITAL | 数显风冷散热器 | `3633:0003` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |
| AK500S-DIGITAL | 数显风冷散热器 | `3633:0004` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |
| LD-Series | 数显水冷散热器 | `3633:0005` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |
| CH560-DIGITAL | 智能数显机箱 | `3633:0006` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |
| CH360-DIGITAL | 智能数显机箱 | `3633:0007` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |
| MORPHEUS-DIGITAL | 智能数显机箱 | `3633:0008` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |
| LS-SE-DIGITAL | 数显水冷散热器 | `3633:000a` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ 实验性 | 按构造器顺序推断；未经实机测试 |

运行 `deeprustd --list-supported` 可直接打印完整支持目录。

> **欢迎协助验证设备！** 如果你在任意未确认或实验性型号上测试了 DeepRust，欢迎提交 [设备兼容性报告](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml)，附上 `deeprustd --list`、`deeprustd --dump-log` 输出以及屏幕显示照片或简要描述。

> **PSU 模式说明：** CH270-DIGITAL 的 PSU 模式（`0x05`/`0x06`，字节 `[28..38]`）适用于**任意品牌**电源，不要求必须是 DeepCool 电源。Linux 下会读取 `/sys/class/hwmon/*` 中的数字电源传感器（如 `corsairpsu`、`dr_power`、`power_supply`：功耗、温度、风扇转速）；Windows 下可在 HWiNFO64 共享内存开启时读取数字电源传感器。若未检测到数字电源传感器，将回退到 `cpu_power + gpu_power`，并可通过 `--psu-watts <W>`（或配置项 `psu_rated_w`）计算负载百分比。

> **保活说明：** 若数秒内未收到 HID 报告，CH270-DIGITAL 会自动熄屏。请保持 `deeprustd`（或 `deeprust-gui`）运行 —— 即使传感器数值未变，`deeprustd` 也会每 `2s` 发送一次轻量保活包。

相关文档：[docs/PROTOCOL.md](docs/PROTOCOL.md)（通信协议） · [docs/DESIGN.md](docs/DESIGN.md)（配色与排版规范） · [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md)（净室功能审计） · [docs/MCP.md](docs/MCP.md)（MCP 服务器与 Linux 快捷键）。

### 主板兼容性（数显、风扇控制与 RGB）

| 功能 | Windows | Linux |
|---|---|---|
| **DeepCool Digital 数显与遥测** | **任意主板**（标准 USB HID `0x3633:*`） | **任意主板**（`/dev/hidraw*`、`hwmon`、`RAPL`、`drm`） |
| **智能风扇控制（PWM 曲线）** | 通过 PawnIO `LpcIO.bin`：**Nuvoton `NCT677x`/`NCT679x`** —— 转速 + PWM，并恢复 BIOS SmartFan（✅ 已在 ASUS `NCT6799D` 主板实机验证）；**ITE `IT8620E`/`IT8625E`/`IT8628E`/`IT8655E`/`IT8665E`/`IT8686E`/`IT8688E`/`IT8689E`/`IT8696E`/`IT8721F`/`IT8728F`/`IT8771E`/`IT8772E`/`IT8792E`/`IT8795E`**（绝大多数 Gigabyte 主板及部分 ASRock/ASUS/MSI）—— 16 位转速 + PWM，并恢复 SmartGuardian（❓ 待社区实机确认）；**Nuvoton `NCT6683D`/`NCT6686D`/`NCT6687D`**（常见于 MSI）—— **仅读取转速**（❓ 未确认）。HWiNFO64 共享内存仍可作为仅读取转速的替代方案。 | **任意带内核 `hwmon` PWM 驱动的主板** —— `nct6775`、`nct6683`、`nct6687`、`it87`、`f71882fg`、`w83627ehf`、`asus_ec_sensors`/`asus_wmi_sensors`（✅ 已在 ASUS `nct6799` 主板上以 `nct6775` 验证），以及通过 `hwmon` 暴露的 USB 风扇/水冷控制器（`corsaircpro`、`nzxt_smart2`、`nzxt_kraken2/3`、`aquacomputer_d5next`、`gigabyte_waterforce`）。驱动提供 `fanN_label` 时通道使用其真实名称。 |
| **ARGB / 风扇 RGB 灯光** | 免管理员权限 USB HID：**ASUS Aura**（`0x0B05`，14 个 PID —— ✅ 已实机验证）；**MSI Mystic Light**（`0x1462`，185 字节报告 `0x52`，已知 MS-7xxx PID + `7a00..=7eff` 报告校验）、**Gigabyte RGB Fusion 2.0**（`0x048D`，PID `8297`/`5702`/`5711`）、**ASRock Polychrome**（`0x26CE`，PID `01a2`）—— ❓ 待社区实机确认 | 通过 `/dev/hidraw*` 支持相同 4 家 USB HID 厂商（udev 规则已内置于 `70-deeprust.rules`；ASUS Aura ✅ 已实机验证，MSI/Gigabyte/ASRock ❓ 待社区实机确认） |

## 预编译发布包

前往 [GitHub Releases](https://github.com/Web-Zhaba/DeepRust/releases) 下载开箱即用的 **Windows (`x86_64`)** 与 **Linux (`x86_64`)** 压缩包及 SHA-256 校验文件。

## 快速开始

### Windows

1. 从 [Releases](https://github.com/Web-Zhaba/DeepRust/releases) 下载 `deeprust-windows-x86_64.zip`（或使用 `cargo build --workspace --release` 自行编译）。
2. 解压至任意目录，运行 `deeprust-gui.exe`（或在终端运行 `deeprustd.exe`）。
3. 若官方 DeepCool 软件正在运行，请先将其关闭，避免争用 USB HID 设备。

**Windows 遥测来源：**

- **开箱即用（无需额外驱动或文件）：**
  - **CPU**：实时占用率（`GetSystemTimes`）与睿频频率（`pdh.dll` 的 `PdhAddEnglishCounterW`，兼容所有系统语言）。
  - **RAM**：实时占用率及已用/总容量 MB（`GlobalMemoryStatusEx`）。
  - **AMD GPU（`amdadlx64.dll` / ADLX）**：优先独显 —— 实时温度、占用率、整卡功耗（W）、频率（MHz）与风扇转速。
  - **NVIDIA GPU（`nvml.dll` / NVML）**：实时温度、占用率、功耗（W）与频率（MHz）。
  - **其他 GPU**：通过 PDH（`\GPU Engine(*)\Utilization Percentage`）回退采集 3D 占用率。
  - **PSU 估算**：`cpu_power + gpu_power`，配合 `--psu-watts <W>` 计算负载百分比。
- **可选的 CPU 温度、CPU 封装功耗、主板风扇与数字电源数据：**
  - **PawnIO**（可选，未内置于 DeepRust；**需要管理员权限**）：若已安装 [PawnIO](https://pawnio.eu)（`%ProgramFiles%\PawnIO\PawnIOLib.dll`），可将 [`namazso/PawnIO.Modules`](https://github.com/namazso/PawnIO.Modules/releases) 提供的官方签名模块 —— `AMDFamily17.bin`（Ryzen 17h–1Ah `Tctl/Tdie` + RAPL PPT）、`IntelMSR.bin`（Intel DTS + RAPL）和/或 `LpcIO.bin`（Super I/O 主板风扇：Nuvoton NCT677x/679x 转速 + PWM、ITE IT86xx/IT87xx 转速 + PWM、Nuvoton NCT6683D/6686D/6687D 仅转速）—— 放入 `%ProgramFiles%\PawnIO\modules\` 或 `%ProgramFiles%\PawnIO\`。
  - 当 PawnIO 需要提权时，`deeprust-gui` 会显示一键 **Run as Admin** 按钮（触发标准 Windows UAC 提示）。
  - **HWiNFO64 共享内存**（可选）：在 HWiNFO64 中启用 *Shared Memory Support*，即可读取 CPU 温度/功耗、主板/机箱风扇转速及数字电源传感器（`Global\HWiNFO_SENS_SM2`）。
- **系统托盘、全局快捷键、休眠/锁屏、自动更新与开机自启**：`deeprust-gui` 内置原生 Win32 系统托盘图标（`Shell_NotifyIconW`，支持 `--minimized` 与托盘图标开关）、关闭至托盘、全局快捷键（`Ctrl+Alt+D` 开关屏、`Ctrl+Alt+M` 切模式、`Ctrl+Alt+L` RGB 开关、`Ctrl+Alt+S` 切换 RGB 场景）、休眠与锁屏自动熄屏（`WM_POWERBROADCAST` / `WM_WTSSESSION_CHANGE`）、一键自启（提权时使用 `schtasks /RL HIGHEST`，否则写入 `HKCU\Run`）、内置基于 GitHub Releases 与 SHA-256 校验的自动更新，以及 `ABOVE_NORMAL` 进程优先级模式。

### Linux

所有 CPU、GPU、主板及数字电源传感器均通过 `hwmon` / `RAPL` / `drm` 原生开箱即用，无需额外配置。

#### 1. 一键安装

```bash
# 最新预编译发布版
curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash

# 或从 git 仓库（使用 cargo 构建并安装）
./packaging/install.sh

# 或从解压后的发布包
./install.sh
```

安装脚本会自动完成全部步骤：udev 规则（非 root 访问 DeepCool 数显与 ASUS Aura / MSI Mystic Light / Gigabyte RGB Fusion 2.0 / ASRock Polychrome RGB 设备的 `/dev/hidraw*`、开放 RAPL CPU 功耗读取，并允许写入主板 hwmon PWM）、用于读取 SMBIOS/DMI 内存规格表的 tmpfiles 规则、将可执行文件安装到 `~/.local/bin`、桌面快捷方式与图标、`deeprustd.service` 用户服务，并启动守护进程。卸载：`./packaging/install.sh --uninstall`。

#### 2. 启动 GUI

```bash
deeprust-gui        # 自动连接守护进程、USB 设备或进入 Demo 模式
deeprust-gui --demo # 使用合成遥测数据启动（不接触 HID）
```

若 `deeprustd` 已在运行，`deeprust-gui` 会通过 `$XDG_RUNTIME_DIR/deeprust.sock` 与其通信，不会争用 `/dev/hidraw*`；若未检测到守护进程或设备，GUI 会平滑回退至直连 USB 或 Demo 演示模式。Linux 下可在桌面环境中将全局快捷键绑定至 `deeprustd --toggle-power` 与 `deeprustd --next-mode`（示例见 [docs/MCP.md](docs/MCP.md)）。

Linux 下 `deeprust-gui` 通过 StatusNotifierItem 提供系统托盘（KDE/GNOME AppIndicator、Waybar、Quickshell 等）：点击图标打开窗口，右键菜单与 Windows 托盘一致。全局快捷键默认关闭（`hotkeys_enabled` 强制为 `false`）——请使用上面的桌面环境快捷键绑定。**开机自启**写入 `~/.config/autostart/deeprust.desktop` 并附带 `--minimized`，登录后隐藏到托盘而不会弹出窗口；再次运行 `deeprust-gui` 会通过单实例套接字显示已有窗口，关闭窗口则重新隐藏到托盘。若没有托盘宿主，`--minimized` 会回退为可见窗口。主板风扇控制需要加载 Super I/O 驱动（`nct6775`、`it87` 等）：运行 `sudo sensors-detect` 或 `sudo modprobe nct6775`，并用例如 `echo nct6775 | sudo tee /etc/modules-load.d/deeprust-sensors.conf` 使其开机自动加载；安装脚本的 udev 规则会让已暴露的 `pwm*` 通道对用户守护进程可写。

## CLI 用法

### `deeprustd`

```bash
deeprustd --list                               # 列出已连接的 DeepCool 设备
deeprustd --list-rgb                           # 列出已检测到的 USB RGB 控制器（ASUS/MSI/Gigabyte/ASRock）
deeprustd --list-supported                     # 打印完整的支持 PID 目录
deeprustd --status                             # 查看实时传感器、PSU 与 hwmon 风扇
deeprustd --dump-log                           # 输出诊断报告与 deeprust.log 末尾日志
deeprustd --mode cpu --unit c --interval 3     # CPU 模式，°C，3 秒轮播频率/转速
deeprustd --mode auto --cycle-modes cpu,gpu    # 仅在 CPU -> GPU 间自动轮播
deeprustd --mode psu --psu-watts 750           # PSU 模式并指定额定功率以计算负载 %
deeprustd --toggle-power                       # 通过 Linux 守护进程 IPC 切换屏幕电源
deeprustd --next-mode                          # 通过 IPC 切换 CPU -> GPU -> PSU -> AUTO
deeprustd --mcp                                # 启动 stdio JSON-RPC MCP 服务器（9 工具，docs/MCP.md）
deeprustd --rgb-status                         # 查看 RGB 配置与已检测到的控制器状态
deeprustd --rgb-scene game --rgb-brightness 85 # 应用 RGB 场景与亮度
deeprustd --rgb-mode static --rgb-color #00D8F5 --rgb-save-mcu # 设置颜色并写入 MCU
deeprustd --rgb-off                            # 关闭风扇 RGB 灯光
deeprustd --demo --dry-run --once --packet-hex # 预览报文而不写入 HID
deeprustd --off                                # 熄屏并退出
```

### `deeprust-gui`

```bash
deeprust-gui                                   # 启动 7 屏 GUI 套件（自动检测主题与语言）
deeprust-gui --demo --compact                  # 启动紧凑悬浮迷你小组件（合成数据）
deeprust-gui --theme light --lang zh           # 当前会话临时覆盖为浅色主题 + 简体中文
deeprust-gui --page rgb                        # 直接打开“灯光 (RGB)”界面
deeprust-gui --tab diag                        # 直接打开“设置与诊断”界面
deeprust-gui --minimized                       # 启动时隐藏到系统托盘（Windows 与 Linux；无托盘时回退为可见窗口）
```

## 配置与日志

- **配置文件**：`~/.config/deeprust/config.toml`（Linux）或 `%APPDATA%\DeepRust\config.toml`（Windows）。
- **风扇配置文件**：`~/.config/deeprust/fans.toml`（Linux）或 `%APPDATA%\DeepRust\fans.toml`（Windows）。
- **RGB 灯光配置文件**：`~/.config/deeprust/rgb.toml`（Linux）或 `%APPDATA%\DeepRust\rgb.toml`（Windows），通过 CLI 或 MCP 修改时 `deeprust-gui` 会自动热重载。
- **滚动日志文件**：`~/.config/deeprust/deeprust.log`（Linux）或 `%APPDATA%\DeepRust\deeprust.log`（Windows），约 512 KB 自动轮转至 `deeprust.log.1`。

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
theme = "system"        # "system"、"dark" 或 "light"
language = "system"     # "system"、"en"、"ru" 或 "zh"
warn_temp_c = 75        # 40..=110 °C（预览警告颜色）
crit_temp_c = 88        # 45..=115 °C，且 >= warn_temp_c（预览 + ak-classic 硬件告警）
cycle_cpu = true        # AUTO 轮播包含 CPU（亦支持简写: cycle_modes = "cpu,gpu"）
cycle_gpu = true        # AUTO 轮播包含 GPU
cycle_psu = true        # AUTO 轮播包含 PSU
hotkeys_enabled = false  # Windows 全局快捷键: Ctrl+Alt+D / M / L / S
compact_mode = false    # 紧凑迷你小组件窗口
always_on_top = false   # 窗口置顶
auto_update = true      # 后台自动检查 GitHub Releases（SHA-256 校验）
```

`fans.toml`（智能风扇控制，默认安全回退至主板 BIOS 控制）：

```toml
motherboard_control = true              # true = 保持 BIOS/SmartFan 控制（安全默认值）
channel_count = 5

fan0_name = "Fan #1"
fan0_preset = "standard"                # silent, standard, performance, full_speed, custom
fan0_curve = "30:25,50:40,65:55,80:75,100:100"
fan0_ramp_up = 2                        # 0（最平滑）..= 4（即时响应）
fan0_ramp_down = 2                      # 0（最平滑）..= 4（即时响应）
fan0_synced = false
```

`rgb.toml`（多厂商 USB 主板/风扇 ARGB 灯光 —— ASUS Aura、MSI Mystic Light、Gigabyte RGB Fusion 2.0、ASRock Polychrome）：

```toml
enabled = true
mode = "static"                         # static, breathing, rainbow_wave, dual_gradient, temp_reactive, hw_rainbow, ...
primary_color = "#D95826"
secondary_color = "#00D8F5"
brightness = 80                         # 0..=100
speed = 5                               # 1..=10
target_channel = "all"                  # "all" 或 0..=3
night_enabled = false                   # 可选夜间定时降亮
off_on_sleep = true
off_on_exit = false
```

- **自动轮播（`auto_cycle = true`）**：默认开启，按 `CPU (GHz) → CPU (RPM，仅 > 0 时) → GPU → PSU` 顺序轮播已启用的模式。若无风扇转速传感器（`fan_rpm == 0`），CPU 模式会保持显示频率（`0x02`）而非交替显示 `0 RPM`。可通过 `cycle_cpu` / `cycle_gpu` / `cycle_psu`（或简写 `cycle_modes = "cpu,gpu"` / `--cycle-modes`）自定义轮播集合。
- **诊断与问题反馈**：在 `deeprust-gui` 中打开 **设置与诊断** 并点击 **Copy Log** 或 **Open Log**，或运行 `deeprustd --dump-log`，即可导出版本号、系统信息、配置、USB VID/PID/序列号/协议、遥测后端、最近一次 TX 报文 hex 以及 `deeprust.log` 末尾日志。

## MCP 服务器（可选）

DeepRust 内置零依赖的 stdio JSON-RPC 2.0 **MCP 服务器**（`deeprustd --mcp`），提供 **9 个工具**：`list_devices`、`get_status`、`get_config`、`set_mode`、`set_power`、`get_log`、`get_specs`、`get_rgb_status` 和 `set_rgb_lighting`，便于 AI 助手和自动化脚本安全查询遥测、硬件配置或控制数显屏与 RGB 灯光。客户端配置示例与 Linux 快捷键配置请见 [docs/MCP.md](docs/MCP.md)。

## 参与贡献

欢迎提交代码贡献、错误反馈，尤其欢迎针对未确认型号及原生 Linux 实机环境的**硬件验证报告**！详情请参阅 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 净室实现与许可证

DeepRust 基于 **MIT 许可证**（[LICENSE](LICENSE)）开源，所有代码均独立从零编写。协议说明与功能对等分析仅参考 DeepCool 1.2.18 的静态分析结果（见 [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md)）及只读 HID 描述符，不包含任何专有资源、字体或 GPL 许可证源代码。
