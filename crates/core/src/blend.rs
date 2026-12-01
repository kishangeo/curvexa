//! Blends: in-between objects that morph one object's outline, colours,
//! outline and transparency into another's.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Fill, Geometry, Shape, Stroke};
use serde::{Deserialize, Serialize};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, ParamCurveArclen, PathEl, Point, QuadBez, Shape as _};

/// One subpath as cubic segments.
pub(crate) struct Sub {
    pub segs: Vec<CubicBez>,
    pub closed: bool,
}

/// Subpaths of `p` as cubic segments (empty ones dropped).
pub(crate) fn subpaths(p: &BezPath) -> Vec<Sub> {
    let mut out: Vec<Sub> = vec![];
    let (mut start, mut last) = (Point::ORIGIN, Point::ORIGIN);
    let line = |a: Point, b: Point| CubicBez::new(a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b);
    for el in p.elements() {
        if !matches!(el, PathEl::MoveTo(_)) && out.is_empty() {
            out.push(Sub { segs: vec![], closed: false });
        }
        match *el {
            PathEl::MoveTo(q) => {
                out.push(Sub { segs: vec![], closed: false });
                (start, last) = (q, q);
            }
            PathEl::LineTo(q) => {
                out.last_mut().unwrap().segs.push(line(last, q));
                last = q;
            }
            PathEl::QuadTo(a, q) => {
                out.last_mut().unwrap().segs.push(QuadBez::new(last, a, q).raise());
                last = q;
            }
            PathEl::CurveTo(a, b, q) => {
                out.last_mut().unwrap().segs.push(CubicBez::new(last, a, b, q));
                last = q;
            }
            PathEl::ClosePath => {
                let s = out.last_mut().unwrap();
                if (last - start).hypot() > 1e-9 {
                    s.segs.push(line(last, start));
                }
                s.closed = true;
                last = start;
            }
        }
    }
    out.retain(|s| !s.segs.is_empty());
    out
}

/// Splits the longest segments until there are `n`.
fn equalize(segs: &mut Vec<CubicBez>, n: usize) {
    while segs.len() < n {
        let (i, _) = segs.iter().enumerate().map(|(i, s)| (i, s.arclen(0.1))).fold((0, -1.0), |a, b| if b.1 > a.1 { b } else { a });
        let (a, b) = segs[i].subdivide();
        segs.splice(i..=i, [a, b]);
    }
}

fn reversed(segs: &[CubicBez]) -> Vec<CubicBez> {
    segs.iter().rev().map(|c| CubicBez::new(c.p3, c.p2, c.p1, c.p0)).collect()
}

/// Turns closed `b` (same length as `a`) to start and run where it best matches `a`.
fn align(a: &[CubicBez], b: Vec<CubicBez>) -> Vec<CubicBez> {
    let n = b.len();
    let cost = |c: &[CubicBez], k: usize| (0..n).map(|i| (a[i].p0 - c[(i + k) % n].p0).hypot2()).sum::<f64>();
    let back = reversed(&b);
    let (mut best, mut rev, mut shift) = (f64::INFINITY, false, 0);
    for (r, c) in [(false, &b), (true, &back)] {
        for k in 0..n {
            let v = cost(c, k);
            if v < best {
                (best, rev, shift) = (v, r, k);
            }
        }
    }
    let mut c = if rev { back } else { b };
    c.rotate_left(shift);
    c
}

/// Paired segments of two outlines, ready to be interpolated.
pub struct Morph(Vec<(Vec<CubicBez>, Vec<CubicBez>, bool)>);

impl Morph {
    // Limitation: subpaths pair up in path order and extra ones grow from (or shrink to) the other
    // outline's centre; CorelDRAW's "map nodes" for choosing pairs by hand is not there yet.
    pub fn new(a: &BezPath, b: &BezPath) -> Morph {
        Morph::mapped(a, b, None)
    }

    /// As [`Morph::new`], but with `map` = (shift, reverse) the end outline's
    /// nodes are paired by hand: run backwards if `reverse`, then started `shift`
    /// nodes along (CorelDRAW's "map nodes"), instead of the best automatic fit.
    pub fn mapped(a: &BezPath, b: &BezPath, map: Option<(usize, bool)>) -> Morph {
        let (mut sa, mut sb) = (subpaths(a), subpaths(b));
        let dot = |at: Point, closed| Sub { segs: vec![CubicBez::new(at, at, at, at)], closed };
        let centre = |p: &BezPath| p.bounding_box().center();
        while sa.len() < sb.len() {
            sa.push(dot(centre(a), sb[sa.len()].closed));
        }
        while sb.len() < sa.len() {
            sb.push(dot(centre(b), sa[sb.len()].closed));
        }
        let pairs = sa
            .into_iter()
            .zip(sb)
            .map(|(mut x, mut y)| {
                let n = x.segs.len().max(y.segs.len());
                equalize(&mut x.segs, n);
                equalize(&mut y.segs, n);
                let closed = x.closed && y.closed;
                let y = match (closed, map) {
                    (true, Some((shift, rev))) => {
                        let mut y = if rev { reversed(&y.segs) } else { y.segs };
                        let n = y.len().max(1);
                        y.rotate_left(shift % n);
                        y
                    }
                    (true, None) => align(&x.segs, y.segs),
                    _ => y.segs,
                };
                (x.segs, y, closed)
            })
            .collect();
        Morph(pairs)
    }

    /// The outline `t` of the way from the first to the second (0..=1).
    pub fn at(&self, t: f64) -> BezPath {
        let mut p = BezPath::new();
        for (a, b, closed) in &self.0 {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                if i == 0 {
                    p.move_to(x.p0.lerp(y.p0, t));
                }
                p.curve_to(x.p1.lerp(y.p1, t), x.p2.lerp(y.p2, t), x.p3.lerp(y.p3, t));
            }
            if *closed {
                p.close_path();
            }
        }
        p
    }
}

/// Spacing of the steps: 0 = even; positive bunches them toward the start object,
/// negative toward the end (-1..=1).
pub fn ease(t: f64, accel: f64) -> f64 {
    t.powf(4f64.powf(accel.clamp(-1.0, 1.0)))
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Direct colour blend: in CMYK when both are CMYK (or spot), as a tint when
/// both are the same spot ink, otherwise in RGB.
pub fn mix(a: Color, b: Color, t: f64) -> Color {
    match (a, b) {
        (Color::Spot { ink: i, tint: ta, c, m, y, k }, Color::Spot { ink: j, tint: tb, .. }) if i == j => Color::Spot { ink: i, tint: lerp(ta, tb, t), c, m, y, k },
        (Color::Rgb { .. }, _) | (_, Color::Rgb { .. }) => {
            let ([r0, g0, b0], [r1, g1, b1]) = (a.to_rgb(), b.to_rgb());
            Color::Rgb { r: lerp(r0, r1, t), g: lerp(g0, g1, t), b: lerp(b0, b1, t) }
        }
        _ => match (a.process(), b.process()) {
            (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c1, m: m1, y: y1, k: k1 }) => Color::Cmyk { c: lerp(c, c1, t), m: lerp(m, m1, t), y: lerp(y, y1, t), k: lerp(k, k1, t) },
            _ => unreachable!("process colours are CMYK here"),
        },
    }
}

pub(crate) fn mix_fill(a: &Fill, b: &Fill, t: f64) -> Fill {
    mix_fill_hue(a, b, t, Hue::Direct)
}

fn mix_fill_hue(a: &Fill, b: &Fill, t: f64, hue: Hue) -> Fill {
    let mix = |x, y, t| mix_hue(x, y, t, hue);
    let ends = |f: &Fill| match f {
        Fill::Solid(c) => Some((*c, *c, None)),
        Fill::Linear { start, end, angle } => Some((*start, *end, Some(*angle))),
        Fill::Fountain(f) => Some((f.color(0.0), f.color(1.0), Some(f.angle))),
        Fill::None | Fill::Pattern(_) | Fill::Texture(_) | Fill::Mesh(_) => None,
    };
    match (ends(a), ends(b)) {
        (Some((s0, _, None)), Some((s1, _, None))) => Fill::Solid(mix(s0, s1, t)),
        (Some((s0, e0, a0)), Some((s1, e1, a1))) => {
            let (a0, a1) = (a0.or(a1).unwrap_or(0.0), a1.or(a0).unwrap_or(0.0));
            Fill::Linear { start: mix(s0, s1, t), end: mix(e0, e1, t), angle: lerp(a0, a1, t) }
        }
        // Fill against no fill: the nearer end's fill.
        _ => if t < 0.5 { a.clone() } else { b.clone() },
    }
}

fn mix_stroke(a: &Option<Stroke>, b: &Option<Stroke>, t: f64, hue: Hue) -> Option<Stroke> {
    match (a, b) {
        (Some(x), Some(y)) => Some(Stroke { color: mix_hue(x.color, y.color, t, hue), width: lerp(x.width, y.width, t), ..if t < 0.5 { x.clone() } else { y.clone() } }),
        // An outline against none thins away to nothing.
        (Some(x), None) => Some(Stroke { width: x.width * (1.0 - t), ..x.clone() }).filter(|s| s.width > 1e-3),
        (None, Some(y)) => Some(Stroke { width: y.width * t, ..y.clone() }).filter(|s| s.width > 1e-3),
        (None, None) => None,
    }
}

/// Which way round the colour wheel a blend's colours travel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hue {
    /// Straight across (no detour through other hues).
    #[default]
    Direct,
    Clockwise,
    CounterClockwise,
}

fn hsv(c: Color) -> [f64; 3] {
    let [r, g, b] = c.to_rgb();
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d < 1e-12 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    [h, if max < 1e-12 { 0.0 } else { d / max }, max]
}

fn from_hsv([h, s, v]: [f64; 3]) -> Color {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    Color::Rgb { r: r + m, g: g + m, b: b + m }
}

/// Colour blend going `hue` way round the colour wheel (in RGB/HSV for the round trips).
pub fn mix_hue(a: Color, b: Color, t: f64, hue: Hue) -> Color {
    if hue == Hue::Direct {
        return mix(a, b, t);
    }
    let (x, y) = (hsv(a), hsv(b));
    let mut dh = (y[0] - x[0]).rem_euclid(360.0); // clockwise: hue increasing
    if hue == Hue::CounterClockwise {
        dh -= 360.0;
    }
    from_hsv([x[0] + dh * t, lerp(x[1], y[1], t), lerp(x[2], y[2], t)])
}

/// The finer settings of a blend.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Options {
    /// Each step turned this much more than the last, degrees in all (spread over the steps).
    #[serde(default, skip_serializing_if = "crate::text::is_zero")]
    pub rotate: f64,
    #[serde(default)]
    pub hue: Hue,
    /// Blend along this path (the blend's local space): the objects sit along it end to end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<BezPath>,
    /// Map nodes by hand: (shift, reverse) of the end object's nodes; None = automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_nodes: Option<(usize, bool)>,
}

/// Everything a blend draws, back to front: the start object, the steps, the end object.
// Limitation: subpaths pair up in path order; node mapping (shift/reverse) applies to every pair.
pub fn layout(start: &Shape, end: &Shape, n: u32, accel: f64, color_accel: f64, opts: &Options) -> Vec<Shape> {
    let mid = steps(start, end, n, accel, color_accel, opts);
    let mut all: Vec<Shape> = std::iter::once(start.clone()).chain(mid).chain([end.clone()]).collect();
    if let Some(spine) = opts.path.as_ref().and_then(crate::media::Spine::new) {
        // Centre each object on the path, start at its beginning, end at its end,
        // steps spaced as the blend's acceleration spaces them.
        let last = all.len() - 1;
        for (i, s) in all.iter_mut().enumerate() {
            let t = if i == 0 || i == last { i as f64 / last as f64 } else { ease(i as f64 / last as f64, accel) };
            let (p, _) = spine.at(t * spine.len());
            s.transform = Affine::translate(p - s.bbox().center()) * s.transform;
        }
    }
    all
}

/// The look a blend takes from a control object: its first drawable piece.
pub(crate) fn style(s: &Shape) -> Shape {
    s.leaves().into_iter().find(|l| l.shadow.is_none()).unwrap_or_else(|| s.clone())
}

/// The in-between objects of a blend from `start` to `end`, in the blend's local space.
pub fn steps(start: &Shape, end: &Shape, steps: u32, accel: f64, color_accel: f64, opts: &Options) -> Vec<Shape> {
    let morph = Morph::mapped(&start.to_path(), &end.to_path(), opts.map_nodes);
    let (a, b) = (style(start), style(end));
    (1..=steps)
        .map(|i| {
            let t = i as f64 / (steps + 1) as f64;
            let (to, tc) = (ease(t, accel), ease(t, color_accel));
            let path = morph.at(to);
            let turn = Affine::rotate_about((opts.rotate * t).to_radians(), path.bounding_box().center());
            let mut s = Shape::new(Geometry::Path(turn * path), Affine::IDENTITY);
            s.fill = mix_fill_hue(&a.fill, &b.fill, tc, opts.hue);
            s.stroke = mix_stroke(&a.stroke, &b.stroke, tc, opts.hue);
            s.opacity = lerp(a.opacity, b.opacity, tc);
            (s.even_odd, s.blend) = (a.even_odd, a.blend);
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Rect;

    #[test]
    fn square_morphs_into_circle() {
        let square = Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        let circle = kurbo::Circle::new((350.0, 50.0), 50.0).to_path(0.1);
        let m = Morph::new(&square, &circle);
        assert!((m.at(0.0).bounding_box().x0).abs() < 1e-6);
        let half = m.at(0.5).bounding_box();
        assert!((half.center().x - 200.0).abs() < 1.0 && half.width() > 95.0, "{half:?}");
        assert!((m.at(1.0).bounding_box().center().x - 350.0).abs() < 1e-6);
        // A ring (two subpaths) into a disc: the hole shrinks to the disc's centre.
        let mut ring = circle.clone();
        ring.extend(kurbo::Circle::new((350.0, 50.0), 20.0).to_path(0.1));
        assert_eq!(subpaths(&Morph::new(&ring, &square).at(0.5)).len(), 2);
    }

    #[test]
    fn hue_rotation_and_paths() {
        let (red, blue) = (Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 });
        // Red (0) to blue (240): clockwise passes green (120), the other way magenta (300).
        let cw = mix_hue(red, blue, 0.5, Hue::Clockwise).to_rgb();
        let ccw = mix_hue(red, blue, 0.5, Hue::CounterClockwise).to_rgb();
        assert!(cw[1] > 0.99 && cw[0] < 0.01, "{cw:?}");
        assert!(ccw[0] > 0.99 && ccw[2] > 0.99 && ccw[1] < 0.01, "{ccw:?}");
        let mut a = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY);
        a.stroke = Some(Stroke::solid(red, 2.0));
        let mut b = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((100.0, 0.0)));
        b.stroke = None;
        let mut path = BezPath::new();
        path.move_to((0.0, 200.0));
        path.line_to((300.0, 200.0));
        let opts = Options { rotate: 90.0, hue: Hue::Direct, path: Some(path), map_nodes: None };
        // Mapping nodes by hand changes which nodes meet: a half-turned square twists.
        let sq = kurbo::Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
        let auto = Morph::new(&sq, &sq).at(0.5);
        let twisted = Morph::mapped(&sq, &sq, Some((2, false))).at(0.5);
        assert!(twisted.bounding_box().width() < auto.bounding_box().width() - 1.0, "{:?}", twisted.bounding_box());
        let all = layout(&a, &b, 1, 0.0, 0.0, &opts);
        assert_eq!(all.len(), 3);
        assert!((all[0].bbox().center() - kurbo::Point::new(0.0, 200.0)).hypot() < 1e-6, "start at the path's start");
        assert!((all[2].bbox().center() - kurbo::Point::new(300.0, 200.0)).hypot() < 1e-6, "end at its end");
        assert!((all[1].bbox().center() - kurbo::Point::new(150.0, 200.0)).hypot() < 1e-6);
        assert!((all[1].stroke.as_ref().unwrap().width - 1.0).abs() < 1e-9, "the outline thins away");
    }

    #[test]
    fn colours_and_spacing() {
        assert_eq!(mix(Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(1.0, 0.0, 0.0, 0.0), 0.5), Color::cmyk(0.5, 0.0, 0.0, 0.5));
        assert_eq!(mix(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }, 0.5), Color::Rgb { r: 0.5, g: 0.0, b: 0.5 });
        assert_eq!(ease(0.5, 0.0), 0.5);
        assert!(ease(0.5, 1.0) < 0.1 && ease(0.5, -1.0) > 0.8);
        let mut a = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY);
        a.fill = Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let mut b = Shape::new(Geometry::Ellipse { rx: 5.0, ry: 5.0 }, Affine::translate((100.0, 5.0)));
        b.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let mid = steps(&a, &b, 3, 0.0, 0.0, &Options::default());
        assert_eq!(mid.len(), 3);
        assert_eq!(mid[1].fill, Fill::Solid(Color::cmyk(0.5, 0.0, 0.0, 0.5)));
        assert!((mid[1].bbox().center().x - 52.5).abs() < 0.5, "{:?}", mid[1].bbox());
    }
}
