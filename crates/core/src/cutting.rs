//! Cutting and packaging: CutContour lines, box dielines with cut and crease
//! roles, and nesting objects onto a sheet.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Command, Document, Fill, Geometry, Shape, ShapeId, Stroke};
use kurbo::{Affine, BezPath, Point, Rect};

const MM: f64 = 72.0 / 25.4;

/// The spot ink print-and-cut devices cut along.
pub const CUT_CONTOUR: &str = "CutContour";
/// Dieline roles: knife cut and crease (fold).
pub const DIE_CUT: &str = "Die Cut";
pub const CREASE: &str = "Crease";

/// Process stand-ins for the role inks (they never print).
pub fn role_cmyk(name: &str) -> [f64; 4] {
    match name {
        CREASE => [1.0, 0.0, 0.0, 0.0],
        _ => [0.0, 1.0, 0.0, 0.0],
    }
}

/// The ink `name` as a 100% spot colour, adding the ink first if the
/// document lacks it. Returns the command to add it (if needed) and the colour.
pub fn role_colour(doc: &Document, name: &str) -> (Option<Command>, Color) {
    let cmyk = role_cmyk(name);
    let (add, id) = match doc.inks.iter().find(|i| i.name.eq_ignore_ascii_case(name)) {
        Some(i) => (None, i.id),
        // The id AddInk will give it.
        None => (Some(Command::AddInk { name: name.into(), cmyk }), doc.inks.iter().map(|i| i.id + 1).max().unwrap_or(1)),
    };
    (add, Color::Spot { ink: id, tint: 1.0, c: cmyk[0], m: cmyk[1], y: cmyk[2], k: cmyk[3] })
}

/// Commands turning `ids`' outlines into CutContour lines: a 0.25 pt
/// outline in the CutContour spot ink, overprinting, with no fill.
pub fn make_cut_contour(doc: &Document, ids: &[ShapeId]) -> Command {
    let (add, colour) = role_colour(doc, CUT_CONTOUR);
    let mut cmds: Vec<Command> = add.into_iter().collect();
    for &id in ids {
        cmds.push(Command::SetStroke { id, stroke: Some(Stroke::solid(colour, 0.25)) });
        cmds.push(Command::SetFill { id, fill: Fill::None });
        cmds.push(Command::SetOverprint { id, fill: false, line: true });
    }
    Command::Batch(cmds)
}

/// Whether a stroke is in the spot ink called `name`.
pub fn is_role(doc: &Document, stroke: Option<&Stroke>, name: &str) -> bool {
    match stroke.map(|s| s.color) {
        Some(Color::Spot { ink, .. }) => doc.ink(ink).is_some_and(|i| i.name.eq_ignore_ascii_case(name)),
        _ => false,
    }
}

/// A reverse tuck-end carton's dieline, sized by its inside width, depth and
/// height (millimetres), as a group at the origin: the cut outline in `cut`,
/// the folds dashed in `crease`.
pub fn tuck_box(w: f64, d: f64, h: f64, cut: Color, crease: Color) -> Shape {
    let g = (d * 0.6).clamp(8.0, 15.0); // glue flap
    let t = (d * 0.6).clamp(8.0, 20.0); // tuck flap
    let dh = (d * 0.8).min(w / 2.0); // dust flap
    let (x1, x2, x3, x4, x5) = (g, g + w, g + w + d, g + 2.0 * w + d, g + 2.0 * w + 2.0 * d);
    let k = 2.0_f64.min(d / 4.0); // tuck corner chamfer
    let outline = [
        // Top edge, left to right: front straight, side dust flap, back lid with tuck, side dust flap.
        (x1, 0.0), (x2, 0.0),
        (x2 + 1.0, -dh), (x3 - 3.0, -dh), (x3, -2.0), (x3, 0.0),
        (x3, -d), (x3 + k, -d - t + k), (x3 + 2.0 * k, -d - t), (x4 - 2.0 * k, -d - t), (x4 - k, -d - t + k), (x4, -d), (x4, 0.0),
        (x4, -2.0), (x4 + 3.0, -dh), (x5 - 1.0, -dh), (x5, 0.0),
        // Right edge, then the bottom right to left: dust, back straight, dust, front lid with tuck.
        (x5, h),
        (x5 - 1.0, h + dh), (x4 + 3.0, h + dh), (x4, h + 2.0), (x4, h),
        (x3, h),
        (x3, h + 2.0), (x3 - 3.0, h + dh), (x2 + 1.0, h + dh), (x2, h),
        (x2, h + d), (x2 - k, h + d + t - k), (x2 - 2.0 * k, h + d + t), (x1 + 2.0 * k, h + d + t), (x1 + k, h + d + t - k), (x1, h + d), (x1, h),
        // Glue flap.
        (0.0, h - 4.0), (0.0, 4.0),
    ];
    let mut cut_path = BezPath::new();
    for (i, &(x, y)) in outline.iter().enumerate() {
        let p = Point::new(x * MM, y * MM);
        if i == 0 { cut_path.move_to(p) } else { cut_path.line_to(p) }
    }
    cut_path.close_path();
    let folds = [
        // Panel folds.
        ((x1, 0.0), (x1, h)), ((x2, 0.0), (x2, h)), ((x3, 0.0), (x3, h)), ((x4, 0.0), (x4, h)),
        // Flaps and lids onto the body, lids onto their tucks.
        ((x2, 0.0), (x3, 0.0)), ((x3, 0.0), (x4, 0.0)), ((x4, 0.0), (x5, 0.0)), ((x3, -d), (x4, -d)),
        ((x1, h), (x2, h)), ((x2, h), (x3, h)), ((x4, h), (x5, h)), ((x1, h + d), (x2, h + d)),
    ];
    let mut fold_path = BezPath::new();
    for ((ax, ay), (bx, by)) in folds {
        fold_path.move_to((ax * MM, ay * MM));
        fold_path.line_to((bx * MM, by * MM));
    }
    let mut c = Shape::new(Geometry::Path(cut_path), Affine::IDENTITY);
    (c.fill, c.stroke) = (Fill::None, Some(Stroke::solid(cut, 0.5)));
    let mut f = Shape::new(Geometry::Path(fold_path), Affine::IDENTITY);
    let mut dashed = Stroke::solid(crease, 0.5);
    dashed.dash = vec![4.0, 2.0];
    (f.fill, f.stroke) = (Fill::None, Some(dashed));
    let mut grp = Shape::new(Geometry::Group(vec![c, f]), Affine::IDENTITY);
    grp.stroke = None;
    // Top-left of the whole dieline at the origin.
    let b = grp.bbox();
    grp.transform = Affine::translate(-b.origin().to_vec2());
    grp
}

/// Print-and-cut registration marks: four solid black 5 mm squares just
/// outside the corners of `around`, for a cutter's optical eye. They print
/// and are never cut.
pub fn registration_marks(around: Rect) -> Shape {
    let (size, gap) = (5.0 * MM, 5.0 * MM);
    let r = around.inflate(gap + size, gap + size);
    let mut p = BezPath::new();
    for (x, y) in [(r.x0, r.y0), (r.x1 - size, r.y0), (r.x0, r.y1 - size), (r.x1 - size, r.y1 - size)] {
        p.extend(kurbo::Shape::path_elements(&Rect::new(x, y, x + size, y + size), 0.1));
    }
    let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
    (s.fill, s.stroke) = (Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), None);
    s
}

/// Shelf nesting: where to put boxes of `sizes` on a sheet `width` wide,
/// `gap` apart, tallest first, row by row. Returns each box's top-left.
// Limitation: bounding-box shelves, no rotation or true-shape nesting; swap in
// a polygon nester (e.g. no-fit polygons) for real material savings.
pub fn shelf(sizes: &[(f64, f64)], width: f64, gap: f64) -> Vec<Point> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|&a, &b| sizes[b].1.total_cmp(&sizes[a].1));
    let mut out = vec![Point::ZERO; sizes.len()];
    let (mut x, mut y, mut row) = (gap, gap, 0.0f64);
    for i in order {
        let (w, h) = sizes[i];
        if x > gap && x + w + gap > width {
            (x, y, row) = (gap, y + row + gap, 0.0);
        }
        out[i] = Point::new(x, y);
        x += w + gap;
        row = row.max(h);
    }
    out
}

/// Commands that nest `ids` onto `page`'s width from its top-left corner.
pub fn nest(doc: &Document, page: usize, ids: &[ShapeId], gap: f64) -> Command {
    let width = doc.pages.get(page).map_or(0.0, |p| p.width);
    let boxes: Vec<(ShapeId, Rect)> = ids.iter().filter_map(|&id| doc.find(id).map(|s| (id, s.bbox()))).collect();
    let places = shelf(&boxes.iter().map(|(_, b)| (b.width(), b.height())).collect::<Vec<_>>(), width, gap);
    Command::Batch(boxes.iter().zip(places).map(|((id, b), p)| Command::Transform { id: *id, by: Affine::translate(p - b.origin()) }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;

    #[test]
    fn tuck_box_size_and_roles() {
        let mut e = Engine::new(Document::new(800.0, 800.0));
        let (add_cut, cut) = role_colour(&e.doc, DIE_CUT);
        e.apply(add_cut.unwrap()).unwrap();
        let (add_crease, crease) = role_colour(&e.doc, CREASE);
        e.apply(add_crease.unwrap()).unwrap();
        assert!(role_colour(&e.doc, CREASE).0.is_none(), "added once");
        let b = tuck_box(50.0, 30.0, 100.0, cut, crease);
        let r = b.bbox();
        // Width: glue 15 (capped) + 2x50 + 2x30; height: 100 + two lids of 30 + tucks of 18.
        assert!((r.width() / MM - 175.0).abs() < 0.5, "{}", r.width() / MM);
        assert!((r.height() / MM - (100.0 + 2.0 * 30.0 + 2.0 * 18.0)).abs() < 0.5, "{}", r.height() / MM);
        let Geometry::Group(kids) = &b.geometry else { panic!() };
        assert!(is_role(&e.doc, kids[0].stroke.as_ref(), DIE_CUT) && is_role(&e.doc, kids[1].stroke.as_ref(), CREASE));
        assert!(!kids[1].stroke.as_ref().unwrap().dash.is_empty(), "creases dashed");
    }

    #[test]
    fn shelves_fill_rows_without_overlap() {
        let sizes = [(100.0, 50.0), (80.0, 80.0), (120.0, 30.0), (60.0, 60.0), (200.0, 40.0)];
        let at = shelf(&sizes, 300.0, 5.0);
        let rects: Vec<Rect> = sizes.iter().zip(&at).map(|(&(w, h), p)| Rect::new(p.x, p.y, p.x + w, p.y + h)).collect();
        for (i, a) in rects.iter().enumerate() {
            assert!(a.x1 <= 300.0, "{a:?} inside the sheet");
            for b in &rects[i + 1..] {
                assert!(a.intersect(*b).area() <= 0.0, "{a:?} and {b:?} overlap");
            }
        }
        // Tallest first: the 80-high box starts the first row.
        assert_eq!(at[1], Point::new(5.0, 5.0));
    }

    #[test]
    fn cut_contour_adds_its_ink_once() {
        let mut e = Engine::new(Document::new(200.0, 200.0));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Ellipse { rx: 20.0, ry: 20.0 }, Affine::IDENTITY) }).unwrap()[0];
        e.apply(make_cut_contour(&e.doc, &[id])).unwrap();
        e.apply(make_cut_contour(&e.doc, &[id])).unwrap();
        assert_eq!(e.doc.inks.len(), 1);
        let s = e.doc.find(id).unwrap();
        assert!(is_role(&e.doc, s.stroke.as_ref(), CUT_CONTOUR) && s.overprint_line && s.fill == Fill::None);
    }
}
