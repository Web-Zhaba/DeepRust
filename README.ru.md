**[English](README.md) | [Русский](README.ru.md) | [中文](README.zh-CN.md)**

# DeepRust

![DeepRust](assets/deeprust.png)

[![Последний релиз](https://img.shields.io/github/v/release/Web-Zhaba/DeepRust?style=flat-square)](https://github.com/Web-Zhaba/DeepRust/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/Web-Zhaba/DeepRust/ci.yml?branch=main&style=flat-square)](https://github.com/Web-Zhaba/DeepRust/actions/workflows/ci.yml)
[![Лицензия: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
[![Платформа](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-00b894?style=flat-square)](#быстрый-старт)
[![Rust](https://img.shields.io/badge/written%20in-Rust-orange?style=flat-square)](https://www.rust-lang.org/)

Сверхлёгкий **драйвер и GUI с программным рендерингом на Rust (`v0.2.0`)** с открытым исходным кодом для дисплеев **DeepCool Digital** (корпусов, воздушных кулеров и систем жидкостного охлаждения) под **Windows** и **нативный Linux** — замена официального ~750 МБ Electron-комбайна DeepCool на компактный демон и панель управления без лишних зависимостей.

> **Статус проверки на железе:** сейчас на физическом оборудовании **подтверждён только корпус CH270-DIGITAL (`3633:0016`)**. Остальные модели DeepCool Digital из таблицы ниже реализованы по результатам статического анализа протокола и остаются **неподтверждёнными**, пока их не проверят пользователи. У вас есть одна из этих моделей? Откройте [отчёт о совместимости устройства](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml)!

## Готовность проекта

Проект достигает **100%** только при выполнении **всех трёх** критериев:

1. Все 20 устройств из каталога DeepCool Digital подтверждены на физическом оборудовании.
2. Полный функциональный паритет с официальным приложением DeepCool (за исключением графиков мониторинга и переключения профилей).
3. Подтверждённая стабильная работа на реальном железе под нативным Linux (а не только сборка в CI).

```text
Общий прогресс:          [██████████░░░░░░░░░░]  52%  (среднее 3 критериев: 5% / 100% / 50%)

Проверка устройств       [█░░░░░░░░░░░░░░░░░░░]   5%  (1 / 20 устройств подтверждено на железе)
Функции (v0.2.0)         [████████████████████] 100%  (без графиков мониторинга и профилей)
Тестирование на Linux    [██████████░░░░░░░░░░]  50%  (сборка и тесты CI проходят; ждёт реальное железо)
Телеметрия и GUI (Win)   [███████████████████░]  95%  (проверено на железе; CH270-DIGITAL)
```

> **Примечание:** в прошлых версиях общий процент рассчитывался только по готовности базового драйвера. Начиная с `v0.2.0`, шкала честно отражает среднее арифметическое трёх указанных выше критериев. Подробный аудит паритета функций с DeepCool 1.2.18 (clean-room) доступен в [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md).

## Что нового в v0.2.0

- **Интерфейс из 3 вкладок** по [docs/DESIGN.md](docs/DESIGN.md) и [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md): **Устройство / Дисплей**, **Настройки** и **Диагностика и логи** — с постоянным 7-сегментным превью, плоскими матовыми поверхностями, акцентом Rust Orange, темами Dark / Light / System и светлым матовым LCD-экраном в светлой теме.
- **Мультиязычный UI (`EN` / `RU` / `ZH`)**: английский, русский и упрощённый китайский (`简体中文`) с автоопределением языка ОС (`language = "system"`) и 3-уровневой цепочкой шрифтов (`Barlow` → системный шрифт с кириллицей → системный CJK-шрифт).
- **Компактный мини-виджет поверх всех окон**: режимы `compact_mode` и `always_on_top` с быстрыми кнопками закрепления (Pin), разворачивания (Expand), питания и переключения режимов.
- **Глобальные горячие клавиши**: `Ctrl+Alt+D` (вкл./выкл. дисплей) и `Ctrl+Alt+M` (переключение режима) нативно на Windows (`RegisterHotKey`), а на Linux — через IPC демона (`deeprustd --toggle-power`, `deeprustd --next-mode`) для привязки в GNOME, KDE, Hyprland или i3.
- **Настраиваемые пороги перегрева**: `warn_temp_c` (по умолчанию `75°C`) и `crit_temp_c` (по умолчанию `88°C`) управляют цветом предупреждения/критического состояния в превью и аппаратным флагом тревоги для `ak-classic`.
- **Автогашение при сне, блокировке и выходе**: раздельные опции `blank_on_sleep` (по умолчанию `true`), `blank_on_lock` (`false`) и `blank_on_exit` (`false`), привязанные к Win32-событиям `WM_POWERBROADCAST` и `WM_WTSSESSION_CHANGE`.
- **Фильтр циклов `AUTO`**: включение и отключение отдельных режимов через `cycle_cpu`, `cycle_gpu`, `cycle_psu` (или короткий синтаксис `cycle_modes = "cpu,gpu"` / `--cycle-modes`).
- **Логгер файлов без зависимостей**: запись компактных строк в `%APPDATA%\DeepRust\deeprust.log` (Windows) или `~/.config/deeprust/deeprust.log` (Linux) с ротацией ~512 КБ в `deeprust.log.1`, плюс `deeprustd --dump-log` и кнопки **Copy Log** / **Open Log** в GUI.
- **Опциональный stdio JSON-RPC MCP-сервер**: `deeprustd --mcp` позволяет запрашивать список устройств, телеметрию, конфиг и логи, а также переключать питание и режим из AI-инструментов и систем автоматизации. Подробнее — в [docs/MCP.md](docs/MCP.md).

## Почему DeepRust?

На Windows официальное приложение DeepCool 1.2.18 на Electron вместе со своими фоновыми службами (`FanControlService`, `JZFSDisplayService`, `JZFSSensorBridgeServer`, `SensorWorker`) занимает **~750 МБ ОЗУ**, чтобы просто отправлять телеметрию на сегментный экран. На Linux официального клиента нет вообще.

**DeepRust** написан с нуля на Rust как минималистичная альтернатива:

- **Ноль внешних зависимостей в `deeprust-core` и `deeprustd`** — без `tokio`, `serde`, `sysinfo`, `libhidapi`, `libudev`, `libusb`.
- **Прямые интерфейсы ОС**:
  - **Linux**: `/dev/hidraw*` для записи HID, постоянные дескрипторы `/proc/stat` + `/proc/meminfo`, кешированные датчики `/sys/class/hwmon/*`, мощность CPU через RAPL и метрики GPU из `/sys/class/drm/*` (с ленивым fallback на `nvidia-smi` только при наличии NVIDIA GPU).
  - **Windows**: динамический Win32 FFI (`hid.dll`, `setupapi.dll`, `kernel32.dll`, `powrprof.dll`, `pdh.dll`, `wtsapi32.dll`), нативные **ADLX** (AMD) и **NVML** (NVIDIA), плюс опционально **PawnIO** (`AMDFamily17`, `IntelMSR`, `LpcIO`) и **HWiNFO64 Shared Memory**.
- **Программный GUI без GPU (`deeprust-gui`)**: `winit` + `softbuffer` + `fontdue` со сглаженным SDF / 7-сегментным рендерером и каскадом шрифтов `Barlow` + кириллица + CJK. Без Electron, WebKitGTK/WebView2 и расхода памяти OpenGL/Vulkan.
- **Нулевая нагрузка в простое**: сон в цикле событий ОС (`ControlFlow::WaitUntil`) между тиками и пропуск дублирующихся записей HID.
- **Крошечные релизные бинарники**: Fat LTO, `opt-level = "z"`, `panic = "abort"`, вырезанные символы.

| Компонент | Архитектура | Зависимости |
|---|---|---|
| `deeprust-core` | Кодеры протоколов (`0x68` и classic), таблица устройств, конфиг, IPC, логгер, телеметрия, HID | **0 крейтов** |
| `deeprustd` | Консольный CLI + фоновый демон + Unix socket IPC на Linux + stdio MCP-сервер | только `deeprust-core` |
| `deeprust-gui` | 3-вкладочная панель, мини-виджет, i18n EN/RU/ZH, горячие клавиши, сон/блокировка, трей | `winit`, `softbuffer`, `fontdue` |

### Измеренное потребление ресурсов (Windows x86_64 — база v0.1.1)

Измерения выполнены на релизных сборках **`v0.1.1`** (`target/release/`): **225 КБ** (`deeprustd.exe`) и **645 КБ** (`deeprust-gui.exe`) — это **размер бинарников на диске**. Память в рантайме на Windows включает системные DLL (`pdh.dll`, библиотеки GPU/HID), а для GUI — буфер кадра `softbuffer` и кэш шрифтов `fontdue`. В `v0.2.0` новые зависимости не добавлялись; повторный замер пока не проводился.

| Режим | Размер файла | Working Set (ОЗУ) | Private Bytes | CPU (первые 4–5 с) |
|---|---:|---:|---:|---:|
| `deeprustd.exe --demo --dry-run` | 225 КБ | 4.6 МБ | 0.8 МБ | 0.000 с |
| `deeprustd.exe --dry-run` *(живая телеметрия)* | 225 КБ | **15.3 МБ** | **3.4 МБ** | 0.062 с |
| `deeprust-gui.exe --demo --minimized` | 645 КБ | 36.0 МБ | 23.1 МБ | 0.062 с |
| `deeprust-gui.exe --demo` *(окно открыто)* | 645 КБ | 40.9 МБ | 27.1 МБ | 0.172 с |
| `deeprust-gui.exe --minimized` *(живой режим)* | 645 КБ | **36.0 МБ** | **23.1 МБ** | 0.031 с |
| `deeprust-gui.exe` *(живой, окно открыто)* | 645 КБ | **41.0 МБ** | **27.2 МБ** | 0.156 с |

> По сравнению с ~750 МБ официального пакета DeepCool Electron и его фоновых служб на Windows, базовый `deeprustd` (`v0.1.1`) занимает **~3.4 МБ private / ~15.3 МБ working set**, а `deeprust-gui` — **~23–27 МБ private / ~36–41 МБ working set**.

## Поддерживаемые устройства

На физическом оборудовании сейчас подтверждён только **CH270-DIGITAL** (`3633:0016`). Остальные устройства используют тот же USB Vendor ID `0x3633` и семейства протоколов, сопоставленные по статическому анализу DeepCool 1.2.18, и ждут тестирования сообществом.

| Устройство | Категория | VID:PID | Семейство протокола | Статус | Примечания |
|---|---|---|---|---|---|
| **CH270-DIGITAL** | Цифровой корпус | `3633:0016` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ✅ **Подтверждено** | Проверено на железе: режимы CPU / GPU / PSU, °C / °F, ротация 3/5/7 с, keepalive 2 с, выключение экрана |
| CH170-DIGITAL | Цифровой корпус | `3633:0013` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| CH160-DIGITAL | Цифровой корпус | `3633:001b` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| CH760-DIGITAL | Цифровой корпус | `3633:001c` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| CH690-DIGITAL | Цифровой корпус | `3633:0020` | `ch-digital-06` (`0x68 0x01 0x06 0x23`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| AK400-DIGITAL-PRO | Воздушный кулер | `3633:0010` | `ak-pro-01` (`0x68 0x01 0x01 0x0b`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| AK500-DIGITAL-PRO | Воздушный кулер | `3633:0011` | `ak-pro-02` (`0x68 0x01 0x02 0x0b`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| AK620-DIGITAL-PRO | Воздушный кулер | `3633:0012` | `ak-pro-04` (`0x68 0x01 0x04 0x0d`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| AK400-DIGITAL | Воздушный кулер | `3633:0001` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| AK400-DIGITAL | Воздушный кулер | `3633:003b` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| Nebula AK400 DIGITAL SE | Воздушный кулер | `3633:003f` | `ak-classic` (`0x10 0x13` / `0x4c`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| LQ-Series | Жидкостная СО | `3633:000d` | `lq-08` (`0x68 0x01 0x08 0x0c`) | ❓ Не подтверждено | Из таблицы диспетчеризации; не проверено на железе |
| AK620-DIGITAL | Воздушный кулер | `3633:0002` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |
| AK500-DIGITAL | Воздушный кулер | `3633:0003` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |
| AK500S-DIGITAL | Воздушный кулер | `3633:0004` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |
| LD-Series | Жидкостная СО | `3633:0005` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |
| CH560-DIGITAL | Цифровой корпус | `3633:0006` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |
| CH360-DIGITAL | Цифровой корпус | `3633:0007` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |
| MORPHEUS-DIGITAL | Цифровой корпус | `3633:0008` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |
| LS-SE-DIGITAL | Жидкостная СО | `3633:000a` | `ak-classic` (`0x10 0x13` / `0x4c`) | ⚠️ Экспериментально | По порядку конструкторов; не проверено на железе |

Выполните `deeprustd --list-supported`, чтобы вывести полный каталог поддерживаемых устройств из бинарника.

> **Помогите проверить ваше устройство!** Если вы протестировали DeepRust на неподтверждённой или экспериментальной модели, откройте [отчёт о совместимости устройства](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml) и приложите вывод `deeprustd --list`, `deeprustd --dump-log`, а также короткое фото или описание показаний на экране.

> **О режиме PSU:** режим PSU у CH270-DIGITAL (`0x05`/`0x06`, байты `[28..38]`) работает с **любым** блоком питания — БП DeepCool не требуется. На Linux DeepRust читает датчики цифровых БП из `/sys/class/hwmon/*` (`corsairpsu`, `dr_power`, `power_supply` и др.: мощность, температура, RPM вентилятора); на Windows — из HWiNFO64 Shared Memory, если он запущен. При отсутствии цифрового датчика БП используется сумма `cpu_power + gpu_power`, а процент нагрузки считается при передаче `--psu-watts <W>` (или `psu_rated_w` в конфиге).

> **О keepalive:** CH270-DIGITAL автоматически гасит экран, если несколько секунд не получает HID-отчётов. Держите `deeprustd` (или `deeprust-gui`) запущенным — демон отправляет лёгкий keepalive каждые `2с`, даже если значения датчиков не изменились.

Документация: [docs/PROTOCOL.md](docs/PROTOCOL.md) (протокол) · [docs/DESIGN.md](docs/DESIGN.md) (палитра и типографика) · [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md) (clean-room аудит функций) · [docs/MCP.md](docs/MCP.md) (MCP-сервер и горячие клавиши Linux).

## Готовые сборки

Скачивайте готовые архивы для **Windows (`x86_64`)** и **Linux (`x86_64`)** с контрольными суммами SHA-256 на странице [GitHub Releases](https://github.com/Web-Zhaba/DeepRust/releases).

## Быстрый старт

### Windows

1. Скачайте `deeprust-windows-x86_64.zip` из [Releases](https://github.com/Web-Zhaba/DeepRust/releases) (или соберите через `cargo build --workspace --release`).
2. Распакуйте в любую папку и запустите `deeprust-gui.exe` (или `deeprustd.exe` в терминале).
3. Закройте официальное приложение DeepCool, если оно запущено, чтобы оно не конкурировало за USB HID-устройство.

**Телеметрия на Windows:**

- **Из коробки (без дополнительных драйверов и файлов):**
  - **CPU**: загрузка (`GetSystemTimes`) и актуальная boost-частота (`pdh.dll` через `PdhAddEnglishCounterW`, работает на любой локали).
  - **RAM**: процент загрузки и занятый/общий объём в МБ (`GlobalMemoryStatusEx`).
  - **AMD GPU (`amdadlx64.dll` / ADLX)**: отдаёт приоритет дискретной карте — температура, загрузка %, энергопотребление платы (Вт), частота (МГц) и RPM вентилятора.
  - **NVIDIA GPU (`nvml.dll` / NVML)**: температура, загрузка %, мощность (Вт) и частота (МГц).
  - **Другие GPU**: резервный сбор 3D-загрузки через PDH (`\GPU Engine(*)\Utilization Percentage`).
  - **Оценка PSU**: `cpu_power + gpu_power` и процент нагрузки с параметром `--psu-watts <W>`.
- **Опциональные температура/мощность CPU, вентиляторы платы и цифровой БП на Windows:**
  - **PawnIO** (опционально, не входит в комплект DeepRust; **требуются права администратора**): если установлен [PawnIO](https://pawnio.eu) (`%ProgramFiles%\PawnIO\PawnIOLib.dll`), положите официальные подписанные модули из [`namazso/PawnIO.Modules`](https://github.com/namazso/PawnIO.Modules/releases) — `AMDFamily17.bin` (Ryzen 17h–1Ah `Tctl/Tdie` + RAPL PPT), `IntelMSR.bin` (Intel DTS + RAPL) и/или `LpcIO.bin` (вентиляторы Nuvoton NCT677x/679x) — в `%ProgramData%\deeprust\pawnio\`, `%APPDATA%\DeepRust\pawnio\`, `%ProgramFiles%\PawnIO\modules\` или `<exe_dir>\pawnio\`.
  - Если PawnIO нужны права администратора, в `deeprust-gui` появляется кнопка **Run as Admin** (стандартный запрос UAC).
  - **HWiNFO64 Shared Memory** (опционально): включите *Shared Memory Support* в HWiNFO64 для чтения температуры/мощности CPU, корпусных вентиляторов и цифрового БП (`Global\HWiNFO_SENS_SM2`).
- **Трей, глобальные горячие клавиши, сон/блокировка и автозапуск**: `deeprust-gui` включает нативную иконку в трее Win32 (`Shell_NotifyIconW`, флаг `--minimized`), сворачивание в трей при закрытии, горячие клавиши (`Ctrl+Alt+D` питание, `Ctrl+Alt+M` режим), гашение дисплея при сне и блокировке (`WM_POWERBROADCAST` / `WM_WTSSESSION_CHANGE`), автозапуск в один клик (`schtasks /RL HIGHEST` при повышении прав или `HKCU\Run`) и режим приоритета `ABOVE_NORMAL`.

### Linux

Все датчики CPU, GPU, материнской платы и цифровых БП работают нативно из коробки через `hwmon` / `RAPL` / `drm` без дополнительной настройки.

#### 1. Сборка из исходников (или распаковка релизного архива)

```bash
cargo build --workspace --release
```

#### 2. Установка udev-правил (доступ к `/dev/hidraw*` без root)

```bash
sudo cp packaging/99-deeprust.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

#### 3. Установка бинарников и user-сервиса systemd

```bash
install -Dm755 target/release/deeprustd ~/.local/bin/deeprustd
install -Dm755 target/release/deeprust-gui ~/.local/bin/deeprust-gui
install -Dm644 packaging/deeprustd.service ~/.config/systemd/user/deeprustd.service
install -Dm644 packaging/deeprust.desktop ~/.local/share/applications/deeprust.desktop

systemctl --user daemon-reload
systemctl --user enable --now deeprustd.service
```

#### 4. Запуск GUI

```bash
deeprust-gui        # Автоподключение к демону, USB-устройству или Demo-режиму
deeprust-gui --demo # Запуск с синтетической телеметрией (не трогает HID)
```

Если `deeprustd` уже запущен, `deeprust-gui` общается с ним через `$XDG_RUNTIME_DIR/deeprust.sock` без конфликтов на `/dev/hidraw*`. Если демон или устройство недоступны, GUI автоматически переключается на прямой USB-доступ или Demo-режим. Глобальные горячие клавиши на Linux можно привязать в настройках DE к командам `deeprustd --toggle-power` и `deeprustd --next-mode` (примеры в [docs/MCP.md](docs/MCP.md)).

## Использование CLI

### `deeprustd`

```bash
deeprustd --list                               # Список подключённых устройств DeepCool
deeprustd --list-supported                     # Полный каталог поддерживаемых PID
deeprustd --status                             # Просмотр живых датчиков, PSU и вентиляторов hwmon
deeprustd --dump-log                           # Диагностический отчёт + хвост deeprust.log
deeprustd --mode cpu --unit c --interval 3     # Режим CPU, °C, ротация частота/RPM каждые 3 с
deeprustd --mode auto --cycle-modes cpu,gpu    # Автопереключение только CPU -> GPU
deeprustd --mode psu --psu-watts 750           # Режим PSU с номинальной мощностью для % нагрузки
deeprustd --toggle-power                       # Вкл./выкл. дисплей через IPC демона (Linux)
deeprustd --next-mode                          # Переключение CPU -> GPU -> PSU -> AUTO через IPC
deeprustd --mcp                                # Запуск stdio JSON-RPC MCP-сервера (docs/MCP.md)
deeprustd --demo --dry-run --once --packet-hex # Проверка пакетов без записи в HID
deeprustd --off                                # Погасить дисплей и выйти
```

### `deeprust-gui`

```bash
deeprust-gui                                   # Запуск 3-вкладочного GUI (автовыбор темы и языка)
deeprust-gui --demo --compact                  # Компактный мини-виджет с синтетическими данными
deeprust-gui --theme light --lang ru           # Переопределение на сессию: светлая тема, русский
deeprust-gui --tab diag                        # Открыть сразу вкладку «Диагностика и логи»
deeprust-gui --minimized                       # Запустить свёрнутым в системный трей
```

## Конфигурация и логи

- **Файл конфигурации**: `~/.config/deeprust/config.toml` (Linux) или `%APPDATA%\DeepRust\config.toml` (Windows).
- **Файл логов (с ротацией)**: `~/.config/deeprust/deeprust.log` (Linux) или `%APPDATA%\DeepRust\deeprust.log` (Windows), автоматическая ротация на ~512 КБ в `deeprust.log.1`.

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
high_priority = false
theme = "system"        # "system", "dark" или "light"
language = "system"     # "system", "en", "ru" или "zh"
warn_temp_c = 75        # 40..=110 °C (цвет предупреждения в превью)
crit_temp_c = 88        # 45..=115 °C, >= warn_temp_c (превью + тревога ak-classic)
cycle_cpu = true        # Включать CPU в цикл AUTO (или алиас: cycle_modes = "cpu,gpu")
cycle_gpu = true        # Включать GPU в цикл AUTO
cycle_psu = true        # Включать PSU в цикл AUTO
hotkeys_enabled = true  # Глобальные клавиши Windows: Ctrl+Alt+D / Ctrl+Alt+M
compact_mode = false    # Компактное окно мини-виджета
always_on_top = false   # Закреплять окно поверх остальных
```

- **Автоцикл (`auto_cycle = true`)**: включён по умолчанию — чередует включённые режимы в порядке `CPU (GHz) → CPU (RPM, если > 0) → GPU → PSU`. Если датчик оборотов вентилятора отсутствует (`fan_rpm == 0`), режим CPU остаётся на частоте (`0x02`) вместо показа `0 RPM`. Ограничить список можно через `cycle_cpu` / `cycle_gpu` / `cycle_psu` (или короткий параметр `cycle_modes = "cpu,gpu"` / `--cycle-modes`).
- **Диагностика и отчёты об ошибках**: откройте вкладку **Диагностика и логи** в `deeprust-gui` и нажмите **Copy Log** или **Open Log**, либо выполните `deeprustd --dump-log`, чтобы получить версию, ОС, конфиг, USB VID/PID/serial/протокол, бэкенд телеметрии, hex последнего TX-пакета и хвост `deeprust.log`.

## MCP-сервер (опционально)

DeepRust включает лёгкий stdio JSON-RPC 2.0 **MCP-сервер** без внешних зависимостей (`deeprustd --mcp`) с инструментами `list_devices`, `get_status`, `get_config`, `set_mode`, `set_power` и `get_log` — для безопасного опроса и управления дисплеем из AI-ассистентов и скриптов. Примеры подключения и настройки горячих клавиш на Linux собраны в [docs/MCP.md](docs/MCP.md).

## Участие в разработке

Мы будем рады пулл-реквестам, баг-репортам и особенно **отчётам о проверке на реальном железе** для неподтверждённых устройств DeepCool Digital и нативного Linux! Подробности в [CONTRIBUTING.md](CONTRIBUTING.md).

## Clean-Room и лицензия

DeepRust распространяется под лицензией **MIT** ([LICENSE](LICENSE)). Весь код написан независимо с нуля. Описание протоколов и паритет функций сверены по статическому анализу DeepCool 1.2.18 (см. [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md)) и дескрипторам HID (только чтение); проприетарные ресурсы, шрифты и GPL-код не используются.
