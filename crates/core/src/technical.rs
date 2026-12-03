//! Technical drawing: dimensions, connectors and live symmetry.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! Dimension and connector end points can be linked to objects (a point
//! given as a fraction of the object's bounding box). After every edit the
//! engine calls [`reroute`], so they follow the objects they are attached to.

use crate::{Color, Document, Fill, Geometry, Shape, ShapeId, Stroke, text};
use kurbo::{Affine, BezPath, Point, Vec2};
use serde::{Deserialize, Serialize};

const MM: f64 = 72.0 / 25.4;

/// A point, optionally attached to an object at `rel` (0..1 of its bounding box).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub at: Point,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<(ShapeId, [f64; 2])>,
}

impl Anchor {
    pub fn free(at: Point) -> Anchor {
        Anchor { at, link: None }
    }

    /// Attached to `shape` where `at` falls in its bounding box.
    pub fn on(shape: &Shape, at: Point) -> Anchor {
        let b = shape.bbox();
        let f = |v: f64, lo: f64, span: f64| if span.abs() < 1e-9 { 0.5 } else { ((v - lo) / span).clamp(0.0, 1.0) };
        Anchor { at, link: Some((shape.id, [f(at.x, b.x0, b.width()), f(at.y, b.y0, b.height())])) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DimKind {
    /// Along the line between the two points.
    #[default]
    Parallel,
    Horizontal,
    Vertical,
    /// Angle at the first point, from the second to the third (or the horizontal).
    Angular,
    /// First point the centre, second on the circle.
    Radius,
    Diameter,
    /// A leader from the first point to the second, with the prefix as its label.
    Callout,
}

pub const DIM_KINDS: [(DimKind, &str); 7] = [
    (DimKind::Parallel, "Parallel"),
    (DimKind::Horizontal, "Horizontal"),
    (DimKind::Vertical, "Vertical"),
    (DimKind::Angular, "Angular"),
    (DimKind::Radius, "Radius"),
    (DimKind::Diameter, "Diameter"),
    (DimKind::Callout, "Callout"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    #[default]
    Mm,
    Cm,
    M,
    In,
    Pt,
}

pub const UNITS: [(Unit, &str); 5] = [(Unit::Mm, "mm"), (Unit::Cm, "cm"), (Unit::M, "m"), (Unit::In, "in"), (Unit::Pt, "pt")];

impl Unit {
    /// Points in one of this unit.
    pub fn points(self) -> f64 {
        match self {
            Unit::Mm => MM,
            Unit::Cm => MM * 10.0,
            Unit::M => MM * 1000.0,
            Unit::In => 72.0,
            Unit::Pt => 1.0,
        }
    }

    pub fn label(self) -> &'static str {
        UNITS.iter().find(|u| u.0 == self).map_or("", |u| u.1)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dimension {
    pub kind: DimKind,
    pub points: Vec<Anchor>,
    /// Distance of the dimension line from the measured points (points;
    /// for angles, the arc's radius).
    pub offset: f64,
    pub precision: u32,
    pub unit: Unit,
    /// Drawing scale: one page unit is `scale` real units (1:`scale`).
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    pub text_size: f64,
    /// Show the unit after the number.
    #[serde(default)]
    pub show_unit: bool,
}

fn one() -> f64 {
    1.0
}

impl Dimension {
    pub fn new(kind: DimKind, points: Vec<Anchor>) -> Dimension {
        let offset = if kind == DimKind::Angular { 30.0 } else { 14.0 };
        let prefix = if kind == DimKind::Callout { "Note".to_string() } else { String::new() };
        Dimension { kind, points, offset, precision: 2, unit: Unit::Mm, scale: 1.0, prefix, suffix: String::new(), text_size: 9.0, show_unit: true }
    }

    fn pt(&self, i: usize) -> Point {
        self.points.get(i).map_or(Point::ZERO, |a| a.at)
    }

    /// The measured value in the dimension's units (degrees for angles).
    pub fn value(&self) -> f64 {
        let (a, b) = (self.pt(0), self.pt(1));
        let len = |v: f64| v * self.scale / self.unit.points();
        match self.kind {
            DimKind::Parallel => len((b - a).hypot()),
            DimKind::Horizontal => len((b.x - a.x).abs()),
            DimKind::Vertical => len((b.y - a.y).abs()),
            DimKind::Radius => len((b - a).hypot()),
            DimKind::Diameter => len(2.0 * (b - a).hypot()),
            DimKind::Angular => {
                let v1 = b - a;
                let v2 = if self.points.len() > 2 { self.pt(2) - a } else { Vec2::new(1.0, 0.0) };
                let mut d = (v1.atan2() - v2.atan2()).to_degrees().abs();
                if d > 180.0 {
                    d = 360.0 - d;
                }
                d
            }
            DimKind::Callout => 0.0,
        }
    }

    pub fn label(&self) -> String {
        if self.kind == DimKind::Callout {
            return format!("{}{}", self.prefix, self.suffix);
        }
        let v = format!("{:.*}", self.precision as usize, self.value());
        let unit = match self.kind {
            DimKind::Angular => "°".to_string(),
            _ if self.show_unit => format!(" {}", self.unit.label()),
            _ => String::new(),
        };
        let sign = match self.kind {
            DimKind::Radius => "R ",
            DimKind::Diameter => "Ø ",
            _ => "",
        };
        format!("{}{sign}{v}{unit}{}", self.prefix, self.suffix)
    }

    /// The pieces drawn: lines (stroked), arrowheads and the text (filled),
    /// in the dimension's parent space, in `colour` with lines `width` wide.
    pub fn pieces(&self, colour: Color, width: f64) -> Vec<Shape> {
        let mut lines = BezPath::new();
        let mut heads = BezPath::new();
        let head = (self.text_size * 0.7).max(3.0);
        let arrow = |heads: &mut BezPath, tip: Point, dir: Vec2| {
            let d = dir.normalize();
            let n = Vec2::new(-d.y, d.x);
            heads.move_to(tip);
            heads.line_to(tip - d * head + n * head * 0.3);
            heads.line_to(tip - d * head - n * head * 0.3);
            heads.close_path();
        };
        let seg = |lines: &mut BezPath, a: Point, b: Point| {
            lines.move_to(a);
            lines.line_to(b);
        };
        let gap = width.max(1.0) * 2.0;
        // Where the text goes: its baseline point and angle (radians, Y down).
        let (at, angle);
        let (a, b) = (self.pt(0), self.pt(1));
        match self.kind {
            DimKind::Parallel | DimKind::Horizontal | DimKind::Vertical => {
                let d = match self.kind {
                    DimKind::Horizontal => Vec2::new(1.0, 0.0),
                    DimKind::Vertical => Vec2::new(0.0, 1.0),
                    _ => (b - a).normalize(),
                };
                let d = if d.x.is_finite() { d } else { Vec2::new(1.0, 0.0) };
                // Normal pointing "up" from the measured line (Y down).
                let n = Vec2::new(d.y, -d.x);
                let line_at = |p: Point| p + n * (self.offset - (p - a).dot(n));
                let (a2, b2) = (line_at(a), line_at(b));
                for (p, q) in [(a, a2), (b, b2)] {
                    let v = q - p;
                    if v.hypot() > gap {
                        let u = v.normalize();
                        seg(&mut lines, p + u * gap, q + u * gap * 1.5);
                    }
                }
                seg(&mut lines, a2, b2);
                if (b2 - a2).hypot() > 1e-6 {
                    arrow(&mut heads, a2, a2 - b2);
                    arrow(&mut heads, b2, b2 - a2);
                }
                let mut ang = (b2 - a2).atan2();
                // Keep the text upright; vertical text reads bottom to top.
                if ang > std::f64::consts::FRAC_PI_2 - 1e-9 || ang < -std::f64::consts::FRAC_PI_2 - 1e-9 {
                    ang += std::f64::consts::PI;
                }
                angle = ang;
                let up = Vec2::new(ang.sin(), -ang.cos());
                at = a2.midpoint(b2) + up * (self.text_size * 0.35);
            }
            DimKind::Angular => {
                let r = self.offset.abs().max(4.0);
                let a1 = (b - a).atan2();
                let a2 = if self.points.len() > 2 { (self.pt(2) - a).atan2() } else { 0.0 };
                let mut sweep = a2 - a1;
                while sweep > std::f64::consts::PI {
                    sweep -= std::f64::consts::TAU;
                }
                while sweep < -std::f64::consts::PI {
                    sweep += std::f64::consts::TAU;
                }
                let arc = kurbo::Arc::new(a, (r, r), a1, sweep, 0.0);
                lines.extend(kurbo::Shape::path_elements(&arc, 0.05));
                // The rays, from the vertex to just past the arc.
                for t in [a1, a2] {
                    seg(&mut lines, a, a + Vec2::from_angle(t) * (r + head));
                }
                let tangent = |t: f64, s: f64| Vec2::new(-t.sin(), t.cos()) * s.signum();
                arrow(&mut heads, a + Vec2::from_angle(a1) * r, -tangent(a1, sweep));
                arrow(&mut heads, a + Vec2::from_angle(a2) * r, tangent(a2, sweep));
                let mid = a1 + sweep / 2.0;
                at = a + Vec2::from_angle(mid) * (r + self.text_size * 1.6) + Vec2::new(0.0, self.text_size * 0.35);
                angle = 0.0;
            }
            DimKind::Radius | DimKind::Diameter => {
                let d = (b - a).normalize();
                let d = if d.x.is_finite() { d } else { Vec2::new(1.0, 0.0) };
                let start = if self.kind == DimKind::Diameter { a - (b - a) } else { a };
                let end = b + d * self.offset.max(0.0);
                seg(&mut lines, start, end);
                arrow(&mut heads, b, d);
                if self.kind == DimKind::Diameter {
                    arrow(&mut heads, start, -d);
                }
                let shoulder = end + Vec2::new(if d.x >= 0.0 { 1.0 } else { -1.0 }, 0.0) * self.text_size * 0.8;
                seg(&mut lines, end, shoulder);
                at = shoulder + Vec2::new(if d.x >= 0.0 { 1.0 } else { -1.0 }, 0.0) * 2.0 + Vec2::new(0.0, self.text_size * 0.35);
                angle = 0.0;
                return finish(lines, heads, self.label(), at, angle, if d.x >= 0.0 { text::Align::Left } else { text::Align::Right }, self.text_size, colour, width);
            }
            DimKind::Callout => {
                seg(&mut lines, a, b);
                // Two points: a short level shoulder. Three (the callout as CorelDRAW draws it):
                // the leader bends at the second and runs on to the third, where the text sits.
                let third = (self.points.len() > 2).then(|| self.pt(2));
                let right = third.map_or(b.x >= a.x, |c| c.x >= b.x);
                let shoulder = third.unwrap_or(b + Vec2::new(if right { 1.0 } else { -1.0 } * self.text_size, 0.0));
                seg(&mut lines, b, shoulder);
                arrow(&mut heads, a, a - b);
                at = shoulder + Vec2::new(if right { 2.0 } else { -2.0 }, self.text_size * 0.35);
                return finish(lines, heads, self.label(), at, 0.0, if right { text::Align::Left } else { text::Align::Right }, self.text_size, colour, width);
            }
        }
        finish(lines, heads, self.label(), at, angle, text::Align::Center, self.text_size, colour, width)
    }
}

#[allow(clippy::too_many_arguments)]
fn finish(lines: BezPath, heads: BezPath, label: String, at: Point, angle: f64, align: text::Align, size: f64, colour: Color, width: f64) -> Vec<Shape> {
    let mut l = Shape::new(Geometry::Path(lines), Affine::IDENTITY);
    (l.fill, l.stroke) = (Fill::None, Some(Stroke::solid(colour, width)));
    let mut h = Shape::new(Geometry::Path(heads), Affine::IDENTITY);
    (h.fill, h.stroke) = (Fill::Solid(colour), None);
    let mut t = Shape::new(Geometry::Text { text: label, font: "Arial".into(), size, spans: vec![], align, wrap: None, para: Default::default() }, Affine::translate(at.to_vec2()) * Affine::rotate(angle));
    (t.fill, t.stroke) = (Fill::Solid(colour), None);
    vec![l, h, t]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Route {
    #[default]
    Straight,
    /// Horizontal and vertical runs.
    RightAngle,
    /// Right-angled with its corners rounded to this radius.
    Rounded(f64),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connector {
    pub from: Anchor,
    pub to: Anchor,
    pub route: Route,
    /// Bounding boxes of the attached objects (set by [`reroute`]): the line
    /// starts and ends at their edges rather than inside them.
    #[serde(default, skip_serializing_if = "no_boxes")]
    pub boxes: [Option<kurbo::Rect>; 2],
}

fn no_boxes(b: &[Option<kurbo::Rect>; 2]) -> bool {
    b.iter().all(Option::is_none)
}

/// Where a ray from `p` (inside `r`) towards `toward` leaves `r`.
fn exit(r: kurbo::Rect, p: Point, toward: Point) -> Point {
    let d = toward - p;
    if !r.contains(p) || d.hypot() < 1e-9 {
        return p;
    }
    let t = |lo: f64, hi: f64, o: f64, v: f64| if v > 0.0 { (hi - o) / v } else if v < 0.0 { (lo - o) / v } else { f64::INFINITY };
    let k = t(r.x0, r.x1, p.x, d.x).min(t(r.y0, r.y1, p.y, d.y)).min(1.0);
    p + d * k
}

impl Connector {
    /// The connector's line, in its parent space.
    pub fn path(&self) -> BezPath {
        let (a, b) = (self.from.at, self.to.at);
        let mut p = BezPath::new();
        let mut pts: Vec<Point> = match self.route {
            Route::Straight => vec![b],
            Route::RightAngle | Route::Rounded(_) => {
                // Leave along the longer direction, turn half way.
                if (b.x - a.x).abs() >= (b.y - a.y).abs() {
                    let mx = (a.x + b.x) / 2.0;
                    vec![Point::new(mx, a.y), Point::new(mx, b.y), b]
                } else {
                    let my = (a.y + b.y) / 2.0;
                    vec![Point::new(a.x, my), Point::new(b.x, my), b]
                }
            }
        };
        // Start and end on the attached objects' edges.
        let a = self.boxes[0].map_or(a, |r| exit(r, a, pts[0]));
        let n = pts.len();
        let before_end = if n > 1 { pts[n - 2] } else { a };
        if let Some(r) = self.boxes[1] {
            pts[n - 1] = exit(r, b, before_end);
        }
        p.move_to(a);
        let r = if let Route::Rounded(r) = self.route { r } else { 0.0 };
        let mut prev = a;
        for (i, &q) in pts.iter().enumerate() {
            match pts.get(i + 1) {
                Some(&next) if r > 0.0 => {
                    // Corner at q: stop short, curve round.
                    let (d1, d2) = ((q - prev).hypot(), (next - q).hypot());
                    let k = r.min(d1 / 2.0).min(d2 / 2.0);
                    if k < 1e-6 {
                        p.line_to(q);
                    } else {
                        let p1 = q - (q - prev).normalize() * k;
                        let p2 = q + (next - q).normalize() * k;
                        p.line_to(p1);
                        p.quad_to(q, p2);
                    }
                }
                _ => p.line_to(q),
            }
            prev = q;
        }
        p
    }
}

/// Live symmetry: `base` repeated round `centre` with `mirrors` mirror
/// lines (2 x `mirrors` copies, every other one reflected).
pub fn symmetry_pieces(base: &Shape, mirrors: u32, centre: Point) -> Vec<Shape> {
    let n = mirrors.clamp(1, 12);
    let mut out = vec![];
    for k in 0..n {
        let turn = Affine::rotate_about(std::f64::consts::TAU * k as f64 / n as f64, centre);
        for mirrored in [false, true] {
            let m = if mirrored { Affine::translate(centre.to_vec2()) * Affine::FLIP_X * Affine::translate(-centre.to_vec2()) } else { Affine::IDENTITY };
            let mut c = base.clone();
            c.transform = turn * m * c.transform;
            out.push(c);
        }
    }
    out
}

/// Moves linked dimension and connector ends to where their objects are now,
/// and gives dimensions the document's drawing scale.
pub fn reroute(doc: &mut Document) {
    let has = doc.pages.iter().flat_map(|p| &p.layers).flat_map(|l| &l.shapes).any(|s| matches!(s.geometry, Geometry::Dimension(_) | Geometry::Connector(_)));
    if !has {
        return;
    }
    let scale = doc.drawing_scale;
    let place = |doc: &Document, a: &mut Anchor| -> Option<kurbo::Rect> {
        let (id, rel) = a.link?;
        match doc.find(id) {
            Some(s) => {
                let b = s.bbox();
                a.at = Point::new(b.x0 + rel[0] * b.width(), b.y0 + rel[1] * b.height());
                Some(b)
            }
            // The object was deleted: the end stays where it was.
            None => {
                a.link = None;
                None
            }
        }
    };
    let snapshot = doc.clone();
    for page in &mut doc.pages {
        for layer in &mut page.layers {
            for s in &mut layer.shapes {
                match &mut s.geometry {
                    Geometry::Dimension(d) => {
                        d.scale = scale;
                        d.points.iter_mut().for_each(|a| {
                            place(&snapshot, a);
                        });
                    }
                    Geometry::Connector(c) => {
                        c.boxes = [place(&snapshot, &mut c.from), place(&snapshot, &mut c.to)];
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Engine};

    #[test]
    fn dimension_values_and_labels() {
        let mut d = Dimension::new(DimKind::Horizontal, vec![Anchor::free(Point::new(0.0, 0.0)), Anchor::free(Point::new(100.0 * MM, 30.0))]);
        assert!((d.value() - 100.0).abs() < 1e-9);
        assert_eq!(d.label(), "100.00 mm");
        d.scale = 50.0;
        d.unit = Unit::M;
        d.precision = 1;
        assert_eq!(d.label(), "5.0 m", "1:50 drawing scale");
        let ang = Dimension::new(DimKind::Angular, vec![Anchor::free(Point::ZERO), Anchor::free(Point::new(10.0, -10.0)), Anchor::free(Point::new(10.0, 0.0))]);
        assert!((ang.value() - 45.0).abs() < 1e-9);
        assert_eq!(Dimension { precision: 0, ..ang }.label(), "45°");
        let pieces = d.pieces(Color::BLACK, 0.5);
        assert_eq!(pieces.len(), 3);
    }

    #[test]
    fn linked_ends_follow_their_objects() {
        let mut e = Engine::new(Document::new(500.0, 500.0));
        let rect = |x: f64| Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((x, 100.0)));
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(50.0) }).unwrap()[0];
        let b = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(300.0) }).unwrap()[0];
        let (sa, sb) = (e.doc.find(a).unwrap().clone(), e.doc.find(b).unwrap().clone());
        let conn = Connector { from: Anchor::on(&sa, sa.bbox().center()), to: Anchor::on(&sb, sb.bbox().center()), route: Route::RightAngle, boxes: [None, None] };
        let c = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Connector(Box::new(conn)), Affine::IDENTITY) }).unwrap()[0];
        let dim = Dimension::new(DimKind::Horizontal, vec![Anchor::on(&sa, Point::new(sa.bbox().x0, sa.bbox().y0)), Anchor::on(&sb, Point::new(sb.bbox().x0, sb.bbox().y0))]);
        let d = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Dimension(Box::new(dim)), Affine::IDENTITY) }).unwrap()[0];
        // Move B down and right: the connector's end and the dimension follow.
        e.apply(Command::Transform { id: b, by: Affine::translate((100.0, 80.0)) }).unwrap();
        let Geometry::Connector(cn) = &e.doc.find(c).unwrap().geometry else { panic!() };
        assert!((cn.to.at - Point::new(410.0, 190.0)).hypot() < 1e-6, "{:?}", cn.to.at);
        let path = cn.path();
        assert_eq!(path.elements().len(), 4, "right-angled: three runs");
        // It leaves A at its right edge and reaches B at its left edge.
        let ends: Vec<Point> = path.elements().iter().filter_map(|e| e.end_point()).collect();
        assert!((ends[0] - Point::new(70.0, 110.0)).hypot() < 1e-6, "{:?}", ends[0]);
        assert!((ends[3] - Point::new(400.0, 190.0)).hypot() < 1e-6, "{:?}", ends[3]);
        let Geometry::Dimension(dm) = &e.doc.find(d).unwrap().geometry else { panic!() };
        assert!((dm.value() - 350.0 / MM).abs() < 1e-6);
        // The document's drawing scale reaches every dimension.
        e.apply(Command::SetDrawingScale { scale: 10.0 }).unwrap();
        let Geometry::Dimension(dm) = &e.doc.find(d).unwrap().geometry else { panic!() };
        assert!((dm.value() - 3500.0 / MM).abs() < 1e-6);
        // Delete A: the connector keeps its last position, unlinked.
        e.apply(Command::DeleteShape { id: a }).unwrap();
        let Geometry::Connector(cn) = &e.doc.find(c).unwrap().geometry else { panic!() };
        assert!(cn.from.link.is_none());
    }

    #[test]
    fn symmetry_makes_mirrored_copies() {
        let base = Shape::new(Geometry::Rect { w: 10.0, h: 5.0, radius: 0.0 }, Affine::translate((20.0, 0.0)));
        let s = Shape::new(Geometry::Symmetry { base: Box::new(base), mirrors: 3, centre: Point::ZERO }, Affine::IDENTITY);
        let leaves = s.leaves();
        assert_eq!(leaves.len(), 6);
        // The first mirrored copy sits on the other side of the centre.
        assert!(leaves[1].bbox().x1 < 0.0 && (leaves[1].bbox().x0 + 30.0).abs() < 1e-9);
    }
}
