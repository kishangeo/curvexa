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
    if d.abs() < 1e-9 {
        return area(closed, even_odd);
    }
    // Detail much finer than the offset cannot show in it, but costs minutes: every point of a
    // brush stroke makes an arc that crosses hundreds of others.
    let fewer = |p: BezPath| if p.elements().len() > 200 { crate::nodes::reduce(&p, d.abs() * 0.005) } else { p };
    // What is left of traced or distorted artwork may still be a tangle.
    // Limitation: its corners are always round.
    let measured = |p: &BezPath, even_odd: bool| if p.elements().len() > 1000 { crate::field::offset(p, d, even_odd) } else { None };
    if closed.elements().len() > 1000 {
        closed = fewer(closed);
        if let Some(p) = measured(&closed, even_odd) {
            return p;
        }
    }
    let outline = fewer(area(closed, even_odd));
    measured(&outline, false).unwrap_or_else(|| grow(&outline, d, corners))
}

/// The filled area of `path` as plain outlines round it, so offsetting keeps the holes of an
/// even-odd path, and follows the silhouette of overlapping pieces (an extrusion's thousand
/// faces), not every edge inside it.
fn area(closed: BezPath, even_odd: bool) -> BezPath {
    use linesweeper::{BinaryOp, FillRule};
    let pieces = closed.elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
    if pieces == 0 || (pieces == 1 && !even_odd) {
        return closed;
    }
    // The last one is kept: dragging a contour asks for the same area at every move.
    thread_local! {
        static LAST: std::cell::RefCell<Option<(BezPath, bool, BezPath)>> = const { std::cell::RefCell::new(None) };
    }
    if let Some(a) = LAST.with_borrow(|l| l.as_ref().filter(|l| l.1 == even_odd && l.0 == closed).map(|l| l.2.clone())) {
        return a;
    }
    let rule = if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
    let a = crate::sweep(&closed, &closed, rule, BinaryOp::Union).unwrap_or_else(|_| closed.clone());
    LAST.set(Some((closed, even_odd, a.clone())));
    a
}

/// Outlines from [`area`] moved out by `d` (in when negative).
fn grow(closed: &BezPath, d: f64, corners: Corners) -> BezPath {
    if closed.elements().is_empty() {
        return BezPath::new();
    }
    let join = match corners {
        Corners::Round => kurbo::Join::Round,
        Corners::Miter => kurbo::Join::Miter,
        Corners::Bevel => kurbo::Join::Bevel,
    };
    let pen = kurbo::Stroke::new(2.0 * d.abs()).with_join(join).with_miter_limit(4.0);
    let ring = outline::swept(closed, &pen, (d.abs() * 0.01).clamp(0.01, 0.25));
    boolean(closed, &ring, if d > 0.0 { BoolOp::Union } else { BoolOp::Difference }).unwrap_or_default()
}

/// Most steps a centre contour makes before giving up.
const MAX_STEPS: u32 = 500;

/// The contour steps around `base`, in the contour's local space, in drawing order
/// (back to front, not including `base`).
pub fn steps(base: &Shape, dir: Direction, steps: u32, gap: f64, fill: Option<Color>, line: Option<Color>, opts: Options) -> Vec<Shape> {
    // Offsetting is slow and the canvas redraws often, so recent results are kept.
    // Limitation: linear scan of the last 1024 contours per thread; key by a hash if documents hold thousands.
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
        if c.len() >= 1024 {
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
        Direction::Center => {
            let (mut fits, mut empty) = (0, MAX_STEPS + 1);
            while empty - fits > 1 {
                let mid = (fits + empty) / 2;
                if at(gap * mid as f64).elements().is_empty() { empty = mid } else { fits = mid }
            }
            fits
        }
        _ => steps.min(MAX_STEPS),
    };
    // Accelerated spacing keeps the same total reach.
    let reach = gap * count as f64;
    let paths: Vec<BezPath> = (1..=count)
        .map(|i| at(reach * ease(i as f64 / count.max(1) as f64, opts.accel)))
        .take_while(|p| !p.elements().is_empty())
        .collect();
    let mut look = style(base);
    // Rings with nothing to show (round a picture, say) are thin lines.
    if look.fill == Fill::None && look.stroke.is_none() && fill.is_none() {
        look.stroke = Some(crate::Stroke::solid(line.unwrap_or(Color::BLACK), 0.5));
    }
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

    /// Contours, checked point by point: what lies nearer than the offset is in it.
    #[test]
    fn offsets_are_right_everywhere() {
        use crate::tests::{drawn, inside, lines, random, seeds};
        use kurbo::{Point, Shape as _};
        let (first, many) = seeds(40);
        let mut wrong = vec![];
        for seed in first..first + many {
            let mut rnd = random(seed);
            let mut a = drawn(&mut rnd);
            for _ in 0..(rnd() * 3.0) as usize {
                a.extend(drawn(&mut rnd));
            }
            let a = area(crate::close_subpaths(&a), false);
            if a.elements().is_empty() {
                continue; // no such font on this machine
            }
            let size = a.bounding_box().width().min(a.bounding_box().height());
            let d = size * [0.01, 0.05, 0.2, 0.5][(rnd() * 4.0) as usize] * if rnd() < 0.5 { 1.0 } else { -1.0 };
            let r = offset(&a, d, Corners::Round, false);
            let (la, lr) = (lines(&a, 0.002), lines(&r, 0.002));
            let all = a.bounding_box().inflate(d.abs() * 1.3, d.abs() * 1.3);
            let mut off = vec![];
            for _ in 0..400 {
                let p = Point::new(all.x0 + rnd() * all.width(), all.y0 + rnd() * all.height());
                let far = la.iter().map(|(a, b)| kurbo::ParamCurveNearest::nearest(&kurbo::Line::new(*a, *b), p, 1e-9).distance_sq).fold(f64::MAX, f64::min).sqrt();
                let far = if inside(&la, p) { -far } else { far };
                if (far - d).abs() > 0.03 * d.abs() + 0.05 && inside(&lr, p) != (far < d) {
                    off.push(p);
                }
            }
            if !off.is_empty() {
                wrong.push(format!("{seed} by {d:.2}: {} points", off.len()));
                if let Ok(to) = std::env::var("SHAPING_SVG") {
                    let svg = [(&a, "#00f"), (&r, "#f00")].iter().map(|(p, c)| format!("<path d='{}' fill='{c}' fill-opacity='.25' stroke='{c}' stroke-width='.1'/>", p.to_svg())).collect::<String>();
                    let marks = off.iter().map(|p| format!("<circle cx='{}' cy='{}' r='.4'/>", p.x, p.y)).collect::<String>();
                    std::fs::write(format!("{to}/c{seed}.svg"), format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='{} {} {} {}' width='600' height='600'>{svg}{marks}</svg>", all.x0, all.y0, all.width(), all.height())).unwrap();
                }
            }
        }
        println!("{} wrong {:?}", wrong.len(), &wrong[..wrong.len().min(40)]);
        assert!(wrong.is_empty());
    }
    use kurbo::Shape as _;

    #[test]
    fn overlapping_pieces_are_contoured_as_one() {
        // Two squares side by side, overlapping: 160 x 100 together.
        let mut two = kurbo::Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        two.extend(kurbo::Rect::new(60.0, 0.0, 160.0, 100.0).to_path(0.1).iter());
        let inner = offset(&two, -30.0, Corners::Round, false);
        assert_eq!(inner.bounding_box().inflate(30.0, 30.0).size(), kurbo::Size::new(160.0, 100.0));
        assert!((inner.area().abs() - 100.0 * 40.0).abs() < 1.0, "{}", inner.area());
        // As many centre steps as fit: 50 deep, 9 apart.
        let base = Shape::new(Geometry::Path(two), Affine::IDENTITY);
        assert_eq!(steps(&base, Direction::Center, 0, 9.0, None, None, Options::default()).len(), 5);
    }

    #[test]
    fn a_long_brush_stroke_is_contoured_quickly() {
        // A scribble's outline: 8000 points along a looping ribbon.
        let at = |i: usize, w: f64| {
            let t = i as f64 / 4000.0 * 25.0;
            kurbo::Point::new(300.0 + t * 12.0 + (90.0 + w) * t.cos(), 300.0 + (120.0 + w) * (t * 1.3).sin())
        };
        let mut p = BezPath::new();
        p.move_to(at(0, 0.0));
        (1..4000).for_each(|i| p.line_to(at(i, 0.0)));
        (0..4000).rev().for_each(|i| p.line_to(at(i, 6.0)));
        p.close_path();
        let clock = std::time::Instant::now();
        let out = offset(&p, 40.0, Corners::Round, false);
        let (a, b) = (p.bounding_box().inflate(40.0, 40.0), out.bounding_box());
        assert!((a.x0 - b.x0).abs().max((a.y0 - b.y0).abs()).max((a.x1 - b.x1).abs()).max((a.y1 - b.y1).abs()) < 0.6, "{a:?} {b:?}");
        assert!(clock.elapsed().as_secs() < 20, "took {:?}", clock.elapsed());
    }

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
