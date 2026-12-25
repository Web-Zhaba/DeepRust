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
mod updater;
mod views;

use deeprust_core::config::{Config, DisplayMode, Language, RotateInterval, TempUnit, Theme};
use deeprust_core::fan_control::{
    detect_pawnio_setup, FanChannelState, FanControlConfig, FanController, FanPreset,
    PawnIoSetupState,
};
use deeprust_core::hid::{list_devices, HidDeviceHandle, HidError};
use deeprust_core::ipc::{self, decode_ipc_value, encode_ipc_value};
use deeprust_core::logger;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_init_report, build_update_report_with_alert,
    convert_temp, format_hex,
};
use deeprust_core::rgb::{
    format_hex_color, hsv_to_rgb, parse_hex_color, rgb_to_hsv, RgbConfig, RgbController, RgbMode,
    RgbSceneId, RgbTempSource, DEFAULT_TEMP_STOPS, FAVORITE_COUNT, MAX_CONFIG_LEDS,
};
use deeprust_core::sysinfo::SystemSpecs;
use deeprust_core::telemetry::{TelemetryCollector, TelemetrySnapshot};
use deeprust_core::{DeviceInfo, ProtocolFamily};
use i18n::{ResolvedLang, Strings};
use platform::{SingleInstance, SingleInstanceGuard, TrayEvent, TrayHandle, TrayLabels};
use render::{Canvas, Rect, TextRenderer, VectorIcon};
use softbuffer::{Context, Surface};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};
use updater::{is_dev_build_path, UpdateManager, GITHUB_RELEASES_URL};
use views::{
    clamp_curve_point_ordered, hit_test_curve_point, hit_test_rgb_slider, hit_test_smooth_slider,
    render_dashboard, render_device_detail, render_devices, render_fans, render_rgb,
    render_settings, render_specs, rgb_color_editable, screen_to_curve_point, screen_to_hue,
    screen_to_sv, screen_x_to_rgb_frac, screen_x_to_step, RgbSlider, ScrollBounds, ViewContext,
    BASE_H, BASE_W, COMPACT_H, COMPACT_MIN_H, COMPACT_MIN_W, COMPACT_W, FAN_STRIP_VP_RECT,
    FOOTER_H, FULL_MIN_H, FULL_MIN_W, GITHUB_URL, HEADER_H, RAIL_W, RGB_BR_SLIDER_X0,
    RGB_BR_SLIDER_X1, RGB_COLOR_SLIDER_X0, RGB_COLOR_SLIDER_X1, RGB_SP_SLIDER_X0, RGB_SP_SLIDER_X1,
    STORAGE_CARD_RECT,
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
    Rgb,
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
            "rgb" | "light" | "lighting" | "led" | "aura" => Some(Self::Rgb),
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
            Self::Rgb => s.nav_rgb,
            Self::Settings => s.nav_settings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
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
    // Fan / ARGB Lighting
    RgbToggleEnabled,
    RgbRescan,
    RgbSaveMcu,
    RgbSetSubTab(bool),
    RgbSetMode(RgbMode),
    RgbApplyScene(RgbSceneId),
    RgbSaveActiveScene,
    RgbSelectColorSlot(bool),
    RgbSetPresetColor([u8; 3]),
    RgbApplyFavorite(usize),
    RgbAddFavorite,
    RgbPasteHex,
    RgbCopyHex,
    RgbHintBrightness,
    RgbHintSpeed,
    RgbSelectTempStop(usize),
    RgbAdjustTempStop(i8),
    RgbResetTempStops,
    RgbStartEditHex,
    RgbSetReverse(bool),
    RgbSetChannel(u8),
    RgbAdjustLedCount(i8),
    RgbSetTempSource(RgbTempSource),
    RgbToggleNight,
    RgbCycleNightHours,
    RgbCycleNightBright,
    RgbToggleSyncAccent,
    RgbToggleCritFlash,
    RgbToggleOffSleep,
    RgbToggleOffExit,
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
    ToggleTrayIcon,
    TogglePriority,
    SetTheme(Theme),
    SetLanguage(Language),
    ToggleDemo,
    ToggleHex,
    CopyLog,
    OpenLog,
    OpenGithub,
    ToggleAutoUpdate,
    CheckUpdates,
    ApplyUpdate,
    OpenUpdateUrl,
    #[cfg(target_os = "windows")]
    RunAsAdmin,
    #[cfg(target_os = "windows")]
    InstallPawnIo,
    #[cfg(target_os = "windows")]
    InstallPawnIoModules,
    #[cfg(target_os = "windows")]
    MigratePawnIo,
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
        Action::RgbSetChannel(_) => s.rgb_channel_hint,
        Action::RgbStartEditHex => s.rgb_hex_hint,
        Action::RgbPasteHex => s.rgb_hint_paste_hex,
        Action::RgbCopyHex => s.rgb_hint_copy_hex,
        Action::RgbAddFavorite => s.rgb_hint_fav_add,
        Action::RgbApplyFavorite(_) => s.rgb_fav_save_hint,
        Action::RgbSetPresetColor(c) if c == deeprust_core::rgb::DEEPCOOL_BRAND_RGB => {
            s.rgb_hint_deepcool
        }
        Action::RgbSetPresetColor(_) => s.rgb_picker_title,
        Action::RgbSetSubTab(false) => s.rgb_hint_tab_basic,
        Action::RgbSetSubTab(true) => s.rgb_hint_tab_adv,
        Action::RgbToggleEnabled => s.rgb_hint_power,
        Action::RgbRescan => s.rgb_hint_rescan,
        Action::RgbSaveMcu => s.rgb_hint_save_mcu,
        Action::RgbApplyScene(_) => s.rgb_hint_scene,
        Action::RgbSaveActiveScene => s.rgb_hint_scene_save,
        Action::RgbSelectColorSlot(false) => s.rgb_hint_slot_primary,
        Action::RgbSelectColorSlot(true) => s.rgb_hint_slot_secondary,
        Action::RgbHintBrightness => s.rgb_hint_brightness,
        Action::RgbHintSpeed => s.rgb_hint_speed,
        Action::RgbSetReverse(_) => s.rgb_hint_direction,
        Action::RgbAdjustLedCount(_) => s.rgb_hint_led_count,
        Action::RgbSetTempSource(_) => s.rgb_hint_temp_src,
        Action::RgbSelectTempStop(_) => s.rgb_hint_temp_stop,
        Action::RgbAdjustTempStop(_) => s.rgb_hint_temp_step,
        Action::RgbResetTempStops => s.rgb_hint_temp_reset,
        Action::RgbToggleNight => s.rgb_hint_night_toggle,
        Action::RgbCycleNightHours => s.rgb_hint_night_hours,
        Action::RgbCycleNightBright => s.rgb_hint_night_bright,
        Action::RgbToggleSyncAccent => s.rgb_hint_sync_accent,
        Action::RgbToggleCritFlash => s.rgb_hint_crit_flash,
        Action::RgbToggleOffSleep => s.rgb_hint_off_sleep,
        Action::RgbToggleOffExit => s.rgb_hint_off_exit,
        Action::RgbSetMode(m) if m.is_mcu_mode() => s.rgb_hint_mode_mcu,
        Action::RgbSetMode(_) => s.rgb_effects_title,
        Action::SetPollMs(_) => s.hint_poll,
        Action::AdjustWarnTemp(_) => s.hint_alert_warn,
        Action::AdjustCritTemp(_) => s.hint_alert_crit,
        Action::ToggleBlankSleep => s.hint_blank_sleep,
        Action::ToggleBlankLock => s.hint_blank_lock,
        Action::ToggleBlankExit => s.hint_blank_exit,
        Action::ToggleHotkeys => s.hint_hotkeys,
        Action::ToggleAutostart => s.hint_autostart,
        Action::ToggleTray => s.hint_tray,
        Action::ToggleTrayIcon => s.hint_tray_icon,
        Action::TogglePriority => s.hint_priority,
        Action::SetLanguage(_) => s.hint_language,
        Action::ToggleDemo => s.hint_demo,
        Action::ToggleHex => s.hint_hex,
        Action::CopyLog => s.hint_copy_log,
        Action::OpenLog => s.hint_open_log,
        Action::OpenGithub => s.set_github,
        Action::ToggleAutoUpdate => s.hint_auto_update,
        Action::CheckUpdates => s.hint_check_updates,
        Action::ApplyUpdate => s.hint_update_now,
        Action::OpenUpdateUrl => s.hint_open_release,
        #[cfg(target_os = "windows")]
        Action::RunAsAdmin => s.hint_run_admin,
        #[cfg(target_os = "windows")]
        Action::InstallPawnIo => s.hint_install_pawnio,
        #[cfg(target_os = "windows")]
        Action::InstallPawnIoModules => s.hint_install_modules,
        #[cfg(target_os = "windows")]
        Action::MigratePawnIo => s.hint_move_modules,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragState {
    CurvePoint(usize),
    SliderRampUp,
    SliderRampDown,
    Rgb(RgbSlider),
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
    wait_instance: bool,
    theme: Option<Theme>,
    lang: Option<Language>,
    page: Option<Page>,
    compact: bool,
    fans_unlocked: bool,
}

fn parse_cli_args<I: IntoIterator<Item = String>>(args: I) -> CliArgs {
    let mut cli = CliArgs::default();
    let mut iter = args.into_iter().peekable();
    let take_value = |it: &mut std::iter::Peekable<I::IntoIter>| -> Option<String> {
        if it.peek().is_some_and(|next| !next.starts_with("--")) {
            it.next()
        } else {
            None
        }
    };
    while let Some(arg) = iter.next() {
        if let Some((flag, val)) = arg.split_once('=') {
            match flag {
                "--theme" => {
                    if let Some(t) = Theme::parse(val) {
                        cli.theme = Some(t);
                    }
                }
                "--lang" => {
                    if let Some(l) = Language::parse(val) {
                        cli.lang = Some(l);
                    }
                }
                "--page" => {
                    if let Some(p) = Page::parse(val) {
                        cli.page = Some(p);
                    }
                }
                "--tab" => {
                    if let Some(p) = Page::parse_tab_alias(val) {
                        cli.page = Some(p);
                    }
                }
                _ => {}
            }
            continue;
        }
        match arg.as_str() {
            "--demo" => cli.force_demo = true,
            "--minimized" | "--tray" => cli.start_minimized = true,
            "--wait-instance" => cli.wait_instance = true,
            "--compact" => cli.compact = true,
            "--fans-unlocked" => cli.fans_unlocked = true,
            "--theme" => {
                if let Some(v) = take_value(&mut iter) {
                    if let Some(t) = Theme::parse(&v) {
                        cli.theme = Some(t);
                    }
                }
            }
            "--lang" => {
                if let Some(v) = take_value(&mut iter) {
                    if let Some(l) = Language::parse(&v) {
                        cli.lang = Some(l);
                    }
                }
            }
            "--page" => {
                if let Some(v) = take_value(&mut iter) {
                    if let Some(p) = Page::parse(&v) {
                        cli.page = Some(p);
                    }
                }
            }
            "--tab" => {
                if let Some(v) = take_value(&mut iter) {
                    if let Some(p) = Page::parse_tab_alias(&v) {
                        cli.page = Some(p);
                    }
                }
            }
            _ => {}
        }
    }
    cli
}

fn parse_ipc_bool(v: &str) -> Option<bool> {
    if v.eq_ignore_ascii_case("1") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on")
    {
        Some(true)
    } else if v.eq_ignore_ascii_case("0")
        || v.eq_ignore_ascii_case("false")
        || v.eq_ignore_ascii_case("off")
    {
        Some(false)
    } else {
        None
    }
}

fn apply_ipc_state_reply(cfg: &mut Config, reply: &str) -> bool {
    let Some(body) = reply.trim().strip_prefix("OK ") else {
        return false;
    };
    let mut changed = false;
    let mut warn_temp_c = cfg.warn_temp_c;
    let mut crit_temp_c = cfg.crit_temp_c;
    let set_b = |target: &mut bool, v: &str, changed: &mut bool| {
        if let Some(b) = parse_ipc_bool(v) {
            if *target != b {
                *target = b;
                *changed = true;
            }
        }
    };
    for pair in body.split_whitespace() {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "screen_on" => set_b(&mut cfg.screen_on, v, &mut changed),
            "mode" => {
                if let Some(m) = DisplayMode::parse(v) {
                    if cfg.mode != m {
                        cfg.mode = m;
                        changed = true;
                    }
                }
            }
            "auto_cycle" => set_b(&mut cfg.auto_cycle, v, &mut changed),
            "unit" => {
                if let Some(u) = TempUnit::parse(v) {
                    if cfg.unit != u {
                        cfg.unit = u;
                        changed = true;
                    }
                }
            }
            "rotate_secs" => {
                if let Ok(n) = v.parse::<u64>() {
                    let r = RotateInterval::parse_secs(n);
                    if cfg.rotate_interval != r {
                        cfg.rotate_interval = r;
                        changed = true;
                    }
                }
            }
            "poll_ms" => {
                if let Ok(n) = v.parse::<u64>() {
                    let clamped = n.clamp(250, 10_000);
                    if cfg.poll_ms != clamped {
                        cfg.poll_ms = clamped;
                        changed = true;
                    }
                }
            }
            "fan_sensor" => {
                let dec = decode_ipc_value(v);
                if dec.len() <= 256 && cfg.fan_sensor != dec {
                    cfg.fan_sensor = dec;
                    changed = true;
                }
            }
            "psu_rated_w" => {
                if let Ok(w) = v.parse::<u16>() {
                    if cfg.psu_rated_w != w {
                        cfg.psu_rated_w = w;
                        changed = true;
                    }
                }
            }
            "hide_to_tray" => set_b(&mut cfg.hide_to_tray, v, &mut changed),
            "show_tray_icon" => set_b(&mut cfg.show_tray_icon, v, &mut changed),
            "high_priority" => set_b(&mut cfg.high_priority, v, &mut changed),
            "warn_temp_c" => {
                if let Ok(n) = v.parse::<u32>() {
                    warn_temp_c = n.clamp(40, 110) as u8;
                }
            }
            "crit_temp_c" => {
                if let Ok(n) = v.parse::<u32>() {
                    crit_temp_c = n.clamp(45, 115) as u8;
                }
            }
            "blank_on_sleep" => set_b(&mut cfg.blank_on_sleep, v, &mut changed),
            "blank_on_lock" => set_b(&mut cfg.blank_on_lock, v, &mut changed),
            "blank_on_exit" => set_b(&mut cfg.blank_on_exit, v, &mut changed),
            "cycle_cpu" => set_b(&mut cfg.cycle_cpu, v, &mut changed),
            "cycle_gpu" => set_b(&mut cfg.cycle_gpu, v, &mut changed),
            "cycle_psu" => set_b(&mut cfg.cycle_psu, v, &mut changed),
            "hotkeys_enabled" => set_b(&mut cfg.hotkeys_enabled, v, &mut changed),
            _ => {}
        }
    }
    crit_temp_c = crit_temp_c.max(warn_temp_c);
    if cfg.warn_temp_c != warn_temp_c {
        cfg.warn_temp_c = warn_temp_c;
        changed = true;
    }
    if cfg.crit_temp_c != crit_temp_c {
        cfg.crit_temp_c = crit_temp_c;
        changed = true;
    }
    changed
}

#[cfg(any(target_os = "windows", test))]
fn quote_win32_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            other => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                out.push(other);
                backslashes = 0;
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

#[cfg(any(target_os = "windows", test))]
fn format_relaunch_args<I: IntoIterator<Item = String>>(args: I) -> String {
    args.into_iter()
        .filter(|a| !matches!(a.as_str(), "--minimized" | "--tray" | "--wait-instance"))
        .map(|a| quote_win32_arg(&a))
        .collect::<Vec<_>>()
        .join(" ")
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
        rgb_toggle: s.tray_rgb_toggle,
        rgb_next_scene: s.tray_rgb_next_scene,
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
    let enabled_count = u8::from(cfg.cycle_cpu) + u8::from(cfg.cycle_gpu) + u8::from(cfg.cycle_psu);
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

pub(crate) fn truncate_to_width(
    text: &mut TextRenderer,
    s: &str,
    max_w: f32,
    size_px: f32,
) -> String {
    if max_w <= 0.0 {
        return String::new();
    }
    if text.measure(s, size_px) <= max_w {
        return s.to_string();
    }
    let ellipsis = "...";
    let ew = text.measure(ellipsis, size_px);
    if ew >= max_w {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0.0f32;
    for ch in s.chars() {
        let cw = text.measure_char(ch, size_px);
        if used + cw + ew > max_w {
            break;
        }
        used += cw;
        out.push(ch);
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
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    instance_guard: Option<SingleInstanceGuard>,
    window_visible: bool,
    text: TextRenderer,
    cfg: Config,
    cfg_path: PathBuf,
    fan_cfg: FanControlConfig,
    fan_cfg_path: PathBuf,
    fans_session_unlock_override: bool,
    fan_controller: FanController,
    fan_states: Vec<FanChannelState>,
    rgb_cfg: RgbConfig,
    rgb_cfg_path: PathBuf,
    rgb_controller: RgbController,
    rgb_edit_secondary: bool,
    rgb_advanced_tab: bool,
    rgb_hue: f32,
    rgb_sat: f32,
    rgb_val: f32,
    rgb_fav_cursor: usize,
    rgb_editing_hex: bool,
    rgb_hex_buf: String,
    rgb_selected_stop: usize,
    rgb_saved_mcu_until: Option<Instant>,
    rgb_toml_sig: Option<(u64, Option<SystemTime>)>,
    next_rgb_tick: Option<Instant>,
    last_rgb_ui_redraw: Instant,
    last_rgb_drag_push: Instant,
    ctrl_held: bool,
    pawnio_setup: PawnIoSetupState,
    pawnio_setup_pending: bool,
    last_pawnio_check: Instant,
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
    drag_dirty: bool,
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
    last_daemon_poll: Instant,
    last_fan_tick: Instant,
    next_tick: Instant,
    last_packet: [u8; 64],
    last_active_len: usize,
    last_surface_size: Option<(u32, u32)>,
    cached_sys_dark: bool,
    last_theme_check: Instant,
    saved_until: Option<Instant>,
    copied_until: Option<Instant>,
    updater: UpdateManager,
    pending_update_restart: bool,
    log_tail_cache: String,
    log_tail_sig: Option<(u64, Option<SystemTime>)>,
    storage_scroll: f32,
    specs_scroll: f32,
    devices_scroll: f32,
    settings_scroll: f32,
    fan_strip_scroll: f32,
    scroll_bounds: ScrollBounds,
    last_xform: (i32, i32, f32),
    cursor: (f64, f64),
    hovered: Option<Action>,
    hovered_fan_pt: Option<usize>,
    hovered_fan_slider: Option<bool>,
    hits: HitMap,
}

fn initial_cycle_mode(cfg: &Config) -> DisplayMode {
    if cfg.auto_cycle && !cfg.is_cycle_enabled(cfg.mode) {
        cfg.next_cycle_mode(cfg.mode)
    } else {
        cfg.mode
    }
}

fn format_tx_summary(packet: &[u8; 64], active_len: usize) -> String {
    let hex = format_hex(&packet[..active_len.min(30)]);
    if active_len >= 2 && packet[1] == 0x68 {
        let chk = packet[active_len - 2];
        format!("TX ({active_len}B, chk=0x{chk:02x}): {hex} ...")
    } else {
        format!("TX ({active_len}B): {hex} ...")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FullLayout {
    uw: i32,
    uh: i32,
    scale: f32,
    header_h: i32,
    rail_w: i32,
    footer_h: i32,
    ox: i32,
    oy: i32,
}

impl FullLayout {
    fn compute(uw: usize, uh: usize) -> Self {
        let uw_i = uw as i32;
        let uh_i = uh as i32;
        let scale = (uw as f32 / BASE_W as f32)
            .min(uh as f32 / BASE_H as f32)
            .max(0.25);
        let si = |v: i32| (v as f32 * scale).round() as i32;
        let header_h = si(HEADER_H);
        let rail_w = si(RAIL_W);
        let footer_h = si(FOOTER_H);
        let inner_w = (uw_i - rail_w).max(0);
        let inner_h = (uh_i - header_h - footer_h).max(0);
        let ox = (inner_w - si(BASE_W - RAIL_W)) / 2;
        let oy = (inner_h - si(BASE_H - HEADER_H - FOOTER_H)) / 2;
        Self {
            uw: uw_i,
            uh: uh_i,
            scale,
            header_h,
            rail_w,
            footer_h,
            ox,
            oy,
        }
    }
}

impl App {
    #[allow(clippy::too_many_arguments)]
    fn new(
        mut cfg: Config,
        cfg_path: PathBuf,
        force_demo: bool,
        start_minimized: bool,
        initial_page: Page,
        fans_unlocked_override: bool,
        tray: Option<TrayHandle>,
        instance_guard: Option<SingleInstanceGuard>,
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
            connect_backend(&mut cfg, &devices)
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

        let rgb_cfg_path = RgbConfig::default_path();
        let rgb_cfg = RgbConfig::load_or_default(&rgb_cfg_path);
        let init_rgb_hsv = rgb_to_hsv(rgb_cfg.primary_color);
        let mut rgb_controller = RgbController::new(demo_mode);

        let mut collector = TelemetryCollector::new(demo_mode);
        let mut snap = collector.sample();
        snap.apply_psu_rating(cfg.psu_rated_w);
        let specs = SystemSpecs::collect(demo_mode);
        let fan_states = fan_controller.update(&fan_cfg, snap.cpu_temp_c, &snap.fans, 0.25);
        let init_rgb_temp = match rgb_cfg.temp_source {
            RgbTempSource::Cpu => snap.cpu_temp_c,
            RgbTempSource::Gpu => snap
                .gpus
                .first()
                .map(|g| g.temp_c)
                .unwrap_or(snap.gpu_temp_c),
        };
        let rgb_toml_sig = std::fs::metadata(&rgb_cfg_path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        let next_rgb_tick = rgb_controller.update(&rgb_cfg, init_rgb_temp, cfg.crit_temp_c, false);

        let initial_mode = initial_cycle_mode(&cfg);
        let now = Instant::now();
        let cached_sys_dark = if cfg.theme == Theme::System {
            platform::system_prefers_dark()
        } else {
            true
        };
        let window_visible = !start_minimized || !cfg.show_tray_icon || tray.is_none();

        let mut app = Self {
            window: None,
            context: None,
            surface: None,
            tray,
            instance_guard,
            window_visible,
            text: TextRenderer::load_system_font(),
            cfg,
            cfg_path,
            fan_cfg,
            fan_cfg_path,
            fans_session_unlock_override: fans_unlocked_override,
            fan_controller,
            fan_states,
            rgb_cfg,
            rgb_cfg_path,
            rgb_controller,
            rgb_edit_secondary: false,
            rgb_advanced_tab: false,
            rgb_hue: init_rgb_hsv.0,
            rgb_sat: init_rgb_hsv.1,
            rgb_val: init_rgb_hsv.2,
            rgb_fav_cursor: 0,
            rgb_editing_hex: false,
            rgb_hex_buf: String::new(),
            rgb_selected_stop: 0,
            rgb_saved_mcu_until: None,
            rgb_toml_sig,
            next_rgb_tick,
            last_rgb_ui_redraw: now,
            last_rgb_drag_push: now.checked_sub(Duration::from_millis(50)).unwrap_or(now),
            ctrl_held: false,
            pawnio_setup: if demo_mode {
                PawnIoSetupState::NotApplicable
            } else {
                detect_pawnio_setup()
            },
            pawnio_setup_pending: false,
            last_pawnio_check: now,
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
            drag_dirty: false,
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
            last_daemon_poll: now,
            last_fan_tick: now,
            next_tick: now + Duration::from_millis(250),
            last_packet: [0u8; 64],
            last_active_len: 42,
            last_surface_size: None,
            cached_sys_dark,
            last_theme_check: now,
            saved_until: None,
            copied_until: None,
            updater: UpdateManager::new(),
            pending_update_restart: false,
            log_tail_cache: String::new(),
            log_tail_sig: None,
            storage_scroll: 0.0,
            specs_scroll: 0.0,
            devices_scroll: 0.0,
            settings_scroll: 0.0,
            fan_strip_scroll: 0.0,
            scroll_bounds: ScrollBounds::default(),
            last_xform: (0, 0, 1.0),
            cursor: (-1.0, -1.0),
            hovered: None,
            hovered_fan_pt: None,
            hovered_fan_slider: None,
            hits: HitMap::default(),
        };
        if initial_page == Page::Settings {
            app.refresh_log_tail();
        }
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
        format_tx_summary(&self.last_packet, self.last_active_len)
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
        if !self.demo_mode && matches!(self.conn, ConnectionMode::Daemon) {
            let cmd = format!(
                "SET screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={} fan_sensor={} psu_rated_w={} hide_to_tray={} show_tray_icon={} high_priority={} warn_temp_c={} crit_temp_c={} blank_on_sleep={} blank_on_lock={} blank_on_exit={} cycle_cpu={} cycle_gpu={} cycle_psu={} hotkeys_enabled={}",
                u8::from(self.cfg.screen_on),
                self.cfg.mode.as_str(),
                u8::from(self.cfg.auto_cycle),
                self.cfg.unit.as_str(),
                self.cfg.rotate_interval.secs(),
                self.cfg.poll_ms,
                encode_ipc_value(&self.cfg.fan_sensor),
                self.cfg.psu_rated_w,
                u8::from(self.cfg.hide_to_tray),
                u8::from(self.cfg.show_tray_icon),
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
            match ipc::send_command(&cmd) {
                Some(reply) if reply.trim_start().starts_with("OK ") => {}
                Some(reply) => {
                    logger::log_warn(&format!("deeprustd IPC rejected SET: {}", reply.trim()));
                }
                None => {
                    logger::log_warn("deeprustd IPC disconnected, reconnecting");
                    let (c, _) = connect_backend(&mut self.cfg, &self.devices);
                    self.conn = c;
                    self.last_daemon_poll = Instant::now();
                }
            }
        }
    }

    fn poll_daemon_if_active(&mut self, now: Instant) {
        if self.demo_mode || !matches!(self.conn, ConnectionMode::Daemon) {
            return;
        }
        if now.saturating_duration_since(self.last_daemon_poll) < Duration::from_secs(2) {
            return;
        }
        self.last_daemon_poll = now;
        match ipc::send_command("GET") {
            Some(reply) if reply.trim_start().starts_with("OK ") => {
                if apply_ipc_state_reply(&mut self.cfg, &reply) {
                    if !self.cfg.auto_cycle || !self.cfg.is_cycle_enabled(self.cycle_mode) {
                        self.cycle_mode = initial_cycle_mode(&self.cfg);
                        self.alt_phase = false;
                    }
                    platform::apply_priority(self.cfg.high_priority);
                    if let Some(ref tray) = self.tray {
                        tray.set_hotkeys_enabled(self.cfg.hotkeys_enabled);
                        tray.set_icon_visible(self.cfg.show_tray_icon);
                    }
                    self.snap.apply_psu_rating(self.cfg.psu_rated_w);
                }
            }
            _ => {
                logger::log_warn("deeprustd IPC lost during periodic refresh");
                self.conn = ConnectionMode::None("daemon disconnected".to_string());
                self.last_reconnect = now;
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
        let (c, _) = connect_backend(&mut self.cfg, &self.devices);
        match &c {
            ConnectionMode::Daemon => {
                logger::log_info("reconnected to deeprustd via IPC");
                self.conn = c;
                self.last_daemon_poll = Instant::now();
                self.cycle_mode = initial_cycle_mode(&self.cfg);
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
            let level = if self.cfg.always_on_top {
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
                win.set_maximized(false);
                win.set_min_inner_size(Some(LogicalSize::new(COMPACT_MIN_W, COMPACT_MIN_H)));
                let _ =
                    win.request_inner_size(LogicalSize::new(COMPACT_W as f64, COMPACT_H as f64));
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
        let path = logger::log_path();
        let sig = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        if sig == self.log_tail_sig && self.log_tail_sig.is_some() {
            return;
        }
        self.log_tail_sig = sig;
        self.log_tail_cache = if sig.is_some() {
            logger::read_tail(4)
        } else {
            String::new()
        };
    }

    fn has_visible_cjk_dynamic_text(&self) -> bool {
        let any_cjk = |s: &str| s.chars().any(render::is_cjk_char);
        any_cjk(&self.snap.cpu_name)
            || self.snap.gpus.iter().any(|g| any_cjk(&g.name))
            || self.snap.disks.iter().any(|d| any_cjk(&d.label))
            || any_cjk(&self.specs.device_name)
            || any_cjk(&self.specs.os_name)
            || any_cjk(&self.specs.cpu_name)
            || any_cjk(&self.specs.motherboard)
            || self.specs.gpus.iter().any(|g| any_cjk(g))
            || self.specs.memory_modules.iter().any(|m| any_cjk(m))
            || self.specs.storage_drives.iter().any(|d| any_cjk(d))
            || self.fan_cfg.channels.iter().any(|c| any_cjk(&c.name))
            || any_cjk(&self.log_tail_cache)
            || self.devices.iter().any(|d| any_cjk(d.display_name()))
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
        self.poll_daemon_if_active(now);
        self.try_reconnect();
        let _ = self.updater.poll();
        if self.cfg.auto_update && !self.demo_mode && self.updater.should_auto_check(now) {
            self.updater.start_check(env!("CARGO_PKG_VERSION"), true);
        }

        if !self.demo_mode
            && !self.fan_controller.status().available
            && now.saturating_duration_since(self.last_pawnio_check) >= Duration::from_secs(2)
        {
            self.last_pawnio_check = now;
            let next_setup = detect_pawnio_setup();
            let became_ready = next_setup == PawnIoSetupState::Ready
                && (self.pawnio_setup != PawnIoSetupState::Ready || self.pawnio_setup_pending);
            self.pawnio_setup = next_setup;
            if became_ready {
                self.pawnio_setup_pending = false;
                logger::log_info("PawnIO setup completed; re-initializing sensors and fan control");
                self.fan_controller = FanController::new(false);
                self.collector = TelemetryCollector::new(false);
                self.specs = SystemSpecs::collect(false);
            }
        }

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
        self.fan_states = self.fan_controller.update(
            &self.fan_cfg,
            self.snap.cpu_temp_c,
            &self.snap.fans,
            dt_secs,
        );
        self.tick_rgb(false);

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
        if let Some(until) = self.rgb_saved_mcu_until {
            if now >= until {
                self.rgb_saved_mcu_until = None;
            }
        }
        // Hot-reload rgb.toml if changed externally via CLI or MCP.
        if !self.demo_mode {
            if let Ok(meta) = std::fs::metadata(&self.rgb_cfg_path) {
                let sig = Some((meta.len(), meta.modified().ok()));
                if sig != self.rgb_toml_sig {
                    self.rgb_toml_sig = sig;
                    self.rgb_cfg = RgbConfig::load_or_default(&self.rgb_cfg_path);
                    self.sync_rgb_hsv_from_current();
                    self.tick_rgb(true);
                }
            }
        }
        if self.rgb_cfg.sync_accent {
            let accent_u32 = Palette::for_theme(self.cfg.theme, self.cached_sys_dark).accent;
            let accent_rgb = [
                ((accent_u32 >> 16) & 0xFF) as u8,
                ((accent_u32 >> 8) & 0xFF) as u8,
                (accent_u32 & 0xFF) as u8,
            ];
            if self.rgb_cfg.primary_color != accent_rgb {
                self.rgb_cfg.primary_color = accent_rgb;
                self.sync_rgb_hsv_from_current();
                self.tick_rgb(true);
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
                self.cycle_mode = initial_cycle_mode(&self.cfg);
                self.alt_phase = false;
                self.last_rotate = Instant::now();
                logger::log_info(&format!(
                    "hotkey: cycle mode -> {} (auto={})",
                    self.cfg.mode.as_str(),
                    self.cfg.auto_cycle
                ));
                self.auto_save_config();
                self.notify_daemon_if_active();
                self.push_packet();
                self.request_redraw();
            }
            TrayEvent::ToggleAuto => {
                logger::log_info("tray: toggle auto cycle");
                self.handle_action(Action::ToggleAutoCycle);
            }
            TrayEvent::ToggleRgb => {
                logger::log_info("hotkey/tray: toggle RGB");
                self.handle_action(Action::RgbToggleEnabled);
            }
            TrayEvent::CycleRgbScene => {
                let next = self.rgb_cfg.active_scene.unwrap_or(RgbSceneId::Work).next();
                logger::log_info(&format!("hotkey/tray: RGB scene -> {}", next.as_str()));
                self.handle_action(Action::RgbApplyScene(next));
            }
            TrayEvent::SystemSleep => {
                self.suppressed_by_sleep = true;
                logger::log_info("power event: system sleep");
                self.tick_rgb(true);
                self.push_packet();
                self.request_redraw();
            }
            TrayEvent::SystemWake => {
                self.suppressed_by_sleep = false;
                logger::log_info("power event: system wake");
                self.tick_rgb(true);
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
            TrayEvent::SystemShutdown | TrayEvent::Quit => self.quit_cleanly(event_loop),
        }
    }

    fn quit_cleanly(&mut self, event_loop: &ActiveEventLoop) {
        logger::log_info("gui exiting");
        // Critical safety invariant: always restore motherboard/BIOS fan control before exit!
        self.fan_controller.restore_motherboard_control();
        if self.rgb_cfg.off_on_exit && !self.demo_mode {
            self.rgb_controller.turn_off();
        }
        if self.cfg.blank_on_exit && !self.demo_mode {
            if let ConnectionMode::Direct(ref mut dev) = self.conn {
                let _ = dev.write_report(&build_close_report(dev.info.protocol));
            }
        }
        if self.pending_update_restart {
            self.pending_update_restart = false;
            if let Err(e) = self.updater.apply_staged(true, !self.window_visible) {
                logger::log_warn(&format!("updater: failed to apply update on restart: {e}"));
                let url = self
                    .updater
                    .available_release_url()
                    .unwrap_or(GITHUB_RELEASES_URL)
                    .to_string();
                let _ = platform::open_path_in_os(Path::new(&url));
            }
        } else if self.cfg.auto_update && !self.demo_mode && self.updater.staged_update().is_some()
        {
            let is_dev = std::env::current_exe()
                .map(|p| is_dev_build_path(&p))
                .unwrap_or(false);
            if !is_dev {
                if let Err(e) = self.updater.apply_staged(false, false) {
                    logger::log_warn(&format!("updater: failed to auto-apply on exit: {e}"));
                }
            }
        }
        let _ = self.tray.take();
        event_loop.exit();
    }

    fn rescan_devices(&mut self) {
        self.devices = list_devices();
        if self.devices.is_empty() {
            self.selected_dev_idx = 0;
            if !self.demo_mode {
                self.conn = ConnectionMode::None("no device found".to_string());
            }
            logger::log_warn("rescan: no USB HID devices found");
        } else {
            self.selected_dev_idx = if !self.cfg.device_serial.is_empty() {
                self.devices
                    .iter()
                    .position(|d| d.serial == self.cfg.device_serial)
                    .unwrap_or_else(|| self.selected_dev_idx.min(self.devices.len() - 1))
            } else {
                self.selected_dev_idx.min(self.devices.len() - 1)
            };
            if !self.demo_mode {
                let (c, _) = connect_backend(&mut self.cfg, &self.devices);
                self.conn = c;
                self.last_daemon_poll = Instant::now();
            }
        }
    }

    fn handle_action(&mut self, action: Action) {
        if let Some(editing_idx) = self.editing_fan {
            let same_fan_rename =
                matches!(action, Action::StartRenameFan(idx) if idx == editing_idx);
            if !same_fan_rename {
                self.commit_fan_rename();
            }
        }
        let mut sync_hw = false;
        let mut save_cfg = false;

        match action {
            Action::SelectPage(page) => {
                self.active_page = page;
                self.hovered = None;
                self.hovered_fan_pt = None;
                self.hovered_fan_slider = None;
                if page == Page::Settings {
                    self.refresh_log_tail();
                }
            }
            Action::OpenDeviceDetail(idx) => {
                if !self.demo_mode && idx < self.devices.len() {
                    self.selected_dev_idx = idx;
                    self.cfg.device_serial = self.devices[idx].serial.clone();
                    let (c, _) = connect_backend(&mut self.cfg, &self.devices);
                    self.conn = c;
                    self.last_daemon_poll = Instant::now();
                    save_cfg = true;
                    sync_hw = true;
                }
                self.active_page = Page::DeviceDetail;
                self.hovered = None;
                self.hovered_fan_pt = None;
                self.hovered_fan_slider = None;
            }
            Action::RescanDevices => {
                self.rescan_devices();
                sync_hw = true;
            }
            Action::CycleDevice => {
                if self.demo_mode {
                    return;
                }
                self.devices = list_devices();
                if self.devices.is_empty() {
                    self.selected_dev_idx = 0;
                    self.conn = ConnectionMode::None("no device found".to_string());
                    logger::log_warn("rescan: no USB HID devices found");
                } else {
                    self.selected_dev_idx = (self.selected_dev_idx + 1) % self.devices.len();
                    self.cfg.device_serial = self.devices[self.selected_dev_idx].serial.clone();
                    let (c, _) = connect_backend(&mut self.cfg, &self.devices);
                    self.conn = c;
                    self.last_daemon_poll = Instant::now();
                    save_cfg = true;
                }
                sync_hw = true;
            }
            Action::CycleTheme => {
                self.cfg.theme = self.cfg.theme.toggled();
                if self.cfg.theme == Theme::System {
                    self.cached_sys_dark = platform::system_prefers_dark();
                    self.last_theme_check = Instant::now();
                }
                save_cfg = true;
            }
            Action::ToggleCompact => {
                self.cfg.compact_mode = !self.cfg.compact_mode;
                self.hovered = None;
                self.hovered_fan_pt = None;
                self.hovered_fan_slider = None;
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
                self.cycle_mode =
                    if self.cfg.auto_cycle && !self.cfg.is_cycle_enabled(self.cfg.mode) {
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
                self.hovered_fan_pt = None;
                self.hovered_fan_slider = None;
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
            Action::RgbToggleEnabled => {
                self.rgb_cfg.enabled = !self.rgb_cfg.enabled;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbRescan => {
                self.rgb_controller.rescan();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbSaveMcu => {
                match self.rgb_controller.save_to_mcu(&self.rgb_cfg) {
                    Ok(()) => {
                        self.rgb_saved_mcu_until = Some(Instant::now() + Duration::from_secs(2));
                        logger::log_info("rgb: committed current state to RGB controller MCU");
                    }
                    Err(e) => logger::log_warn(&format!("rgb: save_to_mcu failed: {e}")),
                }
                self.request_redraw();
                return;
            }
            Action::RgbSetSubTab(adv) => {
                self.rgb_advanced_tab = adv;
                self.drag_state = None;
                self.sync_rgb_hsv_from_current();
                self.request_redraw();
                return;
            }
            Action::RgbApplyScene(scene) => {
                self.rgb_cfg.apply_scene(scene);
                self.sync_rgb_hsv_from_current();
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbSaveActiveScene => {
                let sc = self.rgb_cfg.active_scene.unwrap_or(RgbSceneId::Work);
                self.rgb_cfg.save_current_to_scene(sc);
                self.save_rgb_config();
                self.request_redraw();
                return;
            }
            Action::RgbSetMode(mode) => {
                self.rgb_cfg.mode = mode;
                self.rgb_cfg.enabled = mode != RgbMode::Off;
                self.rgb_cfg.active_scene = None;
                if !mode.uses_secondary_color() {
                    self.rgb_edit_secondary = false;
                }
                self.sync_rgb_hsv_from_current();
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbSelectColorSlot(secondary) => {
                self.rgb_edit_secondary = secondary;
                self.sync_rgb_hsv_from_current();
                self.request_redraw();
                return;
            }
            Action::RgbSetPresetColor(rgb) => {
                self.apply_edited_rgb_color(rgb);
                return;
            }
            Action::RgbApplyFavorite(idx) => {
                if let Some(&c) = self.rgb_cfg.favorites.get(idx) {
                    self.apply_edited_rgb_color(c);
                }
                return;
            }
            Action::RgbAddFavorite => {
                let cur = self.current_edited_rgb_color();
                if !self.rgb_cfg.favorites.contains(&cur) {
                    let idx = self.rgb_fav_cursor % FAVORITE_COUNT;
                    self.rgb_cfg.favorites[idx] = cur;
                    self.rgb_fav_cursor = (idx + 1) % FAVORITE_COUNT;
                    self.save_rgb_config();
                }
                self.request_redraw();
                return;
            }
            Action::RgbPasteHex => {
                if let Some(txt) = platform::read_from_clipboard() {
                    let cleaned = txt.trim();
                    if let Some(rgb) = parse_hex_color(cleaned) {
                        self.rgb_editing_hex = false;
                        self.rgb_hex_buf.clear();
                        self.apply_edited_rgb_color(rgb);
                        return;
                    }
                }
                self.request_redraw();
                return;
            }
            Action::RgbCopyHex => {
                let hex = format_hex_color(self.current_edited_rgb_color());
                let _ = platform::copy_to_clipboard(&hex);
                self.copied_until = Some(Instant::now() + Duration::from_secs(2));
                self.request_redraw();
                return;
            }
            Action::RgbHintBrightness | Action::RgbHintSpeed => {
                return;
            }
            Action::RgbSelectTempStop(idx) => {
                self.rgb_selected_stop = idx.min(3);
                self.sync_rgb_hsv_from_current();
                self.request_redraw();
                return;
            }
            Action::RgbAdjustTempStop(delta) => {
                let i = self.rgb_selected_stop.min(3);
                let min_t = if i == 0 {
                    20
                } else {
                    self.rgb_cfg.temp_stops[i - 1].0.saturating_add(2)
                };
                let max_t = if i >= 3 {
                    110
                } else {
                    self.rgb_cfg.temp_stops[i + 1].0.saturating_sub(2)
                };
                let next_t = (self.rgb_cfg.temp_stops[i].0 as i16 + delta as i16)
                    .clamp(min_t as i16, max_t as i16) as u8;
                self.rgb_cfg.temp_stops[i].0 = next_t;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbResetTempStops => {
                self.rgb_cfg.temp_stops = DEFAULT_TEMP_STOPS;
                self.sync_rgb_hsv_from_current();
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbStartEditHex => {
                let cur = self.current_edited_rgb_color();
                self.rgb_editing_hex = true;
                self.rgb_hex_buf = format_hex_color(cur);
                self.request_redraw();
                return;
            }
            Action::RgbToggleNight => {
                self.rgb_cfg.night_enabled = !self.rgb_cfg.night_enabled;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbCycleNightHours => {
                const RANGES: [(u8, u8); 4] = [(23, 7), (22, 7), (21, 8), (0, 6)];
                let cur = (self.rgb_cfg.night_start_hour, self.rgb_cfg.night_end_hour);
                let next = match RANGES.iter().position(|&p| p == cur) {
                    Some(i) => RANGES[(i + 1) % RANGES.len()],
                    None => RANGES[0],
                };
                self.rgb_cfg.night_start_hour = next.0;
                self.rgb_cfg.night_end_hour = next.1;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbCycleNightBright => {
                const LEVELS: [u8; 5] = [10, 15, 25, 35, 50];
                let next = match LEVELS
                    .iter()
                    .position(|&v| v == self.rgb_cfg.night_brightness)
                {
                    Some(i) => LEVELS[(i + 1) % LEVELS.len()],
                    None => 25,
                };
                self.rgb_cfg.night_brightness = next;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbToggleSyncAccent => {
                self.rgb_cfg.sync_accent = !self.rgb_cfg.sync_accent;
                if self.rgb_cfg.sync_accent {
                    let accent_u32 =
                        Palette::for_theme(self.cfg.theme, self.cached_sys_dark).accent;
                    self.rgb_cfg.primary_color = [
                        ((accent_u32 >> 16) & 0xFF) as u8,
                        ((accent_u32 >> 8) & 0xFF) as u8,
                        (accent_u32 & 0xFF) as u8,
                    ];
                    self.sync_rgb_hsv_from_current();
                }
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbToggleCritFlash => {
                self.rgb_cfg.crit_alert_flash = !self.rgb_cfg.crit_alert_flash;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbSetReverse(rev) => {
                self.rgb_cfg.reverse = rev;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbSetChannel(ch) => {
                self.rgb_cfg.target_channel = ch;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbAdjustLedCount(delta) => {
                let next = (self.rgb_cfg.led_count as i16 + delta as i16)
                    .clamp(1, MAX_CONFIG_LEDS as i16) as u8;
                if next != self.rgb_cfg.led_count {
                    self.rgb_cfg.led_count = next;
                    self.save_rgb_config();
                    self.tick_rgb(true);
                    self.request_redraw();
                }
                return;
            }
            Action::RgbSetTempSource(src) => {
                self.rgb_cfg.temp_source = src;
                self.save_rgb_config();
                self.tick_rgb(true);
                self.request_redraw();
                return;
            }
            Action::RgbToggleOffSleep => {
                self.rgb_cfg.off_on_sleep = !self.rgb_cfg.off_on_sleep;
                self.save_rgb_config();
                self.request_redraw();
                return;
            }
            Action::RgbToggleOffExit => {
                self.rgb_cfg.off_on_exit = !self.rgb_cfg.off_on_exit;
                self.save_rgb_config();
                self.request_redraw();
                return;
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
            Action::ToggleTrayIcon => {
                self.cfg.show_tray_icon = !self.cfg.show_tray_icon;
                if let Some(ref tray) = self.tray {
                    tray.set_icon_visible(self.cfg.show_tray_icon);
                }
                logger::log_info(&format!("tray icon visible -> {}", self.cfg.show_tray_icon));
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
                if theme == Theme::System {
                    self.cached_sys_dark = platform::system_prefers_dark();
                    self.last_theme_check = Instant::now();
                }
                save_cfg = true;
            }
            Action::SetLanguage(lang) => {
                let prev_resolved = resolve_lang(self.cfg.language);
                self.cfg.language = lang;
                let next_resolved = resolve_lang(lang);
                platform::update_tray_labels(tray_labels_for(next_resolved));
                if prev_resolved == ResolvedLang::Zh
                    && next_resolved != ResolvedLang::Zh
                    && !self.has_visible_cjk_dynamic_text()
                {
                    self.text.unload_cjk_if_unused();
                }
                save_cfg = true;
            }
            Action::ToggleDemo => {
                self.demo_mode = !self.demo_mode;
                self.fan_controller.restore_motherboard_control();
                self.fan_controller = FanController::new(self.demo_mode);
                self.pawnio_setup = if self.demo_mode {
                    PawnIoSetupState::NotApplicable
                } else {
                    detect_pawnio_setup()
                };
                self.pawnio_setup_pending = false;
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
                if self.demo_mode {
                    self.conn = ConnectionMode::None("demo mode".to_string());
                } else {
                    self.devices = list_devices();
                    let (c, _) = connect_backend(&mut self.cfg, &self.devices);
                    self.conn = c;
                    self.last_daemon_poll = Instant::now();
                }
                self.rgb_controller = RgbController::new(self.demo_mode);
                self.tick_rgb(true);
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
            Action::ToggleAutoUpdate => {
                self.cfg.auto_update = !self.cfg.auto_update;
                logger::log_info(&format!("auto update -> {}", self.cfg.auto_update));
                if self.cfg.auto_update && !self.demo_mode {
                    self.updater.schedule_soon();
                }
                save_cfg = true;
            }
            Action::CheckUpdates => {
                if !self.updater.is_busy() {
                    self.updater.start_check(env!("CARGO_PKG_VERSION"), true);
                }
            }
            Action::ApplyUpdate => {
                if self.updater.staged_update().is_some() {
                    self.pending_update_restart = true;
                }
            }
            Action::OpenUpdateUrl => {
                let url = self
                    .updater
                    .available_release_url()
                    .unwrap_or(GITHUB_RELEASES_URL)
                    .to_string();
                let _ = platform::open_path_in_os(Path::new(&url));
            }
            #[cfg(target_os = "windows")]
            Action::RunAsAdmin => {
                let mut args = format_relaunch_args(std::env::args().skip(1));
                if !args.is_empty() {
                    args.push(' ');
                }
                args.push_str("--wait-instance");
                if platform::relaunch_elevated(&args) {
                    logger::log_info("relaunched elevated");
                    self.fan_controller.restore_motherboard_control();
                    self.updater = UpdateManager::new();
                    let _ = self.tray.take();
                    let _ = self.instance_guard.take();
                    std::process::exit(0);
                }
            }
            #[cfg(target_os = "windows")]
            Action::InstallPawnIo => {
                if platform::install_pawnio_elevated(true) {
                    logger::log_info("launched elevated PawnIO driver + modules installer");
                    self.pawnio_setup_pending = true;
                    self.last_pawnio_check = Instant::now();
                }
            }
            #[cfg(target_os = "windows")]
            Action::InstallPawnIoModules => {
                if platform::install_pawnio_elevated(false) {
                    logger::log_info("launched elevated PawnIO modules installer");
                    self.pawnio_setup_pending = true;
                    self.last_pawnio_check = Instant::now();
                }
            }
            #[cfg(target_os = "windows")]
            Action::MigratePawnIo => {
                if platform::is_elevated() {
                    match deeprust_core::fan_control::migrate_legacy_pawnio_modules() {
                        Ok(n) => {
                            logger::log_info(&format!(
                                "migrated {n} legacy PawnIO module(s) into Program Files"
                            ));
                            self.pawnio_setup = detect_pawnio_setup();
                            self.pawnio_setup_pending = false;
                            self.fan_controller = FanController::new(false);
                            self.collector = TelemetryCollector::new(false);
                            self.specs = SystemSpecs::collect(false);
                            self.fan_states = self.fan_controller.update(
                                &self.fan_cfg,
                                self.snap.cpu_temp_c,
                                &self.snap.fans,
                                0.25,
                            );
                        }
                        Err(e) => {
                            logger::log_warn(&format!("legacy PawnIO migration failed: {e}"));
                        }
                    }
                } else if platform::launch_migrate_pawnio_elevated() {
                    logger::log_info("launched elevated legacy PawnIO module migration");
                    self.pawnio_setup_pending = true;
                    self.last_pawnio_check = Instant::now();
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

    fn rgb_temp_c(&self) -> f32 {
        match self.rgb_cfg.temp_source {
            RgbTempSource::Cpu => self.snap.cpu_temp_c,
            RgbTempSource::Gpu => self
                .snap
                .gpus
                .get(self.selected_gpu_idx)
                .or_else(|| self.snap.gpus.first())
                .map(|g| g.temp_c)
                .unwrap_or(self.snap.gpu_temp_c),
        }
    }

    fn current_edited_rgb_color(&self) -> [u8; 3] {
        if self.rgb_cfg.effective_mode() == RgbMode::TempReactive {
            self.rgb_cfg.temp_stops[self.rgb_selected_stop.min(3)].1
        } else if self.rgb_edit_secondary {
            self.rgb_cfg.secondary_color
        } else {
            self.rgb_cfg.primary_color
        }
    }

    fn sync_rgb_hsv_from_current(&mut self) {
        let cur = self.current_edited_rgb_color();
        let (h, s, v) = rgb_to_hsv(cur);
        // Preserve previous Hue when saturation or value hits 0 (grayscale) so picker doesn't jump to red!
        if s > 0.01 && v > 0.01 {
            self.rgb_hue = h;
        }
        self.rgb_sat = s;
        self.rgb_val = v;
    }

    fn apply_edited_rgb_color(&mut self, rgb: [u8; 3]) {
        if self.rgb_cfg.effective_mode() == RgbMode::TempReactive {
            self.rgb_cfg.temp_stops[self.rgb_selected_stop.min(3)].1 = rgb;
        } else if self.rgb_edit_secondary {
            self.rgb_cfg.secondary_color = rgb;
            self.rgb_cfg.active_scene = None;
        } else {
            self.rgb_cfg.primary_color = rgb;
            self.rgb_cfg.sync_accent = false;
            self.rgb_cfg.active_scene = None;
        }
        self.sync_rgb_hsv_from_current();
        self.save_rgb_config();
        self.tick_rgb(true);
        self.request_redraw();
    }

    fn commit_rgb_hex_edit(&mut self) {
        if let Some(rgb) = parse_hex_color(&self.rgb_hex_buf) {
            self.apply_edited_rgb_color(rgb);
        }
        self.rgb_editing_hex = false;
        self.rgb_hex_buf.clear();
    }

    fn tick_rgb(&mut self, force: bool) {
        let temp_c = self.rgb_temp_c();
        if force {
            self.rgb_controller.invalidate_cache();
        }
        self.next_rgb_tick = self.rgb_controller.update(
            &self.rgb_cfg,
            temp_c,
            self.cfg.crit_temp_c,
            self.suppressed_by_sleep,
        );
    }

    fn save_rgb_config(&mut self) {
        if self.demo_mode {
            return;
        }
        if let Err(e) = self.rgb_cfg.save(&self.rgb_cfg_path) {
            logger::log_warn(&format!(
                "failed to save RGB config {}: {e}",
                self.rgb_cfg_path.display()
            ));
        } else {
            self.rgb_toml_sig = std::fs::metadata(&self.rgb_cfg_path)
                .ok()
                .map(|m| (m.len(), m.modified().ok()));
        }
    }

    fn apply_drag(&mut self, px: f32, py: f32) {
        let Some(drag) = self.drag_state else {
            return;
        };
        let (ox, oy, scale) = self.last_xform;
        if let DragState::Rgb(slider) = drag {
            let mut changed = false;
            match slider {
                RgbSlider::SvSquare => {
                    let (s, v) = screen_to_sv(px, py, ox, oy, scale);
                    self.rgb_sat = s;
                    self.rgb_val = v;
                    let rgb = hsv_to_rgb(self.rgb_hue, s, v);
                    let slot = if self.rgb_cfg.effective_mode() == RgbMode::TempReactive {
                        &mut self.rgb_cfg.temp_stops[self.rgb_selected_stop.min(3)].1
                    } else if self.rgb_edit_secondary {
                        self.rgb_cfg.active_scene = None;
                        &mut self.rgb_cfg.secondary_color
                    } else {
                        self.rgb_cfg.sync_accent = false;
                        self.rgb_cfg.active_scene = None;
                        &mut self.rgb_cfg.primary_color
                    };
                    if *slot != rgb {
                        *slot = rgb;
                        changed = true;
                    }
                }
                RgbSlider::HueBar => {
                    let h = screen_to_hue(py, oy, scale);
                    self.rgb_hue = h;
                    let rgb = hsv_to_rgb(h, self.rgb_sat.max(0.02), self.rgb_val.max(0.05));
                    let slot = if self.rgb_cfg.effective_mode() == RgbMode::TempReactive {
                        &mut self.rgb_cfg.temp_stops[self.rgb_selected_stop.min(3)].1
                    } else if self.rgb_edit_secondary {
                        self.rgb_cfg.active_scene = None;
                        &mut self.rgb_cfg.secondary_color
                    } else {
                        self.rgb_cfg.sync_accent = false;
                        self.rgb_cfg.active_scene = None;
                        &mut self.rgb_cfg.primary_color
                    };
                    if *slot != rgb {
                        *slot = rgb;
                        changed = true;
                    }
                }
                RgbSlider::Red | RgbSlider::Green | RgbSlider::Blue => {
                    let frac = screen_x_to_rgb_frac(
                        px,
                        ox,
                        scale,
                        RGB_COLOR_SLIDER_X0,
                        RGB_COLOR_SLIDER_X1,
                    );
                    let v = (frac * 255.0).round().clamp(0.0, 255.0) as u8;
                    let idx = match slider {
                        RgbSlider::Red => 0,
                        RgbSlider::Green => 1,
                        _ => 2,
                    };
                    let mut new_rgb = self.current_edited_rgb_color();
                    if new_rgb[idx] != v {
                        new_rgb[idx] = v;
                        if self.rgb_cfg.effective_mode() == RgbMode::TempReactive {
                            self.rgb_cfg.temp_stops[self.rgb_selected_stop.min(3)].1 = new_rgb;
                        } else if self.rgb_edit_secondary {
                            self.rgb_cfg.secondary_color = new_rgb;
                            self.rgb_cfg.active_scene = None;
                        } else {
                            self.rgb_cfg.primary_color = new_rgb;
                            self.rgb_cfg.sync_accent = false;
                            self.rgb_cfg.active_scene = None;
                        }
                        self.sync_rgb_hsv_from_current();
                        changed = true;
                    }
                }
                RgbSlider::Brightness => {
                    let frac =
                        screen_x_to_rgb_frac(px, ox, scale, RGB_BR_SLIDER_X0, RGB_BR_SLIDER_X1);
                    let v = (frac * 100.0).round().clamp(0.0, 100.0) as u8;
                    if self.rgb_cfg.brightness != v {
                        self.rgb_cfg.brightness = v;
                        changed = true;
                    }
                }
                RgbSlider::Speed => {
                    let frac =
                        screen_x_to_rgb_frac(px, ox, scale, RGB_SP_SLIDER_X0, RGB_SP_SLIDER_X1);
                    let v = (1.0 + frac * 9.0).round().clamp(1.0, 10.0) as u8;
                    if self.rgb_cfg.speed != v {
                        self.rgb_cfg.speed = v;
                        changed = true;
                    }
                }
            }
            if changed {
                self.drag_dirty = true;
                let now = Instant::now();
                if now.saturating_duration_since(self.last_rgb_drag_push)
                    >= Duration::from_millis(50)
                {
                    self.last_rgb_drag_push = now;
                    self.tick_rgb(true);
                }
                self.request_redraw();
            }
            return;
        }
        let Some(ch) = self.fan_cfg.channels.get_mut(self.selected_fan_idx) else {
            return;
        };
        let mut changed = false;
        match drag {
            DragState::CurvePoint(pt_idx) => {
                let mut curve = ch.active_curve();
                let candidate = screen_to_curve_point(px, py, ox, oy, scale);
                let clamped = clamp_curve_point_ordered(&curve, pt_idx, candidate);
                if clamped != curve[pt_idx] {
                    curve[pt_idx] = clamped;
                    ch.custom_curve = curve;
                    ch.preset = FanPreset::Custom;
                    ch.synced = false;
                    changed = true;
                }
            }
            DragState::SliderRampUp => {
                let next_step = screen_x_to_step(px, ox, scale);
                if next_step != ch.ramp_up {
                    ch.ramp_up = next_step;
                    ch.synced = false;
                    changed = true;
                }
            }
            DragState::SliderRampDown => {
                let next_step = screen_x_to_step(px, ox, scale);
                if next_step != ch.ramp_down {
                    ch.ramp_down = next_step;
                    ch.synced = false;
                    changed = true;
                }
            }
            DragState::Rgb(_) => {}
        }
        if changed {
            self.drag_dirty = true;
            self.fan_states = self.fan_controller.update(
                &self.fan_cfg,
                self.snap.cpu_temp_c,
                &self.snap.fans,
                0.1,
            );
            self.request_redraw();
        }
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
        if self.last_surface_size != Some((w.get(), h.get())) {
            if let Err(e) = surface.resize(w, h) {
                logger::log_warn(&format!("surface.resize({w}x{h}) failed: {e}"));
                self.surface = Some(surface);
                return;
            }
            self.last_surface_size = Some((w.get(), h.get()));
        }
        if let Ok(mut buffer) = surface.buffer_mut() {
            let uw = w.get() as usize;
            let uh = h.get() as usize;
            if uw.checked_mul(uh).is_some_and(|n| buffer.len() >= n) {
                let sys_dark = if self.cfg.theme == Theme::System {
                    if self.last_theme_check.elapsed() >= Duration::from_secs(2) {
                        self.cached_sys_dark = platform::system_prefers_dark();
                        self.last_theme_check = Instant::now();
                    }
                    self.cached_sys_dark
                } else {
                    self.cached_sys_dark
                };
                let p = Palette::for_theme(self.cfg.theme, sys_dark);
                let mut fb = Canvas::new(&mut buffer, uw, uh);
                fb.clear(p.bg);
                self.hits.clear();

                if compact {
                    let scale = (uw as f32 / logical_w as f32)
                        .min(uh as f32 / logical_h as f32)
                        .max(0.25);
                    let si = |v: i32| (v as f32 * scale).round() as i32;
                    let sf = |v: f32| v * scale;
                    let ox = ((uw as i32) - si(logical_w)) / 2;
                    let oy = ((uh as i32) - si(logical_h)) / 2;
                    self.last_xform = (ox, oy, scale);
                    let r = |x: i32, y: i32, rw: i32, rh: i32| {
                        Rect::new(ox + si(x), oy + si(y), si(rw), si(rh))
                    };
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
                    let layout = FullLayout::compute(uw, uh);
                    let si = |v: i32| (v as f32 * layout.scale).round() as i32;
                    let sf = |v: f32| v * layout.scale;
                    self.last_xform = (layout.ox, layout.oy, layout.scale);
                    let r = |x: i32, y: i32, rw: i32, rh: i32| {
                        Rect::new(layout.ox + si(x), layout.oy + si(y), si(rw), si(rh))
                    };
                    self.render_full(
                        &mut fb,
                        layout,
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
            }
        }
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
        let pin_active = self.cfg.always_on_top;
        views::draw_chip_action(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            fb,
            r(178, 12, 70, 28),
            if pin_active { s.btn_pinned } else { s.btn_pin },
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
        layout: FullLayout,
        resolved_lang: ResolvedLang,
        p: &Palette,
        s: &Strings,
        cur_proto: ProtocolFamily,
        r: impl Fn(i32, i32, i32, i32) -> Rect,
        si: impl Fn(i32) -> i32,
        sf: impl Fn(f32) -> f32,
    ) {
        let FullLayout {
            uw,
            uh,
            scale,
            header_h,
            rail_w,
            footer_h,
            ox,
            oy,
        } = layout;
        let foot_y = uh - footer_h;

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
            rgb_cfg: &self.rgb_cfg,
            rgb_status: self.rgb_controller.status(),
            rgb_phase: self.rgb_controller.phase(),
            rgb_edit_secondary: self.rgb_edit_secondary,
            rgb_editing_hex: self.rgb_editing_hex,
            rgb_hex_buf: &self.rgb_hex_buf,
            rgb_selected_stop: self.rgb_selected_stop,
            rgb_saved_mcu_flash: self.rgb_saved_mcu_until.is_some(),
            rgb_advanced_tab: self.rgb_advanced_tab,
            rgb_hue: self.rgb_hue,
            rgb_sat: self.rgb_sat,
            rgb_val: self.rgb_val,
            pawnio_setup: &self.pawnio_setup,
            pawnio_setup_pending: self.pawnio_setup_pending,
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
            update_status: self.updater.status(),
            tx_summary: &tx_summary,
            log_tail: &self.log_tail_cache,
            discovered_fans: &discovered_fans,
            storage_scroll: self.storage_scroll,
            specs_scroll: self.specs_scroll,
            devices_scroll: self.devices_scroll,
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
            Page::Specs => render_specs(&mut self.text, fb, &ctx, p, s, &r, &si, &sf, &mut scrolls),
            Page::Devices => render_devices(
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
            Page::DeviceDetail => {
                render_device_detail(&mut self.text, &mut self.hits, fb, &ctx, p, s, &r, &si, &sf)
            }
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
            Page::Rgb => render_rgb(&mut self.text, &mut self.hits, fb, &ctx, p, s, &r, &si, &sf),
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

        // Clear any scroll overflow outside the centered logical content region so
        // arbitrary tiling aspect ratios stay crisp without edge bleed.
        if oy > 0 {
            fill_rect(fb, Rect::new(rail_w, header_h, uw - rail_w, oy), p.bg);
        }
        let content_bot = oy + si(BASE_H - FOOTER_H);
        if content_bot < foot_y {
            fill_rect(
                fb,
                Rect::new(rail_w, content_bot, uw - rail_w, foot_y - content_bot),
                p.bg,
            );
        }
        if ox > 0 {
            fill_rect(
                fb,
                Rect::new(rail_w, header_h, ox, (foot_y - header_h).max(0)),
                p.bg,
            );
        }
        let content_right = ox + si(BASE_W);
        if content_right < uw {
            fill_rect(
                fb,
                Rect::new(
                    content_right,
                    header_h,
                    uw - content_right,
                    (foot_y - header_h).max(0),
                ),
                p.bg,
            );
        }

        // ---- Top Header Bar (full-bleed width, pinned to y=0) ----
        fill_rect(fb, Rect::new(0, 0, uw, header_h), p.card);
        fill_rect(fb, Rect::new(0, header_h - 1, uw, 1), p.card_border);

        fb.draw_rgba_scaled(
            Rect::new(si(16), si(12), si(28), si(28)),
            ICON_RGBA_64,
            64,
            64,
        );
        self.text.draw(
            fb,
            si(52) as f32,
            si(16) as f32,
            s.app_title,
            sf(19.0),
            p.text,
        );

        // Live connection / demo status dot pill (anchored to right edge)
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
        let badge_rect = Rect::new(uw - si(BASE_W - 572), si(11), si(192), si(30));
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
            Rect::new(uw - si(BASE_W - 772), si(11), si(102), si(30)),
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
            Rect::new(uw - si(BASE_W - 882), si(11), si(82), si(30)),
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
            Rect::new(uw - si(BASE_W - 972), si(11), si(72), si(30)),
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

        // ---- Left Icon Navigation Rail (full-bleed height, pinned to x=0) ----
        fill_rect(fb, Rect::new(0, header_h, rail_w, uh - header_h), p.card);
        fill_rect(
            fb,
            Rect::new(rail_w - 1, header_h, 1, uh - header_h),
            p.card_border,
        );

        let nav_items: [(Page, VectorIcon, i32); 6] = [
            (Page::Dashboard, VectorIcon::NavDashboard, header_h + si(12)),
            (Page::Specs, VectorIcon::NavSpecs, header_h + si(68)),
            (Page::Devices, VectorIcon::NavDevices, header_h + si(124)),
            (Page::Fans, VectorIcon::NavFans, header_h + si(180)),
            (Page::Rgb, VectorIcon::NavRgb, header_h + si(236)),
            (Page::Settings, VectorIcon::NavSettings, uh - si(64)),
        ];
        fill_rect(fb, Rect::new(si(14), uh - si(78), si(32), 1), p.card_border);

        let active_group = self.active_page.rail_group();
        let mut hovered_rail_tip: Option<(&'static str, i32)> = None;
        for (page, icon, ny) in nav_items {
            let hit = Rect::new(0, ny, (rail_w - 1).max(0), si(48));
            let act = Action::SelectPage(page);
            let is_active = active_group == page;
            let is_hov = self.hovered == Some(act);
            if is_active {
                fill_rect(
                    fb,
                    Rect::new(0, ny + si(10), si(3).max(2), si(28)),
                    p.accent,
                );
                fb.fill_rounded_rect(
                    Rect::new(si(10), ny + si(4), si(40), si(40)),
                    sf(8.0),
                    p.accent_tint,
                    None,
                );
            } else if is_hov {
                fb.fill_rounded_rect(
                    Rect::new(si(10), ny + si(4), si(40), si(40)),
                    sf(8.0),
                    p.btn_hover,
                    None,
                );
            }
            let ic_col = if is_active {
                p.accent
            } else if is_hov {
                p.text
            } else {
                p.text_dim
            };
            let ic_acc = if is_active { p.accent } else { ic_col };
            fb.draw_icon(
                icon,
                Rect::new(si(18), ny + si(12), si(24), si(24)),
                ic_col,
                ic_acc,
            );
            self.hits.push(hit, act);
            if is_hov {
                hovered_rail_tip = Some((page.tooltip(s), ny + si(10)));
            }
        }

        // ---- Slim Bottom Footer Status Strip (full-bleed width, pinned to bottom) ----
        fill_rect(fb, Rect::new(rail_w, foot_y, uw - rail_w, footer_h), p.card);
        fill_rect(fb, Rect::new(rail_w, foot_y, uw - rail_w, 1), p.card_border);

        let footer_text_x = (rail_w + si(16)) as f32;
        let footer_text_y = (foot_y + si(7)) as f32;
        let footer_text_max = (uw - rail_w - si(40)).max(0) as f32;
        let footer_cta_max = (uw - rail_w - si(190)).max(0) as f32;

        if self.show_hex {
            let line = truncate_to_width(&mut self.text, &tx_summary, footer_text_max, sf(10.5));
            self.text.draw(
                fb,
                footer_text_x,
                footer_text_y,
                &line,
                sf(10.5),
                if p.is_dark { p.accent_bright } else { p.accent },
            );
        } else if self.saved_until.is_some() {
            self.text.draw(
                fb,
                footer_text_x,
                footer_text_y,
                s.detail_auto_saved,
                sf(10.5),
                p.green,
            );
        } else {
            let staged_ver = self.updater.staged_update().map(|st| st.version.clone());
            let show_admin_cta = cfg!(target_os = "windows")
                && staged_ver.is_none()
                && self.snap.needs_admin
                && !self.demo_mode;
            let left_max = if staged_ver.is_some() || show_admin_cta {
                footer_cta_max
            } else {
                footer_text_max
            };

            if let Some(act) = self.hovered {
                let hint =
                    truncate_to_width(&mut self.text, action_hint(act, s), left_max, sf(10.5));
                self.text.draw(
                    fb,
                    footer_text_x,
                    footer_text_y,
                    &hint,
                    sf(10.5),
                    p.text_dim,
                );
            } else if let Some(ref ver) = staged_ver {
                let msg = format!("{}  •  v{ver}", s.upd_ready);
                let msg_disp = truncate_to_width(&mut self.text, &msg, left_max, sf(10.5));
                self.text.draw(
                    fb,
                    footer_text_x,
                    footer_text_y,
                    &msg_disp,
                    sf(10.5),
                    p.green,
                );
            } else if self.snap.needs_admin && !self.demo_mode {
                let warn = truncate_to_width(&mut self.text, s.warn_admin, left_max, sf(10.5));
                self.text
                    .draw(fb, footer_text_x, footer_text_y, &warn, sf(10.5), p.amber);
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
                        format!(
                            "{}: {reason}  •  v{}",
                            s.status_hid_note,
                            env!("CARGO_PKG_VERSION")
                        )
                    }
                };
                let st_disp = truncate_to_width(&mut self.text, &status, footer_text_max, sf(10.2));
                self.text.draw(
                    fb,
                    footer_text_x,
                    footer_text_y,
                    &st_disp,
                    sf(10.2),
                    p.text_muted,
                );
            }

            if staged_ver.is_some() {
                let ub = Rect::new(uw - si(BASE_W - 916), foot_y + si(3), si(128), si(20));
                let upd_hov = self.hovered == Some(Action::ApplyUpdate);
                fb.fill_rounded_rect(
                    ub,
                    sf(5.0),
                    if upd_hov { p.accent_bright } else { p.accent },
                    None,
                );
                let ul = truncate_to_width(&mut self.text, s.btn_update_now, sf(114.0), sf(10.0));
                let upd_w = self.text.measure(&ul, sf(10.0));
                self.text.draw(
                    fb,
                    ub.x as f32 + (ub.w as f32 - upd_w) * 0.5,
                    (ub.y + si(4)) as f32,
                    &ul,
                    sf(10.0),
                    p.on_accent,
                );
                self.hits.push(ub, Action::ApplyUpdate);
            } else if show_admin_cta {
                #[cfg(target_os = "windows")]
                {
                    let ab = Rect::new(uw - si(BASE_W - 916), foot_y + si(3), si(128), si(20));
                    let ah = self.hovered == Some(Action::RunAsAdmin);
                    fb.fill_rounded_rect(
                        ab,
                        sf(5.0),
                        if ah { p.amber_hover } else { p.amber },
                        None,
                    );
                    let al =
                        truncate_to_width(&mut self.text, s.btn_run_admin, sf(114.0), sf(10.0));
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
            }
        }

        // Floating tooltip next to hovered nav icon (drawn last on top of everything)
        if let Some((tip, ty)) = hovered_rail_tip {
            let tw = self.text.measure(tip, sf(11.5)) + sf(18.0);
            let tr = Rect::new(rail_w + si(6), ty, tw.round() as i32, si(26));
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
            if p.is_dark {
                p.accent_bright
            } else {
                p.accent
            }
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
        let show_fan = is_ch_family
            && ((disp_mode == DisplayMode::Cpu && self.alt_phase && fan_rpm > 0)
                || disp_mode == DisplayMode::Psu);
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

fn connect_backend(cfg: &mut Config, devices: &[DeviceInfo]) -> (ConnectionMode, bool) {
    if let Some(reply) = ipc::send_command("GET") {
        if reply.trim_start().starts_with("OK ") {
            apply_ipc_state_reply(cfg, &reply);
            return (ConnectionMode::Daemon, false);
        }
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
            (
                COMPACT_W as f64,
                COMPACT_H as f64,
                COMPACT_MIN_W,
                COMPACT_MIN_H,
            )
        } else {
            (BASE_W as f64, BASE_H as f64, FULL_MIN_W, FULL_MIN_H)
        };
        let attrs = Window::default_attributes()
            .with_title("DeepRust — Digital Display Suite")
            .with_window_icon(icon)
            .with_visible(self.window_visible)
            .with_inner_size(LogicalSize::new(init_w, init_h))
            .with_min_inner_size(LogicalSize::new(min_w, min_h));
        let window = Rc::new(event_loop.create_window(attrs).expect("create window"));
        let context = Context::new(window.clone()).expect("softbuffer context");
        let surface = Surface::new(&context, window.clone()).expect("softbuffer surface");
        self.window = Some(window.clone());
        self.context = Some(context);
        self.surface = Some(surface);
        self.last_surface_size = None;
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
                if self.cfg.hide_to_tray && self.cfg.show_tray_icon && self.tray.is_some() {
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
                let (next_pt, next_slider) = if !self.cfg.compact_mode
                    && self.active_page == Page::Fans
                    && !self.fan_cfg.motherboard_control
                {
                    let (ox, oy, scale) = self.last_xform;
                    let pt = self
                        .fan_cfg
                        .channels
                        .get(self.selected_fan_idx)
                        .and_then(|ch| {
                            let curve = ch.active_curve();
                            hit_test_curve_point(
                                &curve,
                                position.x as f32,
                                position.y as f32,
                                ox,
                                oy,
                                scale,
                            )
                        });
                    let sl =
                        hit_test_smooth_slider(position.x as f32, position.y as f32, ox, oy, scale);
                    (pt, sl)
                } else {
                    (None, None)
                };
                let fan_hover_change =
                    next_pt != self.hovered_fan_pt || next_slider != self.hovered_fan_slider;
                if next_hover != self.hovered || fan_hover_change {
                    self.hovered = next_hover;
                    self.hovered_fan_pt = next_pt;
                    self.hovered_fan_slider = next_slider;
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                if !self.cfg.compact_mode && self.active_page == Page::Rgb {
                    let px = self.cursor.0 as i32;
                    let py = self.cursor.1 as i32;
                    if let Some(Action::RgbApplyFavorite(idx)) = self.hits.find(px, py) {
                        if idx < self.rgb_cfg.favorites.len() {
                            self.rgb_cfg.favorites[idx] = self.current_edited_rgb_color();
                            self.save_rgb_config();
                            self.request_redraw();
                        }
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let px = self.cursor.0 as f32;
                let py = self.cursor.1 as f32;
                if !self.cfg.compact_mode && self.active_page == Page::Rgb {
                    let (ox, oy, scale) = self.last_xform;
                    let eff_mode = self.rgb_cfg.effective_mode();
                    let uses_color = rgb_color_editable(eff_mode, self.rgb_edit_secondary);
                    if let Some(sl) = hit_test_rgb_slider(
                        px,
                        py,
                        ox,
                        oy,
                        scale,
                        self.rgb_advanced_tab,
                        uses_color,
                        eff_mode.uses_brightness(),
                        eff_mode.uses_speed(),
                    ) {
                        self.rgb_editing_hex = false;
                        self.drag_state = Some(DragState::Rgb(sl));
                        self.drag_dirty = false;
                        self.apply_drag(px, py);
                        return;
                    }
                }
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
                            self.drag_dirty = false;
                            self.request_redraw();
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
                        self.drag_dirty = false;
                        self.request_redraw();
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
                if let Some(drag) = self.drag_state.take() {
                    if std::mem::take(&mut self.drag_dirty) {
                        if matches!(drag, DragState::Rgb(_)) {
                            self.last_rgb_drag_push = Instant::now();
                            self.tick_rgb(true);
                            self.save_rgb_config();
                        } else {
                            self.save_fan_config();
                        }
                    }
                    self.request_redraw();
                }
            }
            WindowEvent::Focused(false) => {
                if let Some(drag) = self.drag_state.take() {
                    if std::mem::take(&mut self.drag_dirty) {
                        if matches!(drag, DragState::Rgb(_)) {
                            self.last_rgb_drag_push = Instant::now();
                            self.tick_rgb(true);
                            self.save_rgb_config();
                        } else {
                            self.save_fan_config();
                        }
                    }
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
                        let next =
                            (self.specs_scroll - dy).clamp(0.0, self.scroll_bounds.specs_max);
                        if (next - self.specs_scroll).abs() > 0.1 {
                            self.specs_scroll = next;
                            self.request_redraw();
                        }
                    }
                    Page::Devices => {
                        let next =
                            (self.devices_scroll - dy).clamp(0.0, self.scroll_bounds.devices_max);
                        if (next - self.devices_scroll).abs() > 0.1 {
                            self.devices_scroll = next;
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
            WindowEvent::ModifiersChanged(mods) => {
                self.ctrl_held = mods.state().control_key();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if self.rgb_editing_hex {
                    // Support Ctrl+V (paste) and Ctrl+C (copy) directly inside the #HEX input!
                    if self.ctrl_held {
                        match &event.logical_key {
                            Key::Character(c) if c.eq_ignore_ascii_case("v") => {
                                if let Some(txt) = platform::read_from_clipboard() {
                                    let cleaned = txt.trim();
                                    if let Some(rgb) = parse_hex_color(cleaned) {
                                        self.rgb_editing_hex = false;
                                        self.rgb_hex_buf.clear();
                                        self.apply_edited_rgb_color(rgb);
                                    } else {
                                        let filtered: String = cleaned
                                            .chars()
                                            .filter(|ch| ch.is_ascii_hexdigit() || *ch == '#')
                                            .take(7)
                                            .map(|ch| ch.to_ascii_uppercase())
                                            .collect();
                                        if !filtered.is_empty() {
                                            self.rgb_hex_buf = filtered;
                                        }
                                        self.request_redraw();
                                    }
                                }
                                return;
                            }
                            Key::Character(c) if c.eq_ignore_ascii_case("c") => {
                                let _ = platform::copy_to_clipboard(&format_hex_color(
                                    self.current_edited_rgb_color(),
                                ));
                                return;
                            }
                            _ => {}
                        }
                    }
                    match event.logical_key {
                        Key::Named(NamedKey::Enter) => {
                            self.commit_rgb_hex_edit();
                            self.request_redraw();
                        }
                        Key::Named(NamedKey::Escape) => {
                            self.rgb_editing_hex = false;
                            self.rgb_hex_buf.clear();
                            self.request_redraw();
                        }
                        Key::Named(NamedKey::Backspace) => {
                            self.rgb_hex_buf.pop();
                            self.request_redraw();
                        }
                        _ => {
                            if let Some(txt) = event.text {
                                for ch in txt.chars() {
                                    if (ch.is_ascii_hexdigit() || ch == '#')
                                        && self.rgb_hex_buf.len() < 7
                                    {
                                        self.rgb_hex_buf.push(ch.to_ascii_uppercase());
                                    }
                                }
                                self.request_redraw();
                            }
                        }
                    }
                    return;
                }
                if self.editing_fan.is_none() {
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
        if platform::termination_requested() {
            self.quit_cleanly(event_loop);
            return;
        }
        if self.pending_update_restart {
            self.quit_cleanly(event_loop);
            return;
        }
        let now = Instant::now();
        if now >= self.next_tick {
            self.tick();
        }
        if let Some(rgb_due) = self.next_rgb_tick {
            if now >= rgb_due {
                self.tick_rgb(false);
                if self.active_page == Page::Rgb
                    && self.window_visible
                    && !self.cfg.compact_mode
                    && now.saturating_duration_since(self.last_rgb_ui_redraw)
                        >= Duration::from_millis(100)
                {
                    self.last_rgb_ui_redraw = now;
                    self.request_redraw();
                }
            }
        }
        let wait_until = match self.next_rgb_tick {
            Some(rgb_due) => self.next_tick.min(rgb_due),
            None => self.next_tick,
        };
        event_loop.set_control_flow(ControlFlow::WaitUntil(wait_until));
    }
}

#[cfg(target_os = "windows")]
fn cleanup_old_updater_backup() {
    if let Ok(exe) = std::env::current_exe() {
        let mut old = exe.into_os_string();
        old.push(".old");
        let old_path = PathBuf::from(old);
        if old_path.is_file() {
            let _ = std::fs::remove_file(&old_path);
        }
    }
}

fn main() {
    platform::install_termination_handler();
    #[cfg(target_os = "windows")]
    if std::env::args().skip(1).any(|a| a == "--migrate-pawnio") {
        match deeprust_core::fan_control::migrate_legacy_pawnio_modules() {
            Ok(n) => {
                logger::log_info(&format!(
                    "elevated helper migrated {n} PawnIO module(s) into Program Files"
                ));
                std::process::exit(0);
            }
            Err(e) => {
                logger::log_error(&format!("elevated helper PawnIO migration failed: {e}"));
                std::process::exit(1);
            }
        }
    }
    let cli = parse_cli_args(std::env::args().skip(1));
    let instance_guard = if cli.force_demo {
        None
    } else {
        let wait_ms = if cli.wait_instance { 5_000 } else { 0 };
        match platform::acquire_single_instance(wait_ms) {
            SingleInstance::Acquired(guard) => Some(guard),
            SingleInstance::AlreadyRunning => {
                logger::log_info("another deeprust-gui instance is already running; exiting");
                if !cli.start_minimized {
                    platform::notify_existing_instance();
                }
                return;
            }
        }
    };
    platform::refresh_autostart_entry();
    #[cfg(target_os = "windows")]
    if !cli.force_demo {
        cleanup_old_updater_backup();
    }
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
        "deeprust-gui v{} starting (demo={}, minimized={}, tray_icon={}, compact={}, page={:?}, fans_unlocked={}, theme={}, lang={}, hotkeys={})",
        env!("CARGO_PKG_VERSION"),
        cli.force_demo,
        cli.start_minimized,
        cfg.show_tray_icon,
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
    platform::start_instance_listener(event_loop.create_proxy());
    let tray = TrayHandle::start(
        event_loop.create_proxy(),
        cfg.hotkeys_enabled,
        cfg.show_tray_icon,
    );
    let mut app = App::new(
        cfg,
        cfg_path,
        cli.force_demo,
        cli.start_minimized,
        initial_page,
        cli.fans_unlocked,
        tray,
        instance_guard,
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
        assert_eq!(truncate_to_width(&mut tr, "CPU", 0.0, 11.0), "");
        assert_eq!(truncate_to_width(&mut tr, "CPU", -5.0, 11.0), "");
        assert_eq!(truncate_to_width(&mut tr, "CPU", 100.0, 11.0), "CPU");
        let long = "this_is_a_very_long_file_path_that_must_be_ellipsized_safely";
        let out = truncate_to_width(&mut tr, long, 80.0, 11.0);
        assert!(out.ends_with("..."));
        assert!(tr.measure(&out, 11.0) <= 80.5);
    }

    #[test]
    fn cli_preserves_valid_values_and_skips_flag_as_value() {
        let cli = parse_cli_args(
            [
                "--theme",
                "light",
                "--theme",
                "--demo",
                "--lang=ru",
                "--lang=bogus",
                "--page",
                "fans",
                "--page=invalid",
            ]
            .into_iter()
            .map(String::from),
        );
        assert_eq!(cli.theme, Some(Theme::Light));
        assert!(cli.force_demo);
        assert_eq!(cli.lang, Some(Language::Ru));
        assert_eq!(cli.page, Some(Page::Fans));
    }

    #[test]
    fn ipc_codec_and_state_reply_adoption() {
        let raw = "nct/fan 1%\t\n\r";
        let enc = encode_ipc_value(raw);
        assert_eq!(enc, "nct/fan%201%25%09%0A%0D");
        assert_eq!(decode_ipc_value(&enc), raw);

        let mut cfg = Config::default();
        let reply = "OK screen_on=0 mode=gpu auto_cycle=0 unit=f rotate_secs=7 poll_ms=500 fan_sensor=nct%2Ffan%201%25 psu_rated_w=850 warn_temp_c=300 crit_temp_c=80 hide_to_tray=0 show_tray_icon=0 high_priority=1";
        assert!(apply_ipc_state_reply(&mut cfg, reply));
        assert!(!cfg.screen_on);
        assert_eq!(cfg.mode, DisplayMode::Gpu);
        assert!(!cfg.auto_cycle);
        assert_eq!(cfg.unit, TempUnit::Fahrenheit);
        assert_eq!(cfg.rotate_interval, RotateInterval::SevenSec);
        assert_eq!(cfg.poll_ms, 500);
        assert_eq!(cfg.fan_sensor, "nct/fan 1%");
        assert_eq!(cfg.psu_rated_w, 850);
        assert_eq!(cfg.warn_temp_c, 110);
        assert_eq!(cfg.crit_temp_c, 110);
        assert!(!cfg.hide_to_tray);
        assert!(!cfg.show_tray_icon);
        assert!(cfg.high_priority);
    }

    #[test]
    fn tx_summary_omits_chk_for_ak_classic_and_initial_cycle_mode_respects_filter() {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x10;
        pkt[1] = 0x13;
        assert!(!format_tx_summary(&pkt, 11).contains("chk="));
        pkt[1] = 0x68;
        pkt[40] = 0x93;
        assert!(format_tx_summary(&pkt, 42).contains("chk=0x93"));

        let cfg = Config {
            auto_cycle: true,
            mode: DisplayMode::Cpu,
            cycle_cpu: false,
            cycle_gpu: true,
            cycle_psu: false,
            ..Config::default()
        };
        assert_eq!(initial_cycle_mode(&cfg), DisplayMode::Gpu);
    }

    #[test]
    fn relaunch_args_strip_minimized_and_quote_safely() {
        let out = format_relaunch_args(
            [
                "--minimized",
                "--tray",
                "--wait-instance",
                "--theme",
                "dark",
                "--page",
                "fans mode",
            ]
            .into_iter()
            .map(String::from),
        );
        assert_eq!(out, "--theme dark --page \"fans mode\"");
        assert_eq!(quote_win32_arg(r#"a\b"c\"#), r#""a\b\"c\\""#);
    }

    #[test]
    fn full_layout_anchors_chrome_and_centers_content_for_tiling() {
        // Exact base size -> zero offsets, scale 1.0
        let base = FullLayout::compute(BASE_W as usize, BASE_H as usize);
        assert!((base.scale - 1.0).abs() < 1e-4);
        assert_eq!(base.ox, 0);
        assert_eq!(base.oy, 0);
        assert_eq!(base.header_h, HEADER_H);
        assert_eq!(base.rail_w, RAIL_W);
        assert_eq!(base.footer_h, FOOTER_H);

        // Wide 16:9 tile (1920x1080) -> scaled by height, positive horizontal offset
        let wide = FullLayout::compute(1920, 1080);
        assert!((wide.scale - (1080.0 / BASE_H as f32)).abs() < 1e-4);
        assert!(wide.ox > 0);
        assert_eq!(wide.oy, 0);

        // Tall half-screen tile (960x1080) -> scaled by width, positive vertical offset
        let tall = FullLayout::compute(960, 1080);
        assert!((tall.scale - (960.0 / BASE_W as f32)).abs() < 1e-4);
        assert_eq!(tall.ox, 0);
        assert!(tall.oy > 0);

        // Small forced tile below 0.5x still scales down smoothly without clipping
        let tiny = FullLayout::compute(424, 280);
        assert!((tiny.scale - 0.4).abs() < 1e-4);
        assert!(tiny.ox >= 0 && tiny.oy >= 0);
    }
}
