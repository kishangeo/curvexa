//! Contours: concentric copies of an object's outline, stepping inward or
//! outward, with colours blending toward a final fill and outline colour.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::blend::{ease, mix, mix_fill, style};
use crate::{BoolOp, Color, Fill, Geometry, Shape, boolean, outline};
use kurbo::{Affine, BezPath};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    /// Steps grow outward from the object, drawn behind it.
    #[default]
    Outside,
    /// `steps` steps shrink inward, drawn on top.
    Inside,
    /// As many inward steps as fit, down to the centre.
    Center,
}

/// How the corners of the steps are shaped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corners {
    #[default]
    Round,
    /// Sharp corners (mitred, up to 4 times the offset out).
    Miter,
    Bevel,
}

/// The finer settings of a contour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Options {
    #[serde(default)]
    pub corners: Corners,
    /// Spacing of the steps: 0 even, positive bunches them toward the object (see [`crate::blend::ease`]).
    #[serde(default)]
    pub accel: f64,
    /// How quickly the colours change, the same way.
    #[serde(default)]
    pub color_accel: f64,
}

/// The filled area of `path` grown by `d` (shrunk when negative), with `corners`.
/// `even_odd` reads the outline with the even-odd rule (holes from overlaps).
pub fn offset(path: &BezPath, d: f64, corners: Corners, even_odd: bool) -> BezPath {
    let mut closed = outline::closed_only(path);
    if even_odd && !closed.elements().is_empty() {
        // The same area as plain outlines, so the non-zero offsetting below keeps its holes.
        if let Ok(res) = linesweeper::binary_op(&closed, &closed, linesweeper::FillRule::EvenOdd, linesweeper::BinaryOp::Union) {
            closed = res.contours().flat_map(|c| c.path.iter()).collect();
        }
    }
    if d.abs() < 1e-9 || closed.elements().is_empty() {
        return closed;
    }
    let join = match corners {
        Corners::Round => kurbo::Join::Round,
        Corners::Miter => kurbo::Join::Miter,
        Corners::Bevel => kurbo::Join::Bevel,
    };
    let pen = kurbo::Stroke::new(2.0 * d.abs()).with_join(join).with_miter_limit(4.0);
    let ring = kurbo::stroke(closed.iter(), &pen, &Default::default(), (d.abs() * 0.01).clamp(0.01, 0.25));
    boolean(&closed, &ring, if d > 0.0 { BoolOp::Union } else { BoolOp::Difference }).unwrap_or_default()
}

/// Most steps a centre contour makes before giving up.
const MAX_STEPS: u32 = 500;

/// The contour steps around `base`, in the contour's local space, in drawing order
/// (back to front, not including `base`).
pub fn steps(base: &Shape, dir: Direction, steps: u32, gap: f64, fill: Option<Color>, line: Option<Color>, opts: Options) -> Vec<Shape> {
    // Offsetting is slow and the canvas redraws often, so recent results are kept.
    // Limitation: linear scan of the last 64 contours per thread; key by a hash if documents hold hundreds.
    type Key = (Shape, Direction, u32, f64, Option<Color>, Option<Color>, Options);
    thread_local! {
        static CACHE: std::cell::RefCell<Vec<(Key, Vec<Shape>)>> = const { std::cell::RefCell::new(vec![]) };
    }
    let key: Key = (base.clone(), dir, steps, gap, fill, line, opts);
    if let Some(hit) = CACHE.with_borrow(|c| c.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())) {
        return hit;
    }
    let out = compute(base, dir, steps, gap, fill, line, opts);
    CACHE.with_borrow_mut(|c| {
        if c.len() >= 64 {
            c.remove(0);
        }
        c.push((key, out.clone()));
    });
    out
}

fn compute(base: &Shape, dir: Direction, steps: u32, gap: f64, fill: Option<Color>, line: Option<Color>, opts: Options) -> Vec<Shape> {
    let path = base.to_path();
    let gap = gap.abs().max(0.01);
    let sign = if dir == Direction::Outside { 1.0 } else { -1.0 };
    let at = |d: f64| offset(&path, sign * d, opts.corners, base.even_odd);
    // How many steps: as asked, or for a centre contour as many as fit at even spacing.
    let count = match dir {
        Direction::Center => (1..=MAX_STEPS).take_while(|i| !at(gap * *i as f64).elements().is_empty()).count() as u32,
        _ => steps.min(MAX_STEPS),
    };
    // Accelerated spacing keeps the same total reach.
    let reach = gap * count as f64;
    let paths: Vec<BezPath> = (1..=count)
        .map(|i| at(reach * ease(i as f64 / count.max(1) as f64, opts.accel)))
        .take_while(|p| !p.elements().is_empty())
        .collect();
    let look = style(base);
    let target = fill.map_or(look.fill.clone(), Fill::Solid);
    let n = paths.len() as f64;
    let mut out: Vec<Shape> = paths
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let t = ease((i + 1) as f64 / n, opts.color_accel);
            let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
            s.fill = mix_fill(&look.fill, &target, t);
            s.stroke = look.stroke.clone().map(|mut st| {
                st.color = mix(st.color, line.unwrap_or(st.color), t);
                st
            });
            (s.opacity, s.blend) = (look.opacity, look.blend);
            s
        })
        .collect();
    if dir == Direction::Outside {
        out.reverse(); // the widest at the back
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    #[test]
    fn offsets_grow_and_shrink() {
        let sq = kurbo::Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        let out = offset(&sq, 10.0, Corners::Round, false).bounding_box();
        assert!((out.x0 + 10.0).abs() < 0.1 && (out.x1 - 110.0).abs() < 0.1, "{out:?}");
        // Mitred corners stay square; round ones are cut back.
        let sharp = offset(&sq, 10.0, Corners::Miter, false);
        assert!(sharp.contains(kurbo::Point::new(-9.0, -9.0)) && !offset(&sq, 10.0, Corners::Round, false).contains(kurbo::Point::new(-9.0, -9.0)));
        // An even-odd ring (two squares) keeps its hole.
        let mut ring = sq.clone();
        ring.extend(kurbo::Rect::new(30.0, 30.0, 70.0, 70.0).to_path(0.1));
        assert!(!offset(&ring, 2.0, Corners::Round, true).contains(kurbo::Point::new(50.0, 50.0)));
        let inn = offset(&sq, -10.0, Corners::Round, false).bounding_box();
        assert!((inn.x0 - 10.0).abs() < 0.1 && (inn.x1 - 90.0).abs() < 0.1, "{inn:?}");
        assert!(offset(&sq, -60.0, Corners::Round, false).elements().is_empty(), "shrunk away");
    }

    #[test]
    fn steps_and_colours() {
        let mut base = Shape::new(Geometry::Rect { w: 100.0, h: 100.0, radius: 0.0 }, Affine::IDENTITY);
        base.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        let centre = steps(&base, Direction::Center, 0, 10.0, Some(white), None, Options::default());
        assert_eq!(centre.len(), 4, "10, 20, 30, 40 in; 50 leaves nothing");
        assert_eq!(centre.last().unwrap().fill, Fill::Solid(white));
        let out = steps(&base, Direction::Outside, 3, 5.0, None, None, Options::default());
        assert_eq!(out.len(), 3);
        assert!(out[0].bbox().width() > out[2].bbox().width(), "widest first");
    }
}
