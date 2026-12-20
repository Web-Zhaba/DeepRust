//! `deeprust-gui` — Ultra-lightweight native GUI for DeepCool Digital displays.
//!
//! Built with `winit` + `softbuffer` + `fontdue` (NO WebView, NO Electron, NO OpenGL/Vulkan).
//! Sleeps inside the OS event queue (`ControlFlow::WaitUntil`) between ticks for ~0% idle CPU.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod render;

use deeprust_core::config::{Config, DisplayMode, RotateInterval, TempUnit};
use deeprust_core::hid::{list_devices, HidDeviceHandle, HidError};
use deeprust_core::ipc;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_init_report, build_update_report, convert_temp,
    format_hex,
};
use deeprust_core::telemetry::{TelemetryCollector, TelemetrySnapshot};
use deeprust_core::{DeviceInfo, ProtocolFamily};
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
use winit::window::{Window, WindowId};

// Color palette (DeepCool-inspired dark industrial theme)
const BG: u32 = 0x0e1114;
const CARD: u32 = 0x151a1f;
const CARD_BORDER: u32 = 0x242d36;
const PANEL_BG: u32 = 0x0b0e11;
const PANEL_BORDER: u32 = 0x1f2830;
const BTN_BG: u32 = 0x1c242b;
const BTN_HOVER: u32 = 0x253039;
const ACCENT: u32 = 0x009a9a;
const ACCENT_BRIGHT: u32 = 0x00d1c1;
const TEXT: u32 = 0xedf2f6;
const TEXT_DIM: u32 = 0x8b9aa8;
const TEXT_MUTED: u32 = 0x4f5e6c;
const SEG_DIM: u32 = 0x1a2229;
const AMBER: u32 = 0xf59e0b;
const RED: u32 = 0xef4444;
const GREEN: u32 = 0x10b981;

const BASE_W: i32 = 780;
const BASE_H: i32 = 522;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    TogglePower,
    SetMode(DisplayMode),
    ToggleAutoCycle,
    SetRotate(RotateInterval),
    SetUnit(TempUnit),
    CycleFan,
    CyclePsuWatts,
    SetPollMs(u64),
    ToggleDemo,
    ToggleHex,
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
    text: TextRenderer,
    cfg: Config,
    cfg_path: PathBuf,
    collector: TelemetryCollector,
    snap: TelemetrySnapshot,
    devices: Vec<DeviceInfo>,
    conn: ConnectionMode,
    demo_mode: bool,
    show_hex: bool,
    cycle_mode: DisplayMode,
    alt_phase: bool,
    last_rotate: Instant,
    next_tick: Instant,
    last_packet: [u8; 64],
    last_active_len: usize,
    saved_until: Option<Instant>,
    cursor: (f64, f64),
    hovered: Option<Action>,
    hits: HitMap,
}

impl App {
    fn new(force_demo: bool) -> Self {
        let cfg_path = Config::default_path();
        let cfg = Config::load_or_default(&cfg_path);
        let devices = list_devices();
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
            text: TextRenderer::load_system_font(),
            cfg,
            cfg_path,
            collector,
            snap,
            devices,
            conn,
            demo_mode,
            show_hex: false,
            cycle_mode: initial_mode,
            alt_phase: false,
            last_rotate: now,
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
                .first()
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
                "SET screen_on={} mode={} auto_cycle={} unit={} rotate_secs={} poll_ms={} fan_sensor={} psu_rated_w={}",
                if self.cfg.screen_on { 1 } else { 0 },
                self.cfg.mode.as_str(),
                if self.cfg.auto_cycle { 1 } else { 0 },
                self.cfg.unit.as_str(),
                self.cfg.rotate_interval.secs(),
                self.cfg.poll_ms,
                self.cfg.fan_sensor.replace(' ', "%20"),
                self.cfg.psu_rated_w,
            );
            if ipc::send_command(&cmd).is_none() {
                let (c, _) = connect_backend(&self.cfg, &self.devices);
                self.conn = c;
            }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let mut next = self.collector.sample();
        next.apply_psu_rating(self.cfg.psu_rated_w);
        self.snap = next;
        let fan_rpm = self.snap.fan_rpm(&self.cfg.fan_sensor);
        if self.last_rotate.elapsed() >= Duration::from_secs(self.cfg.rotate_interval.secs()) {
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
        if let Some(ref win) = self.window {
            win.request_redraw();
        }
    }

    fn handle_action(&mut self, action: Action) {
        let mut sync_hw = false;
        match action {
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
            #[cfg(target_os = "windows")]
            Action::RunAsAdmin => {
                if relaunch_elevated() {
                    std::process::exit(0);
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
            Action::SaveConfig => {
                if self.cfg.save(&self.cfg_path).is_ok() {
                    self.saved_until = Some(Instant::now() + Duration::from_secs(2));
                }
            }
        }
        if sync_hw {
            self.notify_daemon_if_active();
            self.push_packet();
        }
        if let Some(ref win) = self.window {
            win.request_redraw();
        }
    }

    fn render(&mut self) {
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
        let scale = (uw as f32 / BASE_W as f32).min(uh as f32 / BASE_H as f32).max(0.5);
        let s = |v: i32| (v as f32 * scale).round() as i32;
        let sf = |v: f32| v * scale;

        let ox = ((uw as i32) - s(BASE_W)) / 2;
        let oy = ((uh as i32) - s(BASE_H)) / 2;
        let r = |x: i32, y: i32, rw: i32, rh: i32| Rect::new(ox + s(x), oy + s(y), s(rw), s(rh));

        let mut fb = Canvas::new(&mut buffer, uw, uh);
        fb.clear(BG);
        self.hits.clear();

        // Top header bar
        self.text.draw(&mut fb, (ox + s(24)) as f32, (oy + s(18)) as f32, "DeepRust", sf(24.0), TEXT);
        self.text.draw(
            &mut fb,
            (ox + s(138)) as f32,
            (oy + s(27)) as f32,
            "CH270 DIGITAL  •  NATIVE RUST",
            sf(11.0),
            TEXT_DIM,
        );

        let (badge_txt, badge_dot) = match &self.conn {
            ConnectionMode::Daemon if !self.demo_mode => ("DAEMON LIVE", GREEN),
            ConnectionMode::Direct(d) if !self.demo_mode => {
                if d.info.pid == 0x0016 {
                    ("CH270 3633:0016", GREEN)
                } else {
                    ("USB CONNECTED", GREEN)
                }
            }
            _ if self.demo_mode => ("DEMO TELEMETRY", AMBER),
            ConnectionMode::None(_) => {
                if let Some(d) = self.devices.first() {
                    if d.pid == 0x0016 {
                        ("CH270 BUSY / RO", AMBER)
                    } else {
                        ("DEVICE BUSY", AMBER)
                    }
                } else {
                    ("NO DEVICE", RED)
                }
            }
            _ => ("DEMO TELEMETRY", AMBER),
        };
        let badge_rect = r(572, 18, 184, 30);
        fb.fill_rounded_rect(badge_rect, sf(15.0), CARD, Some(CARD_BORDER));
        fb.fill_circle(
            (badge_rect.x + s(16)) as f32,
            (badge_rect.y + s(15)) as f32,
            sf(4.5),
            badge_dot,
        );
        self.text.draw(
            &mut fb,
            (badge_rect.x + s(28)) as f32,
            (badge_rect.y + s(8)) as f32,
            badge_txt,
            sf(12.0),
            TEXT,
        );

        // Left card: Live CH270 Digital Display Preview
        let left_card = r(24, 62, 300, 390);
        fb.fill_rounded_rect(left_card, sf(14.0), CARD, Some(CARD_BORDER));
        let panel = r(44, 80, 260, 290);
        fb.fill_rounded_rect(panel, sf(12.0), PANEL_BG, Some(PANEL_BORDER));

        // Active telemetry metrics for currently displayed mode
        let disp_mode = if self.cfg.auto_cycle {
            self.cycle_mode
        } else {
            self.cfg.mode
        };
        let (temp_c, usage_pct, power_w, clock_mhz) = match disp_mode {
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
            SEG_DIM
        } else if temp_c >= 88.0 {
            RED
        } else if temp_c >= 75.0 {
            AMBER
        } else {
            TEXT
        };
        let lit = if on { TEXT } else { SEG_DIM };
        let accent_lit = if on { ACCENT_BRIGHT } else { SEG_DIM };

        // Top mode indicators on simulated screen
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            let mx = 74 + (i as i32) * 72;
            let active = on && disp_mode == *m;
            let mr = r(mx, 96, 56, 22);
            fb.fill_rounded_rect(
                mr,
                sf(5.0),
                if active { ACCENT } else { 0x11171c },
                Some(if active { ACCENT_BRIGHT } else { 0x1f2830 }),
            );
            let tw = self.text.measure(m.label(), sf(11.0));
            self.text.draw(
                &mut fb,
                mr.x as f32 + (mr.w as f32 - tw) * 0.5,
                (mr.y + s(5)) as f32,
                m.label(),
                sf(11.0),
                if active { 0xffffff } else { TEXT_MUTED },
            );
        }

        // 7-segment temperature
        fb.draw_7seg_number(
            ox + s(78),
            oy + s(134),
            3,
            s(28),
            s(52),
            s(9),
            if on && (disp_mode != DisplayMode::Psu || temp_c > 0.0) {
                Some(disp_temp)
            } else {
                None
            },
            temp_color,
            SEG_DIM,
        );
        self.text.draw(
            &mut fb,
            (ox + s(192)) as f32,
            (oy + s(138)) as f32,
            self.cfg.unit.symbol(),
            sf(20.0),
            if on { ACCENT_BRIGHT } else { SEG_DIM },
        );
        self.text.draw(
            &mut fb,
            (ox + s(192)) as f32,
            (oy + s(166)) as f32,
            "TEMP",
            sf(10.0),
            if on { TEXT_DIM } else { TEXT_MUTED },
        );

        // Middle row: Power (W) and Usage (%)
        let p_rect = r(58, 204, 110, 56);
        fb.fill_rounded_rect(p_rect, sf(8.0), 0x10151a, Some(0x1b232b));
        fb.draw_7seg_number(
            ox + s(68),
            oy + s(214),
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
            SEG_DIM,
        );
        self.text.draw(
            &mut fb,
            (ox + s(132)) as f32,
            (oy + s(222)) as f32,
            "W",
            sf(15.0),
            accent_lit,
        );
        self.text.draw(
            &mut fb,
            (ox + s(68)) as f32,
            (oy + s(246)) as f32,
            "POWER",
            sf(9.5),
            TEXT_MUTED,
        );

        let u_rect = r(178, 204, 110, 56);
        fb.fill_rounded_rect(u_rect, sf(8.0), 0x10151a, Some(0x1b232b));
        fb.draw_7seg_number(
            ox + s(188),
            oy + s(214),
            3,
            s(15),
            s(28),
            s(5),
            if on && (disp_mode != DisplayMode::Psu || usage_pct > 0.0) {
                Some(usage_pct.clamp(0.0, 100.0).round() as u32)
            } else {
                None
            },
            lit,
            SEG_DIM,
        );
        self.text.draw(
            &mut fb,
            (ox + s(252)) as f32,
            (oy + s(222)) as f32,
            "%",
            sf(15.0),
            accent_lit,
        );
        self.text.draw(
            &mut fb,
            (ox + s(188)) as f32,
            (oy + s(246)) as f32,
            "USAGE",
            sf(9.5),
            TEXT_MUTED,
        );

        // Rotating bottom slot: GHz <-> RPM
        let rot_rect = r(58, 270, 230, 54);
        fb.fill_rounded_rect(rot_rect, sf(8.0), 0x10151a, Some(0x1b232b));
        let fan_rpm = if disp_mode == DisplayMode::Psu && self.snap.psu_fan_rpm > 0 {
            self.snap.psu_fan_rpm.min(u16::MAX as u32) as u16
        } else {
            self.snap.fan_rpm(&self.cfg.fan_sensor)
        };
        let show_fan = (self.alt_phase && fan_rpm > 0) || disp_mode == DisplayMode::Psu;
        if show_fan {
            fb.draw_7seg_number(
                ox + s(72),
                oy + s(280),
                4,
                s(14),
                s(26),
                s(5),
                if on { Some(fan_rpm as u32) } else { None },
                lit,
                SEG_DIM,
            );
            self.text.draw(
                &mut fb,
                (ox + s(158)) as f32,
                (oy + s(287)) as f32,
                "RPM",
                sf(13.0),
                accent_lit,
            );
            self.text.draw(
                &mut fb,
                (ox + s(212)) as f32,
                (oy + s(290)) as f32,
                "FAN",
                sf(10.0),
                TEXT_DIM,
            );
        } else {
            let ghz10 = (clock_mhz / 100.0).round().clamp(0.0, 99.0) as u32;
            fb.draw_7seg_number(
                ox + s(72),
                oy + s(280),
                2,
                s(14),
                s(26),
                s(10),
                if on && disp_mode != DisplayMode::Psu {
                    Some(ghz10)
                } else {
                    None
                },
                lit,
                SEG_DIM,
            );
            fb.fill_circle((ox + s(90)) as f32, (oy + s(304)) as f32, sf(2.5), lit);
            self.text.draw(
                &mut fb,
                (ox + s(126)) as f32,
                (oy + s(287)) as f32,
                "GHz",
                sf(13.0),
                accent_lit,
            );
            self.text.draw(
                &mut fb,
                (ox + s(202)) as f32,
                (oy + s(290)) as f32,
                "CLOCK",
                sf(10.0),
                TEXT_DIM,
            );
        }

        // RAM usage bar
        let ram_pct = self.snap.ram_usage_pct.clamp(0.0, 100.0);
        self.text.draw(
            &mut fb,
            (ox + s(60)) as f32,
            (oy + s(331)) as f32,
            &format!("RAM  {:.0}%", ram_pct),
            sf(10.5),
            if on { TEXT_DIM } else { TEXT_MUTED },
        );
        let bar_bg = r(126, 333, 160, 10);
        fb.fill_rounded_rect(bar_bg, sf(5.0), 0x161d24, None);
        let fill_w = ((bar_bg.w as f32) * (ram_pct / 100.0)).round() as i32;
        if fill_w > 2 && on {
            fb.fill_rounded_rect(
                Rect::new(bar_bg.x, bar_bg.y, fill_w, bar_bg.h),
                sf(5.0),
                ACCENT_BRIGHT,
                None,
            );
        }

        // Panel caption
        self.text.draw(
            &mut fb,
            (ox + s(46)) as f32,
            (oy + s(392)) as f32,
            if !on {
                "DISPLAY STANDBY (OFF)"
            } else if self.cfg.auto_cycle {
                "LIVE CH270  •  AUTO CYCLE"
            } else {
                "LIVE CH270 PANEL PREVIEW"
            },
            sf(11.0),
            TEXT_DIM,
        );
        let src_label = if self.demo_mode { "DEMO" } else { self.snap.source_note };
        let src_w = self.text.measure(src_label, sf(10.5));
        self.text.draw(
            &mut fb,
            (ox + s(304)) as f32 - src_w,
            (oy + s(392)) as f32,
            src_label,
            sf(10.5),
            TEXT_MUTED,
        );

        // Right card: Controls
        let right_card = r(342, 62, 414, 390);
        fb.fill_rounded_rect(right_card, sf(14.0), CARD, Some(CARD_BORDER));

        // Row 1: Display Power
        draw_row_label(&mut self.text, &mut fb, ox + s(364), oy + s(88), "Display Power", sf(13.0));
        let pwr_btn = r(618, 80, 114, 32);
        draw_toggle(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            pwr_btn,
            self.cfg.screen_on,
            if self.cfg.screen_on { "ON" } else { "OFF" },
            Action::TogglePower,
            sf,
        );

        // Row 2: Mode selector (CPU / GPU / PSU / AUTO)
        draw_row_label(&mut self.text, &mut fb, ox + s(364), oy + s(134), "Telemetry Mode", sf(13.0));
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            let br = r(526 + (i as i32) * 52, 126, 49, 32);
            draw_chip(
                &mut self.text,
                &mut self.hits,
                self.hovered,
                &mut fb,
                br,
                m.label(),
                !self.cfg.auto_cycle && self.cfg.mode == *m,
                Action::SetMode(*m),
                sf,
            );
        }
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(682, 126, 50, 32),
            "AUTO",
            self.cfg.auto_cycle,
            Action::ToggleAutoCycle,
            sf,
        );

        // Row 3: Rotation interval
        draw_row_label(&mut self.text, &mut fb, ox + s(364), oy + s(180), "Rotate Interval", sf(13.0));
        for (i, rot) in RotateInterval::ALL.iter().enumerate() {
            let br = r(526 + (i as i32) * 70, 172, 66, 32);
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
                br,
                lbl,
                self.cfg.rotate_interval == *rot,
                Action::SetRotate(*rot),
                sf,
            );
        }

        // Row 4: Temperature unit
        draw_row_label(&mut self.text, &mut fb, ox + s(364), oy + s(226), "Temp Unit", sf(13.0));
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(526, 218, 101, 32),
            "Celsius (°C)",
            self.cfg.unit == TempUnit::Celsius,
            Action::SetUnit(TempUnit::Celsius),
            sf,
        );
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            r(631, 218, 101, 32),
            "Fahrenheit (°F)",
            self.cfg.unit == TempUnit::Fahrenheit,
            Action::SetUnit(TempUnit::Fahrenheit),
            sf,
        );

        // Row 5: Poll interval
        draw_row_label(&mut self.text, &mut fb, ox + s(364), oy + s(272), "Poll Rate", sf(13.0));
        for (i, ms) in [500u64, 1000, 2000].iter().enumerate() {
            let br = r(526 + (i as i32) * 70, 264, 66, 32);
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
                br,
                lbl,
                self.cfg.poll_ms == *ms,
                Action::SetPollMs(*ms),
                sf,
            );
        }

        // Row 6: PSU Rated wattage selector
        draw_row_label(&mut self.text, &mut fb, ox + s(364), oy + s(318), "PSU Rated", sf(13.0));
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
            r(526, 310, 206, 32),
            &psu_lbl,
            self.cfg.psu_rated_w > 0,
            Action::CyclePsuWatts,
            sf,
        );

        // Row 7: Fan sensor selector
        draw_row_label(&mut self.text, &mut fb, ox + s(364), oy + s(364), "Fan Header", sf(13.0));
        let fan_lbl = if self.cfg.fan_sensor.is_empty() {
            format!("Auto ({} RPM)", fan_rpm)
        } else {
            format!("{} ({})", self.cfg.fan_sensor, fan_rpm)
        };
        let fan_btn = r(526, 356, 206, 32);
        draw_chip(&mut self.text, &mut self.hits, self.hovered, &mut fb, fan_btn, &fan_lbl, false, Action::CycleFan, sf);

        // Bottom action buttons inside right card
        let demo_btn = r(364, 404, 114, 34);
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            demo_btn,
            if self.demo_mode { "Mode: Demo" } else { "Mode: Live" },
            self.demo_mode,
            Action::ToggleDemo,
            sf,
        );

        let hex_btn = r(488, 404, 114, 34);
        draw_chip(
            &mut self.text,
            &mut self.hits,
            self.hovered,
            &mut fb,
            hex_btn,
            "Packet Hex",
            self.show_hex,
            Action::ToggleHex,
            sf,
        );

        let save_btn = r(612, 404, 120, 34);
        let save_lbl = if self.saved_until.is_some() {
            "Saved!"
        } else {
            "Save Config"
        };
        let save_hovered = self.hovered == Some(Action::SaveConfig);
        fb.fill_rounded_rect(
            save_btn,
            sf(8.0),
            if self.saved_until.is_some() {
                GREEN
            } else if save_hovered {
                ACCENT_BRIGHT
            } else {
                ACCENT
            },
            None,
        );
        let sw = self.text.measure(save_lbl, sf(12.5));
        self.text.draw(
            &mut fb,
            save_btn.x as f32 + (save_btn.w as f32 - sw) * 0.5,
            (save_btn.y + s(9)) as f32,
            save_lbl,
            sf(12.5),
            0xffffff,
        );
        self.hits.push(save_btn, Action::SaveConfig);

        // Bottom status / Packet Inspector bar
        let foot = r(24, 464, 732, 42);
        fb.fill_rounded_rect(foot, sf(10.0), CARD, Some(CARD_BORDER));
        if self.show_hex {
            let hex = format_hex(&self.last_packet[..self.last_active_len.min(28)]);
            let chk = if self.last_active_len >= 2 {
                self.last_packet[self.last_active_len - 2]
            } else {
                0
            };
            self.text.draw(
                &mut fb,
                (foot.x + s(14)) as f32,
                (foot.y + s(13)) as f32,
                &format!(
                    "TX ({}B, chk=0x{:02x}): {} ...",
                    self.last_active_len, chk, hex
                ),
                sf(11.0),
                ACCENT_BRIGHT,
            );
        } else if self.snap.needs_admin && !self.demo_mode {
            self.text.draw(
                &mut fb,
                (foot.x + s(14)) as f32,
                (foot.y + s(13)) as f32,
                "CPU temp/power/fan require Admin (PawnIO) or HWiNFO64",
                sf(11.0),
                AMBER,
            );
            #[cfg(target_os = "windows")]
            {
                let ab = r(626, 470, 118, 30);
                let ah = self.hovered == Some(Action::RunAsAdmin);
                fb.fill_rounded_rect(
                    ab,
                    sf(7.0),
                    if ah { 0xffb224 } else { AMBER },
                    None,
                );
                let al = "Run as Admin";
                let aw = self.text.measure(al, sf(11.0));
                self.text.draw(
                    &mut fb,
                    ab.x as f32 + (ab.w as f32 - aw) * 0.5,
                    (ab.y + s(8)) as f32,
                    al,
                    sf(11.0),
                    0x111519,
                );
                self.hits.push(ab, Action::RunAsAdmin);
            }
        } else {
            let status_line = match &self.conn {
                ConnectionMode::Daemon => {
                    format!("Connected to deeprustd via Unix socket  |  Config: {}", self.cfg_path.display())
                }
                ConnectionMode::Direct(d) => {
                    format!(
                        "Device: {} ({:04x}:{:04x}, sn={})  |  proto={}  |  RAM: {:.0}%",
                        d.info.display_name(),
                        d.info.vid,
                        d.info.pid,
                        if d.info.serial.is_empty() { "-" } else { &d.info.serial },
                        d.info.protocol.as_str(),
                        self.snap.ram_usage_pct
                    )
                }
                ConnectionMode::None(reason) => {
                    if self.demo_mode {
                        format!("Demo mode active  |  Config: {}", self.cfg_path.display())
                    } else {
                        format!("HID note: {reason}")
                    }
                }
            };
            self.text.draw(
                &mut fb,
                (foot.x + s(14)) as f32,
                (foot.y + s(13)) as f32,
                &status_line,
                sf(11.0),
                TEXT_DIM,
            );
        }

        let _ = buffer.present();
    }
}

fn draw_row_label(text: &mut TextRenderer, fb: &mut Canvas<'_>, x: i32, y: i32, label: &str, size: f32) {
    text.draw(fb, x as f32, y as f32, label, size, TEXT);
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
    sf: impl Fn(f32) -> f32,
) {
    let is_hovered = hovered == Some(action);
    let fill = if on {
        if is_hovered {
            ACCENT_BRIGHT
        } else {
            ACCENT
        }
    } else if is_hovered {
        BTN_HOVER
    } else {
        BTN_BG
    };
    fb.fill_rounded_rect(rect, sf(16.0), fill, Some(if on { ACCENT_BRIGHT } else { CARD_BORDER }));
    let tx = if on {
        rect.x + rect.w - rect.h / 2
    } else {
        rect.x + rect.h / 2
    };
    fb.fill_circle(tx as f32, (rect.y + rect.h / 2) as f32, (rect.h as f32) * 0.34, 0xffffff);
    let lw = text.measure(label, sf(11.5));
    let lx = if on {
        rect.x as f32 + (rect.w as f32 - rect.h as f32 - lw) * 0.5 + 4.0
    } else {
        rect.x as f32 + rect.h as f32 + (rect.w as f32 - rect.h as f32 - lw) * 0.5 - 4.0
    };
    text.draw(
        fb,
        lx,
        rect.y as f32 + (rect.h as f32) * 0.28,
        label,
        sf(11.5),
        if on { 0xffffff } else { TEXT_DIM },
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
    sf: impl Fn(f32) -> f32,
) {
    let is_hovered = hovered == Some(action);
    let fill = if active {
        ACCENT
    } else if is_hovered {
        BTN_HOVER
    } else {
        BTN_BG
    };
    let border = if active { ACCENT_BRIGHT } else { CARD_BORDER };
    fb.fill_rounded_rect(rect, sf(8.0), fill, Some(border));
    let lw = text.measure(label, sf(11.5));
    text.draw(
        fb,
        rect.x as f32 + (rect.w as f32 - lw) * 0.5,
        rect.y as f32 + (rect.h as f32) * 0.28,
        label,
        sf(11.5),
        if active { 0xffffff } else { TEXT },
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
                (ConnectionMode::None("device busy or unreadable".to_string()), true)
            }
        }
        Err(e) => (ConnectionMode::None(e.to_string()), true),
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("DeepRust — CH270 Digital")
            .with_inner_size(LogicalSize::new(BASE_W as f64, BASE_H as f64))
            .with_min_inner_size(LogicalSize::new(620.0, 380.0));
        let window = Rc::new(event_loop.create_window(attrs).expect("create window"));
        let context = Context::new(window.clone()).expect("softbuffer context");
        let surface = Surface::new(&context, window.clone()).expect("softbuffer surface");
        self.window = Some(window.clone());
        self.context = Some(context);
        self.surface = Some(surface);
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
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

#[cfg(target_os = "windows")]
fn relaunch_elevated() -> bool {
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show_cmd: i32,
        ) -> isize;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let op: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = exe
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let rc = unsafe { ShellExecuteW(0, op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    rc > 32
}

fn main() {
    let force_demo = std::env::args().any(|a| a == "--demo");
    let event_loop = EventLoop::new().expect("event loop");
    let mut app = App::new(force_demo);
    let _ = event_loop.run_app(&mut app);
}
