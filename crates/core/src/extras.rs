//! Smaller CorelDRAW features: the Impact tool (comic-style radial and
//! parallel lines), Border and Grommet for banners, and barcode validation.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::barcode::{self, Symbology};
use crate::{Color, Fill, Geometry, Shape, Stroke};
use kurbo::{Affine, BezPath, Point, Rect, Vec2};

/// A repeatable 0..1 value for `i` and `k`.
fn rand(i: u64, k: u64) -> f64 {
    let mut h = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k.wrapping_mul(0xD1B5_4A32_D192_ED03);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    (h % 1_000_003) as f64 / 1_000_003.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    /// Lines meet towards the middle (true), or run side by side.
    pub radial: bool,
    pub lines: u32,
    /// Widest end of a line (points).
    pub width: f64,
    /// How much lengths and widths vary, 0..1.
    pub variety: f64,
    /// Radial: the clear middle as a share of the box; parallel: the line angle (degrees).
    pub inner: f64,
    pub seed: u64,
}

impl Default for Impact {
    fn default() -> Self {
        Impact { radial: true, lines: 60, width: 6.0, variety: 0.5, inner: 0.45, seed: 1 }
    }
}

/// The Impact tool's lines filling `r`: tapering wedges pointing at a clear
/// middle (radial), or tapering speed lines across it (parallel). One group.
pub fn impact(r: Rect, o: &Impact, colour: Color) -> Shape {
    let mut path = BezPath::new();
    let c = r.center();
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    let n = o.lines.max(1);
    let v = o.variety.clamp(0.0, 1.0);
    for i in 0..n as u64 {
        let (a, b, d) = (rand(i, o.seed), rand(i, o.seed + 1), rand(i, o.seed + 2));
        let w = o.width * (1.0 - v * 0.8 * b);
        if o.radial {
            let ang = (i as f64 + (a - 0.5) * v) / n as f64 * std::f64::consts::TAU;
            let dir = Vec2::new(ang.cos(), ang.sin());
            // From the box's edge (reached along this direction) in towards the clear middle.
            let edge = 1.0 / ((dir.x / rx).powi(2) + (dir.y / ry).powi(2)).sqrt();
            let outer = edge * 1.42;
            let inner = edge * (o.inner + (1.0 - o.inner) * v * 0.6 * d);
            let side = Vec2::new(-dir.y, dir.x) * (w / 2.0);
            let base = c + dir * outer;
            path.move_to(c + dir * inner);
            path.line_to(base + side);
            path.line_to(base - side);
            path.close_path();
        } else {
            let ang = o.inner.to_radians();
            let (along, across) = (Vec2::new(ang.cos(), ang.sin()), Vec2::new(-ang.sin(), ang.cos()));
            let span = r.width().hypot(r.height());
            let off = ((i as f64 + 0.5) / n as f64 - 0.5) * span + (a - 0.5) * v * span / n as f64;
            let len = span * (0.3 + 0.5 * (1.0 - v * d));
            let start = c + across * off + along * ((b - 0.5) * span * 0.4 - len / 2.0);
            let end = start + along * len;
            path.move_to(start);
            path.line_to(end + across * (w / 2.0));
            path.line_to(end - across * (w / 2.0));
            path.close_path();
        }
    }
    let mut s = Shape::new(Geometry::Path(path), Affine::IDENTITY);
    (s.fill, s.stroke) = (Fill::Solid(colour), None);
    s.even_odd = false;
    // Lines run past the box; keep them inside it (radial lines reach its corners).
    let mut frame = Shape::new(Geometry::Rect { w: r.width(), h: r.height(), radius: 0.0 }, Affine::translate(r.origin().to_vec2()));
    (frame.fill, frame.stroke) = (Fill::None, None);
    Shape::new(Geometry::Clip { frame: Box::new(frame), contents: vec![s] }, Affine::IDENTITY)
}

/// Grommet centres along the edges of `page`, `inset` in from them and at most
/// `spacing` apart, corners included, evenly spread along each side.
pub fn grommets(page: Rect, inset: f64, spacing: f64) -> Vec<Point> {
    let r = page.inset(-inset);
    if r.width() <= 0.0 || r.height() <= 0.0 {
        return vec![];
    }
    let mut out = vec![];
    let mut side = |a: Point, b: Point| {
        let n = ((b - a).hypot() / spacing.max(1.0)).ceil().max(1.0) as usize;
        // Each side gives its start corner and the points between; the next side gives the next corner.
        for k in 0..n {
            out.push(a.lerp(b, k as f64 / n as f64));
        }
    };
    let (tl, tr, br, bl) = (Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1));
    side(tl, tr);
    side(tr, br);
    side(br, bl);
    side(bl, tl);
    out
}

/// Border and Grommet: a border band `width` wide inside the page edge and
/// grommet marks (rings of `diameter`) along it. Returns the border and the
/// grommets as one group each.
pub fn border_and_grommets(page: Rect, width: f64, colour: Color, inset: f64, spacing: f64, diameter: f64) -> (Option<Shape>, Shape) {
    let border = (width > 0.0).then(|| {
        let mut p = BezPath::new();
        p.extend(kurbo::Shape::path_elements(&page, 0.1));
        p.extend(kurbo::Shape::path_elements(&page.inset(-width), 0.1));
        let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
        (s.fill, s.stroke, s.even_odd) = (Fill::Solid(colour), None, true);
        s
    });
    let marks = grommets(page, inset, spacing)
        .into_iter()
        .map(|c| {
            let mut g = Shape::new(Geometry::Ellipse { rx: diameter / 2.0, ry: diameter / 2.0 }, Affine::translate(c.to_vec2()));
            g.fill = Fill::Solid(Color::Rgb { r: 1.0, g: 1.0, b: 1.0 });
            g.stroke = Some(Stroke::solid(Color::BLACK, 0.5));
            g
        })
        .collect();
    (border, Shape::new(Geometry::Group(marks), Affine::IDENTITY))
}

/// The Object Data field barcodes keep their symbology and text in.
pub const BARCODE_FIELD: &str = "Barcode";

/// Barcode data as stored in [`BARCODE_FIELD`]: "EAN-13:5901234123457".
pub fn barcode_field(kind: Symbology, data: &str) -> String {
    let name = barcode::SYMBOLOGIES.iter().find(|s| s.0 == kind).map_or("?", |s| s.1);
    format!("{name}:{data}")
}

/// Validate Barcode: re-encodes the stored data and checks the printed
/// barcode: its data is valid, the bars drawn match it, the narrowest bar is
/// wide enough to scan (0.19 mm), there is a quiet zone and it prints dark.
/// Returns what passed and what failed.
pub fn validate_barcode(field: &str, s: &Shape, page_objects: &[Shape]) -> Vec<(bool, String)> {
    let mut out = vec![];
    let Some((name, data)) = field.split_once(':') else { return vec![(false, "no barcode data stored with this object".into())] };
    let Some(&(kind, ..)) = barcode::SYMBOLOGIES.iter().find(|x| x.1 == name) else { return vec![(false, format!("unknown symbology {name}"))] };
    let bits = match barcode::modules(kind, data) {
        Ok((bits, _)) => {
            out.push((true, format!("{name} data is valid")));
            bits
        }
        Err(e) => return vec![(false, format!("{name} data is not valid: {e}"))],
    };
    // The bars: the first child's curve in the barcode group.
    let leaves = s.leaves();
    let Some(bars) = leaves.iter().find(|l| matches!(l.geometry, Geometry::Path(_))) else { return out };
    let bb = bars.bbox();
    let module = bb.width() / bits.len().max(1) as f64;
    let mm = module * 25.4 / 72.0;
    let fresh = barcode::barcode(kind, data, 1.0, 10.0, false).ok().map(|g| g.leaves()[0].bbox().width());
    let matches = fresh.is_some_and(|w| ((w * module) - bb.width()).abs() < module * 0.5 + 1e-6);
    out.push((matches, if matches { "the bars match the data".into() } else { "the bars do not match the stored data (edited after it was made?)".into() }));
    out.push((mm >= 0.19, format!("narrowest bar {mm:.3} mm {}", if mm >= 0.19 { "(at least 0.19 mm)" } else { "— too thin for most scanners (0.19 mm or more)" })));
    // Quiet zone: ten narrow bars clear either side, with nothing else drawn there.
    let quiet = Rect::new(bb.x0 - 10.0 * module, bb.y0, bb.x1 + 10.0 * module, bb.y1);
    let clash = page_objects.iter().filter(|o| o.id != s.id).any(|o| {
        let b = o.bbox();
        b.overlaps(quiet) && !(b.overlaps(bb.inset(-1e-6)) && b.contains_rect(quiet))
    });
    out.push((!clash, if clash { "another object lies in the quiet zone (10 bars either side)".into() } else { "the quiet zones are clear".into() }));
    let dark = match bars.fill {
        Fill::Solid(c) => {
            let [r, g, b] = c.to_rgb();
            0.299 * r + 0.587 * g + 0.114 * b
        }
        _ => 1.0,
    };
    out.push((dark < 0.35, if dark < 0.35 { "the bars print dark".into() } else { "the bars are too light to scan; use black or a dark colour".into() }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document, Engine};

    #[test]
    fn impact_fills_its_box() {
        let r = Rect::new(0.0, 0.0, 200.0, 100.0);
        let s = impact(r, &Impact::default(), Color::BLACK);
        assert_eq!(s.bbox(), r, "clipped to the box");
        let leaves = s.leaves();
        assert!(!leaves[0].hit(Point::new(100.0, 50.0), 0.0), "the middle is clear");
        let Geometry::Clip { contents, .. } = &s.geometry else { panic!() };
        let Geometry::Path(p) = &contents[0].geometry else { panic!() };
        assert_eq!(crate::edit::subpaths(p).len(), 60);
        let par = impact(r, &Impact { radial: false, inner: 0.0, ..Default::default() }, Color::BLACK);
        assert_eq!(par.bbox(), r);
    }

    #[test]
    fn grommets_go_round_the_edge() {
        let pts = grommets(Rect::new(0.0, 0.0, 300.0, 100.0), 10.0, 100.0);
        // Sides 280 and 80 long: 3 + 1 + 3 + 1 points.
        assert_eq!(pts.len(), 8);
        assert!(pts.contains(&Point::new(10.0, 10.0)) && pts.contains(&Point::new(290.0, 90.0)));
        let (border, marks) = border_and_grommets(Rect::new(0.0, 0.0, 300.0, 100.0), 5.0, Color::BLACK, 10.0, 100.0, 8.0);
        assert!(border.unwrap().hit(Point::new(2.0, 50.0), 0.0));
        assert_eq!(marks.leaves().len(), 8);
    }

    #[test]
    fn barcodes_are_checked() {
        let code = barcode::barcode(Symbology::Ean13, "590123412345", 0.33 * 72.0 / 25.4, 60.0, true).unwrap();
        let field = barcode_field(Symbology::Ean13, "590123412345");
        let ok = validate_barcode(&field, &code, &[]);
        assert!(ok.iter().all(|r| r.0), "{ok:?}");
        // Shrunk to a third: too thin.
        let mut small = code.clone();
        small.transform = Affine::scale(0.3);
        assert!(validate_barcode(&field, &small, &[]).iter().any(|r| !r.0 && r.1.contains("thin")));
        // Something in the quiet zone.
        let mut box_ = Shape::new(Geometry::Rect { w: 5.0, h: 5.0, radius: 0.0 }, Affine::translate((-3.0, 10.0)));
        box_.id = 99;
        assert!(validate_barcode(&field, &code, &[box_]).iter().any(|r| !r.0 && r.1.contains("quiet")));
        assert!(!validate_barcode("EAN-13:12", &code, &[])[0].0);
    }

    #[test]
    fn object_data_lives_and_dies_with_its_object() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 1.0, h: 1.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap()[0];
        e.apply(Command::SetObjectData { id, key: "Name".into(), value: Some("Chondrule".into()) }).unwrap();
        assert_eq!(e.doc.object_data[&id]["Name"], "Chondrule");
        assert!(e.apply(Command::SetObjectData { id, key: " ".into(), value: None }).is_err());
        let other = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 1.0, h: 1.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap()[0];
        let gid = e.apply(Command::Group { ids: vec![id, other] }).unwrap()[0];
        assert!(e.doc.object_data.contains_key(&id), "kept inside a group");
        e.apply(Command::DeleteShape { id: gid }).unwrap();
        assert!(e.doc.object_data.is_empty());
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
    }
}
