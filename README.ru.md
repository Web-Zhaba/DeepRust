**[English](README.md) | [Русский](README.ru.md) | [中文](README.zh-CN.md)**

# DeepRust

![DeepRust](assets/deeprust.png)

[![Последний релиз](https://img.shields.io/github/v/release/Web-Zhaba/DeepRust?style=flat-square)](https://github.com/Web-Zhaba/DeepRust/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/Web-Zhaba/DeepRust/ci.yml?branch=main&style=flat-square)](https://github.com/Web-Zhaba/DeepRust/actions/workflows/ci.yml)
[![Лицензия: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
[![Платформа](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-00b894?style=flat-square)](#быстрый-старт)
[![Rust](https://img.shields.io/badge/written%20in-Rust-orange?style=flat-square)](https://www.rust-lang.org/)

Сверхлёгкий **драйвер и GUI-сьют с программным рендерингом на Rust (`v0.7.0`)** с открытым исходным кодом для дисплеев **DeepCool Digital** (корпусов, воздушных кулеров и систем жидкостного охлаждения) под **Windows** и **нативный Linux** — замена официального ~750 МБ Electron-комбайна DeepCool на компактный пакет (~1.4 МБ на диске) с полноценной 7-экранной панелью управления (включая мультивендорную ARGB-подсветку материнских плат, расширенную поддержку вентиляторов Super I/O и `hwmon` и встроенное автообновление).

> **Установка на Linux одной командой:** `curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash`

> **Статус проверки на железе:** сейчас на физическом оборудовании **подтверждён только корпус CH270-DIGITAL (`3633:0016`)**. Остальные модели DeepCool Digital из таблицы ниже реализованы по результатам статического анализа протокола и остаются **неподтверждёнными**, пока их не проверят пользователи. У вас есть одна из этих моделей? Откройте [отчёт о совместимости устройства](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml)!

> **Важно про зависимости на Windows (PawnIO):** сами бинарники DeepRust написаны без тяжёлых рантаймов (без Electron, WebView2 и без внешних крейтов в `deeprust-core`/`deeprustd`). На **Linux** всё работает «из коробки» через `hwmon`, `RAPL` и `/dev/hidraw*`. А вот на **Windows** для полного функционала программа **не совсем без зависимостей**: чтобы читать **температуру/мощность CPU** и управлять **вентиляторами материнской платы**, нужен драйвер ядра — DeepRust использует опциональный сторонний подписанный драйвер **[PawnIO](https://pawnio.eu)** и официальные модули (`AMDFamily17.bin`, `IntelMSR.bin`, `LpcIO.bin`) в `%ProgramFiles%\PawnIO\modules\` (**не встроен**, нужны права администратора/UAC), либо **HWiNFO64 Shared Memory** как альтернативу. Во вкладке «Вентиляторы» есть кнопки **Установить PawnIO**, **Установить модули** и **Перенести модули** в один клик. Базовая загрузка/частота CPU, ОЗУ, GPU (ADLX/NVML) и оценка мощности БП работают без PawnIO.

## Готовность проекта

Проект достигает **100%** только при выполнении **всех трёх** критериев:

1. Все 20 устройств из каталога DeepCool Digital подтверждены на физическом оборудовании.
2. Полный функциональный паритет с официальным приложением DeepCool 1.2.18 — включая мониторинг, конфигурацию ПК (характеристики), список устройств, детали устройства, умное управление вентиляторами и настройки с диагностикой.
3. Подтверждённая стабильная работа на реальном железе под нативным Linux (а не только сборка в CI).

```text
Общий прогресс:          [██████████████░░░░░░]  68%  (среднее 3 критериев: 5% / 100% / 100%)

Проверка устройств       [█░░░░░░░░░░░░░░░░░░░]   5%  (1 / 20 устройств подтверждено на железе)
Полный паритет (v0.7.0)  [████████████████████] 100%  (Мониторинг, ПК, Устройства, Вентиляторы, RGB, Настройки)
Тестирование на Linux    [████████████████████] 100%  (подтверждено на реальном железе; CH270-DIGITAL, hwmon, SMBIOS)
Пакет Windows (v0.7.0)   [███████████████████░]  95%  (проверено на железе; CH270-DIGITAL)
```

> **Примечание:** в прошлых версиях из шкалы паритета исключались графики мониторинга и управление вентиляторами. Начиная с `v0.3.0`, шкала честно оценивает **полный критерий 100%** по трём релизным гейтам (проверка всех 20 устройств, полный паритет с DeepCool 1.2.18 и тестирование на реальном железе под нативным Linux). Подробный clean-room аудит против DeepCool 1.2.18 доступен в [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md).

## Что нового в v0.7.0

- **Мультивендорное управление USB HID ARGB-подсветкой (0 внешних крейтов)** — помимо **ASUS Aura USB** (`0x0B05`, расширено до 14 PID — ✅ проверено на железе) добавлена поддержка **MSI Mystic Light USB** (`0x1462`, 185-байтный Feature Report `0x52` с read-modify-write сохранением других зон и безопасным `save_data`), **Gigabyte RGB Fusion 2.0 USB** (`0x048D`, PID `8297`/`5702`/`5711`) и **ASRock Polychrome USB** (`0x26CE`, PID `01a2`) (MSI/Gigabyte/ASRock ждут подтверждения от сообщества на реальном железе).
- **Расширенная поддержка Super I/O на Windows (`PawnIO LpcIO.bin`) и `hwmon` на Linux** — добавлены **15 чипов ITE IT86xx/IT87xx** (`IT8721F`, `IT8728F`, `IT8771E`, `IT8772E`, `IT8620E`, `IT8625E`, `IT8628E`, `IT8655E`, `IT8665E`, `IT8686E`, `IT8688E`, `IT8689E`, `IT8696E`, `IT8792E`, `IT8795E` — 16-битный RPM + PWM с откатом SmartGuardian) и **Nuvoton `NCT6683D`/`NCT6686D`/`NCT6687D`** (безопасный read-only RPM) наряду с `NCT677x`/`NCT679x`; на Linux добавлены имена `fanN_label`, поддержка USB-хабов/СЖО (`corsaircpro`, `nzxt_smart2`, `nzxt_kraken2/3`, `aquacomputer_d5next`, `gigabyte_waterforce`), датчики `zenpower`/`asus_ec_sensors`/`gigabyte_wmi`/`msi-ec` и исключение GPU-вентиляторов (`amdgpu`/`radeon`/`nouveau`/`i915`/`xe`).
- **Обновления GUI, CLI, MCP и Linux-установщика** — отображение вендора/контроллера на экране RGB и в Diagnostics (EN/RU/ZH), новый флаг `deeprustd --list-rgb`, поле `vendor` в `--rgb-status` и MCP `get_rgb_status`/`set_rgb_lighting`, мультивендорные udev-правила в `packaging/70-deeprust.rules`, диагностика железа в `packaging/install.sh` и **157 юнит-тестов**.

### Ранее (`v0.6.0`)

- **Управление ARGB-подсветкой вентиляторов** — 7-й экран в `deeprust-gui` с живым превью LED-кольца, вкладками «Базовые» (2D SV/Hue палитра, #HEX, пресеты, избранное, сцены Работа/Игра/Ночь, 14 режимов) и «Расширенные» (каналы `all`/`0..3`, число диодов, температурная кривая, ночное приглушение, синхронизация акцента, критическое мигание, выключение при сне/выходе), глобальными клавишами Windows (`Ctrl+Alt+L` / `Ctrl+Alt+S`), пунктами трея, CLI `--rgb-*` и MCP-инструментами `get_rgb_status` / `set_rgb_lighting`.
- **Встроенное автообновление с проверкой SHA-256** — `deeprust-gui` проверяет GitHub Releases в фоне, сверяет SHA-256 архива и извлечённых бинарников встроенной реализацией без внешних зависимостей и безопасно обновляет файлы с откатом `.old` на Windows (включая UAC для защищённых папок) и атомарной заменой на Linux.
- **Нативный трей и single-instance на Linux** — системный трей StatusNotifierItem (`ksni`), скрытый автозапуск `--minimized`, активация существующего окна через abstract Unix socket и переключатель видимости иконки трея на Windows и Linux.
- **Укрепление безопасности и стабильности** — асинхронный overlapped HID I/O с таймаутами для ASUS Aura на Windows, проверка CPU-модуля PawnIO, чистое завершение по `WM_QUERYENDSESSION`/`SIGINT`/`SIGTERM` и обработка broken stdout pipe в `deeprustd`.

### Ранее (`v0.5.0`)

- **Нативный Linux-релиз, подтверждённый на реальном железе** — проверено на физическом оборудовании (CH270-DIGITAL, телеметрия CPU/GPU/PSU, модули памяти SMBIOS, имена GPU из `pci.ids`, управление вентиляторами материнской платы через `hwmon` на плате ASUS с `nct6799`). Установка на Linux одной командой:

  ```bash
  curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash
  ```

  Скрипт ставит udev-правила (hidraw, RAPL, hwmon PWM), tmpfiles-правило для DMI, бинарники, ярлык и `deeprustd.service`.
- **Исправления характеристик и вентиляторов на Linux** — раздел «Конфигурация ПК» теперь показывает реальные модули DDR5 из SMBIOS (с fallback на `/proc/meminfo`) и определяет модели GPU по `pci.ids` вместо PCI-кодов. В Smart Fan Control добавлены понятная диагностика hwmon и udev-права для PWM-каналов Super I/O Nuvoton/ITE/Fintek/Winbond, а также явное предупреждение, если каналы недоступны для записи.
- **Настройки запуска на Linux** — глобальные горячие клавиши и повышенный приоритет отключены; в настройках доступны **Автозапуск** и **Трей**. Автозапуск записывает `--minimized` и стартует скрыто в трее StatusNotifierItem, как на Windows (если трея нет — окно показывается видимым). Драйверы Super I/O (`nct6775`, `it87` и др.) можно закрепить на загрузку через `/etc/modules-load.d/deeprust-sensors.conf`.
- **MCP-сервер** — все 7 инструментов `deeprustd --mcp` проверены вживую, конфигурация клиента OpenCode V2 описана в [docs/MCP.md](docs/MCP.md).

### Ранее (`v0.3.0`)

`v0.3.0` расширяет DeepRust до **полного 6-экранного сьюта**, соответствующего DeepCool 1.2.18 — всё так же на программном рендеринге без GPU и без лишних зависимостей:

1. **Панель мониторинга (Monitoring Dashboard)** — двойные радиальные шкалы CPU/GPU, выбор GPU (дискретная и встроенная), VRAM, частота ОЗУ (`МГц`), карточки накопителей + скорость чтения/записи (`МБ/с`), скорость сети RX/TX (`КБ/с`).
2. **Конфигурация компьютера (Computer Configuration)** — сбор характеристик ОС и железа без WMI/PowerShell напрямую из SMBIOS Type 2/17, реестра, OS API и Linux DMI/sysfs (имя ПК, ОС, CPU, GPU, материнская плата, модули памяти, накопители).
3. **Список устройств (Devices List)** — карточки подключённых устройств из каталога DeepCool с живыми KPI и аккуратным пустым состоянием при отсутствии USB `0x3633`.
4. **Детали устройства (Device Detail)** — аутентичная широкая горизонтальная 7-сегментная панель CH270-DIGITAL, переключатель питания, выбор режима, фильтр цикла `AUTO` (`cycle_cpu`/`cycle_gpu`/`cycle_psu`), интервал ротации (`3`/`5`/`7` с), выбор датчика вентилятора и номинальная мощность БП.
5. **Умное управление вентиляторами (Smart Fan Control)** — безопасный режим `Motherboard : ON/OFF` (по умолчанию управление остаётся у BIOS/SmartFan и восстанавливается при выходе), 5 профилей (`Silent`, `Standard`, `Performance`, `Full Speed`, `Custom`), 5-шаговые ползунки сглаживания разгона/замедления и интерактивный редактор кривой PWM (PawnIO `LpcIO.bin` на Windows / `/sys/class/hwmon/hwmon*/pwm*` на Linux) с сохранением в `fans.toml`.
6. **Настройки и диагностика (Settings & Diagnostics)** — автозапуск, трей, приоритет `ABOVE_NORMAL`, `°C`/`°F`, локализация `EN`/`RU`/`ZH`, темы Auto/Light/Dark, пороги перегрева Warn/Crit, автогашение при сне/блокировке/выходе, глобальные горячие клавиши, кольцевой лог с кнопками **Copy Log** / **Open Log**, просмотр TX Hex и переключатель Demo/Live.

Кроме того:
- **Компактный мини-виджет поверх всех окон** (`compact_mode`, `always_on_top`) с быстрыми кнопками закрепления, разворачивания, питания и переключения режимов.
- **Опциональный stdio JSON-RPC MCP-сервер** (`deeprustd --mcp`) — теперь **7 инструментов**, включая новый `get_specs` и расширенный `get_status` (модель CPU, массив GPU с VRAM, частота ОЗУ, диски и I/O, сеть). Подробнее — в [docs/MCP.md](docs/MCP.md).

## Скриншоты и демо

![Демо DeepRust v0.3.0](assets/screenshots/demo.gif)

| | |
|---|---|
| ![Панель мониторинга (тёмная тема)](assets/screenshots/dashboard-dark.png)<br>**Мониторинг (тёмная тема)** | ![Панель мониторинга (светлая тема)](assets/screenshots/dashboard-light.png)<br>**Мониторинг (светлая тема)** |
| ![Управление дисплеем CH270-DIGITAL](assets/screenshots/device-ch270.png)<br>**Детали устройства — CH270-DIGITAL** | ![Умное управление вентиляторами](assets/screenshots/fan-control.png)<br>**Управление вентиляторами и кривая PWM** |
| ![Конфигурация компьютера](assets/screenshots/specs.png)<br>**Конфигурация ПК (без WMI)** | ![Настройки и диагностика](assets/screenshots/settings.png)<br>**Настройки и диагностика** |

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
| `deeprust-core` | Кодеры протоколов (`0x68` и classic), таблица устройств, конфиг, движок кривых вентиляторов (`fans.toml`/PWM, Super I/O Nuvoton и ITE), мультивендорный RGB (`rgb.toml`: ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome), sysinfo (SMBIOS/DMI), IPC, логгер, телеметрия, HID | **0 крейтов** |
| `deeprustd` | Консольный CLI (дисплей + RGB) + фоновый демон + Unix socket IPC на Linux + stdio MCP-сервер (9 инструментов) | только `deeprust-core` |
| `deeprust-gui` | 7-экранный сьют (Мониторинг, ПК, Устройства, Детали, Вентиляторы, RGB, Настройки и диагностика), автообновление, мини-виджет, i18n EN/RU/ZH, горячие клавиши, сон/блокировка, трей | `winit`, `softbuffer`, `fontdue` (+ `ksni` на Linux) |

### Измеренное потребление ресурсов (Windows x86_64)

На релизных сборках **`v0.7.0`** (`target/release/`): **398 КБ** (`deeprustd.exe`, 407 040 Б) и **1 014 КБ** (`deeprust-gui.exe`, 1 037 824 Б) — **1.38 МБ суммарно на диске**. Память в рантайме ниже (замерена на `v0.4.1`, та же архитектура без GPU) включает системные DLL Windows (`pdh.dll`, библиотеки GPU/HID), а для GUI — буфер кадра `softbuffer` и кэш шрифтов `fontdue`.

| Режим | Размер файла (`v0.7.0`) | Working Set (ОЗУ) | Private Bytes | CPU (старт) |
|---|---:|---:|---:|---:|
| `deeprustd.exe --demo --dry-run` | 398 КБ | 8.3 МБ | 1.5 МБ | 0.016 с |
| `deeprustd.exe --dry-run` *(живая телеметрия)* | 398 КБ | **16.9 МБ** | **3.7 МБ** | 0.062 с |
| `deeprust-gui.exe --demo --minimized` *(EN)* | 1 014 КБ | **31.8 МБ** | **18.5 МБ** | 0.062 с |
| `deeprust-gui.exe --demo` *(EN, мониторинг)* | 1 014 КБ | **39.2 МБ** | **24.9 МБ** | 0.094 с |
| `deeprust-gui.exe --minimized` *(живой, EN)* | 1 014 КБ | **31.8 МБ** | **18.3 МБ** | 0.078 с |

> По сравнению с ~750 МБ официального пакета DeepCool Electron и его фоновых служб на Windows, демон `deeprustd` занимает **~3.7 МБ private / ~16.9 МБ working set**, а `deeprust-gui` — всего **~18.3–24.9 МБ private / ~31.8–39.2 МБ working set** (**в ~19–44 раза легче!**). Системный CJK-шрифт (`msyh.ttc`) загружается лениво — только при включении китайской локали (`ZH`).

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

### Совместимость с материнскими платами (дисплеи, вентиляторы и RGB)

| Функция | Windows | Linux |
|---|---|---|
| **Дисплеи DeepCool Digital и телеметрия** | **Любая материнская плата** (обычный USB HID `0x3633:*`) | **Любая материнская плата** (`/dev/hidraw*`, `hwmon`, `RAPL`, `drm`) |
| **Управление вентиляторами (кривые PWM)** | Через PawnIO `LpcIO.bin`: **Nuvoton `NCT677x`/`NCT679x`** — RPM + PWM с восстановлением BIOS SmartFan (✅ проверено на плате ASUS с `NCT6799D`); **ITE `IT8620E`/`IT8625E`/`IT8628E`/`IT8655E`/`IT8665E`/`IT8686E`/`IT8688E`/`IT8689E`/`IT8696E`/`IT8721F`/`IT8728F`/`IT8771E`/`IT8772E`/`IT8792E`/`IT8795E`** (большинство плат Gigabyte, многие ASRock/ASUS/MSI) — 16-битные RPM + PWM с восстановлением SmartGuardian (❓ ждёт подтверждения на железе); **Nuvoton `NCT6683D`/`NCT6686D`/`NCT6687D`** (часто у MSI) — **только чтение RPM** (❓ не подтверждено). HWiNFO64 Shared Memory остаётся альтернативой только для RPM. | **Любая плата с драйвером `hwmon` PWM** — `nct6775`, `nct6683`, `nct6687`, `it87`, `f71882fg`, `w83627ehf`, `asus_ec_sensors`/`asus_wmi_sensors` (✅ проверено с `nct6775` на плате ASUS с `nct6799`), а также USB-хабы вентиляторов/СЖО через `hwmon` (`corsaircpro`, `nzxt_smart2`, `nzxt_kraken2/3`, `aquacomputer_d5next`, `gigabyte_waterforce`). Каналы получают имена из `fanN_label`, если драйвер их отдаёт. |
| **ARGB / RGB-подсветка вентиляторов** | USB HID без прав администратора: **ASUS Aura** (`0x0B05`, 14 PID — ✅ проверено на железе); **MSI Mystic Light** (`0x1462`, 185-байтный отчёт `0x52`, известные PID MS-7xxx + `7a00..=7eff` с проверкой отчёта), **Gigabyte RGB Fusion 2.0** (`0x048D`, PID `8297`/`5702`/`5711`), **ASRock Polychrome** (`0x26CE`, PID `01a2`) — ❓ ждут подтверждения от сообщества | Те же 4 USB HID-вендора через `/dev/hidraw*` (udev-правила уже в `70-deeprust.rules`; ASUS Aura ✅ проверено, MSI/Gigabyte/ASRock ❓ ждут подтверждения от сообщества) |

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
  - **PawnIO** (опционально, не входит в комплект DeepRust; **требуются права администратора**): если установлен [PawnIO](https://pawnio.eu) (`%ProgramFiles%\PawnIO\PawnIOLib.dll`), положите официальные подписанные модули из [`namazso/PawnIO.Modules`](https://github.com/namazso/PawnIO.Modules/releases) — `AMDFamily17.bin` (Ryzen 17h–1Ah `Tctl/Tdie` + RAPL PPT), `IntelMSR.bin` (Intel DTS + RAPL) и/или `LpcIO.bin` (вентиляторы Super I/O: Nuvoton NCT677x/679x — RPM + PWM, ITE IT86xx/IT87xx — RPM + PWM, Nuvoton NCT6683D/6686D/6687D — только RPM) — в `%ProgramFiles%\PawnIO\modules\` или `%ProgramFiles%\PawnIO\`.
  - Если PawnIO нужны права администратора, в `deeprust-gui` появляется кнопка **Run as Admin** (стандартный запрос UAC).
  - **HWiNFO64 Shared Memory** (опционально): включите *Shared Memory Support* в HWiNFO64 для чтения температуры/мощности CPU, корпусных вентиляторов и цифрового БП (`Global\HWiNFO_SENS_SM2`).
- **Трей, глобальные горячие клавиши, сон/блокировка, автообновление и автозапуск**: `deeprust-gui` включает нативную иконку в трее Win32 (`Shell_NotifyIconW`, флаг `--minimized` и переключатель видимости иконки), сворачивание в трей при закрытии, горячие клавиши (`Ctrl+Alt+D` питание, `Ctrl+Alt+M` режим, `Ctrl+Alt+L` RGB вкл./выкл., `Ctrl+Alt+S` сцена RGB), гашение дисплея при сне и блокировке (`WM_POWERBROADCAST` / `WM_WTSSESSION_CHANGE`), автозапуск в один клик (`schtasks /RL HIGHEST` при повышении прав или `HKCU\Run`), встроенное автообновление из GitHub Releases с проверкой SHA-256 и режим приоритета `ABOVE_NORMAL`.

### Linux

Все датчики CPU, GPU, материнской платы и цифровых БП работают нативно из коробки через `hwmon` / `RAPL` / `drm` без дополнительной настройки.

#### 1. Установка одной командой

```bash
# последний готовый релиз
curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash

# или из git-клона (сборка через cargo и установка)
./packaging/install.sh

# или из распакованного релизного архива
./install.sh
```

Скрипт делает всё сам: udev-правила (доступ к `/dev/hidraw*` без root для дисплеев DeepCool и RGB-контроллеров ASUS Aura / MSI Mystic Light / Gigabyte RGB Fusion 2.0 / ASRock Polychrome, чтение RAPL для CPU Power и запись PWM материнской платы через hwmon), tmpfiles-правило для чтения таблицы SMBIOS/DMI (спецификации модулей памяти), бинарники в `~/.local/bin`, ярлык и иконку, user-сервис `deeprustd.service` и запускает демон. Удаление: `./packaging/install.sh --uninstall`.

#### 2. Запуск GUI

```bash
deeprust-gui        # Автоподключение к демону, USB-устройству или Demo-режиму
deeprust-gui --demo # Запуск с синтетической телеметрией (не трогает HID)
```

Если `deeprustd` уже запущен, `deeprust-gui` общается с ним через `$XDG_RUNTIME_DIR/deeprust.sock` без конфликтов на `/dev/hidraw*`. Если демон или устройство недоступны, GUI автоматически переключается на прямой USB-доступ или Demo-режим. Глобальные горячие клавиши на Linux можно привязать в настройках DE к командам `deeprustd --toggle-power` и `deeprustd --next-mode` (примеры в [docs/MCP.md](docs/MCP.md)).

На Linux `deeprust-gui` использует системный трей через StatusNotifierItem (KDE/GNOME AppIndicator, Waybar, Quickshell и т.п.): клик по иконке открывает окно, контекстное меню повторяет меню трея Windows. Глобальные горячие клавиши по умолчанию отключены (`hotkeys_enabled` принудительно `false`) — используйте привязки DE, как показано выше. **Автозапуск** создаёт `~/.config/autostart/deeprust.desktop` с флагом `--minimized`, поэтому вход в систему запускает приложение скрыто в трее, а не открывает окно поверх рабочего стола; повторный запуск `deeprust-gui` показывает уже работающее окно через single-instance сокет, а закрытие окна сворачивает его обратно в трей. Если хост трея недоступен, `--minimized` откатывается к видимому окну. Для управления вентиляторами материнской платы загрузите драйвер Super I/O (`nct6775`, `it87` и т.п.) через `sudo sensors-detect` / `sudo modprobe nct6775` и закрепите его на будущие загрузки, например `echo nct6775 | sudo tee /etc/modules-load.d/deeprust-sensors.conf`; udev-правило установщика делает открытые каналы `pwm*` доступными для записи демону.

## Использование CLI

### `deeprustd`

```bash
deeprustd --list                               # Список подключённых устройств DeepCool
deeprustd --list-rgb                           # Список обнаруженных USB RGB-контроллеров (ASUS/MSI/Gigabyte/ASRock)
deeprustd --list-supported                     # Полный каталог поддерживаемых PID
deeprustd --status                             # Просмотр живых датчиков, PSU и вентиляторов hwmon
deeprustd --dump-log                           # Диагностический отчёт + хвост deeprust.log
deeprustd --mode cpu --unit c --interval 3     # Режим CPU, °C, ротация частота/RPM каждые 3 с
deeprustd --mode auto --cycle-modes cpu,gpu    # Автопереключение только CPU -> GPU
deeprustd --mode psu --psu-watts 750           # Режим PSU с номинальной мощностью для % нагрузки
deeprustd --toggle-power                       # Вкл./выкл. дисплей через IPC демона (Linux)
deeprustd --next-mode                          # Переключение CPU -> GPU -> PSU -> AUTO через IPC
deeprustd --mcp                                # Запуск stdio JSON-RPC MCP-сервера (9 инструментов, docs/MCP.md)
deeprustd --rgb-status                         # Статус конфигурации RGB и подключённого контроллера
deeprustd --rgb-scene game --rgb-brightness 85 # Применить сцену RGB и яркость
deeprustd --rgb-mode static --rgb-color #00D8F5 --rgb-save-mcu # Задать цвет и записать в MCU
deeprustd --rgb-off                            # Выключить подсветку вентиляторов
deeprustd --demo --dry-run --once --packet-hex # Проверка пакетов без записи в HID
deeprustd --off                                # Погасить дисплей и выйти
```

### `deeprust-gui`

```bash
deeprust-gui                                   # Запуск 7-экранного GUI (автовыбор темы и языка)
deeprust-gui --demo --compact                  # Компактный мини-виджет с синтетическими данными
deeprust-gui --theme light --lang ru           # Переопределение на сессию: светлая тема, русский
deeprust-gui --page rgb                        # Открыть сразу экран подсветки (RGB)
deeprust-gui --tab diag                        # Открыть сразу экран «Настройки и диагностика»
deeprust-gui --minimized                       # Запуск скрыто в системном трее (Windows и Linux; без трея окно остаётся видимым)
```

## Конфигурация и логи

- **Файл конфигурации**: `~/.config/deeprust/config.toml` (Linux) или `%APPDATA%\DeepRust\config.toml` (Windows).
- **Файл управления вентиляторами**: `~/.config/deeprust/fans.toml` (Linux) или `%APPDATA%\DeepRust\fans.toml` (Windows).
- **Файл подсветки RGB**: `~/.config/deeprust/rgb.toml` (Linux) или `%APPDATA%\DeepRust\rgb.toml` (Windows), автоматически подхватывается в `deeprust-gui` при изменении через CLI или MCP.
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
show_tray_icon = true
high_priority = false
theme = "system"        # "system", "dark" или "light"
language = "system"     # "system", "en", "ru" или "zh"
warn_temp_c = 75        # 40..=110 °C (цвет предупреждения в превью)
crit_temp_c = 88        # 45..=115 °C, >= warn_temp_c (превью + тревога ak-classic)
cycle_cpu = true        # Включать CPU в цикл AUTO (или алиас: cycle_modes = "cpu,gpu")
cycle_gpu = true        # Включать GPU в цикл AUTO
cycle_psu = true        # Включать PSU в цикл AUTO
hotkeys_enabled = false  # Глобальные клавиши Windows: Ctrl+Alt+D / M / L / S
compact_mode = false    # Компактное окно мини-виджета
always_on_top = false   # Закреплять окно поверх остальных
auto_update = true      # Фоновая проверка обновлений GitHub Releases (SHA-256)
```

`fans.toml` (умное управление вентиляторами, безопасный BIOS-режим по умолчанию):

```toml
motherboard_control = true              # true = оставить управление BIOS/SmartFan (по умолчанию)
channel_count = 5

fan0_name = "Fan #1"
fan0_preset = "standard"                # silent, standard, performance, full_speed, custom
fan0_curve = "30:25,50:40,65:55,80:75,100:100"
fan0_ramp_up = 2                        # 0 (самый плавный) ..= 4 (мгновенно)
fan0_ramp_down = 2                      # 0 (самый плавный) ..= 4 (мгновенно)
fan0_synced = false
```

`rgb.toml` (мультивендорная ARGB-подсветка — ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome):

```toml
enabled = true
mode = "static"                         # static, breathing, rainbow_wave, dual_gradient, temp_reactive, hw_rainbow, ...
primary_color = "#D95826"
secondary_color = "#00D8F5"
brightness = 80                         # 0..=100
speed = 5                               # 1..=10
target_channel = "all"                  # "all" или 0..=3
night_enabled = false                   # опциональное ночное снижение яркости
off_on_sleep = true
off_on_exit = false
```

- **Автоцикл (`auto_cycle = true`)**: включён по умолчанию — чередует включённые режимы в порядке `CPU (GHz) → CPU (RPM, если > 0) → GPU → PSU`. Если датчик оборотов вентилятора отсутствует (`fan_rpm == 0`), режим CPU остаётся на частоте (`0x02`) вместо показа `0 RPM`. Ограничить список можно через `cycle_cpu` / `cycle_gpu` / `cycle_psu` (или короткий параметр `cycle_modes = "cpu,gpu"` / `--cycle-modes`).
- **Диагностика и отчёты об ошибках**: откройте **Настройки и диагностика** в `deeprust-gui` и нажмите **Copy Log** или **Open Log**, либо выполните `deeprustd --dump-log`, чтобы получить версию, ОС, конфиг, USB VID/PID/serial/протокол, бэкенд телеметрии, hex последнего TX-пакета и хвост `deeprust.log`.

## MCP-сервер (опционально)

DeepRust включает лёгкий stdio JSON-RPC 2.0 **MCP-сервер** без внешних зависимостей (`deeprustd --mcp`) с **9 инструментами**: `list_devices`, `get_status`, `get_config`, `set_mode`, `set_power`, `get_log`, `get_specs`, `get_rgb_status` и `set_rgb_lighting` — для безопасного опроса телеметрии, характеристик ПК и управления дисплеем и подсветкой из AI-ассистентов и скриптов. Примеры подключения и настройки горячих клавиш на Linux собраны в [docs/MCP.md](docs/MCP.md).

## Участие в разработке

Мы будем рады пулл-реквестам, баг-репортам и особенно **отчётам о проверке на реальном железе** для неподтверждённых устройств DeepCool Digital и нативного Linux! Подробности в [CONTRIBUTING.md](CONTRIBUTING.md).

## Clean-Room и лицензия

DeepRust распространяется под лицензией **MIT** ([LICENSE](LICENSE)). Весь код написан независимо с нуля. Описание протоколов и паритет функций сверены по статическому анализу DeepCool 1.2.18 (см. [docs/AUDIT_DEEPCOOL.md](docs/AUDIT_DEEPCOOL.md)) и дескрипторам HID (только чтение); проприетарные ресурсы, шрифты и GPL-код не используются.
