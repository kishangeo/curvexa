//! Artistic media: a curve drawn as a shaped brush stroke (preset width
//! profiles, calligraphic pen), as objects stretched along it (brush), or
//! as objects repeated along it (sprayer).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::envelope::map_points;
use crate::{Fill, Geometry, Shape};
use kurbo::{Affine, BezPath, Point, Vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    /// Even width.
    Constant,
    /// Thin at both ends, full in the middle.
    #[default]
    Taper,
    /// Full at the start, thinning to a point.
    TaperEnd,
    /// Thin at the start, a round head at the end.
    Teardrop,
    /// Wide at the start, thinning out (a stroke laid down and lifted).
    Flick,
}

pub const PROFILES: [Profile; 5] = [Profile::Constant, Profile::Taper, Profile::TaperEnd, Profile::Teardrop, Profile::Flick];

impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Profile::Constant => "Even",
            Profile::Taper => "Taper",
            Profile::TaperEnd => "Taper end",
            Profile::Teardrop => "Teardrop",
            Profile::Flick => "Flick",
        }
    }

    /// Width factor 0..=1 at `t` (0 = start of the curve, 1 = end).
    pub fn at(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Profile::Constant => 1.0,
            Profile::Taper => (std::f64::consts::PI * t).sin().powf(0.6),
            Profile::TaperEnd => (1.0 - t).powf(0.7),
            Profile::Teardrop => {
                if t < 0.75 { (t / 0.75).powf(1.5) } else { (1.0 - ((t - 0.75) / 0.25).powi(2)).max(0.0).sqrt() }
            }
            Profile::Flick => (1.0 - t).powi(2) * 0.9 + 0.1 * (1.0 - t),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Media {
    /// A filled stroke `width` wide at its fullest, shaped by `profile`.
    Preset { width: f64, profile: Profile },
    /// A pen nib `width` wide held at `angle` degrees: strokes across the nib are wide,
    /// strokes along it thin.
    Calligraphic { width: f64, angle: f64 },
    /// `shapes` (their bounding box left to right) stretched along the curve, `width` across.
    Brush { shapes: Vec<Shape>, width: f64 },
    /// `shapes` repeated along the curve every `spacing`, scaled to `size` (share of
    /// their own size), turned with the curve if `rotate`, scattered by `scatter` (0..1).
    Sprayer { shapes: Vec<Shape>, spacing: f64, size: f64, rotate: bool, scatter: f64 },
    /// A stroke `width` wide at full pressure, following `pressures` (0..1,
    /// evenly spaced from the start of the curve to its end).
    Pressure { width: f64, pressures: Vec<f64> },
}

impl Media {
    pub fn name(&self) -> &'static str {
        match self {
            Media::Preset { .. } => "Preset",
            Media::Calligraphic { .. } => "Calligraphic",
            Media::Brush { .. } => "Brush",
            Media::Sprayer { .. } => "Sprayer",
            Media::Pressure { .. } => "Pressure",
        }
    }
}

/// A curve measured along its length.
pub(crate) struct Spine {
    pts: Vec<Point>,
    dist: Vec<f64>,
}

impl Spine {
    /// The first subpath of `path`, flattened.
    pub(crate) fn new(path: &BezPath) -> Option<Spine> {
        let mut pts: Vec<Point> = vec![];
        let mut started = false;
        kurbo::flatten(path.iter(), 0.05, |el| match el {
            kurbo::PathEl::MoveTo(p) if !started => {
                started = true;
                pts.push(p);
            }
            kurbo::PathEl::LineTo(p) if pts.len() < 100_000 => {
                if pts.last().is_none_or(|q| (*q - p).hypot() > 1e-9) {
                    pts.push(p);
                }
            }
            _ => {}
        });
        if pts.len() < 2 {
            return None;
        }
        let mut dist = vec![0.0];
        for w in pts.windows(2) {
            dist.push(dist.last().unwrap() + (w[1] - w[0]).hypot());
        }
        Some(Spine { pts, dist })
    }

    pub(crate) fn len(&self) -> f64 {
        *self.dist.last().unwrap()
    }

    /// Point and unit direction at distance `s` along (clamped). The direction is
    /// taken across a short stretch, so it turns smoothly rather than at each
    /// flattened vertex (which would make widths that follow it jagged).
    pub(crate) fn at(&self, s: f64) -> (Point, Vec2) {
        let (p, raw) = self.point(s);
        let h = (self.len() / 120.0).max(0.5);
        let d = self.point(s + h).0 - self.point(s - h).0;
        (p, if d.hypot() > 1e-12 { d / d.hypot() } else { raw })
    }

    fn point(&self, s: f64) -> (Point, Vec2) {
        let s = s.clamp(0.0, self.len());
        let i = self.dist.partition_point(|d| *d < s).clamp(1, self.pts.len() - 1);
        let (a, b) = (self.pts[i - 1], self.pts[i]);
        let seg = (self.dist[i] - self.dist[i - 1]).max(1e-12);
        let dir = (b - a) / seg;
        (a.lerp(b, (s - self.dist[i - 1]) / seg), dir)
    }
}

fn normal(d: Vec2) -> Vec2 {
    Vec2::new(-d.y, d.x)
}

/// The filled outline of a stroke whose half-width at distance s with direction d is `half(t, d)`.
fn outline(sp: &Spine, half: impl Fn(f64, Vec2) -> f64) -> BezPath {
    let n = ((sp.len() / 0.5) as usize).clamp(16, 2000);
    let (mut left, mut right) = (vec![], vec![]);
    for k in 0..=n {
        let t = k as f64 / n as f64;
        let (p, d) = sp.at(t * sp.len());
        let w = half(t, d);
        left.push(p + normal(d) * w);
        right.push(p - normal(d) * w);
    }
    let mut out = BezPath::new();
    out.move_to(left[0]);
    left.iter().skip(1).chain(right.iter().rev()).for_each(|q| out.line_to(*q));
    out.close_path();
    out
}

/// A repeatable 0..1 value for step `i`.
fn jitter(i: u64) -> f64 {
    let h = (i ^ 0x9E37_79B9_7F4A_7C15).wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
    (h % 10_000) as f64 / 9_999.0
}

/// The drawn pieces of `path` (local space of the media object) in the media's
/// look; `fill` colours the stroke kinds.
// Limitation: strokes follow the curve's first subpath only and are drawn as fine polylines;
// no pressure input from a tablet, and the sprayer has no "paint order" or per-object size randomness.
/// The pressure at `t` (0..1 along the stroke), between the recorded samples.
pub fn pressure_at(p: &[f64], t: f64) -> f64 {
    match p.len() {
        0 => 1.0,
        1 => p[0],
        n => {
            let x = t.clamp(0.0, 1.0) * (n - 1) as f64;
            let i = (x.floor() as usize).min(n - 2);
            p[i] + (p[i + 1] - p[i]) * (x - i as f64)
        }
    }
}

/// `n` pressures evenly spaced along a stroke from samples taken at its points.
pub fn pressures_by_length(pts: &[Point], pr: &[f64], n: usize) -> Vec<f64> {
    let m = pts.len().min(pr.len());
    if m < 2 || n < 2 {
        return pr.to_vec();
    }
    let mut acc = vec![0.0];
    for w in pts[..m].windows(2) {
        acc.push(acc.last().unwrap() + (w[1] - w[0]).hypot());
    }
    let total = acc[m - 1].max(1e-9);
    let mut j = 0;
    (0..n).map(|k| {
        let at = total * k as f64 / (n - 1) as f64;
        while j + 1 < m - 1 && acc[j + 1] < at {
            j += 1;
        }
        let span = (acc[j + 1] - acc[j]).max(1e-9);
        let f = ((at - acc[j]) / span).clamp(0.0, 1.0);
        pr[j] + (pr[j + 1] - pr[j]) * f
    }).collect()
}

/// Pressure samples smoothed (a moving average over `k` either side) and
/// thinned to at most `max`, for storing with a stroke.
pub fn smooth_pressures(p: &[f64], k: usize, max: usize) -> Vec<f64> {
    let n = p.len();
    let avg: Vec<f64> = (0..n).map(|i| {
        let (a, b) = (i.saturating_sub(k), (i + k + 1).min(n));
        p[a..b].iter().sum::<f64>() / (b - a) as f64
    }).collect();
    if n <= max {
        return avg;
    }
    (0..max).map(|j| avg[j * (n - 1) / (max - 1)]).collect()
}

pub fn pieces(path: &BezPath, media: &Media, fill: &Fill) -> Vec<Shape> {
    let Some(sp) = Spine::new(path) else { return vec![] };
    let stroke_piece = |p: BezPath| {
        let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
        (s.fill, s.stroke) = (fill.clone(), None);
        s
    };
    match media {
        Media::Preset { width, profile } => vec![stroke_piece(outline(&sp, |t, _| width / 2.0 * profile.at(t)))],
        Media::Pressure { width, pressures } => vec![stroke_piece(outline(&sp, |t, _| width / 2.0 * pressure_at(pressures, t).max(0.04)))],
        Media::Calligraphic { width, angle } => {
            let nib = Vec2::new(angle.to_radians().cos(), -angle.to_radians().sin());
            vec![stroke_piece(outline(&sp, |_, d| width / 2.0 * (0.12 + 0.88 * normal(d).dot(nib).abs())))]
        }
        Media::Brush { shapes, width } => {
            let area = shapes.iter().map(Shape::bbox).reduce(|a, b| a.union(b)).unwrap_or_default();
            let (bw, bh) = (area.width().max(1e-9), area.height().max(1e-9));
            let k = width / bh;
            let to = |q: Point| {
                let (p, d) = sp.at((q.x - area.x0) / bw * sp.len());
                p + normal(d) * ((area.center().y - q.y) * k)
            };
            shapes
                .iter()
                .flat_map(Shape::leaves)
                .filter(|l| l.shadow.is_none())
                .map(|mut l| {
                    if !matches!(l.geometry, Geometry::Image { .. }) {
                        l.geometry = Geometry::Path(map_points(&l.to_path(), sp.len() / 200.0, to));
                        l.transform = Affine::IDENTITY;
                    }
                    l
                })
                .collect()
        }
        Media::Sprayer { shapes, spacing, size, rotate, scatter } => {
            if shapes.is_empty() {
                return vec![];
            }
            let step = spacing.max(0.1);
            let count = ((sp.len() / step) as usize + 1).min(5000);
            let mut out = vec![];
            for i in 0..count {
                let (p, d) = sp.at(i as f64 * step);
                let src = &shapes[i % shapes.len()];
                let c = src.bbox().center();
                let turn = if *rotate { d.y.atan2(d.x) } else { 0.0 };
                let off = normal(d) * (jitter(i as u64) - 0.5) * 2.0 * *scatter * src.bbox().height().max(src.bbox().width()) * *size;
                let place = Affine::translate((p + off).to_vec2()) * Affine::rotate(turn) * Affine::scale(size.max(0.01)) * Affine::translate(-c.to_vec2());
                let mut copy = src.clone();
                copy.transform = place * copy.transform;
                out.extend(copy.leaves());
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use kurbo::Shape as _;

    fn line() -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        p
    }

    #[test]
    fn strokes_brushes_and_sprays() {
        let ink = Fill::Solid(Color::BLACK);
        let even = pieces(&line(), &Media::Preset { width: 10.0, profile: Profile::Constant }, &ink);
        let b = even[0].bbox();
        assert!((b.height() - 10.0).abs() < 1e-6 && (b.width() - 100.0).abs() < 1e-6, "{b:?}");
        let taper = pieces(&line(), &Media::Preset { width: 10.0, profile: Profile::Taper }, &ink)[0].to_path();
        assert!(!taper.contains(Point::new(1.0, 4.0)) && taper.contains(Point::new(50.0, 4.0)), "thin ends, full middle");
        // A nib at 0 degrees: a horizontal stroke runs along it and is thin.
        let cal = pieces(&line(), &Media::Calligraphic { width: 10.0, angle: 0.0 }, &ink)[0].bbox();
        assert!(cal.height() < 2.0, "{cal:?}");
        // A brush: a 20 x 10 rectangle stretched along 100 units, 6 across.
        let mut r = Shape::new(Geometry::Rect { w: 20.0, h: 10.0, radius: 0.0 }, Affine::translate((5.0, 5.0)));
        r.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let br = pieces(&line(), &Media::Brush { shapes: vec![r.clone()], width: 6.0 }, &ink);
        let bb = br[0].bbox();
        assert!((bb.width() - 100.0).abs() < 1e-6 && (bb.height() - 6.0).abs() < 1e-6, "{bb:?}");
        assert_eq!(br[0].fill, r.fill);
        // A sprayer: one copy every 25 units (0, 25, 50, 75, 100), centred on the curve.
        let spray = pieces(&line(), &Media::Sprayer { shapes: vec![r], spacing: 25.0, size: 0.5, rotate: true, scatter: 0.0 }, &ink);
        assert_eq!(spray.len(), 5);
        assert!((spray[2].bbox().center() - Point::new(50.0, 0.0)).hypot() < 1e-6);
        assert!((spray[2].bbox().width() - 10.0).abs() < 1e-6);
    }
}

#[cfg(test)]
mod pressure_tests {
    use super::*;

    #[test]
    fn pressure_sets_the_width_along_the_stroke() {
        assert!((pressure_at(&[0.2, 1.0], 0.5) - 0.6).abs() < 1e-12);
        assert_eq!(smooth_pressures(&[0.0, 1.0, 0.0], 1, 10), vec![0.5, 1.0 / 3.0, 0.5]);
        assert_eq!(smooth_pressures(&vec![0.5; 100], 2, 5).len(), 5);
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        let out = pieces(&p, &Media::Pressure { width: 10.0, pressures: vec![0.1, 1.0] }, &Fill::None);
        let b = kurbo::Shape::bounding_box(&out[0].to_path());
        // Full width (10) only at the heavy end.
        assert!((b.height() - 10.0).abs() < 0.6, "{b:?}");
        let thin_end = out[0].to_path().segments().filter(|s| kurbo::ParamCurve::start(s).x < 1.0).map(|s| kurbo::ParamCurve::start(&s).y.abs()).fold(0.0, f64::max);
        assert!(thin_end < 1.0, "{thin_end}");
    }
}

