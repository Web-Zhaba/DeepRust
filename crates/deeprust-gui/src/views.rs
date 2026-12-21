//! Screen renderers and flat matte industrial widgets for `deeprust-gui`.
//!
//! Covers all 6 DeepCool-parity screens using `docs/DESIGN.md` warm-tinted neutrals
//! and the Rust Orange accent (zero gradients, zero neon glows, zero pure `#000`/`#fff`).

use crate::i18n::Strings;
use crate::render::{Canvas, Rect, TextRenderer, VectorIcon};
use crate::{fill_rect, truncate_to_width, Action, ConnectionMode, HitMap, Page, Palette};
use deeprust_core::config::{Config, DisplayMode, Language, RotateInterval, TempUnit, Theme};
use deeprust_core::fan_control::{
    evaluate_curve, CurvePoint, FanChannelConfig, FanChannelState, FanControlConfig,
    FanControllerStatus, FanPreset, PawnIoSetupState,
};
use deeprust_core::protocol::convert_temp;
use deeprust_core::sysinfo::SystemSpecs;
use deeprust_core::telemetry::TelemetrySnapshot;
use deeprust_core::{DeviceInfo, ProtocolFamily};

// Full window logical geometry (matching docs/DESIGN.md & DeepCool 1.2.18 layout).
pub const BASE_W: i32 = 1060;
pub const BASE_H: i32 = 700;
pub const FULL_MIN_W: f64 = 860.0;
pub const FULL_MIN_H: f64 = 580.0;

pub const COMPACT_W: i32 = 340;
pub const COMPACT_H: i32 = 460;
pub const COMPACT_MIN_W: f64 = 280.0;
pub const COMPACT_MIN_H: f64 = 380.0;

pub const HEADER_H: i32 = 52;
pub const RAIL_W: i32 = 60;
pub const FOOTER_H: i32 = 26;

pub const ALERT_STEP_C: i8 = 2;
pub const GITHUB_URL: &str = "https://github.com/Web-Zhaba/DeepRust";

// Shared fan-curve & smoothness-slider logical geometry (rendering == hit/drag math).
pub const FAN_CHART_PLOT_X: i32 = 562;
pub const FAN_CHART_PLOT_Y: i32 = 326;
pub const FAN_CHART_PLOT_W: i32 = 434;
pub const FAN_CHART_PLOT_H: i32 = 272;

pub const FAN_SLIDER_X0: i32 = 124;
pub const FAN_SLIDER_X1: i32 = 472;
pub const FAN_SLIDER_UP_Y: i32 = 540;
pub const FAN_SLIDER_DOWN_Y: i32 = 600;

pub const STORAGE_CARD_RECT: Rect = Rect::new(408, 382, 304, 266);
pub const STORAGE_VP_RECT: Rect = Rect::new(424, 496, 268, 138);
pub const SPECS_VP_RECT: Rect = Rect::new(112, 134, 892, 504);
pub const DEVICES_VP_RECT: Rect = Rect::new(84, 140, 952, 504);
pub const SETTINGS_VP_RECT: Rect = Rect::new(108, 88, 900, 548);
pub const FAN_STRIP_VP_RECT: Rect = Rect::new(92, 166, 936, 94);

pub const FAN_CARD_W: i32 = 176;
pub const FAN_CARD_GAP: i32 = 14;

/// State snapshot passed to pure screen renderers.
pub struct ViewContext<'a> {
    pub cfg: &'a Config,
    pub cfg_path_str: &'a str,
    pub log_path_str: &'a str,
    pub fan_cfg: &'a FanControlConfig,
    pub fan_states: &'a [FanChannelState],
    pub fan_status: &'a FanControllerStatus,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub pawnio_setup: &'a PawnIoSetupState,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub pawnio_setup_pending: bool,
    pub snap: &'a TelemetrySnapshot,
    pub specs: &'a SystemSpecs,
    pub devices: &'a [DeviceInfo],
    pub selected_dev_idx: usize,
    pub selected_gpu_idx: usize,
    pub selected_fan_idx: usize,
    pub editing_fan: Option<usize>,
    pub edit_fan_buf: &'a str,
    pub fan_curve_drag_idx: Option<usize>,
    pub flash_mb_hint: bool,
    pub conn: &'a ConnectionMode,
    pub cur_proto: ProtocolFamily,
    pub active_mode: DisplayMode,
    pub effective_screen_on: bool,
    pub alt_phase: bool,
    pub demo_mode: bool,
    pub autostart_on: bool,
    pub show_hex: bool,
    pub saved_flash: bool,
    pub copied_flash: bool,
    pub tx_summary: &'a str,
    pub log_tail: &'a str,
    pub discovered_fans: &'a [(String, String)],
    pub storage_scroll: f32,
    pub specs_scroll: f32,
    pub devices_scroll: f32,
    pub settings_scroll: f32,
    pub fan_strip_scroll: f32,
    pub hovered: Option<Action>,
    pub cursor_px: (i32, i32),
    pub scale: f32,
    pub ox: i32,
    pub oy: i32,
    pub resolved_lang: crate::i18n::ResolvedLang,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollBounds {
    pub storage_max: f32,
    pub specs_max: f32,
    pub devices_max: f32,
    pub settings_max: f32,
    pub fan_strip_max: f32,
}

#[inline]
pub fn mix_rgb(base: u32, over: u32, t: f32) -> u32 {
    let a = t.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let r = ((((base >> 16) & 0xff) as f32) * inv + (((over >> 16) & 0xff) as f32) * a)
        .round()
        .clamp(0.0, 255.0) as u32;
    let g = ((((base >> 8) & 0xff) as f32) * inv + (((over >> 8) & 0xff) as f32) * a)
        .round()
        .clamp(0.0, 255.0) as u32;
    let b = (((base & 0xff) as f32) * inv + ((over & 0xff) as f32) * a)
        .round()
        .clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

/// Format network throughput cleanly (`KB/s` below 1024, `MB/s` at or above 1024).
pub fn format_net_rate(kb_s: f32) -> String {
    let v = if kb_s.is_finite() { kb_s.max(0.0) } else { 0.0 };
    if v >= 1024.0 {
        format!("{:.1} MB/s", v / 1024.0)
    } else if v < 0.05 {
        "0 KB/s".to_string()
    } else if v < 10.0 {
        format!("{v:.1} KB/s")
    } else {
        format!("{v:.0} KB/s")
    }
}

/// Format disk throughput cleanly (`0 MB/s`, `4.8 MB/s`, `312 MB/s`).
pub fn format_io_rate(mb_s: f32) -> String {
    let v = if mb_s.is_finite() { mb_s.max(0.0) } else { 0.0 };
    if v < 0.05 {
        "0 MB/s".to_string()
    } else if v < 100.0 {
        format!("{v:.1} MB/s")
    } else {
        format!("{v:.0} MB/s")
    }
}

/// Format RAM / VRAM megabytes as compact gigabytes.
pub fn mb_to_gb_rounded(mb: u64) -> u64 {
    (mb + 512) / 1024
}

/// Convert a `(temp_c, pwm_pct)` point into screen pixel coordinates inside the fan chart plot.
pub fn curve_point_to_screen(pt: CurvePoint, ox: i32, oy: i32, scale: f32) -> (f32, f32) {
    let tx = (pt.temp_c.min(100) as f32) / 100.0;
    let py = (pt.pwm_pct.min(100) as f32) / 100.0;
    let x = ox as f32 + (FAN_CHART_PLOT_X as f32 + tx * FAN_CHART_PLOT_W as f32) * scale;
    let y = oy as f32 + (FAN_CHART_PLOT_Y as f32 + (1.0 - py) * FAN_CHART_PLOT_H as f32) * scale;
    (x, y)
}

/// Convert screen pixel coordinates back into a clamped `(temp_c, pwm_pct)` curve point.
pub fn screen_to_curve_point(px: f32, py: f32, ox: i32, oy: i32, scale: f32) -> CurvePoint {
    let s = scale.max(0.1);
    let lx = (px - ox as f32) / s - FAN_CHART_PLOT_X as f32;
    let ly = (py - oy as f32) / s - FAN_CHART_PLOT_Y as f32;
    let tx = (lx / FAN_CHART_PLOT_W as f32).clamp(0.0, 1.0);
    let ty = (1.0 - ly / FAN_CHART_PLOT_H as f32).clamp(0.0, 1.0);
    CurvePoint::new((tx * 100.0).round() as u8, (ty * 100.0).round() as u8)
}

/// Clamp a dragged control point so its temperature stays ordered between adjacent points.
pub fn clamp_curve_point_ordered(
    curve: &[CurvePoint; 5],
    idx: usize,
    candidate: CurvePoint,
) -> CurvePoint {
    let min_t = if idx == 0 {
        0
    } else {
        curve[idx - 1].temp_c.saturating_add(2).min(100)
    };
    let max_t = if idx + 1 >= curve.len() {
        100
    } else {
        curve[idx + 1].temp_c.saturating_sub(2).max(min_t)
    };
    CurvePoint::new(
        candidate.temp_c.clamp(min_t, max_t),
        candidate.pwm_pct.min(100),
    )
}

/// Map a screen X coordinate onto the nearest discrete 5-step slider value (`0..=4`).
pub fn screen_x_to_step(px: f32, ox: i32, scale: f32) -> u8 {
    let s = scale.max(0.1);
    let lx = (px - ox as f32) / s;
    let frac =
        ((lx - FAN_SLIDER_X0 as f32) / (FAN_SLIDER_X1 - FAN_SLIDER_X0) as f32).clamp(0.0, 1.0);
    (frac * 4.0).round() as u8
}

/// Return the fan curve control point index hit by `(px, py)` within a generous hit radius.
pub fn hit_test_curve_point(
    curve: &[CurvePoint; 5],
    px: f32,
    py: f32,
    ox: i32,
    oy: i32,
    scale: f32,
) -> Option<usize> {
    let hit_r = 14.0 * scale.max(0.6);
    let hit_r2 = hit_r * hit_r;
    let mut best: Option<(usize, f32)> = None;
    for (i, pt) in curve.iter().enumerate() {
        let (sx, sy) = curve_point_to_screen(*pt, ox, oy, scale);
        let dx = px - sx;
        let dy = py - sy;
        let d2 = dx * dx + dy * dy;
        if d2 <= hit_r2 && best.is_none_or(|(_, bd2)| d2 < bd2) {
            best = Some((i, d2));
        }
    }
    best.map(|(i, _)| i)
}

/// Check if `(px, py)` hits either discrete smoothness slider track.
pub fn hit_test_smooth_slider(px: f32, py: f32, ox: i32, oy: i32, scale: f32) -> Option<bool> {
    let s = scale.max(0.1);
    let lx = (px - ox as f32) / s;
    let ly = (py - oy as f32) / s;
    if lx < (FAN_SLIDER_X0 - 12) as f32 || lx > (FAN_SLIDER_X1 + 12) as f32 {
        return None;
    }
    if (ly - FAN_SLIDER_UP_Y as f32).abs() <= 16.0 {
        Some(true)
    } else if (ly - FAN_SLIDER_DOWN_Y as f32).abs() <= 16.0 {
        Some(false)
    } else {
        None
    }
}

pub fn preset_label(preset: FanPreset, s: &Strings) -> &'static str {
    match preset {
        FanPreset::Silent => s.fans_preset_silent,
        FanPreset::Standard => s.fans_preset_standard,
        FanPreset::Performance => s.fans_preset_perf,
        FanPreset::FullSpeed => s.fans_preset_full,
        FanPreset::Custom => s.fans_preset_custom,
    }
}

fn preset_icon(preset: FanPreset) -> VectorIcon {
    match preset {
        FanPreset::Silent => VectorIcon::PresetSilent,
        FanPreset::Standard => VectorIcon::PresetStandard,
        FanPreset::Performance => VectorIcon::PresetPerf,
        FanPreset::FullSpeed => VectorIcon::PresetFull,
        FanPreset::Custom => VectorIcon::PresetCustom,
    }
}

fn device_category_label(proto: ProtocolFamily, s: &Strings) -> &'static str {
    match proto {
        ProtocolFamily::ChDigital06 => s.devices_case_cat,
        ProtocolFamily::LqSeries07 | ProtocolFamily::LqSeries08 => s.devices_aio_cat,
        ProtocolFamily::AkPro01
        | ProtocolFamily::AkPro02
        | ProtocolFamily::AkPro03
        | ProtocolFamily::AkPro04
        | ProtocolFamily::AkClassic => s.devices_air_cat,
    }
}

fn device_silhouette_icon(proto: ProtocolFamily) -> VectorIcon {
    match proto {
        ProtocolFamily::ChDigital06 => VectorIcon::ChassisSilhouette,
        _ => VectorIcon::CoolerSilhouette,
    }
}

fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.w).min(b.x + b.w);
    let y1 = (a.y + a.h).min(b.y + b.h);
    if x1 > x0 && y1 > y0 {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

fn push_clipped_hit(hits: &mut HitMap, rect: Rect, clip: Rect, action: Action) {
    if let Some(ir) = intersect_rect(rect, clip) {
        hits.push(ir, action);
    }
}

#[inline]
fn temp_status_color(temp_c: f32, warn_c: u8, crit_c: u8, p: &Palette, normal: u32) -> u32 {
    if temp_c >= crit_c as f32 {
        p.red
    } else if temp_c >= warn_c as f32 {
        p.amber
    } else {
        normal
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_radio(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    hovered: Option<Action>,
    fb: &mut Canvas<'_>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    label: &str,
    selected: bool,
    action: Action,
    p: &Palette,
    sf: &impl Fn(f32) -> f32,
    clip: Option<Rect>,
) {
    let rect = Rect::new(x, y, w, h);
    let hov = hovered == Some(action);
    let cy = y as f32 + h as f32 * 0.5;
    let cx = x as f32 + sf(10.0);
    let outer_r = sf(7.5);
    let ring_col = if selected {
        p.accent
    } else if hov {
        p.text_dim
    } else {
        p.card_border
    };
    fb.stroke_circle(cx, cy, outer_r, sf(1.7).max(1.2), ring_col);
    if selected {
        fb.fill_circle(cx, cy, sf(3.8), p.accent);
    }
    let lx = cx + outer_r + sf(8.0);
    let max_lw = (x + w) as f32 - lx;
    let disp = truncate_to_width(text, label, max_lw.max(12.0), sf(12.5));
    text.draw(
        fb,
        lx,
        cy - sf(7.5),
        &disp,
        sf(12.5),
        if selected {
            p.accent
        } else if hov {
            p.text
        } else {
            p.text_dim
        },
    );
    if let Some(c) = clip {
        push_clipped_hit(hits, rect, c, action);
    } else {
        hits.push(rect, action);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_switch(
    hits: &mut HitMap,
    hovered: Option<Action>,
    fb: &mut Canvas<'_>,
    rect: Rect,
    on: bool,
    action: Action,
    p: &Palette,
    sf: &impl Fn(f32) -> f32,
    clip: Option<Rect>,
) {
    let hov = hovered == Some(action);
    let fill = if on {
        if hov {
            p.accent_bright
        } else {
            p.accent
        }
    } else if hov {
        p.btn_hover
    } else {
        p.btn_bg
    };
    let border = if on { p.accent } else { p.card_border };
    fb.fill_rounded_rect(rect, rect.h as f32 * 0.5, fill, Some(border));
    let pad = (rect.h as f32) * 0.5;
    let thumb_r = (rect.h as f32) * 0.34;
    let tx = if on {
        rect.x as f32 + rect.w as f32 - pad
    } else {
        rect.x as f32 + pad
    };
    fb.fill_circle(
        tx,
        rect.y as f32 + pad,
        thumb_r.max(sf(4.0)),
        if on { p.on_accent } else { p.text_dim },
    );
    if let Some(c) = clip {
        push_clipped_hit(hits, rect, c, action);
    } else {
        hits.push(rect, action);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_chip_action(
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
    clip: Option<Rect>,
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
    let border = if active { p.accent } else { p.card_border };
    fb.fill_rounded_rect(rect, sf(6.0), fill, Some(border));
    let fs = sf(11.0);
    let disp = truncate_to_width(text, label, (rect.w as f32 - sf(10.0)).max(6.0), fs);
    let lw = text.measure(&disp, fs);
    text.draw(
        fb,
        rect.x as f32 + (rect.w as f32 - lw) * 0.5,
        rect.y as f32 + (rect.h as f32 - fs) * 0.5 - sf(0.5),
        &disp,
        fs,
        if active { p.on_accent } else { p.text },
    );
    if let Some(c) = clip {
        push_clipped_hit(hits, rect, c, action);
    } else {
        hits.push(rect, action);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_outline_btn(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    hovered: Option<Action>,
    fb: &mut Canvas<'_>,
    rect: Rect,
    label: &str,
    outline_color: u32,
    filled_done: bool,
    action: Action,
    p: &Palette,
    sf: &impl Fn(f32) -> f32,
    clip: Option<Rect>,
) {
    let hov = hovered == Some(action);
    let fill = if filled_done {
        p.green
    } else if hov {
        mix_rgb(p.card, outline_color, 0.14)
    } else {
        p.card
    };
    let border = if filled_done { p.green } else { outline_color };
    let fg = if filled_done {
        p.on_accent
    } else {
        outline_color
    };
    fb.fill_rounded_rect(rect, sf(6.0), fill, Some(border));
    let fs = sf(12.0);
    let disp = truncate_to_width(text, label, (rect.w as f32 - sf(14.0)).max(8.0), fs);
    let lw = text.measure(&disp, fs);
    text.draw(
        fb,
        rect.x as f32 + (rect.w as f32 - lw) * 0.5,
        rect.y as f32 + (rect.h as f32 - fs) * 0.5 - sf(0.5),
        &disp,
        fs,
        fg,
    );
    if let Some(c) = clip {
        push_clipped_hit(hits, rect, c, action);
    } else {
        hits.push(rect, action);
    }
}

fn draw_scrollbar(fb: &mut Canvas<'_>, track: Rect, scroll: f32, max_scroll: f32, p: &Palette) {
    if max_scroll <= 1.0 || track.h <= 16 {
        return;
    }
    let w = track.w.max(3);
    let r = (w as f32) * 0.5;
    let track_r = Rect::new(track.x, track.y, w, track.h);
    fb.fill_rounded_rect(track_r, r, p.panel_track, None);
    let ratio = (track.h as f32 / (track.h as f32 + max_scroll)).clamp(0.14, 0.9);
    let thumb_h = ((track.h as f32) * ratio).round().max(18.0) as i32;
    let frac = (scroll / max_scroll).clamp(0.0, 1.0);
    let thumb_y = track.y + ((track.h - thumb_h) as f32 * frac).round() as i32;
    fb.fill_rounded_rect(
        Rect::new(track.x, thumb_y, w, thumb_h),
        r,
        p.card_border,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_dual_arc_gauge(
    text: &mut TextRenderer,
    fb: &mut Canvas<'_>,
    cx: f32,
    cy: f32,
    temp_c: f32,
    usage_pct: f32,
    warn_c: u8,
    crit_c: u8,
    unit: TempUnit,
    load_label: &str,
    p: &Palette,
    sf: &impl Fn(f32) -> f32,
) {
    const START_DEG: f32 = 148.0;
    const SWEEP_DEG: f32 = 244.0;
    let outer_r = sf(80.0);
    let inner_r = sf(66.0);
    let outer_t = sf(6.5);
    let inner_t = sf(5.5);

    // Track arcs
    fb.draw_arc_ring(
        cx,
        cy,
        outer_r,
        outer_t,
        START_DEG,
        SWEEP_DEG,
        p.panel_track,
    );
    fb.draw_arc_ring(
        cx,
        cy,
        inner_r,
        inner_t,
        START_DEG,
        SWEEP_DEG,
        p.panel_track,
    );

    // Outer arc: temperature 0..120 °C
    let temp_frac = (temp_c / 120.0).clamp(0.0, 1.0);
    let temp_col = temp_status_color(temp_c, warn_c, crit_c, p, p.accent);
    if temp_frac > 0.005 {
        fb.draw_arc_ring(
            cx,
            cy,
            outer_r,
            outer_t,
            START_DEG,
            SWEEP_DEG * temp_frac,
            temp_col,
        );
    }

    // Critical temperature red radial tick mark on outer arc
    let crit_frac = (crit_c as f32 / 120.0).clamp(0.0, 1.0);
    let crit_ang = START_DEG + SWEEP_DEG * crit_frac;
    fb.draw_radial_tick(cx, cy, outer_r, sf(11.0), crit_ang, sf(2.0).max(1.4), p.red);

    // Inner arc: utilization 0..100 %
    let usage_frac = (usage_pct / 100.0).clamp(0.0, 1.0);
    if usage_frac > 0.005 {
        fb.draw_arc_ring(
            cx,
            cy,
            inner_r,
            inner_t,
            START_DEG,
            SWEEP_DEG * usage_frac,
            mix_rgb(p.accent, p.accent_bright, 0.35),
        );
    }

    // Range labels (0 °C .. 120 °C or °F) placed cleanly outside arc endpoints
    let lo_lbl = if unit == TempUnit::Fahrenheit {
        "32 °F"
    } else {
        "0 °C"
    };
    let hi_lbl = if unit == TempUnit::Fahrenheit {
        "248 °F"
    } else {
        "120 °C"
    };
    let lbl_fs = sf(10.0);
    let lo_w = text.measure(lo_lbl, lbl_fs);
    let end_left = START_DEG.to_radians();
    let end_right = (START_DEG + SWEEP_DEG).to_radians();
    let arc_end_y = cy + end_left.sin() * outer_r - sf(8.0);
    text.draw(
        fb,
        cx + end_left.cos() * outer_r - sf(12.0) - lo_w,
        arc_end_y,
        lo_lbl,
        lbl_fs,
        p.text_muted,
    );
    text.draw(
        fb,
        cx + end_right.cos() * outer_r + sf(12.0),
        arc_end_y,
        hi_lbl,
        lbl_fs,
        p.text_muted,
    );

    // Centered load label + big percentage
    let sub_fs = sf(11.5);
    let load_disp = truncate_to_width(text, load_label, sf(94.0), sub_fs);
    let load_w = text.measure(&load_disp, sub_fs);
    text.draw(
        fb,
        cx - load_w * 0.5,
        cy - sf(28.0),
        &load_disp,
        sub_fs,
        p.text_dim,
    );

    let pct_str = format!("{}", usage_pct.clamp(0.0, 100.0).round() as u32);
    let big_fs = sf(38.0);
    let unit_fs = sf(13.5);
    let num_w = text.measure(&pct_str, big_fs);
    let sym_w = text.measure("%", unit_fs);
    let total_w = num_w + sf(3.0) + sym_w;
    text.draw(
        fb,
        cx - total_w * 0.5,
        cy - sf(8.0),
        &pct_str,
        big_fs,
        p.text,
    );
    text.draw(
        fb,
        cx - total_w * 0.5 + num_w + sf(3.0),
        cy + sf(11.0),
        "%",
        unit_fs,
        p.text_dim,
    );
}

// ---------------------------------------------------------------------------
// Screen 1 — Monitoring Dashboard
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_dashboard(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    fb: &mut Canvas<'_>,
    ctx: &ViewContext<'_>,
    p: &Palette,
    s: &Strings,
    r: &impl Fn(i32, i32, i32, i32) -> Rect,
    si: &impl Fn(i32) -> i32,
    sf: &impl Fn(f32) -> f32,
    scrolls: &mut ScrollBounds,
) {
    let unit = ctx.cfg.unit;
    let unit_sym = unit.symbol();

    // --- Top Row: CPU & GPU Cards ---
    let cpu_card = r(84, 76, 466, 286);
    fb.fill_rounded_rect(cpu_card, sf(12.0), p.card, Some(p.card_border));
    fb.draw_icon(VectorIcon::CpuChip, r(106, 94, 22, 22), p.text, p.accent);
    text.draw(
        fb,
        (ctx.ox + si(134)) as f32,
        (ctx.oy + si(95)) as f32,
        "CPU",
        sf(15.5),
        p.text,
    );
    if !ctx.snap.cpu_name.is_empty() {
        let name_disp = truncate_to_width(text, &ctx.snap.cpu_name, sf(290.0), sf(13.0));
        let nw = text.measure(&name_disp, sf(13.0));
        text.draw(
            fb,
            (ctx.ox + si(528)) as f32 - nw,
            (ctx.oy + si(96)) as f32,
            &name_disp,
            sf(13.0),
            p.text_dim,
        );
    }

    draw_dual_arc_gauge(
        text,
        fb,
        (ctx.ox + si(218)) as f32,
        (ctx.oy + si(232)) as f32,
        ctx.snap.cpu_temp_c,
        ctx.snap.cpu_usage_pct,
        ctx.cfg.warn_temp_c,
        ctx.cfg.crit_temp_c,
        unit,
        s.dash_cpu_load,
        p,
        sf,
    );

    let cpu_temp_disp = convert_temp(ctx.snap.cpu_temp_c, unit).max(0.0).round() as u32;
    let cpu_metrics = [
        (
            if ctx.snap.cpu_clock_mhz > 0.0 {
                format!("{:.0} MHz", ctx.snap.cpu_clock_mhz)
            } else {
                "—".to_string()
            },
            s.dash_cpu_clock,
            p.accent,
        ),
        (
            if ctx.snap.cpu_temp_c > 0.0 {
                format!("{cpu_temp_disp} {unit_sym}")
            } else {
                "—".to_string()
            },
            s.dash_cpu_temp,
            temp_status_color(
                ctx.snap.cpu_temp_c,
                ctx.cfg.warn_temp_c,
                ctx.cfg.crit_temp_c,
                p,
                p.accent,
            ),
        ),
        (
            if ctx.snap.cpu_power_w > 0.0 {
                format!("{:.0} W", ctx.snap.cpu_power_w)
            } else {
                "—".to_string()
            },
            s.dash_cpu_power,
            p.accent,
        ),
    ];
    for (i, (val, lbl, col)) in cpu_metrics.iter().enumerate() {
        let my = 148 + (i as i32) * 60;
        text.draw(
            fb,
            (ctx.ox + si(346)) as f32,
            (ctx.oy + si(my)) as f32,
            val,
            sf(17.5),
            *col,
        );
        let ldisp = truncate_to_width(text, lbl, sf(184.0), sf(11.5));
        text.draw(
            fb,
            (ctx.ox + si(346)) as f32,
            (ctx.oy + si(my + 24)) as f32,
            &ldisp,
            sf(11.5),
            p.text_dim,
        );
    }

    // GPU Card
    let gpu_card = r(570, 76, 466, 286);
    fb.fill_rounded_rect(gpu_card, sf(12.0), p.card, Some(p.card_border));
    fb.draw_icon(VectorIcon::GpuCard, r(592, 94, 22, 22), p.text, p.accent);
    text.draw(
        fb,
        (ctx.ox + si(620)) as f32,
        (ctx.oy + si(95)) as f32,
        "GPU",
        sf(15.5),
        p.text,
    );

    let (gpu_name, gpu_temp_c, gpu_usage_pct, gpu_clock_mhz, vram_used_mb, vram_total_mb) =
        if let Some(g) = ctx
            .snap
            .gpus
            .get(ctx.selected_gpu_idx)
            .or_else(|| ctx.snap.gpus.first())
        {
            (
                g.name.as_str(),
                g.temp_c,
                g.usage_pct,
                g.clock_mhz,
                g.vram_used_mb,
                g.vram_total_mb,
            )
        } else {
            (
                "—",
                ctx.snap.gpu_temp_c,
                ctx.snap.gpu_usage_pct,
                ctx.snap.gpu_clock_mhz,
                ctx.snap.gpu_vram_used_mb,
                ctx.snap.gpu_vram_total_mb,
            )
        };

    let multi_gpu = ctx.snap.gpus.len() > 1;
    let max_gpu_w = if multi_gpu { sf(262.0) } else { sf(290.0) };
    let gpu_name_disp = truncate_to_width(text, gpu_name, max_gpu_w, sf(13.0));
    let gnw = text.measure(&gpu_name_disp, sf(13.0));
    let sel_right = ctx.ox + si(1014);
    if multi_gpu {
        let chev_x = sel_right - si(16);
        let name_x = chev_x as f32 - sf(6.0) - gnw;
        let sel_rect = Rect::new(
            (name_x - sf(8.0)).round() as i32,
            ctx.oy + si(88),
            (sel_right - (name_x - sf(8.0)).round() as i32).max(20),
            si(32),
        );
        if ctx.hovered == Some(Action::CycleDashboardGpu) {
            fb.fill_rounded_rect(sel_rect, sf(6.0), p.btn_hover, Some(p.card_border));
        }
        text.draw(
            fb,
            name_x,
            (ctx.oy + si(96)) as f32,
            &gpu_name_disp,
            sf(13.0),
            if ctx.hovered == Some(Action::CycleDashboardGpu) {
                p.text
            } else {
                p.text_dim
            },
        );
        fb.draw_icon(
            VectorIcon::ChevronDown,
            Rect::new(chev_x, ctx.oy + si(96), si(16), si(16)),
            p.text_dim,
            p.accent,
        );
        hits.push(sel_rect, Action::CycleDashboardGpu);
    } else {
        text.draw(
            fb,
            sel_right as f32 - gnw,
            (ctx.oy + si(96)) as f32,
            &gpu_name_disp,
            sf(13.0),
            p.text_dim,
        );
    }

    draw_dual_arc_gauge(
        text,
        fb,
        (ctx.ox + si(704)) as f32,
        (ctx.oy + si(232)) as f32,
        gpu_temp_c,
        gpu_usage_pct,
        ctx.cfg.warn_temp_c,
        ctx.cfg.crit_temp_c,
        unit,
        s.dash_cpu_load,
        p,
        sf,
    );

    let gpu_temp_disp = convert_temp(gpu_temp_c, unit).max(0.0).round() as u32;
    let vram_str = if vram_total_mb > 0 {
        format!(
            "{}/{} GB",
            mb_to_gb_rounded(vram_used_mb),
            mb_to_gb_rounded(vram_total_mb)
        )
    } else {
        "—".to_string()
    };
    let gpu_metrics = [
        (
            if gpu_clock_mhz > 0.0 {
                format!("{gpu_clock_mhz:.0} MHz")
            } else {
                "—".to_string()
            },
            s.dash_gpu_clock,
            p.accent,
        ),
        (
            if gpu_temp_c > 0.0 {
                format!("{gpu_temp_disp} {unit_sym}")
            } else {
                "—".to_string()
            },
            s.dash_gpu_temp,
            temp_status_color(
                gpu_temp_c,
                ctx.cfg.warn_temp_c,
                ctx.cfg.crit_temp_c,
                p,
                p.accent,
            ),
        ),
        (vram_str, s.dash_gpu_vram, p.accent),
    ];
    for (i, (val, lbl, col)) in gpu_metrics.iter().enumerate() {
        let my = 148 + (i as i32) * 60;
        text.draw(
            fb,
            (ctx.ox + si(832)) as f32,
            (ctx.oy + si(my)) as f32,
            val,
            sf(17.5),
            *col,
        );
        let ldisp = truncate_to_width(text, lbl, sf(184.0), sf(11.5));
        text.draw(
            fb,
            (ctx.ox + si(832)) as f32,
            (ctx.oy + si(my + 24)) as f32,
            &ldisp,
            sf(11.5),
            p.text_dim,
        );
    }

    // --- Bottom Row: Memory, Storage, Network Cards ---
    // Memory Card
    let mem_card = r(84, 382, 304, 266);
    fb.fill_rounded_rect(mem_card, sf(12.0), p.card, Some(p.card_border));
    fb.draw_icon(
        VectorIcon::MemoryStick,
        r(106, 402, 22, 20),
        p.text,
        p.accent,
    );
    let mem_title = truncate_to_width(text, s.dash_memory, sf(236.0), sf(14.5));
    text.draw(
        fb,
        (ctx.ox + si(134)) as f32,
        (ctx.oy + si(402)) as f32,
        &mem_title,
        sf(14.5),
        p.text,
    );

    let ram_pct = ctx.snap.ram_usage_pct.clamp(0.0, 100.0);
    let ram_used_gb = ctx.snap.ram_used_mb / 1024;
    let ram_total_gb = ctx.snap.ram_total_mb / 1024;
    let ram_ratio_str = if ctx.snap.ram_total_mb > 0 {
        format!("{ram_used_gb}/{ram_total_gb} GB")
    } else {
        "—".to_string()
    };
    fb.draw_hatched_bar(
        r(104, 444, 264, 46),
        sf(3.0),
        ram_pct / 100.0,
        p.accent,
        p.hatch,
        p.panel_slot,
        Some(p.card_border),
    );
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(498)) as f32,
        &ram_ratio_str,
        sf(11.5),
        p.text_dim,
    );
    let ram_pct_str = format!("{ram_pct:.0}%");
    let rpw = text.measure(&ram_pct_str, sf(11.5));
    text.draw(
        fb,
        (ctx.ox + si(368)) as f32 - rpw,
        (ctx.oy + si(498)) as f32,
        &ram_pct_str,
        sf(11.5),
        p.text_dim,
    );

    let freq_str = if ctx.snap.ram_speed_mhz > 0 {
        format!("{} MHz", ctx.snap.ram_speed_mhz)
    } else {
        "—".to_string()
    };
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(536)) as f32,
        &freq_str,
        sf(16.5),
        p.accent,
    );
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(559)) as f32,
        s.dash_mem_freq,
        sf(11.5),
        p.text_dim,
    );
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(590)) as f32,
        &ram_ratio_str,
        sf(16.5),
        p.accent,
    );
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(613)) as f32,
        s.dash_mem_usage,
        sf(11.5),
        p.text_dim,
    );

    // Storage Card
    let sto_card = r(
        STORAGE_CARD_RECT.x,
        STORAGE_CARD_RECT.y,
        STORAGE_CARD_RECT.w,
        STORAGE_CARD_RECT.h,
    );
    fb.fill_rounded_rect(sto_card, sf(12.0), p.card, Some(p.card_border));

    // Scrollable disk list rendered first, then masked cleanly at top/bottom by solid card fill.
    let disk_row_h = 56;
    let total_disks_h = (ctx.snap.disks.len() as i32) * disk_row_h;
    scrolls.storage_max = (total_disks_h - STORAGE_VP_RECT.h).max(0) as f32;
    let sto_scroll = ctx.storage_scroll.clamp(0.0, scrolls.storage_max);

    if ctx.snap.disks.is_empty() {
        text.draw(
            fb,
            (ctx.ox + si(426)) as f32,
            (ctx.oy + si(520)) as f32,
            "—",
            sf(13.0),
            p.text_muted,
        );
    } else {
        for (i, d) in ctx.snap.disks.iter().enumerate() {
            let dy_logical =
                STORAGE_VP_RECT.y + (i as i32) * disk_row_h - sto_scroll.round() as i32;
            if dy_logical + 46 < STORAGE_VP_RECT.y
                || dy_logical > STORAGE_VP_RECT.y + STORAGE_VP_RECT.h
            {
                continue;
            }
            let dlabel = if d.label.is_empty() {
                format!("{} {}", s.dash_disk, i + 1)
            } else if let Some(idx_part) = d.label.strip_prefix("Disk ") {
                format!("{} {}", s.dash_disk, idx_part)
            } else {
                d.label.clone()
            };
            let ld = truncate_to_width(text, &dlabel, sf(256.0), sf(12.0));
            text.draw(
                fb,
                (ctx.ox + si(426)) as f32,
                (ctx.oy + si(dy_logical)) as f32,
                &ld,
                sf(12.0),
                p.text_dim,
            );
            fb.draw_hatched_bar(
                r(426, dy_logical + 19, 258, 12),
                sf(2.5),
                d.usage_pct / 100.0,
                p.accent,
                p.hatch,
                p.panel_slot,
                Some(p.card_border),
            );
            let cap_s = format!("{:.0} / {:.0} GB", d.used_gb, d.total_gb);
            text.draw(
                fb,
                (ctx.ox + si(426)) as f32,
                (ctx.oy + si(dy_logical + 35)) as f32,
                &cap_s,
                sf(11.0),
                p.text_muted,
            );
            let dp_s = format!("{:.0}%", d.usage_pct.clamp(0.0, 100.0));
            let dpw = text.measure(&dp_s, sf(11.0));
            text.draw(
                fb,
                (ctx.ox + si(684)) as f32 - dpw,
                (ctx.oy + si(dy_logical + 35)) as f32,
                &dp_s,
                sf(11.0),
                p.text_muted,
            );
        }
    }

    // Solid matte top & bottom masks to clip scrolled disks cleanly inside Storage card.
    fill_rect(fb, r(410, 384, 300, 110), p.card);
    fill_rect(fb, r(410, 636, 300, 10), p.card);
    fb.stroke_rounded_rect(sto_card, sf(12.0), sf(1.2).max(1.0), p.card_border);

    fb.draw_icon(VectorIcon::Drive, r(426, 401, 20, 20), p.text, p.accent);
    let sto_title = truncate_to_width(text, s.dash_storage, sf(240.0), sf(14.5));
    text.draw(
        fb,
        (ctx.ox + si(452)) as f32,
        (ctx.oy + si(402)) as f32,
        &sto_title,
        sf(14.5),
        p.text,
    );
    fb.draw_icon(
        VectorIcon::ArrowUpCircle,
        r(426, 434, 20, 20),
        p.text_dim,
        p.accent,
    );
    text.draw(
        fb,
        (ctx.ox + si(454)) as f32,
        (ctx.oy + si(436)) as f32,
        &format_io_rate(ctx.snap.disk_write_mb_s),
        sf(13.5),
        p.text,
    );
    fb.draw_icon(
        VectorIcon::ArrowDownCircle,
        r(426, 462, 20, 20),
        p.text_dim,
        p.accent,
    );
    text.draw(
        fb,
        (ctx.ox + si(454)) as f32,
        (ctx.oy + si(464)) as f32,
        &format_io_rate(ctx.snap.disk_read_mb_s),
        sf(13.5),
        p.text,
    );
    draw_scrollbar(
        fb,
        Rect::new(
            ctx.ox + si(698),
            ctx.oy + si(STORAGE_VP_RECT.y),
            si(4).max(3),
            si(STORAGE_VP_RECT.h),
        ),
        sto_scroll,
        scrolls.storage_max,
        p,
    );

    // Network Card
    let net_card = r(732, 382, 304, 266);
    fb.fill_rounded_rect(net_card, sf(12.0), p.card, Some(p.card_border));
    fb.draw_icon(
        VectorIcon::NetworkCloud,
        r(752, 400, 22, 22),
        p.text,
        p.accent,
    );
    let net_title = truncate_to_width(text, s.dash_network, sf(236.0), sf(14.5));
    text.draw(
        fb,
        (ctx.ox + si(782)) as f32,
        (ctx.oy + si(402)) as f32,
        &net_title,
        sf(14.5),
        p.text,
    );

    fb.draw_icon(
        VectorIcon::ArrowUpCircle,
        r(752, 442, 22, 22),
        p.text_dim,
        p.accent,
    );
    text.draw(
        fb,
        (ctx.ox + si(784)) as f32,
        (ctx.oy + si(445)) as f32,
        &format_net_rate(ctx.snap.net_up_kb_s),
        sf(15.0),
        p.text,
    );
    fb.draw_icon(
        VectorIcon::ArrowDownCircle,
        r(752, 484, 22, 22),
        p.text_dim,
        p.accent,
    );
    text.draw(
        fb,
        (ctx.ox + si(784)) as f32,
        (ctx.oy + si(487)) as f32,
        &format_net_rate(ctx.snap.net_down_kb_s),
        sf(15.0),
        p.text,
    );
}

// ---------------------------------------------------------------------------
// Screen 2 — Computer Configuration
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_specs(
    text: &mut TextRenderer,
    fb: &mut Canvas<'_>,
    ctx: &ViewContext<'_>,
    p: &Palette,
    s: &Strings,
    r: &impl Fn(i32, i32, i32, i32) -> Rect,
    si: &impl Fn(i32) -> i32,
    sf: &impl Fn(f32) -> f32,
    scrolls: &mut ScrollBounds,
) {
    let card = r(84, 76, 952, 574);
    fb.fill_rounded_rect(card, sf(12.0), p.card, Some(p.card_border));

    enum SpecLines<'a> {
        Single(&'a str),
        Multi(&'a [String]),
    }

    impl SpecLines<'_> {
        fn len(&self) -> usize {
            match self {
                Self::Single(_) => 1,
                Self::Multi(vals) => vals.len().max(1),
            }
        }

        fn for_each(&self, mut f: impl FnMut(&str)) {
            match self {
                Self::Single(val) => {
                    if val.trim().is_empty() {
                        f("—");
                    } else {
                        f(val);
                    }
                }
                Self::Multi(vals) => {
                    if vals.is_empty() {
                        f("—");
                    } else {
                        for val in *vals {
                            f(val.as_str());
                        }
                    }
                }
            }
        }
    }

    let sections: [(&str, SpecLines<'_>); 7] = [
        (
            s.specs_device_name,
            SpecLines::Single(&ctx.specs.device_name),
        ),
        (s.specs_os, SpecLines::Single(&ctx.specs.os_name)),
        (s.specs_cpu, SpecLines::Single(&ctx.specs.cpu_name)),
        (s.specs_gpu, SpecLines::Multi(&ctx.specs.gpus)),
        (
            s.specs_motherboard,
            SpecLines::Single(&ctx.specs.motherboard),
        ),
        (s.specs_memory, SpecLines::Multi(&ctx.specs.memory_modules)),
        (s.specs_storage, SpecLines::Multi(&ctx.specs.storage_drives)),
    ];

    let mut total_h = 6i32;
    for (_, lines) in &sections {
        total_h += 20 + (lines.len() as i32) * 19 + 14;
    }
    scrolls.specs_max = (total_h - SPECS_VP_RECT.h).max(0) as f32;
    let scroll = ctx.specs_scroll.clamp(0.0, scrolls.specs_max);

    let mut cur_y = SPECS_VP_RECT.y + 6 - scroll.round() as i32;
    for (heading, lines) in &sections {
        if cur_y + 18 >= SPECS_VP_RECT.y - 4 && cur_y <= SPECS_VP_RECT.y + SPECS_VP_RECT.h + 4 {
            let hd = truncate_to_width(text, heading, sf(860.0), sf(14.0));
            text.draw(
                fb,
                (ctx.ox + si(120)) as f32,
                (ctx.oy + si(cur_y)) as f32,
                &hd,
                sf(14.0),
                p.text,
            );
        }
        cur_y += 20;
        lines.for_each(|line| {
            if cur_y + 16 >= SPECS_VP_RECT.y - 4 && cur_y <= SPECS_VP_RECT.y + SPECS_VP_RECT.h + 4 {
                let ld = truncate_to_width(text, line, sf(840.0), sf(12.5));
                text.draw(
                    fb,
                    (ctx.ox + si(136)) as f32,
                    (ctx.oy + si(cur_y)) as f32,
                    &ld,
                    sf(12.5),
                    p.text_dim,
                );
            }
            cur_y += 19;
        });
        cur_y += 14;
    }

    // Mask top/bottom scroll overflow cleanly (inside card and bottom bg band)
    fill_rect(fb, r(86, 78, 948, 54), p.card);
    fill_rect(fb, r(86, 638, 948, 12), p.card);
    fill_rect(fb, r(82, 650, 956, 24), p.bg);
    fb.stroke_rounded_rect(card, sf(12.0), sf(1.2).max(1.0), p.card_border);

    let title = truncate_to_width(text, s.specs_title, sf(860.0), sf(22.0));
    text.draw(
        fb,
        (ctx.ox + si(118)) as f32,
        (ctx.oy + si(90)) as f32,
        &title,
        sf(22.0),
        p.text,
    );
    fill_rect(fb, r(118, 124, 884, 1), p.card_border);

    draw_scrollbar(
        fb,
        Rect::new(
            ctx.ox + si(1018),
            ctx.oy + si(SPECS_VP_RECT.y),
            si(5).max(3),
            si(SPECS_VP_RECT.h),
        ),
        scroll,
        scrolls.specs_max,
        p,
    );
}

// ---------------------------------------------------------------------------
// Screen 3 — Devices List
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_devices(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    fb: &mut Canvas<'_>,
    ctx: &ViewContext<'_>,
    p: &Palette,
    s: &Strings,
    r: &impl Fn(i32, i32, i32, i32) -> Rect,
    si: &impl Fn(i32) -> i32,
    sf: &impl Fn(f32) -> f32,
    scrolls: &mut ScrollBounds,
) {
    // Build visible catalog cards: real devices if connected, else simulated CH270-DIGITAL in demo mode.
    struct CatalogItem<'a> {
        idx: usize,
        name: &'a str,
        proto: ProtocolFamily,
    }
    let items: Vec<CatalogItem<'_>> = if ctx.demo_mode {
        vec![CatalogItem {
            idx: 0,
            name: "CH270-DIGITAL",
            proto: ProtocolFamily::ChDigital06,
        }]
    } else {
        ctx.devices
            .iter()
            .enumerate()
            .map(|(i, d)| CatalogItem {
                idx: i,
                name: d.display_name(),
                proto: d.protocol,
            })
            .collect()
    };

    if items.is_empty() {
        scrolls.devices_max = 0.0;
        let title = truncate_to_width(text, s.devices_title, sf(520.0), sf(23.0));
        text.draw(
            fb,
            (ctx.ox + si(88)) as f32,
            (ctx.oy + si(84)) as f32,
            &title,
            sf(23.0),
            p.text,
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(806, 84, 122, 32),
            s.devices_rescan,
            false,
            Action::RescanDevices,
            p,
            sf,
            None,
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(938, 84, 98, 32),
            if ctx.demo_mode {
                s.mode_demo
            } else {
                s.mode_live
            },
            ctx.demo_mode,
            Action::ToggleDemo,
            p,
            sf,
            None,
        );
        let empty = r(84, 140, 952, 268);
        fb.fill_rounded_rect(empty, sf(12.0), p.card, Some(p.card_border));
        fb.draw_icon(
            VectorIcon::NavDevices,
            r(530, 190, 60, 60),
            p.text_muted,
            p.accent,
        );
        let msg = truncate_to_width(text, s.devices_not_found, sf(760.0), sf(15.5));
        let mw = text.measure(&msg, sf(15.5));
        text.draw(
            fb,
            (ctx.ox + si(560)) as f32 - mw * 0.5,
            (ctx.oy + si(268)) as f32,
            &msg,
            sf(15.5),
            p.text_dim,
        );
        draw_outline_btn(
            text,
            hits,
            ctx.hovered,
            fb,
            r(422, 318, 134, 36),
            s.devices_rescan,
            p.accent,
            false,
            Action::RescanDevices,
            p,
            sf,
            None,
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(568, 318, 128, 36),
            s.mode_demo,
            false,
            Action::ToggleDemo,
            p,
            sf,
            None,
        );
        return;
    }

    let unit_sym = ctx.cfg.unit.symbol();
    let cpu_temp = convert_temp(ctx.snap.cpu_temp_c, ctx.cfg.unit)
        .max(0.0)
        .round() as u32;
    let cpu_ghz = ctx.snap.cpu_clock_mhz / 1000.0;
    let ram_pct = ctx.snap.ram_usage_pct.clamp(0.0, 100.0);

    let card_h = 152;
    let row_step = 168;
    let total_h = (items.len() as i32) * row_step - (row_step - card_h);
    scrolls.devices_max = (total_h - DEVICES_VP_RECT.h).max(0) as f32;
    let scroll = ctx.devices_scroll.clamp(0.0, scrolls.devices_max);
    let vp = r(
        DEVICES_VP_RECT.x,
        DEVICES_VP_RECT.y,
        DEVICES_VP_RECT.w,
        DEVICES_VP_RECT.h,
    );

    for (pos, item) in items.iter().enumerate() {
        let cy = DEVICES_VP_RECT.y + (pos as i32) * row_step - scroll.round() as i32;
        if cy + card_h < DEVICES_VP_RECT.y - 4 || cy > DEVICES_VP_RECT.y + DEVICES_VP_RECT.h + 4 {
            continue;
        }
        let card = r(84, cy, 952, card_h);
        let action = Action::OpenDeviceDetail(item.idx);
        let hov = ctx.hovered == Some(action);
        fb.fill_rounded_rect(
            card,
            sf(10.0),
            if hov { p.btn_hover } else { p.card },
            Some(if hov { p.accent } else { p.card_border }),
        );

        // Crisp two-digit 7-seg index `01`, `02`, ... (explicit leading zero, zero ghost `8`)
        let idx_num = (pos + 1).min(99) as u8;
        let idx_lit = if hov { p.accent } else { p.text };
        let idx_dim = mix_rgb(p.card, p.panel_track, 0.25);
        fb.draw_7seg_digit(
            ctx.ox + si(118),
            ctx.oy + si(cy + 54),
            si(21),
            si(44),
            Some(idx_num / 10),
            idx_lit,
            idx_dim,
        );
        fb.draw_7seg_digit(
            ctx.ox + si(147),
            ctx.oy + si(cy + 54),
            si(21),
            si(44),
            Some(idx_num % 10),
            idx_lit,
            idx_dim,
        );

        let name_disp = truncate_to_width(text, item.name, sf(380.0), sf(27.0));
        text.draw(
            fb,
            (ctx.ox + si(196)) as f32,
            (ctx.oy + si(cy + 42)) as f32,
            &name_disp,
            sf(27.0),
            p.text,
        );
        let cat_disp = truncate_to_width(
            text,
            device_category_label(item.proto, s),
            sf(380.0),
            sf(13.5),
        );
        text.draw(
            fb,
            (ctx.ox + si(196)) as f32,
            (ctx.oy + si(cy + 84)) as f32,
            &cat_disp,
            sf(13.5),
            p.text_dim,
        );

        // Vector chassis / cooler silhouette
        fb.draw_icon(
            device_silhouette_icon(item.proto),
            r(598, cy + 12, 128, 128),
            p.text_dim,
            p.accent,
        );

        // Right 3 live KPIs
        let kpis = [
            (
                if ctx.snap.cpu_temp_c > 0.0 {
                    format!("{cpu_temp} {unit_sym}")
                } else {
                    "—".to_string()
                },
                s.devices_cpu_temp,
            ),
            (
                if cpu_ghz > 0.0 {
                    format!("{cpu_ghz:.1} GHz")
                } else {
                    "—".to_string()
                },
                s.devices_cpu_clock,
            ),
            (format!("{ram_pct:.0} %"), s.devices_mem_usage),
        ];
        for (ki, (val, lbl)) in kpis.iter().enumerate() {
            let ky = cy + 20 + (ki as i32) * 39;
            text.draw(
                fb,
                (ctx.ox + si(782)) as f32,
                (ctx.oy + si(ky)) as f32,
                val,
                sf(13.5),
                p.text,
            );
            let ld = truncate_to_width(text, lbl, sf(172.0), sf(11.0));
            text.draw(
                fb,
                (ctx.ox + si(782)) as f32,
                (ctx.oy + si(ky + 17)) as f32,
                &ld,
                sf(11.0),
                p.text_muted,
            );
        }

        fb.draw_icon(
            VectorIcon::ChevronRight,
            r(986, cy + 64, 24, 24),
            if hov { p.accent } else { p.text_dim },
            p.accent,
        );
        push_clipped_hit(hits, card, vp, action);
    }

    // Mask top/bottom scroll overflow cleanly and draw header controls on top.
    fill_rect(fb, r(80, HEADER_H, 960, DEVICES_VP_RECT.y - HEADER_H), p.bg);
    fill_rect(
        fb,
        r(
            80,
            DEVICES_VP_RECT.y + DEVICES_VP_RECT.h,
            960,
            BASE_H - FOOTER_H - (DEVICES_VP_RECT.y + DEVICES_VP_RECT.h),
        ),
        p.bg,
    );

    let title = truncate_to_width(text, s.devices_title, sf(520.0), sf(23.0));
    text.draw(
        fb,
        (ctx.ox + si(88)) as f32,
        (ctx.oy + si(84)) as f32,
        &title,
        sf(23.0),
        p.text,
    );
    draw_chip_action(
        text,
        hits,
        ctx.hovered,
        fb,
        r(806, 84, 122, 32),
        s.devices_rescan,
        false,
        Action::RescanDevices,
        p,
        sf,
        None,
    );
    draw_chip_action(
        text,
        hits,
        ctx.hovered,
        fb,
        r(938, 84, 98, 32),
        if ctx.demo_mode {
            s.mode_demo
        } else {
            s.mode_live
        },
        ctx.demo_mode,
        Action::ToggleDemo,
        p,
        sf,
        None,
    );
    draw_scrollbar(
        fb,
        Rect::new(
            ctx.ox + si(1042),
            ctx.oy + si(DEVICES_VP_RECT.y),
            si(5).max(3),
            si(DEVICES_VP_RECT.h),
        ),
        scroll,
        scrolls.devices_max,
        p,
    );
}

// ---------------------------------------------------------------------------
// Screen 4 — Device Detail (wide horizontal 7-segment panel)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_device_detail(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    fb: &mut Canvas<'_>,
    ctx: &ViewContext<'_>,
    p: &Palette,
    s: &Strings,
    r: &impl Fn(i32, i32, i32, i32) -> Rect,
    si: &impl Fn(i32) -> i32,
    sf: &impl Fn(f32) -> f32,
) {
    let dev_name = if let Some(d) = ctx.devices.get(ctx.selected_dev_idx) {
        d.display_name().to_string()
    } else if ctx.demo_mode {
        "CH270-DIGITAL".to_string()
    } else {
        s.subtitle_no_device.to_string()
    };

    // Breadcrumb: Device / CH270-DIGITAL
    let back_txt = s.devices_title;
    let bw = text.measure(back_txt, sf(22.0));
    let back_rect = Rect::new(
        ctx.ox + si(86),
        ctx.oy + si(78),
        (bw + sf(12.0)).round() as i32,
        si(36),
    );
    let back_hov = ctx.hovered == Some(Action::SelectPage(Page::Devices));
    text.draw(
        fb,
        (ctx.ox + si(88)) as f32,
        (ctx.oy + si(84)) as f32,
        back_txt,
        sf(22.0),
        if back_hov { p.accent } else { p.text_dim },
    );
    hits.push(back_rect, Action::SelectPage(Page::Devices));

    let slash_x = (ctx.ox + si(88)) as f32 + bw + sf(12.0);
    text.draw(
        fb,
        slash_x,
        (ctx.oy + si(84)) as f32,
        "/",
        sf(22.0),
        p.text_muted,
    );
    let name_x = slash_x + sf(20.0);
    let name_disp = truncate_to_width(
        text,
        &dev_name,
        ((ctx.ox + si(900)) as f32 - name_x).max(80.0),
        sf(22.0),
    );
    text.draw(
        fb,
        name_x,
        (ctx.oy + si(84)) as f32,
        &name_disp,
        sf(22.0),
        p.text,
    );

    if ctx.saved_flash {
        let pill = r(898, 84, 138, 28);
        fb.fill_rounded_rect(pill, sf(14.0), p.green, None);
        let sv = truncate_to_width(text, s.detail_auto_saved, sf(118.0), sf(11.0));
        let sw = text.measure(&sv, sf(11.0));
        text.draw(
            fb,
            pill.x as f32 + (pill.w as f32 - sw) * 0.5,
            pill.y as f32 + sf(7.5),
            &sv,
            sf(11.0),
            p.on_accent,
        );
    }

    // Wide horizontal 7-segment display bezel
    let outer_card = r(84, 134, 952, 180);
    fb.fill_rounded_rect(outer_card, sf(12.0), p.card, Some(p.card_border));
    let bezel_frame = r(114, 158, 892, 132);
    fb.fill_rounded_rect(bezel_frame, sf(8.0), p.panel_slot, Some(p.panel_border));
    let bezel = r(126, 170, 868, 108);
    fb.fill_rounded_rect(bezel, sf(5.0), p.panel_bg, Some(p.panel_slot_border));

    let is_ch_family = matches!(ctx.cur_proto, ProtocolFamily::ChDigital06);
    let disp_mode = if is_ch_family {
        ctx.active_mode
    } else {
        DisplayMode::Cpu
    };
    let on = ctx.effective_screen_on;
    let lit = if on { p.panel_text } else { p.seg_dim };
    let lit_accent = if on {
        if p.is_dark {
            p.accent_bright
        } else {
            p.accent
        }
    } else {
        p.seg_dim
    };

    let (temp_c, power_w, usage_pct, freq_mhz, fan_rpm) = match disp_mode {
        DisplayMode::Cpu => (
            ctx.snap.cpu_temp_c,
            ctx.snap.cpu_power_w,
            ctx.snap.cpu_usage_pct,
            ctx.snap.cpu_clock_mhz,
            ctx.snap.fan_rpm(&ctx.cfg.fan_sensor) as u32,
        ),
        DisplayMode::Gpu => {
            let g = ctx
                .snap
                .gpus
                .get(ctx.selected_gpu_idx)
                .or_else(|| ctx.snap.gpus.first());
            (
                g.map(|g| g.temp_c).unwrap_or(ctx.snap.gpu_temp_c),
                g.map(|g| g.power_w).unwrap_or(ctx.snap.gpu_power_w),
                g.map(|g| g.usage_pct).unwrap_or(ctx.snap.gpu_usage_pct),
                g.map(|g| g.clock_mhz).unwrap_or(ctx.snap.gpu_clock_mhz),
                g.map(|g| g.fan_rpm).unwrap_or(0),
            )
        }
        DisplayMode::Psu => (
            ctx.snap.psu_temp_c,
            if ctx.snap.psu_power_w > 0.0 {
                ctx.snap.psu_power_w
            } else {
                ctx.snap.cpu_power_w + ctx.snap.gpu_power_w
            },
            ctx.snap.psu_usage_pct,
            0.0,
            ctx.snap.psu_fan_rpm,
        ),
    };
    let temp_col = if !on {
        p.seg_dim
    } else {
        temp_status_color(
            temp_c,
            ctx.cfg.warn_temp_c,
            ctx.cfg.crit_temp_c,
            p,
            p.panel_text,
        )
    };
    let disp_temp = convert_temp(temp_c, ctx.cfg.unit).max(0.0).round() as u32;

    // Left vertical mode labels (`CPU` / `GPU` / `PSU`)
    if is_ch_family {
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            let active = on && disp_mode == *m;
            text.draw(
                fb,
                (ctx.ox + si(144)) as f32,
                (ctx.oy + si(192 + (i as i32) * 26)) as f32,
                m.label(),
                sf(12.5),
                if active { lit_accent } else { p.seg_dim },
            );
        }
    } else {
        let fam = match ctx.cur_proto {
            ProtocolFamily::AkPro01 | ProtocolFamily::AkPro02 => "AK PRO",
            ProtocolFamily::AkPro03 | ProtocolFamily::AkPro04 => "AK620",
            ProtocolFamily::AkClassic => "CLASSIC",
            ProtocolFamily::LqSeries07 | ProtocolFamily::LqSeries08 => "LQ AIO",
            ProtocolFamily::ChDigital06 => "CH",
        };
        text.draw(
            fb,
            (ctx.ox + si(138)) as f32,
            (ctx.oy + si(218)) as f32,
            fam,
            sf(11.0),
            lit_accent,
        );
    }

    // 4 horizontal 7-segment blocks inside bezel (`y = 198`, digit `30x66`, gap `6`)
    // TEMP.
    text.draw(
        fb,
        (ctx.ox + si(208)) as f32,
        (ctx.oy + si(178)) as f32,
        "TEMP.",
        sf(10.5),
        if on { p.panel_muted } else { p.seg_dim },
    );
    fb.draw_7seg_number(
        ctx.ox + si(208),
        ctx.oy + si(197),
        3,
        si(30),
        si(66),
        si(6),
        if on && (disp_mode != DisplayMode::Psu || temp_c > 0.0) {
            Some(disp_temp)
        } else {
            None
        },
        temp_col,
        p.seg_dim,
    );
    text.draw(
        fb,
        (ctx.ox + si(317)) as f32,
        (ctx.oy + si(212)) as f32,
        "°F",
        sf(11.0),
        if on && ctx.cfg.unit == TempUnit::Fahrenheit {
            lit_accent
        } else {
            p.seg_dim
        },
    );
    text.draw(
        fb,
        (ctx.ox + si(317)) as f32,
        (ctx.oy + si(232)) as f32,
        "°C",
        sf(11.0),
        if on && ctx.cfg.unit == TempUnit::Celsius {
            lit_accent
        } else {
            p.seg_dim
        },
    );

    // POWER
    text.draw(
        fb,
        (ctx.ox + si(368)) as f32,
        (ctx.oy + si(178)) as f32,
        "POWER",
        sf(10.5),
        if on { p.panel_muted } else { p.seg_dim },
    );
    fb.draw_7seg_number(
        ctx.ox + si(368),
        ctx.oy + si(197),
        3,
        si(30),
        si(66),
        si(6),
        if on {
            Some(power_w.max(0.0).round() as u32)
        } else {
            None
        },
        lit,
        p.seg_dim,
    );
    text.draw(
        fb,
        (ctx.ox + si(477)) as f32,
        (ctx.oy + si(224)) as f32,
        "W",
        sf(13.0),
        lit_accent,
    );

    // USAGE
    text.draw(
        fb,
        (ctx.ox + si(524)) as f32,
        (ctx.oy + si(178)) as f32,
        "USAGE",
        sf(10.5),
        if on { p.panel_muted } else { p.seg_dim },
    );
    fb.draw_7seg_number(
        ctx.ox + si(524),
        ctx.oy + si(197),
        3,
        si(30),
        si(66),
        si(6),
        if on && (disp_mode != DisplayMode::Psu || usage_pct > 0.0) {
            Some(usage_pct.clamp(0.0, 100.0).round() as u32)
        } else {
            None
        },
        lit,
        p.seg_dim,
    );
    text.draw(
        fb,
        (ctx.ox + si(634)) as f32,
        (ctx.oy + si(224)) as f32,
        "%",
        sf(13.0),
        lit_accent,
    );

    // FREQ / FAN (matches CH270 wire protocol: only CPU alt_phase or PSU displays RPM)
    let show_fan = is_ch_family
        && ((disp_mode == DisplayMode::Cpu && ctx.alt_phase && fan_rpm > 0)
            || disp_mode == DisplayMode::Psu);
    text.draw(
        fb,
        (ctx.ox + si(682)) as f32,
        (ctx.oy + si(178)) as f32,
        if show_fan { "FAN" } else { "FREQ" },
        sf(10.5),
        if on { p.panel_muted } else { p.seg_dim },
    );
    let fourth_val = if show_fan {
        Some(fan_rpm.min(9999))
    } else {
        Some(freq_mhz.max(0.0).round().min(9999.0) as u32)
    };
    fb.draw_7seg_number(
        ctx.ox + si(682),
        ctx.oy + si(197),
        4,
        si(30),
        si(66),
        si(6),
        if on { fourth_val } else { None },
        lit,
        p.seg_dim,
    );
    text.draw(
        fb,
        (ctx.ox + si(827)) as f32,
        (ctx.oy + si(212)) as f32,
        "MHZ",
        sf(10.5),
        if on && !show_fan {
            lit_accent
        } else {
            p.seg_dim
        },
    );
    text.draw(
        fb,
        (ctx.ox + si(827)) as f32,
        (ctx.oy + si(232)) as f32,
        "RPM",
        sf(10.5),
        if on && show_fan {
            lit_accent
        } else {
            p.seg_dim
        },
    );

    // Geometric DeepRust emblem on right of bezel
    fb.draw_icon(
        VectorIcon::DeepRustMark,
        r(914, 194, 58, 58),
        if on { p.accent } else { p.seg_dim },
        lit_accent,
    );

    // --- Controls Stack (clean matte layout matching Screen 4) ---
    // 1. Display power switch
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(340)) as f32,
        s.detail_display,
        sf(14.5),
        p.text,
    );
    draw_switch(
        hits,
        ctx.hovered,
        fb,
        r(104, 370, 44, 24),
        ctx.cfg.screen_on,
        Action::TogglePower,
        p,
        sf,
        None,
    );
    let sw_lbl = format!(
        "{} ({})",
        s.detail_display_switch,
        if ctx.cfg.screen_on { s.on } else { s.off }
    );
    let sw_disp = truncate_to_width(text, &sw_lbl, sf(480.0), sf(13.0));
    text.draw(
        fb,
        (ctx.ox + si(160)) as f32,
        (ctx.oy + si(373)) as f32,
        &sw_disp,
        sf(13.0),
        p.text_dim,
    );

    // 2. Display mode radio buttons (+ AUTO cycle filter chips when AUTO is active)
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(418)) as f32,
        s.detail_mode_select,
        sf(14.5),
        p.text,
    );
    for (i, m) in DisplayMode::ALL.iter().enumerate() {
        draw_radio(
            text,
            hits,
            ctx.hovered,
            fb,
            ctx.ox + si(104 + (i as i32) * 96),
            ctx.oy + si(446),
            si(88),
            si(30),
            m.label(),
            !ctx.cfg.auto_cycle && ctx.cfg.mode == *m,
            Action::SetMode(*m),
            p,
            sf,
            None,
        );
    }
    draw_radio(
        text,
        hits,
        ctx.hovered,
        fb,
        ctx.ox + si(104 + 3 * 96),
        ctx.oy + si(446),
        si(96),
        si(30),
        s.mode_auto,
        ctx.cfg.auto_cycle,
        Action::ToggleAutoCycle,
        p,
        sf,
        None,
    );
    if ctx.cfg.auto_cycle {
        let cf_lbl = truncate_to_width(text, s.row_cycle_filter, sf(150.0), sf(11.5));
        let cfw = text.measure(&cf_lbl, sf(11.5));
        text.draw(
            fb,
            (ctx.ox + si(512)) as f32,
            (ctx.oy + si(453)) as f32,
            &cf_lbl,
            sf(11.5),
            p.text_dim,
        );
        let chip_start = 526 + (cfw / ctx.scale.max(0.1)).round() as i32;
        for (i, m) in DisplayMode::ALL.iter().enumerate() {
            draw_chip_action(
                text,
                hits,
                ctx.hovered,
                fb,
                r(chip_start + (i as i32) * 66, 446, 60, 28),
                m.label(),
                ctx.cfg.is_cycle_enabled(*m),
                Action::ToggleCycleMode(*m),
                p,
                sf,
                None,
            );
        }
    }

    // 3. Rotation interval radio buttons
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(496)) as f32,
        s.detail_rotate_interval,
        sf(14.5),
        p.text,
    );
    let sec_unit = if ctx.resolved_lang == crate::i18n::ResolvedLang::Ru {
        "с"
    } else {
        "s"
    };
    for (i, rot) in RotateInterval::ALL.iter().enumerate() {
        let lbl = format!("{}{sec_unit}", rot.secs());
        draw_radio(
            text,
            hits,
            ctx.hovered,
            fb,
            ctx.ox + si(104 + (i as i32) * 96),
            ctx.oy + si(524),
            si(82),
            si(30),
            &lbl,
            ctx.cfg.rotate_interval == *rot,
            Action::SetRotate(*rot),
            p,
            sf,
            None,
        );
    }

    // 4. I/O Interface Settings (Fan header dropdown selector + PSU Rated selector)
    text.draw(
        fb,
        (ctx.ox + si(104)) as f32,
        (ctx.oy + si(572)) as f32,
        s.detail_io_settings,
        sf(14.5),
        p.text,
    );
    let fan_sub = truncate_to_width(text, s.detail_cpu_fan_io, sf(340.0), sf(12.0));
    text.draw(
        fb,
        (ctx.ox + si(118)) as f32,
        (ctx.oy + si(596)) as f32,
        &fan_sub,
        sf(12.0),
        p.text_dim,
    );
    let cur_fan_rpm = ctx.snap.fan_rpm(&ctx.cfg.fan_sensor);
    let fan_val = if ctx.cfg.fan_sensor.is_empty() {
        format!("{} ({} RPM)", s.fan_auto, cur_fan_rpm)
    } else {
        let pretty = ctx
            .discovered_fans
            .iter()
            .find(|(id, _)| *id == ctx.cfg.fan_sensor)
            .map(|(_, lbl)| lbl.as_str())
            .unwrap_or(&ctx.cfg.fan_sensor);
        format!("{pretty} ({cur_fan_rpm} RPM)")
    };
    let fan_box = r(118, 616, 354, 34);
    let fan_hov = ctx.hovered == Some(Action::CycleFan);
    fb.fill_rounded_rect(
        fan_box,
        sf(6.0),
        if fan_hov { p.btn_hover } else { p.card },
        Some(if fan_hov { p.accent } else { p.card_border }),
    );
    let fv_disp = truncate_to_width(text, &fan_val, sf(314.0), sf(12.5));
    text.draw(
        fb,
        (fan_box.x + si(12)) as f32,
        (fan_box.y + si(10)) as f32,
        &fv_disp,
        sf(12.5),
        p.text,
    );
    fb.draw_icon(
        VectorIcon::ChevronDown,
        Rect::new(
            fan_box.x + fan_box.w - si(26),
            fan_box.y + si(9),
            si(16),
            si(16),
        ),
        p.text_dim,
        p.accent,
    );
    hits.push(fan_box, Action::CycleFan);

    // PSU Rated selector cleanly alongside
    let psu_sub = truncate_to_width(text, s.row_psu_rated, sf(240.0), sf(12.0));
    text.draw(
        fb,
        (ctx.ox + si(500)) as f32,
        (ctx.oy + si(596)) as f32,
        &psu_sub,
        sf(12.0),
        p.text_dim,
    );
    let psu_val = if ctx.cfg.psu_rated_w == 0 {
        s.psu_off.to_string()
    } else {
        format!("{} W ({:.0}%)", ctx.cfg.psu_rated_w, ctx.snap.psu_usage_pct)
    };
    let psu_box = r(500, 616, 260, 34);
    let psu_hov = ctx.hovered == Some(Action::CyclePsuWatts);
    fb.fill_rounded_rect(
        psu_box,
        sf(6.0),
        if psu_hov { p.btn_hover } else { p.card },
        Some(if psu_hov { p.accent } else { p.card_border }),
    );
    let pv_disp = truncate_to_width(text, &psu_val, sf(220.0), sf(12.5));
    text.draw(
        fb,
        (psu_box.x + si(12)) as f32,
        (psu_box.y + si(10)) as f32,
        &pv_disp,
        sf(12.5),
        p.text,
    );
    fb.draw_icon(
        VectorIcon::ChevronDown,
        Rect::new(
            psu_box.x + psu_box.w - si(26),
            psu_box.y + si(9),
            si(16),
            si(16),
        ),
        p.text_dim,
        p.accent,
    );
    hits.push(psu_box, Action::CyclePsuWatts);
}

// ---------------------------------------------------------------------------
// Screens 5 & 6 — Smart Fan Control
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_fans(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    fb: &mut Canvas<'_>,
    ctx: &ViewContext<'_>,
    p: &Palette,
    s: &Strings,
    r: &impl Fn(i32, i32, i32, i32) -> Rect,
    si: &impl Fn(i32) -> i32,
    sf: &impl Fn(f32) -> f32,
    scrolls: &mut ScrollBounds,
) {
    let locked = ctx.fan_cfg.motherboard_control;

    // Header (shifted slightly up so locked tooltip pill sits cleanly in whitespace above the amber frame)
    let title = truncate_to_width(text, s.fans_title, sf(690.0), sf(22.5));
    text.draw(
        fb,
        (ctx.ox + si(88)) as f32,
        (ctx.oy + si(66)) as f32,
        &title,
        sf(22.5),
        p.text,
    );
    let sub = truncate_to_width(text, s.fans_subtitle, sf(690.0), sf(12.5));
    text.draw(
        fb,
        (ctx.ox + si(88)) as f32,
        (ctx.oy + si(95)) as f32,
        &sub,
        sf(12.5),
        p.text_dim,
    );

    // Motherboard control toggle button (top right — ON subtle accent, OFF crisp amber outline!)
    let mb_btn = r(808, 72, 228, 38);
    let mb_hov = ctx.hovered == Some(Action::ToggleMotherboardControl);
    let (mb_fill, mb_border, mb_fg) = if locked {
        (
            if mb_hov {
                mix_rgb(p.accent_tint, p.accent, 0.22)
            } else {
                p.accent_tint
            },
            p.accent,
            p.accent,
        )
    } else {
        (
            if mb_hov {
                mix_rgb(p.amber_tint, p.amber, 0.22)
            } else {
                p.amber_tint
            },
            p.amber,
            p.text,
        )
    };
    fb.fill_rounded_rect(mb_btn, sf(6.0), mb_fill, Some(mb_border));
    fb.draw_icon(
        VectorIcon::Motherboard,
        Rect::new(mb_btn.x + si(14), mb_btn.y + si(10), si(20), si(20)),
        mb_fg,
        if locked { p.accent } else { p.amber },
    );
    let mb_lbl = truncate_to_width(
        text,
        if locked { s.fans_mb_on } else { s.fans_mb_off },
        sf(174.0),
        sf(12.5),
    );
    text.draw(
        fb,
        (mb_btn.x + si(42)) as f32,
        (mb_btn.y + si(12)) as f32,
        &mb_lbl,
        sf(12.5),
        mb_fg,
    );
    hits.push(mb_btn, Action::ToggleMotherboardControl);

    // Outer frame (delicate amber hairline when locked, matching Screen 5)
    let body_rect = r(84, 154, 952, 496);
    fb.fill_rounded_rect(
        body_rect,
        sf(10.0),
        p.bg,
        Some(if locked { p.amber } else { p.card_border }),
    );

    // Live hardware unavailable notice (unlocked + non-demo)
    let show_notice = !locked && !ctx.demo_mode && !ctx.fan_status.available;
    let (strip_y, card_h, top_h) = if show_notice {
        (190, 78, 40)
    } else {
        (166, 88, 46)
    };
    if show_notice {
        let notice = r(96, 160, 928, 25);
        fb.fill_rounded_rect(notice, sf(6.0), p.amber_tint, Some(p.amber));
        #[cfg(target_os = "windows")]
        let (msg, btn): (&str, Option<(&'static str, Action)>) = if ctx.fan_status.needs_admin {
            (
                s.fans_admin_note,
                Some((s.btn_run_admin, Action::RunAsAdmin)),
            )
        } else if ctx.pawnio_setup_pending {
            match ctx.pawnio_setup {
                PawnIoSetupState::DllMissing => (
                    s.fans_pawnio_waiting,
                    Some((s.btn_install_pawnio, Action::InstallPawnIo)),
                ),
                PawnIoSetupState::LegacyModulesFound { .. } => (
                    s.fans_pawnio_waiting,
                    Some((s.btn_move_modules, Action::MigratePawnIo)),
                ),
                PawnIoSetupState::ModulesMissing => (
                    s.fans_pawnio_waiting,
                    Some((s.btn_install_modules, Action::InstallPawnIoModules)),
                ),
                _ => (s.fans_pawnio_waiting, None),
            }
        } else {
            match ctx.pawnio_setup {
                PawnIoSetupState::DllMissing => (
                    s.fans_pawnio_missing,
                    Some((s.btn_install_pawnio, Action::InstallPawnIo)),
                ),
                PawnIoSetupState::LegacyModulesFound { .. } => (
                    s.fans_pawnio_legacy_found,
                    Some((s.btn_move_modules, Action::MigratePawnIo)),
                ),
                PawnIoSetupState::ModulesMissing => (
                    s.fans_pawnio_modules_missing,
                    Some((s.btn_install_modules, Action::InstallPawnIoModules)),
                ),
                _ if !ctx.fan_status.note.is_empty() => (ctx.fan_status.note.as_str(), None),
                _ => (s.fans_no_sensors, None),
            }
        };
        #[cfg(not(target_os = "windows"))]
        let (msg, _btn): (&str, Option<(&'static str, Action)>) = if ctx.fan_status.needs_admin {
            (s.fans_admin_note, None)
        } else if !ctx.fan_status.note.is_empty() {
            (ctx.fan_status.note.as_str(), None)
        } else {
            (s.fans_no_sensors, None)
        };
        #[cfg(target_os = "windows")]
        let msg_max = if btn.is_some() { sf(744.0) } else { sf(896.0) };
        #[cfg(not(target_os = "windows"))]
        let msg_max = sf(896.0);
        let nd = truncate_to_width(text, msg, msg_max, sf(11.5));
        text.draw(
            fb,
            (notice.x + si(12)) as f32,
            (notice.y + si(6)) as f32,
            &nd,
            sf(11.5),
            p.amber,
        );
        #[cfg(target_os = "windows")]
        if let Some((label, action)) = btn {
            draw_chip_action(
                text,
                hits,
                ctx.hovered,
                fb,
                r(852, 162, 164, 21),
                label,
                true,
                action,
                p,
                sf,
                None,
            );
        }
    }

    // Channel list
    let channels = &ctx.fan_cfg.channels;
    let total_strip_w = (channels.len() as i32) * (FAN_CARD_W + FAN_CARD_GAP) - FAN_CARD_GAP;
    scrolls.fan_strip_max = (total_strip_w - FAN_STRIP_VP_RECT.w).max(0) as f32;
    let strip_scroll = ctx.fan_strip_scroll.clamp(0.0, scrolls.fan_strip_max);

    let sel_idx = ctx.selected_fan_idx.min(channels.len().saturating_sub(1));
    let active_ch: FanChannelConfig = channels
        .get(sel_idx)
        .cloned()
        .unwrap_or_else(|| FanChannelConfig::default_for(0));

    let strip_clip = r(
        FAN_STRIP_VP_RECT.x,
        strip_y,
        FAN_STRIP_VP_RECT.w,
        card_h + 4,
    );
    for (pos, ch) in channels.iter().enumerate() {
        let cx = FAN_STRIP_VP_RECT.x + (pos as i32) * (FAN_CARD_W + FAN_CARD_GAP)
            - strip_scroll.round() as i32;
        if cx + FAN_CARD_W < FAN_STRIP_VP_RECT.x || cx > FAN_STRIP_VP_RECT.x + FAN_STRIP_VP_RECT.w {
            continue;
        }
        let card = r(cx, strip_y, FAN_CARD_W, card_h);
        let top_band = r(cx, strip_y, FAN_CARD_W, top_h);
        let selected = pos == sel_idx;
        let sel_act = Action::SelectFanChannel(pos);
        let hov = ctx.hovered == Some(sel_act);

        fb.fill_rounded_rect(
            card,
            sf(8.0),
            p.card,
            Some(if selected {
                p.accent
            } else if hov {
                p.text_muted
            } else {
                p.card_border
            }),
        );
        fb.fill_rounded_rect(
            top_band,
            sf(7.0),
            if selected { p.accent } else { p.btn_bg },
            None,
        );
        // Flatten bottom corners of top band so seam with lower card footer is crisp.
        fill_rect(
            fb,
            r(cx + 1, strip_y + top_h - 10, FAN_CARD_W - 2, 10),
            if selected { p.accent } else { p.btn_bg },
        );

        let fan_icon_bg = if selected { p.on_accent } else { p.text_dim };
        let icon_y = strip_y + (top_h - 22) / 2;
        fb.draw_icon(
            VectorIcon::FanBlades,
            r(cx + 10, icon_y, 22, 22),
            fan_icon_bg,
            if selected { p.on_accent } else { p.accent },
        );

        let edit_act = Action::StartRenameFan(pos);
        if ctx.editing_fan == Some(pos) {
            let input_r = r(cx + 36, strip_y + (top_h - 28) / 2, 128, 28);
            fb.fill_rounded_rect(input_r, sf(4.0), p.panel_bg, Some(p.on_accent));
            let shown = if ctx.edit_fan_buf.is_empty() {
                "_"
            } else {
                ctx.edit_fan_buf
            };
            let td = truncate_to_width(text, shown, sf(116.0), sf(12.0));
            text.draw(
                fb,
                (input_r.x + si(6)) as f32,
                (input_r.y + si(7)) as f32,
                &td,
                sf(12.0),
                p.panel_text,
            );
            let tw = text.measure(&td, sf(12.0));
            if !ctx.edit_fan_buf.is_empty() {
                fill_rect(
                    fb,
                    Rect::new(
                        (input_r.x + si(7) + tw.round() as i32).min(input_r.x + input_r.w - si(4)),
                        input_r.y + si(6),
                        si(2).max(1),
                        si(16),
                    ),
                    p.accent_bright,
                );
            }
        } else {
            let nd = truncate_to_width(text, &ch.name, sf(102.0), sf(13.0));
            text.draw(
                fb,
                (ctx.ox + si(cx + 38)) as f32,
                (ctx.oy + si(strip_y + (top_h - 16) / 2)) as f32,
                &nd,
                sf(13.0),
                if selected { p.on_accent } else { p.text },
            );
            let edit_r = r(cx + 144, strip_y + (top_h - 24) / 2, 24, 24);
            let edit_hov = ctx.hovered == Some(edit_act);
            fb.draw_icon(
                VectorIcon::EditPencil,
                r(cx + 148, strip_y + (top_h - 16) / 2, 16, 16),
                if edit_hov {
                    if selected {
                        p.panel_bg
                    } else {
                        p.accent
                    }
                } else if selected {
                    p.on_accent
                } else {
                    p.text_muted
                },
                if selected { p.on_accent } else { p.accent },
            );
            if !locked {
                push_clipped_hit(hits, edit_r, strip_clip, edit_act);
            }
        }

        // Bottom half: live RPM + Sync chip
        let footer_h = card_h - top_h;
        let rpm = ctx
            .fan_states
            .iter()
            .find(|st| st.index == ch.index)
            .map(|st| st.rpm)
            .unwrap_or(0);
        let rpm_str = format!("{rpm} RPM");
        let rpm_d = truncate_to_width(text, &rpm_str, sf(78.0), sf(11.5));
        text.draw(
            fb,
            (ctx.ox + si(cx + 10)) as f32,
            (ctx.oy + si(strip_y + top_h + (footer_h - 14) / 2)) as f32,
            &rpm_d,
            sf(11.5),
            p.text_dim,
        );

        let sync_act = Action::SyncFanToAll(pos);
        let sync_y = strip_y + top_h + (footer_h - 26) / 2;
        let sync_r = r(cx + 88, sync_y, 80, 26);
        let sync_hov = ctx.hovered == Some(sync_act);
        let has_sync_btn = selected || ch.synced;
        if has_sync_btn {
            fb.fill_rounded_rect(
                sync_r,
                sf(5.0),
                if sync_hov {
                    p.btn_hover
                } else if ch.synced {
                    p.accent_tint
                } else {
                    p.btn_bg
                },
                Some(if ch.synced { p.accent } else { p.card_border }),
            );
            fb.draw_icon(
                VectorIcon::SyncArrows,
                r(cx + 93, sync_y + 5, 16, 16),
                if ch.synced { p.accent } else { p.text_dim },
                p.accent,
            );
            let sl = truncate_to_width(
                text,
                if ch.synced {
                    s.fans_synced
                } else {
                    s.fans_sync
                },
                sf(50.0),
                sf(10.5),
            );
            text.draw(
                fb,
                (ctx.ox + si(cx + 112)) as f32,
                (ctx.oy + si(sync_y + 7)) as f32,
                &sl,
                sf(10.5),
                if ch.synced { p.accent } else { p.text_dim },
            );
            if !locked {
                push_clipped_hit(hits, sync_r, strip_clip, sync_act);
            }
        }
        if !locked {
            // Keep card selection outside edit/sync buttons so taps never fight each other.
            let card_sel_top = r(cx, strip_y, 142, top_h);
            let card_sel_bot = r(
                cx,
                strip_y + top_h,
                if has_sync_btn { 86 } else { FAN_CARD_W },
                footer_h,
            );
            push_clipped_hit(hits, card_sel_top, strip_clip, sel_act);
            push_clipped_hit(hits, card_sel_bot, strip_clip, sel_act);
        }
    }
    // Mask scrolled fan strip overflow cleanly inside frame boundaries (matches Storage/Specs/Settings).
    fill_rect(
        fb,
        r(
            RAIL_W,
            strip_y - 2,
            FAN_STRIP_VP_RECT.x - RAIL_W,
            card_h + 6,
        ),
        p.bg,
    );
    fill_rect(
        fb,
        Rect::new(
            ctx.ox + si(FAN_STRIP_VP_RECT.x + FAN_STRIP_VP_RECT.w),
            ctx.oy + si(strip_y - 2),
            fb.width as i32,
            si(card_h + 6),
        ),
        p.bg,
    );
    fb.stroke_rounded_rect(
        body_rect,
        sf(10.0),
        sf(1.2).max(1.0),
        if locked { p.amber } else { p.card_border },
    );

    // Bottom Left Top Card: 5 Mode Presets (2x2 + 1)
    let mode_card = r(96, 272, 404, 198);
    fb.fill_rounded_rect(mode_card, sf(10.0), p.card, Some(p.card_border));
    let mt = truncate_to_width(text, s.fans_mode_title, sf(368.0), sf(13.5));
    text.draw(
        fb,
        (ctx.ox + si(114)) as f32,
        (ctx.oy + si(288)) as f32,
        &mt,
        sf(13.5),
        p.text,
    );
    for (i, preset) in FanPreset::ALL.iter().enumerate() {
        let col = (i % 2) as i32;
        let row = (i / 2) as i32;
        let bx = 114 + col * 188;
        let by = 320 + row * 48;
        let br = r(bx, by, 178, 40);
        let active = active_ch.preset == *preset;
        let act = Action::SetFanPreset(*preset);
        let hov = ctx.hovered == Some(act);
        fb.fill_rounded_rect(
            br,
            sf(6.0),
            if active {
                p.accent_tint
            } else if hov {
                p.btn_hover
            } else {
                p.card
            },
            Some(if active {
                p.accent
            } else if hov {
                p.text_muted
            } else {
                p.card_border
            }),
        );
        fb.draw_icon(
            preset_icon(*preset),
            r(bx + 12, by + 10, 20, 20),
            if active { p.accent } else { p.text_dim },
            p.accent,
        );
        let pl = truncate_to_width(text, preset_label(*preset, s), sf(128.0), sf(12.5));
        text.draw(
            fb,
            (ctx.ox + si(bx + 40)) as f32,
            (ctx.oy + si(by + 12)) as f32,
            &pl,
            sf(12.5),
            if active { p.accent } else { p.text },
        );
        if !locked {
            hits.push(br, act);
        }
    }

    // Bottom Left Bottom Card: Smoothing Sliders
    let smooth_card = r(96, 484, 404, 154);
    fb.fill_rounded_rect(smooth_card, sf(10.0), p.card, Some(p.card_border));
    let st = truncate_to_width(text, s.fans_smooth_title, sf(368.0), sf(13.5));
    text.draw(
        fb,
        (ctx.ox + si(114)) as f32,
        (ctx.oy + si(498)) as f32,
        &st,
        sf(13.5),
        p.text,
    );
    draw_smooth_slider(
        text,
        fb,
        ctx.ox,
        ctx.oy,
        si,
        sf,
        FAN_SLIDER_UP_Y,
        s.fans_spin_up,
        active_ch.ramp_up.min(4),
        s.fans_smooth,
        s.fans_instant,
        p,
    );
    draw_smooth_slider(
        text,
        fb,
        ctx.ox,
        ctx.oy,
        si,
        sf,
        FAN_SLIDER_DOWN_Y,
        s.fans_spin_down,
        active_ch.ramp_down.min(4),
        s.fans_smooth,
        s.fans_instant,
        p,
    );

    // Bottom Right Card: Interactive PWM Curve Chart
    let chart_card = r(516, 272, 508, 366);
    fb.fill_rounded_rect(chart_card, sf(10.0), p.card, Some(p.card_border));

    let cur_state = ctx.fan_states.iter().find(|st| st.index == active_ch.index);
    let active_curve = active_ch.active_curve();
    let live_pwm = cur_state
        .map(|st| st.pwm_pct)
        .unwrap_or_else(|| evaluate_curve(&active_curve, ctx.snap.cpu_temp_c));
    let live_rpm = cur_state.map(|st| st.rpm).unwrap_or(0);

    let ct = truncate_to_width(text, preset_label(active_ch.preset, s), sf(260.0), sf(13.5));
    text.draw(
        fb,
        (ctx.ox + si(534)) as f32,
        (ctx.oy + si(288)) as f32,
        &ct,
        sf(13.5),
        p.text,
    );
    let readout = format!("PWM : {live_pwm}%   {live_rpm} RPM");
    let rw = text.measure(&readout, sf(12.0));
    text.draw(
        fb,
        (ctx.ox + si(1004)) as f32 - rw,
        (ctx.oy + si(289)) as f32,
        &readout,
        sf(12.0),
        p.text_dim,
    );

    // Plot gridlines (0..100°C X, 0..100% Y)
    let px0 = (ctx.ox + si(FAN_CHART_PLOT_X)) as f32;
    let py0 = (ctx.oy + si(FAN_CHART_PLOT_Y)) as f32;
    let pw = si(FAN_CHART_PLOT_W) as f32;
    let ph = si(FAN_CHART_PLOT_H) as f32;
    let grid_col = mix_rgb(p.card, p.card_border, 0.7);
    fb.stroke_rounded_rect(
        r(
            FAN_CHART_PLOT_X,
            FAN_CHART_PLOT_Y,
            FAN_CHART_PLOT_W,
            FAN_CHART_PLOT_H,
        ),
        sf(2.0),
        sf(1.0).max(1.0),
        p.card_border,
    );
    for pct in [20u32, 40, 60, 80] {
        let gy = py0 + (1.0 - pct as f32 / 100.0) * ph;
        fb.draw_line_aa(px0, gy, px0 + pw, gy, 1.0, grid_col);
    }
    for temp in (10u32..=90).step_by(10) {
        let gx = px0 + (temp as f32 / 100.0) * pw;
        fb.draw_line_aa(gx, py0, gx, py0 + ph, 1.0, grid_col);
    }
    // Axis labels
    for pct in [0u32, 20, 40, 60, 80, 100] {
        let gy = py0 + (1.0 - pct as f32 / 100.0) * ph - sf(6.0);
        let s_pct = pct.to_string();
        let sw = text.measure(&s_pct, sf(10.5));
        text.draw(fb, px0 - sw - sf(8.0), gy, &s_pct, sf(10.5), p.text_muted);
    }
    for temp in (10u32..=100).step_by(10) {
        let gx = px0 + (temp as f32 / 100.0) * pw;
        let s_t = temp.to_string();
        let sw = text.measure(&s_t, sf(10.5));
        text.draw(
            fb,
            gx - sw * 0.5,
            py0 + ph + sf(8.0),
            &s_t,
            sf(10.5),
            p.text_muted,
        );
    }
    text.draw(
        fb,
        px0 + sf(6.0),
        py0 + sf(6.0),
        s.fans_pwm_axis,
        sf(10.0),
        p.text_muted,
    );
    let tx_lbl = s.fans_temp_axis;
    let tlw = text.measure(tx_lbl, sf(10.0));
    text.draw(
        fb,
        px0 + pw - tlw - sf(6.0),
        py0 + ph - sf(16.0),
        tx_lbl,
        sf(10.0),
        p.text_muted,
    );

    // Current CPU temperature vertical dashed marker
    let cpu_t = ctx.snap.cpu_temp_c.clamp(0.0, 100.0);
    let cpu_x = px0 + (cpu_t / 100.0) * pw;
    fb.draw_dashed_line_aa(
        cpu_x,
        py0,
        cpu_x,
        py0 + ph,
        sf(1.3).max(1.0),
        sf(5.0),
        sf(4.0),
        p.amber,
    );
    let eval_pwm = evaluate_curve(&active_curve, cpu_t) as f32;
    let cpu_y = py0 + (1.0 - eval_pwm / 100.0) * ph;
    fb.fill_circle(cpu_x, cpu_y, sf(4.0), p.amber);

    // Curve polyline (with clamped horizontal tails to 0°C and 100°C matching Screen 6)
    let mut poly: Vec<(f32, f32)> = Vec::with_capacity(7);
    let first_pt = curve_point_to_screen(active_curve[0], ctx.ox, ctx.oy, ctx.scale);
    poly.push((px0, first_pt.1));
    for pt in &active_curve {
        poly.push(curve_point_to_screen(*pt, ctx.ox, ctx.oy, ctx.scale));
    }
    let last_pt = curve_point_to_screen(active_curve[4], ctx.ox, ctx.oy, ctx.scale);
    poly.push((px0 + pw, last_pt.1));
    fb.draw_polyline_aa(&poly, sf(2.4).max(1.8), p.accent);

    // 5 interactive control nodes
    let hovered_pt = if !locked {
        hit_test_curve_point(
            &active_curve,
            ctx.cursor_px.0 as f32,
            ctx.cursor_px.1 as f32,
            ctx.ox,
            ctx.oy,
            ctx.scale,
        )
    } else {
        None
    };
    for (i, pt) in active_curve.iter().enumerate() {
        let (nx, ny) = curve_point_to_screen(*pt, ctx.ox, ctx.oy, ctx.scale);
        let active_node = ctx.fan_curve_drag_idx == Some(i) || hovered_pt == Some(i);
        let nr = if active_node { sf(7.5) } else { sf(5.0) };
        fb.fill_circle(nx, ny, nr, p.accent);
        if active_node {
            fb.stroke_circle(nx, ny, nr + sf(2.5), sf(1.5).max(1.0), p.accent_bright);
            let tip = format!("{}°C  {}%", pt.temp_c, pt.pwm_pct);
            let tip_w = text.measure(&tip, sf(11.0)) + sf(12.0);
            let tx = (nx - tip_w * 0.5).clamp(px0 + sf(2.0), px0 + pw - tip_w - sf(2.0));
            let ty = (ny - sf(28.0)).max(py0 + sf(4.0));
            fb.fill_rounded_rect(
                Rect::new(
                    tx.round() as i32,
                    ty.round() as i32,
                    tip_w.round() as i32,
                    si(20),
                ),
                sf(4.0),
                p.panel_bg,
                Some(p.accent),
            );
            text.draw(fb, tx + sf(6.0), ty + sf(4.0), &tip, sf(11.0), p.panel_text);
        } else {
            fb.fill_circle(nx, ny, sf(2.0), p.card);
        }
    }

    // Locked overlay scrim + centered hint pill placed ABOVE the amber frame (zero overlap!)
    if locked {
        fb.fill_rect_alpha(
            r(86, 156, 948, 492),
            p.scrim,
            if p.is_dark { 150 } else { 160 },
        );
        // Catch-all hit area so clicks inside flash the unlock hint pill.
        hits.push(body_rect, Action::FlashMbUnlockHint);

        let hint_txt = s.fans_mb_unlock_hint;
        let hw = text.measure(hint_txt, sf(12.0)) + sf(32.0);
        let pill_w = hw.clamp(sf(240.0), sf(520.0)).round() as i32;
        let pill_x = ctx.ox + si(560) - pill_w / 2;
        let pill_y = ctx.oy + si(118);
        let pill = Rect::new(pill_x, pill_y, pill_w, si(28));
        fb.fill_rounded_rect(
            pill,
            sf(6.0),
            if ctx.flash_mb_hint {
                p.amber
            } else {
                p.panel_bg
            },
            Some(if ctx.flash_mb_hint {
                p.accent_bright
            } else {
                p.card_border
            }),
        );
        let disp = truncate_to_width(
            text,
            hint_txt,
            (pill_w as f32 - sf(20.0)).max(20.0),
            sf(12.0),
        );
        let dw = text.measure(&disp, sf(12.0));
        text.draw(
            fb,
            pill.x as f32 + (pill.w as f32 - dw) * 0.5,
            pill.y as f32 + sf(7.5),
            &disp,
            sf(12.0),
            if ctx.flash_mb_hint {
                p.on_accent
            } else {
                p.panel_text
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_smooth_slider(
    text: &mut TextRenderer,
    fb: &mut Canvas<'_>,
    ox: i32,
    oy: i32,
    si: &impl Fn(i32) -> i32,
    sf: &impl Fn(f32) -> f32,
    y_logical: i32,
    label: &str,
    step: u8,
    left_lbl: &str,
    right_lbl: &str,
    p: &Palette,
) {
    let ld = truncate_to_width(text, label, sf(360.0), sf(12.0));
    text.draw(
        fb,
        (ox + si(114)) as f32,
        (oy + si(y_logical - 22)) as f32,
        &ld,
        sf(12.0),
        p.text_dim,
    );

    let x0 = (ox + si(FAN_SLIDER_X0)) as f32;
    let x1 = (ox + si(FAN_SLIDER_X1)) as f32;
    let sy = (oy + si(y_logical)) as f32;
    let span = x1 - x0;
    let cur_x = x0 + span * (step.min(4) as f32 / 4.0);

    fb.draw_line_aa(x0, sy, x1, sy, sf(2.6).max(2.0), p.panel_track);
    if cur_x > x0 {
        fb.draw_line_aa(x0, sy, cur_x, sy, sf(2.6).max(2.0), p.accent);
    }
    for i in 0..=4u8 {
        let dx = x0 + span * (i as f32 / 4.0);
        if i == step {
            fb.fill_circle(dx, sy, sf(5.8), p.accent);
        } else if i < step {
            fb.fill_circle(dx, sy, sf(4.2), p.card);
            fb.stroke_circle(dx, sy, sf(4.2), sf(1.6).max(1.2), p.accent);
        } else {
            fb.fill_circle(dx, sy, sf(4.2), p.card);
            fb.stroke_circle(dx, sy, sf(4.2), sf(1.4).max(1.0), p.card_border);
        }
    }

    text.draw(
        fb,
        x0 - sf(6.0),
        sy + sf(10.0),
        left_lbl,
        sf(11.0),
        p.text_muted,
    );
    let rw = text.measure(right_lbl, sf(11.0));
    text.draw(
        fb,
        x1 - rw + sf(6.0),
        sy + sf(10.0),
        right_lbl,
        sf(11.0),
        p.text_muted,
    );
}

// ---------------------------------------------------------------------------
// Screen 7 — Settings & Diagnostics
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render_settings(
    text: &mut TextRenderer,
    hits: &mut HitMap,
    fb: &mut Canvas<'_>,
    ctx: &ViewContext<'_>,
    p: &Palette,
    s: &Strings,
    r: &impl Fn(i32, i32, i32, i32) -> Rect,
    si: &impl Fn(i32) -> i32,
    sf: &impl Fn(f32) -> f32,
    scrolls: &mut ScrollBounds,
) {
    let card = r(84, 76, 952, 574);
    fb.fill_rounded_rect(card, sf(12.0), p.card, Some(p.card_border));

    let vp = r(
        SETTINGS_VP_RECT.x,
        SETTINGS_VP_RECT.y,
        SETTINGS_VP_RECT.w,
        SETTINGS_VP_RECT.h,
    );
    let total_content_h = 776;
    scrolls.settings_max = (total_content_h - SETTINGS_VP_RECT.h).max(0) as f32;
    let scroll = ctx.settings_scroll.clamp(0.0, scrolls.settings_max);
    let base_y = SETTINGS_VP_RECT.y + 10 - scroll.round() as i32;

    let vis = |y: i32, h: i32| -> bool {
        y + h >= SETTINGS_VP_RECT.y - 6 && y <= SETTINGS_VP_RECT.y + SETTINGS_VP_RECT.h + 6
    };

    // 1. Startup settings
    let y1 = base_y;
    if vis(y1, 64) {
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y1)) as f32,
            s.set_startup_title,
            sf(14.5),
            p.text,
        );
        draw_switch(
            hits,
            ctx.hovered,
            fb,
            r(120, y1 + 26, 44, 24),
            ctx.autostart_on,
            Action::ToggleAutostart,
            p,
            sf,
            Some(vp),
        );
        let auto_lbl = truncate_to_width(text, s.set_autostart_label, sf(380.0), sf(12.5));
        text.draw(
            fb,
            (ctx.ox + si(176)) as f32,
            (ctx.oy + si(y1 + 29)) as f32,
            &auto_lbl,
            sf(12.5),
            p.text_dim,
        );
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(640, y1 + 23, 130, 30),
            &format!(
                "{}: {}",
                s.sys_tray,
                if ctx.cfg.hide_to_tray { s.on } else { s.off }
            ),
            ctx.cfg.hide_to_tray,
            Action::ToggleTray,
            p,
            sf,
            Some(vp),
        );
        #[cfg(target_os = "windows")]
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(782, y1 + 23, 180, 30),
            &format!(
                "{}: {}",
                s.sys_prio,
                if ctx.cfg.high_priority {
                    s.prio_fast
                } else {
                    s.prio_norm
                }
            ),
            ctx.cfg.high_priority,
            Action::TogglePriority,
            p,
            sf,
            Some(vp),
        );
        fill_rect(fb, r(120, y1 + 61, 868, 1), p.card_border);
    }

    // 2. Temperature Unit
    let y2 = base_y + 72;
    if vis(y2, 64) {
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y2)) as f32,
            s.set_temp_unit_title,
            sf(14.5),
            p.text,
        );
        draw_radio(
            text,
            hits,
            ctx.hovered,
            fb,
            ctx.ox + si(120),
            ctx.oy + si(y2 + 24),
            si(190),
            si(28),
            s.set_celsius_full,
            ctx.cfg.unit == TempUnit::Celsius,
            Action::SetUnit(TempUnit::Celsius),
            p,
            sf,
            Some(vp),
        );
        draw_radio(
            text,
            hits,
            ctx.hovered,
            fb,
            ctx.ox + si(336),
            ctx.oy + si(y2 + 24),
            si(210),
            si(28),
            s.set_fahrenheit_full,
            ctx.cfg.unit == TempUnit::Fahrenheit,
            Action::SetUnit(TempUnit::Fahrenheit),
            p,
            sf,
            Some(vp),
        );
        fill_rect(fb, r(120, y2 + 60, 868, 1), p.card_border);
    }

    // 3. Language
    let y3 = base_y + 144;
    if vis(y3, 66) {
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y3)) as f32,
            s.set_language_title,
            sf(14.5),
            p.text,
        );
        let langs = [
            (Language::System, s.lang_auto),
            (Language::Ru, s.set_lang_name_ru),
            (Language::En, s.set_lang_name_en),
            (Language::Zh, s.set_lang_name_zh),
        ];
        for (i, (lang, lbl)) in langs.iter().enumerate() {
            draw_chip_action(
                text,
                hits,
                ctx.hovered,
                fb,
                r(120 + (i as i32) * 126, y3 + 24, 116, 30),
                lbl,
                ctx.cfg.language == *lang,
                Action::SetLanguage(*lang),
                p,
                sf,
                Some(vp),
            );
        }
        fill_rect(fb, r(120, y3 + 62, 868, 1), p.card_border);
    }

    // 4. Appearance (Theme + Pin + Compact)
    let y4 = base_y + 218;
    if vis(y4, 66) {
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y4)) as f32,
            s.set_appearance_title,
            sf(14.5),
            p.text,
        );
        let themes = [
            (Theme::System, s.theme_auto),
            (Theme::Light, s.theme_light),
            (Theme::Dark, s.theme_dark),
        ];
        for (i, (th, lbl)) in themes.iter().enumerate() {
            draw_chip_action(
                text,
                hits,
                ctx.hovered,
                fb,
                r(120 + (i as i32) * 126, y4 + 24, 116, 30),
                lbl,
                ctx.cfg.theme == *th,
                Action::SetTheme(*th),
                p,
                sf,
                Some(vp),
            );
        }
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(640, y4 + 24, 150, 30),
            if ctx.cfg.always_on_top {
                s.btn_pinned
            } else {
                s.btn_pin
            },
            ctx.cfg.always_on_top,
            Action::TogglePin,
            p,
            sf,
            Some(vp),
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(802, y4 + 24, 160, 30),
            s.btn_compact,
            false,
            Action::ToggleCompact,
            p,
            sf,
            Some(vp),
        );
        fill_rect(fb, r(120, y4 + 62, 868, 1), p.card_border);
    }

    // 5. Monitoring & Protection
    let y5 = base_y + 292;
    if vis(y5, 114) {
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y5)) as f32,
            s.set_protection_title,
            sf(14.5),
            p.text,
        );
        // Warn & Crit steppers
        let al_lbl = truncate_to_width(text, s.row_alerts, sf(150.0), sf(12.0));
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y5 + 31)) as f32,
            &al_lbl,
            sf(12.0),
            p.text_dim,
        );
        draw_stepper(
            text,
            hits,
            ctx.hovered,
            fb,
            278,
            y5 + 24,
            &format!("{} {}°C", s.alert_warn, ctx.cfg.warn_temp_c),
            p.amber,
            Action::AdjustWarnTemp(-ALERT_STEP_C),
            Action::AdjustWarnTemp(ALERT_STEP_C),
            p,
            r,
            sf,
            vp,
        );
        draw_stepper(
            text,
            hits,
            ctx.hovered,
            fb,
            420,
            y5 + 24,
            &format!("{} {}°C", s.alert_crit, ctx.cfg.crit_temp_c),
            p.red,
            Action::AdjustCritTemp(-ALERT_STEP_C),
            Action::AdjustCritTemp(ALERT_STEP_C),
            p,
            r,
            sf,
            vp,
        );
        // Poll Rate
        let pr_lbl = truncate_to_width(text, s.row_poll_rate, sf(130.0), sf(12.0));
        text.draw(
            fb,
            (ctx.ox + si(594)) as f32,
            (ctx.oy + si(y5 + 31)) as f32,
            &pr_lbl,
            sf(12.0),
            p.text_dim,
        );
        for (i, ms) in [500u64, 1000, 2000].iter().enumerate() {
            let lbl = match *ms {
                500 => "500 ms",
                1000 => "1 s",
                _ => "2 s",
            };
            draw_chip_action(
                text,
                hits,
                ctx.hovered,
                fb,
                r(736 + (i as i32) * 78, y5 + 24, 70, 29),
                lbl,
                ctx.cfg.poll_ms == *ms,
                Action::SetPollMs(*ms),
                p,
                sf,
                Some(vp),
            );
        }
        // Auto-Blank + Hotkeys row
        let ab_lbl = truncate_to_width(text, s.row_auto_blank, sf(150.0), sf(12.0));
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y5 + 70)) as f32,
            &ab_lbl,
            sf(12.0),
            p.text_dim,
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(278, y5 + 63, 86, 29),
            s.blank_sleep,
            ctx.cfg.blank_on_sleep,
            Action::ToggleBlankSleep,
            p,
            sf,
            Some(vp),
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(372, y5 + 63, 86, 29),
            s.blank_lock,
            ctx.cfg.blank_on_lock,
            Action::ToggleBlankLock,
            p,
            sf,
            Some(vp),
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(466, y5 + 63, 86, 29),
            s.blank_exit,
            ctx.cfg.blank_on_exit,
            Action::ToggleBlankExit,
            p,
            sf,
            Some(vp),
        );
        #[cfg(target_os = "windows")]
        {
            let hk_lbl = truncate_to_width(text, s.row_hotkeys, sf(110.0), sf(12.0));
            text.draw(
                fb,
                (ctx.ox + si(594)) as f32,
                (ctx.oy + si(y5 + 70)) as f32,
                &hk_lbl,
                sf(12.0),
                p.text_dim,
            );
            draw_chip_action(
                text,
                hits,
                ctx.hovered,
                fb,
                r(736, y5 + 63, 70, 29),
                if ctx.cfg.hotkeys_enabled { s.on } else { s.off },
                ctx.cfg.hotkeys_enabled,
                Action::ToggleHotkeys,
                p,
                sf,
                Some(vp),
            );
            text.draw(
                fb,
                (ctx.ox + si(816)) as f32,
                (ctx.oy + si(y5 + 70)) as f32,
                s.hotkeys_hint_keys,
                sf(11.5),
                p.text_dim,
            );
        }
        fill_rect(fb, r(120, y5 + 106, 868, 1), p.card_border);
    }

    // 6. About & Diagnostics (heading + version + ALL 5 buttons fit cleanly above fold!)
    let y6 = base_y + 412;
    if vis(y6, 320) {
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y6)) as f32,
            s.set_about_diag_title,
            sf(14.5),
            p.text,
        );
        let ver_str = format!("{} : {}", s.set_version, env!("CARGO_PKG_VERSION"));
        text.draw(
            fb,
            (ctx.ox + si(120)) as f32,
            (ctx.oy + si(y6 + 24)) as f32,
            &ver_str,
            sf(12.0),
            p.text_muted,
        );
        // Screen 7-style outline buttons
        draw_outline_btn(
            text,
            hits,
            ctx.hovered,
            fb,
            r(120, y6 + 50, 178, 34),
            s.set_github,
            p.accent,
            false,
            Action::OpenGithub,
            p,
            sf,
            Some(vp),
        );
        draw_outline_btn(
            text,
            hits,
            ctx.hovered,
            fb,
            r(310, y6 + 50, 136, 34),
            if ctx.copied_flash {
                s.btn_copied
            } else {
                s.btn_copy_log
            },
            p.accent,
            ctx.copied_flash,
            Action::CopyLog,
            p,
            sf,
            Some(vp),
        );
        draw_outline_btn(
            text,
            hits,
            ctx.hovered,
            fb,
            r(458, y6 + 50, 136, 34),
            s.btn_open_log,
            p.accent,
            false,
            Action::OpenLog,
            p,
            sf,
            Some(vp),
        );
        draw_outline_btn(
            text,
            hits,
            ctx.hovered,
            fb,
            r(606, y6 + 50, 136, 34),
            s.btn_packet_hex,
            if ctx.show_hex {
                p.accent_bright
            } else {
                p.accent
            },
            false,
            Action::ToggleHex,
            p,
            sf,
            Some(vp),
        );
        draw_chip_action(
            text,
            hits,
            ctx.hovered,
            fb,
            r(754, y6 + 50, 118, 34),
            if ctx.demo_mode {
                s.mode_demo
            } else {
                s.mode_live
            },
            ctx.demo_mode,
            Action::ToggleDemo,
            p,
            sf,
            Some(vp),
        );

        let backend_val = match ctx.conn {
            ConnectionMode::Daemon => format!("deeprustd IPC  •  {}", ctx.snap.source_note),
            ConnectionMode::Direct(_) => format!("Direct HID  •  {}", ctx.snap.source_note),
            ConnectionMode::None(_) if ctx.demo_mode => s.status_demo_active.to_string(),
            ConnectionMode::None(reason) => reason.clone(),
        };
        let fan_be = format!(
            "{} ({})",
            ctx.fan_status.backend_name,
            if ctx.fan_status.available {
                s.on
            } else {
                s.off
            }
        );
        let dev_val = if let Some(d) = ctx.devices.get(ctx.selected_dev_idx) {
            format!(
                "{} ({:04x}:{:04x}, {})",
                d.display_name(),
                d.vid,
                d.pid,
                d.protocol.as_str()
            )
        } else {
            s.subtitle_no_device.to_string()
        };
        let meta = [
            (s.row_backend, backend_val),
            (s.nav_fans, fan_be),
            (s.row_device, dev_val),
            (s.row_config_path, ctx.cfg_path_str.to_string()),
            (s.row_log_path, ctx.log_path_str.to_string()),
        ];
        for (i, (k, v)) in meta.iter().enumerate() {
            let my = y6 + 132 + (i as i32) * 20;
            let kd = truncate_to_width(text, k, sf(120.0), sf(11.0));
            text.draw(
                fb,
                (ctx.ox + si(120)) as f32,
                (ctx.oy + si(my)) as f32,
                &kd,
                sf(11.0),
                p.text_muted,
            );
            let vd = truncate_to_width(text, v, sf(720.0), sf(11.0));
            text.draw(
                fb,
                (ctx.ox + si(248)) as f32,
                (ctx.oy + si(my)) as f32,
                &vd,
                sf(11.0),
                p.text_dim,
            );
        }

        // Recessed TX packet hex & log tail box
        let box_y = y6 + 240;
        fb.fill_rounded_rect(
            r(120, box_y, 868, 108),
            sf(8.0),
            p.panel_bg,
            Some(p.panel_border),
        );
        let tx_disp = truncate_to_width(text, ctx.tx_summary, sf(840.0), sf(10.5));
        text.draw(
            fb,
            (ctx.ox + si(134)) as f32,
            (ctx.oy + si(box_y + 10)) as f32,
            &tx_disp,
            sf(10.5),
            if p.is_dark { p.accent_bright } else { p.accent },
        );
        fill_rect(fb, r(134, box_y + 30, 840, 1), p.panel_border);
        if ctx.log_tail.is_empty() {
            text.draw(
                fb,
                (ctx.ox + si(134)) as f32,
                (ctx.oy + si(box_y + 40)) as f32,
                s.log_empty,
                sf(10.0),
                p.panel_muted,
            );
        } else {
            let lines: Vec<&str> = ctx.log_tail.lines().collect();
            let start = lines.len().saturating_sub(4);
            for (i, line) in lines[start..].iter().enumerate() {
                let ld = truncate_to_width(text, line, sf(840.0), sf(10.0));
                text.draw(
                    fb,
                    (ctx.ox + si(134)) as f32,
                    (ctx.oy + si(box_y + 38 + (i as i32) * 16)) as f32,
                    &ld,
                    sf(10.0),
                    p.panel_muted,
                );
            }
        }
    }

    // Mask top/bottom scroll overflow cleanly (inside card AND outside card over p.bg!)
    fill_rect(fb, r(86, 78, 948, 10), p.card);
    fill_rect(fb, r(86, 636, 948, 14), p.card);
    fill_rect(fb, r(82, 650, 956, 24), p.bg);
    fb.stroke_rounded_rect(card, sf(12.0), sf(1.2).max(1.0), p.card_border);

    draw_scrollbar(
        fb,
        Rect::new(
            ctx.ox + si(1018),
            ctx.oy + si(SETTINGS_VP_RECT.y),
            si(5).max(3),
            si(SETTINGS_VP_RECT.h),
        ),
        scroll,
        scrolls.settings_max,
        p,
    );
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
    clip: Rect,
) {
    draw_chip_action(
        text,
        hits,
        hovered,
        fb,
        r(x, y, 24, 30),
        "-",
        false,
        dec_action,
        p,
        sf,
        Some(clip),
    );
    let mid = r(x + 26, y, 78, 30);
    fb.fill_rounded_rect(mid, sf(6.0), p.panel_bg, Some(border_tint));
    let disp = truncate_to_width(text, value_label, sf(70.0), sf(10.5));
    let lw = text.measure(&disp, sf(10.5));
    text.draw(
        fb,
        mid.x as f32 + (mid.w as f32 - lw) * 0.5,
        mid.y as f32 + sf(9.0),
        &disp,
        sf(10.5),
        p.panel_text,
    );
    draw_chip_action(
        text,
        hits,
        hovered,
        fb,
        r(x + 106, y, 24, 30),
        "+",
        false,
        inc_action,
        p,
        sf,
        Some(clip),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, ResolvedLang};
    use deeprust_core::telemetry::TelemetrySnapshot;

    #[test]
    fn network_and_io_rate_formatting_is_clean() {
        assert_eq!(format_net_rate(0.0), "0 KB/s");
        assert_eq!(format_net_rate(1.24), "1.2 KB/s");
        assert_eq!(format_net_rate(48.6), "49 KB/s");
        assert_eq!(format_net_rate(1024.0), "1.0 MB/s");
        assert_eq!(format_net_rate(2560.0), "2.5 MB/s");
        assert_eq!(format_net_rate(f32::NAN), "0 KB/s");

        assert_eq!(format_io_rate(0.0), "0 MB/s");
        assert_eq!(format_io_rate(4.8), "4.8 MB/s");
        assert_eq!(format_io_rate(240.4), "240 MB/s");
        assert_eq!(format_io_rate(-3.0), "0 MB/s");
    }

    #[test]
    fn curve_point_screen_roundtrip_and_ordering() {
        let pt = CurvePoint::new(65, 55);
        let (sx, sy) = curve_point_to_screen(pt, 0, 0, 1.0);
        let back = screen_to_curve_point(sx, sy, 0, 0, 1.0);
        assert_eq!(back, pt);

        // Scaled + offset roundtrip
        let (sx2, sy2) = curve_point_to_screen(pt, 40, 20, 1.25);
        let back2 = screen_to_curve_point(sx2, sy2, 40, 20, 1.25);
        assert_eq!(back2, pt);

        // Hit testing detects point near screen coords
        let curve = FanPreset::Standard.preset_curve();
        assert_eq!(hit_test_curve_point(&curve, sx, sy, 0, 0, 1.0), Some(2));
        assert_eq!(hit_test_curve_point(&curve, 0.0, 0.0, 0, 0, 1.0), None);

        // Neighbor ordering prevents crossing points
        let clamped = clamp_curve_point_ordered(&curve, 2, CurvePoint::new(10, 99));
        assert_eq!(clamped.temp_c, curve[1].temp_c + 2);
        assert_eq!(clamped.pwm_pct, 99);
        let clamped_hi = clamp_curve_point_ordered(&curve, 2, CurvePoint::new(95, 120));
        assert_eq!(clamped_hi.temp_c, curve[3].temp_c - 2);
        assert_eq!(clamped_hi.pwm_pct, 100);
    }

    #[test]
    fn smoothness_slider_hit_test_and_snap() {
        assert_eq!(screen_x_to_step(FAN_SLIDER_X0 as f32, 0, 1.0), 0);
        assert_eq!(screen_x_to_step(FAN_SLIDER_X1 as f32, 0, 1.0), 4);
        let mid = (FAN_SLIDER_X0 + FAN_SLIDER_X1) as f32 * 0.5;
        assert_eq!(screen_x_to_step(mid, 0, 1.0), 2);
        assert_eq!(
            hit_test_smooth_slider(mid, FAN_SLIDER_UP_Y as f32, 0, 0, 1.0),
            Some(true)
        );
        assert_eq!(
            hit_test_smooth_slider(mid, FAN_SLIDER_DOWN_Y as f32, 0, 0, 1.0),
            Some(false)
        );
        assert_eq!(hit_test_smooth_slider(10.0, 10.0, 0, 0, 1.0), None);
    }

    #[test]
    fn all_six_screens_render_without_panic_in_dark_and_light() {
        let mut tr = TextRenderer::load_system_font();
        let cfg = Config::default();
        let fan_cfg_locked = FanControlConfig::default();
        let fan_cfg_unlocked = FanControlConfig {
            motherboard_control: false,
            ..FanControlConfig::default()
        };
        let snap = TelemetrySnapshot::demo(7);
        let specs = SystemSpecs::collect(true);
        let fan_status = FanControllerStatus {
            backend_name: "demo",
            available: true,
            needs_admin: false,
            note: "demo".to_string(),
        };
        let fan_states: Vec<FanChannelState> = (0..5)
            .map(|i| FanChannelState {
                index: i,
                name: format!("Fan #{}", i + 1),
                rpm: if i == 0 { 902 } else { 0 },
                pwm_pct: 40,
                controllable: true,
            })
            .collect();
        let conn = ConnectionMode::None("demo".to_string());
        let s = i18n::strings(ResolvedLang::Ru);
        let r = |x: i32, y: i32, w: i32, h: i32| Rect::new(x, y, w, h);
        let si = |v: i32| v;
        let sf = |v: f32| v;

        for pal in [Palette::DARK, Palette::LIGHT] {
            for (page, fcfg) in [
                (Page::Dashboard, &fan_cfg_locked),
                (Page::Specs, &fan_cfg_locked),
                (Page::Devices, &fan_cfg_locked),
                (Page::DeviceDetail, &fan_cfg_locked),
                (Page::Fans, &fan_cfg_locked),
                (Page::Fans, &fan_cfg_unlocked),
                (Page::Settings, &fan_cfg_locked),
            ] {
                let mut pixels = vec![pal.bg; (BASE_W * BASE_H) as usize];
                let mut fb = Canvas::new(&mut pixels, BASE_W as usize, BASE_H as usize);
                let mut hits = HitMap::default();
                let mut scrolls = ScrollBounds::default();
                let ctx = ViewContext {
                    cfg: &cfg,
                    cfg_path_str: "config.toml",
                    log_path_str: "deeprust.log",
                    fan_cfg: fcfg,
                    fan_states: &fan_states,
                    fan_status: &fan_status,
                    pawnio_setup: &PawnIoSetupState::NotApplicable,
                    pawnio_setup_pending: false,
                    snap: &snap,
                    specs: &specs,
                    devices: &[],
                    selected_dev_idx: 0,
                    selected_gpu_idx: 0,
                    selected_fan_idx: 0,
                    editing_fan: None,
                    edit_fan_buf: "",
                    fan_curve_drag_idx: None,
                    flash_mb_hint: false,
                    conn: &conn,
                    cur_proto: ProtocolFamily::ChDigital06,
                    active_mode: DisplayMode::Cpu,
                    effective_screen_on: true,
                    alt_phase: false,
                    demo_mode: true,
                    autostart_on: false,
                    show_hex: false,
                    saved_flash: false,
                    copied_flash: false,
                    tx_summary: "TX (42B): 10 68 ...",
                    log_tail: "info: started\n",
                    discovered_fans: &[],
                    storage_scroll: 0.0,
                    specs_scroll: 0.0,
                    devices_scroll: 0.0,
                    settings_scroll: 0.0,
                    fan_strip_scroll: 0.0,
                    hovered: None,
                    cursor_px: (-1, -1),
                    scale: 1.0,
                    ox: 0,
                    oy: 0,
                    resolved_lang: ResolvedLang::Ru,
                };
                match page {
                    Page::Dashboard => render_dashboard(
                        &mut tr,
                        &mut hits,
                        &mut fb,
                        &ctx,
                        &pal,
                        s,
                        &r,
                        &si,
                        &sf,
                        &mut scrolls,
                    ),
                    Page::Specs => {
                        render_specs(&mut tr, &mut fb, &ctx, &pal, s, &r, &si, &sf, &mut scrolls)
                    }
                    Page::Devices => render_devices(
                        &mut tr,
                        &mut hits,
                        &mut fb,
                        &ctx,
                        &pal,
                        s,
                        &r,
                        &si,
                        &sf,
                        &mut scrolls,
                    ),
                    Page::DeviceDetail => render_device_detail(
                        &mut tr, &mut hits, &mut fb, &ctx, &pal, s, &r, &si, &sf,
                    ),
                    Page::Fans => render_fans(
                        &mut tr,
                        &mut hits,
                        &mut fb,
                        &ctx,
                        &pal,
                        s,
                        &r,
                        &si,
                        &sf,
                        &mut scrolls,
                    ),
                    Page::Settings => render_settings(
                        &mut tr,
                        &mut hits,
                        &mut fb,
                        &ctx,
                        &pal,
                        s,
                        &r,
                        &si,
                        &sf,
                        &mut scrolls,
                    ),
                }
                assert!(
                    pixels.iter().any(|&px| px != pal.bg),
                    "page {page:?} rendered blank"
                );
            }
        }
    }
}
