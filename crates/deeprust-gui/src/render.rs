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

struct CachedGlyph {
    w: usize,
    h: usize,
    xmin: i32,
    ymin: i32,
    advance: f32,
    bitmap: Vec<u8>,
}

/// System-font text renderer with ordered fallback chain (Latin -> Cyrillic -> CJK)
/// and per-`(char, size)` glyph caching.
pub struct TextRenderer {
    fonts: Vec<Font>,
    cache: HashMap<(char, u16), CachedGlyph>,
}

impl TextRenderer {
    pub fn load_system_font() -> Self {
        let tiers: &[&[&str]] = if cfg!(target_os = "windows") {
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
                // Tier 3: System CJK (Simplified Chinese)
                &[
                    r"C:\Windows\Fonts\msyh.ttc",
                    r"C:\Windows\Fonts\msyh.ttf",
                    r"C:\Windows\Fonts\simsun.ttc",
                    r"C:\Windows\Fonts\simhei.ttf",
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
                // Tier 3: System CJK (Simplified Chinese)
                &[
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
                ],
            ]
        };

        let settings = FontSettings {
            collection_index: 0,
            ..FontSettings::default()
        };
        let mut fonts = Vec::with_capacity(3);
        let mut seen = HashSet::new();
        for tier in tiers {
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
            cache: HashMap::with_capacity(192),
        }
    }

    fn glyph_font(&self, ch: char) -> Option<&Font> {
        self.fonts
            .iter()
            .find(|f| f.lookup_glyph_index(ch) != 0)
            .or_else(|| self.fonts.first())
    }

    fn cached_glyph(&mut self, ch: char, key_sz: u16) -> Option<&CachedGlyph> {
        let key = (ch, key_sz);
        if !self.cache.contains_key(&key) {
            let font = self.glyph_font(ch)?;
            let (metrics, bitmap) = font.rasterize(ch, key_sz as f32);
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
        assert!(tr.measure("设置", 14.0) > 0.0);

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
}
