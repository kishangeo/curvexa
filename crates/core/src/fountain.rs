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
    /// The fill placed freely, in place of `angle` and `offset`: its own frame as an affine
    /// `[ux, uy, vx, vy, ox, oy]` in the units of `offset`. A line runs from o to o + u with its
    /// bands along v; the others lie round o, with u and v their half axes (a cone starts at u
    /// and turns towards v).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<[f64; 6]>,
    /// A cone's colours go round once, rather than there and back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_turn: bool,
}

impl Fountain {
    pub fn two(kind: Kind, a: Color, b: Color, angle: f64) -> Fountain {
        Fountain { kind, stops: vec![Stop { pos: 0.0, color: a }, Stop { pos: 1.0, color: b }], angle, offset: [0.0; 2], edge_pad: 0.0, hue: Hue::Direct, frame: None, full_turn: false }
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
        if self.frame.is_some() {
            return self.frame_on(b).translation().to_point();
        }
        b.center() + Vec2::new(self.offset[0] * b.width() / 2.0, self.offset[1] * b.height() / 2.0)
    }

    /// Radius a radial fill reaches its end colour at.
    pub fn radius(&self, b: Rect) -> f64 {
        if self.frame.is_some() {
            let [x, y, ..] = self.frame_on(b).as_coeffs();
            return x.hypot(y);
        }
        b.width().max(b.height()) / 2.0 * std::f64::consts::SQRT_2
    }

    /// Where a linear fill starts and ends over box `b`, its bands square to that line.
    pub fn line(&self, b: Rect) -> (Point, Point) {
        if self.frame.is_none() {
            return gradient_line(b, self.angle);
        }
        let f = self.frame_on(b);
        let (a, [ux, uy, vx, vy, ..]) = (f.translation().to_point(), f.as_coeffs());
        // Skewed bands: the end is where the last band meets the line square to them.
        let across = Vec2::new(-vy, vx).normalize();
        (a, a + across * across.dot(Vec2::new(ux, uy)))
    }

    /// The half sizes of box `b` and its centre: from the units of `frame` to the page.
    fn units(b: Rect) -> Affine {
        Affine::new([(b.width() / 2.0).max(1e-9), 0.0, 0.0, (b.height() / 2.0).max(1e-9), b.center().x, b.center().y])
    }

    /// The fill's frame on the page over box `b` (see `frame`), freely placed or not.
    pub fn frame_on(&self, b: Rect) -> Affine {
        if let Some(f) = self.frame {
            let m = Self::units(b) * Affine::new(f);
            // A flat frame shows nothing: the plain fill instead.
            if m.is_finite() && m.determinant().abs() > 1e-9 {
                return m;
            }
        }
        let c = b.center() + Vec2::new(self.offset[0] * b.width() / 2.0, self.offset[1] * b.height() / 2.0);
        let a = self.angle.to_radians();
        let turned = |o: Point, dir: Vec2, r: f64| Affine::new([dir.x * r, dir.y * r, -dir.y * r, dir.x * r, o.x, o.y]);
        match self.kind {
            Kind::Linear => {
                let (s, e) = gradient_line(b, self.angle);
                turned(s, e - s, 1.0)
            }
            Kind::Radial => turned(c, Vec2::new(1.0, 0.0), b.width().max(b.height()) / 2.0 * std::f64::consts::SQRT_2),
            Kind::Conical => turned(c, Vec2::new(a.cos(), -a.sin()), 1.0),
            Kind::Square => Affine::new([b.width() / 2.0, 0.0, 0.0, b.height() / 2.0, c.x, c.y]),
        }
    }

    /// `frame_on` in the units of `frame`.
    pub fn frame_in(&self, b: Rect) -> [f64; 6] {
        (Self::units(b).inverse() * self.frame_on(b)).as_coeffs()
    }

    /// Runs over box `b` the way `other` does, to 1.5% (files keep whole percents); colours aside.
    pub fn runs_like(&self, other: &Fountain, b: Rect) -> bool {
        let at = |i: i32, j: i32| Point::new(b.x0 + b.width() * i as f64 / 6.0, b.y0 + b.height() * j as f64 / 6.0);
        (0..=6).all(|i| (0..=6).all(|j| (self.param(b, at(i, j)) - other.param(b, at(i, j))).abs() < 0.015))
    }

    /// Drops a free frame that shows what the angle and the centre show over box `b`.
    pub fn settle(&mut self, b: Rect) {
        if self.frame.is_some() && self.runs_like(&Fountain { frame: None, ..self.clone() }, b) {
            self.frame = None;
        }
    }

    /// The frame keeps its shape on the page: a circle, a square, an even cone.
    pub fn even(&self, b: Rect) -> bool {
        let [ux, uy, vx, vy, ..] = self.frame_on(b).as_coeffs();
        let (u, v) = (Vec2::new(ux, uy), Vec2::new(vx, vy));
        (u.hypot() - v.hypot()).abs() < 0.01 * u.hypot() && u.dot(v).abs() < 0.01 * u.hypot2()
    }

    /// The fill's parameter (0..1, before padding) at page point `p` over box `b`.
    pub fn param(&self, b: Rect, p: Point) -> f64 {
        self.param_in(self.frame_on(b).inverse() * p)
    }

    /// The parameter at `q`, a point in the fill's own frame.
    fn param_in(&self, q: Point) -> f64 {
        match self.kind {
            Kind::Linear => q.x,
            Kind::Radial => q.to_vec2().hypot(),
            Kind::Conical => {
                let turn = q.y.atan2(q.x).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU;
                if self.full_turn {
                    turn
                } else if turn < 0.5 {
                    turn * 2.0
                } else {
                    2.0 - turn * 2.0
                }
            }
            Kind::Square => q.x.abs().max(q.y.abs()),
        }
        .clamp(0.0, 1.0)
    }

    /// The colour at page point `p`, padding included.
    pub fn color_at(&self, b: Rect, p: Point) -> Color {
        let pad = self.edge_pad.clamp(0.0, 0.49);
        self.color(((self.param(b, p) - pad) / (1.0 - 2.0 * pad)).clamp(0.0, 1.0))
    }

    /// Whether renderers draw it over box `b` as a real gradient (linear and round radial), or
    /// it is drawn as an image (conical, square and stretched radial).
    pub fn native(&self, b: Rect) -> bool {
        self.kind == Kind::Linear || (self.kind == Kind::Radial && (self.frame.is_none() || self.even(b)))
    }
}

/// Pixels on the longer side of a conical or square fill's image.
const PX: u32 = 512;

/// The pieces of `s` whose fill is `f` (conical, square or stretched): an image of the fill, clipped to it,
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
    let (back, pad) = (f.frame_on(page).inverse(), f.edge_pad.clamp(0.0, 0.49));
    for y in 0..h {
        for x in 0..w {
            let q = s.transform * Point::new(area.x0 + (x as f64 + 0.5) / k, area.y0 + (y as f64 + 0.5) / k);
            rgb.extend(f.color(((f.param_in(back * q) - pad) / (1.0 - 2.0 * pad)).clamp(0.0, 1.0)).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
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
        assert!(f.param(b, Point::new(50.0, 25.0)) < 1e-9);
        f.kind = Kind::Square;
        assert!((f.param(b, Point::new(75.0, 25.0)) - 0.5).abs() < 1e-9);
        f.kind = Kind::Conical;
        assert!(f.param(b, Point::new(90.0, 25.0)) < 1e-9 && (f.param(b, Point::new(10.0, 25.0)) - 1.0).abs() < 1e-9);
        f.edge_pad = 0.25;
        assert_eq!(f.padded_stops()[0].pos, 0.25);
        // Once round: a quarter turn clockwise is a quarter of the way.
        (f.edge_pad, f.full_turn) = (0.0, true);
        assert!((f.param(b, Point::new(50.0, 40.0)) - 0.25).abs() < 1e-9 && (f.param(b, Point::new(50.0, 10.0)) - 0.75).abs() < 1e-9);
        // Placed freely: the frame it has anyway changes nothing and is dropped again; a
        // stretched circle is drawn as an image; skewed bands run across their line.
        for kind in [Kind::Linear, Kind::Radial, Kind::Conical, Kind::Square] {
            let mut g = Fountain { kind, angle: 30.0, offset: [0.2, -0.1], ..f.clone() };
            let p = Point::new(70.0, 12.0);
            let was = g.param(b, p);
            g.frame = Some(g.frame_in(b));
            assert!((g.param(b, p) - was).abs() < 1e-9, "{kind:?}");
            g.settle(b);
            assert!(g.frame.is_none(), "{kind:?}");
        }
        let round = Fountain { kind: Kind::Radial, frame: Some([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), ..f.clone() };
        assert!(!round.native(b) && (round.param(b, Point::new(50.0, 50.0)) - 1.0).abs() < 1e-9);
        let skewed = Fountain { kind: Kind::Linear, frame: Some([2.0, 0.0, 1.0, 1.0, -1.0, 0.0]), ..f.clone() };
        let (from, to) = skewed.line(b);
        assert!(skewed.param(b, from) < 1e-9 && (skewed.param(b, to) - 1.0).abs() < 1e-9 && skewed.native(b));
        // Conical fills are drawn as one clipped image plus the outline.
        let mut s = Shape::new(Geometry::Ellipse { rx: 50.0, ry: 25.0 }, Affine::translate((50.0, 25.0)));
        s.fill = Fill::Fountain(Box::new(f));
        let pieces = s.leaves();
        assert_eq!(pieces.len(), 2);
        assert!(matches!(pieces[0].geometry, Geometry::Image { .. }));
    }
}
