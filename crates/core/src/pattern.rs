//! Pattern fills: a tile repeated across an object (two-colour bitmap
//! patterns, full-colour vector patterns, and bitmap patterns). Drawn by
//! turning the fill into vector pieces clipped to the object, so every
//! output format gets the same result.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Fill, Geometry, Shape, outline};
use kurbo::{Affine, BezPath, Rect, Shape as _};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub tile: Tile,
    /// Tile size in the object's local units (points for objects made in Curvexa).
    pub w: f64,
    pub h: f64,
    /// Tiles turned by this many degrees, counter-clockwise.
    #[serde(default, skip_serializing_if = "crate::text::is_zero")]
    pub angle: f64,
    /// Each row (or column, with `shift_columns`) moved along by this share of a tile, 0..1.
    #[serde(default, skip_serializing_if = "crate::text::is_zero")]
    pub offset: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shift_columns: bool,
    /// Every second column flipped left to right / every second row flipped top to bottom.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror_x: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror_y: bool,
    /// A corner where tiles meet, in the object's own space; the rows and columns run both ways from it.
    #[serde(default)]
    pub origin: [f64; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Tile {
    /// A two-colour bitmap: rows of '#' (foreground) and '.' (background);
    /// no background colour leaves those pixels clear.
    TwoColor { rows: Vec<String>, fore: Color, back: Option<Color> },
    /// Full-colour vector tile: `shapes` drawn in a cell (0, 0)-(`cell`),
    /// which is scaled to the tile size.
    Vector { shapes: Vec<Shape>, cell: [f64; 2] },
    /// A PNG stretched over each tile.
    Bitmap {
        #[serde(with = "crate::b64")]
        png: std::sync::Arc<[u8]>,
    },
}

/// Names of the built-in two-colour patterns.
pub const PRESETS: [&str; 8] = ["Checker", "Dots", "Stripes", "Diagonal stripes", "Grid", "Bricks", "Crosshatch", "Waves"];

/// Built-in two-colour pattern `name` as 16 x 16 rows.
pub fn preset(name: &str) -> Vec<String> {
    let front = |u: f64, v: f64| match name {
        "Checker" => (u < 0.5) == (v < 0.5),
        "Dots" => ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt() < 0.3,
        "Stripes" => v < 0.5,
        "Diagonal stripes" => (u + v).rem_euclid(1.0) < 0.5,
        "Grid" => u < 0.13 || v < 0.13,
        "Bricks" => {
            let uu = if v < 0.5 { u } else { (u + 0.5).rem_euclid(1.0) };
            v.rem_euclid(0.5) < 0.07 || uu < 0.07
        }
        "Crosshatch" => (u + v).rem_euclid(0.5) < 0.1 || (u - v).rem_euclid(0.5) < 0.1,
        "Waves" => ((v - 0.5) - 0.2 * (u * std::f64::consts::TAU).sin()).abs() < 0.12,
        _ => false,
    };
    (0..16).map(|y| (0..16).map(|x| if front((x as f64 + 0.5) / 16.0, (y as f64 + 0.5) / 16.0) { '#' } else { '.' }).collect()).collect()
}

/// Most tiles drawn; a finer pattern falls back to a plain fill.
const MAX_TILES: usize = 20_000;
const MAX_BITMAP_TILES: usize = 2_000;

impl Pattern {
    /// `tile` repeated every `w` x `h`, upright and unshifted.
    pub fn new(tile: Tile, w: f64, h: f64) -> Pattern {
        Pattern { tile, w, h, angle: 0.0, offset: 0.0, shift_columns: false, mirror_x: false, mirror_y: false, origin: [0.0, 0.0] }
    }

    /// A colour standing in for the whole pattern (when it cannot be drawn tile by tile).
    pub fn average(&self) -> Color {
        match &self.tile {
            Tile::TwoColor { fore, .. } => *fore,
            Tile::Vector { shapes, .. } => shapes.iter().flat_map(Shape::leaves).find_map(|l| match l.fill {
                Fill::Solid(c) => Some(c),
                _ => None,
            }).unwrap_or(Color::cmyk(0.0, 0.0, 0.0, 0.3)),
            Tile::Bitmap { .. } => Color::cmyk(0.0, 0.0, 0.0, 0.3),
        }
    }

    /// Where each tile goes (object-local), for tiles covering `area`.
    fn places(&self, area: Rect) -> Option<Vec<Affine>> {
        let (w, h) = (self.w.max(1e-6), self.h.max(1e-6));
        let turn = Affine::translate((self.origin[0], self.origin[1])) * Affine::rotate(-self.angle.to_radians());
        let r = (turn.inverse() * area.to_path(0.1)).bounding_box();
        // One spare tile each way covers the room a row or column offset opens up.
        let spare = if self.offset != 0.0 { 1 } else { 0 };
        let (i0, i1) = ((r.x0 / w).floor() as i64 - spare, (r.x1 / w).ceil() as i64);
        let (j0, j1) = ((r.y0 / h).floor() as i64 - spare, (r.y1 / h).ceil() as i64);
        let count = ((i1 - i0).max(0) * (j1 - j0).max(0)) as usize;
        let cap = if matches!(self.tile, Tile::Bitmap { .. }) { MAX_BITMAP_TILES } else { MAX_TILES };
        let p = self.clone();
        (count <= cap).then(|| {
            (j0..j1)
                .flat_map(|j| (i0..i1).map(move |i| (i, j)))
                .map(|(i, j)| {
                    let (mut x, mut y) = (i as f64 * w, j as f64 * h);
                    if p.shift_columns { y += (i as f64 * p.offset).rem_euclid(1.0) * h } else { x += (j as f64 * p.offset).rem_euclid(1.0) * w }
                    let flip_x = p.mirror_x && i.rem_euclid(2) == 1;
                    let flip_y = p.mirror_y && j.rem_euclid(2) == 1;
                    let flip = Affine::translate((if flip_x { w } else { 0.0 }, if flip_y { h } else { 0.0 }))
                        * Affine::scale_non_uniform(if flip_x { -1.0 } else { 1.0 }, if flip_y { -1.0 } else { 1.0 });
                    turn * Affine::translate((x, y)) * flip
                })
                .collect()
        })
    }
}

/// The drawable pieces of `s`, whose fill is `p`: the tiles clipped to it, then its outline.
// Limitation: tiles are anchored in the object's own space and turn with it (CorelDRAW's
// "transform with object"); outlines inside vector tiles keep their width whatever the tile size.
pub fn expand(s: &Shape, p: &Pattern) -> Vec<Shape> {
    let local = outline::closed_only(&s.geometry.to_local_path());
    let area = local.bounding_box();
    let mut clip = s.clip.clone();
    clip.push((s.transform * local.clone(), s.even_odd));
    let piece = |geometry: Geometry, at: Affine, fill: Fill| {
        let mut x = s.clone();
        (x.geometry, x.transform, x.fill, x.stroke, x.clip) = (geometry, s.transform * at, fill, None, clip.clone());
        x
    };
    let mut out = vec![];
    match p.places(area) {
        None => {
            let mut plain = s.clone();
            (plain.fill, plain.stroke) = (Fill::Solid(p.average()), None);
            out.push(plain);
        }
        Some(places) => match &p.tile {
            Tile::TwoColor { rows, fore, back } => {
                if let Some(b) = back {
                    out.push(piece(Geometry::Path(local.clone()), Affine::IDENTITY, Fill::Solid(*b)));
                }
                // The foreground pixels of one tile, as runs of squares, then every tile in one path.
                let (n, m) = (rows.len().max(1) as f64, rows.iter().map(|r| r.chars().count()).max().unwrap_or(1).max(1) as f64);
                let mut cell = BezPath::new();
                // Runs of '#' in each row; a run repeated on the rows below grows one taller square.
                let runs = |row: &str| {
                    let px: Vec<bool> = row.chars().map(|c| c == '#').collect();
                    let mut out = vec![];
                    let mut x = 0;
                    while x < px.len() {
                        let start = x;
                        while x < px.len() && px[x] {
                            x += 1;
                        }
                        if x > start {
                            out.push((start, x));
                        }
                        x += 1;
                    }
                    out
                };
                let mut open: Vec<(usize, usize, usize)> = vec![]; // (x0, x1, first row)
                for y in 0..=rows.len() {
                    let mut now = rows.get(y).map_or(vec![], |r| runs(r));
                    let mut still = vec![];
                    for (x0, x1, y0) in open {
                        if let Some(k) = now.iter().position(|r| *r == (x0, x1)) {
                            now.remove(k);
                            still.push((x0, x1, y0));
                        } else {
                            cell.extend(Rect::new(x0 as f64 / m * p.w, y0 as f64 / n * p.h, x1 as f64 / m * p.w, y as f64 / n * p.h).path_elements(0.1));
                        }
                    }
                    still.extend(now.into_iter().map(|(x0, x1)| (x0, x1, y)));
                    open = still;
                }
                let all: BezPath = places.iter().flat_map(|t| (*t * cell.clone()).into_iter()).collect();
                out.push(piece(Geometry::Path(all), Affine::IDENTITY, Fill::Solid(*fore)));
            }
            Tile::Vector { shapes, cell } => {
                let fit = Affine::scale_non_uniform(p.w / cell[0].max(1e-6), p.h / cell[1].max(1e-6));
                for l in shapes.iter().flat_map(Shape::leaves).filter(|l| l.shadow.is_none()) {
                    let one = fit * l.to_path();
                    let all: BezPath = places.iter().flat_map(|t| (*t * one.clone()).into_iter()).collect();
                    let mut x = piece(Geometry::Path(all), Affine::IDENTITY, l.fill.clone());
                    // Outlines scale with the tile, as the shapes do.
                    let k = (p.w / cell[0].max(1e-6) * p.h / cell[1].max(1e-6)).abs().sqrt();
                    let stroke = l.stroke.clone().map(|mut st| {
                        st.width *= k;
                        st
                    });
                    (x.stroke, x.opacity, x.even_odd) = (stroke, s.opacity * l.opacity, l.even_odd);
                    out.push(x);
                }
            }
            Tile::Bitmap { png } => {
                // A hair larger than the tile, so anti-aliased edges leave no seam between tiles.
                let (w, h) = (p.w * 1.004, p.h * 1.004);
                for t in places {
                    out.push(piece(Geometry::Image { w, h, png: png.clone() }, t, Fill::None));
                }
            }
        },
    }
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
    use kurbo::Point;

    /// A picture keeps its own look whatever fill it carries (files give some a pattern).
    #[test]
    fn a_picture_has_no_fill() {
        let mut s = Shape::new(Geometry::Image { w: 40.0, h: 20.0, png: vec![].into() }, Affine::IDENTITY);
        s.fill = Fill::Pattern(Box::new(Pattern::new(Tile::TwoColor { rows: preset("Checker"), fore: Color::BLACK, back: None }, 10.0, 10.0)));
        let pieces = s.leaves();
        assert!(pieces.len() == 1 && matches!(pieces[0].geometry, Geometry::Image { .. }) && pieces[0].fill == Fill::None);
    }

    #[test]
    fn two_colour_and_vector_tiles() {
        let rows = preset("Checker");
        assert_eq!((rows.len(), rows[0].len(), &rows[0][..9]), (16, 16, "########."));
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 20.0, radius: 0.0 }, Affine::translate((100.0, 100.0)));
        let p = Pattern::new(Tile::TwoColor { rows, fore: Color::BLACK, back: Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)) }, 10.0, 10.0);
        sq.fill = Fill::Pattern(Box::new(p.clone()));
        let pieces = sq.leaves();
        assert_eq!(pieces.len(), 3, "background, foreground, outline");
        assert_eq!(pieces[1].bbox(), Rect::new(100.0, 100.0, 140.0, 120.0));
        assert_eq!(pieces[1].clip.len(), 1, "clipped to the object");
        assert_eq!(pieces[2].fill, Fill::None);
        // 8 tiles of 2 squares each.
        let squares = pieces[1].to_path().elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
        assert_eq!(squares, 8 * 2);
        // A vector tile: one piece per tile shape, covering the object.
        let mut dot = Shape::new(Geometry::Ellipse { rx: 2.0, ry: 2.0 }, Affine::translate((2.5, 2.5)));
        dot.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let v = Pattern { angle: 45.0, ..Pattern::new(Tile::Vector { shapes: vec![dot], cell: [5.0, 5.0] }, 10.0, 10.0) };
        sq.fill = Fill::Pattern(Box::new(v));
        let pieces = sq.leaves();
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].bbox().contains(Point::new(120.0, 110.0)));
        // Half-tile row offset and mirrored columns: brick-like placement, flipped tiles.
        let shifted = Pattern { offset: 0.5, mirror_x: true, ..p.clone() };
        let places = shifted.places(Rect::new(0.0, 0.0, 20.0, 20.0)).unwrap();
        assert!(places.iter().any(|t| (t.translation().x - 5.0).abs() < 1e-9 && (t.translation().y - 10.0).abs() < 1e-9), "row 1 starts half a tile along");
        assert!(places.iter().any(|t| t.as_coeffs()[0] < 0.0), "some tiles are flipped");
        // Far too many tiles: a plain fill instead.
        sq.fill = Fill::Pattern(Box::new(Pattern { w: 0.01, h: 0.01, ..p }));
        assert_eq!(sq.leaves()[0].fill, Fill::Solid(Color::BLACK));
    }
}
