//! Fountain fills: colours blending across an object through any number of
//! stops, along a line (linear), out from a centre (radial), round a centre
//! (conical) or out in squares (square).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::blend::{mix, mix_hue, Hue};
use crate::{Color, Fill, Geometry, Shape, gradient_line, outline};
use kurbo::{Affine, Point, Rect, Shape as _, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Linear,
    Radial,
    Conical,
    Square,
}

pub const KINDS: [(Kind, &str); 4] = [(Kind::Linear, "Linear"), (Kind::Radial, "Radial"), (Kind::Conical, "Conical"), (Kind::Square, "Square")];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    /// 0 at the start (the line's start, or the centre), 1 at the end.
    pub pos: f64,
    pub color: Color,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fountain {
    pub kind: Kind,
    /// At least two, sorted by position.
    pub stops: Vec<Stop>,
    /// Degrees counter-clockwise from pointing right (the line's direction, or
    /// where a conical fill starts).
    #[serde(default)]
    pub angle: f64,
    /// Centre of radial, conical and square fills, from the middle of the
    /// object's box in half-widths and half-heights (-1..1, y down).
    #[serde(default)]
    pub offset: [f64; 2],
    /// 0..0.49: share of the span held at the end colours.
    #[serde(default)]
    pub edge_pad: f64,
    #[serde(default)]
    pub hue: Hue,
}

impl Fountain {
    pub fn two(kind: Kind, a: Color, b: Color, angle: f64) -> Fountain {
        Fountain { kind, stops: vec![Stop { pos: 0.0, color: a }, Stop { pos: 1.0, color: b }], angle, offset: [0.0; 2], edge_pad: 0.0, hue: Hue::Direct }
    }

    /// The colour at parameter `t` (0..1).
    pub fn color(&self, t: f64) -> Color {
        let t = t.clamp(0.0, 1.0);
        let Some(first) = self.stops.first() else { return Color::BLACK };
        let mut prev = first;
        for s in &self.stops {
            if t <= s.pos {
                let span = (s.pos - prev.pos).max(1e-12);
                let k = if s.pos == prev.pos { 1.0 } else { (t - prev.pos) / span };
                return mix_hue(prev.color, s.color, k, self.hue);
            }
            prev = s;
        }
        prev.color
    }

    pub fn average(&self) -> Color {
        mix(self.color(0.0), self.color(1.0), 0.5)
    }

    /// Stops with the edge padding worked in (positions squeezed into the middle).
    pub fn padded_stops(&self) -> Vec<Stop> {
        let p = self.edge_pad.clamp(0.0, 0.49);
        self.stops.iter().map(|s| Stop { pos: p + s.pos * (1.0 - 2.0 * p), ..*s }).collect()
    }

    /// Stops for a renderer that blends straight between stops: padding worked in,
    /// and round-the-wheel colour blends sampled finely.
    pub fn render_stops(&self) -> Vec<Stop> {
        let pad = self.edge_pad.clamp(0.0, 0.49);
        let raw: Vec<Stop> = if self.hue == Hue::Direct {
            self.stops.clone()
        } else {
            (0..=64).map(|i| i as f64 / 64.0).map(|t| Stop { pos: t, color: self.color(t) }).collect()
        };
        raw.iter().map(|s| Stop { pos: pad + s.pos.clamp(0.0, 1.0) * (1.0 - 2.0 * pad), ..*s }).collect()
    }

    /// Centre of radial, conical and square fills over box `b` (page space).
    pub fn centre(&self, b: Rect) -> Point {
        b.center() + Vec2::new(self.offset[0] * b.width() / 2.0, self.offset[1] * b.height() / 2.0)
    }

    /// Radius a radial fill reaches its end colour at.
    pub fn radius(&self, b: Rect) -> f64 {
        b.width().max(b.height()) / 2.0 * std::f64::consts::SQRT_2
    }

    /// The fill's parameter (0..1, before padding) at page point `p` over box `b`.
    pub fn param(&self, b: Rect, p: Point) -> f64 {
        let c = self.centre(b);
        match self.kind {
            Kind::Linear => {
                let (a, e) = gradient_line(b, self.angle);
                let d = e - a;
                (p - a).dot(d) / d.hypot2().max(1e-12)
            }
            Kind::Radial => (p - c).hypot() / self.radius(b).max(1e-12),
            Kind::Conical => {
                let a = self.angle.to_radians();
                let dir = Vec2::new(a.cos(), -a.sin());
                let v = p - c;
                let turn = (dir.x * v.y - dir.y * v.x).atan2(dir.dot(v)).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU;
                if turn < 0.5 { turn * 2.0 } else { 2.0 - turn * 2.0 }
            }
            Kind::Square => {
                let (u, v) = ((p.x - c.x) / (b.width() / 2.0).max(1e-12), (p.y - c.y) / (b.height() / 2.0).max(1e-12));
                u.abs().max(v.abs())
            }
        }
        .clamp(0.0, 1.0)
    }

    /// The colour at page point `p`, padding included.
    pub fn color_at(&self, b: Rect, p: Point) -> Color {
        let pad = self.edge_pad.clamp(0.0, 0.49);
        self.color(((self.param(b, p) - pad) / (1.0 - 2.0 * pad)).clamp(0.0, 1.0))
    }

    /// Whether renderers draw it as a real gradient (linear and radial), or it
    /// is drawn as an image (conical and square).
    pub fn native(&self) -> bool {
        matches!(self.kind, Kind::Linear | Kind::Radial)
    }
}

/// Pixels on the longer side of a conical or square fill's image.
const PX: u32 = 512;

/// The pieces of `s` whose fill is `f` (conical or square): an image of the fill, clipped to it,
/// then its outline.
// Limitation: conical and square fountains are drawn as a 512-px image, so they print as a bitmap.
pub fn expand(s: &Shape, f: &Fountain) -> Vec<Shape> {
    let local = outline::closed_only(&s.geometry.to_local_path());
    let area = local.bounding_box();
    let page = (s.transform * local.clone()).bounding_box();
    let k = PX as f64 / area.width().max(area.height()).max(1e-9);
    let (w, h) = ((area.width() * k).ceil().max(1.0) as u32, (area.height() * k).ceil().max(1.0) as u32);
    // The same fill on the same object gives the same picture: made once, then reused (every
    // frame and hit test asks for it), and the renderer's decode cache keys on the shared bytes.
    // Limitation: at most 64 pictures kept, cleared wholesale; an LRU if documents hold many such fills.
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<u64, Arc<[u8]>>> = Default::default();
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        format!("{f:?}|{:?}|{:?}|{w}x{h}", s.transform.as_coeffs(), area).hash(&mut hasher);
        hasher.finish()
    };
    let png = match CACHE.with(|c| c.borrow().get(&key).cloned()) {
        Some(p) => p,
        None => {
            let p = render(s, f, area, page, k, w, h);
            CACHE.with(|c| {
                let mut c = c.borrow_mut();
                if c.len() >= 512 {
                    c.clear();
                }
                c.insert(key, p.clone());
            });
            p
        }
    };
    let mut img = s.clone();
    img.geometry = Geometry::Image { w: area.width(), h: area.height(), png };
    (img.transform, img.fill, img.stroke) = (s.transform * Affine::translate(area.origin().to_vec2()), Fill::None, None);
    img.clip.push((s.transform * local, s.even_odd));
    let mut out = vec![img];
    if s.stroke.is_some() {
        let mut line = s.clone();
        line.fill = Fill::None;
        out.push(line);
    }
    out
}

/// The fill's pixels over `area` (local units, `k` pixels each) as a PNG.
fn render(s: &Shape, f: &Fountain, area: kurbo::Rect, page: kurbo::Rect, k: f64, w: u32, h: u32) -> Arc<[u8]> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let q = s.transform * Point::new(area.x0 + (x as f64 + 0.5) / k, area.y0 + (y as f64 + 0.5) / k);
            rgb.extend(f.color_at(page, q).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    }
    let mut png = vec![];
    let mut enc = png::Encoder::new(&mut png, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).expect("PNG into memory");
    Arc::from(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_kinds_and_padding() {
        let (red, white, blue) = (Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }, Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 });
        let mut f = Fountain::two(Kind::Linear, red, blue, 0.0);
        f.stops.insert(1, Stop { pos: 0.25, color: white });
        assert_eq!(f.color(0.25), white);
        assert_eq!(f.color(0.125), mix(red, white, 0.5));
        let b = Rect::new(0.0, 0.0, 100.0, 50.0);
        assert!((f.param(b, Point::new(25.0, 10.0)) - 0.25).abs() < 1e-9);
        f.kind = Kind::Radial;
        assert_eq!(f.param(b, Point::new(50.0, 25.0)), 0.0);
        f.kind = Kind::Square;
        assert!((f.param(b, Point::new(75.0, 25.0)) - 0.5).abs() < 1e-9);
        f.kind = Kind::Conical;
        assert!(f.param(b, Point::new(90.0, 25.0)) < 1e-9 && (f.param(b, Point::new(10.0, 25.0)) - 1.0).abs() < 1e-9);
        f.edge_pad = 0.25;
        assert_eq!(f.padded_stops()[0].pos, 0.25);
        // Conical fills are drawn as one clipped image plus the outline.
        let mut s = Shape::new(Geometry::Ellipse { rx: 50.0, ry: 25.0 }, Affine::translate((50.0, 25.0)));
        s.fill = Fill::Fountain(Box::new(f));
        let pieces = s.leaves();
        assert_eq!(pieces.len(), 2);
        assert!(matches!(pieces[0].geometry, Geometry::Image { .. }));
    }
}
