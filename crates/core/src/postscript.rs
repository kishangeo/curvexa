//! PostScript fills: CorelDRAW's line-art texture fills (Bricks, Hatching,
//! Honeycomb, Fish Scale ...), drawn here as seamless vector pattern tiles in
//! the fill's ink over optional paper. They are not PostScript programs.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::pattern::Tile;
use crate::{Color, Fill, Geometry, Shape, Stroke};
use kurbo::{Affine, BezPath, Circle, Point, Shape as _};
use std::f64::consts::{PI, TAU};

pub const NAMES: [&str; 14] = ["Bricks", "Hatching", "Crosshatching", "Honeycomb", "Octagons", "Rings", "Spiderweb", "Stars", "Triangles", "Fish Scale", "Waves", "Basket Weave", "Diamonds", "Zigzag"];

/// The cell every tile is drawn in.
const C: f64 = 100.0;

fn poly(pts: &[(f64, f64)], close: bool) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(pts[0]);
    pts[1..].iter().for_each(|&q| p.line_to(q));
    if close {
        p.close_path();
    }
    p
}

fn lines(segs: &[((f64, f64), (f64, f64))]) -> BezPath {
    let mut p = BezPath::new();
    for &(a, b) in segs {
        p.move_to(a);
        p.line_to(b);
    }
    p
}

fn regular(cx: f64, cy: f64, r: f64, n: usize, turn: f64) -> Vec<(f64, f64)> {
    (0..n).map(|i| {
        let a = turn + TAU * i as f64 / n as f64;
        (cx + r * a.cos(), cy + r * a.sin())
    }).collect()
}

/// The cell's height (its width is always 100).
pub fn cell_height(name: &str) -> f64 {
    if name == "Honeycomb" { C / 3.0 * 3f64.sqrt() } else { C }
}

/// The outline drawing of PostScript fill `name` in its cell (100 wide).
pub fn drawing(name: &str) -> BezPath {
    let mut p = BezPath::new();
    match name {
        "Bricks" => {
            p.extend(lines(&[((0.0, 0.0), (C, 0.0)), ((0.0, 50.0), (C, 50.0)), ((50.0, 0.0), (50.0, 50.0)), ((0.0, 50.0), (0.0, C)), ((C, 50.0), (C, C))]));
        }
        "Hatching" => p.extend(lines(&[((0.0, C), (C, 0.0)), ((-50.0, 50.0), (50.0, -50.0)), ((50.0, 150.0), (150.0, 50.0))])),
        "Crosshatching" => p.extend(lines(&[((0.0, C), (C, 0.0)), ((0.0, 0.0), (C, C)), ((-50.0, 50.0), (50.0, -50.0)), ((50.0, 150.0), (150.0, 50.0)), ((-50.0, 50.0), (50.0, 150.0)), ((50.0, -50.0), (150.0, 50.0))])),
        "Honeycomb" => {
            // Flat-topped hexagons in a cell 3s wide and s*sqrt(3) high (see `cell_height`).
            let (sd, h) = (C / 3.0, cell_height("Honeycomb"));
            p.extend(poly(&[(0.0, h / 2.0), (sd / 2.0, 0.0), (1.5 * sd, 0.0), (2.0 * sd, h / 2.0), (1.5 * sd, h), (sd / 2.0, h), (0.0, h / 2.0)], false));
            p.extend(lines(&[((2.0 * sd, h / 2.0), (C, h / 2.0))]));
        }
        "Octagons" => {
            let s = C * 0.29;
            p.extend(poly(&[(s, 0.0), (C - s, 0.0), (C, s), (C, C - s), (C - s, C), (s, C), (0.0, C - s), (0.0, s)], true));
        }
        "Rings" => {
            for r in [12.0, 25.0, 38.0, 50.0] {
                p.extend(Circle::new((50.0, 50.0), r).to_path(0.1));
            }
        }
        "Spiderweb" => {
            for k in 0..8 {
                let a = TAU * k as f64 / 8.0;
                p.extend(lines(&[((50.0, 50.0), (50.0 + 50.0 * a.cos(), 50.0 + 50.0 * a.sin()))]));
            }
            for r in [12.0, 25.0, 38.0, 50.0] {
                p.extend(poly(&regular(50.0, 50.0, r, 8, 0.0), true));
            }
        }
        "Stars" => {
            for (cx, cy, r) in [(25.0, 25.0, 18.0), (75.0, 75.0, 18.0)] {
                let pts: Vec<(f64, f64)> = (0..10).map(|i| {
                    let a = -PI / 2.0 + PI * i as f64 / 5.0;
                    let rr = if i % 2 == 0 { r } else { r * 0.4 };
                    (cx + rr * a.cos(), cy + rr * a.sin())
                }).collect();
                p.extend(poly(&pts, true));
            }
        }
        "Triangles" => {
            p.extend(lines(&[((0.0, 0.0), (C, 0.0)), ((0.0, 50.0), (C, 50.0))]));
            p.extend(poly(&[(0.0, 50.0), (25.0, 0.0), (50.0, 50.0), (75.0, 0.0), (C, 50.0)], false));
            p.extend(poly(&[(0.0, C), (25.0, 50.0), (50.0, C), (75.0, 50.0), (C, C)], false));
        }
        "Fish Scale" => {
            // Overlapping half circles, rows offset by half a scale.
            for (cx, cy) in [(0.0, 50.0), (C, 50.0), (50.0, 0.0), (50.0, C)] {
                let mut arc = BezPath::new();
                kurbo::Arc::new(Point::new(cx, cy), (50.0, 50.0), 0.0, PI, 0.0).to_cubic_beziers(0.1, |a, b, c| {
                    if arc.elements().is_empty() {
                        arc.move_to((cx + 50.0, cy));
                    }
                    arc.curve_to(a, b, c);
                });
                p.extend(arc);
            }
        }
        "Waves" => {
            for y0 in [25.0, 75.0] {
                let pts: Vec<(f64, f64)> = (0..=40).map(|i| {
                    let x = i as f64 * C / 40.0;
                    (x, y0 + 10.0 * (TAU * x / C).sin())
                }).collect();
                p.extend(poly(&pts, false));
            }
        }
        "Basket Weave" => {
            // Quarters of three strands, turning a right angle from quarter to quarter.
            for d in [12.5, 25.0, 37.5] {
                p.extend(lines(&[((0.0, d), (50.0, d)), ((50.0 + d, 0.0), (50.0 + d, 50.0)), ((d, 50.0), (d, C)), ((50.0, 50.0 + d), (C, 50.0 + d))]));
            }
            p.extend(lines(&[((0.0, 0.0), (C, 0.0)), ((0.0, 50.0), (C, 50.0)), ((0.0, 0.0), (0.0, C)), ((50.0, 0.0), (50.0, C))]));
        }
        "Diamonds" => p.extend(poly(&[(50.0, 0.0), (C, 50.0), (50.0, C), (0.0, 50.0)], true)),
        "Zigzag" => {
            for y0 in [20.0, 70.0] {
                p.extend(poly(&[(0.0, y0), (25.0, y0 + 20.0), (50.0, y0), (75.0, y0 + 20.0), (C, y0)], false));
            }
        }
        _ => {}
    }
    p
}

fn subpaths(p: &BezPath) -> Vec<BezPath> {
    let mut out: Vec<BezPath> = vec![];
    for el in p.iter() {
        if matches!(el, kurbo::PathEl::MoveTo(_)) || out.is_empty() {
            out.push(BezPath::new());
        }
        out.last_mut().unwrap().push(el);
    }
    out
}

/// Pattern tile for PostScript fill `name`: lines `width` (cell units, of 100) in `ink` over `paper`.
pub fn tile(name: &str, ink: Color, paper: Option<Color>, width: f64) -> Tile {
    let mut shapes = vec![];
    if let Some(bg) = paper {
        let mut r = Shape::new(Geometry::Rect { w: C, h: cell_height(name), radius: 0.0 }, Affine::IDENTITY);
        (r.fill, r.stroke) = (Fill::Solid(bg), None);
        shapes.push(r);
    }
    // One shape per stroke, so overlapping outlines stay lines (drawn as one they would fill in).
    for sub in subpaths(&drawing(name)) {
        let mut l = Shape::new(Geometry::Path(sub), Affine::IDENTITY);
        (l.fill, l.stroke) = (Fill::None, Some(Stroke::solid(ink, width)));
        shapes.push(l);
    }
    Tile::Vector { shapes, cell: [C, cell_height(name)] }
}

/// Which PostScript fill a vector tile is, if it is one.
pub fn name_of(t: &Tile) -> Option<&'static str> {
    let Tile::Vector { shapes, cell } = t else { return None };
    if cell[0] != C {
        return None;
    }
    let mut all = BezPath::new();
    for sh in shapes.iter().filter(|s| s.stroke.is_some()) {
        let Geometry::Path(p) = &sh.geometry else { return None };
        all.extend(p.iter());
    }
    NAMES.iter().copied().find(|n| drawing(n) == all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fill_draws_inside_its_cell_and_is_recognised() {
        for n in NAMES {
            let d = drawing(n);
            assert!(!d.elements().is_empty(), "{n}");
            let b = d.bounding_box();
            assert!(b.width() > 10.0 && b.height() > 10.0 && b.x0 > -60.0 && b.y1 < 160.0, "{n}: {b:?}");
            let t = tile(n, Color::BLACK, Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)), 3.0);
            assert_eq!(name_of(&t), Some(n));
        }
    }
}
