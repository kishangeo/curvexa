//! Shape-edit brushes (CorelDRAW's Smooth, Smear, Twirl, Attract, Repel,
//! Smudge and Roughen tools): each dab of the brush moves the nodes of a curve
//! that lie under it, more at its centre than at its rim.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use kurbo::{BezPath, CubicBez, Line, ParamCurve, PathEl, PathSeg, Point, QuadBez, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    /// Evens out bumps and corners.
    Smooth,
    /// Drags the outline along with the brush, softly.
    Smear,
    /// Turns the outline round the brush centre (anticlockwise; clockwise when `reverse`).
    Twirl,
    /// Pulls nodes towards the brush centre.
    Attract,
    /// Pushes nodes away from the brush centre.
    Repel,
    /// Drags the outline along with the brush, keeping a narrow, firm edge.
    Smudge,
    /// Makes the outline jagged.
    Roughen,
}

pub const BRUSHES: [(Brush, &str); 7] = [
    (Brush::Smooth, "Smooth"),
    (Brush::Smear, "Smear"),
    (Brush::Twirl, "Twirl"),
    (Brush::Attract, "Attract"),
    (Brush::Repel, "Repel"),
    (Brush::Smudge, "Smudge"),
    (Brush::Roughen, "Roughen"),
];

/// One touch of the brush.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dab {
    pub at: Point,
    pub radius: f64,
    /// 0..=1.
    pub strength: f64,
    /// How far the brush moved since the last dab (Smear, Smudge).
    pub moved: Vec2,
    /// Twirl clockwise instead.
    pub reverse: bool,
}

impl Dab {
    /// How strongly the brush acts at `p`: 1 at the centre fading to 0 at the rim.
    fn weight(&self, p: Point, sharp: bool) -> f64 {
        let d = (p - self.at).hypot() / self.radius.max(1e-9);
        if d >= 1.0 {
            return 0.0;
        }
        let w = (1.0 - d * d).powi(2) * self.strength.clamp(0.0, 1.0);
        if sharp { w.sqrt() * (1.0 - d).min(1.0) } else { w }
    }
}

/// `path` with segments under the brush split until short, so the brush has
/// nodes to move there.
pub fn refine(path: &BezPath, dab: &Dab) -> BezPath {
    let near = |seg: &PathSeg| {
        let b = kurbo::Shape::bounding_box(seg);
        b.inflate(dab.radius, dab.radius).contains(dab.at)
    };
    let max_len = dab.radius / 3.0;
    fn split(seg: PathSeg, max_len: f64, depth: u32, out: &mut Vec<PathSeg>) {
        let chord = (seg.end() - seg.start()).hypot();
        let len = kurbo::ParamCurveArclen::arclen(&seg, 0.1);
        if depth >= 7 || len.max(chord) <= max_len {
            out.push(seg);
            return;
        }
        split(seg.subsegment(0.0..0.5), max_len, depth + 1, out);
        split(seg.subsegment(0.5..1.0), max_len, depth + 1, out);
    }
    let mut out = BezPath::new();
    let (mut cur, mut start) = (Point::ZERO, Point::ZERO);
    for el in path.iter() {
        let seg = match el {
            PathEl::MoveTo(p) => {
                (cur, start) = (p, p);
                out.move_to(p);
                continue;
            }
            PathEl::ClosePath => {
                // An implied closing line under the brush gets nodes too.
                if (cur - start).hypot() > 1e-9 {
                    let l = PathSeg::Line(Line::new(cur, start));
                    if near(&l) {
                        let mut pieces = vec![];
                        split(l, max_len, 0, &mut pieces);
                        pieces.iter().for_each(|s| out.push(seg_el(*s)));
                    }
                }
                out.close_path();
                cur = start;
                continue;
            }
            PathEl::LineTo(p) => PathSeg::Line(Line::new(cur, p)),
            PathEl::QuadTo(a, p) => PathSeg::Quad(QuadBez::new(cur, a, p)),
            PathEl::CurveTo(a, b, p) => PathSeg::Cubic(CubicBez::new(cur, a, b, p)),
        };
        if near(&seg) {
            let mut pieces = vec![];
            split(seg, max_len, 0, &mut pieces);
            pieces.iter().for_each(|s| out.push(seg_el(*s)));
        } else {
            out.push(el);
        }
        cur = seg.end();
    }
    out
}

fn seg_el(s: PathSeg) -> PathEl {
    match s {
        PathSeg::Line(l) => PathEl::LineTo(l.p1),
        PathSeg::Quad(q) => PathEl::QuadTo(q.p1, q.p2),
        PathSeg::Cubic(c) => PathEl::CurveTo(c.p1, c.p2, c.p3),
    }
}

/// The end points of `els` in order, with their element index (for neighbours).
fn nodes(els: &[PathEl]) -> Vec<(usize, Point)> {
    els.iter().enumerate().filter_map(|(i, e)| e.end_point().map(|p| (i, p))).collect()
}

fn set_end(e: &mut PathEl, p: Point) {
    match e {
        PathEl::MoveTo(q) | PathEl::LineTo(q) | PathEl::QuadTo(_, q) | PathEl::CurveTo(_, _, q) => *q = p,
        PathEl::ClosePath => {}
    }
}

/// Applies one dab of `brush` to `path` (page space).
pub fn apply(path: &BezPath, brush: Brush, dab: &Dab) -> BezPath {
    let mut els = refine(path, dab).elements().to_vec();
    let c = dab.at;
    match brush {
        Brush::Smooth | Brush::Roughen => {
            let ns = nodes(&els);
            let mut moved: Vec<(usize, Point)> = vec![];
            for (k, &(i, p)) in ns.iter().enumerate() {
                let w = dab.weight(p, false);
                if w <= 0.0 || k == 0 || k + 1 >= ns.len() || matches!(els[ns[k + 1].0], PathEl::MoveTo(_)) || matches!(els[i], PathEl::MoveTo(_)) {
                    continue;
                }
                let (prev, next) = (ns[k - 1].1, ns[k + 1].1);
                let q = if brush == Brush::Smooth {
                    p + (prev.midpoint(next) - p) * (w * 0.5)
                } else {
                    // Alternate in and out across the line, with some variety in height.
                    let along = next - prev;
                    let normal = Vec2::new(-along.y, along.x).normalize();
                    let side = if k % 2 == 0 { 1.0 } else { -1.0 };
                    let jitter = 0.6 + 0.4 * (((i as f64) * 12.9898).sin() * 43758.5453).fract().abs();
                    p + normal * (side * dab.radius * 0.15 * w * jitter)
                };
                moved.push((i, q));
            }
            for (i, q) in moved {
                let d = q - els[i].end_point().unwrap();
                set_end(&mut els[i], q);
                // The handles either side of a node go with it.
                if let PathEl::CurveTo(_, b, _) = &mut els[i] {
                    *b += d;
                }
                if let Some(PathEl::CurveTo(a, ..)) = els.get_mut(i + 1) {
                    *a += d;
                }
            }
            if brush == Brush::Smooth {
                // Handles under the brush relax towards a straight segment.
                let mut cur = Point::ZERO;
                for e in els.iter_mut() {
                    if let PathEl::CurveTo(a, b, p) = e {
                        let (wa, wb) = (dab.weight(*a, false) * 0.5, dab.weight(*b, false) * 0.5);
                        *a = a.lerp(cur.lerp(*p, 1.0 / 3.0), wa);
                        *b = b.lerp(cur.lerp(*p, 2.0 / 3.0), wb);
                    }
                    if let Some(p) = e.end_point() {
                        cur = p;
                    }
                }
            }
        }
        _ => {
            let f = |p: Point| -> Point {
                match brush {
                    Brush::Attract => p + (c - p) * (dab.weight(p, false) * 0.3),
                    Brush::Repel => {
                        let d = p - c;
                        let dir = if d.hypot() < 1e-9 { Vec2::new(1.0, 0.0) } else { d.normalize() };
                        p + dir * (dab.radius * 0.2 * dab.weight(p, false))
                    }
                    Brush::Twirl => {
                        let a = dab.weight(p, false) * 0.35 * if dab.reverse { 1.0 } else { -1.0 };
                        let d = p - c;
                        c + Vec2::new(d.x * a.cos() - d.y * a.sin(), d.x * a.sin() + d.y * a.cos())
                    }
                    // The outline under the middle of the brush keeps up with it.
                    Brush::Smear => p + dab.moved * dab.weight(p, false).sqrt(),
                    Brush::Smudge => p + dab.moved * dab.weight(p, true),
                    Brush::Smooth | Brush::Roughen => p,
                }
            };
            for e in els.iter_mut() {
                *e = match *e {
                    PathEl::MoveTo(p) => PathEl::MoveTo(f(p)),
                    PathEl::LineTo(p) => PathEl::LineTo(f(p)),
                    PathEl::QuadTo(a, p) => PathEl::QuadTo(f(a), f(p)),
                    PathEl::CurveTo(a, b, p) => PathEl::CurveTo(f(a), f(b), f(p)),
                    PathEl::ClosePath => PathEl::ClosePath,
                };
            }
        }
    }
    BezPath::from_vec(els)
}

/// Dabs along a brush stroke, about a quarter of the radius apart.
pub fn dabs(track: &[Point], radius: f64, strength: f64, reverse: bool) -> Vec<Dab> {
    let mut out: Vec<Dab> = vec![];
    let step = (radius * 0.25).max(0.01);
    let mut last: Option<Point> = None;
    for &p in track {
        match last {
            None => {
                out.push(Dab { at: p, radius, strength, moved: Vec2::ZERO, reverse });
                last = Some(p);
            }
            Some(l) => {
                let d = p - l;
                let n = (d.hypot() / step).floor() as usize;
                for k in 1..=n {
                    let at = l + d * (k as f64 / n as f64);
                    out.push(Dab { at, radius, strength, moved: d / n as f64, reverse });
                }
                if n > 0 {
                    last = Some(p);
                }
            }
        }
    }
    // Twirl, attract and repel keep acting while the brush rests: one more dab per point held.
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    fn square() -> BezPath {
        kurbo::Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1)
    }

    fn dab(at: (f64, f64), moved: (f64, f64)) -> Dab {
        Dab { at: at.into(), radius: 20.0, strength: 1.0, moved: moved.into(), reverse: false }
    }

    #[test]
    fn refine_adds_nodes_only_under_the_brush() {
        let r = refine(&square(), &dab((50.0, 0.0), (0.0, 0.0)));
        assert!(r.elements().len() > square().elements().len() + 4);
        assert!((r.area() - square().area()).abs() < 1e-6, "same shape");
        let far = refine(&square(), &dab((500.0, 500.0), (0.0, 0.0)));
        assert_eq!(far.elements().len(), square().elements().len());
    }

    #[test]
    fn each_brush_changes_the_outline_where_it_touches() {
        let area = |p: &BezPath| p.area().abs();
        let base = area(&square());
        // Smear outwards from the top edge: the square grows upwards.
        let s = apply(&square(), Brush::Smear, &dab((50.0, 0.0), (0.0, -10.0)));
        assert!(area(&s) > base + 50.0 && s.bounding_box().y0 < -5.0, "{:?}", s.bounding_box());
        let m = apply(&square(), Brush::Smudge, &dab((50.0, 0.0), (0.0, -10.0)));
        assert!(m.bounding_box().y0 < -5.0);
        // Attract to a point outside pulls the edge out; repel from a point inside pushes it out.
        assert!(apply(&square(), Brush::Attract, &dab((50.0, -8.0), (0.0, 0.0))).bounding_box().y0 < -1.0);
        assert!(apply(&square(), Brush::Repel, &dab((50.0, 8.0), (0.0, 0.0))).bounding_box().y0 < -1.0);
        // Twirl near a corner moves it; far corners stay.
        let t = apply(&square(), Brush::Twirl, &dab((0.0, 0.0), (0.0, 0.0)));
        assert!((t.bounding_box().x1 - 100.0).abs() < 1e-6);
        let refined = refine(&square(), &dab((0.0, 0.0), (0.0, 0.0)));
        let moved = refined.elements().iter().zip(t.elements()).filter_map(|(a, b)| Some((a.end_point()? - b.end_point()?).hypot())).fold(0.0, f64::max);
        assert!(moved > 1.0, "{moved}");
        // Roughen makes the edge jagged; smooth then takes most of it away again.
        let r = apply(&square(), Brush::Roughen, &dab((50.0, 0.0), (0.0, 0.0)));
        let wobble = |p: &BezPath| p.elements().iter().filter_map(|e| e.end_point()).filter(|q| q.x > 35.0 && q.x < 65.0).map(|q| q.y.abs()).fold(0.0, f64::max);
        assert!(wobble(&r) > 1.0, "{}", wobble(&r));
        let sm = apply(&r, Brush::Smooth, &dab((50.0, 0.0), (0.0, 0.0)));
        assert!(wobble(&sm) < wobble(&r));
        // Smoothing a corner rounds it off.
        let c = apply(&square(), Brush::Smooth, &dab((100.0, 100.0), (0.0, 0.0)));
        assert!(!c.contains(Point::new(99.0, 99.0)), "corner cut");
    }

    #[test]
    fn dabs_are_spaced_along_the_stroke() {
        let d = dabs(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.5, 0.0)], 8.0, 0.5, false);
        assert_eq!(d.len(), 6);
        assert!((d[1].moved.x - 2.0).abs() < 1e-9);
        assert!(d.iter().all(|x| x.strength == 0.5));
    }
}
