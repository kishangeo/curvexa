//! Smooth curves through many points: Schneider's method ("An Algorithm for Automatically
//! Fitting Digitized Curves", Graphics Gems, 1990).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! kurbo's own simplifier takes nearly every joint of a drawn line for a corner, and now and
//! then sends a handle thousands of points away.

use kurbo::{BezPath, CubicBez, ParamCurve, ParamCurveDeriv, ParamCurveNearest, PathEl, Point, Vec2};

/// A turn sharper than this (radians) stays a corner.
const CORNER: f64 = 0.6;

/// `path` redrawn with few curves, staying within `tol` of it; corners and straight lines are kept.
pub fn curves(path: impl IntoIterator<Item = PathEl>, tol: f64) -> BezPath {
    let tol = tol.max(1e-3);
    let mut out = BezPath::new();
    let mut pts: Vec<Point> = vec![];
    kurbo::flatten(path, tol * 0.25, |el| match el {
        PathEl::MoveTo(p) => {
            subpath(&std::mem::replace(&mut pts, vec![p]), false, tol, &mut out);
        }
        PathEl::LineTo(p) => {
            let Some(&last) = pts.last() else { return };
            let len = (p - last).hypot();
            if len > 1e-9 {
                // Points along long lines, so that a curve cannot bulge between their ends unseen.
                let n = if len > 4.0 * tol { 4 } else { 1 };
                pts.extend((1..n).map(|k| last.lerp(p, k as f64 / n as f64)));
                pts.push(p);
            }
        }
        PathEl::ClosePath => {
            let start = pts.first().copied();
            subpath(&std::mem::take(&mut pts), true, tol, &mut out);
            pts.extend(start);
        }
        _ => {}
    });
    subpath(&pts, false, tol, &mut out);
    out
}

/// How far `p` is from the line between `a` and `b`.
pub fn apart(p: Point, a: Point, b: Point) -> f64 {
    kurbo::Line::new(a, b).nearest(p, 1e-6).distance_sq.sqrt()
}

fn unit(v: Vec2) -> Vec2 {
    let l = v.hypot();
    if l > 1e-12 { v / l } else { Vec2::ZERO }
}

fn subpath(pts: &[Point], closed: bool, tol: f64, out: &mut BezPath) {
    let mut pts = pts.to_vec();
    if closed && pts.len() > 1 && (pts[0] - pts[pts.len() - 1]).hypot() < 1e-9 {
        pts.pop();
    }
    let n = pts.len();
    if n < 2 {
        return;
    }
    // Directions are taken over a short stretch, so that a hand's tremble is not a corner.
    let h = 4.0 * tol;
    let ahead = |pts: &[Point], i: usize, back: bool| {
        let step = |k: usize| match (closed, back) {
            (true, false) => (i + k) % n,
            (true, true) => (i + n - k) % n,
            (false, false) => (i + k).min(n - 1),
            (false, true) => i.saturating_sub(k),
        };
        let k = (1..n).find(|&k| (pts[step(k)] - pts[i]).hypot() >= h).unwrap_or(if closed { 1 } else { n - 1 });
        unit(pts[step(k)] - pts[i])
    };
    let mut corners: Vec<(usize, f64)> = vec![];
    for i in if closed { 0..n } else { 1..n - 1 } {
        let (a, b) = (-ahead(&pts, i, true), ahead(&pts, i, false));
        let turn = a.cross(b).atan2(a.dot(b)).abs();
        if turn > CORNER {
            match corners.last_mut() {
                // The points either side of a corner turn too: the sharpest is the corner.
                Some(c) if (pts[c.0] - pts[i]).hypot() < h => {
                    if turn > c.1 {
                        *c = (i, turn);
                    }
                }
                _ => corners.push((i, turn)),
            }
        }
    }
    let mut ends: Vec<usize> = corners.iter().map(|c| c.0).collect();
    let smooth_start = closed && ends.is_empty();
    if closed {
        // Round from a corner, if there is one, back to it.
        let first = ends.first().copied().unwrap_or(0);
        pts.rotate_left(first);
        pts.push(pts[0]);
        ends.iter_mut().for_each(|e| *e -= first);
    }
    ends.extend([0, pts.len() - 1]);
    ends.sort_unstable();
    ends.dedup();
    out.move_to(pts[0]);
    for w in ends.windows(2) {
        let run = &pts[w[0]..=w[1]];
        let (mut t0, mut t1) = (toward(run, 0, h, false), toward(run, run.len() - 1, h, true));
        if smooth_start {
            t0 = unit(t0 - t1);
            t1 = -t0;
        }
        fit(run, t0, t1, tol, out);
    }
    if closed {
        out.close_path();
    }
}

/// The direction from point `i` to the one `h` further on (or back) in `run`.
fn toward(run: &[Point], i: usize, h: f64, back: bool) -> Vec2 {
    let far = |p: &&Point| (**p - run[i]).hypot() >= h;
    let to = if back { run[..i].iter().rev().find(far).unwrap_or(&run[0]) } else { run[i + 1..].iter().find(far).unwrap_or(&run[run.len() - 1]) };
    unit(*to - run[i])
}

/// Curves through `run`, leaving along `t0` and arriving against `t1`, added to `out`.
fn fit(run: &[Point], t0: Vec2, t1: Vec2, tol: f64, out: &mut BezPath) {
    let n = run.len();
    let (a, b) = (run[0], run[n - 1]);
    let chord = b - a;
    let off = |p: &Point| apart(*p, a, b);
    if n == 2 || (run.iter().all(|p| off(p) < tol * 0.15) && t0.dot(chord) > 0.0 && t1.dot(chord) < 0.0) {
        out.line_to(b);
        return;
    }
    let split = match one(run, t0, t1, tol) {
        Ok(c) => {
            out.curve_to(c.p1, c.p2, c.p3);
            return;
        }
        Err(i) => i.clamp((n / 8).max(1), n - 1 - (n / 8).max(1)),
    };
    let h = 4.0 * tol;
    let t = unit(toward(run, split, h, false) - toward(run, split, h, true));
    let t = if t == Vec2::ZERO { unit(run[split + 1] - run[split]) } else { t };
    fit(&run[..=split], t0, -t, tol, out);
    fit(&run[split..], t, t1, tol, out);
}

/// One curve through three points or more, leaving along `t0` and arriving against `t1`, within `tol` of them all;
/// else where it was furthest off.
pub fn one(run: &[Point], t0: Vec2, t1: Vec2, tol: f64) -> Result<CubicBez, usize> {
    let n = run.len();
    let mut u = vec![0.0];
    for w in run.windows(2) {
        u.push(u[u.len() - 1] + (w[1] - w[0]).hypot());
    }
    let len = u[n - 1];
    u.iter_mut().for_each(|v| *v /= len);
    let mut split = n / 2;
    for _ in 0..5 {
        let c = cubic(run, &u, t0, t1, len);
        let (at, err) = (1..n - 1).map(|i| (i, (c.eval(u[i]) - run[i]).hypot())).max_by(|x, y| x.1.total_cmp(&y.1)).unwrap();
        // The curve must keep to the points as well: between two of them it could loop away.
        let strays = || {
            (1..n).any(|i| {
                let line = kurbo::Line::new(run[i - 1], run[i]);
                u[i] < u[i - 1] || [0.25, 0.5, 0.75].iter().any(|k| line.nearest(c.eval(u[i - 1] + (u[i] - u[i - 1]) * k), 1e-6).distance_sq > tol * tol * 1.44)
            })
        };
        if err <= tol && !strays() {
            return Ok(c);
        }
        split = at;
        if err > tol * 8.0 {
            break;
        }
        // Each point's place on the curve, nearer (Newton).
        let (d1, d2) = (c.deriv(), c.deriv().deriv());
        for i in 1..n - 1 {
            let (off, v, w) = (c.eval(u[i]) - run[i], d1.eval(u[i]).to_vec2(), d2.eval(u[i]).to_vec2());
            let slope = v.dot(v) + off.dot(w);
            if slope.abs() > 1e-12 {
                u[i] = (u[i] - off.dot(v) / slope).clamp(0.0, 1.0);
            }
        }
    }
    Err(split)
}

/// The cubic nearest `run` (least squares) with its handles along `t0` and `t1`.
fn cubic(run: &[Point], u: &[f64], t0: Vec2, t1: Vec2, len: f64) -> CubicBez {
    let (a, b) = (run[0], run[run.len() - 1]);
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (p, &t) in run.iter().zip(u) {
        let s = 1.0 - t;
        let (b0, b1, b2, b3) = (s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t);
        let (v0, v1) = (t0 * b1, t1 * b2);
        let rest = p.to_vec2() - a.to_vec2() * (b0 + b1) - b.to_vec2() * (b2 + b3);
        c00 += v0.dot(v0);
        c01 += v0.dot(v1);
        c11 += v1.dot(v1);
        x0 += v0.dot(rest);
        x1 += v1.dot(rest);
    }
    let det = c00 * c11 - c01 * c01;
    let (mut l, mut r) = ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det);
    // A handle pointing backward, or longer than the line itself, is no fit: a third of the way, then.
    let good = |v: f64| v > len * 1e-3 && v < len;
    if !(good(l) && good(r)) {
        (l, r) = ((b - a).hypot() / 3.0, (b - a).hypot() / 3.0);
    }
    CubicBez::new(a, a + t0 * l, b + t1 * r, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    /// The furthest any point of `a` is from `b`.
    fn apart(a: &BezPath, b: &BezPath) -> f64 {
        let near = |p: Point| b.segments().map(|s| s.nearest(p, 1e-6).distance_sq).fold(f64::MAX, f64::min).sqrt();
        a.segments().flat_map(|s| (0..=8).map(move |k| s.eval(k as f64 / 8.0))).map(near).fold(0.0, f64::max)
    }

    #[test]
    fn a_drawn_loop_becomes_a_few_smooth_curves() {
        let at = |i: usize, w: f64| {
            let t = i as f64 / 1000.0 * 12.0;
            Point::new(300.0 + t * 12.0 + (90.0 + w) * t.cos(), 300.0 + (120.0 + w) * (t * 1.3).sin())
        };
        let mut p = BezPath::new();
        p.move_to(at(0, 0.0));
        (1..1000).for_each(|i| p.line_to(at(i, 0.0)));
        (0..1000).rev().for_each(|i| p.line_to(at(i, 6.0)));
        p.close_path();
        for tol in [0.05, 0.2, 1.0] {
            let c = curves(p.iter(), tol);
            let (there, back) = (apart(&p, &c), apart(&c, &p));
            assert!(there < tol * 1.3 && back < tol * 1.3, "tol {tol}: {there} {back}");
            assert!(c.elements().len() < 150, "tol {tol}: {} elements", c.elements().len());
        }
    }

    #[test]
    fn curves_never_stray_from_spiky_lines() {
        let mut seed = 9u64;
        let mut r = |n: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 10_000) as f64 / 10_000.0 * n
        };
        for case in 0..400 {
            // Long needles among short steps, as a distorted brush stroke has.
            let mut p = BezPath::new();
            let mut at = Point::new(r(300.0), r(300.0));
            p.move_to(at);
            for _ in 0..30 {
                let step = if r(1.0) < 0.3 { 400.0 } else { 6.0 };
                at += Vec2::new(r(step) - step / 2.0, r(step) - step / 2.0);
                p.line_to(at);
            }
            if case % 2 == 0 {
                p.close_path();
            }
            for tol in [0.03, 0.5, 3.0] {
                let c = curves(p.iter(), tol);
                let (there, back) = (apart(&p, &c), apart(&c, &p));
                assert!(there < tol * 2.0 && back < tol * 2.0, "case {case} tol {tol}: {there} {back}");
            }
        }
    }

    #[test]
    fn corners_and_straight_lines_stay() {
        let sq = kurbo::Rect::new(0.0, 0.0, 100.0, 60.0).to_path(0.1);
        let c = curves(sq.iter(), 0.5);
        assert_eq!(c.bounding_box(), sq.bounding_box());
        assert_eq!(c.segments().filter(|s| matches!(s, kurbo::PathSeg::Line(_))).count(), 4, "{c:?}");
        // A circle: few curves, closed and smooth.
        let round = kurbo::Circle::new((50.0, 50.0), 40.0).to_path(0.001);
        let c = curves(round.iter(), 0.1);
        assert!(c.elements().len() <= 10 && apart(&c, &round) < 0.15, "{} {}", c.elements().len(), apart(&c, &round));
        // Nothing, a point, a doubled point.
        assert!(curves([], 1.0).elements().is_empty());
        assert!(curves([PathEl::MoveTo(Point::ZERO), PathEl::LineTo(Point::ZERO), PathEl::ClosePath], 1.0).elements().is_empty());
    }
}
