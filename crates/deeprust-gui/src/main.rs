//! `deeprust-gui` — Ultra-lightweight universal GUI for DeepCool Digital displays.
//!
//! Built with `winit` + `softbuffer` + `fontdue` (NO WebView, NO Electron, NO OpenGL/Vulkan).
//! Includes 3-tab navigation (Device / Settings / Diagnostics), EN/RU/ZH localization,
//! global hotkeys, configurable alert thresholds, OS sleep/lock auto-blanking,
//! compact/pin mini-widget mode, rolling file logging, and native Windows system tray.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod i18n;
mod platform;
mod render;

use deeprust_core::config::{Config, DisplayMode, Language, RotateInterval, TempUnit, Theme};
use deeprust_core::hid::{list_devices, HidDeviceHandle, HidError};
use deeprust_core::ipc;
use deeprust_core::logger;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_init_report, build_update_report_with_alert,
    convert_temp, format_hex,
};
use deeprust_core::telemetry::{TelemetryCollector, TelemetrySnapshot};
use deeprust_core::{DeviceInfo, ProtocolFamily};
use i18n::{ResolvedLang, Strings};
use platform::{TrayEvent, TrayHandle, TrayLabels};
use render::{Canvas, Rect, TextRenderer};
use softbuffer::{Context, Surface};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Icon, Window, WindowId, WindowLevel};

// Embedded 64x64 RGBA icon (warm charcoal + Rust Orange DeepRust emblem, 16 KB raw).
const ICON_RGBA_64: &[u8] = include_bytes!("../../../assets/deeprust_64.rgba");

const BASE_W: i32 = 820;
const BASE_H: i32 = 564;
const FULL_MIN_W: f64 = 660.0;
const FULL_MIN_H: f64 = 454.0;

const COMPACT_W: i32 = 340;
const COMPACT_H: i32 = 460;
const COMPACT_MIN_W: f64 = 280.0;
const COMPACT_MIN_H: f64 = 380.0;

const ALERT_STEP_C: i8 = 2;

// Industrial matte DeepRust palettes (see docs/DESIGN.md).
// No pure #000000 or #ffffff, no gradients, no neon glows — warm-tinted neutrals (~42° OKLCH hue).
#[derive(Clone, Copy)]
struct Palette {
    bg: u32,
    card: u32,
    card_border: u32,
    panel_bg: u32,
    panel_border: u32,
    panel_slot: u32,
    panel_slot_border: u32,
    panel_track: u32,
    panel_text: u32,
    panel_muted: u32,
    btn_bg: u32,
    btn_hover: u32,
    accent: u32,
    accent_bright: u32,
    on_accent: u32,
    text: u32,
    text_dim: u32,
    text_muted: u32,
    seg_dim: u32,
    amber: u32,
    #[cfg(target_os = "windows")]
    amber_hover: u32,
    #[cfg(target_os = "windows")]
    on_amber: u32,
    red: u32,
    green: u32,
}

impl Palette {
    const DARK: Self = Self {
        bg: 0x110e0c,
        card: 0x191513,
        card_border: 0x2f2926,
        panel_bg: 0x0c0a09,
        panel_border: 0x292421,
        panel_slot: 0x14110f,
        panel_slot_border: 0x29221e,
        panel_track: 0x211c19,
        panel_text: 0xf2eeea,
        panel_muted: 0x827770,
        btn_bg: 0x221d1a,
        btn_hover: 0x2f2824,
        accent: 0xd95826,
        accent_bright: 0xef6c34,
        on_accent: 0xfbf7f4,
        text: 0xf2eeea,
        text_dim: 0xa39891,
        text_muted: 0x6b625d,
        seg_dim: 0x241d19,
        amber: 0xe08e26,
        #[cfg(target_os = "windows")]
        amber_hover: 0xf0a23c,
        #[cfg(target_os = "windows")]
        on_amber: 0x17120e,
        red: 0xd9483b,
        green: 0x2e9e6e,
    };

    // Light theme uses a matte light LCD-style preview bezel (#e6dfd9) per docs/DESIGN.md.
    const LIGHT: Self = Self {
        bg: 0xf4f0ec,
        card: 0xfaf7f4,
        card_border: 0xdcd4cd,
        panel_bg: 0xe6dfd9,
        panel_border: 0xcfc6be,
        panel_slot: 0xefe9e3,
        panel_slot_border: 0xd5ccc4,
        panel_track: 0xdad1c9,
        panel_text: 0x1b1614,
        panel_muted: 0x6f635b,
        btn_bg: 0xe9e2dc,
        btn_hover: 0xddd4cc,
        accent: 0xc44818,
        accent_bright: 0xc44818,
        on_accent: 0xfbf7f4,
        text: 0x1b1614,
        text_dim: 0x5a5049,
        text_muted: 0x877b73,
        seg_dim: 0xd8cfc7,
        amber: 0xb86a0c,
        #[cfg(target_os = "windows")]
        amber_hover: 0xcf7c14,
        #[cfg(target_os = "windows")]
        on_amber: 0xfbf7f4,
        red: 0xc23429,
        green: 0x1c7d54,
    };

    const fn for_theme(theme: Theme, system_dark: bool) -> Self {
        match theme {
            Theme::System => {
                if system_dark {
                    Self::DARK
                } else {
                    Self::LIGHT
                }
            }
            Theme::Dark => Self::DARK,
            Theme::Light => Self::LIGHT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Device,
    Settings,
    Diagnostics,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Device, Self::Settings, Self::Diagnostics];

    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "device" | "display" => Some(Self::Device),
            "settings" | "setting" => Some(Self::Settings),
            "diag" | "diagnostics" | "logs" => Some(Self::Diagnostics),
            _ => None,
        }
    }

    fn label(self, s: &Strings) -> &'static str {
        match self {
            Self::Device => s.tab_device,
            Self::Settings => s.tab_settings,
            Self::Diagnostics => s.tab_diagnostics,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    CycleDevice,
    SelectTab(Tab),
    ToggleCompact,
    TogglePin,
    TogglePower,
    SetMode(DisplayMode),
    ToggleAutoCycle,
    ToggleCycleMode(DisplayMode),
    SetRotate(RotateInterval),
    SetUnit(TempUnit),
    CycleFan,
    CyclePsuWatts,
    SetPollMs(u64),
    AdjustWarnTemp(i8),
    AdjustCritTemp(i8),
    ToggleBlankSleep,
    ToggleBlankLock,
    ToggleBlankExit,
    ToggleHotkeys,
    ToggleAutostart,
    ToggleTray,
    TogglePriority,
    SetTheme(Theme),
    SetLanguage(Language),
    ToggleDemo,
    ToggleHex,
    CopyLog,
    OpenLog,
    SaveConfig,
    #[cfg(target_os = "windows")]
    RunAsAdmin,
}

fn action_hint(action: Action, s: &Strings) -> &'static str {
    match action {
        Action::CycleDevice => s.hint_device,
        Action::SelectTab(Tab::Device) => s.hint_tab_device,
        Action::SelectTab(Tab::Settings) => s.hint_tab_settings,
        Action::SelectTab(Tab::Diagnostics) => s.hint_tab_diagnostics,
        Action::ToggleCompact => s.hint_compact,
        Action::TogglePin => s.hint_pin,
        Action::TogglePower => s.hint_power,
        Action::SetMode(DisplayMode::Cpu) => s.hint_mode_cpu,
        Action::SetMode(DisplayMode::Gpu) => s.hint_mode_gpu,
        Action::SetMode(DisplayMode::Psu) => s.hint_mode_psu,
        Action::ToggleAutoCycle => s.hint_auto_cycle,
        Action::ToggleCycleMode(_) => s.hint_cycle_filter,
        Action::SetRotate(_) => s.hint_rotate,
        Action::SetUnit(_) => s.hint_unit,
        Action::CyclePsuWatts => s.hint_psu_watts,
        Action::CycleFan => s.hint_fan,
        Action::SetPollMs(_) => s.hint_poll,
        Action::AdjustWarnTemp(_) => s.hint_alert_warn,
        Action::AdjustCritTemp(_) => s.hint_alert_crit,
        Action::ToggleBlankSleep => s.hint_blank_sleep,
        Action::ToggleBlankLock => s.hint_blank_lock,
        Action::ToggleBlankExit => s.hint_blank_exit,
        Action::ToggleHotkeys => s.hint_hotkeys,
        Action::ToggleAutostart => s.hint_autostart,
        Action::ToggleTray => s.hint_tray,
        Action::TogglePriority => s.hint_priority,
        Action::SetTheme(_) => s.hint_theme,
        Action::SetLanguage(_) => s.hint_language,
        Action::ToggleDemo => s.hint_demo,
        Action::ToggleHex => s.hint_hex,
        Action::CopyLog => s.hint_copy_log,
        Action::OpenLog => s.hint_open_log,
        Action::SaveConfig => s.hint_save,
        #[cfg(target_os = "windows")]
        Action::RunAsAdmin => s.hint_run_admin,
    }
}

#[derive(Default)]
struct HitMap {
    items: Vec<(Rect, Action)>,
}

impl HitMap {
    fn clear(&mut self) {
        self.items.clear();
    }
    fn push(&mut self, rect: Rect, action: Action) {
        self.items.push((rect, action));
    }
    fn find(&self, x: i32, y: i32) -> Option<Action> {
        self.items
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, a)| *a)
    }
}

enum ConnectionMode {
    Daemon,
    Direct(HidDeviceHandle),
    None(String),
}

#[derive(Default, Debug, PartialEq, Eq)]
struct CliArgs {
    force_demo: bool,
    start_minimized: bool,
    theme: Option<Theme>,
    lang: Option<Language>,
    tab: Option<Tab>,
    compact: bool,
}

fn parse_cli_args<I: IntoIterator<Item = String>>(args: I) -> CliArgs {
    let mut cli = CliArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if let Some((flag, val)) = arg.split_once('=') {
            match flag {
                "--theme" => cli.theme = Theme::parse(val),
                "--lang" => cli.lang = Language::parse(val),
                "--tab" => cli.tab = Tab::parse(val),
                _ => {}
            }
            continue;
        }
        match arg.as_str() {
            "--demo" => cli.force_demo = true,
            "--minimized" | "--tray" => cli.start_minimized = true,
            "--compact" => cli.compact = true,
            "--theme" => {
                if let Some(v) = iter.next() {
                    cli.theme = Theme::parse(&v);
                }
            }
            "--lang" => {
                if let Some(v) = iter.next() {
                    cli.lang = Language::parse(&v);
                }
            }
            "--tab" => {
                if let Some(v) = iter.next() {
                    cli.tab = Tab::parse(&v);
                }
            }
            _ => {}
        }
    }
    cli
}

fn resolve_lang(lang: Language) -> ResolvedLang {
    match lang {
        Language::System => i18n::detect_system_lang(),
        Language::En => ResolvedLang::En,
        Language::Ru => ResolvedLang::Ru,
        Language::Zh => ResolvedLang::Zh,
    }
}

fn tray_labels_for(lang: ResolvedLang) -> TrayLabels {
    let s = i18n::strings(lang);
    TrayLabels {
        open: s.tray_open,
        mode_cpu: s.tray_mode_cpu,
        mode_gpu: s.tray_mode_gpu,
        mode_psu: s.tray_mode_psu,
        toggle_auto: s.tray_toggle_auto,
        toggle_power: s.tray_toggle_power,
        quit: s.tray_quit,
    }
}

fn is_effective_screen_on(
    screen_on: bool,
    blank_on_sleep: bool,
    blank_on_lock: bool,
    suppressed_by_sleep: bool,
    suppressed_by_lock: bool,
) -> bool {
    screen_on && !(blank_on_sleep && suppressed_by_sleep) && !(blank_on_lock && suppressed_by_lock)
}

fn adjust_warn_temp(cfg: &mut Config, delta: i8) {
    let next = (cfg.warn_temp_c as i16 + delta as i16).clamp(40, 110) as u8;
    cfg.warn_temp_c = next;
    cfg.crit_temp_c = cfg.crit_temp_c.clamp(45, 115).max(cfg.warn_temp_c);
}

fn adjust_crit_temp(cfg: &mut Config, delta: i8) {
    let min_crit = cfg.warn_temp_c.max(45) as i16;
    let next = (cfg.crit_temp_c as i16 + delta as i16).clamp(min_crit, 115) as u8;
    cfg.crit_temp_c = next;
}

fn toggle_cycle_filter(cfg: &mut Config, mode: DisplayMode) -> bool {
    let enabled_count =
        u8::from(cfg.cycle_cpu) + u8::from(cfg.cycle_gpu) + u8::from(cfg.cycle_psu);
    let current = cfg.is_cycle_enabled(mode);
    // Keep at least one mode enabled in the cycle filter.
    if current && enabled_count <= 1 {
        return false;
    }
    match mode {
        DisplayMode::Cpu => cfg.cycle_cpu = !cfg.cycle_cpu,
        DisplayMode::Gpu => cfg.cycle_gpu = !cfg.cycle_gpu,
        DisplayMode::Psu => cfg.cycle_psu = !cfg.cycle_psu,
    }
    true
}

fn truncate_to_width(text: &mut TextRenderer, s: &str, max_w: f32, size_px: f32) -> String {
    if max_w <= 0.0 || text.measure(s, size_px) <= max_w {
        return s.to_string();
    }
    let ellipsis = "...";
    let ew = text.measure(ellipsis, size_px);
    if ew >= max_w {
        return String::new();
    }
    let mut out = String::new();
    for ch in s.chars() {
        out.push(ch);
        if text.measure(&out, size_px) + ew > max_w {
            out.pop();
            break;
        }
    }
    out.push_str(ellipsis);
    out
}

fn fill_rect(fb: &mut Canvas<'_>, rect: Rect, color: u32) {
    let x0 = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    let x1 = (rect.x + rect.w).min(fb.width as i32).max(0) as usize;
    let y1 = (rect.y + rect.h).min(fb.height as i32).max(0) as usize;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        let row = y * fb.width;
        fb.pixels[row + x0..row + x1].fill(color);
    }
}

struct App {
    window: Option<Rc<Window>>,
    context: Option<Context<Rc<Window>>>,
    surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    tray: Option<TrayHandle>,
    start_minimized: bool,
    window_visible: bool,
    text: TextRenderer,
    cfg: Config,
    cfg_path: PathBuf,
    active_tab: Tab,
    autostart_on: bool,
    collector: TelemetryCollector,
    snap: TelemetrySnapshot,
    devices: Vec<DeviceInfo>,
    selected_dev_idx: usize,
    conn: ConnectionMode,
    demo_mode: bool,
    show_hex: bool,
    suppressed_by_sleep: bool,
    suppressed_by_lock: bool,
    cycle_mode: DisplayMode,
    alt_phase: bool,
    last_rotate: Instant,
    last_reconnect: Instant,
    next_tick: Instant,
    last_packet: [u8; 64],
    last_active_len: usize,
    saved_until: Option<Instant>,
    copied_until: Option<Instant>,
    log_tail_cache: String,
    cursor: (f64, f64),
    hovered: Option<Action>,
    hits: HitMap,
}

impl App {
    fn new(
        cfg: Config,
        cfg_path: PathBuf,
        force_demo: bool,
        start_minimized: bool,
        initial_tab: Tab,
        tray: Option<TrayHandle>,
    ) -> Self {
        platform::apply_priority(cfg.high_priority);
        let lang = resolve_lang(cfg.language);
        platform::update_tray_labels(tray_labels_for(lang));
        let autostart_on = platform::is_autostart_enabled();
        let devices = list_devices();
        let selected_dev_idx = if cfg.device_serial.is_empty() {
            0
        } else {
            devices
                .iter()
                .position(|d| d.serial == cfg.device_serial)
                .unwrap_or(0)
        };
        let (conn, demo_mode) = if force_demo {
            (ConnectionMode::None("demo mode".to_string()), true)
        } else {
            connect_backend(&cfg, &devices)
        };
        match &conn {
            ConnectionMode::Daemon => {
                logger::log_info("gui connected to deeprustd via IPC");
            }
            ConnectionMode::Direct(dev) => {
                logger::log_info(&format!(
                    "gui connected directly to {} ({:04x}:{:04x}, proto={})",
                    dev.info.display_name(),
                    dev.info.vid,
                    dev.info.pid,
                    dev.info.protocol.as_str()
                ));
            }
            ConnectionMode::None(reason) => {
                logger::log_warn(&format!("gui started without device: {reason}"));
            }
        }
        let mut collector = TelemetryCollector::new(demo_mode);
        let mut snap = collector.sample();
        snap.apply_psu_rating(cfg.psu_rated_w);
        let initial_mode = cfg.mode;
        let now = Instant::now();
        let log_tail_cache = if initial_tab == Tab::Diagnostics {
            logger::read_tail(7)
        } else {
            String::new()
        };

        let mut app = Self {
            window: None,
            context: None,
            surface: None,
            tray,
            start_minimized,
            window_visible: !start_minimized,
            text: TextRenderer::load_system_font(),
            cfg,
            cfg_path,
            active_tab: initial_tab,
            autostart_on,
            collector,
            snap,
            devices,
            selected_dev_idx,
            conn,
            demo_mode,
            show_hex: false,
            suppressed_by_sleep: false,
            suppressed_by_lock: false,
            cycle_mode: initial_mode,
            alt_phase: false,
            last_rotate: now,
            last_reconnect: now,
            next_tick: now + Duration::from_millis(250),
            last_packet: [0u8; 64],
            last_active_len: 42,
            saved_until: None,
            copied_until: None,
            log_tail_cache,
            cursor: (-1.0, -1.0),
            hovered: None,
            hits: HitMap::default(),
        };
        app.push_packet();
        app
    }

    fn effective_screen_on(&self) -> bool {
        is_effective_screen_on(
            self.cfg.screen_on,
            self.cfg.blank_on_sleep,
            self.cfg.blank_on_lock,
            self.suppressed_by_sleep,
            self.suppressed_by_lock,
        )
    }

    fn current_protocol(&self) -> ProtocolFamily {
        match &self.conn {
            ConnectionMode::Direct(dev) => dev.info.protocol,
            _ => self
                .devices
                .get(self.selected_dev_idx)
                .or_else(|| self.devices.first())
                .map(|d| d.protocol)
                .unwrap_or(ProtocolFamily::ChDigital06),
        }
    }

    fn current_device_info(&self) -> Option<&DeviceInfo> {
        match &self.conn {
            ConnectionMode::Direct(dev) => Some(&dev.info),
            _ => self
                .devices
                .get(self.selected_dev_idx)
                .or_else(|| self.devices.first()),
        }
    }

    fn active_mode(&self) -> DisplayMode {
        if self.cfg.auto_cycle {
            self.cycle_mode
        } else {
            self.cfg.mode
        }
    }

    fn next_cycle_label(&self) -> &'static str {
        let fan_rpm = self.snap.fan_rpm(&self.cfg.fan_sensor);
        if self.cycle_mode == DisplayMode::Cpu && !self.alt_phase && fan_rpm > 0 {
            "RPM"
        } else {
            self.cfg.next_cycle_mode(self.cycle_mode).label()
        }
    }

    fn last_tx_summary(&self) -> String {
        let hex = format_hex(&self.last_packet[..self.last_active_len.min(30)]);
        let chk = if self.last_active_len >= 2 {
            self.last_packet[self.last_active_len - 2]
        } else {
            0
        };
        format!(
            "TX ({}B, chk=0x{:02x}): {} ...",
            self.last_active_len, chk, hex
        )
    }

    fn push_packet(&mut self) {
        let proto = self.current_protocol();
        let fan_rpm = self.snap.fan_rpm(&self.cfg.fan_sensor);
        let active_mode = self.active_mode();
        let effective_alt = if active_mode == DisplayMode::Cpu && fan_rpm == 0 {
            false
        } else {
            self.alt_phase
        };
        let pkt = if self.effective_screen_on() {
            build_update_report_with_alert(
                proto,
                &self.snap,
                active_mode,
                self.cfg.unit,
                effective_alt,
                fan_rpm,
                self.cfg.crit_temp_c as f32,
            )
        } else {
            build_close_report(proto)
        };
        self.last_active_len = active_frame_len(proto);
        self.last_packet = pkt;

        if !self.demo_mode {
            if let ConnectionMode::Direct(ref mut dev) = self.conn {
                if let Err(e) = dev.write_report(&pkt) {
                    let msg = e.to_string();
                    logger::log_error(&format!("hid write failed: {msg}"));
                    self.conn = ConnectionMode::None(msg);
                }
            }
        }
    }

    fn notify_daemon_if_active(&mut self) {
        if matches!(self.conn, ConnectionMode::Daemon) {
            let cmd = format!(
                "SET screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={} fan_sensor={} psu_rated_w={} hide_to_tray={} high_priority={} warn_temp_c={} crit_temp_c={} blank_on_sleep={} blank_on_lock={} blank_on_exit={} cycle_cpu={} cycle_gpu={} cycle_psu={} hotkeys_enabled={}",
                u8::from(self.cfg.screen_on),
                self.cfg.mode.as_str(),
                u8::from(self.cfg.auto_cycle),
                self.cfg.unit.as_str(),
                self.cfg.rotate_interval.secs(),
                self.cfg.poll_ms,
                self.cfg.fan_sensor.replace(' ', "%20"),
                self.cfg.psu_rated_w,
                u8::from(self.cfg.hide_to_tray),
                u8::from(self.cfg.high_priority),
                self.cfg.warn_temp_c,
                self.cfg.crit_temp_c,
                u8::from(self.cfg.blank_on_sleep),
                u8::from(self.cfg.blank_on_lock),
                u8::from(self.cfg.blank_on_exit),
                u8::from(self.cfg.cycle_cpu),
                u8::from(self.cfg.cycle_gpu),
                u8::from(self.cfg.cycle_psu),
                u8::from(self.cfg.hotkeys_enabled),
            );
            if ipc::send_command(&cmd).is_none() {
                logger::log_warn("deeprustd IPC disconnected, reconnecting");
                let (c, _) = connect_backend(&self.cfg, &self.devices);
                self.conn = c;
            }
        }
    }

    fn try_reconnect(&mut self) {
        if self.demo_mode || !matches!(self.conn, ConnectionMode::None(_)) {
            return;
        }
        if self.last_reconnect.elapsed() < Duration::from_secs(3) {
            return;
        }
        self.last_reconnect = Instant::now();
        self.devices = list_devices();
        let (c, _) = connect_backend(&self.cfg, &self.devices);
        match &c {
            ConnectionMode::Daemon => {
                logger::log_info("reconnected to deeprustd via IPC");
                self.conn = c;
            }
            ConnectionMode::Direct(dev) => {
                logger::log_info(&format!(
                    "reconnected to {} ({:04x}:{:04x})",
                    dev.info.display_name(),
                    dev.info.vid,
                    dev.info.pid
                ));
                self.conn = c;
            }
            ConnectionMode::None(_) => {}
        }
    }

    fn apply_window_level(&self) {
        if let Some(ref win) = self.window {
            let level = if self.cfg.always_on_top || self.cfg.compact_mode {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            };
            win.set_window_level(level);
        }
    }

    fn apply_window_mode(&self) {
        if let Some(ref win) = self.window {
            self.apply_window_level();
            if self.cfg.compact_mode {
                win.set_min_inner_size(Some(LogicalSize::new(COMPACT_MIN_W, COMPACT_MIN_H)));
                let _ = win.request_inner_size(LogicalSize::new(COMPACT_W as f64, COMPACT_H as f64));
            } else {
                win.set_min_inner_size(Some(LogicalSize::new(FULL_MIN_W, FULL_MIN_H)));
                let _ = win.request_inner_size(LogicalSize::new(BASE_W as f64, BASE_H as f64));
            }
        }
    }

    fn show_window(&mut self) {
        self.window_visible = true;
        if let Some(ref win) = self.window {
            win.set_visible(true);
            win.set_minimized(false);
            self.apply_window_level();
            win.focus_window();
            win.request_redraw();
        }
    }

    fn hide_window(&mut self) {
        self.window_visible = false;
        if let Some(ref win) = self.window {
            win.set_visible(false);
        }
    }

    fn refresh_log_tail(&mut self) {
        self.log_tail_cache = logger::read_tail(7);
    }

    fn request_redraw(&self) {
        if self.window_visible {
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        self.try_reconnect();

        let mut next = self.collector.sample();
        next.apply_psu_rating(self.cfg.psu_rated_w);
        self.snap = next;

        let fan_rpm = self.snap.fan_rpm(&self.cfg.fan_sensor);
        let rot = Duration::from_secs(self.cfg.rotate_interval.secs());
        if self.last_rotate.elapsed() + Duration::from_millis(80) >= rot {
            if self.cfg.auto_cycle {
                if self.cycle_mode == DisplayMode::Cpu && !self.alt_phase && fan_rpm > 0 {
                    self.alt_phase = true;
                } else {
                    self.alt_phase = false;
                    self.cycle_mode = self.cfg.next_cycle_mode(self.cycle_mode);
                }
            } else {
                self.cycle_mode = self.cfg.mode;
                self.alt_phase = !self.alt_phase;
            }
            self.last_rotate = now;
        }

        self.push_packet();
        self.next_tick = now + Duration::from_millis(self.cfg.poll_ms.clamp(250, 10_000));
        if let Some(until) = self.saved_until {
            if now >= until {
                self.saved_until = None;
            }
        }
        if let Some(until) = self.copied_until {
            if now >= until {
                self.copied_until = None;
            }
        }
        if self.active_tab == Tab::Diagnostics && self.window_visible {
            self.refresh_log_tail();
        }
        self.request_redraw();
    }

    fn handle_tray_event(&mut self, event: TrayEvent, event_loop: &ActiveEventLoop) {
        match event {
            TrayEvent::Show => self.show_window(),
            TrayEvent::TogglePower => {
                logger::log_info("hotkey/tray: toggle power");
                self.handle_action(Action::TogglePower);
            }
            TrayEvent::SetMode(m) => {
                logger::log_info(&format!("tray: set mode {}", m.as_str()));
                self.handle_action(Action::SetMode(m));
            }
            TrayEvent::CycleMode => {
                let _ = ipc::apply_action_command(&mut self.cfg, "NEXT_MODE");
                self.cycle_mode = self.cfg.mode;
                self.alt_phase = false;
                self.last_rotate = Instant::now();
                logger::log_info(&format!(
                    "hotkey: cycle mode -> {} (auto={})",
                    self.cfg.mode.as_str(),
                    self.cfg.auto_cycle
                ));
                self.notify_daemon_if_active();
                self.push_packet();
                self.request_redraw();
            }
            TrayEvent::ToggleAuto => {
                logger::log_info("tray: toggle auto cycle");
                self.handle_action(Action::ToggleAutoCycle);
            }
            TrayEvent::SystemSleep => {
                self.suppressed_by_sleep = true;
                logger::log_info("power event: system sleep");
                self.push_packet();
                self.request_redraw();
            }
            TrayEvent::SystemWake => {
                self.suppressed_by_sleep = false;
                logger::log_info("power event: system wake");
                self.push_packet();
                self.request_redraw();
            }
            TrayEvent::SessionLock => {
                self.suppressed_by_lock = true;
                logger::log_info("session event: locked");
                self.push_packet();
                self.request_redraw();
            }
            TrayEvent::SessionUnlock => {
                self.suppressed_by_lock = false;
                logger::log_info("session event: unlocked");
                self.push_packet();
                self.request_redraw();
            }
            TrayEvent::Quit => self.quit_cleanly(event_loop),
        }
    }

    fn quit_cleanly(&mut self, event_loop: &ActiveEventLoop) {
        logger::log_info("gui exiting");
        if self.cfg.blank_on_exit && !self.demo_mode {
            if let ConnectionMode::Direct(ref mut dev) = self.conn {
                let _ = dev.write_report(&build_close_report(dev.info.protocol));
            }
        }
        let _ = self.tray.take();
        event_loop.exit();
    }

    fn handle_action(&mut self, action: Action) {
        let mut sync_hw = false;
        match action {
            Action::CycleDevice => {
                self.devices = list_devices();
                if self.devices.is_empty() {
                    self.cfg.device_serial.clear();
                    self.selected_dev_idx = 0;
                    self.conn = ConnectionMode::None("no device found".to_string());
                    logger::log_warn("rescan: no USB HID devices found");
                } else {
                    self.selected_dev_idx = (self.selected_dev_idx + 1) % self.devices.len();
                    self.cfg.device_serial = self.devices[self.selected_dev_idx].serial.clone();
                    if !self.demo_mode {
                        let (c, _) = connect_backend(&self.cfg, &self.devices);
                        if let ConnectionMode::Direct(ref dev) = c {
                            logger::log_info(&format!(
                                "switched device to {} ({:04x}:{:04x})",
                                dev.info.display_name(),
                                dev.info.vid,
                                dev.info.pid
                            ));
                        }
                        self.conn = c;
                    }
                }
                sync_hw = true;
            }
            Action::SelectTab(tab) => {
                self.active_tab = tab;
                if tab == Tab::Diagnostics {
                    self.refresh_log_tail();
                }
            }
            Action::ToggleCompact => {
                self.cfg.compact_mode = !self.cfg.compact_mode;
                self.hovered = None;
                self.apply_window_mode();
            }
            Action::TogglePin => {
                self.cfg.always_on_top = !self.cfg.always_on_top;
                self.apply_window_level();
            }
            Action::TogglePower => {
                self.cfg.screen_on = !self.cfg.screen_on;
                logger::log_info(&format!("display power -> {}", self.cfg.screen_on));
                sync_hw = true;
            }
            Action::SetMode(m) => {
                self.cfg.mode = m;
                self.cfg.auto_cycle = false;
                self.cycle_mode = m;
                self.alt_phase = false;
                self.last_rotate = Instant::now();
                logger::log_info(&format!("display mode -> {} (locked)", m.as_str()));
                sync_hw = true;
            }
            Action::ToggleAutoCycle => {
                self.cfg.auto_cycle = !self.cfg.auto_cycle;
                self.cycle_mode = if self.cfg.auto_cycle && !self.cfg.is_cycle_enabled(self.cfg.mode)
                {
                    self.cfg.next_cycle_mode(self.cfg.mode)
                } else {
                    self.cfg.mode
                };
                self.alt_phase = false;
                self.last_rotate = Instant::now();
                logger::log_info(&format!("auto cycle -> {}", self.cfg.auto_cycle));
                sync_hw = true;
            }
            Action::ToggleCycleMode(m) => {
                if toggle_cycle_filter(&mut self.cfg, m) {
                    if self.cfg.auto_cycle && !self.cfg.is_cycle_enabled(self.cycle_mode) {
                        self.cycle_mode = self.cfg.next_cycle_mode(self.cycle_mode);
                        self.alt_phase = false;
                    }
                    sync_hw = true;
                }
            }
            Action::SetRotate(r) => {
                self.cfg.rotate_interval = r;
                self.last_rotate = Instant::now();
                sync_hw = true;
            }
            Action::SetUnit(u) => {
                self.cfg.unit = u;
                sync_hw = true;
            }
            Action::CyclePsuWatts => {
                const PRESETS: [u16; 7] = [0, 550, 650, 750, 850, 1000, 1200];
                let next_w = match PRESETS.iter().position(|&w| w == self.cfg.psu_rated_w) {
                    Some(i) => PRESETS[(i + 1) % PRESETS.len()],
                    None => 750,
                };
                self.cfg.psu_rated_w = next_w;
                if next_w == 0 {
                    self.snap.psu_usage_pct = 0.0;
                } else {
                    self.snap.apply_psu_rating(next_w);
                }
                sync_hw = true;
            }
            Action::CycleFan => {
                let fans = self.collector.discovered_fans();
                if fans.is_empty() {
                    self.cfg.fan_sensor.clear();
                } else if self.cfg.fan_sensor.is_empty() {
                    self.cfg.fan_sensor = fans[0].0.clone();
                } else if let Some(pos) = fans.iter().position(|(id, _)| *id == self.cfg.fan_sensor)
                {
                    if pos + 1 < fans.len() {
                        self.cfg.fan_sensor = fans[pos + 1].0.clone();
                    } else {
                        self.cfg.fan_sensor.clear();
                    }
                } else {
                    self.cfg.fan_sensor.clear();
                }
                sync_hw = true;
            }
            Action::SetPollMs(ms) => {
                self.cfg.poll_ms = ms;
                self.next_tick = Instant::now() + Duration::from_millis(ms);
                sync_hw = true;
            }
            Action::AdjustWarnTemp(delta) => {
                adjust_warn_temp(&mut self.cfg, delta);
                sync_hw = true;
            }
            Action::AdjustCritTemp(delta) => {
                adjust_crit_temp(&mut self.cfg, delta);
                sync_hw = true;
            }
            Action::ToggleBlankSleep => {
                self.cfg.blank_on_sleep = !self.cfg.blank_on_sleep;
                sync_hw = true;
            }
            Action::ToggleBlankLock => {
                self.cfg.blank_on_lock = !self.cfg.blank_on_lock;
                sync_hw = true;
            }
            Action::ToggleBlankExit => {
                self.cfg.blank_on_exit = !self.cfg.blank_on_exit;
                sync_hw = true;
            }
            Action::ToggleHotkeys => {
                self.cfg.hotkeys_enabled = !self.cfg.hotkeys_enabled;
                if let Some(ref tray) = self.tray {
                    tray.set_hotkeys_enabled(self.cfg.hotkeys_enabled);
                }
                logger::log_info(&format!("global hotkeys -> {}", self.cfg.hotkeys_enabled));
                sync_hw = true;
            }
            Action::ToggleAutostart => {
                let target = !self.autostart_on;
                if platform::set_autostart(target) {
                    self.autostart_on = platform::is_autostart_enabled();
                    logger::log_info(&format!("autostart -> {}", self.autostart_on));
                }
            }
            Action::ToggleTray => {
                self.cfg.hide_to_tray = !self.cfg.hide_to_tray;
                sync_hw = true;
            }
            Action::TogglePriority => {
                self.cfg.high_priority = !self.cfg.high_priority;
                platform::apply_priority(self.cfg.high_priority);
                sync_hw = true;
            }
            Action::SetTheme(theme) => {
                self.cfg.theme = theme;
            }
            Action::SetLanguage(lang) => {
                self.cfg.language = lang;
                platform::update_tray_labels(tray_labels_for(resolve_lang(lang)));
            }
            Action::ToggleDemo => {
                self.demo_mode = !self.demo_mode;
                self.collector = TelemetryCollector::new(self.demo_mode);
                if self.demo_mode {
                    let _ = self.collector.sample();
                }
                let mut s = self.collector.sample();
                s.apply_psu_rating(self.cfg.psu_rated_w);
                self.snap = s;
                if !self.demo_mode {
                    self.devices = list_devices();
                    let (c, _) = connect_backend(&self.cfg, &self.devices);
                    self.conn = c;
                }
                logger::log_info(&format!("demo mode -> {}", self.demo_mode));
                sync_hw = true;
            }
            Action::ToggleHex => {
                self.show_hex = !self.show_hex;
            }
            Action::CopyLog => {
                let tx_hex = self.last_tx_summary();
                let report = logger::format_diagnostic_report(
                    env!("CARGO_PKG_VERSION"),
                    &self.cfg,
                    &self.devices,
                    &self.snap,
                    &tx_hex,
                    30,
                );
                if platform::copy_to_clipboard(&report) {
                    self.copied_until = Some(Instant::now() + Duration::from_secs(2));
                    logger::log_info("copied diagnostic report to clipboard");
                } else {
                    logger::log_warn("failed to copy diagnostic report to clipboard");
                }
                self.refresh_log_tail();
            }
            Action::OpenLog => {
                let path = logger::log_path();
                if !path.exists() {
                    logger::log_info("log file opened");
                }
                if !platform::open_path_in_os(&path) {
                    if let Some(parent) = path.parent() {
                        let _ = platform::open_path_in_os(parent);
                    }
                }
            }
            Action::SaveConfig => match self.cfg.save(&self.cfg_path) {
                Ok(()) => {
                    self.saved_until = Some(Instant::now() + Duration::from_secs(2));
                    logger::log_info(&format!("saved config to {}", self.cfg_path.display()));
                    if self.active_tab == Tab::Diagnostics {
                        self.refresh_log_tail();
                    }
                }
                Err(e) => {
                    logger::log_error(&format!("failed to save config: {e}"));
                }
            },
            #[cfg(target_os = "windows")]
            Action::RunAsAdmin => {
                if platform::relaunch_elevated("") {
                    logger::log_info("relaunched elevated");
                    std::process::exit(0);
                }
            }
        }
        if sync_hw {
            self.notify_daemon_if_active();
            self.push_packet();
        }
        self.request_redraw();
    }

    fn render(&mut self) {
        if !self.window_visible {
            return;
        }
        let s_tbl = i18n::strings(resolve_lang(self.cfg.language));
        let cur_proto = self.current_protocol();
        let next_lbl = self.next_cycle_label();
        let compact = self.cfg.compact_mode;
        let logical_w = if compact { COMPACT_W } else { BASE_W };
        let logical_h = if compact { COMPACT_H } else { BASE_H };

        let (Some(win), Some(mut surface)) = (self.window.clone(), self.surface.take()) else {
            return;
        };
        let size = win.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            self.surface = Some(surface);
            return;
        };
        let _ = surface.resize(w, h);
        let Ok(mut buffer) = surface.buffer_mut() else {
            self.surface = Some(surface);
            return;
        };

        let uw = w.get() as usize;
        let uh = h.get() as usize;
        let scale = (uw as f32 / logical_w as f32)
            .min(uh as f32 / logical_h as f32)
            .max(0.5);
        let si = |v: i32| (v as f32 * scale).round() as i32;
        let sf = |v: f32| v * scale;

        let ox = ((uw as i32) - si(logical_w)) / 2;
        let oy = ((uh as i32) - si(logical_h)) / 2;
        let r = |x: i32, y: i32, rw: i32, rh: i32| Rect::new(ox + si(x), oy + si(y), si(rw), si(rh));

        let p = Palette::for_theme(self.cfg.theme, platform::system_prefers_dark());
        let mut fb = Canvas::new(&mut buffer, uw, uh);
        fb.clear(p.bg);
        self.hits.clear();

        if compact {
            self.render_compact(&mut fb, ox, oy, &p, s_tbl, cur_proto, next_lbl, r, si, sf);
        } else {
            self.render_full(&mut fb, ox, oy, &p, s_tbl, cur_proto, next_lbl, r, si, sf);
        }

        let _ = buffer.present();
        self.surface = Some(surface);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_compact(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        p: &Palette,
        s: &Strings,
        cur_proto: ProtocolFamily,
        next_lbl: &'static str,
        r: impl Fn(i32, i32, i32, i32) -> Rect,
        si: impl Fn(i32) -> i32,
        sf: impl Fn(f32) -> f32,
    ) {
        // Slim top bar
        fb.draw_rgba_scaled(r(16, 12, 28, 28), ICON_RGBA_64, 64, 64);
        self.text.draw(
            fb,
            (ox + si(50)) as f32,
            (oy + si(16)) as f32,
            s.app_title,
            sf(16.0),
            p.text,
        );
        let pin_active = self.cfg.always_on_top || self.cfg.compact_mode;
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(178, 12, 70, 28),
            if self.cfg.always_on_top {
                s.btn_pinned
            } else {
                s.btn_pin
            },
            pin_active,
            Action::TogglePin,
            p,
            &sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(254, 12, 70, 28),
            s.btn_expand,
            false,
            Action::ToggleCompact,
            p,
            &sf,
        );

        // Centered preview card
        fb.fill_rounded_rect(r(16, 50, 308, 360), sf(14.0), p.card, Some(p.card_border));
        self.draw_preview_panel(fb, ox, oy, 36, 58, p, s, cur_proto, next_lbl, &r, &si, &sf);

        // Bottom quick controls strip
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(16, 418, 60, 30),
            if self.cfg.screen_on { s.on } else { s.off },
            self.cfg.screen_on,
            Action::TogglePower,
            p,
            &sf,
        );
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                fb,
                r(82 + (i as i32) * 60, 418, 56, 30),
                m.label(),
                !self.cfg.auto_cycle && self.cfg.mode == *m,
                Action::SetMode(*m),
                p,
                &sf,
            );
        }
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(262, 418, 62, 30),
            s.mode_auto,
            self.cfg.auto_cycle,
            Action::ToggleAutoCycle,
            p,
            &sf,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_full(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        p: &Palette,
        s: &Strings,
        cur_proto: ProtocolFamily,
        next_lbl: &'static str,
        r: impl Fn(i32, i32, i32, i32) -> Rect,
        si: impl Fn(i32) -> i32,
        sf: impl Fn(f32) -> f32,
    ) {
        let dev_subtitle = if let Some(d) = self.current_device_info() {
            format!(
                "{}  •  {:04x}:{:04x}  •  {}",
                d.display_name(),
                d.vid,
                d.pid,
                d.protocol.as_str()
            )
        } else if self.demo_mode {
            format!("{}  •  {}", s.subtitle_universal, s.subtitle_demo)
        } else {
            format!("{}  •  {}", s.subtitle_universal, s.subtitle_no_device)
        };
        let dev_caption = if let Some(d) = self.current_device_info() {
            d.display_name().to_string()
        } else {
            s.preview_universal.to_string()
        };

        // Top header bar
        fb.draw_rgba_scaled(r(24, 16, 36, 36), ICON_RGBA_64, 64, 64);
        self.text.draw(
            fb,
            (ox + si(68)) as f32,
            (oy + si(14)) as f32,
            s.app_title,
            sf(21.0),
            p.text,
        );
        let sub_trunc = truncate_to_width(&mut self.text, &dev_subtitle, sf(348.0), sf(10.5));
        self.text.draw(
            fb,
            (ox + si(68)) as f32,
            (oy + si(38)) as f32,
            &sub_trunc,
            sf(10.5),
            p.text_dim,
        );

        // Compact & Pin toggles
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(428, 19, 80, 30),
            s.btn_compact,
            false,
            Action::ToggleCompact,
            p,
            &sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(514, 19, 76, 30),
            if self.cfg.always_on_top {
                s.btn_pinned
            } else {
                s.btn_pin
            },
            self.cfg.always_on_top,
            Action::TogglePin,
            p,
            &sf,
        );

        // Connection badge
        let (badge_txt, badge_dot) = match &self.conn {
            ConnectionMode::Daemon if !self.demo_mode => (s.badge_daemon_live.to_string(), p.green),
            ConnectionMode::Direct(d) if !self.demo_mode => {
                if self.devices.len() > 1 {
                    (
                        format!(
                            "{} {}/{} ({:04x})",
                            s.device_word,
                            self.selected_dev_idx + 1,
                            self.devices.len(),
                            d.info.pid
                        ),
                        p.green,
                    )
                } else {
                    (format!("USB {:04x}:{:04x}", d.info.vid, d.info.pid), p.green)
                }
            }
            _ if self.demo_mode => (s.badge_demo.to_string(), p.amber),
            ConnectionMode::None(_) => {
                if let Some(d) = self.devices.first() {
                    (format!("{} ({:04x})", s.badge_busy, d.pid), p.amber)
                } else {
                    (s.badge_rescan.to_string(), p.red)
                }
            }
            _ => (s.badge_demo.to_string(), p.amber),
        };
        let badge_rect = r(596, 19, 200, 30);
        let badge_hov = self.hovered == Some(Action::CycleDevice);
        fb.fill_rounded_rect(
            badge_rect,
            sf(15.0),
            if badge_hov { p.btn_hover } else { p.card },
            Some(p.card_border),
        );
        fb.fill_circle(
            (badge_rect.x + si(15)) as f32,
            (badge_rect.y + si(15)) as f32,
            sf(4.5),
            badge_dot,
        );
        let badge_disp = truncate_to_width(&mut self.text, &badge_txt, sf(160.0), sf(11.0));
        self.text.draw(
            fb,
            (badge_rect.x + si(27)) as f32,
            (badge_rect.y + si(9)) as f32,
            &badge_disp,
            sf(11.0),
            p.text,
        );
        self.hits.push(badge_rect, Action::CycleDevice);

        // Left persistent display preview card
        fb.fill_rounded_rect(r(24, 66, 308, 434), sf(14.0), p.card, Some(p.card_border));
        self.draw_preview_panel(fb, ox, oy, 44, 84, p, s, cur_proto, next_lbl, &r, &si, &sf);

        let cap_disp = truncate_to_width(&mut self.text, &dev_caption, sf(268.0), sf(11.5));
        self.text.draw(
            fb,
            (ox + si(46)) as f32,
            (oy + si(446)) as f32,
            &cap_disp,
            sf(11.5),
            p.text,
        );
        let src_label = if self.demo_mode {
            s.badge_demo
        } else {
            self.snap.source_note
        };
        let src_line = format!("{}: {}", s.preview_source, src_label);
        let src_disp = truncate_to_width(&mut self.text, &src_line, sf(268.0), sf(10.5));
        self.text.draw(
            fb,
            (ox + si(46)) as f32,
            (oy + si(468)) as f32,
            &src_disp,
            sf(10.5),
            p.text_muted,
        );

        // Right card: 3-Tab shell
        fb.fill_rounded_rect(r(350, 66, 446, 434), sf(14.0), p.card, Some(p.card_border));

        // Tab bar
        for (i, tab) in Tab::ALL.iter().enumerate() {
            let tx = 372 + (i as i32) * 136;
            let tr = r(tx, 76, 130, 32);
            let active = self.active_tab == *tab;
            let hov = self.hovered == Some(Action::SelectTab(*tab));
            if active {
                fb.fill_rounded_rect(tr, sf(7.0), p.btn_bg, None);
            } else if hov {
                fb.fill_rounded_rect(tr, sf(7.0), p.btn_hover, None);
            }
            let lbl = truncate_to_width(&mut self.text, tab.label(s), sf(114.0), sf(11.8));
            let lw = self.text.measure(&lbl, sf(11.8));
            self.text.draw(
                fb,
                tr.x as f32 + (tr.w as f32 - lw) * 0.5,
                tr.y as f32 + (tr.h as f32) * 0.25,
                &lbl,
                sf(11.8),
                if active { p.text } else { p.text_dim },
            );
            if active {
                fill_rect(fb, r(tx + 12, 108, 106, 3), p.accent);
            }
            self.hits.push(tr, Action::SelectTab(*tab));
        }
        fill_rect(fb, r(372, 111, 402, 1), p.card_border);

        // Active tab body
        match self.active_tab {
            Tab::Device => self.render_tab_device(fb, ox, oy, p, s, &r, &si, &sf),
            Tab::Settings => self.render_tab_settings(fb, ox, oy, p, s, &r, &si, &sf),
            Tab::Diagnostics => self.render_tab_diagnostics(fb, ox, oy, p, s, &r, &si, &sf),
        }

        // Pinned bottom bar inside right card
        fill_rect(fb, r(372, 434, 402, 1), p.card_border);
        let ver_line = format!(
            "v{}  •  {}/{}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let ver_disp = truncate_to_width(&mut self.text, &ver_line, sf(250.0), sf(10.5));
        self.text.draw(
            fb,
            (ox + si(372)) as f32,
            (oy + si(454)) as f32,
            &ver_disp,
            sf(10.5),
            p.text_muted,
        );

        let save_btn = r(644, 444, 130, 34);
        let save_lbl = if self.saved_until.is_some() {
            s.btn_saved
        } else {
            s.btn_save
        };
        let save_disp = truncate_to_width(&mut self.text, save_lbl, sf(114.0), sf(11.5));
        let save_hov = self.hovered == Some(Action::SaveConfig);
        fb.fill_rounded_rect(
            save_btn,
            sf(8.0),
            if self.saved_until.is_some() {
                p.green
            } else if save_hov {
                p.accent_bright
            } else {
                p.accent
            },
            None,
        );
        let sw = self.text.measure(&save_disp, sf(11.5));
        self.text.draw(
            fb,
            save_btn.x as f32 + (save_btn.w as f32 - sw) * 0.5,
            (save_btn.y + si(10)) as f32,
            &save_disp,
            sf(11.5),
            p.on_accent,
        );
        self.hits.push(save_btn, Action::SaveConfig);

        // Bottom footer bar
        let foot = r(24, 512, 772, 40);
        fb.fill_rounded_rect(foot, sf(10.0), p.card, Some(p.card_border));
        if self.show_hex {
            let tx = self.last_tx_summary();
            let line = truncate_to_width(&mut self.text, &tx, sf(744.0), sf(10.5));
            self.text.draw(
                fb,
                (foot.x + si(14)) as f32,
                (foot.y + si(12)) as f32,
                &line,
                sf(10.5),
                p.accent_bright,
            );
        } else if let Some(act) = self.hovered {
            let hint = truncate_to_width(&mut self.text, action_hint(act, s), sf(744.0), sf(10.8));
            self.text.draw(
                fb,
                (foot.x + si(14)) as f32,
                (foot.y + si(12)) as f32,
                &hint,
                sf(10.8),
                p.text,
            );
        } else if self.snap.needs_admin && !self.demo_mode {
            #[cfg(target_os = "windows")]
            let warn_max = sf(616.0);
            #[cfg(not(target_os = "windows"))]
            let warn_max = sf(744.0);
            let warn = truncate_to_width(&mut self.text, s.warn_admin, warn_max, sf(10.8));
            self.text.draw(
                fb,
                (foot.x + si(14)) as f32,
                (foot.y + si(12)) as f32,
                &warn,
                sf(10.8),
                p.amber,
            );
            #[cfg(target_os = "windows")]
            {
                let ab = r(656, 517, 126, 30);
                let ah = self.hovered == Some(Action::RunAsAdmin);
                fb.fill_rounded_rect(ab, sf(7.0), if ah { p.amber_hover } else { p.amber }, None);
                let al = truncate_to_width(&mut self.text, s.btn_run_admin, sf(112.0), sf(10.8));
                let aw = self.text.measure(&al, sf(10.8));
                self.text.draw(
                    fb,
                    ab.x as f32 + (ab.w as f32 - aw) * 0.5,
                    (ab.y + si(8)) as f32,
                    &al,
                    sf(10.8),
                    p.on_amber,
                );
                self.hits.push(ab, Action::RunAsAdmin);
            }
        } else {
            let status_line = match &self.conn {
                ConnectionMode::Daemon => {
                    format!(
                        "{}  |  {}: {}  |  {}: {}",
                        s.status_connected_ipc,
                        s.sys_start,
                        if self.autostart_on { s.on } else { s.off },
                        s.row_config_path,
                        self.cfg_path.display()
                    )
                }
                ConnectionMode::Direct(d) => {
                    format!(
                        "{} ({:04x}:{:04x}, sn={})  |  {}  |  {}: {:.0}%  |  {}: {}",
                        d.info.display_name(),
                        d.info.vid,
                        d.info.pid,
                        if d.info.serial.is_empty() {
                            "-"
                        } else {
                            &d.info.serial
                        },
                        d.info.protocol.as_str(),
                        s.preview_ram,
                        self.snap.ram_usage_pct,
                        s.sys_tray,
                        if self.cfg.hide_to_tray { s.on } else { s.off }
                    )
                }
                ConnectionMode::None(reason) => {
                    if self.demo_mode {
                        format!(
                            "{}  |  {}: {}",
                            s.status_demo_active,
                            s.row_config_path,
                            self.cfg_path.display()
                        )
                    } else {
                        format!("{}: {reason}", s.status_hid_note)
                    }
                }
            };
            let st_disp = truncate_to_width(&mut self.text, &status_line, sf(744.0), sf(10.5));
            self.text.draw(
                fb,
                (foot.x + si(14)) as f32,
                (foot.y + si(12)) as f32,
                &st_disp,
                sf(10.5),
                p.text_dim,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_preview_panel(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        px: i32,
        py: i32,
        p: &Palette,
        s: &Strings,
        cur_proto: ProtocolFamily,
        next_lbl: &'static str,
        r: &impl Fn(i32, i32, i32, i32) -> Rect,
        si: &impl Fn(i32) -> i32,
        sf: &impl Fn(f32) -> f32,
    ) {
        let panel = r(px, py, 268, 344);
        fb.fill_rounded_rect(panel, sf(12.0), p.panel_bg, Some(p.panel_border));

        let disp_mode = self.active_mode();
        let is_ch_family = matches!(cur_proto, ProtocolFamily::ChDigital06);
        let effective_preview_mode = if is_ch_family {
            disp_mode
        } else {
            DisplayMode::Cpu
        };
        let (temp_c, usage_pct, power_w, clock_mhz) = match effective_preview_mode {
            DisplayMode::Cpu => (
                self.snap.cpu_temp_c,
                self.snap.cpu_usage_pct,
                self.snap.cpu_power_w,
                self.snap.cpu_clock_mhz,
            ),
            DisplayMode::Gpu => (
                self.snap.gpu_temp_c,
                self.snap.gpu_usage_pct,
                self.snap.gpu_power_w,
                self.snap.gpu_clock_mhz,
            ),
            DisplayMode::Psu => (
                self.snap.psu_temp_c,
                self.snap.psu_usage_pct,
                if self.snap.psu_power_w > 0.0 {
                    self.snap.psu_power_w
                } else {
                    self.snap.cpu_power_w + self.snap.gpu_power_w
                },
                0.0,
            ),
        };
        let disp_temp = convert_temp(temp_c, self.cfg.unit).max(0.0).round() as u32;
        let on = self.effective_screen_on();
        let temp_color = if !on {
            p.seg_dim
        } else if temp_c >= self.cfg.crit_temp_c as f32 {
            p.red
        } else if temp_c >= self.cfg.warn_temp_c as f32 {
            p.amber
        } else {
            p.panel_text
        };
        let lit = if on { p.panel_text } else { p.seg_dim };
        let accent_lit = if on { p.accent_bright } else { p.seg_dim };

        // Top mode indicators
        if is_ch_family {
            for (i, m) in DisplayMode::ALL.iter().enumerate() {
                let mx = px + 26 + (i as i32) * 76;
                let active = on && disp_mode == *m;
                let mr = r(mx, py + 18, 62, 24);
                fb.fill_rounded_rect(
                    mr,
                    sf(5.0),
                    if active { p.accent } else { p.panel_slot },
                    Some(if active {
                        p.accent_bright
                    } else {
                        p.panel_slot_border
                    }),
                );
                let tw = self.text.measure(m.label(), sf(11.0));
                self.text.draw(
                    fb,
                    mr.x as f32 + (mr.w as f32 - tw) * 0.5,
                    (mr.y + si(6)) as f32,
                    m.label(),
                    sf(11.0),
                    if active { p.on_accent } else { p.panel_muted },
                );
            }
        } else {
            let fam_label = match cur_proto {
                ProtocolFamily::AkPro01 | ProtocolFamily::AkPro02 => "AK DIGITAL PRO",
                ProtocolFamily::AkPro03 | ProtocolFamily::AkPro04 => "AK620 DIGITAL PRO",
                ProtocolFamily::AkClassic => "DEEPCOOL CLASSIC",
                ProtocolFamily::LqSeries07 | ProtocolFamily::LqSeries08 => "LQ AIO DIGITAL",
                ProtocolFamily::ChDigital06 => "CH DIGITAL",
            };
            let mr = r(px + 24, py + 18, 220, 24);
            fb.fill_rounded_rect(mr, sf(5.0), p.accent, Some(p.accent_bright));
            let tw = self.text.measure(fam_label, sf(11.0));
            self.text.draw(
                fb,
                mr.x as f32 + (mr.w as f32 - tw) * 0.5,
                (mr.y + si(6)) as f32,
                fam_label,
                sf(11.0),
                p.on_accent,
            );
        }

        // Primary 7-segment temperature
        fb.draw_7seg_number(
            ox + si(px + 38),
            oy + si(py + 60),
            3,
            si(29),
            si(56),
            si(9),
            if on && (effective_preview_mode != DisplayMode::Psu || temp_c > 0.0) {
                Some(disp_temp)
            } else {
                None
            },
            temp_color,
            p.seg_dim,
        );
        self.text.draw(
            fb,
            (ox + si(px + 156)) as f32,
            (oy + si(py + 64)) as f32,
            self.cfg.unit.symbol(),
            sf(22.0),
            if on { p.accent_bright } else { p.seg_dim },
        );
        let temp_lbl = truncate_to_width(&mut self.text, s.preview_temp, sf(86.0), sf(10.5));
        self.text.draw(
            fb,
            (ox + si(px + 156)) as f32,
            (oy + si(py + 94)) as f32,
            &temp_lbl,
            sf(10.5),
            if on { p.panel_muted } else { p.seg_dim },
        );

        // Middle row: Power (W) and Usage (%)
        fb.fill_rounded_rect(
            r(px + 16, py + 136, 114, 60),
            sf(8.0),
            p.panel_slot,
            Some(p.panel_slot_border),
        );
        fb.draw_7seg_number(
            ox + si(px + 26),
            oy + si(py + 147),
            3,
            si(15),
            si(28),
            si(5),
            if on {
                Some(power_w.max(0.0).round() as u32)
            } else {
                None
            },
            lit,
            p.seg_dim,
        );
        self.text.draw(
            fb,
            (ox + si(px + 92)) as f32,
            (oy + si(py + 154)) as f32,
            "W",
            sf(15.0),
            accent_lit,
        );
        let pwr_lbl = truncate_to_width(&mut self.text, s.preview_power, sf(94.0), sf(9.5));
        self.text.draw(
            fb,
            (ox + si(px + 26)) as f32,
            (oy + si(py + 180)) as f32,
            &pwr_lbl,
            sf(9.5),
            p.panel_muted,
        );

        fb.fill_rounded_rect(
            r(px + 138, py + 136, 114, 60),
            sf(8.0),
            p.panel_slot,
            Some(p.panel_slot_border),
        );
        fb.draw_7seg_number(
            ox + si(px + 148),
            oy + si(py + 147),
            3,
            si(15),
            si(28),
            si(5),
            if on && (effective_preview_mode != DisplayMode::Psu || usage_pct > 0.0) {
                Some(usage_pct.clamp(0.0, 100.0).round() as u32)
            } else {
                None
            },
            lit,
            p.seg_dim,
        );
        self.text.draw(
            fb,
            (ox + si(px + 214)) as f32,
            (oy + si(py + 154)) as f32,
            "%",
            sf(15.0),
            accent_lit,
        );
        let usg_lbl = truncate_to_width(&mut self.text, s.preview_usage, sf(94.0), sf(9.5));
        self.text.draw(
            fb,
            (ox + si(px + 148)) as f32,
            (oy + si(py + 180)) as f32,
            &usg_lbl,
            sf(9.5),
            p.panel_muted,
        );

        // Rotating bottom slot: GHz <-> RPM
        fb.fill_rounded_rect(
            r(px + 16, py + 206, 236, 56),
            sf(8.0),
            p.panel_slot,
            Some(p.panel_slot_border),
        );
        let fan_rpm = if effective_preview_mode == DisplayMode::Psu {
            self.snap.psu_fan_rpm.min(u16::MAX as u32) as u16
        } else {
            self.snap.fan_rpm(&self.cfg.fan_sensor)
        };
        let show_fan = (self.alt_phase && fan_rpm > 0) || effective_preview_mode == DisplayMode::Psu;
        if show_fan {
            fb.draw_7seg_number(
                ox + si(px + 30),
                oy + si(py + 217),
                4,
                si(14),
                si(26),
                si(5),
                if on { Some(fan_rpm as u32) } else { None },
                lit,
                p.seg_dim,
            );
            self.text.draw(
                fb,
                (ox + si(px + 118)) as f32,
                (oy + si(py + 224)) as f32,
                "RPM",
                sf(13.0),
                accent_lit,
            );
            let fan_lbl = truncate_to_width(&mut self.text, s.preview_fan, sf(64.0), sf(10.0));
            self.text.draw(
                fb,
                (ox + si(px + 178)) as f32,
                (oy + si(py + 227)) as f32,
                &fan_lbl,
                sf(10.0),
                p.panel_muted,
            );
        } else {
            let ghz10 = (clock_mhz / 100.0).round().clamp(0.0, 99.0) as u32;
            fb.draw_7seg_number(
                ox + si(px + 30),
                oy + si(py + 217),
                2,
                si(14),
                si(26),
                si(12),
                if on { Some(ghz10) } else { None },
                lit,
                p.seg_dim,
            );
            fb.fill_circle(
                (ox + si(px + 50)) as f32,
                (oy + si(py + 241)) as f32,
                sf(2.2),
                lit,
            );
            self.text.draw(
                fb,
                (ox + si(px + 88)) as f32,
                (oy + si(py + 224)) as f32,
                "GHz",
                sf(13.0),
                accent_lit,
            );
            let clk_lbl = truncate_to_width(&mut self.text, s.preview_clock, sf(70.0), sf(10.0));
            self.text.draw(
                fb,
                (ox + si(px + 168)) as f32,
                (oy + si(py + 227)) as f32,
                &clk_lbl,
                sf(10.0),
                p.panel_muted,
            );
        }

        // RAM usage bar
        let ram_pct = self.snap.ram_usage_pct.clamp(0.0, 100.0);
        let ram_lbl = truncate_to_width(
            &mut self.text,
            &format!("{} {:.0}%", s.preview_ram, ram_pct),
            sf(68.0),
            sf(10.0),
        );
        self.text.draw(
            fb,
            (ox + si(px + 18)) as f32,
            (oy + si(py + 274)) as f32,
            &ram_lbl,
            sf(10.0),
            if on { p.panel_muted } else { p.seg_dim },
        );
        let bar_bg = r(px + 88, py + 276, 162, 10);
        fb.fill_rounded_rect(bar_bg, sf(5.0), p.panel_track, None);
        let fill_w = ((bar_bg.w as f32) * (ram_pct / 100.0)).round() as i32;
        if fill_w > 2 && on {
            fb.fill_rounded_rect(
                Rect::new(bar_bg.x, bar_bg.y, fill_w, bar_bg.h),
                sf(5.0),
                p.accent_bright,
                None,
            );
        }

        // Status pill
        let cycle_pill = r(px + 16, py + 300, 236, 26);
        fb.fill_rounded_rect(cycle_pill, sf(6.0), p.panel_slot, Some(p.panel_slot_border));
        let cycle_txt = if !on {
            s.preview_standby.to_string()
        } else if is_ch_family && self.cfg.auto_cycle {
            format!(
                "{}  •  {}: {} ({}s)",
                s.preview_auto_cycle,
                s.preview_next,
                next_lbl,
                self.cfg.rotate_interval.secs()
            )
        } else {
            format!("{}: {}", s.preview_locked, effective_preview_mode.label())
        };
        let cycle_disp = truncate_to_width(&mut self.text, &cycle_txt, sf(222.0), sf(10.2));
        let cw = self.text.measure(&cycle_disp, sf(10.2));
        self.text.draw(
            fb,
            cycle_pill.x as f32 + (cycle_pill.w as f32 - cw) * 0.5,
            (cycle_pill.y + si(7)) as f32,
            &cycle_disp,
            sf(10.2),
            if on && self.cfg.auto_cycle {
                p.accent_bright
            } else {
                p.panel_muted
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tab_device(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        p: &Palette,
        s: &Strings,
        r: &impl Fn(i32, i32, i32, i32) -> Rect,
        si: &impl Fn(i32) -> i32,
        sf: &impl Fn(f32) -> f32,
    ) {
        let lbl_max = sf(154.0);
        // Row 1: Display Power
        draw_row_label(&mut self.text, fb, ox + si(372), oy + si(130), s.row_power, lbl_max, sf(12.0), p);
        draw_toggle(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(660, 122, 114, 30),
            self.cfg.screen_on,
            if self.cfg.screen_on { s.on } else { s.off },
            Action::TogglePower,
            p,
            sf,
        );

        // Row 2: Telemetry Mode
        draw_row_label(&mut self.text, fb, ox + si(372), oy + si(172), s.row_mode, lbl_max, sf(12.0), p);
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                fb,
                r(532 + (i as i32) * 62, 164, 57, 30),
                m.label(),
                !self.cfg.auto_cycle && self.cfg.mode == *m,
                Action::SetMode(*m),
                p,
                sf,
            );
        }
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(718, 164, 56, 30),
            s.mode_auto,
            self.cfg.auto_cycle,
            Action::ToggleAutoCycle,
            p,
            sf,
        );

        // Row 3: AUTO Cycle Filter
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(214),
            s.row_cycle_filter,
            lbl_max,
            sf(12.0),
            p,
        );
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                fb,
                r(532 + (i as i32) * 82, 206, 78, 30),
                m.label(),
                self.cfg.is_cycle_enabled(*m),
                Action::ToggleCycleMode(*m),
                p,
                sf,
            );
        }

        // Row 4: Cycle Interval
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(256),
            s.row_interval,
            lbl_max,
            sf(12.0),
            p,
        );
        for (i, rot) in RotateInterval::ALL.iter().enumerate() {
            let lbl = match rot {
                RotateInterval::ThreeSec => "3 s",
                RotateInterval::FiveSec => "5 s",
                RotateInterval::SevenSec => "7 s",
            };
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                fb,
                r(532 + (i as i32) * 82, 248, 78, 30),
                lbl,
                self.cfg.rotate_interval == *rot,
                Action::SetRotate(*rot),
                p,
                sf,
            );
        }

        // Row 5: Temp Unit
        draw_row_label(&mut self.text, fb, ox + si(372), oy + si(298), s.row_unit, lbl_max, sf(12.0), p);
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(532, 290, 119, 30),
            s.unit_c,
            self.cfg.unit == TempUnit::Celsius,
            Action::SetUnit(TempUnit::Celsius),
            p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(655, 290, 119, 30),
            s.unit_f,
            self.cfg.unit == TempUnit::Fahrenheit,
            Action::SetUnit(TempUnit::Fahrenheit),
            p,
            sf,
        );

        // Row 6: PSU Rated
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(340),
            s.row_psu_rated,
            lbl_max,
            sf(12.0),
            p,
        );
        let psu_lbl = if self.cfg.psu_rated_w == 0 {
            s.psu_off.to_string()
        } else {
            format!("{} W ({:.0}%)", self.cfg.psu_rated_w, self.snap.psu_usage_pct)
        };
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(532, 332, 242, 30),
            &psu_lbl,
            self.cfg.psu_rated_w > 0,
            Action::CyclePsuWatts,
            p,
            sf,
        );

        // Row 7: Fan Header
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(382),
            s.row_fan_header,
            lbl_max,
            sf(12.0),
            p,
        );
        let cur_fan_rpm = self.snap.fan_rpm(&self.cfg.fan_sensor);
        let fan_lbl = if self.cfg.fan_sensor.is_empty() {
            format!("{} ({} RPM)", s.fan_auto, cur_fan_rpm)
        } else {
            format!("{} ({})", self.cfg.fan_sensor, cur_fan_rpm)
        };
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(532, 374, 242, 30),
            &fan_lbl,
            cur_fan_rpm > 0,
            Action::CycleFan,
            p,
            sf,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tab_settings(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        p: &Palette,
        s: &Strings,
        r: &impl Fn(i32, i32, i32, i32) -> Rect,
        si: &impl Fn(i32) -> i32,
        sf: &impl Fn(f32) -> f32,
    ) {
        let lbl_max = sf(154.0);
        // Row 1: Poll Rate
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(130),
            s.row_poll_rate,
            lbl_max,
            sf(12.0),
            p,
        );
        for (i, ms) in [500u64, 1000, 2000].iter().enumerate() {
            let lbl = match *ms {
                500 => "500 ms",
                1000 => "1 s",
                _ => "2 s",
            };
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                fb,
                r(532 + (i as i32) * 82, 122, 78, 30),
                lbl,
                self.cfg.poll_ms == *ms,
                Action::SetPollMs(*ms),
                p,
                sf,
            );
        }

        // Row 2: Alert Thresholds (Warn & Crit steppers)
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(172),
            s.row_alerts,
            lbl_max,
            sf(12.0),
            p,
        );
        draw_stepper(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            532,
            164,
            &format!("{} {}°", s.alert_warn, self.cfg.warn_temp_c),
            p.amber,
            Action::AdjustWarnTemp(-ALERT_STEP_C),
            Action::AdjustWarnTemp(ALERT_STEP_C),
            p,
            r,
            sf,
        );
        draw_stepper(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            655,
            164,
            &format!("{} {}°", s.alert_crit, self.cfg.crit_temp_c),
            p.red,
            Action::AdjustCritTemp(-ALERT_STEP_C),
            Action::AdjustCritTemp(ALERT_STEP_C),
            p,
            r,
            sf,
        );

        // Row 3: Auto-Blank
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(214),
            s.row_auto_blank,
            lbl_max,
            sf(12.0),
            p,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(532, 206, 78, 30),
            s.blank_sleep,
            self.cfg.blank_on_sleep,
            Action::ToggleBlankSleep,
            p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(614, 206, 78, 30),
            s.blank_lock,
            self.cfg.blank_on_lock,
            Action::ToggleBlankLock,
            p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(696, 206, 78, 30),
            s.blank_exit,
            self.cfg.blank_on_exit,
            Action::ToggleBlankExit,
            p,
            sf,
        );

        // Row 4: Global Hotkeys
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(256),
            s.row_hotkeys,
            lbl_max,
            sf(12.0),
            p,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(532, 248, 78, 30),
            if self.cfg.hotkeys_enabled { s.on } else { s.off },
            self.cfg.hotkeys_enabled,
            Action::ToggleHotkeys,
            p,
            sf,
        );
        let hk_disp = truncate_to_width(&mut self.text, s.hotkeys_hint_keys, sf(154.0), sf(11.0));
        self.text.draw(
            fb,
            (ox + si(618)) as f32,
            (oy + si(256)) as f32,
            &hk_disp,
            sf(11.0),
            p.text_dim,
        );

        // Row 5: System
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(298),
            s.row_system,
            lbl_max,
            sf(12.0),
            p,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(532, 290, 78, 30),
            s.sys_start,
            self.autostart_on,
            Action::ToggleAutostart,
            p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(614, 290, 78, 30),
            s.sys_tray,
            self.cfg.hide_to_tray,
            Action::ToggleTray,
            p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(696, 290, 78, 30),
            if self.cfg.high_priority {
                s.prio_fast
            } else {
                s.sys_prio
            },
            self.cfg.high_priority,
            Action::TogglePriority,
            p,
            sf,
        );

        // Row 6: Theme
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(340),
            s.row_theme,
            lbl_max,
            sf(12.0),
            p,
        );
        let themes = [
            (Theme::System, s.theme_auto),
            (Theme::Dark, s.theme_dark),
            (Theme::Light, s.theme_light),
        ];
        for (i, (th, lbl)) in themes.iter().enumerate() {
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                fb,
                r(532 + (i as i32) * 82, 332, 78, 30),
                lbl,
                self.cfg.theme == *th,
                Action::SetTheme(*th),
                p,
                sf,
            );
        }

        // Row 7: Language
        draw_row_label(
            &mut self.text,
            fb,
            ox + si(372),
            oy + si(382),
            s.row_language,
            lbl_max,
            sf(12.0),
            p,
        );
        let langs = [
            (Language::System, s.lang_auto),
            (Language::En, s.lang_en),
            (Language::Ru, s.lang_ru),
            (Language::Zh, s.lang_zh),
        ];
        for (i, (lang, lbl)) in langs.iter().enumerate() {
            let w = if i == 3 { 56 } else { 57 };
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                fb,
                r(532 + (i as i32) * 62, 374, w, 30),
                lbl,
                self.cfg.language == *lang,
                Action::SetLanguage(*lang),
                p,
                sf,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tab_diagnostics(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        p: &Palette,
        s: &Strings,
        r: &impl Fn(i32, i32, i32, i32) -> Rect,
        si: &impl Fn(i32) -> i32,
        sf: &impl Fn(f32) -> f32,
    ) {
        let backend_val = match &self.conn {
            ConnectionMode::Daemon => format!("deeprustd IPC  •  {}", self.snap.source_note),
            ConnectionMode::Direct(_) => format!("Direct HID  •  {}", self.snap.source_note),
            ConnectionMode::None(reason) if self.demo_mode => {
                format!("{}  •  {reason}", s.badge_demo)
            }
            ConnectionMode::None(reason) => reason.clone(),
        };
        let device_val = if let Some(d) = self.current_device_info() {
            format!(
                "{} ({:04x}:{:04x}, sn={}, {})",
                d.display_name(),
                d.vid,
                d.pid,
                if d.serial.is_empty() { "-" } else { &d.serial },
                d.protocol.as_str()
            )
        } else {
            s.subtitle_no_device.to_string()
        };
        let cfg_val = self.cfg_path.display().to_string();
        let log_val = logger::log_path().display().to_string();

        let rows: [(&str, String); 4] = [
            (s.row_backend, backend_val),
            (s.row_device, device_val),
            (s.row_config_path, cfg_val),
            (s.row_log_path, log_val),
        ];
        for (i, (k, v)) in rows.iter().enumerate() {
            let y = oy + si(126 + (i as i32) * 22);
            let k_disp = truncate_to_width(&mut self.text, k, sf(82.0), sf(10.8));
            self.text.draw(fb, (ox + si(372)) as f32, y as f32, &k_disp, sf(10.8), p.text_dim);
            let v_disp = truncate_to_width(&mut self.text, v, sf(314.0), sf(10.8));
            self.text.draw(fb, (ox + si(460)) as f32, y as f32, &v_disp, sf(10.8), p.text);
        }

        // Action row
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(372, 224, 96, 30),
            if self.demo_mode {
                s.mode_demo
            } else {
                s.mode_live
            },
            self.demo_mode,
            Action::ToggleDemo,
            p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(474, 224, 96, 30),
            s.btn_packet_hex,
            self.show_hex,
            Action::ToggleHex,
            p,
            sf,
        );
        // Copy Log button turns green for 2s on success
        let copy_rect = r(576, 224, 96, 30);
        let copy_done = self.copied_until.is_some();
        let copy_hov = self.hovered == Some(Action::CopyLog);
        fb.fill_rounded_rect(
            copy_rect,
            sf(7.0),
            if copy_done {
                p.green
            } else if copy_hov {
                p.btn_hover
            } else {
                p.btn_bg
            },
            Some(if copy_done { p.green } else { p.card_border }),
        );
        let copy_lbl = truncate_to_width(
            &mut self.text,
            if copy_done { s.btn_copied } else { s.btn_copy_log },
            sf(84.0),
            sf(10.5),
        );
        let cw = self.text.measure(&copy_lbl, sf(10.5));
        self.text.draw(
            fb,
            copy_rect.x as f32 + (copy_rect.w as f32 - cw) * 0.5,
            copy_rect.y as f32 + (copy_rect.h as f32) * 0.28,
            &copy_lbl,
            sf(10.5),
            if copy_done { p.on_accent } else { p.text },
        );
        self.hits.push(copy_rect, Action::CopyLog);

        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(678, 224, 96, 30),
            s.btn_open_log,
            false,
            Action::OpenLog,
            p,
            sf,
        );

        // Embedded monospace-style TX packet & recent log box
        fb.fill_rounded_rect(
            r(372, 266, 402, 158),
            sf(8.0),
            p.panel_bg,
            Some(p.panel_border),
        );
        let tx = self.last_tx_summary();
        let tx_line = truncate_to_width(&mut self.text, &tx, sf(382.0), sf(9.8));
        self.text.draw(
            fb,
            (ox + si(382)) as f32,
            (oy + si(276)) as f32,
            &tx_line,
            sf(9.8),
            p.accent_bright,
        );
        fill_rect(fb, r(382, 296, 382, 1), p.panel_border);

        if self.log_tail_cache.is_empty() {
            self.text.draw(
                fb,
                (ox + si(382)) as f32,
                (oy + si(306)) as f32,
                "(empty)",
                sf(9.8),
                p.panel_muted,
            );
        } else {
            for (i, line) in self.log_tail_cache.lines().take(7).enumerate() {
                let trunc = truncate_to_width(&mut self.text, line, sf(382.0), sf(9.5));
                self.text.draw(
                    fb,
                    (ox + si(382)) as f32,
                    (oy + si(304 + (i as i32) * 16)) as f32,
                    &trunc,
                    sf(9.5),
                    p.panel_muted,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_row_label(
    text: &mut TextRenderer,
    fb: &mut Canvas<'_>,
    x: i32,
    y: i32,
    label: &str,
    max_w: f32,
    size: f32,
    p: &Palette,
) {
    let disp = truncate_to_width(text, label, max_w, size);
    text.draw(fb, x as f32, y as f32, &disp, size, p.text);
}

#[allow(clippy::too_many_arguments)]
fn draw_stepper(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    hovered: Option<Action>,
    fb: &mut Canvas<'_>,
    x: i32,
    y: i32,
    value_label: &str,
    border_tint: u32,
    dec_action: Action,
    inc_action: Action,
    p: &Palette,
    r: &impl Fn(i32, i32, i32, i32) -> Rect,
    sf: &impl Fn(f32) -> f32,
) {
    draw_chip(text, hits, hovered, fb, r(x, y, 22, 30), "-", false, dec_action, p, sf);
    let mid = r(x + 24, y, 71, 30);
    fb.fill_rounded_rect(mid, sf(6.0), p.panel_bg, Some(border_tint));
    let disp = truncate_to_width(text, value_label, sf(65.0), sf(9.8));
    let lw = text.measure(&disp, sf(9.8));
    text.draw(
        fb,
        mid.x as f32 + (mid.w as f32 - lw) * 0.5,
        mid.y as f32 + (mid.h as f32) * 0.30,
        &disp,
        sf(9.8),
        p.panel_text,
    );
    draw_chip(
        text,
        hits,
        hovered,
        fb,
        r(x + 97, y, 22, 30),
        "+",
        false,
        inc_action,
        p,
        sf,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    hovered: Option<Action>,
    fb: &mut Canvas<'_>,
    rect: Rect,
    on: bool,
    label: &str,
    action: Action,
    p: &Palette,
    sf: &impl Fn(f32) -> f32,
) {
    let is_hovered = hovered == Some(action);
    let fill = if on {
        if is_hovered {
            p.accent_bright
        } else {
            p.accent
        }
    } else if is_hovered {
        p.btn_hover
    } else {
        p.btn_bg
    };
    fb.fill_rounded_rect(
        rect,
        sf(15.0),
        fill,
        Some(if on { p.accent_bright } else { p.card_border }),
    );
    let tx = if on {
        rect.x + rect.w - rect.h / 2
    } else {
        rect.x + rect.h / 2
    };
    fb.fill_circle(
        tx as f32,
        (rect.y + rect.h / 2) as f32,
        (rect.h as f32) * 0.34,
        p.on_accent,
    );
    let lx = if on {
        rect.x + (rect.h / 2) - 4
    } else {
        rect.x + rect.w - (rect.h / 2) - 28
    };
    let disp = truncate_to_width(text, label, (rect.w - rect.h).max(16) as f32, sf(10.5));
    text.draw(
        fb,
        lx as f32,
        (rect.y as f32) + (rect.h as f32) * 0.28,
        &disp,
        sf(10.5),
        if on { p.on_accent } else { p.text },
    );
    hits.push(rect, action);
}

#[allow(clippy::too_many_arguments)]
fn draw_chip(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    hovered: Option<Action>,
    fb: &mut Canvas<'_>,
    rect: Rect,
    label: &str,
    active: bool,
    action: Action,
    p: &Palette,
    sf: &impl Fn(f32) -> f32,
) {
    let is_hovered = hovered == Some(action);
    let fill = if active {
        if is_hovered {
            p.accent_bright
        } else {
            p.accent
        }
    } else if is_hovered {
        p.btn_hover
    } else {
        p.btn_bg
    };
    let border = if active { p.accent_bright } else { p.card_border };
    fb.fill_rounded_rect(rect, sf(7.0), fill, Some(border));
    let disp = truncate_to_width(text, label, (rect.w as f32 - sf(8.0)).max(6.0), sf(10.5));
    let lw = text.measure(&disp, sf(10.5));
    text.draw(
        fb,
        rect.x as f32 + (rect.w as f32 - lw) * 0.5,
        rect.y as f32 + (rect.h as f32) * 0.28,
        &disp,
        sf(10.5),
        if active { p.on_accent } else { p.text },
    );
    hits.push(rect, action);
}

fn connect_backend(cfg: &Config, devices: &[DeviceInfo]) -> (ConnectionMode, bool) {
    if ipc::send_command("GET").is_some() {
        return (ConnectionMode::Daemon, false);
    }
    match HidDeviceHandle::open_matching(&cfg.device_serial, None) {
        Ok(mut dev) => {
            if let Some(init_pkt) = build_init_report(dev.info.protocol) {
                let _ = dev.write_report(&init_pkt);
            }
            (ConnectionMode::Direct(dev), false)
        }
        Err(HidError::NotFound) => {
            if devices.is_empty() {
                (ConnectionMode::None("no device found".to_string()), true)
            } else {
                (
                    ConnectionMode::None("device busy or unreadable".to_string()),
                    true,
                )
            }
        }
        Err(e) => (ConnectionMode::None(e.to_string()), true),
    }
}

impl ApplicationHandler<TrayEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let icon = Icon::from_rgba(ICON_RGBA_64.to_vec(), 64, 64).ok();
        let (init_w, init_h, min_w, min_h) = if self.cfg.compact_mode {
            (COMPACT_W as f64, COMPACT_H as f64, COMPACT_MIN_W, COMPACT_MIN_H)
        } else {
            (BASE_W as f64, BASE_H as f64, FULL_MIN_W, FULL_MIN_H)
        };
        let attrs = Window::default_attributes()
            .with_title("DeepRust — Digital Display Controller")
            .with_window_icon(icon)
            .with_visible(!self.start_minimized || self.tray.is_none())
            .with_inner_size(LogicalSize::new(init_w, init_h))
            .with_min_inner_size(LogicalSize::new(min_w, min_h));
        let window = Rc::new(event_loop.create_window(attrs).expect("create window"));
        let context = Context::new(window.clone()).expect("softbuffer context");
        let surface = Surface::new(&context, window.clone()).expect("softbuffer surface");
        self.window = Some(window.clone());
        self.context = Some(context);
        self.surface = Some(surface);
        self.apply_window_level();
        if self.window_visible {
            window.request_redraw();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: TrayEvent) {
        self.handle_tray_event(event, event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                if self.cfg.hide_to_tray && self.tray.is_some() {
                    self.hide_window();
                } else {
                    self.quit_cleanly(event_loop);
                }
            }
            WindowEvent::Resized(_) | WindowEvent::RedrawRequested => self.render(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x, position.y);
                let next_hover = self.hits.find(position.x as i32, position.y as i32);
                if next_hover != self.hovered {
                    self.hovered = next_hover;
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(action) = self.hits.find(self.cursor.0 as i32, self.cursor.1 as i32) {
                    self.handle_action(action);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_tick {
            self.tick();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_tick));
    }
}

fn main() {
    let cli = parse_cli_args(std::env::args().skip(1));
    let cfg_path = Config::default_path();
    let mut cfg = Config::load_or_default(&cfg_path);
    // Session overrides only — never auto-saved unless the user clicks Save.
    if let Some(theme) = cli.theme {
        cfg.theme = theme;
    }
    if let Some(lang) = cli.lang {
        cfg.language = lang;
    }
    if cli.compact {
        cfg.compact_mode = true;
    }
    let initial_tab = cli.tab.unwrap_or(Tab::Device);

    logger::log_info(&format!(
        "deeprust-gui v{} starting (demo={}, compact={}, theme={}, lang={}, hotkeys={})",
        env!("CARGO_PKG_VERSION"),
        cli.force_demo,
        cfg.compact_mode,
        cfg.theme.as_str(),
        cfg.language.as_str(),
        cfg.hotkeys_enabled
    ));

    let event_loop = EventLoop::<TrayEvent>::with_user_event()
        .build()
        .expect("event loop");
    let tray = TrayHandle::start(event_loop.create_proxy(), cfg.hotkeys_enabled);
    let mut app = App::new(
        cfg,
        cfg_path,
        cli.force_demo,
        cli.start_minimized,
        initial_tab,
        tray,
    );
    let _ = event_loop.run_app(&mut app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_all_flags_and_equals_form() {
        let cli = parse_cli_args(
            [
                "--demo",
                "--tray",
                "--theme",
                "light",
                "--lang=ru",
                "--tab",
                "diag",
                "--compact",
            ]
            .into_iter()
            .map(String::from),
        );
        assert!(cli.force_demo);
        assert!(cli.start_minimized);
        assert_eq!(cli.theme, Some(Theme::Light));
        assert_eq!(cli.lang, Some(Language::Ru));
        assert_eq!(cli.tab, Some(Tab::Diagnostics));
        assert!(cli.compact);
    }

    #[test]
    fn effective_screen_on_respects_sleep_and_lock_flags() {
        assert!(is_effective_screen_on(true, true, false, false, true));
        assert!(!is_effective_screen_on(true, true, false, true, false));
        assert!(is_effective_screen_on(true, false, false, true, true));
        assert!(!is_effective_screen_on(true, true, true, false, true));
        assert!(!is_effective_screen_on(false, false, false, false, false));
    }

    #[test]
    fn alert_adjustments_keep_bounds_and_order() {
        let mut cfg = Config {
            warn_temp_c: 86,
            crit_temp_c: 88,
            ..Config::default()
        };
        adjust_warn_temp(&mut cfg, 4);
        assert_eq!(cfg.warn_temp_c, 90);
        assert_eq!(cfg.crit_temp_c, 90);

        adjust_crit_temp(&mut cfg, -10);
        assert_eq!(cfg.crit_temp_c, 90);

        adjust_warn_temp(&mut cfg, -100);
        assert_eq!(cfg.warn_temp_c, 40);
        adjust_crit_temp(&mut cfg, -100);
        assert_eq!(cfg.crit_temp_c, 45);
    }

    #[test]
    fn cycle_filter_keeps_at_least_one_enabled() {
        let mut cfg = Config {
            cycle_cpu: true,
            cycle_gpu: false,
            cycle_psu: false,
            ..Config::default()
        };
        assert!(!toggle_cycle_filter(&mut cfg, DisplayMode::Cpu));
        assert!(cfg.cycle_cpu);

        assert!(toggle_cycle_filter(&mut cfg, DisplayMode::Gpu));
        assert!(cfg.cycle_gpu);
        assert!(toggle_cycle_filter(&mut cfg, DisplayMode::Cpu));
        assert!(!cfg.cycle_cpu);
    }

    #[test]
    fn truncate_to_width_handles_fit_and_overflow() {
        let mut tr = TextRenderer::load_system_font();
        assert_eq!(truncate_to_width(&mut tr, "CPU", 100.0, 11.0), "CPU");
        let long = "this_is_a_very_long_file_path_that_must_be_ellipsized_safely";
        let out = truncate_to_width(&mut tr, long, 80.0, 11.0);
        assert!(out.ends_with("..."));
        assert!(tr.measure(&out, 11.0) <= 80.5);
    }
}
