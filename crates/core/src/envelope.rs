//! Envelopes: an object warped to fill a four-sided shape whose sides are
//! Bézier curves (a Coons patch over the object's bounding box).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::blend::subpaths;
use kurbo::{BezPath, CubicBez, ParamCurve, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

/// The four sides as cubic control points: top (left to right), right (top
/// to bottom), bottom (left to right), left (top to bottom).
pub type Sides = [[Point; 4]; 4];
pub const TOP: usize = 0;
pub const RIGHT: usize = 1;
pub const BOTTOM: usize = 2;
pub const LEFT: usize = 3;

/// Corner handles (top-left, top-right, bottom-right, bottom-left) as the side ends they join.
const CORNERS: [[(usize, usize); 2]; 4] = [[(TOP, 0), (LEFT, 0)], [(TOP, 3), (RIGHT, 0)], [(RIGHT, 3), (BOTTOM, 3)], [(BOTTOM, 0), (LEFT, 3)]];

/// Straight sides around `r`: the envelope that leaves an object as it is.
pub fn rect_sides(r: Rect) -> Sides {
    let (tl, tr, br, bl) = (Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1));
    let line = |a: Point, b: Point| [a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b];
    [line(tl, tr), line(tr, br), line(bl, br), line(tl, bl)]
}

fn cubic(s: &[Point; 4]) -> CubicBez {
    CubicBez::new(s[0], s[1], s[2], s[3])
}

/// The point at (u, v) of the patch, both 0..=1, (0, 0) at the top-left corner.
pub fn map(s: &Sides, u: f64, v: f64) -> Point {
    let (t, b) = (cubic(&s[TOP]).eval(u).to_vec2(), cubic(&s[BOTTOM]).eval(u).to_vec2());
    let (l, r) = (cubic(&s[LEFT]).eval(v).to_vec2(), cubic(&s[RIGHT]).eval(v).to_vec2());
    let [p00, p10, p11, p01] = [s[TOP][0], s[TOP][3], s[RIGHT][3], s[BOTTOM][0]].map(|p| p.to_vec2());
    let corners = p00 * ((1.0 - u) * (1.0 - v)) + p10 * (u * (1.0 - v)) + p01 * ((1.0 - u) * v) + p11 * (u * v);
    (t * (1.0 - v) + b * v + l * (1.0 - u) + r * u - corners).to_point()
}

/// How an object is fitted into its envelope (CorelDRAW's mapping modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mapping {
    /// Follows all four sides (a Coons patch).
    #[default]
    Original,
    /// Follows only the corners: a smoother, gentler fit.
    Putty,
    /// Follows the top and bottom sides; each column runs straight between them.
    Horizontal,
    /// Follows the left and right sides; each row runs straight between them.
    Vertical,
}

pub const MAPPINGS: [(Mapping, &str); 4] = [(Mapping::Original, "Original"), (Mapping::Putty, "Putty"), (Mapping::Horizontal, "Horizontal"), (Mapping::Vertical, "Vertical")];

/// The point at (u, v) for `mapping`.
pub fn map_with(s: &Sides, u: f64, v: f64, mapping: Mapping) -> Point {
    match mapping {
        Mapping::Original => map(s, u, v),
        Mapping::Putty => {
            let [p00, p10, p11, p01] = [s[TOP][0], s[TOP][3], s[RIGHT][3], s[BOTTOM][0]];
            p00.lerp(p10, u).lerp(p01.lerp(p11, u), v)
        }
        Mapping::Horizontal => cubic(&s[TOP]).eval(u).lerp(cubic(&s[BOTTOM]).eval(u), v),
        Mapping::Vertical => cubic(&s[LEFT]).eval(v).lerp(cubic(&s[RIGHT]).eval(v), u),
    }
}

/// `path` warped from `frame` into the envelope. Segments are split until
/// small so the curved mapping stays smooth.
pub fn warp(path: &BezPath, frame: Rect, s: &Sides, mapping: Mapping) -> BezPath {
    let (w, h) = (frame.width().max(1e-9), frame.height().max(1e-9));
    map_points(path, w.max(h) / 24.0, |p| map_with(s, (p.x - frame.x0) / w, (p.y - frame.y0) / h, mapping))
}

/// `path` with every point moved by `to`, segments first split until no
/// longer than `small` so a curved mapping stays smooth.
pub fn map_points(path: &BezPath, small: f64, to: impl Fn(Point) -> Point) -> BezPath {
    // Never into more than some thousand pieces: a lens or frame may have no size.
    let all = path.control_box();
    let small = small.max(all.width().max(all.height()) / 2000.0);
    let mut out = BezPath::new();
    for sub in subpaths(path) {
        out.move_to(to(sub.segs[0].p0));
        let mut stack: Vec<CubicBez> = sub.segs.into_iter().rev().collect();
        while let Some(c) = stack.pop() {
            let size = [c.p1, c.p2, c.p3].iter().map(|q| (*q - c.p0).hypot()).fold(0.0, f64::max);
            if size > small {
                let (a, b) = c.subdivide();
                stack.extend([b, a]);
            } else {
                out.curve_to(to(c.p1), to(c.p2), to(c.p3));
            }
        }
        if sub.closed {
            out.close_path();
        }
    }
    out
}

/// How the envelope's handles may move (CorelDRAW's envelope modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Corners only; the sides stay straight lines.
    Straight,
    /// Corners, and side middles that bend a side into one arc.
    #[default]
    SingleArc,
    /// Corners, and quarter points that bend a side into an S (two arcs).
    DoubleArc,
    /// Corners, side middles and every control point.
    Free,
}

/// Handles by index: 0-3 corners, 4-11 control points (two per side, in
/// side order), 12-15 side midpoints, 16-19 side quarter points.
fn handle_at(s: &Sides, h: usize) -> Point {
    match h {
        0..4 => s[CORNERS[h][0].0][CORNERS[h][0].1],
        4..12 => s[(h - 4) / 2][1 + (h - 4) % 2],
        12..16 => cubic(&s[h - 12]).eval(0.5),
        _ => cubic(&s[h - 16]).eval(0.25),
    }
}

/// The handles `mode` offers, as (index, position).
pub fn handles(s: &Sides, mode: Mode) -> Vec<(usize, Point)> {
    let ids: Vec<usize> = match mode {
        Mode::Straight => (0..4).collect(),
        Mode::SingleArc => (0..4).chain(12..16).collect(),
        Mode::DoubleArc => (0..4).chain(16..20).collect(),
        Mode::Free => (0..16).collect(),
    };
    ids.into_iter().map(|h| (h, handle_at(s, h))).collect()
}

/// Puts a side's control points on its chord (a straight side).
fn straighten(side: &mut [Point; 4]) {
    (side[1], side[2]) = (side[0].lerp(side[3], 1.0 / 3.0), side[0].lerp(side[3], 2.0 / 3.0));
}

/// The envelope with handle `h` moved by `d`: a corner takes its control
/// points along (in straight mode the sides it joins stay straight), a control
/// point moves alone, a midpoint bends its side into an arc through the new
/// position, and a quarter point bends it into an S through it.
pub fn drag(s: &Sides, h: usize, d: Vec2, mode: Mode) -> Sides {
    let mut s = *s;
    match h {
        0..4 => {
            for (side, end) in CORNERS[h] {
                s[side][end] += d;
                s[side][if end == 0 { 1 } else { 2 }] += d;
                if mode == Mode::Straight {
                    straighten(&mut s[side]);
                }
            }
        }
        4..12 => s[(h - 4) / 2][1 + (h - 4) % 2] += d,
        12..16 => {
            // Moving both controls by k moves the curve's midpoint by 3k/4.
            s[h - 12][1] += d * (4.0 / 3.0);
            s[h - 12][2] += d * (4.0 / 3.0);
        }
        16..20 => {
            // Controls moved by +k and -k move the quarter point by 18k/64, the middle not at all.
            let k = d * (64.0 / 18.0);
            s[h - 16][1] += k;
            s[h - 16][2] -= k;
        }
        _ => {}
    }
    s
}

/// Ready-made envelope shapes.
pub const PRESETS: [&str; 8] = ["Straight", "Arch up", "Arch down", "Bulge", "Pinch", "Flag", "Perspective", "Funnel"];

/// Preset `name` (see [`PRESETS`]) fitted to `frame`.
pub fn preset(name: &str, frame: Rect) -> Sides {
    let s = rect_sides(frame);
    let (w, h) = (frame.width(), frame.height());
    // Top and bottom bend by a share of the height, the sides by a share of the width.
    let (a, b) = (0.6 * h, 0.12 * w);
    let bend = |s: Sides, side: usize, d: Vec2| drag(&s, 12 + side, d, Mode::SingleArc);
    let (up, down) = (Vec2::new(0.0, -a), Vec2::new(0.0, a));
    let (left, right) = (Vec2::new(-b, 0.0), Vec2::new(b, 0.0));
    match name {
        "Arch up" => bend(bend(s, TOP, up), BOTTOM, up),
        "Arch down" => bend(bend(s, TOP, down), BOTTOM, down),
        "Bulge" => bend(bend(bend(bend(s, TOP, up), BOTTOM, down), LEFT, left), RIGHT, right),
        "Pinch" => bend(bend(bend(bend(s, TOP, down * 0.6), BOTTOM, up * 0.6), LEFT, right * 0.6), RIGHT, left * 0.6),
        "Flag" => {
            let q = Vec2::new(0.0, -0.6 * a);
            drag(&drag(&s, 16 + TOP, q, Mode::DoubleArc), 16 + BOTTOM, q, Mode::DoubleArc)
        }
        "Perspective" => {
            let s = drag(&s, 0, Vec2::new(0.2 * w, 0.0), Mode::Straight);
            drag(&s, 1, Vec2::new(-0.2 * w, 0.0), Mode::Straight)
        }
        "Funnel" => {
            let s = drag(&s, 3, Vec2::new(0.3 * w, 0.0), Mode::Straight);
            drag(&s, 2, Vec2::new(-0.3 * w, 0.0), Mode::Straight)
        }
        _ => s,
    }
}

/// The envelope's own outline (for drawing it while editing).
pub fn boundary(s: &Sides) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(s[TOP][0]);
    let rev = |c: [Point; 4]| [c[3], c[2], c[1], c[0]];
    for side in [s[TOP], s[RIGHT], rev(s[BOTTOM]), rev(s[LEFT])] {
        p.curve_to(side[1], side[2], side[3]);
    }
    p.close_path();
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    #[test]
    fn straight_envelope_changes_nothing_and_arcs_bend() {
        let frame = Rect::new(10.0, 20.0, 110.0, 70.0);
        let s = rect_sides(frame);
        let circle = kurbo::Circle::new((40.0, 40.0), 15.0).to_path(0.1);
        let same = warp(&circle, frame, &s, Mapping::Original);
        let (a, b) = (circle.bounding_box(), same.bounding_box());
        assert!((a.x0 - b.x0).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6, "{a:?} {b:?}");
        // Pull the top midpoint up 20: the middle of the top edge follows, the corners stay.
        let arc = drag(&s, 12 + TOP, Vec2::new(0.0, -20.0), Mode::SingleArc);
        assert!((map(&arc, 0.5, 0.0) - Point::new(60.0, 0.0)).hypot() < 1e-9);
        assert_eq!(map(&arc, 0.0, 0.0), Point::new(10.0, 20.0));
        let top = warp(&frame.to_path(0.1), frame, &arc, Mapping::Original).bounding_box();
        assert!((top.y0 - 0.0).abs() < 0.5 && (top.y1 - 70.0).abs() < 1e-6, "{top:?}");
        // A corner drags both sides that meet there.
        let moved = drag(&s, 2, Vec2::new(5.0, 5.0), Mode::Free);
        assert_eq!((moved[RIGHT][3], moved[BOTTOM][3]), (Point::new(115.0, 75.0), Point::new(115.0, 75.0)));
        assert_eq!(handles(&moved, Mode::Free)[2], (2, Point::new(115.0, 75.0)));
        assert_eq!(handles(&s, Mode::Free).len(), 16);
    }

    #[test]
    fn mapping_modes() {
        let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
        // Only the right side bulges out.
        let s = drag(&rect_sides(frame), 12 + RIGHT, Vec2::new(30.0, 0.0), Mode::SingleArc);
        let mid = |m| map_with(&s, 1.0, 0.5, m);
        assert!((mid(Mapping::Original).x - 130.0).abs() < 1e-9);
        assert_eq!(mid(Mapping::Putty).x, 100.0, "putty follows the corners only");
        assert_eq!(mid(Mapping::Horizontal).x, 100.0, "horizontal follows top and bottom only");
        assert!((mid(Mapping::Vertical).x - 130.0).abs() < 1e-9);
    }

    #[test]
    fn modes_and_presets() {
        let frame = Rect::new(0.0, 0.0, 100.0, 50.0);
        let s = rect_sides(frame);
        // Straight mode: dragging a corner of an arched envelope leaves straight sides.
        let arched = drag(&s, 12 + TOP, Vec2::new(0.0, -10.0), Mode::SingleArc);
        let st = drag(&arched, 1, Vec2::new(10.0, 0.0), Mode::Straight);
        assert_eq!(st[TOP][1], st[TOP][0].lerp(st[TOP][3], 1.0 / 3.0));
        assert_eq!(handles(&s, Mode::Straight).len(), 4);
        // Double arc: the quarter point follows, the middle stays.
        let sx = drag(&s, 16 + TOP, Vec2::new(0.0, -8.0), Mode::DoubleArc);
        assert!((map(&sx, 0.25, 0.0) - Point::new(25.0, -8.0)).hypot() < 1e-9);
        assert!((map(&sx, 0.5, 0.0) - Point::new(50.0, 0.0)).hypot() < 1e-9);
        assert_eq!(handles(&sx, Mode::DoubleArc).iter().map(|h| h.0).collect::<Vec<_>>(), [0, 1, 2, 3, 16, 17, 18, 19]);
        // Presets keep the corners for arcs and move them for perspective.
        assert_eq!(preset("Straight", frame), s);
        let up = preset("Arch up", frame);
        assert!(map(&up, 0.5, 0.0).y < -10.0 && map(&up, 0.5, 1.0).y < 40.0 && map(&up, 0.0, 0.0) == Point::ORIGIN);
        let p = preset("Perspective", frame);
        assert_eq!((p[TOP][0].x, p[TOP][3].x, p[BOTTOM][0].x), (20.0, 80.0, 0.0));
        for name in PRESETS {
            assert!(warp(&frame.to_path(0.1), frame, &preset(name, frame), Mapping::Original).bounding_box().area() > 1000.0, "{name}");
        }
    }
}
