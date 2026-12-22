//! Extrusions: an object given depth by side faces running toward a
//! vanishing point (perspective) or along a direction (parallel), going back
//! from the object or toward the viewer, optionally turned in 3D and lit.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! The model: the object lies at depth 0, the extrusion reaches depth `D`
//! (positive away from the viewer, negative toward), points are turned about
//! the solid's centre, then projected so that, unturned, an infinitely deep
//! extrusion meets the vanishing point.

use crate::blend::{mix, style, subpaths};
use crate::envelope::map_points;
use crate::{Color, Fill, Geometry, Shape};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, Point, Shape as _, Vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// The back face shrinks toward the vanishing point ("small back").
    #[default]
    Perspective,
    /// The back face is the object moved toward the vanishing point, same size ("back parallel").
    Parallel,
    /// The extrusion comes toward the viewer, growing away from the vanishing point ("small front").
    FrontPerspective,
    /// The extrusion comes toward the viewer, same size ("front parallel").
    FrontParallel,
}

pub const KINDS: [(Kind, &str); 4] = [(Kind::Perspective, "Small back"), (Kind::Parallel, "Back parallel"), (Kind::FrontPerspective, "Small front"), (Kind::FrontParallel, "Front parallel")];

impl Kind {
    fn front(self) -> bool {
        matches!(self, Kind::FrontPerspective | Kind::FrontParallel)
    }
    fn perspective(self) -> bool {
        matches!(self, Kind::Perspective | Kind::FrontPerspective)
    }
}

/// How the extruded faces are coloured.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Faces {
    /// The object's own fill.
    Object,
    Solid(Color),
    /// Faces turned to the light get `from`, faces turned away get `to`.
    Shade { from: Color, to: Color },
}

/// The light that shades `Faces::Shade` extrusions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    /// Where the light comes from, degrees counter-clockwise from the right (135 = top left).
    pub azimuth: f64,
    /// How far in front of the page it is, degrees (0 = level with it, 90 = straight in front).
    pub elevation: f64,
    /// 0..2; 1 = normal.
    pub intensity: f64,
}

impl Default for Light {
    fn default() -> Self {
        Light { azimuth: 135.0, elevation: 0.0, intensity: 1.0 }
    }
}

impl Light {
    /// Unit vector toward the light (x right, y down, z away from the viewer).
    fn dir(&self) -> [f64; 3] {
        let (a, e) = (self.azimuth.to_radians(), self.elevation.to_radians());
        [e.cos() * a.cos(), -e.cos() * a.sin(), -e.sin()]
    }
}

/// Default shading for `base`: its colour, darkening to 70% black.
pub fn default_faces(base: &Shape) -> Faces {
    let from = match style(base).fill {
        Fill::Solid(c) => c,
        Fill::Linear { start, .. } => start,
        Fill::Pattern(p) => p.average(),
        Fill::Texture(t) => t.average(),
        Fill::Mesh(m) => m.average(),
        Fill::Fountain(f) => f.color(0.0),
        Fill::None => Color::cmyk(0.0, 0.0, 0.0, 0.3),
    };
    Faces::Shade { from, to: mix(from, Color::cmyk(0.0, 0.0, 0.0, 1.0), 0.7) }
}

type V3 = [f64; 3];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Turns about x, then y, then z (degrees).
fn rotate(v: V3, r: [f64; 3]) -> V3 {
    let [ax, ay, az] = r.map(f64::to_radians);
    let [x, y, z] = v;
    let (y, z) = (y * ax.cos() - z * ax.sin(), y * ax.sin() + z * ax.cos());
    let (x, z) = (x * ay.cos() + z * ay.sin(), -x * ay.sin() + z * ay.cos());
    let (x, y) = (x * az.cos() - y * az.sin(), x * az.sin() + y * az.cos());
    [x, y, z]
}

/// The extrusion's geometry: depth, turning and projection.
struct Model {
    centre: Point,
    vp: Point,
    kind: Kind,
    depth: f64,
    /// Depth of the extruded face (negative toward the viewer).
    d: f64,
    /// Viewing distance (perspective strength).
    f: f64,
    rotation: [f64; 3],
}

impl Model {
    /// The turned 3D position of object point `p` at depth `z`.
    fn turned(&self, p: Point, z: f64) -> V3 {
        let pivot = [self.centre.x, self.centre.y, self.d / 2.0];
        let v = rotate([p.x - pivot[0], p.y - pivot[1], z - pivot[2]], self.rotation);
        [v[0] + pivot[0], v[1] + pivot[1], v[2] + pivot[2]]
    }

    fn project(&self, v: V3) -> Point {
        if self.kind.perspective() {
            let k = self.f / (self.f + v[2]).max(1e-6);
            self.vp + (Point::new(v[0], v[1]) - self.vp) * k
        } else {
            Point::new(v[0], v[1]) + (self.vp - self.centre) * (self.depth * v[2] / self.d.abs().max(1e-9))
        }
    }

    fn at(&self, p: Point, z: f64) -> Point {
        self.project(self.turned(p, z))
    }

    /// Direction from the eye toward 3D point `v`.
    fn view(&self, v: V3) -> V3 {
        if self.kind.perspective() {
            [v[0] - self.vp.x, v[1] - self.vp.y, v[2] + self.f]
        } else {
            let s = (self.vp - self.centre) * (self.depth / self.d.abs().max(1e-9));
            [-s.x, -s.y, 1.0]
        }
    }

    fn unturned(&self) -> bool {
        self.rotation.iter().all(|r| r.abs() < 1e-9)
    }
}

/// Everything an extrusion draws, back to front: the object, its extruded
/// face and the side faces between them.
// Limitation: flat faces in painter's order by depth (very concave outlines can show one face through
// another); one light; no bevels.
pub fn faces(base: &Shape, kind: Kind, vp: Point, depth: f64, colours: &Faces, rotation: [f64; 3], light: &Light, bevel: f64) -> Vec<Shape> {
    let path = base.to_path();
    let bounds = path.bounding_box();
    let depth = depth.clamp(0.0, 0.99);
    let f = 3.0 * (bounds.width().hypot(bounds.height())).max(1.0);
    let d = if kind.front() { -f * depth / (1.0 + depth) } else { f * depth / (1.0 - depth).max(0.01) };
    let m = Model { centre: bounds.center(), vp, kind, depth, d, f, rotation };
    let look = style(base);
    let l = light.dir();
    let paint = |lit: f64| match colours {
        Faces::Object => look.fill.clone(),
        Faces::Solid(c) => Fill::Solid(*c),
        Faces::Shade { from, to } => Fill::Solid(mix(*to, *from, lit)),
    };
    let lit = |n: V3| ((dot(n, l) * light.intensity + 1.0) / 2.0).clamp(0.0, 1.0);
    let face = |path: BezPath, fill: Fill| {
        let mut s = Shape::new(Geometry::Path(path), Affine::IDENTITY);
        // Edged in their own colour so neighbouring faces show no seam.
        let edge = match &fill {
            Fill::Solid(c) => Some(crate::Stroke::solid(*c, 0.3)),
            _ => None,
        };
        (s.fill, s.stroke, s.opacity, s.blend) = (fill, edge, look.opacity, look.blend);
        s
    };
    let small = (bounds.width().max(bounds.height()) / 32.0).max(0.1);
    let flat = |p: &BezPath, z: f64| if m.unturned() && z == 0.0 { p.clone() } else { map_points(p, small, |q| m.at(q, z)) };
    // (hidden, depth, pieces)
    let mut all: Vec<(bool, f64, Vec<Shape>)> = vec![];
    let turn = |n: V3| rotate(n, rotation);
    let away = if kind.front() { -1.0 } else { 1.0 };
    let mid_z = |zs: &[V3]| zs.iter().map(|v| v[2]).sum::<f64>() / zs.len() as f64;
    // The object itself, at depth 0.
    {
        let n = turn([0.0, 0.0, -away]);
        let c = m.turned(bounds.center(), 0.0);
        let pieces = if m.unturned() {
            vec![base.clone()]
        } else {
            base.leaves().into_iter().filter(|x| x.shadow.is_none()).map(|mut x| {
                if !matches!(x.geometry, Geometry::Image { .. }) {
                    x.geometry = Geometry::Path(flat(&x.to_path(), 0.0));
                    x.transform = Affine::IDENTITY;
                }
                x
            }).collect()
        };
        let mut pieces = pieces;
        if bevel > 0.0 {
            pieces.extend(bevel_faces(&path, bevel, base.even_odd, &look, |n| paint(lit(turn(n)))).into_iter().map(|mut f| {
                if !m.unturned() {
                    f.geometry = Geometry::Path(flat(&f.to_path(), 0.0));
                    f.clip.iter_mut().for_each(|c| c.0 = flat(&c.0, 0.0));
                }
                f
            }));
        }
        all.push((dot(n, m.view(c)) > 0.0, c[2], pieces));
    }
    // The extruded face.
    {
        let n = turn([0.0, 0.0, away]);
        let c = m.turned(bounds.center(), d);
        let shade = if matches!(colours, Faces::Object) { look.fill.clone() } else { paint(lit(n)) };
        all.push((dot(n, m.view(c)) > 0.0, c[2], vec![face(flat(&path, d), shade)]));
    }
    for sub in subpaths(&path) {
        let mut outline = BezPath::new();
        outline.move_to(sub.segs[0].p0);
        sub.segs.iter().for_each(|c| outline.curve_to(c.p1, c.p2, c.p3));
        outline.close_path();
        // Which side is out: tested at every piece, but told from the way round for long
        // outlines (text), where that test took minutes.
        // Limitation: a long outline that crosses itself has some faces lit from the wrong side.
        let turns = (sub.segs.len() > 200).then(|| outline.area() < 0.0);
        for seg in &sub.segs {
            for c in side_pieces(seg, bounds) {
                let e = c.p3 - c.p0;
                if e.hypot() < 1e-9 {
                    continue;
                }
                let mid = c.eval(0.5);
                let mut n2 = Vec2::new(e.y, -e.x) / e.hypot();
                if turns.unwrap_or_else(|| outline.winding(mid + n2 * 1e-3) != 0) {
                    n2 = -n2; // point the normal out of the shape
                }
                let mut curve = BezPath::new();
                curve.move_to(c.p0);
                curve.curve_to(c.p1, c.p2, c.p3);
                let (near, far) = (flat(&curve, 0.0), flat(&curve, d));
                let mut p = near.clone();
                p.line_to(m.at(c.p3, d));
                let back: Vec<_> = far.segments().collect();
                for s in back.iter().rev() {
                    match s.reverse() {
                        kurbo::PathSeg::Cubic(k) => p.curve_to(k.p1, k.p2, k.p3),
                        kurbo::PathSeg::Quad(k) => p.quad_to(k.p1, k.p2),
                        kurbo::PathSeg::Line(k) => p.line_to(k.p1),
                    }
                }
                p.close_path();
                let n = turn([n2.x, n2.y, 0.0]);
                let corners = [m.turned(c.p0, 0.0), m.turned(c.p3, 0.0), m.turned(c.p3, d), m.turned(c.p0, d)];
                let centre3 = [0, 1, 2].map(|k| corners.iter().map(|v| v[k]).sum::<f64>() / 4.0);
                all.push((dot(n, m.view(centre3)) > 0.0, mid_z(&corners), vec![face(p, paint(lit(n)))]));
            }
        }
    }
    // Hidden faces first, then far to near.
    all.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    all.into_iter().flat_map(|x| x.2).collect()
}

/// A stretch of outline in quarters, so round sides shade smoothly; one too short for that to
/// show (brush strokes have thousands) stays whole.
fn side_pieces(seg: &CubicBez, bounds: kurbo::Rect) -> Vec<CubicBez> {
    let reach = (seg.p1 - seg.p0).hypot() + (seg.p2 - seg.p1).hypot() + (seg.p3 - seg.p2).hypot();
    let n = if reach < bounds.width().hypot(bounds.height()) / 200.0 { 1 } else { 4 };
    (0..n).map(|t| seg.subsegment(t as f64 / n as f64..(t + 1) as f64 / n as f64)).collect()
}

/// A bevel `width` wide around the front of `path`: one facet per stretch of
/// the outline, sloping at 45 degrees, painted by `paint` from its 3D normal,
/// clipped to the band between the outline and its inset.
fn bevel_faces(path: &BezPath, width: f64, even_odd: bool, look: &Shape, paint: impl Fn(V3) -> Fill) -> Vec<Shape> {
    let inner = crate::contour::offset(path, -width, crate::contour::Corners::Miter, even_odd);
    let bounds = path.bounding_box();
    let mut band = crate::outline::closed_only(path);
    band.extend(inner.iter());
    let mut out = vec![];
    for sub in subpaths(path) {
        let mut outline = BezPath::new();
        outline.move_to(sub.segs[0].p0);
        sub.segs.iter().for_each(|c| outline.curve_to(c.p1, c.p2, c.p3));
        outline.close_path();
        let turns = (sub.segs.len() > 200).then(|| outline.area() < 0.0);
        let inward = |q: Point, d: Vec2| {
            let n = Vec2::new(d.y, -d.x) / d.hypot().max(1e-12);
            if let Some(t) = turns {
                return if t { n } else { -n };
            }
            if outline.winding(q + n * 1e-3) != 0 { n } else { -n }
        };
        for seg in &sub.segs {
            for c in side_pieces(seg, bounds) {
                let e = c.p3 - c.p0;
                if e.hypot() < 1e-9 {
                    continue;
                }
                let (i0, i3) = (inward(c.p0, e), inward(c.p3, e));
                // Reach a little past the inset so neighbouring facets overlap; the clip trims them.
                let mut p = BezPath::new();
                p.move_to(c.p0);
                p.curve_to(c.p1, c.p2, c.p3);
                p.line_to(c.p3 + i3 * width * 1.6);
                p.line_to(c.p0 + i0 * width * 1.6);
                p.close_path();
                let mid = c.eval(0.5);
                let out_n = -inward(mid, e);
                let n = [out_n.x / 2f64.sqrt(), out_n.y / 2f64.sqrt(), -1.0 / 2f64.sqrt()];
                let mut f = Shape::new(Geometry::Path(p), Affine::IDENTITY);
                let fill = paint(n);
                let edge = match &fill {
                    Fill::Solid(col) => Some(crate::Stroke::solid(*col, 0.3)),
                    _ => None,
                };
                (f.fill, f.stroke, f.opacity, f.blend) = (fill, edge, look.opacity, look.blend);
                f.clip = look.clip.clone();
                f.clip.push((band.clone(), true));
                out.push(f);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_outlines_are_lit_as_short_ones_are() {
        // One circle in 40 pieces (tested piece by piece) and in 400 (told from its direction).
        let circle = |n: usize, way: f64| {
            let mut p = BezPath::new();
            for i in 0..n {
                let a = way * i as f64 / n as f64 * std::f64::consts::TAU;
                let q = Point::new(50.0 + 40.0 * a.cos(), 50.0 + 40.0 * a.sin());
                if i == 0 { p.move_to(q) } else { p.line_to(q) }
            }
            p.close_path();
            Shape::new(Geometry::Path(p), Affine::IDENTITY)
        };
        let shade = Faces::Shade { from: Color::cmyk(0.0, 0.0, 0.0, 0.0), to: Color::cmyk(0.0, 0.0, 0.0, 1.0) };
        // The shade of the side face whose middle is furthest left.
        let left = |s: &Shape| {
            let f = faces(s, Kind::Parallel, Point::new(80.0, 20.0), 0.3, &shade, [0.0; 3], &Light::default(), 0.0);
            let side = f.iter().filter(|f| f.bbox().width() < 60.0).min_by(|a, b| a.bbox().center().x.total_cmp(&b.bbox().center().x)).unwrap();
            match side.fill { Fill::Solid(c) => c.to_rgb()[0], _ => panic!() }
        };
        for way in [1.0, -1.0] {
            let (short, long) = (left(&circle(40, way)), left(&circle(400, way)));
            assert!((short - long).abs() < 0.1, "{short} {long}");
        }
    }

    fn square() -> Shape {
        let mut sq = Shape::new(Geometry::Rect { w: 100.0, h: 100.0, radius: 0.0 }, Affine::IDENTITY);
        sq.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        sq
    }

    #[test]
    fn square_extruded_up_right() {
        let sq = square();
        let vp = Point::new(300.0, -200.0);
        let f = faces(&sq, Kind::Perspective, vp, 0.2, &default_faces(&sq), [0.0; 3], &Light::default(), 0.0);
        assert_eq!(f.len(), 1 + 1 + 4 * 4);
        assert_eq!(f.last().unwrap(), &sq, "unturned, the object is in front, as it is");
        let all = f.iter().fold(sq.bbox(), |r, s| r.union(s.bbox()));
        assert!((all.x1 - 140.0).abs() < 1e-6 && (all.y0 + 40.0).abs() < 1e-6, "{all:?}");
        // The top faces face the light, the right faces are darker.
        let colour = |s: &Shape| match s.fill {
            Fill::Solid(Color::Cmyk { k, .. }) => k,
            _ => panic!(),
        };
        let top = f.iter().rev().find(|s| s.bbox().y0 < -1.0 && s.bbox().x1 < 130.0).unwrap();
        let right = f.iter().rev().find(|s| s.bbox().x1 > 139.0 && s.bbox().y1 > 50.0).unwrap();
        assert!(colour(top) < colour(right), "lit from the top left");
        let par = faces(&sq, Kind::Parallel, vp, 0.2, &Faces::Object, [0.0; 3], &Light::default(), 0.0);
        assert!(par.iter().any(|s| (s.bbox().width() - 100.0).abs() < 1e-6 && s.bbox().x0 > 1.0), "parallel back face keeps its size");
    }

    #[test]
    fn bevelled_front() {
        let sq = square();
        let vp = Point::new(300.0, -200.0);
        let plain = faces(&sq, Kind::Perspective, vp, 0.2, &default_faces(&sq), [0.0; 3], &Light::default(), 0.0);
        let bevelled = faces(&sq, Kind::Perspective, vp, 0.2, &default_faces(&sq), [0.0; 3], &Light::default(), 8.0);
        assert_eq!(bevelled.len(), plain.len() + 16, "a facet per quarter of each side, on top");
        let top = &bevelled[plain.len()];
        assert_eq!(top.clip.len(), 1, "clipped to the band");
        let k = |s: &Shape| match s.fill {
            Fill::Solid(Color::Cmyk { k, .. }) => k,
            _ => 1.0,
        };
        // Lit from the top left: the top facets are lighter than the bottom ones.
        let (mut topk, mut botk) = (0.0, 0.0);
        for f in &bevelled[plain.len()..] {
            let b = f.bbox();
            if b.y1 < 15.0 && b.width() > 20.0 { topk = k(f) }
            if b.y0 > 85.0 && b.width() > 20.0 { botk = k(f) }
        }
        assert!(topk < botk, "{topk} {botk}");
    }

    #[test]
    fn front_turned_and_lit() {
        let sq = square();
        let vp = Point::new(300.0, -200.0);
        // Toward the viewer: the extruded face is bigger, away from the vanishing point, and drawn last.
        let front = faces(&sq, Kind::FrontPerspective, vp, 0.2, &default_faces(&sq), [0.0; 3], &Light::default(), 0.0);
        let near = front.last().unwrap().bbox();
        assert!(near.width() > 115.0 && near.x0 < -10.0, "{near:?}");
        // Turned 180 degrees about y, the object faces away and goes behind its extruded face.
        let turned = faces(&sq, Kind::Perspective, vp, 0.2, &Faces::Object, [0.0, 180.0, 0.0], &Light::default(), 0.0);
        assert!(!matches!(turned.last().unwrap().geometry, Geometry::Rect { .. }));
        // A turn of a few degrees moves the object's outline.
        let tilt = faces(&sq, Kind::Perspective, vp, 0.2, &Faces::Object, [20.0, 0.0, 0.0], &Light::default(), 0.0);
        assert!(tilt.iter().all(|s| s.geometry != sq.geometry));
        // Light from the right instead of the top left makes the right side the bright one.
        let right_light = Light { azimuth: 0.0, ..Default::default() };
        let f = faces(&sq, Kind::Perspective, vp, 0.2, &default_faces(&sq), [0.0; 3], &right_light, 0.0);
        let k = |s: &Shape| match s.fill {
            Fill::Solid(Color::Cmyk { k, .. }) => k,
            _ => 1.0,
        };
        let right = f.iter().rev().find(|s| s.bbox().x1 > 139.0 && s.bbox().y1 > 50.0).unwrap();
        assert!(k(right) < 0.05, "{}", k(right));
    }
}
