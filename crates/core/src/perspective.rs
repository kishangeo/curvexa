//! Perspective: an object's bounding box mapped onto any four corners by a
//! projective (homography) warp, like CorelDRAW's Add Perspective, and
//! placing objects on a plane that recedes to a vanishing point.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use kurbo::{BezPath, CubicBez, ParamCurve, PathEl, Point, Rect};

/// Corners in order top-left, top-right, bottom-right, bottom-left.
pub type Quad = [Point; 4];

pub fn corners_of(r: Rect) -> Quad {
    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

/// The homography taking the unit square (0,0),(1,0),(1,1),(0,1) to `q` (Heckbert).
fn square_to_quad(q: &Quad) -> [f64; 9] {
    let [p0, p1, p2, p3] = *q;
    let (sx, sy) = (p0.x - p1.x + p2.x - p3.x, p0.y - p1.y + p2.y - p3.y);
    let (dx1, dy1, dx2, dy2) = (p1.x - p2.x, p1.y - p2.y, p3.x - p2.x, p3.y - p2.y);
    let det = dx1 * dy2 - dx2 * dy1;
    let (g, h) = if det.abs() < 1e-12 { (0.0, 0.0) } else { ((sx * dy2 - dx2 * sy) / det, (dx1 * sy - sx * dy1) / det) };
    [p1.x - p0.x + g * p1.x, p3.x - p0.x + h * p3.x, p0.x, p1.y - p0.y + g * p1.y, p3.y - p0.y + h * p3.y, p0.y, g, h, 1.0]
}

/// `p` (in `frame`) carried to where it lands when `frame` becomes `q`.
pub fn map(p: Point, frame: Rect, q: &Quad) -> Point {
    let m = square_to_quad(q);
    let u = if frame.width().abs() < 1e-12 { 0.0 } else { (p.x - frame.x0) / frame.width() };
    let v = if frame.height().abs() < 1e-12 { 0.0 } else { (p.y - frame.y0) / frame.height() };
    let w = m[6] * u + m[7] * v + m[8];
    Point::new((m[0] * u + m[1] * v + m[2]) / w, (m[3] * u + m[4] * v + m[5]) / w)
}

/// A path warped by the perspective. Curves are split into short pieces first
/// (a projected cubic is no longer a cubic; short pieces keep it within a hair).
pub fn warp(p: &BezPath, frame: Rect, q: &Quad) -> BezPath {
    let f = |pt: Point| map(pt, frame, q);
    let mut out = BezPath::new();
    let mut last = Point::ZERO;
    for el in p.iter() {
        match el {
            PathEl::MoveTo(a) => {
                out.move_to(f(a));
                last = a;
            }
            // Straight lines stay straight under a homography, but long ones are
            // split so later curve fitting and hit tests see the right spacing.
            PathEl::LineTo(a) => {
                out.line_to(f(a));
                last = a;
            }
            PathEl::QuadTo(c, a) => {
                let cubic = kurbo::QuadBez::new(last, c, a).raise();
                pieces(&cubic, &f, &mut out);
                last = a;
            }
            PathEl::CurveTo(c1, c2, a) => {
                pieces(&CubicBez::new(last, c1, c2, a), &f, &mut out);
                last = a;
            }
            PathEl::ClosePath => out.close_path(),
        }
    }
    out
}

fn pieces(c: &CubicBez, f: &impl Fn(Point) -> Point, out: &mut BezPath) {
    const N: usize = 4;
    for i in 0..N {
        let s = c.subsegment((i as f64 / N as f64)..((i + 1) as f64 / N as f64));
        out.curve_to(f(s.p1), f(s.p2), f(s.p3));
    }
}

/// The corners that put `r` on a plane receding towards `vp`: the edge
/// nearer the viewer keeps its place, the far edge shrinks along the rays to `vp`.
pub fn on_plane(r: Rect, vp: Point) -> Quad {
    let toward = |p: Point, x: f64| {
        // Where the ray p -> vp reaches x.
        let t = if (vp.x - p.x).abs() < 1e-9 { 0.0 } else { (x - p.x) / (vp.x - p.x) };
        p + (vp - p) * t
    };
    if vp.x >= r.center().x {
        // Receding to the right: the left edge stays.
        let (tl, bl) = (Point::new(r.x0, r.y0), Point::new(r.x0, r.y1));
        [tl, toward(tl, r.x1), toward(bl, r.x1), bl]
    } else {
        let (tr, br) = (Point::new(r.x1, r.y0), Point::new(r.x1, r.y1));
        [toward(tr, r.x0), tr, br, toward(br, r.x0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_go_where_asked_and_lines_converge() {
        let frame = Rect::new(0.0, 0.0, 100.0, 50.0);
        let q = [Point::new(0.0, 0.0), Point::new(80.0, 10.0), Point::new(80.0, 40.0), Point::new(0.0, 50.0)];
        for (a, b) in corners_of(frame).iter().zip(q) {
            assert!((map(*a, frame, &q) - b).hypot() < 1e-9);
        }
        // The middle of the box goes where the quad's diagonals cross (towards the far side).
        let mid = map(Point::new(50.0, 25.0), frame, &q);
        assert!((mid - Point::new(50.0, 25.0)).hypot() < 1e-9, "{mid:?}");
        // On a plane toward a vanishing point at (300, 25): the far edge lies on the rays.
        let vp = Point::new(300.0, 25.0);
        let p = on_plane(frame, vp);
        let cross = |a: Point, b: Point, c: Point| (b - a).cross(c - a);
        assert!(cross(p[0], p[1], vp).abs() < 1e-6 && cross(p[3], p[2], vp).abs() < 1e-6);
        assert!((p[1].x - 100.0).abs() < 1e-9 && p[1].y > 0.0 && p[2].y < 50.0);
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;
    use crate::{Command, Document, Engine, Geometry, Shape};
    use kurbo::Affine;

    #[test]
    fn a_perspective_object_draws_on_its_quad_and_clears() {
        let mut e = Engine::new(Document::new(400.0, 400.0));
        let r = Shape::new(Geometry::Rect { w: 100.0, h: 50.0, radius: 0.0 }, Affine::translate((10.0, 20.0)));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: r.clone() }).unwrap()[0];
        let base = e.doc.find(id).unwrap().clone();
        let q = on_plane(base.bbox(), Point::new(400.0, 45.0));
        let mut p = Shape::new(Geometry::Perspective { base: Box::new(base), corners: q }, Affine::IDENTITY);
        p.id = id;
        e.apply(Command::SetShape { id, shape: p }).unwrap();
        let drawn = e.doc.find(id).unwrap().leaves()[0].to_path();
        let b = kurbo::Shape::bounding_box(&drawn);
        assert!((b.x0 - 10.0).abs() < 1e-6 && (b.x1 - 110.0).abs() < 1e-6 && (b.y0 - 20.0).abs() < 1e-6, "{b:?}");
        // The far (right) edge is shorter.
        let right: Vec<f64> = drawn.elements().iter().filter_map(|el| el.end_point()).filter(|p| (p.x - 110.0).abs() < 1e-6).map(|p| p.y).collect();
        let span = right.iter().cloned().fold(f64::MIN, f64::max) - right.iter().cloned().fold(f64::MAX, f64::min);
        assert!(span < 49.0 && span > 30.0, "{span}");
        e.apply(Command::ClearEffect { id }).unwrap();
        assert!(matches!(e.doc.find(id).unwrap().geometry, Geometry::Rect { .. }));
    }
}
