//! Texture fills: bitmaps grown from a few numbers (clouds, marble, wood,
//! noise), made as seamless tiles and drawn like bitmap patterns.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::Color;
use crate::pattern::{Pattern, Tile};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Clouds,
    Marble,
    Wood,
    Noise,
}

pub const KINDS: [Kind; 4] = [Kind::Clouds, Kind::Marble, Kind::Wood, Kind::Noise];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Clouds => "Clouds",
            Kind::Marble => "Marble",
            Kind::Wood => "Wood",
            Kind::Noise => "Noise",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Texture {
    pub kind: Kind,
    /// The colour of the low values (e.g. the sky of clouds) and of the high ones.
    pub a: Color,
    pub b: Color,
    /// Size of the texture's features in the object's local units; a tile is 8 features wide.
    pub scale: f64,
    /// The texture number: other seeds give other textures of the same kind.
    pub seed: u32,
    #[serde(default, skip_serializing_if = "crate::text::is_zero")]
    pub angle: f64,
    /// 0..1: lowers the contrast between the two colours.
    #[serde(default, skip_serializing_if = "crate::text::is_zero")]
    pub softness: f64,
    /// Layers of finer detail, 1..=8 (5 by default).
    #[serde(default = "five", skip_serializing_if = "is_five")]
    pub detail: u32,
}

fn five() -> u32 {
    5
}

fn is_five(v: &u32) -> bool {
    *v == 5
}

/// Pixels along a tile's side.
const RES: u32 = 256;
/// Features (noise cells) along a tile's side.
const CELLS: u32 = 8;

fn hash(x: u32, y: u32, seed: u32) -> f64 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ seed.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0xff_ffff) as f64 / 16_777_215.0
}

/// Smooth value noise at (x, y) repeating every `period` cells.
fn noise(x: f64, y: f64, period: u32, seed: u32) -> f64 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let at = |dx: i64, dy: i64| hash(((ix as i64 + dx).rem_euclid(period as i64)) as u32, ((iy as i64 + dy).rem_euclid(period as i64)) as u32, seed);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * sx;
    let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * sx;
    top + (bottom - top) * sy
}

/// Fractal noise in 0..=1 at tile position (u, v), both 0..1; seamless across tile edges.
fn fbm(u: f64, v: f64, seed: u32, octaves: u32) -> f64 {
    let (mut sum, mut amp, mut total, mut period) = (0.0, 1.0, 0.0, CELLS);
    for octave in 0..octaves.clamp(1, 8) {
        sum += amp * noise(u * period as f64, v * period as f64, period, seed.wrapping_add(octave * 7919));
        total += amp;
        amp *= 0.5;
        period *= 2;
    }
    sum / total
}

fn smoothstep(a: f64, b: f64, t: f64) -> f64 {
    let x = ((t - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Texture {
    /// How far toward colour `b` the texture is at tile position (u, v).
    fn value(&self, u: f64, v: f64, px: u32, py: u32) -> f64 {
        0.5 + (self.raw(u, v, px, py) - 0.5) * (1.0 - self.softness.clamp(0.0, 1.0))
    }

    fn raw(&self, u: f64, v: f64, px: u32, py: u32) -> f64 {
        match self.kind {
            Kind::Clouds => smoothstep(0.35, 0.75, fbm(u, v, self.seed, self.detail)),
            // Thin dark veins where a turbulent wave crosses zero; whole numbers of
            // waves across the tile keep it seamless.
            Kind::Marble => smoothstep(0.0, 0.45, (TAU * (3.0 * u + 1.6 * fbm(u, v, self.seed, self.detail))).sin().abs()),
            Kind::Wood => {
                let ring = (6.0 * v + 2.0 * fbm(u, v, self.seed, self.detail)).fract();
                smoothstep(0.0, 0.8, ring) * (1.0 - smoothstep(0.85, 1.0, ring)) * 0.85 + 0.15 * hash(px, py / 8, self.seed)
            }
            Kind::Noise => hash(px, py, self.seed),
        }
    }

    pub fn average(&self) -> Color {
        crate::blend::mix(self.a, self.b, 0.5)
    }

    /// One seamless tile as a PNG (made once per texture, then kept).
    // Limitation: these are our own textures from CorelDRAW's settings, not CorelDRAW's texture library
    // pixel for pixel; one 256-px tile is reused, so very large objects show the repeat.
    pub fn tile_png(&self) -> Arc<[u8]> {
        type Key = (Kind, Color, Color, u32, u64, u32);
        thread_local! {
            static CACHE: std::cell::RefCell<Vec<((Kind, Color, Color, u32, u64, u32), Arc<[u8]>)>> = const { std::cell::RefCell::new(vec![]) };
        }
        let key: Key = (self.kind, self.a, self.b, self.seed, self.softness.to_bits(), self.detail);
        if let Some(hit) = CACHE.with_borrow(|c| c.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())) {
            return hit;
        }
        let (a, b) = (self.a.to_rgb(), self.b.to_rgb());
        let mut rgb = Vec::with_capacity((RES * RES * 3) as usize);
        for py in 0..RES {
            for px in 0..RES {
                let t = self.value(px as f64 / RES as f64, py as f64 / RES as f64, px, py).clamp(0.0, 1.0);
                rgb.extend((0..3).map(|i| ((a[i] + (b[i] - a[i]) * t).clamp(0.0, 1.0) * 255.0).round() as u8));
            }
        }
        let mut out = vec![];
        let mut enc = png::Encoder::new(&mut out, RES, RES);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header().and_then(|mut w| w.write_image_data(&rgb)).expect("PNG into memory");
        let png: Arc<[u8]> = out.into();
        CACHE.with_borrow_mut(|c| {
            if c.len() >= 16 {
                c.remove(0);
            }
            c.push((key, png.clone()));
        });
        png
    }

    /// The texture as a bitmap pattern fill.
    pub fn as_pattern(&self) -> Pattern {
        let side = (self.scale * CELLS as f64).max(1e-3);
        Pattern { angle: self.angle, ..Pattern::new(Tile::Bitmap { png: self.tile_png() }, side, side) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_are_seamless_and_kept() {
        let t = Texture { kind: Kind::Clouds, a: Color::Rgb { r: 0.2, g: 0.4, b: 0.9 }, b: Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }, scale: 10.0, seed: 7, angle: 0.0, softness: 0.0, detail: 5 };
        assert!((Texture { softness: 1.0, ..t }.value(0.3, 0.3, 1, 1) - 0.5).abs() < 1e-12, "fully soft is flat");
        // The noise meets itself across the tile's edges.
        for v in [0.1, 0.37, 0.8] {
            assert!((fbm(0.0, v, 7, 5) - fbm(1.0, v, 7, 5)).abs() < 1e-12);
            assert!((fbm(v, 0.0, 7, 5) - fbm(v, 1.0, 7, 5)).abs() < 1e-12);
        }
        let png = t.tile_png();
        assert!(Arc::ptr_eq(&png, &t.tile_png()), "made once");
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(t.as_pattern().w, 80.0);
        // Other seeds and kinds give other pictures, all of both colours.
        for k in KINDS {
            let x = Texture { kind: k, ..t };
            let vals: Vec<f64> = (0..64).map(|i| x.value(i as f64 / 64.0, 0.3, i * 4, 77)).collect();
            let (lo, hi) = vals.iter().fold((1.0f64, 0.0f64), |(a, b), v| (a.min(*v), b.max(*v)));
            assert!(hi - lo > 0.3, "{k:?} has contrast");
        }
        assert_ne!(Texture { seed: 8, ..t }.tile_png()[..], png[..]);
    }
}
