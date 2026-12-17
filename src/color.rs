//! Color conversion and formatting.
//!
//! Camera samples are converted to linear sRGB before the black frame is
//! subtracted. Light-sensor samples use CIE XYZ. Both end up as a display-ready
//! sRGB color, which is what the rest of the app works with.

use eframe::egui::Color32;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

impl Rgb {
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    };
    pub const BLACK: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
    };

    pub const fn new(r: f64, g: f64, b: f64) -> Self {
        Self { r, g, b }
    }

    pub fn from_u8(r: u8, g: u8, b: u8) -> Self {
        Self::new(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)
    }

    pub fn from_array(a: [u8; 3]) -> Self {
        Self::from_u8(a[0], a[1], a[2])
    }

    pub fn to_array(self) -> [u8; 3] {
        [
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        ]
    }

    pub fn to_color32(self) -> Color32 {
        let [r, g, b] = self.to_array();
        Color32::from_rgb(r, g, b)
    }

    pub fn hex(self) -> String {
        let [r, g, b] = self.to_array();
        format!("#{r:02X}{g:02X}{b:02X}")
    }

    pub fn rgb_css(self) -> String {
        let [r, g, b] = self.to_array();
        format!("rgb({r}, {g}, {b})")
    }

    /// OKLCH, in the compact CSS form the original nocamera uses.
    pub fn oklch(self) -> String {
        let (l, a, b) = oklab(self);
        let c = (a * a + b * b).sqrt();
        let h = b.atan2(a).to_degrees().rem_euclid(360.0);
        format!("oklch({:.1}% {:.3} {:.1})", l * 100.0, c, h)
    }

    pub fn format(self, format: ColorFormat) -> String {
        match format {
            ColorFormat::Hex => self.hex(),
            ColorFormat::Rgb => self.rgb_css(),
            ColorFormat::Oklch => self.oklch(),
        }
    }

    pub fn rel_luma(self) -> f64 {
        0.2126 * srgb_to_linear(self.r)
            + 0.7152 * srgb_to_linear(self.g)
            + 0.0722 * srgb_to_linear(self.b)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorFormat {
    #[default]
    Hex,
    Rgb,
    Oklch,
}

impl ColorFormat {
    pub fn next(self) -> Self {
        match self {
            Self::Hex => Self::Rgb,
            Self::Rgb => Self::Oklch,
            Self::Oklch => Self::Hex,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Hex => "Hex",
            Self::Rgb => "RGB",
            Self::Oklch => "OKLCH",
        }
    }
}

pub fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(v: f64) -> f64 {
    let c = v.clamp(0.0, 1.0);
    if c == 0.0 {
        0.0
    } else if c == 1.0 {
        1.0
    } else if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// OKLab (Björn Ottosson's reference matrices), enough for OKLCH output and
/// for picking a readable ink color over an arbitrary swatch.
pub fn oklab(rgb: Rgb) -> (f64, f64, f64) {
    let (r, g, b) = (
        srgb_to_linear(rgb.r),
        srgb_to_linear(rgb.g),
        srgb_to_linear(rgb.b),
    );
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    (
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    )
}

pub fn from_oklab(l: f64, a: f64, b: f64) -> Rgb {
    let ll = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let mm = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let ss = (l - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
    Rgb::new(
        linear_to_srgb(4.076_741_662_1 * ll - 3.307_711_591_3 * mm + 0.230_969_929_2 * ss),
        linear_to_srgb(-1.268_438_004_6 * ll + 2.609_757_401_1 * mm - 0.341_319_396_5 * ss),
        linear_to_srgb(-0.004_196_086_3 * ll - 0.703_418_614_7 * mm + 1.707_614_701_0 * ss),
    )
}

pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (a.rel_luma(), b.rel_luma());
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Text that belongs with a swatch: its own hue, taken very dark or nearly
/// white, whichever has more contrast. This keeps every result legible.
pub fn ink_for(bg: Rgb) -> Rgb {
    let (l, a, b) = oklab(bg);
    let chroma = (a * a + b * b).sqrt();
    let hue = b.atan2(a);

    let dark_l = (l - 0.5).clamp(0.2, 0.3);
    let dark_c = (chroma * 0.75).min(0.09);
    let dark = from_oklab(dark_l, dark_c * hue.cos(), dark_c * hue.sin());

    let light_c = (chroma * 0.3).min(0.03);
    let light = from_oklab(0.975, light_c * hue.cos(), light_c * hue.sin());

    if contrast(bg, dark) >= contrast(bg, light) {
        dark
    } else {
        light
    }
}

/// XYZ -> the original nocamera's calibrated sRGB path. `bounce` is the
/// reflected light with the room's contribution removed; `reference` is white
/// paper measured the same way.
pub fn xyz_bounce_to_rgb(bounce: [f64; 3], reference: [f64; 3]) -> Rgb {
    let safe = |v: f64| {
        if v.is_finite() && v.abs() > 1e-9 {
            v
        } else {
            1e-9
        }
    };
    let mut x = bounce[0] / safe(reference[0]) * 0.9505;
    let mut y = bounce[1] / safe(reference[1]);
    let mut z = bounce[2] / safe(reference[2]) * 1.089;
    let top = (x / 0.9505).max(y).max(z / 1.089);
    if top > 1.0 && top.is_finite() {
        x /= top;
        y /= top;
        z /= top;
    }
    Rgb::new(
        linear_to_srgb(3.2406 * x - 1.5372 * y - 0.4986 * z),
        linear_to_srgb(-0.9689 * x + 1.8758 * y + 0.0415 * z),
        linear_to_srgb(0.0557 * x - 0.2040 * y + 1.0570 * z),
    )
}

/// Camera bounce -> sRGB. Inputs are linear-light readings. Dividing by a
/// white-paper reference makes white paper white; brighter readings are scaled
/// down together so hue is preserved instead of clipping channel by channel.
pub fn camera_bounce_to_rgb(bounce_linear: [f64; 3], reference_linear: [f64; 3]) -> Rgb {
    let safe = |v: f64| {
        if v.is_finite() && v.abs() > 1e-9 {
            v
        } else {
            1e-9
        }
    };
    let mut q = [
        (bounce_linear[0] / safe(reference_linear[0])).max(0.0),
        (bounce_linear[1] / safe(reference_linear[1])).max(0.0),
        (bounce_linear[2] / safe(reference_linear[2])).max(0.0),
    ];
    let top = q[0].max(q[1]).max(q[2]);
    if top > 1.0 && top.is_finite() {
        for v in &mut q {
            *v /= top;
        }
    }
    Rgb::new(
        linear_to_srgb(q[0]),
        linear_to_srgb(q[1]),
        linear_to_srgb(q[2]),
    )
}

/// Windows reports a color-capable ambient light sensor as illuminance (lux)
/// plus CIE xy chromaticity. Turn that into XYZ so the black frame can be
/// subtracted from the white frames channel by channel. Y is proportional to
/// the measured lux, which is all the relative calculation needs.
pub fn xyz_from_lux_chromaticity(lux: f64, x: f64, y: f64) -> Option<[f64; 3]> {
    if !lux.is_finite()
        || !x.is_finite()
        || !y.is_finite()
        || lux < 0.0
        || y < 1e-4
        || x < 1e-4
        || x + y > 1.05
    {
        return None;
    }
    let z = ((1.0 - x - y).max(0.0) / y) * lux;
    Some([(x / y) * lux, lux, z])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn hex_and_rgb_formatting_matches_rounding() {
        let c = Rgb::from_u8(209, 38, 57);
        assert_eq!(c.hex(), "#D12639");
        assert_eq!(c.rgb_css(), "rgb(209, 38, 57)");
        assert_eq!(c.to_array(), [209, 38, 57]);
        assert_eq!(Rgb::new(1.0, 1.0, 1.0).hex(), "#FFFFFF");
        assert_eq!(Rgb::new(0.0, 0.0, 0.0).hex(), "#000000");
    }

    #[test]
    fn srgb_transfer_round_trips() {
        for i in 0..=255 {
            let v = i as f64 / 255.0;
            assert!(close(linear_to_srgb(srgb_to_linear(v)), v, 1e-9));
        }
        assert_eq!(linear_to_srgb(-1.0), 0.0);
        assert_eq!(linear_to_srgb(4.0), 1.0);
    }

    #[test]
    fn oklch_has_expected_shape() {
        let s = Rgb::from_u8(209, 38, 57).oklch();
        assert!(s.starts_with("oklch("), "{s}");
        assert!(s.ends_with(')'), "{s}");
        let white = Rgb::WHITE.oklch();
        assert!(white.starts_with("oklch(100.0%"), "{white}");
    }

    #[test]
    fn ink_is_readable_on_extremes_and_midtones() {
        for c in [
            Rgb::WHITE,
            Rgb::BLACK,
            Rgb::from_u8(255, 220, 0),
            Rgb::from_u8(0, 50, 255),
            Rgb::from_u8(209, 38, 57),
            Rgb::from_u8(0, 128, 0),
            Rgb::from_u8(128, 128, 128),
        ] {
            let ink = ink_for(c);
            assert!(
                contrast(c, ink) >= 4.0,
                "{c:?} -> {ink:?}: {}",
                contrast(c, ink)
            );
        }
    }

    #[test]
    fn calibrated_white_paper_is_white() {
        let reference = [512.0, 540.0, 600.0];
        let c = xyz_bounce_to_rgb(reference, reference);
        assert_eq!(c.to_array(), [255, 255, 255]);
        let c = camera_bounce_to_rgb([0.42, 0.42, 0.42], [0.42, 0.42, 0.42]);
        assert_eq!(c.to_array(), [255, 255, 255]);
    }

    #[test]
    fn brighter_than_reference_keeps_hue() {
        let c = camera_bounce_to_rgb([0.8, 0.4, 0.2], [0.4, 0.4, 0.4]);
        assert_eq!(c.to_array(), [255, 188, 137]);
        // Pure red at twice white's brightness must stay red, not clip to white.
        let red = camera_bounce_to_rgb([0.8, 0.0, 0.0], [0.4, 0.4, 0.4]);
        assert_eq!(red.to_array(), [255, 0, 0]);
    }

    #[test]
    fn dark_bounce_does_not_overflow_or_nan() {
        let c = camera_bounce_to_rgb([-1.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
        assert_eq!(c.to_array(), [0, 0, 0]);
        let c = xyz_bounce_to_rgb([-2.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
        assert!(c.r.is_finite() && c.g.is_finite() && c.b.is_finite());
    }

    #[test]
    fn lux_and_chromaticity_make_xyz() {
        let xyz = xyz_from_lux_chromaticity(100.0, 0.3127, 0.3290).unwrap();
        assert!(close(xyz[1], 100.0, 1e-9));
        assert!(close(xyz[0] / xyz[1], 0.3127 / 0.3290, 1e-9));
        assert!(close(
            xyz[2] / xyz[1],
            (1.0 - 0.3127 - 0.3290) / 0.3290,
            1e-9
        ));
        assert!(xyz_from_lux_chromaticity(10.0, 0.0, 0.0).is_none());
        assert!(xyz_from_lux_chromaticity(f64::NAN, 0.3, 0.3).is_none());
        assert!(xyz_from_lux_chromaticity(10.0, 0.5, 0.6).is_none());
    }

    #[test]
    fn color_formats_cycle() {
        assert_eq!(ColorFormat::Hex.next(), ColorFormat::Rgb);
        assert_eq!(ColorFormat::Rgb.next(), ColorFormat::Oklch);
        assert_eq!(ColorFormat::Oklch.next(), ColorFormat::Hex);
    }
}
