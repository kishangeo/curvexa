//! Colour management with ICC profiles (moxcms): CMYK shown as the press
//! would print it (soft proof), RGB converted to a press's CMYK, gamut alarm.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::Color;
use moxcms::{ColorProfile, Layout, RenderingIntent, TransformExecutor, TransformOptions};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Intent {
    #[default]
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

pub const INTENTS: [(Intent, &str); 4] = [
    (Intent::Perceptual, "Perceptual"),
    (Intent::RelativeColorimetric, "Relative colorimetric"),
    (Intent::Saturation, "Saturation"),
    (Intent::AbsoluteColorimetric, "Absolute colorimetric"),
];

impl Intent {
    fn moxcms(self) -> RenderingIntent {
        match self {
            Intent::Perceptual => RenderingIntent::Perceptual,
            Intent::RelativeColorimetric => RenderingIntent::RelativeColorimetric,
            Intent::Saturation => RenderingIntent::Saturation,
            Intent::AbsoluteColorimetric => RenderingIntent::AbsoluteColorimetric,
        }
    }
}

type Transform = Arc<dyn TransformExecutor<f32> + Send + Sync>;

/// A press condition: its CMYK profile against sRGB.
pub struct Cms {
    to_rgb: Transform,
    to_cmyk: Transform,
}

impl Cms {
    /// From a CMYK output profile (ICC bytes).
    pub fn new(cmyk_icc: &[u8], intent: Intent) -> Result<Cms, String> {
        let press = ColorProfile::new_from_slice(cmyk_icc).map_err(|e| format!("not a usable ICC profile: {e:?}"))?;
        let srgb = ColorProfile::new_srgb();
        let o = TransformOptions { rendering_intent: intent.moxcms(), prefer_fixed_point: false, ..Default::default() };
        // CMYK samples use the 4-channel layout.
        let to_rgb = press.create_transform_f32(Layout::Rgba, &srgb, Layout::Rgb, o).map_err(|e| format!("{e:?}"))?;
        let to_cmyk = srgb.create_transform_f32(Layout::Rgb, &press, Layout::Rgba, o).map_err(|e| format!("{e:?}"))?;
        Ok(Cms { to_rgb, to_cmyk })
    }

    pub fn cmyk_to_rgb(&self, cmyk: [f64; 4]) -> [f64; 3] {
        let src = cmyk.map(|v| v.clamp(0.0, 1.0) as f32);
        let mut dst = [0f32; 3];
        let _ = self.to_rgb.transform(&src, &mut dst);
        dst.map(|v| (v as f64).clamp(0.0, 1.0))
    }

    pub fn rgb_to_cmyk(&self, rgb: [f64; 3]) -> [f64; 4] {
        let src = rgb.map(|v| v.clamp(0.0, 1.0) as f32);
        let mut dst = [0f32; 4];
        let _ = self.to_cmyk.transform(&src, &mut dst);
        dst.map(|v| (v as f64).clamp(0.0, 1.0))
    }

    /// How `c` will look printed: CMYK and spot colours through the profile, RGB
    /// through the press and back (out-of-gamut colours dull as they would).
    /// With `alarm`, RGB colours the press cannot reach show as `alarm`.
    pub fn proof(&self, c: Color, alarm: Option<Color>) -> Color {
        let rgb = |v: [f64; 3]| Color::Rgb { r: v[0], g: v[1], b: v[2] };
        match c {
            Color::Rgb { r, g, b } => {
                let back = self.cmyk_to_rgb(self.rgb_to_cmyk([r, g, b]));
                let off = (back[0] - r).abs().max((back[1] - g).abs()).max((back[2] - b).abs());
                match alarm {
                    Some(a) if off > 0.08 => a,
                    _ => rgb(back),
                }
            }
            other => match other.process() {
                Color::Cmyk { c, m, y, k } => rgb(self.cmyk_to_rgb([c, m, y, k])),
                x => x,
            },
        }
    }

    /// `c` as the press's CMYK (CMYK and spot colours are left alone).
    pub fn to_press(&self, c: Color) -> Color {
        match c {
            Color::Rgb { r, g, b } => {
                let [c, m, y, k] = self.rgb_to_cmyk([r, g, b]);
                Color::Cmyk { c, m, y, k }
            }
            other => other,
        }
    }
}

/// How process inks look where no press profile is chosen: as a common press prints them (SWOP; the
/// profile is from github.com/saucecontrol/Compact-ICC-Profiles, CC0-1.0). By the plain formula
/// C100 Y100 would be a neon green no press can print.
/// Black alone stays the plain grey: plates, masks and fades are written in it.
pub fn shown([c, m, y, k]: [f64; 4]) -> [f64; 3] {
    static PRESS: std::sync::LazyLock<Option<(Transform, [f64; 3])>> = std::sync::LazyLock::new(|| {
        let icc = include_bytes!("../../../third_party/tracedraw/crates/cdr/assets/CGATS001Compat-v2-micro.icc");
        let o = TransformOptions { prefer_fixed_point: false, ..Default::default() };
        let t = ColorProfile::new_from_slice(icc).ok()?.create_transform_f32(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgb, o).ok()?;
        let mut black = [0f32; 3];
        t.transform(&[0.0, 0.0, 0.0, 1.0], &mut black).ok()?;
        Some((t, black.map(f64::from)))
    });
    let plain = [c, m, y].map(|v| (1.0 - v) * (1.0 - k));
    // The first tenth of a coloured ink leads over from the greys.
    let part = (c.max(m).max(y) * 10.0).clamp(0.0, 1.0);
    let (Some((t, black)), true) = (&*PRESS, part > 0.0) else { return plain };
    let mut out = [0f32; 3];
    if t.transform(&[c, m, y, k].map(|v| v.clamp(0.0, 1.0) as f32), &mut out).is_err() {
        return plain;
    }
    std::array::from_fn(|i| {
        // A press's black is a dark grey; here it is black, as black alone is.
        let b = black[i] * k.clamp(0.0, 1.0);
        plain[i] + (((out[i] as f64 - b) / (1.0 - b)).clamp(0.0, 1.0) - plain[i]) * part
    })
}

/// The process inks that show as `rgb` (see [`shown`]), or come nearest to it; greys are black alone.
pub fn inks(rgb: [f64; 3]) -> [f64; 4] {
    let rgb = rgb.map(|v| v.clamp(0.0, 1.0));
    let k = 1.0 - rgb[0].max(rgb[1]).max(rgb[2]);
    if k >= 1.0 || rgb.iter().all(|v| 1.0 - v - k < 1e-4) { [0.0, 0.0, 0.0, k] } else { inks_over(rgb, k) }
}

/// As [`inks`], with no more black than `k` (below 1).
pub fn inks_over(rgb: [f64; 3], mut k: f64) -> [f64; 4] {
    let mut cmy = rgb.map(|v| (1.0 - v - k) / (1.0 - k));
    // Each ink mostly dims the light opposite to it.
    for _ in 0..40 {
        let now = shown([cmy[0], cmy[1], cmy[2], k]);
        // Too dark where no ink is left to take away: less black.
        let dark = (0..3).filter(|&i| cmy[i] <= 0.0).map(|i| rgb[i] - now[i]).fold(0.0, f64::max);
        k = (k - 0.5 * dark).max(0.0);
        cmy = std::array::from_fn(|i| (cmy[i] + 0.7 * (now[i] - rgb[i])).clamp(0.0, 1.0));
    }
    [cmy[0], cmy[1], cmy[2], k]
}

/// The pixels of a picture with an ICC profile of its own, as sRGB: `n` bytes each in (1 grey,
/// 3 RGB, 4 CMYK), three out. None if the profile is not for such pixels or its colours are sRGB's.
pub fn to_srgb(icc: &[u8], n: usize, px: &[u8]) -> Option<Vec<u8>> {
    use moxcms::DataColorSpace;
    let own = ColorProfile::new_from_slice(icc).ok()?;
    let layout = match (own.color_space, n) {
        (DataColorSpace::Gray, 1) => Layout::Gray,
        (DataColorSpace::Rgb, 3) => Layout::Rgb,
        // CMYK samples use the 4-channel layout.
        (DataColorSpace::Cmyk, 4) => Layout::Rgba,
        _ => return None,
    };
    let t = own.create_transform_8bit(layout, &ColorProfile::new_srgb(), Layout::Rgb, TransformOptions::default()).ok()?;
    if n < 4 {
        let some: Vec<u8> = if n == 1 { (0..=255).collect() } else { (0..216u32).flat_map(|i| [i / 36, i / 6 % 6, i % 6].map(|v| v as u8 * 51)).collect() };
        let mut to = vec![0; some.len() / n * 3];
        t.transform(&some, &mut to).ok()?;
        if to.iter().enumerate().all(|(i, v)| v.abs_diff(some[if n == 1 { i / 3 } else { i }]) <= 2) {
            return None;
        }
    }
    let mut to = vec![0; px.len() / n * 3];
    // On all processors: each a stretch of the picture.
    let step = (px.len() / n).div_ceil(std::thread::available_parallelism().map_or(1, |p| p.get())).max(4096);
    let fine = std::thread::scope(|s| {
        let parts: Vec<_> = px.chunks(step * n).zip(to.chunks_mut(step * 3)).map(|(a, b)| { let t = &t; s.spawn(move || t.transform(a, b).is_ok()) }).collect();
        parts.into_iter().all(|p| p.join().unwrap_or(false))
    });
    fine.then_some(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A CMYK press profile from this machine, if any (tests skip without one).
    fn press_profile() -> Option<Vec<u8>> {
        [r"C:\Windows\System32\spool\drivers\color\CoatedFOGRA39.icc", "/usr/share/color/icc/ghostscript/default_cmyk.icc"].iter().find_map(|p| std::fs::read(p).ok())
    }

    #[test]
    fn press_profile_round_trips() {
        let Some(icc) = press_profile() else { return };
        let cms = Cms::new(&icc, Intent::RelativeColorimetric).unwrap();
        // Paper white stays (near) white; full black is dark but not RGB 0 (ink on paper).
        let white = cms.cmyk_to_rgb([0.0; 4]);
        assert!(white.iter().all(|v| *v > 0.95), "{white:?}");
        let black = cms.cmyk_to_rgb([0.0, 0.0, 0.0, 1.0]);
        assert!(black.iter().all(|v| *v < 0.3 && *v > 0.05), "{black:?}");
        // Pure sRGB blue is outside the press gamut: the alarm shows.
        let alarm = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
        assert_eq!(cms.proof(Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }, Some(alarm)), alarm);
        // A mid grey is inside, and converts to a plausible CMYK.
        let grey = cms.proof(Color::Rgb { r: 0.5, g: 0.5, b: 0.5 }, Some(alarm));
        assert_ne!(grey, alarm);
        let Color::Cmyk { c, m, y, k } = cms.to_press(Color::Rgb { r: 0.5, g: 0.5, b: 0.5 }) else { panic!() };
        assert!(c + m + y + k > 0.4 && c + m + y + k < 2.5, "{c} {m} {y} {k}");
    }
    #[test]
    fn inks_show_as_a_press_prints_them() {
        let at = |v: [f64; 3]| v.map(|v| (v * 255.0).round() as i32);
        // What files of other programs show for the same inks: (0, 152, 70) and (255, 237, 0).
        let (green, yellow) = (at(shown([1.0, 0.0, 1.0, 0.0])), at(shown([0.0, 0.0, 1.0, 0.0])));
        assert!(green[0] < 20 && (140..180).contains(&green[1]) && (50..100).contains(&green[2]), "{green:?}");
        assert!(yellow[0] > 245 && (230..250).contains(&yellow[1]) && yellow[2] < 20, "{yellow:?}");
        // Black alone is the plain grey, paper is white, and nothing jumps where a first trace of ink comes in.
        assert_eq!((shown([0.0; 4]), at(shown([0.0, 0.0, 0.0, 0.4])), shown([0.0, 0.0, 0.0, 1.0])), ([1.0; 3], [153; 3], [0.0; 3]));
        assert!((0..3).all(|i| (shown([0.001, 0.0, 0.0, 0.4])[i] - 0.6).abs() < 0.01));
        // Colours a press can print come back from their inks.
        for c in [[0.8, 0.3, 0.1], [0.2, 0.5, 0.7], [0.6, 0.6, 0.6], [0.95, 0.9, 0.8], [0.3, 0.2, 0.1], [0.0; 3], [1.0; 3]] {
            let back = shown(inks(c));
            assert!((0..3).all(|i| (back[i] - c[i]).abs() < 0.01), "{c:?} came back {back:?}");
        }
    }
}
