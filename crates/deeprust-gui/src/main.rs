//! `deeprust-gui` — Ultra-lightweight universal GUI for DeepCool Digital displays.
//!
//! Built with `winit` + `softbuffer` + `fontdue` (NO WebView, NO Electron, NO OpenGL/Vulkan).
//! Includes native Windows system tray (`Shell_NotifyIconW`), autostart integration,
//! process priority mode, adaptive device preview, and auto-cycling (`CPU -> GPU -> PSU`).

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod platform;
mod render;

use deeprust_core::config::{Config, DisplayMode, RotateInterval, TempUnit, Theme};
use deeprust_core::hid::{list_devices, HidDeviceHandle, HidError};
use deeprust_core::ipc;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_init_report, build_update_report, convert_temp,
    format_hex,
};
use deeprust_core::telemetry::{TelemetryCollector, TelemetrySnapshot};
use deeprust_core::{DeviceInfo, ProtocolFamily};
use platform::{TrayEvent, TrayHandle};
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
use winit::window::{Icon, Window, WindowId};

// Embedded 64x64 RGBA icon (warm charcoal + Rust Orange DeepRust emblem, 16 KB raw).
const ICON_RGBA_64: &[u8] = include_bytes!("../../../assets/deeprust_64.rgba");

// Impeccable DeepRust color palettes: DeepCool charcoal/neutral foundation + Rust Orange accent.
// No pure #000000 or #ffffff, no gradients — subtly warm-tinted matte surfaces (hue ~42°).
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
    // Warm matte charcoal (oklch(16.5% 0.008 42)) + Rust Orange (oklch(66% 0.195 38))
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

    // Warm matte alabaster (oklch(95.5% 0.006 55)) + deep Rust Orange (oklch(55% 0.175 36))
    // Display preview follows the light theme with a clean LCD-style matte panel.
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

fn action_hint(action: Action) -> &'static str {
    match action {
        Action::CycleDevice => "Click to rescan USB HID devices or switch between connected displays.",
        Action::TogglePower => "Keep ON to show live stats; turn OFF to blank the display.",
        Action::SetMode(DisplayMode::Cpu) => "Lock display to CPU temp, watts, usage, clock/fan.",
        Action::SetMode(DisplayMode::Gpu) => "Lock display to GPU temp, watts, usage, clock.",
        Action::SetMode(DisplayMode::Psu) => "PSU mode works with any PSU (CPU+GPU estimate or hwmon/HWiNFO).",
        Action::ToggleAutoCycle => "Recommended ON: cycles CPU -> GPU -> PSU automatically.",
        Action::SetRotate(_) => "How fast modes/clock/fan rotate. 3s is responsive; 7s is calmer.",
        Action::SetUnit(_) => "Choose Celsius (°C) or Fahrenheit (°F) — icon and values update together.",
        Action::CyclePsuWatts => "Set rated PSU watts (e.g. 750W) to compute load %. Off hides %.",
        Action::CycleFan => "Pick a motherboard fan header for RPM; Auto picks the fastest active fan.",
        Action::SetPollMs(_) => "Sensor polling interval. 1s is balanced; 500ms is faster, 2s saves CPU.",
        Action::ToggleAutostart => "Recommended ON: launch DeepRust automatically when you log in.",
        Action::ToggleTray => "Recommended ON: closing the window hides it to the system tray.",
        Action::TogglePriority => "Leave Norm normally. Use Fast if display stutters under heavy games.",
        Action::ToggleDemo => "Keep Live for real hardware; Demo uses fake data for testing UI.",
        Action::ToggleHex => "Developer view: inspect raw 64-byte USB HID packet hex and checksum.",
        Action::ToggleTheme => "Auto follows OS theme. Click to cycle Auto / Dark / Light.",
        Action::SaveConfig => "Save current settings to config.toml so they persist after restart.",
        #[cfg(target_os = "windows")]
        Action::RunAsAdmin => "Relaunch elevated so PawnIO can read CPU temp/power and fan RPMs.",
    }
}

const BASE_W: i32 = 820;
const BASE_H: i32 = 564;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    CycleDevice,
    TogglePower,
    SetMode(DisplayMode),
    ToggleAutoCycle,
    SetRotate(RotateInterval),
    SetUnit(TempUnit),
    CycleFan,
    CyclePsuWatts,
    SetPollMs(u64),
    ToggleAutostart,
    ToggleTray,
    TogglePriority,
    ToggleDemo,
    ToggleHex,
    ToggleTheme,
    SaveConfig,
    #[cfg(target_os = "windows")]
    RunAsAdmin,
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
    autostart_on: bool,
    collector: TelemetryCollector,
    snap: TelemetrySnapshot,
    devices: Vec<DeviceInfo>,
    selected_dev_idx: usize,
    conn: ConnectionMode,
    demo_mode: bool,
    show_hex: bool,
    cycle_mode: DisplayMode,
    alt_phase: bool,
    last_rotate: Instant,
    last_reconnect: Instant,
    next_tick: Instant,
    last_packet: [u8; 64],
    last_active_len: usize,
    saved_until: Option<Instant>,
    cursor: (f64, f64),
    hovered: Option<Action>,
    hits: HitMap,
}

impl App {
    fn new(force_demo: bool, start_minimized: bool, tray: Option<TrayHandle>) -> Self {
        let cfg_path = Config::default_path();
        let cfg = Config::load_or_default(&cfg_path);
        platform::apply_priority(cfg.high_priority);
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
        let mut collector = TelemetryCollector::new(demo_mode);
        let mut snap = collector.sample();
        snap.apply_psu_rating(cfg.psu_rated_w);
        let initial_mode = cfg.mode;
        let now = Instant::now();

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
            autostart_on,
            collector,
            snap,
            devices,
            selected_dev_idx,
            conn,
            demo_mode,
            show_hex: false,
            cycle_mode: initial_mode,
            alt_phase: false,
            last_rotate: now,
            last_reconnect: now,
            next_tick: now + Duration::from_millis(250),
            last_packet: [0u8; 64],
            last_active_len: 42,
            saved_until: None,
            cursor: (-1.0, -1.0),
            hovered: None,
            hits: HitMap::default(),
        };
        app.push_packet();
        app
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
        match self.cycle_mode {
            DisplayMode::Cpu if !self.alt_phase && fan_rpm > 0 => "RPM",
            DisplayMode::Cpu => "GPU",
            DisplayMode::Gpu => "PSU",
            DisplayMode::Psu => "CPU",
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
        let pkt = if self.cfg.screen_on {
            build_update_report(
                proto,
                &self.snap,
                active_mode,
                self.cfg.unit,
                effective_alt,
                fan_rpm,
            )
        } else {
            build_close_report(proto)
        };
        self.last_active_len = active_frame_len(proto);
        self.last_packet = pkt;

        if !self.demo_mode {
            if let ConnectionMode::Direct(ref mut dev) = self.conn {
                if let Err(e) = dev.write_report(&pkt) {
                    self.conn = ConnectionMode::None(e.to_string());
                }
            }
        }
    }

    fn notify_daemon_if_active(&mut self) {
        if matches!(self.conn, ConnectionMode::Daemon) {
            let cmd = format!(
                "SET screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={} fan_sensor={} psu_rated_w={} hide_to_tray={} high_priority={}",
                if self.cfg.screen_on { 1 } else { 0 },
                self.cfg.mode.as_str(),
                if self.cfg.auto_cycle { 1 } else { 0 },
                self.cfg.unit.as_str(),
                self.cfg.rotate_interval.secs(),
                self.cfg.poll_ms,
                self.cfg.fan_sensor.replace(' ', "%20"),
                self.cfg.psu_rated_w,
                if self.cfg.hide_to_tray { 1 } else { 0 },
                if self.cfg.high_priority { 1 } else { 0 },
            );
            if ipc::send_command(&cmd).is_none() {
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
        if !matches!(c, ConnectionMode::None(_)) {
            self.conn = c;
        }
    }

    fn show_window(&mut self) {
        self.window_visible = true;
        if let Some(ref win) = self.window {
            win.set_visible(true);
            win.set_minimized(false);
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

    fn tick(&mut self) {
        let now = Instant::now();
        self.try_reconnect();

        let mut next = self.collector.sample();
        next.apply_psu_rating(self.cfg.psu_rated_w);
        self.snap = next;

        let fan_rpm = self.snap.fan_rpm(&self.cfg.fan_sensor);
        let rot = Duration::from_secs(self.cfg.rotate_interval.secs());
        // Small 80ms slack ensures exact 3s/5s/7s transitions without skipping an extra poll tick.
        if self.last_rotate.elapsed() + Duration::from_millis(80) >= rot {
            if self.cfg.auto_cycle {
                match self.cycle_mode {
                    DisplayMode::Cpu if !self.alt_phase && fan_rpm > 0 => {
                        self.alt_phase = true;
                    }
                    DisplayMode::Cpu => {
                        self.alt_phase = false;
                        self.cycle_mode = DisplayMode::Gpu;
                    }
                    DisplayMode::Gpu => {
                        self.alt_phase = false;
                        self.cycle_mode = DisplayMode::Psu;
                    }
                    DisplayMode::Psu => {
                        self.alt_phase = false;
                        self.cycle_mode = DisplayMode::Cpu;
                    }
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
        if self.window_visible {
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }
    }

    fn handle_tray_event(&mut self, event: TrayEvent, event_loop: &ActiveEventLoop) {
        match event {
            TrayEvent::Show => self.show_window(),
            TrayEvent::TogglePower => self.handle_action(Action::TogglePower),
            TrayEvent::SetMode(m) => self.handle_action(Action::SetMode(m)),
            TrayEvent::ToggleAuto => self.handle_action(Action::ToggleAutoCycle),
            TrayEvent::Quit => self.quit_cleanly(event_loop),
        }
    }

    fn quit_cleanly(&mut self, event_loop: &ActiveEventLoop) {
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
            Action::TogglePower => {
                self.cfg.screen_on = !self.cfg.screen_on;
                sync_hw = true;
            }
            Action::SetMode(m) => {
                self.cfg.mode = m;
                self.cfg.auto_cycle = false;
                self.cycle_mode = m;
                self.alt_phase = false;
                self.last_rotate = Instant::now();
                sync_hw = true;
            }
            Action::ToggleAutoCycle => {
                self.cfg.auto_cycle = !self.cfg.auto_cycle;
                self.cycle_mode = self.cfg.mode;
                self.alt_phase = false;
                self.last_rotate = Instant::now();
                sync_hw = true;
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
            Action::ToggleAutostart => {
                let target = !self.autostart_on;
                if platform::set_autostart(target) {
                    self.autostart_on = platform::is_autostart_enabled();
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
                sync_hw = true;
            }
            Action::ToggleHex => {
                self.show_hex = !self.show_hex;
            }
            Action::ToggleTheme => {
                self.cfg.theme = self.cfg.theme.toggled();
            }
            Action::SaveConfig => {
                if self.cfg.save(&self.cfg_path).is_ok() {
                    self.saved_until = Some(Instant::now() + Duration::from_secs(2));
                }
            }
            #[cfg(target_os = "windows")]
            Action::RunAsAdmin => {
                if platform::relaunch_elevated("") {
                    std::process::exit(0);
                }
            }
        }
        if sync_hw {
            self.notify_daemon_if_active();
            self.push_packet();
        }
        if self.window_visible {
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }
    }

    fn render(&mut self) {
        if !self.window_visible {
            return;
        }
        let cur_proto = self.current_protocol();
        let next_lbl = self.next_cycle_label();
        let dev_subtitle = if let Some(d) = self.current_device_info() {
            format!(
                "{}  •  {:04x}:{:04x}  •  {}",
                d.display_name(),
                d.vid,
                d.pid,
                d.protocol.as_str()
            )
        } else if self.demo_mode {
            "UNIVERSAL DIGITAL DISPLAY  •  DEMO PREVIEW".to_string()
        } else {
            "UNIVERSAL DIGITAL DISPLAY  •  NO DEVICE".to_string()
        };
        let dev_caption = if let Some(d) = self.current_device_info() {
            d.display_name().to_string()
        } else {
            "UNIVERSAL PREVIEW".to_string()
        };

        let (Some(win), Some(surface)) = (self.window.clone(), self.surface.as_mut()) else {
            return;
        };
        let size = win.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        let _ = surface.resize(w, h);
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };

        let uw = w.get() as usize;
        let uh = h.get() as usize;
        let scale = (uw as f32 / BASE_W as f32)
            .min(uh as f32 / BASE_H as f32)
            .max(0.5);
        let s = |v: i32| (v as f32 * scale).round() as i32;
        let sf = |v: f32| v * scale;

        let ox = ((uw as i32) - s(BASE_W)) / 2;
        let oy = ((uh as i32) - s(BASE_H)) / 2;
        let r = |x: i32, y: i32, rw: i32, rh: i32| Rect::new(ox + s(x), oy + s(y), s(rw), s(rh));

        let p = Palette::for_theme(self.cfg.theme, platform::system_prefers_dark());
        let mut fb = Canvas::new(&mut buffer, uw, uh);
        fb.clear(p.bg);
        self.hits.clear();

        // Top header with embedded DeepRust icon
        fb.draw_rgba_scaled(r(24, 16, 36, 36), ICON_RGBA_64, 64, 64);
        self.text.draw(
            &mut fb,
            (ox + s(68)) as f32,
            (oy + s(14)) as f32,
            "DeepRust",
            sf(21.0),
            p.text,
        );
        self.text.draw(
            &mut fb,
            (ox + s(68)) as f32,
            (oy + s(38)) as f32,
            &dev_subtitle,
            sf(10.5),
            p.text_dim,
        );

        let (badge_txt, badge_dot) = match &self.conn {
            ConnectionMode::Daemon if !self.demo_mode => ("DAEMON LIVE".to_string(), p.green),
            ConnectionMode::Direct(d) if !self.demo_mode => {
                if self.devices.len() > 1 {
                    (
                        format!(
                            "DEVICE {}/{} ({:04x})",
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
            _ if self.demo_mode => ("DEMO TELEMETRY".to_string(), p.amber),
            ConnectionMode::None(_) => {
                if let Some(d) = self.devices.first() {
                    (format!("BUSY ({:04x})", d.pid), p.amber)
                } else {
                    ("RESCAN USB".to_string(), p.red)
                }
            }
            _ => ("DEMO TELEMETRY".to_string(), p.amber),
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
            (badge_rect.x + s(15)) as f32,
            (badge_rect.y + s(15)) as f32,
            sf(4.5),
            badge_dot,
        );
        self.text.draw(
            &mut fb,
            (badge_rect.x + s(27)) as f32,
            (badge_rect.y + s(8)) as f32,
            &badge_txt,
            sf(11.5),
            p.text,
        );
        self.hits.push(badge_rect, Action::CycleDevice);

        // Left card: Adaptive Universal Display Preview
        let left_card = r(24, 66, 308, 434);
        fb.fill_rounded_rect(left_card, sf(14.0), p.card, Some(p.card_border));
        let panel = r(44, 84, 268, 344);
        fb.fill_rounded_rect(panel, sf(12.0), p.panel_bg, Some(p.panel_border));

        let disp_mode = if self.cfg.auto_cycle {
            self.cycle_mode
        } else {
            self.cfg.mode
        };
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
        let on = self.cfg.screen_on;
        let temp_color = if !on {
            p.seg_dim
        } else if temp_c >= 88.0 {
            p.red
        } else if temp_c >= 75.0 {
            p.amber
        } else {
            p.panel_text
        };
        let lit = if on { p.panel_text } else { p.seg_dim };
        let accent_lit = if on { p.accent_bright } else { p.seg_dim };

        // Top mode indicators: 3-mode selector for CH-Digital, family pill for AK/LQ
        if is_ch_family {
            for (i, m) in DisplayMode::ALL.iter().enumerate() {
                let mx = 70 + (i as i32) * 76;
                let active = on && disp_mode == *m;
                let mr = r(mx, 102, 62, 24);
                fb.fill_rounded_rect(
                    mr,
                    sf(5.0),
                    if active { p.accent } else { p.panel_slot },
                    Some(if active { p.accent_bright } else { p.panel_slot_border }),
                );
                let tw = self.text.measure(m.label(), sf(11.0));
                self.text.draw(
                    &mut fb,
                    mr.x as f32 + (mr.w as f32 - tw) * 0.5,
                    (mr.y + s(6)) as f32,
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
            let mr = r(68, 102, 220, 24);
            fb.fill_rounded_rect(mr, sf(5.0), p.accent, Some(p.accent_bright));
            let tw = self.text.measure(fam_label, sf(11.0));
            self.text.draw(
                &mut fb,
                mr.x as f32 + (mr.w as f32 - tw) * 0.5,
                (mr.y + s(6)) as f32,
                fam_label,
                sf(11.0),
                p.on_accent,
            );
        }

        // Primary 7-segment temperature
        fb.draw_7seg_number(
            ox + s(82),
            oy + s(144),
            3,
            s(29),
            s(56),
            s(9),
            if on && (effective_preview_mode != DisplayMode::Psu || temp_c > 0.0) {
                Some(disp_temp)
            } else {
                None
            },
            temp_color,
            p.seg_dim,
        );
        self.text.draw(
            &mut fb,
            (ox + s(200)) as f32,
            (oy + s(148)) as f32,
            self.cfg.unit.symbol(),
            sf(22.0),
            if on { p.accent_bright } else { p.seg_dim },
        );
        self.text.draw(
            &mut fb,
            (ox + s(200)) as f32,
            (oy + s(178)) as f32,
            "TEMP",
            sf(10.5),
            if on { p.panel_muted } else { p.seg_dim },
        );

        // Middle row: Power (W) and Usage (%)
        let p_rect = r(60, 220, 114, 60);
        fb.fill_rounded_rect(p_rect, sf(8.0), p.panel_slot, Some(p.panel_slot_border));
        fb.draw_7seg_number(
            ox + s(70),
            oy + s(231),
            3,
            s(15),
            s(28),
            s(5),
            if on {
                Some(power_w.max(0.0).round() as u32)
            } else {
                None
            },
            lit,
            p.seg_dim,
        );
        self.text.draw(
            &mut fb,
            (ox + s(136)) as f32,
            (oy + s(238)) as f32,
            "W",
            sf(15.0),
            accent_lit,
        );
        self.text.draw(
            &mut fb,
            (ox + s(70)) as f32,
            (oy + s(264)) as f32,
            "POWER",
            sf(9.5),
            p.panel_muted,
        );

        let u_rect = r(182, 220, 114, 60);
        fb.fill_rounded_rect(u_rect, sf(8.0), p.panel_slot, Some(p.panel_slot_border));
        fb.draw_7seg_number(
            ox + s(192),
            oy + s(231),
            3,
            s(15),
            s(28),
            s(5),
            if on && (effective_preview_mode != DisplayMode::Psu || usage_pct > 0.0) {
                Some(usage_pct.clamp(0.0, 100.0).round() as u32)
            } else {
                None
            },
            lit,
            p.seg_dim,
        );
        self.text.draw(
            &mut fb,
            (ox + s(258)) as f32,
            (oy + s(238)) as f32,
            "%",
            sf(15.0),
            accent_lit,
        );
        self.text.draw(
            &mut fb,
            (ox + s(192)) as f32,
            (oy + s(264)) as f32,
            "USAGE",
            sf(9.5),
            p.panel_muted,
        );

        // Rotating bottom slot: GHz <-> RPM
        let rot_rect = r(60, 290, 236, 56);
        fb.fill_rounded_rect(rot_rect, sf(8.0), p.panel_slot, Some(p.panel_slot_border));
        let fan_rpm = if effective_preview_mode == DisplayMode::Psu {
            self.snap.psu_fan_rpm.min(u16::MAX as u32) as u16
        } else {
            self.snap.fan_rpm(&self.cfg.fan_sensor)
        };
        let show_fan =
            (self.alt_phase && fan_rpm > 0) || effective_preview_mode == DisplayMode::Psu;
        if show_fan {
            fb.draw_7seg_number(
                ox + s(74),
                oy + s(301),
                4,
                s(14),
                s(26),
                s(5),
                if on { Some(fan_rpm as u32) } else { None },
                lit,
                p.seg_dim,
            );
            self.text.draw(
                &mut fb,
                (ox + s(162)) as f32,
                (oy + s(308)) as f32,
                "RPM",
                sf(13.0),
                accent_lit,
            );
            self.text.draw(
                &mut fb,
                (ox + s(222)) as f32,
                (oy + s(311)) as f32,
                "FAN",
                sf(10.0),
                p.panel_muted,
            );
        } else {
            let ghz10 = (clock_mhz / 100.0).round().clamp(0.0, 99.0) as u32;
            fb.draw_7seg_number(
                ox + s(74),
                oy + s(301),
                2,
                s(14),
                s(26),
                s(12),
                if on { Some(ghz10) } else { None },
                lit,
                p.seg_dim,
            );
            fb.fill_circle((ox + s(94)) as f32, (oy + s(325)) as f32, sf(2.2), lit);
            self.text.draw(
                &mut fb,
                (ox + s(132)) as f32,
                (oy + s(308)) as f32,
                "GHz",
                sf(13.0),
                accent_lit,
            );
            self.text.draw(
                &mut fb,
                (ox + s(212)) as f32,
                (oy + s(311)) as f32,
                "CLOCK",
                sf(10.0),
                p.panel_muted,
            );
        }

        // RAM usage bar
        let ram_pct = self.snap.ram_usage_pct.clamp(0.0, 100.0);
        self.text.draw(
            &mut fb,
            (ox + s(62)) as f32,
            (oy + s(358)) as f32,
            &format!("RAM  {:.0}%", ram_pct),
            sf(10.5),
            if on { p.panel_muted } else { p.seg_dim },
        );
        let bar_bg = r(132, 360, 162, 10);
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

        // Auto-cycle status badge inside preview panel
        let cycle_pill = r(60, 384, 236, 26);
        fb.fill_rounded_rect(cycle_pill, sf(6.0), p.panel_slot, Some(p.panel_slot_border));
        let cycle_txt = if !on {
            "DISPLAY STANDBY".to_string()
        } else if is_ch_family && self.cfg.auto_cycle {
            format!(
                "AUTO CYCLE  •  NEXT: {} ({}s)",
                next_lbl,
                self.cfg.rotate_interval.secs()
            )
        } else {
            format!("LOCKED: {}", effective_preview_mode.label())
        };
        let cw = self.text.measure(&cycle_txt, sf(10.5));
        self.text.draw(
            &mut fb,
            cycle_pill.x as f32 + (cycle_pill.w as f32 - cw) * 0.5,
            (cycle_pill.y + s(7)) as f32,
            &cycle_txt,
            sf(10.5),
            if on && self.cfg.auto_cycle {
                p.accent_bright
            } else {
                p.panel_muted
            },
        );

        // Panel caption below screen
        self.text.draw(
            &mut fb,
            (ox + s(46)) as f32,
            (oy + s(446)) as f32,
            &dev_caption,
            sf(11.5),
            p.text,
        );
        let src_label = if self.demo_mode {
            "DEMO"
        } else {
            self.snap.source_note
        };
        self.text.draw(
            &mut fb,
            (ox + s(46)) as f32,
            (oy + s(468)) as f32,
            &format!("Source: {src_label}"),
            sf(10.5),
            p.text_muted,
        );

        // Right card: Universal Controls
        let right_card = r(350, 66, 446, 434);
        fb.fill_rounded_rect(right_card, sf(14.0), p.card, Some(p.card_border));

        // Row 1: Display Power
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(92), "Display Power", sf(12.5), &p);
        draw_toggle(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(660, 84, 114, 30),
            self.cfg.screen_on,
            if self.cfg.screen_on { "ON" } else { "OFF" },
            Action::TogglePower,
            &p,
            sf,
        );

        // Row 2: Telemetry Mode (CPU / GPU / PSU / AUTO)
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(136), "Telemetry Mode", sf(12.5), &p);
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                &mut fb,
                r(538 + (i as i32) * 60, 128, 56, 30),
                m.label(),
                !self.cfg.auto_cycle && self.cfg.mode == *m,
                Action::SetMode(*m),
                &p,
                sf,
            );
        }
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(718, 128, 56, 30),
            "AUTO",
            self.cfg.auto_cycle,
            Action::ToggleAutoCycle,
            &p,
            sf,
        );

        // Row 3: Cycle Interval
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(180), "Cycle Interval", sf(12.5), &p);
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
                &mut fb,
                r(538 + (i as i32) * 80, 172, 76, 30),
                lbl,
                self.cfg.rotate_interval == *rot,
                Action::SetRotate(*rot),
                &p,
                sf,
            );
        }

        // Row 4: Temp Unit
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(224), "Temp Unit", sf(12.5), &p);
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(538, 216, 116, 30),
            "Celsius (°C)",
            self.cfg.unit == TempUnit::Celsius,
            Action::SetUnit(TempUnit::Celsius),
            &p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(658, 216, 116, 30),
            "Fahrenheit (°F)",
            self.cfg.unit == TempUnit::Fahrenheit,
            Action::SetUnit(TempUnit::Fahrenheit),
            &p,
            sf,
        );

        // Row 5: Poll Rate
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(268), "Poll Rate", sf(12.5), &p);
        for (i, ms) in [500u64, 1000, 2000].iter().enumerate() {
            let lbl = if *ms == 500 {
                "500 ms"
            } else if *ms == 1000 {
                "1 s"
            } else {
                "2 s"
            };
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                &mut fb,
                r(538 + (i as i32) * 80, 260, 76, 30),
                lbl,
                self.cfg.poll_ms == *ms,
                Action::SetPollMs(*ms),
                &p,
                sf,
            );
        }

        // Row 6: PSU Rated wattage
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(312), "PSU Rated", sf(12.5), &p);
        let psu_lbl = if self.cfg.psu_rated_w == 0 {
            "Off (click to set)".to_string()
        } else {
            format!("{} W ({:.0}%)", self.cfg.psu_rated_w, self.snap.psu_usage_pct)
        };
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(538, 304, 236, 30),
            &psu_lbl,
            self.cfg.psu_rated_w > 0,
            Action::CyclePsuWatts,
            &p,
            sf,
        );

        // Row 7: Fan Header selector
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(356), "Fan Header", sf(12.5), &p);
        let cur_fan_rpm = self.snap.fan_rpm(&self.cfg.fan_sensor);
        let fan_lbl = if self.cfg.fan_sensor.is_empty() {
            format!("Auto ({} RPM)", cur_fan_rpm)
        } else {
            format!("{} ({})", self.cfg.fan_sensor, cur_fan_rpm)
        };
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(538, 348, 236, 30),
            &fan_lbl,
            cur_fan_rpm > 0,
            Action::CycleFan,
            &p,
            sf,
        );

        // Row 8: System options (Autostart, Tray, Priority)
        draw_row_label(&mut self.text, &mut fb, ox + s(372), oy + s(400), "System", sf(12.5), &p);
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(538, 392, 76, 30),
            if self.autostart_on { "Start: ON" } else { "Start: OFF" },
            self.autostart_on,
            Action::ToggleAutostart,
            &p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(618, 392, 76, 30),
            if self.cfg.hide_to_tray { "Tray: ON" } else { "Tray: OFF" },
            self.cfg.hide_to_tray,
            Action::ToggleTray,
            &p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(698, 392, 76, 30),
            if self.cfg.high_priority { "Prio: Fast" } else { "Prio: Norm" },
            self.cfg.high_priority,
            Action::TogglePriority,
            &p,
            sf,
        );

        // Bottom action buttons inside right card
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(372, 444, 92, 34),
            if self.demo_mode { "Mode: Demo" } else { "Mode: Live" },
            self.demo_mode,
            Action::ToggleDemo,
            &p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(470, 444, 92, 34),
            "Packet Hex",
            self.show_hex,
            Action::ToggleHex,
            &p,
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(568, 444, 98, 34),
            self.cfg.theme.label(),
            self.cfg.theme != Theme::System,
            Action::ToggleTheme,
            &p,
            sf,
        );
        let save_btn = r(672, 444, 102, 34);
        let save_lbl = if self.saved_until.is_some() {
            "Saved!"
        } else {
            "Save Config"
        };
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
        let sw = self.text.measure(save_lbl, sf(11.5));
        self.text.draw(
            &mut fb,
            save_btn.x as f32 + (save_btn.w as f32 - sw) * 0.5,
            (save_btn.y + s(10)) as f32,
            save_lbl,
            sf(11.5),
            p.on_accent,
        );
        self.hits.push(save_btn, Action::SaveConfig);

        // Bottom status / Packet Inspector bar
        let foot = r(24, 512, 772, 40);
        fb.fill_rounded_rect(foot, sf(10.0), p.card, Some(p.card_border));
        if self.show_hex {
            let hex = format_hex(&self.last_packet[..self.last_active_len.min(30)]);
            let chk = if self.last_active_len >= 2 {
                self.last_packet[self.last_active_len - 2]
            } else {
                0
            };
            self.text.draw(
                &mut fb,
                (foot.x + s(14)) as f32,
                (foot.y + s(12)) as f32,
                &format!(
                    "TX ({}B, chk=0x{:02x}): {} ...",
                    self.last_active_len, chk, hex
                ),
                sf(10.5),
                p.accent_bright,
            );
        } else if let Some(act) = self.hovered {
            self.text.draw(
                &mut fb,
                (foot.x + s(14)) as f32,
                (foot.y + s(12)) as f32,
                action_hint(act),
                sf(10.8),
                p.text,
            );
        } else if self.snap.needs_admin && !self.demo_mode {
            self.text.draw(
                &mut fb,
                (foot.x + s(14)) as f32,
                (foot.y + s(12)) as f32,
                "CPU temp/power/fan require Admin (PawnIO) or HWiNFO64",
                sf(11.0),
                p.amber,
            );
            #[cfg(target_os = "windows")]
            {
                let ab = r(656, 517, 126, 30);
                let ah = self.hovered == Some(Action::RunAsAdmin);
                fb.fill_rounded_rect(ab, sf(7.0), if ah { p.amber_hover } else { p.amber }, None);
                let al = "Run as Admin";
                let aw = self.text.measure(al, sf(11.0));
                self.text.draw(
                    &mut fb,
                    ab.x as f32 + (ab.w as f32 - aw) * 0.5,
                    (ab.y + s(8)) as f32,
                    al,
                    sf(11.0),
                    p.on_amber,
                );
                self.hits.push(ab, Action::RunAsAdmin);
            }
        } else {
            let status_line = match &self.conn {
                ConnectionMode::Daemon => {
                    format!(
                        "Connected via deeprustd IPC  |  Autostart: {}  |  Config: {}",
                        if self.autostart_on { "ON" } else { "OFF" },
                        self.cfg_path.display()
                    )
                }
                ConnectionMode::Direct(d) => {
                    format!(
                        "{} ({:04x}:{:04x}, sn={})  |  proto={}  |  RAM: {:.0}%  |  Tray: {}",
                        d.info.display_name(),
                        d.info.vid,
                        d.info.pid,
                        if d.info.serial.is_empty() {
                            "-"
                        } else {
                            &d.info.serial
                        },
                        d.info.protocol.as_str(),
                        self.snap.ram_usage_pct,
                        if self.cfg.hide_to_tray { "ON" } else { "OFF" }
                    )
                }
                ConnectionMode::None(reason) => {
                    if self.demo_mode {
                        format!(
                            "Demo mode active  |  Config: {}",
                            self.cfg_path.display()
                        )
                    } else {
                        format!("HID note: {reason}  |  Click badge to rescan")
                    }
                }
            };
            self.text.draw(
                &mut fb,
                (foot.x + s(14)) as f32,
                (foot.y + s(12)) as f32,
                &status_line,
                sf(10.5),
                p.text_dim,
            );
        }

        let _ = buffer.present();
    }
}

fn draw_row_label(
    text: &mut TextRenderer,
    fb: &mut Canvas<'_>,
    x: i32,
    y: i32,
    label: &str,
    size: f32,
    p: &Palette,
) {
    text.draw(fb, x as f32, y as f32, label, size, p.text);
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
    sf: impl Fn(f32) -> f32,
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
        rect.x + rect.w - (rect.h / 2) - 22
    };
    text.draw(
        fb,
        lx as f32,
        (rect.y as f32) + (rect.h as f32) * 0.28,
        label,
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
    sf: impl Fn(f32) -> f32,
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
    let lw = text.measure(label, sf(10.8));
    text.draw(
        fb,
        rect.x as f32 + (rect.w as f32 - lw) * 0.5,
        rect.y as f32 + (rect.h as f32) * 0.28,
        label,
        sf(10.8),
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
        let attrs = Window::default_attributes()
            .with_title("DeepRust — Digital Display Controller")
            .with_window_icon(icon)
            .with_visible(!self.start_minimized || self.tray.is_none())
            .with_inner_size(LogicalSize::new(BASE_W as f64, BASE_H as f64))
            .with_min_inner_size(LogicalSize::new(660.0, 454.0));
        let window = Rc::new(event_loop.create_window(attrs).expect("create window"));
        let context = Context::new(window.clone()).expect("softbuffer context");
        let surface = Surface::new(&context, window.clone()).expect("softbuffer surface");
        self.window = Some(window.clone());
        self.context = Some(context);
        self.surface = Some(surface);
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
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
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
    let mut force_demo = false;
    let mut start_minimized = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--demo" => force_demo = true,
            "--minimized" | "--tray" => start_minimized = true,
            _ => {}
        }
    }

    let event_loop = EventLoop::<TrayEvent>::with_user_event()
        .build()
        .expect("event loop");
    let tray = TrayHandle::start(event_loop.create_proxy());
    let mut app = App::new(force_demo, start_minimized, tray);
    let _ = event_loop.run_app(&mut app);
}
