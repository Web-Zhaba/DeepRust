//! `deeprust-gui` — Ultra-lightweight universal GUI for DeepCool Digital displays.
//!
//! Built with `winit` + `softbuffer` + `fontdue` (NO WebView, NO Electron, NO OpenGL/Vulkan).
//! Implements the full 6-screen suite (Dashboard, Computer Config, Devices, Device Detail,
//! Smart Fan Control, Settings & Diagnostics) with EN/RU/ZH localization, Auto/Dark/Light
//! Rust Orange matte themes, global hotkeys, OS sleep/lock auto-blanking, compact/pin
//! mini-widget mode, rolling file logging, and native Windows system tray.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod i18n;
mod platform;
mod render;
mod views;

use deeprust_core::config::{Config, DisplayMode, Language, RotateInterval, TempUnit, Theme};
use deeprust_core::fan_control::{
    FanControlConfig, FanChannelState, FanController, FanPreset,
};
use deeprust_core::hid::{list_devices, HidDeviceHandle, HidError};
use deeprust_core::ipc;
use deeprust_core::logger;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_init_report, build_update_report_with_alert,
    convert_temp, format_hex,
};
use deeprust_core::sysinfo::SystemSpecs;
use deeprust_core::telemetry::{TelemetryCollector, TelemetrySnapshot};
use deeprust_core::{DeviceInfo, ProtocolFamily};
use i18n::{ResolvedLang, Strings};
use platform::{TrayEvent, TrayHandle, TrayLabels};
use render::{Canvas, Rect, TextRenderer, VectorIcon};
use softbuffer::{Context, Surface};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use views::{
    clamp_curve_point_ordered, hit_test_curve_point, hit_test_smooth_slider,
    render_dashboard, render_device_detail, render_devices, render_fans, render_settings,
    render_specs, screen_to_curve_point, screen_x_to_step, ScrollBounds, ViewContext, BASE_H,
    BASE_W, COMPACT_H, COMPACT_MIN_H, COMPACT_MIN_W, COMPACT_W, FAN_STRIP_VP_RECT, FOOTER_H,
    FULL_MIN_H, FULL_MIN_W, GITHUB_URL, HEADER_H, RAIL_W, STORAGE_CARD_RECT,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Icon, Window, WindowId, WindowLevel};

// Embedded 64x64 RGBA icon (warm charcoal + Rust Orange DeepRust emblem, 16 KB raw).
const ICON_RGBA_64: &[u8] = include_bytes!("../../../assets/deeprust_64.rgba");

const MAX_FAN_NAME_CHARS: usize = 24;

// Industrial matte DeepRust palettes (see docs/DESIGN.md).
// No pure #000000 or #ffffff, no gradients, no neon glows — warm-tinted neutrals (~42° OKLCH hue).
#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub bg: u32,
    pub card: u32,
    pub card_border: u32,
    pub panel_bg: u32,
    pub panel_border: u32,
    pub panel_slot: u32,
    pub panel_slot_border: u32,
    pub panel_track: u32,
    pub panel_text: u32,
    pub panel_muted: u32,
    pub btn_bg: u32,
    pub btn_hover: u32,
    pub accent: u32,
    pub accent_bright: u32,
    pub accent_tint: u32,
    pub on_accent: u32,
    pub text: u32,
    pub text_dim: u32,
    pub text_muted: u32,
    pub seg_dim: u32,
    pub hatch: u32,
    pub amber: u32,
    pub amber_tint: u32,
    #[cfg(target_os = "windows")]
    pub amber_hover: u32,
    #[cfg(target_os = "windows")]
    pub on_amber: u32,
    pub red: u32,
    pub green: u32,
    pub scrim: u32,
    pub is_dark: bool,
}

impl Palette {
    pub const DARK: Self = Self {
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
        accent_tint: 0x2b1b15,
        on_accent: 0xfbf7f4,
        text: 0xf2eeea,
        text_dim: 0xa39891,
        text_muted: 0x6b625d,
        seg_dim: 0x241d19,
        hatch: 0xa43f18,
        amber: 0xe08e26,
        amber_tint: 0x281e12,
        #[cfg(target_os = "windows")]
        amber_hover: 0xf0a23c,
        #[cfg(target_os = "windows")]
        on_amber: 0x17120e,
        red: 0xd9483b,
        green: 0x2e9e6e,
        scrim: 0x110e0c,
        is_dark: true,
    };

    // Light theme uses a matte light LCD-style preview bezel (#e6dfd9) per docs/DESIGN.md.
    pub const LIGHT: Self = Self {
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
        accent_bright: 0xef6c34,
        accent_tint: 0xf2e3db,
        on_accent: 0xfbf7f4,
        text: 0x1b1614,
        text_dim: 0x5a5049,
        text_muted: 0x877b73,
        seg_dim: 0xd8cfc7,
        hatch: 0x9b3610,
        amber: 0xb86a0c,
        amber_tint: 0xf5e8d6,
        #[cfg(target_os = "windows")]
        amber_hover: 0xcf7c14,
        #[cfg(target_os = "windows")]
        on_amber: 0xfbf7f4,
        red: 0xc23429,
        green: 0x1c7d54,
        scrim: 0xf4f0ec,
        is_dark: false,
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
pub(crate) enum Page {
    Dashboard,
    Specs,
    Devices,
    DeviceDetail,
    Fans,
    Settings,
}

impl Page {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dashboard" | "dash" | "home" | "monitor" => Some(Self::Dashboard),
            "specs" | "spec" | "config" | "system" => Some(Self::Specs),
            "devices" | "device" | "list" => Some(Self::Devices),
            "device-detail" | "device_detail" | "detail" | "display" => Some(Self::DeviceDetail),
            "fans" | "fan" | "cooling" => Some(Self::Fans),
            "settings" | "setting" | "diag" | "diagnostics" | "logs" => Some(Self::Settings),
            _ => None,
        }
    }

    fn parse_tab_alias(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "device" | "display" => Some(Self::DeviceDetail),
            "settings" | "setting" | "diag" | "diagnostics" | "logs" => Some(Self::Settings),
            _ => Self::parse(s),
        }
    }

    fn rail_group(self) -> Self {
        match self {
            Self::DeviceDetail => Self::Devices,
            other => other,
        }
    }

    fn tooltip(self, s: &Strings) -> &'static str {
        match self {
            Self::Dashboard => s.nav_dashboard,
            Self::Specs => s.nav_specs,
            Self::Devices | Self::DeviceDetail => s.nav_devices,
            Self::Fans => s.nav_fans,
            Self::Settings => s.nav_settings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    // Navigation & shell
    SelectPage(Page),
    OpenDeviceDetail(usize),
    CycleDevice,
    RescanDevices,
    CycleTheme,
    ToggleCompact,
    TogglePin,
    // Dashboard
    CycleDashboardGpu,
    // Device detail
    TogglePower,
    SetMode(DisplayMode),
    ToggleAutoCycle,
    ToggleCycleMode(DisplayMode),
    SetRotate(RotateInterval),
    SetUnit(TempUnit),
    CycleFan,
    CyclePsuWatts,
    // Smart Fan Control
    ToggleMotherboardControl,
    FlashMbUnlockHint,
    SelectFanChannel(usize),
    StartRenameFan(usize),
    SyncFanToAll(usize),
    SetFanPreset(FanPreset),
    // Settings & Diagnostics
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
    OpenGithub,
    #[cfg(target_os = "windows")]
    RunAsAdmin,
}

fn action_hint(action: Action, s: &Strings) -> &'static str {
    match action {
        Action::SelectPage(p) => p.tooltip(s),
        Action::OpenDeviceDetail(_) => s.devices_title,
        Action::CycleDevice => s.hint_device,
        Action::RescanDevices => s.devices_rescan,
        Action::CycleTheme | Action::SetTheme(_) => s.hint_theme,
        Action::ToggleCompact => s.hint_compact,
        Action::TogglePin => s.hint_pin,
        Action::CycleDashboardGpu => s.dash_gpu_vram,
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
        Action::ToggleMotherboardControl => s.fans_subtitle,
        Action::FlashMbUnlockHint => s.fans_mb_unlock_hint,
        Action::SelectFanChannel(_) => s.fans_title,
        Action::StartRenameFan(_) => s.fans_rename_hint,
        Action::SyncFanToAll(_) => s.fans_sync,
        Action::SetFanPreset(_) => s.fans_mode_title,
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
        Action::SetLanguage(_) => s.hint_language,
        Action::ToggleDemo => s.hint_demo,
        Action::ToggleHex => s.hint_hex,
        Action::CopyLog => s.hint_copy_log,
        Action::OpenLog => s.hint_open_log,
        Action::OpenGithub => s.set_github,
        #[cfg(target_os = "windows")]
        Action::RunAsAdmin => s.hint_run_admin,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragState {
    CurvePoint(usize),
    SliderRampUp,
    SliderRampDown,
}

#[derive(Default)]
pub(crate) struct HitMap {
    items: Vec<(Rect, Action)>,
}

impl HitMap {
    fn clear(&mut self) {
        self.items.clear();
    }
    pub(crate) fn push(&mut self, rect: Rect, action: Action) {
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

pub(crate) enum ConnectionMode {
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
    page: Option<Page>,
    compact: bool,
    fans_unlocked: bool,
}

fn parse_cli_args<I: IntoIterator<Item = String>>(args: I) -> CliArgs {
    let mut cli = CliArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if let Some((flag, val)) = arg.split_once('=') {
            match flag {
                "--theme" => cli.theme = Theme::parse(val),
                "--lang" => cli.lang = Language::parse(val),
                "--page" => cli.page = Page::parse(val),
                "--tab" => cli.page = Page::parse_tab_alias(val),
                _ => {}
            }
            continue;
        }
        match arg.as_str() {
            "--demo" => cli.force_demo = true,
            "--minimized" | "--tray" => cli.start_minimized = true,
            "--compact" => cli.compact = true,
            "--fans-unlocked" => cli.fans_unlocked = true,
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
            "--page" => {
                if let Some(v) = iter.next() {
                    cli.page = Page::parse(&v);
                }
            }
            "--tab" => {
                if let Some(v) = iter.next() {
                    cli.page = Page::parse_tab_alias(&v);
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

pub(crate) fn truncate_to_width(text: &mut TextRenderer, s: &str, max_w: f32, size_px: f32) -> String {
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

pub(crate) fn fill_rect(fb: &mut Canvas<'_>, rect: Rect, color: u32) {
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
    fan_cfg: FanControlConfig,
    fan_cfg_path: PathBuf,
    fans_session_unlock_override: bool,
    fan_controller: FanController,
    fan_states: Vec<FanChannelState>,
    active_page: Page,
    autostart_on: bool,
    collector: TelemetryCollector,
    snap: TelemetrySnapshot,
    specs: SystemSpecs,
    devices: Vec<DeviceInfo>,
    selected_dev_idx: usize,
    selected_gpu_idx: usize,
    selected_fan_idx: usize,
    editing_fan: Option<usize>,
    edit_fan_buf: String,
    drag_state: Option<DragState>,
    flash_mb_hint_until: Option<Instant>,
    conn: ConnectionMode,
    demo_mode: bool,
    show_hex: bool,
    suppressed_by_sleep: bool,
    suppressed_by_lock: bool,
    cycle_mode: DisplayMode,
    alt_phase: bool,
    last_rotate: Instant,
    last_reconnect: Instant,
    last_fan_tick: Instant,
    next_tick: Instant,
    last_packet: [u8; 64],
    last_active_len: usize,
    saved_until: Option<Instant>,
    copied_until: Option<Instant>,
    log_tail_cache: String,
    storage_scroll: f32,
    specs_scroll: f32,
    settings_scroll: f32,
    fan_strip_scroll: f32,
    scroll_bounds: ScrollBounds,
    last_xform: (i32, i32, f32),
    cursor: (f64, f64),
    hovered: Option<Action>,
    hits: HitMap,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    fn new(
        cfg: Config,
        cfg_path: PathBuf,
        force_demo: bool,
        start_minimized: bool,
        initial_page: Page,
        fans_unlocked_override: bool,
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
            ConnectionMode::Daemon => logger::log_info("gui connected to deeprustd via IPC"),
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

        let fan_cfg_path = FanControlConfig::default_path();
        let mut fan_cfg = FanControlConfig::load_or_default(&fan_cfg_path);
        if fans_unlocked_override {
            fan_cfg.motherboard_control = false;
        }
        let mut fan_controller = FanController::new(demo_mode);

        let mut collector = TelemetryCollector::new(demo_mode);
        let mut snap = collector.sample();
        snap.apply_psu_rating(cfg.psu_rated_w);
        let specs = SystemSpecs::collect(demo_mode);
        let fan_states = fan_controller.update(&fan_cfg, snap.cpu_temp_c, &snap.fans, 0.25);

        let initial_mode = cfg.mode;
        let now = Instant::now();
        let log_tail_cache = if initial_page == Page::Settings {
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
            fan_cfg,
            fan_cfg_path,
            fans_session_unlock_override: fans_unlocked_override,
            fan_controller,
            fan_states,
            active_page: initial_page,
            autostart_on,
            collector,
            snap,
            specs,
            devices,
            selected_dev_idx,
            selected_gpu_idx: 0,
            selected_fan_idx: 0,
            editing_fan: None,
            edit_fan_buf: String::new(),
            drag_state: None,
            flash_mb_hint_until: None,
            conn,
            demo_mode,
            show_hex: false,
            suppressed_by_sleep: false,
            suppressed_by_lock: false,
            cycle_mode: initial_mode,
            alt_phase: false,
            last_rotate: now,
            last_reconnect: now,
            last_fan_tick: now,
            next_tick: now + Duration::from_millis(250),
            last_packet: [0u8; 64],
            last_active_len: 42,
            saved_until: None,
            copied_until: None,
            log_tail_cache,
            storage_scroll: 0.0,
            specs_scroll: 0.0,
            settings_scroll: 0.0,
            fan_strip_scroll: 0.0,
            scroll_bounds: ScrollBounds::default(),
            last_xform: (0, 0, 1.0),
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

    fn auto_save_config(&mut self) {
        match self.cfg.save(&self.cfg_path) {
            Ok(()) => {
                self.saved_until = Some(Instant::now() + Duration::from_secs(2));
            }
            Err(e) => logger::log_error(&format!("failed to auto-save config: {e}")),
        }
    }

    fn save_fan_config(&mut self) {
        // When launched with `--fans-unlocked` (session inspection override), do not silently
        // persist `motherboard_control = false` onto disk unless the user explicitly toggled it.
        let to_save = if self.fans_session_unlock_override {
            let mut copy = self.fan_cfg.clone();
            copy.motherboard_control = true;
            copy
        } else {
            self.fan_cfg.clone()
        };
        match to_save.save(&self.fan_cfg_path) {
            Ok(()) => {
                self.saved_until = Some(Instant::now() + Duration::from_secs(2));
            }
            Err(e) => logger::log_error(&format!("failed to save fans.toml: {e}")),
        }
    }

    fn commit_fan_rename(&mut self) {
        let Some(idx) = self.editing_fan.take() else {
            return;
        };
        let trimmed = self.edit_fan_buf.trim().to_string();
        self.edit_fan_buf.clear();
        if !trimmed.is_empty() {
            if let Some(ch) = self.fan_cfg.channels.get_mut(idx) {
                ch.name = trimmed;
                self.save_fan_config();
            }
        }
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
        if self.selected_gpu_idx >= self.snap.gpus.len() {
            self.selected_gpu_idx = 0;
        }

        // Update fan controller safely on every tick.
        let dt_secs = now
            .saturating_duration_since(self.last_fan_tick)
            .as_secs_f32()
            .clamp(0.05, 5.0);
        self.last_fan_tick = now;
        self.fan_states =
            self.fan_controller
                .update(&self.fan_cfg, self.snap.cpu_temp_c, &self.snap.fans, dt_secs);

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
        if let Some(until) = self.flash_mb_hint_until {
            if now >= until {
                self.flash_mb_hint_until = None;
            }
        }
        if self.active_page == Page::Settings && self.window_visible {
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
        // Critical safety invariant: always restore motherboard/BIOS fan control before exit!
        self.fan_controller.restore_motherboard_control();
        if self.cfg.blank_on_exit && !self.demo_mode {
            if let ConnectionMode::Direct(ref mut dev) = self.conn {
                let _ = dev.write_report(&build_close_report(dev.info.protocol));
            }
        }
        let _ = self.tray.take();
        event_loop.exit();
    }

    fn rescan_devices(&mut self) {
        self.devices = list_devices();
        if self.devices.is_empty() {
            self.cfg.device_serial.clear();
            self.selected_dev_idx = 0;
            if !self.demo_mode {
                self.conn = ConnectionMode::None("no device found".to_string());
            }
            logger::log_warn("rescan: no USB HID devices found");
        } else {
            self.selected_dev_idx = self.selected_dev_idx.min(self.devices.len() - 1);
            if !self.demo_mode {
                let (c, _) = connect_backend(&self.cfg, &self.devices);
                self.conn = c;
            }
        }
    }

    fn handle_action(&mut self, action: Action) {
        if self.editing_fan.is_some() && !matches!(action, Action::StartRenameFan(_)) {
            self.commit_fan_rename();
        }
        let mut sync_hw = false;
        let mut save_cfg = false;

        match action {
            Action::SelectPage(page) => {
                self.active_page = page;
                self.hovered = None;
                if page == Page::Settings {
                    self.refresh_log_tail();
                }
            }
            Action::OpenDeviceDetail(idx) => {
                if !self.devices.is_empty() && idx < self.devices.len() {
                    self.selected_dev_idx = idx;
                    self.cfg.device_serial = self.devices[idx].serial.clone();
                    if !self.demo_mode {
                        let (c, _) = connect_backend(&self.cfg, &self.devices);
                        self.conn = c;
                    }
                    save_cfg = true;
                    sync_hw = true;
                }
                self.active_page = Page::DeviceDetail;
                self.hovered = None;
            }
            Action::RescanDevices => {
                self.rescan_devices();
                sync_hw = true;
            }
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
                        self.conn = c;
                    }
                }
                sync_hw = true;
            }
            Action::CycleTheme => {
                self.cfg.theme = self.cfg.theme.toggled();
                save_cfg = true;
            }
            Action::ToggleCompact => {
                self.cfg.compact_mode = !self.cfg.compact_mode;
                self.hovered = None;
                self.apply_window_mode();
                save_cfg = true;
            }
            Action::TogglePin => {
                self.cfg.always_on_top = !self.cfg.always_on_top;
                self.apply_window_level();
                save_cfg = true;
            }
            Action::CycleDashboardGpu => {
                if self.snap.gpus.len() > 1 {
                    self.selected_gpu_idx = (self.selected_gpu_idx + 1) % self.snap.gpus.len();
                }
            }
            Action::TogglePower => {
                self.cfg.screen_on = !self.cfg.screen_on;
                logger::log_info(&format!("display power -> {}", self.cfg.screen_on));
                save_cfg = true;
                sync_hw = true;
            }
            Action::SetMode(m) => {
                self.cfg.mode = m;
                self.cfg.auto_cycle = false;
                self.cycle_mode = m;
                self.alt_phase = false;
                self.last_rotate = Instant::now();
                logger::log_info(&format!("display mode -> {} (locked)", m.as_str()));
                save_cfg = true;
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
                save_cfg = true;
                sync_hw = true;
            }
            Action::ToggleCycleMode(m) => {
                if toggle_cycle_filter(&mut self.cfg, m) {
                    if self.cfg.auto_cycle && !self.cfg.is_cycle_enabled(self.cycle_mode) {
                        self.cycle_mode = self.cfg.next_cycle_mode(self.cycle_mode);
                        self.alt_phase = false;
                    }
                    save_cfg = true;
                    sync_hw = true;
                }
            }
            Action::SetRotate(r) => {
                self.cfg.rotate_interval = r;
                self.last_rotate = Instant::now();
                save_cfg = true;
                sync_hw = true;
            }
            Action::SetUnit(u) => {
                self.cfg.unit = u;
                save_cfg = true;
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
                save_cfg = true;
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
                save_cfg = true;
                sync_hw = true;
            }
            Action::ToggleMotherboardControl => {
                self.fans_session_unlock_override = false;
                self.fan_cfg.motherboard_control = !self.fan_cfg.motherboard_control;
                if self.fan_cfg.motherboard_control {
                    self.fan_controller.restore_motherboard_control();
                    logger::log_info("fan control: restored motherboard/BIOS control");
                } else {
                    logger::log_info("fan control: switched to manual curve control");
                }
                self.fan_states = self.fan_controller.update(
                    &self.fan_cfg,
                    self.snap.cpu_temp_c,
                    &self.snap.fans,
                    0.25,
                );
                self.save_fan_config();
            }
            Action::FlashMbUnlockHint => {
                self.flash_mb_hint_until = Some(Instant::now() + Duration::from_millis(1200));
            }
            Action::SelectFanChannel(idx) => {
                if idx < self.fan_cfg.channels.len() {
                    self.selected_fan_idx = idx;
                }
            }
            Action::StartRenameFan(idx) => {
                if let Some(ch) = self.fan_cfg.channels.get(idx) {
                    self.selected_fan_idx = idx;
                    self.editing_fan = Some(idx);
                    self.edit_fan_buf = ch.name.clone();
                }
            }
            Action::SyncFanToAll(idx) => {
                if let Some(ch) = self.fan_cfg.channels.get(idx) {
                    let src_index = ch.index;
                    self.fan_cfg.sync_channel_to_all(src_index);
                    self.fan_states = self.fan_controller.update(
                        &self.fan_cfg,
                        self.snap.cpu_temp_c,
                        &self.snap.fans,
                        0.1,
                    );
                    self.save_fan_config();
                }
            }
            Action::SetFanPreset(preset) => {
                if let Some(ch) = self.fan_cfg.channels.get_mut(self.selected_fan_idx) {
                    ch.preset = preset;
                    ch.synced = false;
                    self.fan_states = self.fan_controller.update(
                        &self.fan_cfg,
                        self.snap.cpu_temp_c,
                        &self.snap.fans,
                        0.1,
                    );
                    self.save_fan_config();
                }
            }
            Action::SetPollMs(ms) => {
                self.cfg.poll_ms = ms;
                self.next_tick = Instant::now() + Duration::from_millis(ms);
                save_cfg = true;
                sync_hw = true;
            }
            Action::AdjustWarnTemp(delta) => {
                adjust_warn_temp(&mut self.cfg, delta);
                save_cfg = true;
                sync_hw = true;
            }
            Action::AdjustCritTemp(delta) => {
                adjust_crit_temp(&mut self.cfg, delta);
                save_cfg = true;
                sync_hw = true;
            }
            Action::ToggleBlankSleep => {
                self.cfg.blank_on_sleep = !self.cfg.blank_on_sleep;
                save_cfg = true;
                sync_hw = true;
            }
            Action::ToggleBlankLock => {
                self.cfg.blank_on_lock = !self.cfg.blank_on_lock;
                save_cfg = true;
                sync_hw = true;
            }
            Action::ToggleBlankExit => {
                self.cfg.blank_on_exit = !self.cfg.blank_on_exit;
                save_cfg = true;
                sync_hw = true;
            }
            Action::ToggleHotkeys => {
                self.cfg.hotkeys_enabled = !self.cfg.hotkeys_enabled;
                if let Some(ref tray) = self.tray {
                    tray.set_hotkeys_enabled(self.cfg.hotkeys_enabled);
                }
                logger::log_info(&format!("global hotkeys -> {}", self.cfg.hotkeys_enabled));
                save_cfg = true;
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
                save_cfg = true;
                sync_hw = true;
            }
            Action::TogglePriority => {
                self.cfg.high_priority = !self.cfg.high_priority;
                platform::apply_priority(self.cfg.high_priority);
                save_cfg = true;
                sync_hw = true;
            }
            Action::SetTheme(theme) => {
                self.cfg.theme = theme;
                save_cfg = true;
            }
            Action::SetLanguage(lang) => {
                self.cfg.language = lang;
                platform::update_tray_labels(tray_labels_for(resolve_lang(lang)));
                save_cfg = true;
            }
            Action::ToggleDemo => {
                self.demo_mode = !self.demo_mode;
                self.fan_controller.restore_motherboard_control();
                self.fan_controller = FanController::new(self.demo_mode);
                self.collector = TelemetryCollector::new(self.demo_mode);
                if self.demo_mode {
                    let _ = self.collector.sample();
                }
                let mut s = self.collector.sample();
                s.apply_psu_rating(self.cfg.psu_rated_w);
                self.snap = s;
                self.specs = SystemSpecs::collect(self.demo_mode);
                self.selected_gpu_idx = 0;
                self.fan_states = self.fan_controller.update(
                    &self.fan_cfg,
                    self.snap.cpu_temp_c,
                    &self.snap.fans,
                    0.25,
                );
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
            Action::OpenGithub => {
                let _ = platform::open_path_in_os(Path::new(GITHUB_URL));
            }
            #[cfg(target_os = "windows")]
            Action::RunAsAdmin => {
                if platform::relaunch_elevated("") {
                    logger::log_info("relaunched elevated");
                    self.fan_controller.restore_motherboard_control();
                    std::process::exit(0);
                }
            }
        }

        if save_cfg {
            self.auto_save_config();
        }
        if sync_hw {
            self.notify_daemon_if_active();
            self.push_packet();
        }
        self.request_redraw();
    }

    fn apply_drag(&mut self, px: f32, py: f32) {
        let Some(drag) = self.drag_state else {
            return;
        };
        let (ox, oy, scale) = self.last_xform;
        let Some(ch) = self.fan_cfg.channels.get_mut(self.selected_fan_idx) else {
            return;
        };
        match drag {
            DragState::CurvePoint(pt_idx) => {
                let mut curve = ch.active_curve();
                let candidate = screen_to_curve_point(px, py, ox, oy, scale);
                let clamped = clamp_curve_point_ordered(&curve, pt_idx, candidate);
                curve[pt_idx] = clamped;
                ch.custom_curve = curve;
                ch.preset = FanPreset::Custom;
                ch.synced = false;
            }
            DragState::SliderRampUp => {
                ch.ramp_up = screen_x_to_step(px, ox, scale);
                ch.synced = false;
            }
            DragState::SliderRampDown => {
                ch.ramp_down = screen_x_to_step(px, ox, scale);
                ch.synced = false;
            }
        }
        self.fan_states =
            self.fan_controller
                .update(&self.fan_cfg, self.snap.cpu_temp_c, &self.snap.fans, 0.1);
        self.request_redraw();
    }

    fn render(&mut self) {
        if !self.window_visible {
            return;
        }
        let resolved_lang = resolve_lang(self.cfg.language);
        let s_tbl = i18n::strings(resolved_lang);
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
        self.last_xform = (ox, oy, scale);
        let r = |x: i32, y: i32, rw: i32, rh: i32| Rect::new(ox + si(x), oy + si(y), si(rw), si(rh));

        let p = Palette::for_theme(self.cfg.theme, platform::system_prefers_dark());
        let mut fb = Canvas::new(&mut buffer, uw, uh);
        fb.clear(p.bg);
        self.hits.clear();

        if compact {
            self.render_compact(
                &mut fb,
                ox,
                oy,
                resolved_lang,
                &p,
                s_tbl,
                cur_proto,
                next_lbl,
                r,
                si,
                sf,
            );
        } else {
            self.render_full(
                &mut fb,
                ox,
                oy,
                scale,
                resolved_lang,
                &p,
                s_tbl,
                cur_proto,
                r,
                si,
                sf,
            );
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
        resolved_lang: ResolvedLang,
        p: &Palette,
        s: &Strings,
        cur_proto: ProtocolFamily,
        next_lbl: &'static str,
        r: impl Fn(i32, i32, i32, i32) -> Rect,
        si: impl Fn(i32) -> i32,
        sf: impl Fn(f32) -> f32,
    ) {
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
        views::draw_chip_action(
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
            None,
        );
        views::draw_chip_action(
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
            None,
        );

        fb.fill_rounded_rect(r(16, 50, 308, 360), sf(14.0), p.card, Some(p.card_border));
        self.draw_compact_preview(
            fb,
            ox,
            oy,
            36,
            58,
            resolved_lang,
            p,
            s,
            cur_proto,
            next_lbl,
            &r,
            &si,
            &sf,
        );

        views::draw_chip_action(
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
            None,
        );
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            views::draw_chip_action(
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
                None,
            );
        }
        views::draw_chip_action(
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
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_full(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        scale: f32,
        resolved_lang: ResolvedLang,
        p: &Palette,
        s: &Strings,
        cur_proto: ProtocolFamily,
        r: impl Fn(i32, i32, i32, i32) -> Rect,
        si: impl Fn(i32) -> i32,
        sf: impl Fn(f32) -> f32,
    ) {
        // ---- Active Content Screen (rendered before fixed chrome) ----
        let cfg_path_str = self.cfg_path.display().to_string();
        let log_path_str = logger::log_path().display().to_string();
        let tx_summary = self.last_tx_summary();
        let discovered_fans = self.collector.discovered_fans();
        let curve_drag_idx = match self.drag_state {
            Some(DragState::CurvePoint(i)) => Some(i),
            _ => None,
        };
        let mut scrolls = ScrollBounds::default();
        let ctx = ViewContext {
            cfg: &self.cfg,
            cfg_path_str: &cfg_path_str,
            log_path_str: &log_path_str,
            fan_cfg: &self.fan_cfg,
            fan_states: &self.fan_states,
            fan_status: self.fan_controller.status(),
            snap: &self.snap,
            specs: &self.specs,
            devices: &self.devices,
            selected_dev_idx: self.selected_dev_idx,
            selected_gpu_idx: self.selected_gpu_idx,
            selected_fan_idx: self.selected_fan_idx,
            editing_fan: self.editing_fan,
            edit_fan_buf: &self.edit_fan_buf,
            fan_curve_drag_idx: curve_drag_idx,
            flash_mb_hint: self.flash_mb_hint_until.is_some(),
            conn: &self.conn,
            cur_proto,
            active_mode: self.active_mode(),
            effective_screen_on: self.effective_screen_on(),
            alt_phase: self.alt_phase,
            demo_mode: self.demo_mode,
            autostart_on: self.autostart_on,
            show_hex: self.show_hex,
            saved_flash: self.saved_until.is_some(),
            copied_flash: self.copied_until.is_some(),
            tx_summary: &tx_summary,
            log_tail: &self.log_tail_cache,
            discovered_fans: &discovered_fans,
            storage_scroll: self.storage_scroll,
            specs_scroll: self.specs_scroll,
            settings_scroll: self.settings_scroll,
            fan_strip_scroll: self.fan_strip_scroll,
            hovered: self.hovered,
            cursor_px: (self.cursor.0 as i32, self.cursor.1 as i32),
            scale,
            ox,
            oy,
            resolved_lang,
        };
        match self.active_page {
            Page::Dashboard => render_dashboard(
                &mut self.text,
                &mut self.hits,
                fb,
                &ctx,
                p,
                s,
                &r,
                &si,
                &sf,
                &mut scrolls,
            ),
            Page::Specs => {
                render_specs(&mut self.text, fb, &ctx, p, s, &r, &si, &sf, &mut scrolls)
            }
            Page::Devices => {
                render_devices(&mut self.text, &mut self.hits, fb, &ctx, p, s, &r, &si, &sf)
            }
            Page::DeviceDetail => render_device_detail(
                &mut self.text,
                &mut self.hits,
                fb,
                &ctx,
                p,
                s,
                &r,
                &si,
                &sf,
            ),
            Page::Fans => render_fans(
                &mut self.text,
                &mut self.hits,
                fb,
                &ctx,
                p,
                s,
                &r,
                &si,
                &sf,
                &mut scrolls,
            ),
            Page::Settings => render_settings(
                &mut self.text,
                &mut self.hits,
                fb,
                &ctx,
                p,
                s,
                &r,
                &si,
                &sf,
                &mut scrolls,
            ),
        }
        self.scroll_bounds = scrolls;

        // ---- Top Header Bar (52px) ----
        fill_rect(fb, r(0, 0, BASE_W, HEADER_H), p.card);
        fill_rect(fb, r(0, HEADER_H - 1, BASE_W, 1), p.card_border);

        fb.draw_rgba_scaled(r(16, 12, 28, 28), ICON_RGBA_64, 64, 64);
        self.text.draw(
            fb,
            (ox + si(52)) as f32,
            (oy + si(16)) as f32,
            s.app_title,
            sf(19.0),
            p.text,
        );

        // Live connection / demo status dot pill
        let (badge_txt, badge_dot) = match &self.conn {
            ConnectionMode::Daemon if !self.demo_mode => (s.badge_daemon_live.to_string(), p.green),
            ConnectionMode::Direct(d) if !self.demo_mode => {
                if self.devices.len() > 1 {
                    (
                        format!(
                            "{} {}/{}",
                            s.device_word,
                            self.selected_dev_idx + 1,
                            self.devices.len()
                        ),
                        p.green,
                    )
                } else {
                    (d.info.display_name().to_string(), p.green)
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
        let badge_rect = r(572, 11, 192, 30);
        let badge_hov = self.hovered == Some(Action::CycleDevice);
        fb.fill_rounded_rect(
            badge_rect,
            sf(15.0),
            if badge_hov { p.btn_hover } else { p.btn_bg },
            Some(p.card_border),
        );
        fb.fill_circle(
            (badge_rect.x + si(14)) as f32,
            (badge_rect.y + si(15)) as f32,
            sf(4.2),
            badge_dot,
        );
        let badge_disp = truncate_to_width(&mut self.text, &badge_txt, sf(154.0), sf(11.0));
        self.text.draw(
            fb,
            (badge_rect.x + si(26)) as f32,
            (badge_rect.y + si(9)) as f32,
            &badge_disp,
            sf(11.0),
            p.text,
        );
        self.hits.push(badge_rect, Action::CycleDevice);

        // Theme pill (Auto / Dark / Light)
        let theme_lbl = match self.cfg.theme {
            Theme::System => s.theme_auto,
            Theme::Dark => s.theme_dark,
            Theme::Light => s.theme_light,
        };
        views::draw_chip_action(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(772, 11, 102, 30),
            theme_lbl,
            false,
            Action::CycleTheme,
            p,
            &sf,
            None,
        );

        // Compact & Pin buttons
        views::draw_chip_action(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(882, 11, 82, 30),
            s.btn_compact,
            false,
            Action::ToggleCompact,
            p,
            &sf,
            None,
        );
        views::draw_chip_action(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(972, 11, 72, 30),
            if self.cfg.always_on_top {
                s.btn_pinned
            } else {
                s.btn_pin
            },
            self.cfg.always_on_top,
            Action::TogglePin,
            p,
            &sf,
            None,
        );

        // ---- Left Icon Navigation Rail (60px) ----
        fill_rect(fb, r(0, HEADER_H, RAIL_W, BASE_H - HEADER_H), p.card);
        fill_rect(fb, r(RAIL_W - 1, HEADER_H, 1, BASE_H - HEADER_H), p.card_border);

        let nav_items: [(Page, VectorIcon, i32); 5] = [
            (Page::Dashboard, VectorIcon::NavDashboard, 64),
            (Page::Specs, VectorIcon::NavSpecs, 120),
            (Page::Devices, VectorIcon::NavDevices, 176),
            (Page::Fans, VectorIcon::NavFans, 232),
            (Page::Settings, VectorIcon::NavSettings, 636),
        ];
        fill_rect(fb, r(14, 622, 32, 1), p.card_border);

        let active_group = self.active_page.rail_group();
        let mut hovered_rail_tip: Option<(&'static str, i32)> = None;
        for (page, icon, ny) in nav_items {
            let hit = r(0, ny, RAIL_W - 1, 48);
            let act = Action::SelectPage(page);
            let is_active = active_group == page;
            let is_hov = self.hovered == Some(act);
            if is_active {
                fill_rect(fb, r(0, ny + 10, 3, 28), p.accent);
                fb.fill_rounded_rect(r(10, ny + 4, 40, 40), sf(8.0), p.accent_tint, None);
            } else if is_hov {
                fb.fill_rounded_rect(r(10, ny + 4, 40, 40), sf(8.0), p.btn_hover, None);
            }
            let ic_col = if is_active {
                p.accent
            } else if is_hov {
                p.text
            } else {
                p.text_dim
            };
            let ic_acc = if is_active { p.accent } else { ic_col };
            fb.draw_icon(icon, r(18, ny + 12, 24, 24), ic_col, ic_acc);
            self.hits.push(hit, act);
            if is_hov {
                hovered_rail_tip = Some((page.tooltip(s), ny + 10));
            }
        }

        // ---- Slim Bottom Footer Status Strip (26px) ----
        let foot_y = BASE_H - FOOTER_H;
        fill_rect(fb, r(RAIL_W, foot_y, BASE_W - RAIL_W, FOOTER_H), p.card);
        fill_rect(fb, r(RAIL_W, foot_y, BASE_W - RAIL_W, 1), p.card_border);

        if self.show_hex {
            let line = truncate_to_width(&mut self.text, &tx_summary, sf(960.0), sf(10.5));
            self.text.draw(
                fb,
                (ox + si(RAIL_W + 16)) as f32,
                (oy + si(foot_y + 7)) as f32,
                &line,
                sf(10.5),
                if p.is_dark { p.accent_bright } else { p.accent },
            );
        } else if self.saved_until.is_some() {
            self.text.draw(
                fb,
                (ox + si(RAIL_W + 16)) as f32,
                (oy + si(foot_y + 7)) as f32,
                s.detail_auto_saved,
                sf(10.5),
                p.green,
            );
        } else if let Some(act) = self.hovered {
            let hint = truncate_to_width(&mut self.text, action_hint(act, s), sf(960.0), sf(10.5));
            self.text.draw(
                fb,
                (ox + si(RAIL_W + 16)) as f32,
                (oy + si(foot_y + 7)) as f32,
                &hint,
                sf(10.5),
                p.text_dim,
            );
        } else if self.snap.needs_admin && !self.demo_mode {
            #[cfg(target_os = "windows")]
            let warn_max = sf(810.0);
            #[cfg(not(target_os = "windows"))]
            let warn_max = sf(960.0);
            let warn = truncate_to_width(&mut self.text, s.warn_admin, warn_max, sf(10.5));
            self.text.draw(
                fb,
                (ox + si(RAIL_W + 16)) as f32,
                (oy + si(foot_y + 7)) as f32,
                &warn,
                sf(10.5),
                p.amber,
            );
            #[cfg(target_os = "windows")]
            {
                let ab = r(916, foot_y + 3, 128, 20);
                let ah = self.hovered == Some(Action::RunAsAdmin);
                fb.fill_rounded_rect(ab, sf(5.0), if ah { p.amber_hover } else { p.amber }, None);
                let al = truncate_to_width(&mut self.text, s.btn_run_admin, sf(114.0), sf(10.0));
                let aw = self.text.measure(&al, sf(10.0));
                self.text.draw(
                    fb,
                    ab.x as f32 + (ab.w as f32 - aw) * 0.5,
                    (ab.y + si(4)) as f32,
                    &al,
                    sf(10.0),
                    p.on_amber,
                );
                self.hits.push(ab, Action::RunAsAdmin);
            }
        } else {
            let status = match &self.conn {
                ConnectionMode::Daemon => {
                    format!(
                        "{}  •  v{}  •  {}",
                        s.status_connected_ipc,
                        env!("CARGO_PKG_VERSION"),
                        self.snap.source_note
                    )
                }
                ConnectionMode::Direct(d) => {
                    format!(
                        "{} ({:04x}:{:04x})  •  v{}  •  {}",
                        d.info.display_name(),
                        d.info.vid,
                        d.info.pid,
                        env!("CARGO_PKG_VERSION"),
                        self.snap.source_note
                    )
                }
                ConnectionMode::None(_) if self.demo_mode => {
                    format!(
                        "{}  •  v{}  •  {}",
                        s.status_demo_active,
                        env!("CARGO_PKG_VERSION"),
                        cfg_path_str
                    )
                }
                ConnectionMode::None(reason) => {
                    format!("{}: {reason}  •  v{}", s.status_hid_note, env!("CARGO_PKG_VERSION"))
                }
            };
            let st_disp = truncate_to_width(&mut self.text, &status, sf(960.0), sf(10.2));
            self.text.draw(
                fb,
                (ox + si(RAIL_W + 16)) as f32,
                (oy + si(foot_y + 7)) as f32,
                &st_disp,
                sf(10.2),
                p.text_muted,
            );
        }

        // Floating tooltip next to hovered nav icon (drawn last on top of everything)
        if let Some((tip, ty)) = hovered_rail_tip {
            let tw = self.text.measure(tip, sf(11.5)) + sf(18.0);
            let tr = Rect::new(
                ox + si(RAIL_W + 6),
                oy + si(ty),
                tw.round() as i32,
                si(26),
            );
            fb.fill_rounded_rect(tr, sf(5.0), p.panel_bg, Some(p.card_border));
            self.text.draw(
                fb,
                (tr.x + si(9)) as f32,
                (tr.y + si(6)) as f32,
                tip,
                sf(11.5),
                p.panel_text,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_compact_preview(
        &mut self,
        fb: &mut Canvas<'_>,
        ox: i32,
        oy: i32,
        px: i32,
        py: i32,
        resolved_lang: ResolvedLang,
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
        let eff_mode = if is_ch_family {
            disp_mode
        } else {
            DisplayMode::Cpu
        };
        let (temp_c, usage_pct, power_w, clock_mhz) = match eff_mode {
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
        let accent_lit = if on {
            if p.is_dark { p.accent_bright } else { p.accent }
        } else {
            p.seg_dim
        };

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

        fb.draw_7seg_number(
            ox + si(px + 38),
            oy + si(py + 60),
            3,
            si(29),
            si(56),
            si(9),
            if on && (eff_mode != DisplayMode::Psu || temp_c > 0.0) {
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
            accent_lit,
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
            if on && (eff_mode != DisplayMode::Psu || usage_pct > 0.0) {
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

        fb.fill_rounded_rect(
            r(px + 16, py + 206, 236, 56),
            sf(8.0),
            p.panel_slot,
            Some(p.panel_slot_border),
        );
        let fan_rpm = if eff_mode == DisplayMode::Psu {
            self.snap.psu_fan_rpm.min(u16::MAX as u32) as u16
        } else {
            self.snap.fan_rpm(&self.cfg.fan_sensor)
        };
        let show_fan = (self.alt_phase && fan_rpm > 0) || eff_mode == DisplayMode::Psu;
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
                if p.is_dark { p.accent_bright } else { p.accent },
                None,
            );
        }

        let cycle_pill = r(px + 16, py + 300, 236, 26);
        fb.fill_rounded_rect(cycle_pill, sf(6.0), p.panel_slot, Some(p.panel_slot_border));
        let sec_unit = if resolved_lang == ResolvedLang::Ru {
            "с"
        } else {
            "s"
        };
        let cycle_txt = if !on {
            s.preview_standby.to_string()
        } else if is_ch_family && self.cfg.auto_cycle {
            format!(
                "{}  •  {}: {} ({}{sec_unit})",
                s.preview_auto_cycle,
                s.preview_next,
                next_lbl,
                self.cfg.rotate_interval.secs()
            )
        } else {
            format!("{}: {}", s.preview_locked, eff_mode.label())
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
                accent_lit
            } else {
                p.panel_muted
            },
        );
    }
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
            .with_title("DeepRust — Digital Display Suite")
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
                if self.drag_state.is_some() {
                    self.apply_drag(position.x as f32, position.y as f32);
                    return;
                }
                let next_hover = self.hits.find(position.x as i32, position.y as i32);
                let fan_hover_change = self.active_page == Page::Fans && !self.fan_cfg.motherboard_control;
                if next_hover != self.hovered || fan_hover_change {
                    self.hovered = next_hover;
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let px = self.cursor.0 as f32;
                let py = self.cursor.1 as f32;
                if !self.cfg.compact_mode
                    && self.active_page == Page::Fans
                    && !self.fan_cfg.motherboard_control
                {
                    let (ox, oy, scale) = self.last_xform;
                    if let Some(ch) = self.fan_cfg.channels.get(self.selected_fan_idx) {
                        let curve = ch.active_curve();
                        if let Some(pt_idx) = hit_test_curve_point(&curve, px, py, ox, oy, scale) {
                            if self.editing_fan.is_some() {
                                self.commit_fan_rename();
                            }
                            self.drag_state = Some(DragState::CurvePoint(pt_idx));
                            self.apply_drag(px, py);
                            return;
                        }
                    }
                    if let Some(is_up) = hit_test_smooth_slider(px, py, ox, oy, scale) {
                        if self.editing_fan.is_some() {
                            self.commit_fan_rename();
                        }
                        self.drag_state = Some(if is_up {
                            DragState::SliderRampUp
                        } else {
                            DragState::SliderRampDown
                        });
                        self.apply_drag(px, py);
                        return;
                    }
                }
                if let Some(action) = self.hits.find(px as i32, py as i32) {
                    self.handle_action(action);
                } else if self.editing_fan.is_some() {
                    self.commit_fan_rename();
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                if self.drag_state.take().is_some() {
                    self.save_fan_config();
                    self.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.cfg.compact_mode {
                    return;
                }
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 44.0,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32,
                };
                let (ox, oy, scale) = self.last_xform;
                let s = scale.max(0.1);
                let lx = ((self.cursor.0 as f32) - ox as f32) / s;
                let ly = ((self.cursor.1 as f32) - oy as f32) / s;
                match self.active_page {
                    Page::Dashboard => {
                        if STORAGE_CARD_RECT.contains(lx as i32, ly as i32) {
                            let next = (self.storage_scroll - dy)
                                .clamp(0.0, self.scroll_bounds.storage_max);
                            if (next - self.storage_scroll).abs() > 0.1 {
                                self.storage_scroll = next;
                                self.request_redraw();
                            }
                        }
                    }
                    Page::Specs => {
                        let next = (self.specs_scroll - dy).clamp(0.0, self.scroll_bounds.specs_max);
                        if (next - self.specs_scroll).abs() > 0.1 {
                            self.specs_scroll = next;
                            self.request_redraw();
                        }
                    }
                    Page::Settings => {
                        let next =
                            (self.settings_scroll - dy).clamp(0.0, self.scroll_bounds.settings_max);
                        if (next - self.settings_scroll).abs() > 0.1 {
                            self.settings_scroll = next;
                            self.request_redraw();
                        }
                    }
                    Page::Fans if FAN_STRIP_VP_RECT.contains(lx as i32, ly as i32) => {
                        let next = (self.fan_strip_scroll - dy)
                            .clamp(0.0, self.scroll_bounds.fan_strip_max);
                        if (next - self.fan_strip_scroll).abs() > 0.1 {
                            self.fan_strip_scroll = next;
                            self.request_redraw();
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.editing_fan.is_none() || event.state != ElementState::Pressed {
                    return;
                }
                match event.logical_key {
                    Key::Named(NamedKey::Enter) => {
                        self.commit_fan_rename();
                        self.request_redraw();
                    }
                    Key::Named(NamedKey::Escape) => {
                        self.editing_fan = None;
                        self.edit_fan_buf.clear();
                        self.request_redraw();
                    }
                    Key::Named(NamedKey::Backspace) => {
                        self.edit_fan_buf.pop();
                        self.request_redraw();
                    }
                    _ => {
                        if let Some(txt) = event.text {
                            for ch in txt.chars() {
                                if !ch.is_control()
                                    && self.edit_fan_buf.chars().count() < MAX_FAN_NAME_CHARS
                                {
                                    self.edit_fan_buf.push(ch);
                                }
                            }
                            self.request_redraw();
                        }
                    }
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
    // Session overrides only — never auto-saved unless the user interacts with a setting.
    if let Some(theme) = cli.theme {
        cfg.theme = theme;
    }
    if let Some(lang) = cli.lang {
        cfg.language = lang;
    }
    if cli.compact {
        cfg.compact_mode = true;
    }
    let initial_page = cli.page.unwrap_or(Page::Dashboard);

    logger::log_info(&format!(
        "deeprust-gui v{} starting (demo={}, compact={}, page={:?}, fans_unlocked={}, theme={}, lang={}, hotkeys={})",
        env!("CARGO_PKG_VERSION"),
        cli.force_demo,
        cfg.compact_mode,
        initial_page,
        cli.fans_unlocked,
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
        initial_page,
        cli.fans_unlocked,
        tray,
    );
    let _ = event_loop.run_app(&mut app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_all_flags_page_and_tab_alias() {
        let cli = parse_cli_args(
            [
                "--demo",
                "--tray",
                "--theme",
                "light",
                "--lang=ru",
                "--page",
                "fans",
                "--fans-unlocked",
                "--compact",
            ]
            .into_iter()
            .map(String::from),
        );
        assert!(cli.force_demo);
        assert!(cli.start_minimized);
        assert_eq!(cli.theme, Some(Theme::Light));
        assert_eq!(cli.lang, Some(Language::Ru));
        assert_eq!(cli.page, Some(Page::Fans));
        assert!(cli.fans_unlocked);
        assert!(cli.compact);

        let cli_detail = parse_cli_args(["--page=device-detail"].into_iter().map(String::from));
        assert_eq!(cli_detail.page, Some(Page::DeviceDetail));

        let cli_alias = parse_cli_args(["--tab", "diag"].into_iter().map(String::from));
        assert_eq!(cli_alias.page, Some(Page::Settings));

        let cli_dev = parse_cli_args(["--tab=device"].into_iter().map(String::from));
        assert_eq!(cli_dev.page, Some(Page::DeviceDetail));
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
