//! Ready-made outlines: CorelDRAW's perfect shapes (basic shapes, arrows,
//! flowchart, banners, callouts), complex stars, and ellipse pies and arcs.
//! Shapes are drawn into a unit square (0..1 both ways, y down) and scaled to fit.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use kurbo::{Arc, BezPath, Point, Rect, Shape as _};

fn poly(pts: &[(f64, f64)]) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(pts[0]);
    pts[1..].iter().for_each(|&q| p.line_to(q));
    p.close_path();
    p
}

fn ellipse(c: (f64, f64), rx: f64, ry: f64) -> BezPath {
    kurbo::Ellipse::new(c, (rx, ry), 0.0).to_path(1e-4)
}

/// Families of perfect shapes, each with its shapes' names.
pub const FAMILIES: [(&str, &[&str]); 5] = [
    ("Basic", &["Parallelogram", "Trapezoid", "Triangle", "Right triangle", "Diamond", "Pentagon", "Hexagon", "Octagon", "Cross", "Heart", "Lightning", "Crescent", "Ring", "Frame", "Teardrop", "Cylinder", "Cube"]),
    ("Arrows", &["Right", "Left", "Up", "Down", "Left-right", "Up-down", "Four-way", "Chevron", "Notched right", "Pentagon arrow"]),
    ("Flowchart", &["Process", "Decision", "Terminator", "Data", "Document", "Predefined process", "Manual input", "Preparation", "Connector", "Off-page connector", "Merge", "Delay", "Database", "Manual operation"]),
    ("Banners", &["Ribbon", "Wave", "Pennant"]),
    ("Callouts", &["Rectangle", "Rounded", "Oval", "Line"]),
];

/// The perfect shape `name` of `family` filling `r`.
pub fn perfect(family: &str, name: &str, r: Rect) -> Option<BezPath> {
    let unit = unit_shape(family, name)?;
    let m = kurbo::Affine::new([r.width(), 0.0, 0.0, r.height(), r.x0, r.y0]);
    Some(m * unit)
}

fn unit_shape(family: &str, name: &str) -> Option<BezPath> {
    Some(match (family, name) {
        ("Basic", "Parallelogram") | ("Flowchart", "Data") => poly(&[(0.25, 0.0), (1.0, 0.0), (0.75, 1.0), (0.0, 1.0)]),
        ("Basic", "Trapezoid") => poly(&[(0.2, 0.0), (0.8, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        ("Flowchart", "Manual operation") => poly(&[(0.0, 0.0), (1.0, 0.0), (0.8, 1.0), (0.2, 1.0)]),
        ("Basic", "Triangle") => poly(&[(0.5, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        ("Basic", "Right triangle") => poly(&[(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        ("Basic", "Diamond") | ("Flowchart", "Decision") => poly(&[(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)]),
        ("Basic", "Pentagon") => regular(5),
        ("Basic", "Hexagon") | ("Flowchart", "Preparation") => poly(&[(0.25, 0.0), (0.75, 0.0), (1.0, 0.5), (0.75, 1.0), (0.25, 1.0), (0.0, 0.5)]),
        ("Basic", "Octagon") => poly(&[(0.3, 0.0), (0.7, 0.0), (1.0, 0.3), (1.0, 0.7), (0.7, 1.0), (0.3, 1.0), (0.0, 0.7), (0.0, 0.3)]),
        ("Basic", "Cross") => poly(&[(0.33, 0.0), (0.67, 0.0), (0.67, 0.33), (1.0, 0.33), (1.0, 0.67), (0.67, 0.67), (0.67, 1.0), (0.33, 1.0), (0.33, 0.67), (0.0, 0.67), (0.0, 0.33), (0.33, 0.33)]),
        ("Basic", "Heart") => {
            let mut p = BezPath::new();
            p.move_to((0.5, 0.25));
            p.curve_to((0.5, 0.0), (0.0, 0.0), (0.0, 0.3));
            p.curve_to((0.0, 0.6), (0.4, 0.75), (0.5, 1.0));
            p.curve_to((0.6, 0.75), (1.0, 0.6), (1.0, 0.3));
            p.curve_to((1.0, 0.0), (0.5, 0.0), (0.5, 0.25));
            p.close_path();
            p
        }
        ("Basic", "Lightning") => poly(&[(0.4, 0.0), (0.75, 0.0), (0.55, 0.38), (0.85, 0.38), (0.25, 1.0), (0.42, 0.52), (0.15, 0.52)]),
        ("Basic", "Crescent") => {
            let mut p = BezPath::new();
            p.move_to((0.6, 0.0));
            p.curve_to((0.05, 0.05), (0.05, 0.95), (0.6, 1.0));
            p.curve_to((0.3, 0.8), (0.3, 0.2), (0.6, 0.0));
            p.close_path();
            p
        }
        ("Basic", "Ring") => {
            let mut p = ellipse((0.5, 0.5), 0.5, 0.5);
            p.extend(ellipse((0.5, 0.5), 0.3, 0.3).reverse_subpaths());
            p
        }
        ("Basic", "Frame") => {
            let mut p = Rect::new(0.0, 0.0, 1.0, 1.0).to_path(0.1);
            p.extend(Rect::new(0.15, 0.15, 0.85, 0.85).to_path(0.1).reverse_subpaths());
            p
        }
        ("Basic", "Teardrop") => {
            let mut p = BezPath::new();
            p.move_to((1.0, 0.0));
            p.line_to((1.0, 0.5));
            p.curve_to((1.0, 0.78), (0.78, 1.0), (0.5, 1.0));
            p.curve_to((0.22, 1.0), (0.0, 0.78), (0.0, 0.5));
            p.curve_to((0.0, 0.22), (0.22, 0.0), (0.5, 0.0));
            p.close_path();
            p
        }
        ("Basic", "Cylinder") | ("Flowchart", "Database") => {
            let mut p = BezPath::new();
            p.move_to((0.0, 0.12));
            p.line_to((0.0, 0.88));
            p.curve_to((0.0, 1.04), (1.0, 1.04), (1.0, 0.88));
            p.line_to((1.0, 0.12));
            p.curve_to((1.0, -0.04), (0.0, -0.04), (0.0, 0.12));
            p.close_path();
            // The near rim of the top.
            p.move_to((0.0, 0.12));
            p.curve_to((0.0, 0.28), (1.0, 0.28), (1.0, 0.12));
            p
        }
        ("Basic", "Cube") => {
            let mut p = poly(&[(0.0, 0.25), (0.25, 0.0), (1.0, 0.0), (1.0, 0.75), (0.75, 1.0), (0.0, 1.0)]);
            p.move_to((0.0, 0.25));
            p.line_to((0.75, 0.25));
            p.line_to((1.0, 0.0));
            p.move_to((0.75, 0.25));
            p.line_to((0.75, 1.0));
            p
        }
        ("Arrows", "Right") => poly(&[(0.0, 0.3), (0.6, 0.3), (0.6, 0.0), (1.0, 0.5), (0.6, 1.0), (0.6, 0.7), (0.0, 0.7)]),
        ("Arrows", "Left") => mirror_x(unit_shape("Arrows", "Right")?),
        ("Arrows", "Down") => turn(unit_shape("Arrows", "Right")?),
        ("Arrows", "Up") => mirror_y(turn(unit_shape("Arrows", "Right")?)),
        ("Arrows", "Left-right") => poly(&[(0.0, 0.5), (0.3, 0.0), (0.3, 0.3), (0.7, 0.3), (0.7, 0.0), (1.0, 0.5), (0.7, 1.0), (0.7, 0.7), (0.3, 0.7), (0.3, 1.0)]),
        ("Arrows", "Up-down") => turn(unit_shape("Arrows", "Left-right")?),
        ("Arrows", "Four-way") => poly(&[
            (0.5, 0.0), (0.65, 0.18), (0.57, 0.18), (0.57, 0.43), (0.82, 0.43), (0.82, 0.35), (1.0, 0.5), (0.82, 0.65), (0.82, 0.57), (0.57, 0.57), (0.57, 0.82), (0.65, 0.82), (0.5, 1.0), (0.35, 0.82), (0.43, 0.82), (0.43, 0.57),
            (0.18, 0.57), (0.18, 0.65), (0.0, 0.5), (0.18, 0.35), (0.18, 0.43), (0.43, 0.43), (0.43, 0.18), (0.35, 0.18),
        ]),
        ("Arrows", "Chevron") => poly(&[(0.0, 0.0), (0.7, 0.0), (1.0, 0.5), (0.7, 1.0), (0.0, 1.0), (0.3, 0.5)]),
        ("Arrows", "Notched right") => poly(&[(0.0, 0.3), (0.6, 0.3), (0.6, 0.0), (1.0, 0.5), (0.6, 1.0), (0.6, 0.7), (0.0, 0.7), (0.12, 0.5)]),
        ("Arrows", "Pentagon arrow") => poly(&[(0.0, 0.0), (0.75, 0.0), (1.0, 0.5), (0.75, 1.0), (0.0, 1.0)]),
        ("Flowchart", "Process") => Rect::new(0.0, 0.0, 1.0, 1.0).to_path(0.1),
        ("Flowchart", "Terminator") => kurbo::RoundedRect::new(0.0, 0.0, 1.0, 1.0, 0.5).to_path(1e-4),
        ("Flowchart", "Document") => {
            let mut p = BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((1.0, 0.0));
            p.line_to((1.0, 0.85));
            p.curve_to((0.75, 0.7), (0.5, 1.05), (0.25, 1.0));
            p.curve_to((0.12, 0.98), (0.05, 0.92), (0.0, 0.88));
            p.close_path();
            p
        }
        ("Flowchart", "Predefined process") => {
            let mut p = Rect::new(0.0, 0.0, 1.0, 1.0).to_path(0.1);
            for x in [0.1, 0.9] {
                p.move_to((x, 0.0));
                p.line_to((x, 1.0));
            }
            p
        }
        ("Flowchart", "Manual input") => poly(&[(0.0, 0.25), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        ("Flowchart", "Connector") => ellipse((0.5, 0.5), 0.5, 0.5),
        ("Flowchart", "Off-page connector") => poly(&[(0.0, 0.0), (1.0, 0.0), (1.0, 0.7), (0.5, 1.0), (0.0, 0.7)]),
        ("Flowchart", "Merge") => poly(&[(0.0, 0.0), (1.0, 0.0), (0.5, 1.0)]),
        ("Flowchart", "Delay") => {
            let mut p = BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((0.5, 0.0));
            p.curve_to((0.78, 0.0), (1.0, 0.22), (1.0, 0.5));
            p.curve_to((1.0, 0.78), (0.78, 1.0), (0.5, 1.0));
            p.line_to((0.0, 1.0));
            p.close_path();
            p
        }
        ("Banners", "Ribbon") => poly(&[(0.0, 0.25), (0.2, 0.25), (0.2, 0.0), (0.8, 0.0), (0.8, 0.25), (1.0, 0.25), (0.9, 0.5), (1.0, 0.75), (0.8, 0.75), (0.8, 1.0), (0.2, 1.0), (0.2, 0.75), (0.0, 0.75), (0.1, 0.5)]),
        ("Banners", "Wave") => {
            let mut p = BezPath::new();
            p.move_to((0.0, 0.1));
            p.curve_to((0.35, -0.1), (0.65, 0.3), (1.0, 0.1));
            p.line_to((1.0, 0.9));
            p.curve_to((0.65, 1.1), (0.35, 0.7), (0.0, 0.9));
            p.close_path();
            p
        }
        ("Banners", "Pennant") => poly(&[(0.0, 0.0), (1.0, 0.0), (0.8, 0.5), (1.0, 1.0), (0.0, 1.0)]),
        ("Callouts", "Rectangle") => poly(&[(0.0, 0.0), (1.0, 0.0), (1.0, 0.7), (0.45, 0.7), (0.2, 1.0), (0.25, 0.7), (0.0, 0.7)]),
        ("Callouts", "Rounded") => {
            let mut p = BezPath::new();
            let r = 0.12;
            p.move_to((r, 0.0));
            p.line_to((1.0 - r, 0.0));
            p.quad_to((1.0, 0.0), (1.0, r));
            p.line_to((1.0, 0.7 - r));
            p.quad_to((1.0, 0.7), (1.0 - r, 0.7));
            p.line_to((0.45, 0.7));
            p.line_to((0.2, 1.0));
            p.line_to((0.25, 0.7));
            p.line_to((r, 0.7));
            p.quad_to((0.0, 0.7), (0.0, 0.7 - r));
            p.line_to((0.0, r));
            p.quad_to((0.0, 0.0), (r, 0.0));
            p.close_path();
            p
        }
        ("Callouts", "Oval") => {
            let mut p = BezPath::new();
            // An ellipse with a tail drawn in at the bottom left.
            let e = kurbo::Ellipse::new((0.5, 0.38), (0.5, 0.38), 0.0);
            let a0 = (0.62f64).atan2(-0.4) - 0.2;
            let tail_from = e.center() + kurbo::Vec2::new(0.5 * (a0 + 0.35).cos(), 0.38 * (a0 + 0.35).sin());
            p.move_to(tail_from);
            Arc::new(e.center(), (0.5, 0.38), a0 + 0.35, std::f64::consts::TAU - 0.35, 0.0).append_iter(1e-4).for_each(|el| p.push(el));
            p.line_to((0.15, 1.0));
            p.close_path();
            p
        }
        ("Callouts", "Line") => {
            let mut p = Rect::new(0.3, 0.0, 1.0, 0.6).to_path(0.1);
            p.move_to((0.3, 0.6));
            p.line_to((0.0, 1.0));
            p
        }
        _ => return None,
    })
}

fn regular(n: usize) -> BezPath {
    let pts: Vec<(f64, f64)> = (0..n).map(|i| {
        let a = -std::f64::consts::FRAC_PI_2 + i as f64 * std::f64::consts::TAU / n as f64;
        (0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin())
    }).collect();
    let p = poly(&pts);
    // Stretched to fill the square.
    let b = p.bounding_box();
    kurbo::Affine::new([1.0 / b.width(), 0.0, 0.0, 1.0 / b.height(), -b.x0 / b.width(), -b.y0 / b.height()]) * p
}

fn mirror_x(p: BezPath) -> BezPath {
    kurbo::Affine::new([-1.0, 0.0, 0.0, 1.0, 1.0, 0.0]) * p
}

fn mirror_y(p: BezPath) -> BezPath {
    kurbo::Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 1.0]) * p
}

/// A quarter turn clockwise within the unit square (right becomes down).
fn turn(p: BezPath) -> BezPath {
    kurbo::Affine::new([0.0, 1.0, -1.0, 0.0, 1.0, 0.0]) * p
}

/// A complex star: `points` points, each joined to the one `skip` further on
/// (the star polygon {points/skip}), fitting radii `rx`, `ry` round the origin.
/// Fill it even-odd for CorelDRAW's look.
pub fn complex_star(points: u32, skip: u32, rx: f64, ry: f64) -> BezPath {
    let n = points.max(5) as usize;
    let k = skip.clamp(2, (n as u32 - 1) / 2).max(2) as usize;
    let at = |i: usize| {
        let a = -std::f64::consts::FRAC_PI_2 + (i % n) as f64 * std::f64::consts::TAU / n as f64;
        (rx * a.cos(), ry * a.sin())
    };
    let mut p = BezPath::new();
    // {n/k} may be several separate loops when n and k share a factor.
    let g = gcd(n, k);
    for start in 0..g {
        p.move_to(at(start));
        let mut i = start;
        loop {
            i = (i + k) % n;
            if i == start {
                break;
            }
            p.line_to(at(i));
        }
        p.close_path();
    }
    p
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArcKind {
    /// A wedge, closed through the centre.
    Pie,
    /// Just the curved edge, open.
    Arc,
}

/// Part of the ellipse of radii `rx`, `ry` round the origin from `start` to
/// `end` degrees (anticlockwise, 0 = right, as CorelDRAW measures; y down).
pub fn pie(rx: f64, ry: f64, start: f64, end: f64, kind: ArcKind) -> BezPath {
    let (a0, a1) = (-start.to_radians(), -end.to_radians());
    let mut sweep = a1 - a0;
    if sweep >= 0.0 {
        sweep -= std::f64::consts::TAU;
    }
    let first = kurbo::Point::new(rx * a0.cos(), ry * a0.sin());
    let mut p = BezPath::new();
    if kind == ArcKind::Pie {
        p.move_to(Point::ZERO);
        p.line_to(first);
    } else {
        p.move_to(first);
    }
    Arc::new(Point::ZERO, (rx, ry), a0, sweep, 0.0).append_iter(1e-3).for_each(|e| p.push(e));
    if kind == ArcKind::Pie {
        p.close_path();
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_perfect_shape_fills_its_box() {
        let r = Rect::new(10.0, 20.0, 110.0, 70.0);
        for (fam, names) in FAMILIES {
            for name in names {
                let p = perfect(fam, name, r).unwrap_or_else(|| panic!("{fam} / {name} missing"));
                let b = p.bounding_box();
                assert!(b.x0 >= r.x0 - 2.0 && b.x1 <= r.x1 + 2.0 && b.y0 >= r.y0 - 3.0 && b.y1 <= r.y1 + 3.0, "{fam}/{name}: {b:?}");
                assert!(b.width() > 40.0 && b.height() > 20.0, "{fam}/{name} fills it: {b:?}");
            }
        }
        // Arrows point where they say.
        let right = perfect("Arrows", "Right", Rect::new(0.0, 0.0, 1.0, 1.0)).unwrap();
        assert!(right.contains(Point::new(0.9, 0.5)) && !right.contains(Point::new(0.1, 0.9)));
        let up = perfect("Arrows", "Up", Rect::new(0.0, 0.0, 1.0, 1.0)).unwrap();
        assert!(up.contains(Point::new(0.5, 0.1)) && !up.contains(Point::new(0.1, 0.1)));
    }

    #[test]
    fn complex_stars_and_pies() {
        let s = complex_star(5, 2, 50.0, 50.0);
        assert_eq!(crate::edit::subpaths(&s).len(), 1);
        assert_eq!(s.elements().len(), 6, "a pentagram: a start, four lines and the close");
        // 6 points, skip 2: two triangles (the Star of David).
        assert_eq!(crate::edit::subpaths(&complex_star(6, 2, 50.0, 50.0)).len(), 2);
        let q = pie(10.0, 10.0, 0.0, 90.0, ArcKind::Pie);
        // A quarter wedge, up and to the right (y down: negative y).
        assert!((q.area().abs() - std::f64::consts::PI * 100.0 / 4.0).abs() < 0.1);
        assert!(q.contains(Point::new(3.0, -3.0)) && !q.contains(Point::new(-3.0, 3.0)));
        let a = pie(10.0, 10.0, 0.0, 180.0, ArcKind::Arc);
        assert!(!matches!(a.elements().last(), Some(kurbo::PathEl::ClosePath)));
        assert!((a.bounding_box().y0 + 10.0).abs() < 0.01 && a.bounding_box().y1.abs() < 0.01);
    }
}
