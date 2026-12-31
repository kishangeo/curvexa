//! Outlines: width, colour, dashes, caps, joins and arrowheads; and which
//! parts of a path fill.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::Color;
use kurbo::{Affine, BezPath, PathEl, Point, Shape as _};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// An arrowhead: its outline with the tip at the origin and the line coming
/// in from -x, in points; and how far back from the tip the line is cut so
/// its end does not poke out of the head.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Arrow {
    pub head: BezPath,
    pub cut: f64,
}

impl Arrow {
    /// Tools > Create > Arrowhead: a drawn shape (page space) as an arrowhead.
    /// Its right-most point is the tip; it is scaled to four times `width`
    /// long (at least 1 mm), and the line stops half-way into it.
    pub fn from_shape(path: &BezPath, width: f64) -> Option<Arrow> {
        let r = kurbo::Shape::bounding_box(path);
        if !(r.width() > 1e-6 && r.height() > 1e-6) {
            return None;
        }
        let size = (width.max(0.7) * 4.0).max(72.0 / 25.4);
        let k = size / r.width();
        let head = kurbo::Affine::scale(k) * kurbo::Affine::translate((-r.x1, -r.center().y)) * path.clone();
        Some(Arrow { head, cut: size * 0.5 })
    }

    /// CorelDRAW's plain arrow for an outline `width` (points): four widths
    /// long, at least 1 mm, with a notched back.
    pub fn standard(width: f64) -> Arrow {
        let size = (width.max(0.7) * 4.0).max(72.0 / 25.4);
        let mut head = BezPath::new();
        head.move_to((0.0, 0.0));
        head.line_to((-size, size * 0.4));
        head.line_to((-size * 0.7, 0.0));
        head.line_to((-size, -size * 0.4));
        head.close_path();
        Arrow { head, cut: size * 0.5 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub color: Color,
    /// Points; 0 = hairline.
    pub width: f64,
    /// Alternating on/off lengths in multiples of the width; empty = solid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dash: Vec<f64>,
    /// How far into the dash pattern the line begins, in multiples of the width.
    #[serde(default, skip_serializing_if = "is_default")]
    pub dash_start: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub cap: Cap,
    #[serde(default, skip_serializing_if = "is_default")]
    pub join: Join,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_arrow: Option<Arrow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_arrow: Option<Arrow>,
    /// The outline lies behind the fill, so only its outer half shows.
    #[serde(default, skip_serializing_if = "is_default")]
    pub behind: bool,
    /// The width follows the object when it is scaled.
    #[serde(default, skip_serializing_if = "is_default")]
    pub scale: bool,
    /// Mitered corners sharper than this many degrees are cut off (0 = CorelDRAW's 5 degrees).
    #[serde(default, skip_serializing_if = "is_default")]
    pub miter: f64,
    /// A flat (calligraphic) nib: its thickness as a part of the width (0..1) and its angle
    /// in degrees, anticlockwise. None is the round nib.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nib: Option<(f64, f64)>,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

impl Stroke {
    pub fn solid(color: Color, width: f64) -> Stroke {
        Stroke { color, width, dash: vec![], dash_start: 0.0, cap: Cap::Butt, join: Join::Miter, start_arrow: None, end_arrow: None, behind: false, scale: false, miter: 0.0, nib: None }
    }

    /// The miter limit in degrees (CorelDRAW's default is 5).
    pub fn miter_degrees(&self) -> f64 {
        if self.miter > 0.0 { self.miter } else { 5.0 }
    }

    /// The miter limit as renderers, PostScript and PDF take it: the longest spike, in line widths.
    pub fn miter_ratio(&self) -> f64 {
        1.0 / (self.miter_degrees().to_radians() / 2.0).sin().max(0.01)
    }

    /// Dash lengths in points (a hairline dashes as if 1 pt wide), or empty.
    pub fn dash_lengths(&self) -> Vec<f64> {
        let unit = if self.width > 0.0 { self.width } else { 1.0 };
        let v: Vec<f64> = self.dash.iter().map(|d| d * unit).collect();
        // An odd count repeats, as in PostScript and SVG; all-zero is solid.
        if v.iter().all(|&d| d <= 0.0) {
            return vec![];
        }
        if v.len() % 2 == 1 { [v.clone(), v].concat() } else { v }
    }

    /// How far into [`Stroke::dash_lengths`] the line begins, in points: 0 up to one whole pattern.
    pub fn dash_offset(&self) -> f64 {
        let whole: f64 = self.dash_lengths().iter().sum();
        let at = self.dash_start * if self.width > 0.0 { self.width } else { 1.0 };
        if whole > 0.0 && at.is_finite() { at.rem_euclid(whole) } else { 0.0 }
    }
}

/// The area a line along `path` covers. Where a line is wider than what it goes round, its inner
/// edge comes out inside out and would leave a hole. So an inner edge only counts where it is half
/// the width away from the path: round a gap in the middle, or out where the other edge does not go.
pub fn swept(path: &BezPath, pen: &kurbo::Stroke, fine: f64) -> BezPath {
    use kurbo::{ParamCurve as _, ParamCurveNearest as _, Shape as _};
    let near = (0.485 * pen.width).powi(2);
    let mut out = BezPath::new();
    for part in crate::edit::subpaths(path) {
        let mut edges = crate::edit::subpaths(&kurbo::stroke(part.iter(), pen, &Default::default(), fine));
        // A closed path without dashes has two.
        if edges.len() == 2 && pen.dash_pattern.is_empty() {
            edges.sort_by(|a, b| a.bounding_box().area().total_cmp(&b.bounding_box().area()));
            let mut flat = BezPath::new();
            kurbo::flatten(part.iter(), fine, |e| flat.push(e));
            let lines: Vec<_> = flat.segments().map(|s| kurbo::Line::new(s.start(), s.end())).collect();
            // From the line that was near last time: the next point is mostly near it too.
            let mut last = 0;
            let mut counts = |p: Point| {
                let mut nearest = (f64::MAX, p);
                for i in (last..lines.len()).chain(0..last) {
                    let l = &lines[i];
                    let n = l.nearest(p, 1e-9);
                    if n.distance_sq < near {
                        last = i;
                        return false;
                    }
                    if n.distance_sq < nearest.0 {
                        nearest = (n.distance_sq, l.eval(n.t));
                    }
                }
                flat.winding(p) != 0 || edges[1].winding(p.lerp(nearest.1, 0.04)) == 0
            };
            if !edges[0].segments().any(|s| counts(s.eval(0.5)) || counts(s.end())) {
                edges.remove(0);
            }
        }
        out.extend(edges.into_iter().flatten());
    }
    out
}

/// Only the closed subpaths: open curves outline but never fill (as in CorelDRAW).
pub fn closed_only(p: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    let mut sub: Vec<PathEl> = vec![];
    let flush = |sub: &mut Vec<PathEl>, out: &mut BezPath| {
        if matches!(sub.last(), Some(PathEl::ClosePath)) {
            sub.drain(..).for_each(|e| out.push(e));
        }
        sub.clear();
    };
    for el in p.iter() {
        if matches!(el, PathEl::MoveTo(_)) {
            flush(&mut sub, &mut out);
        }
        sub.push(el);
    }
    flush(&mut sub, &mut out);
    out
}

/// The line to stroke and the arrowhead outlines (page space) for a path
/// with arrowheads. Heads go on the open ends of a single open subpath;
/// otherwise the path is returned unchanged with no heads.
pub fn arrows(path: &BezPath, st: &Stroke) -> (BezPath, Vec<BezPath>) {
    let unchanged = (path.clone(), vec![]);
    if st.start_arrow.is_none() && st.end_arrow.is_none() {
        return unchanged;
    }
    let mut pts: Vec<Point> = vec![];
    let mut subpaths = 0;
    let mut closed = false;
    kurbo::flatten(path.iter(), 0.02, |el| match el {
        PathEl::MoveTo(p) => {
            subpaths += 1;
            pts.push(p);
        }
        PathEl::LineTo(p) => pts.push(p),
        PathEl::ClosePath => closed = true,
        _ => {}
    });
    pts.dedup_by(|a, b| (*a - *b).hypot() < 1e-9);
    if closed || subpaths != 1 || pts.len() < 2 {
        return unchanged;
    }
    let mut heads = vec![];
    // `poly` runs towards the tip (its last point).
    let mut place = |poly: &mut Vec<Point>, arrow: &Arrow| {
        let tip = *poly.last().unwrap();
        let reach = (-arrow.head.bounding_box().x0).max(0.0);
        let back = point_back(poly, reach).unwrap_or(poly[poly.len() - 2]);
        let dir = (tip - back).normalize();
        if !dir.x.is_finite() {
            return;
        }
        heads.push(Affine::new([dir.x, dir.y, -dir.y, dir.x, tip.x, tip.y]) * arrow.head.clone());
        trim(poly, arrow.cut);
    };
    if let Some(a) = &st.end_arrow {
        place(&mut pts, a);
    }
    if let Some(a) = &st.start_arrow {
        pts.reverse();
        place(&mut pts, a);
        pts.reverse();
    }
    let mut line = BezPath::new();
    line.move_to(pts[0]);
    pts[1..].iter().for_each(|&p| line.line_to(p));
    (line, heads)
}

/// The point `len` back along the polyline from its last point.
fn point_back(poly: &[Point], len: f64) -> Option<Point> {
    let mut left = len;
    for w in poly.windows(2).rev() {
        let d = (w[1] - w[0]).hypot();
        if d >= left && d > 0.0 {
            return Some(w[1] - (w[1] - w[0]) * (left / d));
        }
        left -= d;
    }
    None
}

/// Shortens the polyline by `len` at its last point, keeping at least a stub.
fn trim(poly: &mut Vec<Point>, len: f64) {
    let total: f64 = poly.windows(2).map(|w| (w[1] - w[0]).hypot()).sum();
    if len <= 0.0 || len >= total * 0.9 {
        return;
    }
    if let Some(p) = point_back(poly, len) {
        while poly.len() >= 2 {
            let w = (poly[poly.len() - 1], poly[poly.len() - 2]);
            if (w.0 - w.1).hypot() <= (w.0 - p).hypot() + 1e-12 {
                poly.pop();
            } else {
                break;
            }
        }
        poly.pop();
        poly.push(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_parts_do_not_fill() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((10.0, 0.0));
        p.line_to((10.0, 10.0));
        p.close_path();
        p.move_to((20.0, 0.0));
        p.line_to((30.0, 10.0));
        let c = closed_only(&p);
        assert_eq!(c.elements().len(), 4);
        assert!(c.bounding_box().x1 <= 10.0);
    }

    #[test]
    fn arrowheads_point_along_the_line_and_cut_it() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        let st = Stroke { start_arrow: Some(Arrow::standard(1.0)), end_arrow: Some(Arrow::standard(1.0)), ..Stroke::solid(Color::BLACK, 1.0) };
        let (line, heads) = arrows(&p, &st);
        assert_eq!(heads.len(), 2);
        let (e, s) = (heads[0].bounding_box(), heads[1].bounding_box());
        // End head: tip at x = 100, body behind it; start head mirrored at x = 0.
        assert!((e.x1 - 100.0).abs() < 1e-6 && (e.x0 - 96.0).abs() < 1e-6, "{e:?}");
        assert!(s.x0.abs() < 1e-6 && (s.x1 - 4.0).abs() < 1e-6, "{s:?}");
        let b = line.bounding_box();
        assert!(b.x0 > 1.0 && b.x1 < 99.0, "line cut back under both heads: {b:?}");
        // Closed paths get no heads.
        let mut c = p.clone();
        c.close_path();
        assert!(arrows(&c, &st).1.is_empty());
    }

    #[test]
    fn dash_units() {
        let mut st = Stroke::solid(Color::BLACK, 2.0);
        st.dash = vec![3.0];
        assert_eq!(st.dash_lengths(), vec![6.0, 6.0]);
        (st.dash_start, st.width) = (-1.0, 2.0);
        assert_eq!(st.dash_offset(), 10.0);
        st.dash = vec![0.0, 0.0];
        assert_eq!(st.dash_offset(), 0.0);
        assert!(st.dash_lengths().is_empty());
    }
}
