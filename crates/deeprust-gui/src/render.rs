//! Ultra-lightweight anti-aliased software 2D renderer over a reusable `u32` framebuffer.
//!
//! Uses zero GPU context (zero Mesa/NVIDIA/DirectX shader RSS), SDF rounded rectangles,
//! a crisp 7-segment display renderer matching the CH270 Digital panel, and a cached
//! `fontdue` rasterizer backed by the OS system font (no bundled proprietary fonts).

use fontdue::{Font, FontSettings};
use std::collections::{HashMap, HashSet};
use std::fs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Pure vector icon set rendered via anti-aliased SDF primitives and lines.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorIcon {
    // Left nav rail
    NavDashboard,
    NavSpecs,
    NavDevices,
    NavFans,
    NavSettings,
    // Hardware & metric icons
    CpuChip,
    GpuCard,
    MemoryStick,
    Drive,
    NetworkCloud,
    ArrowUpCircle,
    ArrowDownCircle,
    ChevronRight,
    ChevronDown,
    FanBlades,
    EditPencil,
    SyncArrows,
    Motherboard,
    // Fan preset icons
    PresetSilent,
    PresetStandard,
    PresetPerf,
    PresetFull,
    PresetCustom,
    // Brand & device silhouettes
    DeepRustMark,
    ChassisSilhouette,
    CoolerSilhouette,
}

#[allow(dead_code)]
#[inline]
fn blend_rgb(base: u32, overlay: u32, t: f32) -> u32 {
    let a = t.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let r = ((((base >> 16) & 0xff) as f32) * inv + (((overlay >> 16) & 0xff) as f32) * a)
        .round()
        .clamp(0.0, 255.0) as u32;
    let g = ((((base >> 8) & 0xff) as f32) * inv + (((overlay >> 8) & 0xff) as f32) * a)
        .round()
        .clamp(0.0, 255.0) as u32;
    let b = (((base & 0xff) as f32) * inv + ((overlay & 0xff) as f32) * a)
        .round()
        .clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

struct CachedGlyph {
    w: usize,
    h: usize,
    xmin: i32,
    ymin: i32,
    advance: f32,
    bitmap: Vec<u8>,
}

/// Returns `true` for CJK ideograph / punctuation / fullwidth code points that
/// require loading the optional system CJK fallback font (`msyh.ttc`,
/// `NotoSansCJK`, etc.).
fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{2E80}'..='\u{303F}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3100}'..='\u{312F}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FE30}'..='\u{FE4F}'
            | '\u{FF00}'..='\u{FFEF}'
    )
}

/// System-font text renderer with ordered fallback chain (Latin -> Cyrillic ->
/// lazily loaded CJK) and per-`(char, size)` glyph caching.
pub struct TextRenderer {
    fonts: Vec<Font>,
    cjk_paths: &'static [&'static str],
    cjk_loaded: bool,
    settings: FontSettings,
    cache: HashMap<(char, u16), CachedGlyph>,
}

impl TextRenderer {
    pub fn load_system_font() -> Self {
        let eager_tiers: &[&[&str]] = if cfg!(target_os = "windows") {
            &[
                // Tier 1: Primary Latin (Barlow per docs/DESIGN.md)
                &[
                    r"C:\Windows\Fonts\Barlow-Regular.ttf",
                    r"C:\Windows\Fonts\Barlow-Medium.ttf",
                    r"C:\Windows\Fonts\Barlow-SemiBold.ttf",
                ],
                // Tier 2: System Sans with Cyrillic
                &[
                    r"C:\Windows\Fonts\segoeui.ttf",
                    r"C:\Windows\Fonts\arial.ttf",
                    r"C:\Windows\Fonts\calibri.ttf",
                    r"C:\Windows\Fonts\consola.ttf",
                ],
            ]
        } else {
            &[
                // Tier 1: Primary Latin (Barlow per docs/DESIGN.md)
                &[
                    "/usr/share/fonts/truetype/barlow/Barlow-Regular.ttf",
                    "/usr/share/fonts/TTF/Barlow-Regular.ttf",
                    "/usr/share/fonts/barlow/Barlow-Regular.ttf",
                ],
                // Tier 2: System Sans with Cyrillic
                &[
                    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                    "/usr/share/fonts/TTF/DejaVuSans.ttf",
                    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
                    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
                    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
                    "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
                    "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
                ],
            ]
        };

        // Tier 3: System CJK (Simplified Chinese) — loaded lazily on first CJK glyph
        // because fontdue eagerly parses every glyph outline (~170 MB RAM for msyh.ttc).
        let cjk_paths: &'static [&'static str] = if cfg!(target_os = "windows") {
            &[
                r"C:\Windows\Fonts\msyh.ttc",
                r"C:\Windows\Fonts\msyh.ttf",
                r"C:\Windows\Fonts\simsun.ttc",
                r"C:\Windows\Fonts\simhei.ttf",
            ]
        } else {
            &[
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            ]
        };

        // Disable unused GSUB substitution loading and tune outline subdivision scale
        // for our 11-24 px UI typography to reduce heap usage.
        let settings = FontSettings {
            collection_index: 0,
            scale: 20.0,
            load_substitutions: false,
        };
        let mut fonts = Vec::with_capacity(3);
        let mut seen = HashSet::new();
        for tier in eager_tiers {
            for &path in *tier {
                if seen.contains(path) {
                    continue;
                }
                if let Ok(bytes) = fs::read(path) {
                    if let Ok(f) = Font::from_bytes(bytes, settings) {
                        seen.insert(path);
                        fonts.push(f);
                        break;
                    }
                }
            }
        }
        Self {
            fonts,
            cjk_paths,
            cjk_loaded: false,
            settings,
            cache: HashMap::with_capacity(192),
        }
    }

    fn ensure_cjk_loaded(&mut self) {
        if self.cjk_loaded {
            return;
        }
        self.cjk_loaded = true;
        for &path in self.cjk_paths {
            if let Ok(bytes) = fs::read(path) {
                if let Ok(f) = Font::from_bytes(bytes, self.settings) {
                    self.fonts.push(f);
                    break;
                }
            }
        }
    }

    fn glyph_font(&mut self, ch: char) -> Option<&Font> {
        if let Some(idx) = self.fonts.iter().position(|f| f.lookup_glyph_index(ch) != 0) {
            return self.fonts.get(idx);
        }
        if !self.cjk_loaded && is_cjk_char(ch) {
            self.ensure_cjk_loaded();
            if let Some(idx) = self.fonts.iter().position(|f| f.lookup_glyph_index(ch) != 0) {
                return self.fonts.get(idx);
            }
        }
        self.fonts.first()
    }

    fn cached_glyph(&mut self, ch: char, key_sz: u16) -> Option<&CachedGlyph> {
        let key = (ch, key_sz);
        if !self.cache.contains_key(&key) {
            let (metrics, bitmap) = {
                let font = self.glyph_font(ch)?;
                font.rasterize(ch, key_sz as f32)
            };
            self.cache.insert(
                key,
                CachedGlyph {
                    w: metrics.width,
                    h: metrics.height,
                    xmin: metrics.xmin,
                    ymin: metrics.ymin,
                    advance: metrics.advance_width,
                    bitmap,
                },
            );
        }
        self.cache.get(&key)
    }

    pub fn measure(&mut self, text: &str, size_px: f32) -> f32 {
        if self.fonts.is_empty() {
            return (text.chars().count() as f32) * (size_px * 0.62);
        }
        let key_sz = (size_px.round().clamp(6.0, 96.0)) as u16;
        let mut width = 0.0f32;
        for ch in text.chars() {
            if let Some(entry) = self.cached_glyph(ch, key_sz) {
                width += entry.advance;
            }
        }
        width
    }

    pub fn draw(
        &mut self,
        fb: &mut Canvas<'_>,
        x: f32,
        y: f32,
        text: &str,
        size_px: f32,
        color: u32,
    ) {
        if self.fonts.is_empty() {
            return;
        }
        let key_sz = (size_px.round().clamp(6.0, 96.0)) as u16;
        let baseline = y + key_sz as f32 * 0.82;
        let mut pen_x = x;

        for ch in text.chars() {
            let Some(g) = self.cached_glyph(ch, key_sz) else {
                continue;
            };
            let gx = pen_x.round() as i32 + g.xmin;
            let gy = baseline.round() as i32 - g.ymin - g.h as i32;
            for row in 0..g.h {
                let py = gy + row as i32;
                if py < 0 || py >= fb.height as i32 {
                    continue;
                }
                for col in 0..g.w {
                    let a = g.bitmap[row * g.w + col];
                    if a == 0 {
                        continue;
                    }
                    let px = gx + col as i32;
                    fb.blend_pixel(px, py, color, a);
                }
            }
            pen_x += g.advance;
        }
    }
}

/// RGB framebuffer wrapper (`0x00RRGGBB` format expected by `softbuffer`).
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: usize, height: usize) -> Self {
        Self {
            pixels,
            width,
            height,
        }
    }

    pub fn clear(&mut self, color: u32) {
        self.pixels.fill(color);
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: u32, alpha: u8) {
        if x < 0 || y < 0 {
            return;
        }
        let ux = x as usize;
        let uy = y as usize;
        if ux >= self.width || uy >= self.height || alpha == 0 {
            return;
        }
        let idx = uy * self.width + ux;
        if alpha == 255 {
            self.pixels[idx] = color;
            return;
        }
        let dst = self.pixels[idx];
        let a = alpha as u32;
        let inv = 255 - a;
        let r = (((color >> 16) & 0xff) * a + ((dst >> 16) & 0xff) * inv) / 255;
        let g = (((color >> 8) & 0xff) * a + ((dst >> 8) & 0xff) * inv) / 255;
        let b = ((color & 0xff) * a + (dst & 0xff) * inv) / 255;
        self.pixels[idx] = (r << 16) | (g << 8) | b;
    }

    /// Blit a square or rectangular RGBA8 image scaled with bilinear sampling.
    pub fn draw_rgba_scaled(&mut self, dst: Rect, src: &[u8], sw: usize, sh: usize) {
        let (dx, dy, dw, dh) = (dst.x, dst.y, dst.w, dst.h);
        if dw <= 0 || dh <= 0 || sw == 0 || sh == 0 || src.len() < sw * sh * 4 {
            return;
        }
        for oy in 0..dh {
            let py = dy + oy;
            if py < 0 || py >= self.height as i32 {
                continue;
            }
            let sy = (oy as f32 + 0.5) * (sh as f32 / dh as f32) - 0.5;
            let sy0 = sy.floor().clamp(0.0, (sh - 1) as f32) as usize;
            let sy1 = (sy0 + 1).min(sh - 1);
            let fy = (sy - sy0 as f32).clamp(0.0, 1.0);
            for ox in 0..dw {
                let px = dx + ox;
                if px < 0 || px >= self.width as i32 {
                    continue;
                }
                let sx = (ox as f32 + 0.5) * (sw as f32 / dw as f32) - 0.5;
                let sx0 = sx.floor().clamp(0.0, (sw - 1) as f32) as usize;
                let sx1 = (sx0 + 1).min(sw - 1);
                let fx = (sx - sx0 as f32).clamp(0.0, 1.0);
                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;
                let p00 = (sy0 * sw + sx0) * 4;
                let p10 = (sy0 * sw + sx1) * 4;
                let p01 = (sy1 * sw + sx0) * 4;
                let p11 = (sy1 * sw + sx1) * 4;
                let sample = |ch: usize| -> f32 {
                    src[p00 + ch] as f32 * w00
                        + src[p10 + ch] as f32 * w10
                        + src[p01 + ch] as f32 * w01
                        + src[p11 + ch] as f32 * w11
                };
                let a = sample(3).round().clamp(0.0, 255.0) as u8;
                if a == 0 {
                    continue;
                }
                let r = sample(0).round().clamp(0.0, 255.0) as u32;
                let g = sample(1).round().clamp(0.0, 255.0) as u32;
                let b = sample(2).round().clamp(0.0, 255.0) as u32;
                self.blend_pixel(px, py, (r << 16) | (g << 8) | b, a);
            }
        }
    }

    /// Anti-aliased SDF rounded rectangle fill with optional 1 px border.
    pub fn fill_rounded_rect(
        &mut self,
        rect: Rect,
        radius: f32,
        fill: u32,
        border: Option<u32>,
    ) {
        let x0 = rect.x.max(0);
        let y0 = rect.y.max(0);
        let x1 = (rect.x + rect.w).min(self.width as i32);
        let y1 = (rect.y + rect.h).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let cx = rect.x as f32 + rect.w as f32 * 0.5;
        let cy = rect.y as f32 + rect.h as f32 * 0.5;
        let hx = rect.w as f32 * 0.5;
        let hy = rect.h as f32 * 0.5;
        let r = radius.min(hx).min(hy).max(0.0);

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - (hy - r);
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - (hx - r);
                let ox = dx.max(0.0);
                let oy = dy.max(0.0);
                let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - r;
                if dist > 0.75 {
                    continue;
                }
                let outer_a = ((0.75 - dist) / 1.5).clamp(0.0, 1.0);
                if let Some(bc) = border {
                    if dist >= -1.25 {
                        self.blend_pixel(px, py, bc, (outer_a * 255.0) as u8);
                        continue;
                    }
                }
                self.blend_pixel(px, py, fill, (outer_a * 255.0) as u8);
            }
        }
    }

    /// Filled anti-aliased circle (status dots, toggle thumb).
    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: u32) {
        let x0 = (cx - radius - 1.5).floor().max(0.0) as i32;
        let y0 = (cy - radius - 1.5).floor().max(0.0) as i32;
        let x1 = (cx + radius + 1.5).ceil().min(self.width as f32) as i32;
        let y1 = (cy + radius + 1.5).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt() - radius;
                if dist <= 0.75 {
                    let a = ((0.75 - dist) / 1.5).clamp(0.0, 1.0);
                    self.blend_pixel(px, py, color, (a * 255.0) as u8);
                }
            }
        }
    }

    /// Anti-aliased circle outline (radio rings, gauge bezels, icon rings).
    #[allow(dead_code)]
    pub fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, color: u32) {
        self.draw_arc_ring(cx, cy, radius, thickness, 0.0, 360.0, color);
    }

    /// Solid matte translucent rectangle scrim (e.g. locked fan-control dimming overlay).
    #[allow(dead_code)]
    pub fn fill_rect_alpha(&mut self, rect: Rect, color: u32, alpha: u8) {
        if alpha == 0 {
            return;
        }
        let x0 = rect.x.max(0);
        let y0 = rect.y.max(0);
        let x1 = (rect.x + rect.w).min(self.width as i32);
        let y1 = (rect.y + rect.h).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_pixel(px, py, color, alpha);
            }
        }
    }

    /// Crisp anti-aliased SDF rounded rectangle outline (buttons, radio boxes, chart frames).
    #[allow(dead_code)]
    pub fn stroke_rounded_rect(&mut self, rect: Rect, radius: f32, thickness: f32, color: u32) {
        if thickness <= 0.0 || rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let pad = 1;
        let x0 = (rect.x - pad).max(0);
        let y0 = (rect.y - pad).max(0);
        let x1 = (rect.x + rect.w + pad).min(self.width as i32);
        let y1 = (rect.y + rect.h + pad).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let cx = rect.x as f32 + rect.w as f32 * 0.5;
        let cy = rect.y as f32 + rect.h as f32 * 0.5;
        let hx = rect.w as f32 * 0.5;
        let hy = rect.h as f32 * 0.5;
        let r = radius.min(hx).min(hy).max(0.0);
        let half_t = thickness * 0.5;
        // Centerline sits `half_t` inside the rect boundary so outer edge stays inside `rect`.
        let r_mid = (r - half_t).max(0.0);
        let hx_mid = (hx - half_t).max(0.0);
        let hy_mid = (hy - half_t).max(0.0);
        let max_d = half_t + 0.75;

        // Fast interior skip band along X for tall rectangles.
        let inner_y_lo = rect.y + (r.max(thickness) as i32) + 2;
        let inner_y_hi = rect.y + rect.h - (r.max(thickness) as i32) - 2;
        let inner_x_lo = rect.x + (thickness.ceil() as i32) + 2;
        let inner_x_hi = rect.x + rect.w - (thickness.ceil() as i32) - 2;
        let has_x_skip = inner_x_hi > inner_x_lo && inner_y_hi > inner_y_lo;

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - (hy_mid - r_mid);
            let skip_mid = has_x_skip && py >= inner_y_lo && py < inner_y_hi;
            let mut px = x0;
            while px < x1 {
                if skip_mid && px == inner_x_lo {
                    px = inner_x_hi;
                    continue;
                }
                let dx = (px as f32 + 0.5 - cx).abs() - (hx_mid - r_mid);
                let ox = dx.max(0.0);
                let oy = dy.max(0.0);
                let sd = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - r_mid;
                let dist = sd.abs() - half_t;
                if dist <= 0.75 && dist <= max_d {
                    let a = ((0.75 - dist) / 1.5).clamp(0.0, 1.0);
                    self.blend_pixel(px, py, color, (a * 255.0) as u8);
                }
                px += 1;
            }
        }
    }

    /// Crisp anti-aliased SDF line segment with rounded endcaps (capsule SDF).
    #[allow(dead_code)]
    pub fn draw_line_aa(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: u32,
    ) {
        if thickness <= 0.0 {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;
        let bx0 = (x0.min(x1) - pad).floor().max(0.0) as i32;
        let by0 = (y0.min(y1) - pad).floor().max(0.0) as i32;
        let bx1 = (x0.max(x1) + pad).ceil().min(self.width as f32) as i32;
        let by1 = (y0.max(y1) + pad).ceil().min(self.height as f32) as i32;
        if bx1 <= bx0 || by1 <= by0 {
            return;
        }

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len_sq = vx * vx + vy * vy;
        if len_sq < 1e-6 {
            self.fill_circle(x0, y0, half_t, color);
            return;
        }
        let inv_len_sq = 1.0 / len_sq;

        for py in by0..by1 {
            let p_y = py as f32 + 0.5 - y0;
            for px in bx0..bx1 {
                let p_x = px as f32 + 0.5 - x0;
                let t = ((p_x * vx + p_y * vy) * inv_len_sq).clamp(0.0, 1.0);
                let dx = p_x - vx * t;
                let dy = p_y - vy * t;
                let dist = (dx * dx + dy * dy).sqrt() - half_t;
                if dist <= 0.75 {
                    let a = ((0.75 - dist) / 1.5).clamp(0.0, 1.0);
                    self.blend_pixel(px, py, color, (a * 255.0) as u8);
                }
            }
        }
    }

    /// Convenience anti-aliased polyline renderer (fan curves, graph outlines, vector strokes).
    #[allow(dead_code)]
    pub fn draw_polyline_aa(&mut self, pts: &[(f32, f32)], thickness: f32, color: u32) {
        if pts.len() < 2 {
            return;
        }
        for pair in pts.windows(2) {
            self.draw_line_aa(pair[0].0, pair[0].1, pair[1].0, pair[1].1, thickness, color);
        }
    }

    /// Anti-aliased dashed line segment (helpful for fan-curve chart gridlines).
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn draw_dashed_line_aa(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        dash_len: f32,
        gap_len: f32,
        color: u32,
    ) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let total = (dx * dx + dy * dy).sqrt();
        if total < 1e-4 || dash_len <= 0.0 {
            return;
        }
        let step = dash_len + gap_len.max(0.0);
        let ux = dx / total;
        let uy = dy / total;
        let mut s = 0.0f32;
        while s < total {
            let e = (s + dash_len).min(total);
            self.draw_line_aa(
                x0 + ux * s,
                y0 + uy * s,
                x0 + ux * e,
                y0 + uy * e,
                thickness,
                color,
            );
            s += step;
        }
    }

    /// Crisp anti-aliased SDF circular arc with rounded endcaps.
    ///
    /// Angles are in degrees with `0° = +X` (right), clockwise positive in screen coordinates
    /// (e.g. dashboard gauges sweep `240°` from `150°` to `390°`).
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn draw_arc_ring(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        start_deg: f32,
        sweep_deg: f32,
        color: u32,
    ) {
        if thickness <= 0.0 || radius < 0.0 || sweep_deg.abs() < 1e-4 {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;
        let full = sweep_deg.abs() >= 360.0;

        // Compute tight bounding box from arc endpoints and spanned cardinal angles.
        let (min_x, min_y, max_x, max_y) = if full {
            (
                cx - radius - pad,
                cy - radius - pad,
                cx + radius + pad,
                cy + radius + pad,
            )
        } else {
            let start = if sweep_deg >= 0.0 {
                start_deg
            } else {
                start_deg + sweep_deg
            };
            let span = sweep_deg.abs();
            let s_rad = start.to_radians();
            let e_rad = (start + span).to_radians();
            let mut mnx = s_rad.cos().min(e_rad.cos()) * radius;
            let mut mxx = s_rad.cos().max(e_rad.cos()) * radius;
            let mut mny = s_rad.sin().min(e_rad.sin()) * radius;
            let mut mxy = s_rad.sin().max(e_rad.sin()) * radius;

            let start_mod = start.rem_euclid(360.0);
            for (deg, px, py) in [
                (0.0f32, radius, 0.0f32),
                (90.0f32, 0.0f32, radius),
                (180.0f32, -radius, 0.0f32),
                (270.0f32, 0.0f32, -radius),
            ] {
                let rel = (deg - start_mod).rem_euclid(360.0);
                if rel <= span {
                    mnx = mnx.min(px);
                    mxx = mxx.max(px);
                    mny = mny.min(py);
                    mxy = mxy.max(py);
                }
            }
            (cx + mnx - pad, cy + mny - pad, cx + mxx + pad, cy + mxy + pad)
        };

        let x0 = min_x.floor().max(0.0) as i32;
        let y0 = min_y.floor().max(0.0) as i32;
        let x1 = max_x.ceil().min(self.width as f32) as i32;
        let y1 = max_y.ceil().min(self.height as f32) as i32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let outer_r = radius + pad;
        let inner_r = (radius - pad).max(0.0);
        let outer_r2 = outer_r * outer_r;
        let inner_r2 = inner_r * inner_r;

        if full {
            for py in y0..y1 {
                let dy = py as f32 + 0.5 - cy;
                let dy2 = dy * dy;
                for px in x0..x1 {
                    let dx = px as f32 + 0.5 - cx;
                    let r2 = dx * dx + dy2;
                    if r2 > outer_r2 || r2 < inner_r2 {
                        continue;
                    }
                    let dist = (r2.sqrt() - radius).abs() - half_t;
                    if dist <= 0.75 {
                        let a = ((0.75 - dist) / 1.5).clamp(0.0, 1.0);
                        self.blend_pixel(px, py, color, (a * 255.0) as u8);
                    }
                }
            }
            return;
        }

        let start = if sweep_deg >= 0.0 {
            start_deg
        } else {
            start_deg + sweep_deg
        };
        let half_sweep = (sweep_deg.abs() * 0.5).to_radians();
        let mid_rad = (start + sweep_deg.abs() * 0.5).to_radians();
        let cos_m = mid_rad.cos();
        let sin_m = mid_rad.sin();
        let sc_sin = half_sweep.sin();
        let sc_cos = half_sweep.cos();
        let cap_x = radius * sc_cos;
        let cap_y = radius * sc_sin;

        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            let dy2 = dy * dy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let r2 = dx * dx + dy2;
                if r2 > outer_r2 || r2 < inner_r2 {
                    continue;
                }
                // Rotate into arc-centered frame and fold across +X axis.
                let rx = dx * cos_m + dy * sin_m;
                let ry = (-dx * sin_m + dy * cos_m).abs();
                let center_dist = if sc_sin * rx > sc_cos * ry {
                    (r2.sqrt() - radius).abs()
                } else {
                    let ex = rx - cap_x;
                    let ey = ry - cap_y;
                    (ex * ex + ey * ey).sqrt()
                };
                let dist = center_dist - half_t;
                if dist <= 0.75 {
                    let a = ((0.75 - dist) / 1.5).clamp(0.0, 1.0);
                    self.blend_pixel(px, py, color, (a * 255.0) as u8);
                }
            }
        }
    }

    /// Thin radial threshold tick mark centered on `radius` at `angle_deg` (`0° = +X`, clockwise).
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn draw_radial_tick(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        length: f32,
        angle_deg: f32,
        thickness: f32,
        color: u32,
    ) {
        let rad = angle_deg.to_radians();
        let ux = rad.cos();
        let uy = rad.sin();
        let r0 = radius - length * 0.5;
        let r1 = radius + length * 0.5;
        self.draw_line_aa(
            cx + ux * r0,
            cy + uy * r0,
            cx + ux * r1,
            cy + uy * r1,
            thickness,
            color,
        );
    }

    /// Flat matte diagonal-hatched progress bar (Memory & Storage bars).
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn draw_hatched_bar(
        &mut self,
        rect: Rect,
        radius: f32,
        fill_frac: f32,
        fill_color: u32,
        hatch_color: u32,
        track_color: u32,
        border_color: Option<u32>,
    ) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let x0 = rect.x.max(0);
        let y0 = rect.y.max(0);
        let x1 = (rect.x + rect.w).min(self.width as i32);
        let y1 = (rect.y + rect.h).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let frac = fill_frac.clamp(0.0, 1.0);
        let fill_x_end = rect.x as f32 + rect.w as f32 * frac;
        let cx = rect.x as f32 + rect.w as f32 * 0.5;
        let cy = rect.y as f32 + rect.h as f32 * 0.5;
        let hx = rect.w as f32 * 0.5;
        let hy = rect.h as f32 * 0.5;
        let r = radius.min(hx).min(hy).max(0.0);

        // Diagonal stripe geometry (`/` orientation matching Screen 1).
        const PITCH: f32 = 9.0;
        const STRIPE_W: f32 = 3.2;

        for py in y0..y1 {
            let p_y = py as f32 + 0.5;
            let dy = (p_y - cy).abs() - (hy - r);
            for px in x0..x1 {
                let p_x = px as f32 + 0.5;
                let dx = (p_x - cx).abs() - (hx - r);
                let ox = dx.max(0.0);
                let oy = dy.max(0.0);
                let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - r;
                if dist > 0.75 {
                    continue;
                }
                let outer_a = ((0.75 - dist) / 1.5).clamp(0.0, 1.0);
                let in_border = border_color.is_some() && dist >= -1.25;
                if in_border {
                    if let Some(bc) = border_color {
                        self.blend_pixel(px, py, bc, (outer_a * 255.0) as u8);
                        continue;
                    }
                }

                // Base track or hatched fill clipped cleanly to the rounded rect.
                let base_a = (outer_a * 255.0) as u8;
                if frac <= 0.0 || p_x > fill_x_end + 0.75 {
                    self.blend_pixel(px, py, track_color, base_a);
                    continue;
                }

                // Fill edge anti-aliasing.
                let fill_cov = ((fill_x_end + 0.5 - p_x).clamp(0.0, 1.0)) * outer_a;
                let track_cov = outer_a - fill_cov;
                if track_cov > 0.001 {
                    self.blend_pixel(px, py, track_color, (track_cov * 255.0) as u8);
                }
                if fill_cov > 0.001 {
                    // Blend flat matte stripe color over fill_color.
                    let phase = ((p_x - rect.x as f32) + (p_y - rect.y as f32)).rem_euclid(PITCH);
                    let stripe_d = (phase - STRIPE_W * 0.5).abs() - STRIPE_W * 0.5;
                    let stripe_a = ((0.75 - stripe_d) / 1.5).clamp(0.0, 1.0);
                    let fc = blend_rgb(fill_color, hatch_color, stripe_a);
                    self.blend_pixel(px, py, fc, (fill_cov * 255.0) as u8);
                }
            }
        }
    }

    /// Render a crisp geometric vector icon scaled cleanly into `rect`.
    #[allow(dead_code)]
    pub fn draw_icon(&mut self, icon: VectorIcon, rect: Rect, color: u32, accent: u32) {
        let s = rect.w.min(rect.h).max(1) as f32;
        let ox = rect.x as f32 + (rect.w as f32 - s) * 0.5;
        let oy = rect.y as f32 + (rect.h as f32 - s) * 0.5;
        let px = |u: f32| ox + u * s;
        let py = |v: f32| oy + v * s;
        let t = (s * 0.075).clamp(1.2, 3.0);
        let t_thin = (s * 0.055).clamp(1.0, 2.2);

        match icon {
            VectorIcon::NavDashboard => {
                // Speedometer gauge arc with angled needle and center hub.
                self.draw_arc_ring(px(0.5), py(0.53), s * 0.36, t, 140.0, 260.0, color);
                self.draw_line_aa(px(0.5), py(0.53), px(0.67), py(0.35), t, accent);
                self.fill_circle(px(0.5), py(0.53), s * 0.07, color);
                self.draw_line_aa(px(0.27), py(0.76), px(0.73), py(0.76), t_thin, color);
            }
            VectorIcon::NavSpecs => {
                // Monitor bezel with vertical accent bar and base stand.
                let body = Rect::new(
                    px(0.14).round() as i32,
                    py(0.18).round() as i32,
                    (s * 0.72).round().max(1.0) as i32,
                    (s * 0.50).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(body, s * 0.08, t, color);
                self.draw_line_aa(px(0.5), py(0.68), px(0.5), py(0.82), t, color);
                self.draw_line_aa(px(0.30), py(0.82), px(0.70), py(0.82), t, color);
                self.draw_line_aa(px(0.29), py(0.35), px(0.56), py(0.35), t_thin, accent);
                self.draw_line_aa(px(0.29), py(0.50), px(0.68), py(0.50), t_thin, color);
            }
            VectorIcon::NavDevices => {
                // Stacked chassis rack units with LED indicators.
                let top = Rect::new(
                    px(0.14).round() as i32,
                    py(0.20).round() as i32,
                    (s * 0.72).round().max(1.0) as i32,
                    (s * 0.25).round().max(1.0) as i32,
                );
                let bot = Rect::new(
                    px(0.14).round() as i32,
                    py(0.54).round() as i32,
                    (s * 0.72).round().max(1.0) as i32,
                    (s * 0.25).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(top, s * 0.06, t, color);
                self.stroke_rounded_rect(bot, s * 0.06, t, color);
                self.fill_circle(px(0.28), py(0.325), s * 0.045, accent);
                self.draw_line_aa(px(0.42), py(0.325), px(0.72), py(0.325), t_thin, color);
                self.fill_circle(px(0.28), py(0.665), s * 0.045, color);
                self.draw_line_aa(px(0.42), py(0.665), px(0.72), py(0.665), t_thin, color);
            }
            VectorIcon::NavFans => {
                // Horizontal slider/equalizer bars matching Screen 1 nav icon.
                for (y, kx, col) in [(0.26, 0.36, color), (0.50, 0.66, accent), (0.74, 0.44, color)]
                {
                    self.draw_line_aa(px(0.14), py(y), px(0.86), py(y), t_thin, color);
                    let knob = Rect::new(
                        (px(kx) - s * 0.075).round() as i32,
                        (py(y) - s * 0.075).round() as i32,
                        (s * 0.15).round().max(2.0) as i32,
                        (s * 0.15).round().max(2.0) as i32,
                    );
                    self.fill_rounded_rect(knob, s * 0.04, col, None);
                }
            }
            VectorIcon::NavSettings => {
                // Clean 8-tooth industrial gear.
                self.stroke_circle(px(0.5), py(0.5), s * 0.25, t, color);
                self.stroke_circle(px(0.5), py(0.5), s * 0.10, t_thin, accent);
                for i in 0..8 {
                    let ang = (i as f32) * 45.0;
                    self.draw_radial_tick(px(0.5), py(0.5), s * 0.35, s * 0.14, ang, t * 1.15, color);
                }
            }
            VectorIcon::CpuChip => {
                // IC package with inner die and 3 pins per side.
                let outer = Rect::new(
                    px(0.24).round() as i32,
                    py(0.24).round() as i32,
                    (s * 0.52).round().max(1.0) as i32,
                    (s * 0.52).round().max(1.0) as i32,
                );
                let inner = Rect::new(
                    px(0.37).round() as i32,
                    py(0.37).round() as i32,
                    (s * 0.26).round().max(1.0) as i32,
                    (s * 0.26).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(outer, s * 0.07, t, color);
                self.stroke_rounded_rect(inner, s * 0.03, t_thin, accent);
                for p in [0.36, 0.50, 0.64] {
                    self.draw_line_aa(px(p), py(0.11), px(p), py(0.24), t_thin, color);
                    self.draw_line_aa(px(p), py(0.76), px(p), py(0.89), t_thin, color);
                    self.draw_line_aa(px(0.11), py(p), px(0.24), py(p), t_thin, color);
                    self.draw_line_aa(px(0.76), py(p), px(0.89), py(p), t_thin, color);
                }
            }
            VectorIcon::GpuCard => {
                // Horizontal GPU shroud with bracket, dual fans, and PCIe edge pins.
                self.draw_line_aa(px(0.12), py(0.18), px(0.12), py(0.78), t, color);
                self.draw_line_aa(px(0.12), py(0.18), px(0.20), py(0.18), t, color);
                let body = Rect::new(
                    px(0.18).round() as i32,
                    py(0.28).round() as i32,
                    (s * 0.72).round().max(1.0) as i32,
                    (s * 0.38).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(body, s * 0.05, t, color);
                self.stroke_circle(px(0.39), py(0.47), s * 0.11, t_thin, accent);
                self.stroke_circle(px(0.69), py(0.47), s * 0.11, t_thin, color);
                self.draw_line_aa(px(0.28), py(0.66), px(0.28), py(0.76), t_thin, color);
                self.draw_line_aa(px(0.36), py(0.76), px(0.62), py(0.76), t_thin, color);
                self.draw_line_aa(px(0.70), py(0.66), px(0.70), py(0.76), t_thin, color);
            }
            VectorIcon::MemoryStick => {
                // Horizontal RAM DIMM module with chip blocks and contact pins.
                let body = Rect::new(
                    px(0.10).round() as i32,
                    py(0.30).round() as i32,
                    (s * 0.80).round().max(1.0) as i32,
                    (s * 0.32).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(body, s * 0.05, t, color);
                for x in [0.23, 0.41, 0.59, 0.77] {
                    let chip = Rect::new(
                        (px(x) - s * 0.055).round() as i32,
                        py(0.39).round() as i32,
                        (s * 0.11).round().max(1.0) as i32,
                        (s * 0.14).round().max(1.0) as i32,
                    );
                    self.fill_rounded_rect(chip, s * 0.02, accent, None);
                }
                for x in [0.20, 0.32, 0.44, 0.60, 0.72, 0.82] {
                    self.draw_line_aa(px(x), py(0.62), px(x), py(0.72), t_thin, color);
                }
            }
            VectorIcon::Drive => {
                // Vertical drive enclosure with bay slot and status LED.
                let body = Rect::new(
                    px(0.20).round() as i32,
                    py(0.14).round() as i32,
                    (s * 0.60).round().max(1.0) as i32,
                    (s * 0.72).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(body, s * 0.09, t, color);
                self.draw_line_aa(px(0.22), py(0.58), px(0.78), py(0.58), t_thin, color);
                self.draw_line_aa(px(0.34), py(0.71), px(0.54), py(0.71), t_thin, color);
                self.fill_circle(px(0.65), py(0.71), s * 0.04, accent);
            }
            VectorIcon::NetworkCloud => {
                // Geometric cloud outline with small center node.
                self.draw_arc_ring(px(0.49), py(0.40), s * 0.19, t, 195.0, 155.0, color);
                self.draw_arc_ring(px(0.27), py(0.54), s * 0.13, t, 90.0, 190.0, color);
                self.draw_arc_ring(px(0.72), py(0.53), s * 0.14, t, -85.0, 175.0, color);
                self.draw_line_aa(px(0.27), py(0.67), px(0.72), py(0.67), t, color);
                self.draw_line_aa(px(0.50), py(0.67), px(0.50), py(0.82), t_thin, accent);
                self.fill_circle(px(0.50), py(0.82), s * 0.05, accent);
            }
            VectorIcon::ArrowUpCircle => {
                self.stroke_circle(px(0.5), py(0.5), s * 0.38, t_thin, color);
                self.draw_line_aa(px(0.5), py(0.69), px(0.5), py(0.31), t, accent);
                self.draw_polyline_aa(
                    &[(px(0.34), py(0.46)), (px(0.5), py(0.30)), (px(0.66), py(0.46))],
                    t,
                    accent,
                );
            }
            VectorIcon::ArrowDownCircle => {
                self.stroke_circle(px(0.5), py(0.5), s * 0.38, t_thin, color);
                self.draw_line_aa(px(0.5), py(0.31), px(0.5), py(0.69), t, accent);
                self.draw_polyline_aa(
                    &[(px(0.34), py(0.54)), (px(0.5), py(0.70)), (px(0.66), py(0.54))],
                    t,
                    accent,
                );
            }
            VectorIcon::ChevronRight => {
                self.draw_polyline_aa(
                    &[(px(0.35), py(0.22)), (px(0.65), py(0.50)), (px(0.35), py(0.78))],
                    t * 1.15,
                    color,
                );
            }
            VectorIcon::ChevronDown => {
                self.draw_polyline_aa(
                    &[(px(0.22), py(0.36)), (px(0.50), py(0.64)), (px(0.78), py(0.36))],
                    t * 1.15,
                    color,
                );
            }
            VectorIcon::FanBlades => {
                self.stroke_circle(px(0.5), py(0.5), s * 0.40, t_thin, color);
                self.fill_circle(px(0.5), py(0.5), s * 0.11, accent);
                for i in 0..6 {
                    let a0 = (i as f32 * 60.0).to_radians();
                    let a1 = a0 + 0.58;
                    let x0 = px(0.5 + 0.12 * a0.cos());
                    let y0 = py(0.5 + 0.12 * a0.sin());
                    let xm = px(0.5 + 0.25 * (a0 + 0.22).cos());
                    let ym = py(0.5 + 0.25 * (a0 + 0.22).sin());
                    let x1 = px(0.5 + 0.34 * a1.cos());
                    let y1 = py(0.5 + 0.34 * a1.sin());
                    self.draw_polyline_aa(&[(x0, y0), (xm, ym), (x1, y1)], t * 1.1, color);
                }
            }
            VectorIcon::EditPencil => {
                // Crisp diagonal pencil: parallel shaft edges, eraser band, pointed nib.
                self.draw_line_aa(px(0.28), py(0.60), px(0.64), py(0.24), t_thin, color);
                self.draw_line_aa(px(0.40), py(0.72), px(0.76), py(0.36), t_thin, color);
                // Eraser cap & ferrule band
                self.draw_line_aa(px(0.64), py(0.24), px(0.76), py(0.36), t_thin, color);
                self.draw_line_aa(px(0.58), py(0.30), px(0.70), py(0.42), t_thin, accent);
                self.draw_polyline_aa(
                    &[(px(0.64), py(0.24)), (px(0.73), py(0.15)), (px(0.85), py(0.27)), (px(0.76), py(0.36))],
                    t_thin,
                    accent,
                );
                // Tapered pencil tip bottom-left
                self.draw_polyline_aa(
                    &[(px(0.28), py(0.60)), (px(0.17), py(0.83)), (px(0.40), py(0.72))],
                    t_thin,
                    color,
                );
                self.fill_circle(px(0.19), py(0.81), (s * 0.035).max(0.8), accent);
            }
            VectorIcon::SyncArrows => {
                self.draw_line_aa(px(0.18), py(0.36), px(0.80), py(0.36), t, color);
                self.draw_polyline_aa(
                    &[(px(0.66), py(0.22)), (px(0.82), py(0.36)), (px(0.66), py(0.50))],
                    t,
                    color,
                );
                self.draw_line_aa(px(0.82), py(0.64), px(0.20), py(0.64), t, accent);
                self.draw_polyline_aa(
                    &[(px(0.34), py(0.50)), (px(0.18), py(0.64)), (px(0.34), py(0.78))],
                    t,
                    accent,
                );
            }
            VectorIcon::Motherboard => {
                let pcb = Rect::new(
                    px(0.16).round() as i32,
                    py(0.14).round() as i32,
                    (s * 0.68).round().max(1.0) as i32,
                    (s * 0.72).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(pcb, s * 0.06, t, color);
                let sock = Rect::new(
                    px(0.30).round() as i32,
                    py(0.28).round() as i32,
                    (s * 0.28).round().max(1.0) as i32,
                    (s * 0.28).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(sock, s * 0.03, t_thin, accent);
                // RAM slots right side.
                self.draw_line_aa(px(0.68), py(0.26), px(0.68), py(0.56), t_thin, color);
                self.draw_line_aa(px(0.75), py(0.26), px(0.75), py(0.56), t_thin, color);
                // PCIe slots bottom.
                self.draw_line_aa(px(0.28), py(0.68), px(0.70), py(0.68), t_thin, color);
                self.draw_line_aa(px(0.28), py(0.76), px(0.56), py(0.76), t_thin, color);
            }
            VectorIcon::PresetSilent => {
                // Calm minimalist breeze / feather leaf silhouette.
                self.draw_arc_ring(px(0.45), py(0.38), s * 0.30, t, 20.0, 120.0, color);
                self.draw_line_aa(px(0.24), py(0.70), px(0.74), py(0.26), t, accent);
                self.draw_line_aa(px(0.26), py(0.48), px(0.68), py(0.48), t_thin, color);
            }
            VectorIcon::PresetStandard => {
                // Balanced rotated diamond housing an inner hub.
                self.draw_polyline_aa(
                    &[
                        (px(0.50), py(0.14)),
                        (px(0.86), py(0.50)),
                        (px(0.50), py(0.86)),
                        (px(0.14), py(0.50)),
                        (px(0.50), py(0.14)),
                    ],
                    t,
                    color,
                );
                self.stroke_circle(px(0.50), py(0.50), s * 0.14, t_thin, accent);
                self.draw_line_aa(px(0.39), py(0.61), px(0.61), py(0.39), t_thin, accent);
            }
            VectorIcon::PresetPerf => {
                // High-output tachometer arc with needle pushed right.
                self.draw_arc_ring(px(0.5), py(0.56), s * 0.34, t, 150.0, 240.0, color);
                self.draw_line_aa(px(0.5), py(0.56), px(0.73), py(0.32), t, accent);
                self.fill_circle(px(0.5), py(0.56), s * 0.065, color);
                self.draw_radial_tick(px(0.5), py(0.56), s * 0.34, s * 0.12, 270.0, t_thin, color);
                self.draw_radial_tick(px(0.5), py(0.56), s * 0.34, s * 0.12, 345.0, t_thin, accent);
            }
            VectorIcon::PresetFull => {
                // Full-speed upward-right geometric rocket silhouette.
                self.draw_polyline_aa(
                    &[
                        (px(0.28), py(0.64)),
                        (px(0.56), py(0.26)),
                        (px(0.76), py(0.20)),
                        (px(0.70), py(0.40)),
                        (px(0.36), py(0.72)),
                        (px(0.28), py(0.64)),
                    ],
                    t,
                    color,
                );
                self.fill_circle(px(0.56), py(0.42), s * 0.055, accent);
                self.draw_line_aa(px(0.20), py(0.80), px(0.32), py(0.68), t, accent);
                self.draw_line_aa(px(0.26), py(0.58), px(0.18), py(0.52), t_thin, color);
                self.draw_line_aa(px(0.42), py(0.74), px(0.48), py(0.82), t_thin, color);
            }
            VectorIcon::PresetCustom => {
                // 2x2 modular grid with accented top-right tuning node.
                let q = (s * 0.28).round().max(2.0) as i32;
                let r_q = s * 0.04;
                let tl = Rect::new(px(0.17).round() as i32, py(0.17).round() as i32, q, q);
                let tr = Rect::new(px(0.55).round() as i32, py(0.17).round() as i32, q, q);
                let bl = Rect::new(px(0.17).round() as i32, py(0.55).round() as i32, q, q);
                let br = Rect::new(px(0.55).round() as i32, py(0.55).round() as i32, q, q);
                self.stroke_rounded_rect(tl, r_q, t, color);
                self.fill_rounded_rect(tr, r_q, accent, None);
                self.stroke_rounded_rect(bl, r_q, t, color);
                self.stroke_rounded_rect(br, r_q, t, color);
            }
            VectorIcon::DeepRustMark => {
                // Original industrial geometric DeepRust emblem: stepped chevron + interlocking core bar.
                let bw = (s * 0.14).max(1.5);
                let stroke_r = (bw * 0.18).max(0.5);
                // Top-left angular bracket
                let tl_v = Rect::new(
                    px(0.20).round() as i32,
                    py(0.18).round() as i32,
                    bw.round() as i32,
                    (s * 0.42).round().max(1.0) as i32,
                );
                let tl_h = Rect::new(
                    px(0.20).round() as i32,
                    py(0.18).round() as i32,
                    (s * 0.42).round().max(1.0) as i32,
                    bw.round() as i32,
                );
                // Bottom-right stepped bracket
                let br_v = Rect::new(
                    px(0.66).round() as i32,
                    py(0.40).round() as i32,
                    bw.round() as i32,
                    (s * 0.42).round().max(1.0) as i32,
                );
                let br_h = Rect::new(
                    px(0.38).round() as i32,
                    py(0.68).round() as i32,
                    (s * 0.42).round().max(1.0) as i32,
                    bw.round() as i32,
                );
                // Accent core diamond / square
                let core = Rect::new(
                    px(0.42).round() as i32,
                    py(0.42).round() as i32,
                    (s * 0.16).round().max(2.0) as i32,
                    (s * 0.16).round().max(2.0) as i32,
                );
                self.fill_rounded_rect(tl_v, stroke_r, color, None);
                self.fill_rounded_rect(tl_h, stroke_r, color, None);
                self.fill_rounded_rect(br_v, stroke_r, color, None);
                self.fill_rounded_rect(br_h, stroke_r, color, None);
                self.fill_rounded_rect(core, stroke_r, accent, None);
            }
            VectorIcon::ChassisSilhouette => {
                // Sharp isometric-style CH270-DIGITAL tower with mesh grid & vertical digital strip.
                // Front face + angled right side face + top bevel + pedestal base.
                let base_y = 0.88;
                // Back/side vertical outline
                self.draw_polyline_aa(
                    &[
                        (px(0.24), py(0.16)),
                        (px(0.56), py(0.08)),
                        (px(0.78), py(0.13)),
                        (px(0.78), py(0.78)),
                        (px(0.56), py(base_y)),
                        (px(0.24), py(0.82)),
                        (px(0.24), py(0.16)),
                    ],
                    t,
                    color,
                );
                // Inner corner edge separating front mesh face & right glass/display face
                self.draw_line_aa(px(0.56), py(0.08), px(0.56), py(base_y), t, color);
                self.draw_line_aa(px(0.24), py(0.16), px(0.56), py(0.21), t_thin, color);
                // Lower pedestal divider (CH270 signature base)
                self.draw_line_aa(px(0.24), py(0.69), px(0.56), py(0.75), t_thin, color);
                self.draw_line_aa(px(0.56), py(0.75), px(0.78), py(0.67), t_thin, color);
                // Subtle perforated mesh lines on left front panel
                for i in 0..4 {
                    let frac = 0.28 + i as f32 * 0.09;
                    self.draw_line_aa(
                        px(0.29),
                        py(frac),
                        px(0.51),
                        py(frac + 0.035),
                        (t_thin * 0.7).max(0.9),
                        color,
                    );
                }
                // Signature vertical digital strip on lower right corner of the front bezel
                self.draw_line_aa(px(0.61), py(0.20), px(0.61), py(0.65), t * 1.15, accent);
                self.fill_circle(px(0.70), py(0.73), s * 0.025, accent);
            }
            VectorIcon::CoolerSilhouette => {
                // Tower air cooler / heatsink silhouette with dual heatpipe tops and fan ring.
                let stack = Rect::new(
                    px(0.26).round() as i32,
                    py(0.14).round() as i32,
                    (s * 0.48).round().max(1.0) as i32,
                    (s * 0.54).round().max(1.0) as i32,
                );
                self.stroke_rounded_rect(stack, s * 0.05, t, color);
                self.stroke_circle(px(0.50), py(0.41), s * 0.17, t_thin, accent);
                self.fill_circle(px(0.50), py(0.41), s * 0.05, color);
                // Fin lines
                for fy in [0.22, 0.60] {
                    self.draw_line_aa(px(0.28), py(fy), px(0.72), py(fy), (t_thin * 0.7).max(0.9), color);
                }
                // Heatpipes + coldplate base
                self.draw_line_aa(px(0.38), py(0.68), px(0.38), py(0.84), t, color);
                self.draw_line_aa(px(0.50), py(0.68), px(0.50), py(0.84), t, color);
                self.draw_line_aa(px(0.62), py(0.68), px(0.62), py(0.84), t, color);
                self.draw_line_aa(px(0.30), py(0.85), px(0.70), py(0.85), t * 1.2, color);
            }
        }
    }

    /// Crisp segmented 7-segment digit renderer for the live CH270 panel preview.
    ///
    /// Segments bitmask: `0=top, 1=tr, 2=br, 3=bot, 4=bl, 5=tl, 6=mid`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_7seg_digit(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        digit: Option<u8>,
        lit_color: u32,
        dim_color: u32,
    ) {
        const MASKS: [u8; 10] = [
            0b011_1111, // 0
            0b000_0110, // 1
            0b101_1011, // 2
            0b100_1111, // 3
            0b110_0110, // 4
            0b110_1101, // 5
            0b111_1101, // 6
            0b000_0111, // 7
            0b111_1111, // 8
            0b110_1111, // 9
        ];
        let mask = digit
            .and_then(|d| MASKS.get(d as usize).copied())
            .unwrap_or(0);
        let t = (w / 4).clamp(3, 7);
        let half = h / 2;
        let g = 2;

        let segs = [
            Rect::new(x + t, y, (w - 2 * t).max(1), t),                           // top
            Rect::new(x + w - t, y + t - g + 1, t, (half - t).max(1)),            // tr
            Rect::new(x + w - t, y + half + g, t, (half - t).max(1)),             // br
            Rect::new(x + t, y + h - t, (w - 2 * t).max(1), t),                   // bot
            Rect::new(x, y + half + g, t, (half - t).max(1)),                     // bl
            Rect::new(x, y + t - g + 1, t, (half - t).max(1)),                    // tl
            Rect::new(x + t, y + half - t / 2, (w - 2 * t).max(1), t),            // mid
        ];

        for (i, seg) in segs.iter().enumerate() {
            let col = if (mask & (1 << i)) != 0 {
                lit_color
            } else {
                dim_color
            };
            self.fill_rounded_rect(*seg, (t as f32) * 0.42, col, None);
        }
    }

    /// Render a multi-digit integer on the 7-segment display (leading zeros dimmed).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_7seg_number(
        &mut self,
        x: i32,
        y: i32,
        digits: usize,
        digit_w: i32,
        digit_h: i32,
        gap: i32,
        value: Option<u32>,
        lit_color: u32,
        dim_color: u32,
    ) {
        let max_val = 10u32.pow(digits as u32).saturating_sub(1);
        let mut buf = [None; 5];
        if let Some(val) = value {
            let mut v = val.min(max_val);
            for i in (0..digits).rev() {
                if v > 0 || i == digits - 1 {
                    buf[i] = Some((v % 10) as u8);
                    v /= 10;
                }
            }
        }
        for (i, d) in buf.iter().enumerate().take(digits) {
            self.draw_7seg_digit(
                x + (i as i32) * (digit_w + gap),
                y,
                digit_w,
                digit_h,
                *d,
                lit_color,
                dim_color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_font_fallback_measures_latin_cyrillic_cjk() {
        let mut tr = TextRenderer::load_system_font();
        assert!(tr.measure("DeepRust", 14.0) > 0.0);
        assert!(tr.measure("Настройки", 14.0) > 0.0);
        assert!(
            !tr.cjk_loaded,
            "CJK fallback font must stay lazily unloaded for Latin/Cyrillic text"
        );
        assert!(tr.measure("设置", 14.0) > 0.0);
        assert!(
            tr.cjk_loaded,
            "CJK fallback font should load lazily once a CJK glyph is requested"
        );

        #[cfg(target_os = "windows")]
        {
            assert!(
                tr.fonts.iter().any(|f| f.lookup_glyph_index('Н') != 0),
                "expected Cyrillic glyph in fallback chain"
            );
            assert!(
                tr.fonts.iter().any(|f| f.lookup_glyph_index('设') != 0),
                "expected CJK glyph in fallback chain"
            );
        }

        let mut buf = vec![0x110e0cu32; 200 * 60];
        let mut canvas = Canvas::new(&mut buf, 200, 60);
        tr.draw(&mut canvas, 4.0, 4.0, "DeepRust Настройки 设置", 14.0, 0xf2eeea);
        assert!(canvas.pixels.iter().any(|&px| px != 0x110e0c));
    }

    #[test]
    fn arc_ring_and_radial_tick_render_cleanly() {
        let bg = 0x110e0cu32;
        let accent = 0xd95826u32;
        let red = 0xd9483bu32;
        let mut buf = vec![bg; 160 * 160];
        let mut canvas = Canvas::new(&mut buf, 160, 160);

        // Screen 1 gauge geometry: 240° sweep from 150° to 390° (top-centered).
        canvas.draw_arc_ring(80.0, 80.0, 56.0, 6.0, 150.0, 240.0, accent);
        // Top midpoint (270° -> (80, 24)) must be painted.
        assert_ne!(canvas.pixels[24 * 160 + 80], bg);
        // Bottom gap midpoint (90° -> (80, 136)) must remain background.
        assert_eq!(canvas.pixels[136 * 160 + 80], bg);
        // Center must remain untouched.
        assert_eq!(canvas.pixels[80 * 160 + 80], bg);

        // Negative sweep & zero sweep & full ring should not panic or OOB.
        canvas.draw_arc_ring(80.0, 80.0, 44.0, 4.0, 30.0, -90.0, accent);
        canvas.draw_arc_ring(80.0, 80.0, 44.0, 4.0, 0.0, 0.0, red);
        canvas.draw_arc_ring(-5.0, 165.0, 20.0, 3.0, 0.0, 360.0, red);

        // Radial tick on the outer ring near 350°.
        let before = canvas.pixels.to_vec();
        canvas.draw_radial_tick(80.0, 80.0, 56.0, 12.0, 350.0, 2.0, red);
        assert_ne!(canvas.pixels, before.as_slice());
    }

    #[test]
    fn hatched_bar_renders_stripes_track_and_border() {
        let bg = 0x110e0cu32;
        let fill = 0xd95826u32;
        let hatch = 0xb5441au32;
        let track = 0x221d1au32;
        let border = 0x2f2926u32;
        let mut buf = vec![bg; 240 * 48];
        let mut canvas = Canvas::new(&mut buf, 240, 48);

        let bar = Rect::new(10, 10, 200, 24);
        canvas.draw_hatched_bar(bar, 4.0, 0.5, fill, hatch, track, Some(border));

        // Left half should contain hatched fill pixels with more than one color.
        let mut fill_colors = HashSet::new();
        for py in 14..30 {
            for px in 16..100 {
                fill_colors.insert(canvas.pixels[py * 240 + px]);
            }
        }
        assert!(fill_colors.len() >= 2, "expected diagonal hatch variation");

        // Right half interior should be solid track.
        assert_eq!(canvas.pixels[22 * 240 + 180], track);

        // Edge cases: 0% and 100%, no border, partially off-screen.
        canvas.draw_hatched_bar(Rect::new(10, 36, 200, 8), 2.0, 0.0, fill, hatch, track, None);
        canvas.draw_hatched_bar(
            Rect::new(-10, -4, 60, 16),
            3.0,
            1.0,
            fill,
            hatch,
            track,
            Some(border),
        );
    }

    #[test]
    fn lines_polyline_dashed_stroke_rect_and_alpha_scrim() {
        let bg = 0x191513u32;
        let accent = 0xd95826u32;
        let dim = 0x0c0a09u32;
        let mut buf = vec![bg; 160 * 120];
        let mut canvas = Canvas::new(&mut buf, 160, 120);

        canvas.draw_line_aa(10.0, 10.0, 140.0, 90.0, 2.0, accent);
        // Zero-length line should still draw a dot without panicking.
        canvas.draw_line_aa(20.0, 20.0, 20.0, 20.0, 4.0, accent);
        canvas.draw_polyline_aa(&[(10.0, 100.0), (50.0, 60.0), (120.0, 40.0)], 2.0, accent);
        canvas.draw_dashed_line_aa(10.0, 50.0, 150.0, 50.0, 1.5, 6.0, 4.0, 0xa39891);
        canvas.stroke_circle(80.0, 60.0, 20.0, 2.0, accent);

        let box_rect = Rect::new(20, 12, 100, 80);
        let mut buf2 = vec![bg; 160 * 120];
        let mut c2 = Canvas::new(&mut buf2, 160, 120);
        c2.stroke_rounded_rect(box_rect, 6.0, 2.0, accent);
        // Interior center untouched, top border painted.
        assert_eq!(c2.pixels[52 * 160 + 70], bg);
        assert_ne!(c2.pixels[12 * 160 + 70], bg);

        let before = c2.pixels[52 * 160 + 70];
        c2.fill_rect_alpha(Rect::new(0, 0, 160, 120), dim, 128);
        assert_ne!(c2.pixels[52 * 160 + 70], before);
        assert_ne!(c2.pixels[52 * 160 + 70], dim);
    }

    #[test]
    fn all_vector_icons_render_without_panic_or_blank_output() {
        let icons = [
            VectorIcon::NavDashboard,
            VectorIcon::NavSpecs,
            VectorIcon::NavDevices,
            VectorIcon::NavFans,
            VectorIcon::NavSettings,
            VectorIcon::CpuChip,
            VectorIcon::GpuCard,
            VectorIcon::MemoryStick,
            VectorIcon::Drive,
            VectorIcon::NetworkCloud,
            VectorIcon::ArrowUpCircle,
            VectorIcon::ArrowDownCircle,
            VectorIcon::ChevronRight,
            VectorIcon::ChevronDown,
            VectorIcon::FanBlades,
            VectorIcon::EditPencil,
            VectorIcon::SyncArrows,
            VectorIcon::Motherboard,
            VectorIcon::PresetSilent,
            VectorIcon::PresetStandard,
            VectorIcon::PresetPerf,
            VectorIcon::PresetFull,
            VectorIcon::PresetCustom,
            VectorIcon::DeepRustMark,
            VectorIcon::ChassisSilhouette,
            VectorIcon::CoolerSilhouette,
        ];

        let bg = 0x110e0cu32;
        let fg = 0xf2eeeau32;
        let accent = 0xd95826u32;

        for icon in icons {
            let mut buf = vec![bg; 64 * 64];
            let mut canvas = Canvas::new(&mut buf, 64, 64);
            canvas.draw_icon(icon, Rect::new(8, 8, 48, 48), fg, accent);
            assert!(
                canvas.pixels.iter().any(|&px| px != bg),
                "icon {icon:?} produced blank canvas"
            );

            // Also verify tiny & partially off-screen rects never panic.
            canvas.draw_icon(icon, Rect::new(-4, -4, 16, 16), fg, accent);
            canvas.draw_icon(icon, Rect::new(56, 56, 16, 16), fg, accent);
        }
    }
}
