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
}
