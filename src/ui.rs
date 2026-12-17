//! Typography, soft light, and small drawing helpers used by the views.

use crate::color::Rgb;
use eframe::egui::{
    self, Align2, Color32, ColorImage, Context, FontData, FontDefinitions, FontFamily, FontId,
    Painter, Pos2, Rect, Stroke, TextureHandle, TextureOptions,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const PAGE: Color32 = Color32::from_rgb(245, 245, 242);
pub const INK: Color32 = Color32::from_rgb(28, 28, 30);
pub const WARM: (f32, f32, f32) = (1.0, 0.977, 0.925);

static CUSTOM_MONO: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    SemiBold,
    Mono,
    MonoBold,
}

impl Weight {
    pub fn family(self) -> FontFamily {
        match self {
            Self::Regular => FontFamily::Name("inter-regular".into()),
            Self::Medium => FontFamily::Name("inter-medium".into()),
            Self::SemiBold => FontFamily::Name("inter-semibold".into()),
            Self::Mono => {
                if CUSTOM_MONO.load(Ordering::Relaxed) {
                    FontFamily::Name("code-regular".into())
                } else {
                    FontFamily::Monospace
                }
            }
            Self::MonoBold => {
                if CUSTOM_MONO.load(Ordering::Relaxed) {
                    FontFamily::Name("code-semibold".into())
                } else {
                    FontFamily::Monospace
                }
            }
        }
    }
}

pub fn fid(size: f32, weight: Weight) -> FontId {
    FontId::new(size, weight.family())
}

/// Bundle Inter in four static weights; use Windows' Consolas for monospaced
/// labels when it is installed (it is on every normal Windows install).
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        (
            "inter-regular",
            &include_bytes!("../assets/fonts/Inter-Regular.otf")[..],
        ),
        (
            "inter-medium",
            &include_bytes!("../assets/fonts/Inter-Medium.otf")[..],
        ),
        (
            "inter-semibold",
            &include_bytes!("../assets/fonts/Inter-SemiBold.otf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_string(), Arc::new(FontData::from_static(bytes)));
    }

    let proportional_fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mono_fallback = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let with_fallback = |primary: &str, fallback: &[String]| -> Vec<String> {
        let mut v = vec![primary.to_string()];
        v.extend(
            fallback
                .iter()
                .filter(|k| k.as_str() != "Ubuntu-Light" && k.as_str() != "Hack")
                .cloned(),
        );
        v
    };

    fonts.families.insert(
        FontFamily::Proportional,
        with_fallback("inter-regular", &proportional_fallback),
    );
    for (family, key) in [
        ("inter-regular", "inter-regular"),
        ("inter-medium", "inter-medium"),
        ("inter-semibold", "inter-semibold"),
    ] {
        fonts.families.insert(
            FontFamily::Name(family.into()),
            with_fallback(key, &proportional_fallback),
        );
    }

    // Consolas gives small tabular labels a clean, familiar Windows voice.
    let windir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let regular = std::fs::read(windir.join("Fonts").join("consola.ttf"));
    let bold = std::fs::read(windir.join("Fonts").join("consolab.ttf"));
    if let (Ok(reg), Ok(bold)) = (regular, bold) {
        fonts
            .font_data
            .insert("code-regular".into(), Arc::new(FontData::from_owned(reg)));
        fonts
            .font_data
            .insert("code-semibold".into(), Arc::new(FontData::from_owned(bold)));
        fonts.families.insert(
            FontFamily::Name("code-regular".into()),
            with_fallback("code-regular", &mono_fallback),
        );
        fonts.families.insert(
            FontFamily::Name("code-semibold".into()),
            with_fallback("code-semibold", &mono_fallback),
        );
        CUSTOM_MONO.store(true, Ordering::Relaxed);
    }

    ctx.set_fonts(fonts);
}

pub fn rgba(c: Color32, alpha: f32) -> Color32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

pub fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

pub fn text_width(painter: &Painter, text: &str, size: f32, weight: Weight) -> f32 {
    painter
        .layout_no_wrap(text.to_owned(), fid(size, weight), Color32::WHITE)
        .size()
        .x
}

pub fn draw_text(
    painter: &Painter,
    pos: Pos2,
    anchor: Align2,
    text: &str,
    size: f32,
    weight: Weight,
    color: Color32,
) -> Rect {
    painter.text(pos, anchor, text, fid(size, weight), color)
}

/// Centered wrapped paragraph. `center` is the middle of the laid-out block.
pub fn paragraph(
    painter: &Painter,
    center: Pos2,
    text: &str,
    size: f32,
    weight: Weight,
    color: Color32,
    max_width: f32,
) -> Rect {
    let mut job = egui::text::LayoutJob::default();
    job.halign = egui::Align::Center;
    job.wrap.max_width = max_width;
    job.append(
        text,
        0.0,
        egui::text::TextFormat {
            font_id: fid(size, weight),
            color,
            ..Default::default()
        },
    );
    let galley = painter.layout_job(job);
    let rect = Rect::from_center_size(center, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// Layered rounded rectangles make a soft, cheap drop shadow under cards and
/// opaque panels. `strength` is the opacity of the nearest layer.
pub fn drop_shadow(painter: &Painter, rect: Rect, radius: f32, strength: f32, offset_y: f32) {
    for i in (1..=10).rev() {
        let t = i as f32 / 10.0;
        let grow = 1.0 + t * 18.0;
        let alpha = strength * (1.0 - t).powf(1.45) * 0.11;
        painter.rect_filled(
            rect.translate(egui::vec2(0.0, offset_y)).expand(grow),
            radius + grow,
            Color32::from_rgba_unmultiplied(25, 22, 18, (alpha * 255.0).round() as u8),
        );
    }
}

/// A single warm glow layer. The texture is a Gaussian-like light profile with
/// a wide tail; drawing it with nearest size + linear filtering is much cheaper
/// than rasterizing dozens of translucent ellipses every frame.
pub fn glow_image() -> ColorImage {
    // A wide texture matches the 2.6:1 horizontal stretch of the light. Enough
    // texels keep the very low-alpha tail smooth when stretched to 4K.
    const NX: usize = 512;
    const NY: usize = 192;
    const EXTENT: f32 = 3.0;
    // egui multiplies tint and texture in gamma space, so both sides must be
    // premultiplied the same way there: white * alpha, with alpha stored too.
    // (A straight-alpha texture is gamma-decoded by the GPU and comes out far
    // too bright at partial alpha, leaving a white slab instead of a glow.)
    let mut pixels = vec![0u8; NX * NY * 4];
    for y in 0..NY {
        for x in 0..NX {
            let rx = ((x as f32 + 0.5) / NX as f32 * 2.0 - 1.0) * EXTENT;
            let ry = ((y as f32 + 0.5) / NY as f32 * 2.0 - 1.0) * EXTENT;
            let r2 = rx * rx + ry * ry;
            let r = r2.sqrt();
            let profile = (-r2).exp() + 0.16 * (-(r / 1.8).powi(2)).exp();
            // Fade the tail to exactly zero before the texture edge so no
            // rectangular seam can ever appear.
            let edge = ((EXTENT - r) / (EXTENT * 0.38)).clamp(0.0, 1.0);
            let window = edge * edge * (3.0 - 2.0 * edge);
            // Sub-level noise breaks 8-bit alpha banding, which is especially
            // visible in the long, faint tail of a large glow.
            let hash = ((x * 37 + y * 17 + (x * y) % 11) % 13) as f32 / 13.0 - 0.5;
            let value = profile * window * 1.05 * 255.0 + hash;
            let a = (value.round() as i32).clamp(0, 255) as u8;
            let i = (y * NX + x) * 4;
            pixels[i] = a;
            pixels[i + 1] = a;
            pixels[i + 2] = a;
            pixels[i + 3] = a;
        }
    }
    ColorImage::from_rgba_premultiplied([NX, NY], &pixels)
}

pub fn make_glow_texture(ctx: &Context) -> TextureHandle {
    ctx.load_texture("swatchlight-glow", glow_image(), TextureOptions::LINEAR)
}

/// Draw the glow centered at `center`; `halo_r` is the vertical 1-sigma scale
/// in points. The horizontal scale is wider so the light feels like it comes
/// over the top edge of the display, not from a flashlight.
pub fn paint_glow(
    painter: &Painter,
    texture: &TextureHandle,
    center: Pos2,
    halo_r: f32,
    intensity: f32,
    warm: (f32, f32, f32),
) {
    let extent = 3.0f32;
    let width = 2.0 * extent * 2.6 * halo_r;
    let height = 2.0 * extent * halo_r;
    let rect = Rect::from_center_size(center, egui::vec2(width, height));
    let k = intensity.clamp(0.0, 1.0);
    let tint = Color32::from_rgba_premultiplied(
        (warm.0.clamp(0.0, 1.0) * k * 255.0).round() as u8,
        (warm.1.clamp(0.0, 1.0) * k * 255.0).round() as u8,
        (warm.2.clamp(0.0, 1.0) * k * 255.0).round() as u8,
        (k * 255.0).round() as u8,
    );
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        tint,
    );
}

/// Ring + soft colored halo while the new color blooms out from the top.
pub fn paint_pour(painter: &Painter, rect: Rect, color: Color32, progress: f32) {
    let q = progress.clamp(0.0, 1.0);
    let ease = q * q * (3.0 - 2.0 * q);
    let center = egui::pos2(rect.center().x, rect.top() - rect.height() * 0.03);
    let radius = rect.width().hypot(rect.height()) * 1.13 * (0.02 + 0.98 * ease);

    // A faint shadow just outside the ever-changing edge gives the rim
    // definition against the white page.
    let fade = (1.0 - q).max(0.0);
    let shadow_alpha = (fade.sqrt() * 34.0).round() as u8;
    if shadow_alpha > 0 {
        painter.circle_stroke(
            center,
            radius + 5.0,
            Stroke::new(26.0_f32, Color32::from_black_alpha(shadow_alpha / 3)),
        );
    }
    painter.circle_filled(center, radius, color);
    if fade > 0.001 {
        for (extra, weight, alpha) in [
            (22.0, 32.0, 0.13),
            (13.0, 20.0_f32, 0.30),
            (6.0, 12.0, 0.62),
            (1.0, 5.0, 0.92),
        ] {
            painter.circle_stroke(
                center,
                radius + extra * 0.25,
                Stroke::new(
                    weight,
                    Color32::from_rgba_unmultiplied(
                        255,
                        251,
                        241,
                        (fade * alpha * 255.0).round() as u8,
                    ),
                ),
            );
        }
    }
}

/// Build a crisp, circular magnifier of 15×15 pixels around (px, py).
/// Returns an RGBA image, transparent outside the round lens. The selected
/// pixel is outlined; each screen pixel remains a clear square.
pub fn make_loupe(pixels: &[u8], width: usize, height: usize, px: usize, py: usize) -> ColorImage {
    const N: i32 = 15;
    const CELL: usize = 14;
    const MARGIN: usize = 5;
    const SIZE: usize = N as usize * CELL + MARGIN * 2; // 220
    let center_px = SIZE as f32 / 2.0;
    let radius = (N as f32 * CELL as f32) / 2.0;
    let mut out = vec![0u8; SIZE * SIZE * 4];
    let blend = |dst: [u8; 3], src: [u8; 3], a: f32| -> [u8; 3] {
        [
            (dst[0] as f32 + (src[0] as f32 - dst[0] as f32) * a)
                .round()
                .clamp(0.0, 255.0) as u8,
            (dst[1] as f32 + (src[1] as f32 - dst[1] as f32) * a)
                .round()
                .clamp(0.0, 255.0) as u8,
            (dst[2] as f32 + (src[2] as f32 - dst[2] as f32) * a)
                .round()
                .clamp(0.0, 255.0) as u8,
        ]
    };

    for oy in 0..SIZE {
        for ox in 0..SIZE {
            let dx = ox as f32 + 0.5 - center_px;
            let dy = oy as f32 + 0.5 - center_px;
            let dist = dx.hypot(dy);
            let mask = (radius - dist + 0.5).clamp(0.0, 1.0);
            if mask <= 0.0 {
                continue;
            }
            let cx = (dx / CELL as f32).floor() as i32;
            let cy = (dy / CELL as f32).floor() as i32;
            if cx.abs() > N / 2 || cy.abs() > N / 2 {
                continue;
            }
            let sx = (px as i32 + cx).clamp(0, width as i32 - 1) as usize;
            let sy = (py as i32 + cy).clamp(0, height as i32 - 1) as usize;
            let si = (sy * width + sx) * 4;
            let mut c = [pixels[si], pixels[si + 1], pixels[si + 2]];

            let fx = dx - cx as f32 * CELL as f32;
            let fy = dy - cy as f32 * CELL as f32;
            let lum = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
            let grid_on_light = lum > 150.0;
            let grid = if grid_on_light {
                [0, 0, 0]
            } else {
                [255, 255, 255]
            };
            let line_alpha = if grid_on_light { 0.20 } else { 0.24 };
            let is_center = cx == 0 && cy == 0;
            let center_border = is_center
                && (fx < 2.0 || fx > CELL as f32 - 2.0 || fy < 2.0 || fy > CELL as f32 - 2.0);

            // Draw grid lines at pixel boundaries, but not over the selection ring.
            let near_x_edge = fx < 0.85 || fx > CELL as f32 - 0.85;
            let near_y_edge = fy < 0.85 || fy > CELL as f32 - 0.85;
            if !center_border && (near_x_edge || near_y_edge) {
                c = blend(c, grid, line_alpha);
            }
            if center_border {
                let ring = if lum > 140.0 {
                    [22, 22, 24]
                } else {
                    [255, 255, 255]
                };
                c = blend(c, ring, 0.96);
            }

            let oi = (oy * SIZE + ox) * 4;
            // Premultiplied for the same reason as the glow texture.
            out[oi] = (c[0] as f32 * mask).round() as u8;
            out[oi + 1] = (c[1] as f32 * mask).round() as u8;
            out[oi + 2] = (c[2] as f32 * mask).round() as u8;
            out[oi + 3] = (mask * 255.0).round() as u8;
        }
    }
    ColorImage::from_rgba_premultiplied([SIZE, SIZE], &out)
}

pub fn sample_pixel(pixels: &[u8], width: usize, height: usize, x: usize, y: usize) -> Rgb {
    if width == 0 || height == 0 || x >= width || y >= height || pixels.len() < width * height * 4 {
        return Rgb::BLACK;
    }
    let i = (y * width + x) * 4;
    Rgb::from_u8(pixels[i], pixels[i + 1], pixels[i + 2])
}

pub fn format_local_time(unix: u64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(unix as i64, 0)
        .single()
        .map(|d| d.format("%b %-d, %H:%M").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_endpoints_is_exact() {
        let a = Color32::from_rgb(10, 20, 30);
        let b = Color32::from_rgb(200, 100, 50);
        assert_eq!(mix_color(a, b, 0.0), a);
        assert_eq!(mix_color(a, b, 1.0), b);
        let m = mix_color(a, b, 0.5);
        assert_eq!((m.r(), m.g(), m.b()), (105, 60, 40));
    }

    #[test]
    fn loupe_is_round_and_keeps_the_centre_pixel() {
        let (w, h) = (31usize, 31usize);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&[(x * 7) as u8, (y * 5) as u8, 80, 255]);
            }
        }
        let img = make_loupe(&px, w, h, 15, 15);
        assert_eq!(img.size, [220, 220]);
        // Corners are outside the circle.
        assert_eq!(img.pixels[0].a(), 0);
        assert_eq!(img.pixels[219].a(), 0);
        // The center pixel sits in the middle of the selection square.
        let center = img.pixels[110 * 220 + 110];
        assert!(center.a() > 250);
        // A pixel ten cells out comes from ten pixels to the right.
        let cell = 5 * 14 + 7;
        let edge = img.pixels[(110 + 7) * 220 + (110 + cell)];
        assert_eq!(
            (edge.r(), edge.g(), edge.b()),
            (((15 + 5) * 7) as u8, (15 * 5) as u8, 80)
        );
    }

    #[test]
    fn glow_profile_has_a_transparent_edge() {
        let img = glow_image();
        let [nx, ny] = img.size;
        assert!(img.pixels[0].a() < 12, "corner alpha {}", img.pixels[0].a());
        let center = img.pixels[(ny / 2) * nx + nx / 2];
        assert!(center.a() > 110, "centre alpha {}", center.a());
        assert!(img.pixels[0].r() <= img.pixels[0].a());
        // The middle of every edge is exactly transparent too.
        for p in [
            img.pixels[nx / 2],
            img.pixels[(ny - 1) * nx + nx / 2],
            img.pixels[(ny / 2) * nx],
            img.pixels[(ny / 2) * nx + nx - 1],
        ] {
            assert_eq!(p.a(), 0);
        }
    }

    #[test]
    fn sampling_clamps_invalid_coordinates() {
        let px = [10, 20, 30, 255, 40, 50, 60, 255];
        assert_eq!(sample_pixel(&px, 2, 1, 1, 0), Rgb::from_u8(40, 50, 60));
        assert_eq!(sample_pixel(&px, 2, 1, 2, 0), Rgb::BLACK);
    }
}
