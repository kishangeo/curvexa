//! 3D revolve (lathe) and OBJ export: a profile curve spun round a vertical
//! axis into a shaded 3D surface, live; revolved and extruded objects saved
//! as Wavefront OBJ meshes for 3D programs.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Fill, Geometry, Shape, Stroke};
use kurbo::{Affine, BezPath, PathEl, Point};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

type V3 = [f64; 3];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Revolve {
    /// The profile, in local space; it spins round the vertical line x = `axis`.
    pub profile: BezPath,
    pub axis: f64,
    /// Steps round the axis.
    pub segments: u32,
    /// How far round, degrees (360 = all the way).
    pub sweep: f64,
    /// Tilt towards the viewer (about x) and turn (about y), degrees.
    pub tilt: f64,
    pub turn: f64,
    pub colour: Color,
    /// Light direction: degrees counter-clockwise from the right, and above the page.
    pub light_azimuth: f64,
    pub light_elevation: f64,
}

impl Revolve {
    pub fn new(profile: BezPath, axis: f64, colour: Color) -> Revolve {
        Revolve { profile, axis, segments: 36, sweep: 360.0, tilt: 25.0, turn: 0.0, colour, light_azimuth: 135.0, light_elevation: 45.0 }
    }

    /// The profile as (radius, height) points, open subpaths kept apart.
    fn rings(&self) -> Vec<Vec<(f64, f64)>> {
        let mut out: Vec<Vec<(f64, f64)>> = vec![];
        kurbo::flatten(self.profile.iter(), 0.5, |el| match el {
            PathEl::MoveTo(p) => out.push(vec![((p.x - self.axis).max(0.0), p.y)]),
            PathEl::LineTo(p) => {
                if let Some(l) = out.last_mut() {
                    l.push(((p.x - self.axis).max(0.0), p.y));
                }
            }
            PathEl::ClosePath => {
                if let Some(l) = out.last_mut() {
                    if let Some(&f) = l.first() {
                        l.push(f);
                    }
                }
            }
            _ => {}
        });
        out.retain(|r| r.len() > 1);
        out
    }

    /// The surface as quads of 3D points (x right, y down, z into the page), unturned.
    pub fn quads(&self) -> Vec<[V3; 4]> {
        let n = self.segments.clamp(3, 360) as usize;
        let sweep = self.sweep.clamp(1.0, 360.0).to_radians();
        let at = |(r, y): (f64, f64), k: usize| {
            let a = sweep * k as f64 / n as f64;
            [self.axis + r * a.cos(), y, r * a.sin()]
        };
        let mut out = vec![];
        for ring in self.rings() {
            for w in ring.windows(2) {
                for k in 0..n {
                    out.push([at(w[0], k), at(w[1], k), at(w[1], k + 1), at(w[0], k + 1)]);
                }
            }
        }
        out
    }

    /// The shaded faces, back to front, in local space.
    pub fn faces(&self) -> Vec<Shape> {
        let quads = self.quads();
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for q in &quads {
            for v in q {
                lo = lo.min(v[1]);
                hi = hi.max(v[1]);
            }
        }
        let pivot = [self.axis, (lo + hi) / 2.0, 0.0];
        let (tx, ty) = (self.tilt.to_radians(), self.turn.to_radians());
        let turned = |v: V3| -> V3 {
            let [x, y, z] = [v[0] - pivot[0], v[1] - pivot[1], v[2] - pivot[2]];
            let (x, z) = (x * ty.cos() + z * ty.sin(), -x * ty.sin() + z * ty.cos());
            // Positive tilt shows the top: the far side rises.
            let (y, z) = (y * tx.cos() - z * tx.sin(), y * tx.sin() + z * tx.cos());
            [x + pivot[0], y + pivot[1], z]
        };
        // One orientation for every face, from the profile's winding: the one
        // whose normals point away from the axis overall (caps included).
        let raw = |v: &[V3; 4]| cross(sub(v[2], v[0]), sub(v[3], v[1]));
        let outward: f64 = quads
            .iter()
            .map(|q| {
                let c = [0, 1, 2].map(|i| q.iter().map(|w| w[i]).sum::<f64>() / 4.0);
                dot(raw(q), [c[0] - self.axis, 0.0, c[2]])
            })
            .sum();
        let sign = if outward < 0.0 { -1.0 } else { 1.0 };
        let (az, el) = (self.light_azimuth.to_radians(), self.light_elevation.to_radians());
        // Towards the light: up-left and in front of the page (negative z).
        let light = [az.cos() * el.cos(), -az.sin() * el.cos(), -el.sin()];
        let [r0, g0, b0] = self.colour.to_rgb();
        let mut faces: Vec<(f64, Shape)> = quads
            .iter()
            .filter_map(|q| {
                let v = q.map(turned);
                // Normal from the diagonals (works for the degenerate triangles at the axis too).
                let (d1, d2) = (sub(v[2], v[0]), sub(v[3], v[1]));
                let mut nrm = cross(d1, d2);
                let len = dot(nrm, nrm).sqrt();
                if len < 1e-12 {
                    return None;
                }
                nrm = nrm.map(|c| sign * c / len);
                // Facing away: hidden on a closed surface; on an open one its inside shows.
                if nrm[2] > 0.0 {
                    if self.sweep >= 360.0 {
                        return None;
                    }
                    nrm = nrm.map(|c| -c);
                }
                let lit = 0.3 + 0.7 * dot(nrm, light).max(0.0);
                let colour = Color::Rgb { r: (r0 * lit).min(1.0), g: (g0 * lit).min(1.0), b: (b0 * lit).min(1.0) };
                let mut p = BezPath::new();
                p.move_to((v[0][0], v[0][1]));
                for w in &v[1..] {
                    p.line_to((w[0], w[1]));
                }
                p.close_path();
                let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
                // A hairline in the face colour hides the seams between faces.
                (s.fill, s.stroke) = (Fill::Solid(colour), Some(Stroke::solid(colour, 0.3)));
                let depth = v.iter().map(|w| w[2]).sum::<f64>() / 4.0;
                Some((depth, s))
            })
            .collect();
        faces.sort_by(|a, b| b.0.total_cmp(&a.0));
        faces.into_iter().map(|f| f.1).collect()
    }
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// One OBJ mesh: vertices (already in OBJ space) and polygon faces (0-based).
struct Mesh {
    name: String,
    verts: Vec<V3>,
    faces: Vec<Vec<usize>>,
}

/// Page points (Y down) -> millimetres with Y up, the usual 3D convention.
fn to_obj_space(t: Affine, page_h: f64, v: V3) -> V3 {
    let p = t * Point::new(v[0], v[1]);
    let mm = 25.4 / 72.0;
    [p.x * mm, (page_h - p.y) * mm, -v[2] * mm]
}

/// The 3D objects on a page (revolves and extrusions) as a Wavefront OBJ file,
/// in millimetres. Returns None when there are none.
pub fn to_obj(page: &crate::Page) -> Option<String> {
    let mut meshes = vec![];
    for s in page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes) {
        match &s.geometry {
            Geometry::Revolve(r) => {
                let mut verts = vec![];
                let mut faces = vec![];
                for q in r.quads() {
                    let base = verts.len();
                    verts.extend(q.iter().map(|v| to_obj_space(s.transform, page.height, *v)));
                    faces.push((base..base + 4).collect());
                }
                meshes.push(Mesh { name: format!("revolve_{}", s.id), verts, faces });
            }
            Geometry::Extrude { base, depth, .. } => {
                // A prism: the outline at the front and `depth` behind, joined by side faces.
                let t = s.transform * base.transform;
                let mut verts = vec![];
                let mut faces = vec![];
                let mut rings: Vec<Vec<Point>> = vec![];
                kurbo::flatten(base.geometry.to_local_path().iter(), 0.5, |el| match el {
                    PathEl::MoveTo(p) => rings.push(vec![p]),
                    PathEl::LineTo(p) => {
                        if let Some(r) = rings.last_mut() {
                            r.push(p);
                        }
                    }
                    _ => {}
                });
                for ring in rings.iter().filter(|r| r.len() > 2) {
                    let n = ring.len();
                    let front = verts.len();
                    verts.extend(ring.iter().map(|p| to_obj_space(t, page.height, [p.x, p.y, 0.0])));
                    let back = verts.len();
                    verts.extend(ring.iter().map(|p| to_obj_space(t, page.height, [p.x, p.y, *depth])));
                    faces.push((front..front + n).collect());
                    faces.push((back..back + n).rev().collect());
                    for i in 0..n {
                        let j = (i + 1) % n;
                        faces.push(vec![front + i, back + i, back + j, front + j]);
                    }
                }
                meshes.push(Mesh { name: format!("extrude_{}", s.id), verts, faces });
            }
            _ => {}
        }
    }
    if meshes.is_empty() {
        return None;
    }
    let mut out = String::from("# Curvexa 3D export (millimetres)\n");
    let mut offset = 1;
    for m in meshes {
        writeln!(out, "o {}", m.name).unwrap();
        for v in &m.verts {
            writeln!(out, "v {:.4} {:.4} {:.4}", v[0], v[1], v[2]).unwrap();
        }
        for f in &m.faces {
            let idx: Vec<String> = f.iter().map(|i| (i + offset).to_string()).collect();
            writeln!(out, "f {}", idx.join(" ")).unwrap();
        }
        offset += m.verts.len();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document, Engine};

    /// A rectangle beside the axis turns into a cylinder.
    fn cylinder() -> Revolve {
        let mut p = BezPath::new();
        p.move_to((50.0, 0.0));
        p.line_to((50.0, 100.0));
        let mut r = Revolve::new(p, 0.0, Color::Rgb { r: 0.2, g: 0.4, b: 0.9 });
        (r.segments, r.tilt) = (24, 0.0);
        r
    }

    #[test]
    fn cylinder_faces_and_shading() {
        let r = cylinder();
        assert_eq!(r.quads().len(), 24);
        let faces = r.faces();
        // Seen straight on, its silhouette is 100 wide (radius 50) and 100 tall.
        let b = faces.iter().map(|f| f.bbox()).reduce(|a, b| a.union(b)).unwrap();
        assert!((b.width() - 100.0).abs() < 1.0 && (b.height() - 100.0).abs() < 1.0, "{b:?}");
        // Lit from the upper left: the left side is brighter than the right.
        let lum = |f: &Shape| match f.fill { Fill::Solid(c) => c.to_rgb().iter().sum::<f64>(), _ => 0.0 };
        let left = faces.iter().filter(|f| f.bbox().center().x < -30.0).map(lum).fold(0.0, f64::max);
        let right = faces.iter().filter(|f| f.bbox().center().x > 30.0).map(lum).fold(0.0, f64::max);
        assert!(left > right, "{left} {right}");
    }

    #[test]
    fn obj_export() {
        let mut e = Engine::new(Document::new(400.0, 400.0));
        let s = Shape::new(Geometry::Revolve(Box::new(cylinder())), Affine::translate((200.0, 100.0)));
        e.apply(Command::AddShape { page: 0, layer: 0, shape: s }).unwrap();
        let obj = to_obj(&e.doc.pages[0]).unwrap();
        assert_eq!(obj.lines().filter(|l| l.starts_with("v ")).count(), 24 * 4);
        assert_eq!(obj.lines().filter(|l| l.starts_with("f ")).count(), 24);
        // Every face index points at a vertex.
        let nv = obj.lines().filter(|l| l.starts_with("v ")).count();
        assert!(obj.lines().filter(|l| l.starts_with("f ")).flat_map(|l| l[2..].split(' ')).all(|i| (1..=nv).contains(&i.parse::<usize>().unwrap())));
        assert!(to_obj(&Document::new(10.0, 10.0).pages[0]).is_none());
    }
}
