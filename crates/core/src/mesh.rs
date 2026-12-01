//! Mesh fills: a grid of nodes, each with a colour, whose colours blend
//! smoothly across the cells between them. Drawn as one image over the
//! object, clipped to it.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Fill, Geometry, Shape, outline};
use kurbo::{Affine, Point, Rect, Shape as _, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// Position in the object's local space.
    pub pos: Point,
    pub color: Color,
    /// 1 = opaque.
    #[serde(default = "one")]
    pub alpha: f64,
    /// Control points of the grid lines through the node, toward the next
    /// column, the previous column, the next row and the previous row (local
    /// space). None: straight lines to the neighbours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<[Point; 4]>,
}

/// Which handle of a node: toward the next column, previous column, next row, previous row.
pub const RIGHT: usize = 0;
pub const LEFT: usize = 1;
pub const DOWN: usize = 2;
pub const UP: usize = 3;

fn one() -> f64 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mesh {
    pub rows: u32,
    pub cols: u32,
    /// Row by row, (rows + 1) x (cols + 1) nodes.
    pub nodes: Vec<Node>,
}

impl Mesh {
    /// An even grid over `r`, every node `color`.
    pub fn grid(r: Rect, rows: u32, cols: u32, color: Color) -> Mesh {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let nodes = (0..=rows)
            .flat_map(|j| (0..=cols).map(move |i| Point::new(r.x0 + r.width() * i as f64 / cols as f64, r.y0 + r.height() * j as f64 / rows as f64)))
            .map(|pos| Node { pos, color, alpha: 1.0, handles: None })
            .collect();
        Mesh { rows, cols, nodes }
    }

    pub fn node(&self, row: u32, col: u32) -> &Node {
        &self.nodes[(row * (self.cols + 1) + col) as usize]
    }

    /// The neighbour of node (row, col) in handle direction `which`, if any.
    fn neighbour(&self, row: u32, col: u32, which: usize) -> Option<(u32, u32)> {
        match which {
            RIGHT if col < self.cols => Some((row, col + 1)),
            LEFT if col > 0 => Some((row, col - 1)),
            DOWN if row < self.rows => Some((row + 1, col)),
            UP if row > 0 => Some((row - 1, col)),
            _ => None,
        }
    }

    /// Where handle `which` of node (row, col) is: its own, or a third of the way to the neighbour.
    pub fn handle(&self, row: u32, col: u32, which: usize) -> Point {
        let n = self.node(row, col);
        if let Some(h) = n.handles {
            return h[which];
        }
        self.neighbour(row, col, which).map_or(n.pos, |(r, c)| n.pos.lerp(self.node(r, c).pos, 1.0 / 3.0))
    }

    /// All four handles of node `idx` as they stand (to start editing them).
    pub fn handles_of(&self, idx: usize) -> [Point; 4] {
        let (row, col) = ((idx / (self.cols as usize + 1)) as u32, (idx % (self.cols as usize + 1)) as u32);
        [RIGHT, LEFT, DOWN, UP].map(|w| self.handle(row, col, w))
    }

    /// Whether any grid line is curved.
    pub fn curved(&self) -> bool {
        self.nodes.iter().any(|n| n.handles.is_some())
    }

    /// The four sides of cell (row, col) as an envelope (top, right, bottom, left).
    pub fn cell(&self, row: u32, col: u32) -> crate::envelope::Sides {
        let p = |r: u32, c: u32| self.node(r, c).pos;
        let h = |r: u32, c: u32, w: usize| self.handle(r, c, w);
        let (j, i) = (row, col);
        [
            [p(j, i), h(j, i, RIGHT), h(j, i + 1, LEFT), p(j, i + 1)],
            [p(j, i + 1), h(j, i + 1, DOWN), h(j + 1, i + 1, UP), p(j + 1, i + 1)],
            [p(j + 1, i), h(j + 1, i, RIGHT), h(j + 1, i + 1, LEFT), p(j + 1, i + 1)],
            [p(j, i), h(j, i, DOWN), h(j + 1, i, UP), p(j + 1, i)],
        ]
    }

    pub fn average(&self) -> Color {
        let n = self.nodes.len().max(1) as f64;
        let s = self.nodes.iter().fold([0.0; 3], |a, x| {
            let c = x.color.to_rgb();
            [a[0] + c[0], a[1] + c[1], a[2] + c[2]]
        });
        Color::Rgb { r: s[0] / n, g: s[1] / n, b: s[2] / n }
    }

    /// The same mesh with `rows` x `cols` cells over the same area, colours
    /// taken from the old mesh at each new node.
    pub fn regrid(&self, rows: u32, cols: u32) -> Mesh {
        let area = self.nodes.iter().fold(Rect::from_points(self.nodes[0].pos, self.nodes[0].pos), |r, n| r.union_pt(n.pos));
        let mut m = Mesh::grid(area, rows, cols, Color::BLACK);
        for n in &mut m.nodes {
            if let Some([r, g, b, a]) = self.sample(n.pos) {
                (n.color, n.alpha) = (Color::Rgb { r, g, b }, a);
            }
        }
        m
    }

    /// The colour (RGB and alpha) at local point `p`, if inside the grid.
    pub fn sample(&self, p: Point) -> Option<[f64; 4]> {
        for j in 0..self.rows {
            for i in 0..self.cols {
                let q = [self.node(j, i), self.node(j, i + 1), self.node(j + 1, i + 1), self.node(j + 1, i)];
                if let Some((u, v)) = inverse_bilinear(p, q[0].pos, q[1].pos, q[2].pos, q[3].pos) {
                    let c = q.map(|n| {
                        let [r, g, b] = n.color.to_rgb();
                        [r, g, b, n.alpha]
                    });
                    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
                    return Some(std::array::from_fn(|k| lerp(lerp(c[0][k], c[1][k], u), lerp(c[3][k], c[2][k], u), v)));
                }
            }
        }
        None
    }

    /// The mesh drawn as a PNG over `area` (local space), `px` pixels on its longer side.
    // Limitation: the colours are mixed in RGB, so CMYK and spot colours become RGB in exports.
    // Curved cells are painted by walking them finely (slower than straight ones).
    fn png(&self, area: Rect, px: u32) -> Arc<[u8]> {
        thread_local! {
            static CACHE: std::cell::RefCell<Vec<((Mesh, [u64; 4]), Arc<[u8]>)>> = const { std::cell::RefCell::new(vec![]) };
        }
        let key = (self.clone(), [area.x0, area.y0, area.x1, area.y1].map(f64::to_bits));
        if let Some(hit) = CACHE.with_borrow(|c| c.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())) {
            return hit;
        }
        let k = px as f64 / area.width().max(area.height()).max(1e-9);
        let (w, h) = ((area.width() * k).ceil().max(1.0) as u32, (area.height() * k).ceil().max(1.0) as u32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        if self.curved() {
            // Curved cells: walk each cell finely and paint the pixels it covers.
            rgba.resize((w * h * 4) as usize, 0);
            for j in 0..self.rows {
                for i in 0..self.cols {
                    let sides = self.cell(j, i);
                    let corner = [self.node(j, i), self.node(j, i + 1), self.node(j + 1, i + 1), self.node(j + 1, i)].map(|n| {
                        let [r, g, b] = n.color.to_rgb();
                        [r, g, b, n.alpha]
                    });
                    let reach = sides.iter().flatten().map(|q| (*q - sides[0][0]).hypot()).fold(0.0, f64::max) * k;
                    let n = ((reach * 2.5) as usize).clamp(8, 4000);
                    for a in 0..=n {
                        for b in 0..=n {
                            let (u, v) = (a as f64 / n as f64, b as f64 / n as f64);
                            let q = crate::envelope::map(&sides, u, v);
                            let (x, y) = (((q.x - area.x0) * k) as i64, ((q.y - area.y0) * k) as i64);
                            if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
                                continue;
                            }
                            let lerp = |p: f64, q: f64, t: f64| p + (q - p) * t;
                            let c: [f64; 4] = std::array::from_fn(|ch| lerp(lerp(corner[0][ch], corner[1][ch], u), lerp(corner[3][ch], corner[2][ch], u), v));
                            let at = ((y as u32 * w + x as u32) * 4) as usize;
                            rgba[at..at + 4].copy_from_slice(&c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                        }
                    }
                }
            }
        } else {
            for y in 0..h {
                for x in 0..w {
                    let p = Point::new(area.x0 + (x as f64 + 0.5) / k, area.y0 + (y as f64 + 0.5) / k);
                    let c = self.sample(p).unwrap_or([0.0; 4]);
                    rgba.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                }
            }
        }
        let mut out = vec![];
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().and_then(|mut wr| wr.write_image_data(&rgba)).expect("PNG into memory");
        let png: Arc<[u8]> = out.into();
        CACHE.with_borrow_mut(|c| {
            if c.len() >= 16 {
                c.remove(0);
            }
            c.push((key, png.clone()));
        });
        png
    }
}

fn cross(a: Vec2, b: Vec2) -> f64 {
    a.x * b.y - a.y * b.x
}

/// (u, v) of `p` in the quad a-b-c-d (a at (0,0), b (1,0), c (1,1), d (0,1)), if inside.
fn inverse_bilinear(p: Point, a: Point, b: Point, c: Point, d: Point) -> Option<(f64, f64)> {
    let (e, f, g, h) = (b - a, d - a, a.to_vec2() - b.to_vec2() + c.to_vec2() - d.to_vec2(), p - a);
    let (k2, k1, k0) = (cross(g, f), cross(e, f) + cross(h, g), cross(h, e));
    let u_of = |v: f64| {
        let (dx, dy) = (e.x + g.x * v, e.y + g.y * v);
        if dx.abs() > dy.abs() { (h.x - f.x * v) / dx } else { (h.y - f.y * v) / dy }
    };
    let ok = |t: f64| (-1e-9..=1.0 + 1e-9).contains(&t);
    let candidates: Vec<f64> = if k2.abs() < 1e-12 {
        if k1.abs() < 1e-12 { vec![] } else { vec![-k0 / k1] }
    } else {
        let disc = k1 * k1 - 4.0 * k0 * k2;
        if disc < 0.0 {
            return None;
        }
        let w = disc.sqrt();
        vec![(-k1 - w) / (2.0 * k2), (-k1 + w) / (2.0 * k2)]
    };
    candidates.into_iter().filter(|v| ok(*v)).map(|v| (u_of(v), v)).find(|(u, _)| ok(*u)).map(|(u, v)| (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
}

/// Mesh pixels per object, on the longer side.
const PX: u32 = 384;

/// The drawable pieces of `s`, whose fill is mesh `m`: the mesh image clipped to it, then its outline.
pub fn expand(s: &Shape, m: &Mesh) -> Vec<Shape> {
    let local = outline::closed_only(&s.geometry.to_local_path());
    let area = m.nodes.iter().fold(local.bounding_box(), |r, n| r.union_pt(n.pos));
    let mut img = s.clone();
    img.geometry = Geometry::Image { w: area.width(), h: area.height(), png: m.png(area, PX) };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_blend_across_cells() {
        let r = Rect::new(0.0, 0.0, 100.0, 50.0);
        let mut m = Mesh::grid(r, 1, 2, Color::Rgb { r: 1.0, g: 1.0, b: 1.0 });
        assert_eq!(m.nodes.len(), 6);
        m.nodes[1].color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }; // top middle red
        let mid = m.sample(Point::new(50.0, 0.0)).unwrap();
        assert!((mid[1]).abs() < 1e-9, "the node's own colour at the node");
        let half = m.sample(Point::new(25.0, 0.0)).unwrap();
        assert!((half[1] - 0.5).abs() < 1e-9);
        assert!(m.sample(Point::new(150.0, 10.0)).is_none());
        // A skewed cell still maps back.
        m.nodes[4].pos = Point::new(60.0, 60.0);
        assert!(m.sample(Point::new(55.0, 45.0)).is_some());
        // Bend the top edge of the left cell up: the middle of that edge moves.
        let mut bent = Mesh::grid(Rect::new(0.0, 0.0, 100.0, 50.0), 1, 2, Color::BLACK);
        let mut h = bent.handles_of(0);
        h[RIGHT] = Point::new(16.0, -30.0);
        bent.nodes[0].handles = Some(h);
        assert!(bent.curved());
        let top_mid = crate::envelope::map(&bent.cell(0, 0), 0.5, 0.0);
        assert!(top_mid.y < -5.0, "{top_mid:?}");
        let area = Rect::new(0.0, -30.0, 100.0, 50.0);
        assert!(bent.png(area, 64).len() > 100);
        let finer = m.regrid(2, 4);
        assert_eq!(finer.nodes.len(), 15);
        // Drawn as one clipped image plus the outline.
        let mut s = Shape::new(Geometry::Ellipse { rx: 50.0, ry: 25.0 }, Affine::translate((50.0, 25.0)));
        s.fill = Fill::Mesh(Box::new(Mesh::grid(Rect::new(-50.0, -25.0, 50.0, 25.0), 2, 2, Color::BLACK)));
        let pieces = s.leaves();
        assert_eq!(pieces.len(), 2);
        assert!(matches!(pieces[0].geometry, Geometry::Image { .. }) && pieces[0].clip.len() == 1);
        let b = pieces[0].bbox();
        assert!(b.x0.abs() < 1e-9 && b.y0.abs() < 1e-9 && (b.x1 - 100.0).abs() < 1e-9 && (b.y1 - 50.0).abs() < 1e-9, "{b:?}");
    }
}
