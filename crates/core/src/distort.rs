//! Distortions, as CorelDRAW's Distort tool makes them: push and pull,
//! zipper and twister, all about a centre point.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::blend::subpaths;
use crate::envelope::map_points;
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, ParamCurveDeriv, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Distortion {
    /// Control points move away from the centre (pull, positive: puffy
    /// petals) or toward it (push, negative: spikes); nodes stay. -200..=200 %.
    PushPull { amplitude: f64 },
    /// Zigzags along the outline: `frequency` per segment, `amplitude` in %
    /// of half the object's smaller side, optionally smooth waves and random heights.
    /// `local`: the teeth shrink away from the centre.
    Zipper {
        amplitude: f64,
        frequency: u32,
        smooth: bool,
        random: bool,
        #[serde(default)]
        local: bool,
    },
    /// Turns the object about the centre, more the further out (degrees, positive clockwise).
    Twister { angle: f64 },
}

impl Distortion {
    pub fn name(&self) -> &'static str {
        match self {
            Distortion::PushPull { .. } => "Push and Pull",
            Distortion::Zipper { .. } => "Zipper",
            Distortion::Twister { .. } => "Twister",
        }
    }
}

/// `path` distorted about `centre`; `frame` is the undistorted object's bounding box.
pub fn apply(path: &BezPath, centre: Point, d: &Distortion, frame: Rect) -> BezPath {
    match *d {
        Distortion::PushPull { amplitude } => push_pull(path, centre, amplitude / 100.0),
        Distortion::Zipper { amplitude, frequency, smooth, random, local } => {
            let reach = [frame.origin(), Point::new(frame.x1, frame.y0), Point::new(frame.x1, frame.y1), Point::new(frame.x0, frame.y1)]
                .iter()
                .map(|c| (*c - centre).hypot())
                .fold(1e-9, f64::max);
            let near = |p: Point| if local { (1.0 - (p - centre).hypot() / reach).max(0.0) } else { 1.0 };
            zipper(path, frame.width().min(frame.height()) * 0.5 * amplitude / 100.0, frequency.max(1), smooth, random, near)
        }
        Distortion::Twister { angle } => {
            let reach = [frame.origin(), Point::new(frame.x1, frame.y0), Point::new(frame.x1, frame.y1), Point::new(frame.x0, frame.y1)]
                .iter()
                .map(|c| (*c - centre).hypot())
                .fold(1e-9, f64::max);
            let turn = angle.to_radians();
            map_points(path, reach / 24.0, |p| Affine::rotate_about(turn * (p - centre).hypot() / reach, centre) * p)
        }
    }
}

fn push_pull(path: &BezPath, c: Point, k: f64) -> BezPath {
    let out_from = |p: Point| c + (p - c) * (1.0 + k);
    let mut out = BezPath::new();
    for sub in subpaths(path) {
        out.move_to(sub.segs[0].p0);
        for s in &sub.segs {
            out.curve_to(out_from(s.p1), out_from(s.p2), s.p3);
        }
        if sub.closed {
            out.close_path();
        }
    }
    out
}

/// A repeatable 0.35..=1 "random" height for zigzag `i`.
fn jitter(i: usize) -> f64 {
    let h = (i as u64 ^ 0x9E37_79B9).wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
    0.35 + 0.65 * (h % 1000) as f64 / 999.0
}

fn normal(c: &CubicBez, t: f64) -> Vec2 {
    let d = c.deriv().eval(t).to_vec2();
    let d = if d.hypot() < 1e-12 { c.p3 - c.p0 } else { d };
    let n = Vec2::new(d.y, -d.x);
    if n.hypot() < 1e-12 { Vec2::ZERO } else { n / n.hypot() }
}

fn zipper(path: &BezPath, amp: f64, n: u32, smooth: bool, random: bool, near: impl Fn(Point) -> f64) -> BezPath {
    let mut out = BezPath::new();
    for sub in subpaths(path) {
        let mut pts: Vec<Point> = vec![];
        for seg in &sub.segs {
            for k in 0..n {
                let t = k as f64 / n as f64;
                let i = pts.len();
                let at = seg.eval(t);
                let h = if i % 2 == 1 { amp * near(at) * if random { jitter(i) } else { 1.0 } } else { 0.0 };
                pts.push(at + normal(seg, t) * h);
            }
        }
        if !sub.closed {
            pts.push(sub.segs.last().unwrap().p3);
        }
        let m = pts.len();
        out.move_to(pts[0]);
        let ends = if sub.closed { m } else { m - 1 };
        for i in 0..ends {
            let at = |j: isize| pts[if sub.closed { j.rem_euclid(m as isize) as usize } else { j.clamp(0, m as isize - 1) as usize }];
            let (p0, p1) = (at(i as isize), at(i as isize + 1));
            if smooth {
                // Catmull-Rom through the zigzag points.
                let (pm, p2) = (at(i as isize - 1), at(i as isize + 2));
                out.curve_to(p0 + (p1 - pm) / 6.0, p1 - (p2 - p0) / 6.0, p1);
            } else {
                out.line_to(p1);
            }
        }
        if sub.closed {
            out.close_path();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    #[test]
    fn distortions() {
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        let sq = r.to_path(0.1);
        let c = r.center();
        // Pull: sides bulge out, corners stay.
        let pulled = apply(&sq, c, &Distortion::PushPull { amplitude: 100.0 }, r).bounding_box();
        assert!(pulled.x0 < -10.0 && pulled.x1 > 110.0, "{pulled:?}");
        let pushed = apply(&sq, c, &Distortion::PushPull { amplitude: -100.0 }, r);
        assert!(pushed.bounding_box().width() <= 100.0 + 1e-9 && pushed.area().abs() < sq.area().abs());
        // Zipper: 4 sides x 5 points, teeth half the amplitude's reach out.
        let z = apply(&sq, c, &Distortion::Zipper { amplitude: 20.0, frequency: 5, smooth: false, random: false, local: false }, r);
        assert_eq!(z.elements().len(), 1 + 20 + 1);
        assert!((z.bounding_box().x0 + 10.0).abs() < 1e-6, "{:?}", z.bounding_box());
        let smooth = apply(&sq, c, &Distortion::Zipper { amplitude: 20.0, frequency: 5, smooth: true, random: true, local: false }, r);
        // Local: teeth at the far corners shrink to nothing.
        let local = apply(&sq, c, &Distortion::Zipper { amplitude: 20.0, frequency: 5, smooth: false, random: false, local: true }, r).bounding_box();
        assert!(local.x0 > -10.0 + 1.0, "{local:?}");
        assert!(smooth.bounding_box().x0 < -2.0);
        // Twister: the centre stays, a corner turns by the full angle.
        let tw = apply(&sq, c, &Distortion::Twister { angle: 90.0 }, r);
        let corner = tw.elements()[0].end_point().unwrap();
        assert!((corner - Point::new(100.0, 0.0)).hypot() < 1e-6, "{corner:?}");
    }
}
