//! Everyday editing helpers behind CorelDRAW-style commands: outline to object,
//! join curves, spirals, graph paper, three-point shapes, the eraser, find and
//! replace, object and colour styles, palettes, page-number fields and text case.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Command, Document, Fill, Geometry, Shape, ShapeId, Stroke, boolean, outline, text};
use kurbo::{Affine, BezPath, PathEl, Point, Shape as _, Vec2};
use serde::{Deserialize, Serialize};

/// The outline of `s` as a filled object in page space (Object > Convert Outline
/// to Object): dashes, caps, joins and arrowheads included. None without an outline.
pub fn outline_to_object(s: &Shape) -> Option<Shape> {
    let st = s.stroke.as_ref()?;
    // A hairline becomes a 0.1 pt line, the thinnest that still prints.
    let width = if st.width > 0.0 { st.width } else { 0.1 };
    let (line, heads) = outline::arrows(&s.to_path(), st);
    let mut pen = kurbo::Stroke::new(width)
        .with_miter_limit(st.miter_ratio())
        .with_caps(match st.cap {
            outline::Cap::Butt => kurbo::Cap::Butt,
            outline::Cap::Round => kurbo::Cap::Round,
            outline::Cap::Square => kurbo::Cap::Square,
        })
        .with_join(match st.join {
            outline::Join::Miter => kurbo::Join::Miter,
            outline::Join::Round => kurbo::Join::Round,
            outline::Join::Bevel => kurbo::Join::Bevel,
        });
    let dashes = st.dash_lengths();
    if !dashes.is_empty() {
        pen = pen.with_dashes(st.dash_offset(), dashes);
    }
    let mut out = outline::swept(&line, &pen, (width * 0.01).clamp(0.005, 0.1));
    heads.iter().flat_map(|h| h.iter()).for_each(|e| out.push(e));
    let mut o = Shape::new(Geometry::Path(out), Affine::IDENTITY);
    (o.fill, o.stroke, o.opacity, o.blend) = (Fill::Solid(st.color), None, s.opacity, s.blend);
    Some(o)
}

/// The outline of `s` as a flat nib draws it (Outline Pen > Calligraphy): a filled object.
/// The nib is `stretch` (0..1) of the width thick and turned `angle` degrees anticlockwise.
pub fn nib_outline(s: &Shape, stretch: f64, angle: f64) -> Option<Shape> {
    // Squash the page so the nib is round, outline there, and stretch back.
    let nib = Affine::rotate(-angle.to_radians()) * Affine::scale_non_uniform(1.0, stretch.clamp(0.01, 1.0));
    let mut flat = Shape::new(Geometry::Path(nib.inverse() * s.to_path()), Affine::IDENTITY);
    flat.stroke = s.stroke.clone();
    (flat.opacity, flat.blend) = (s.opacity, s.blend);
    let mut o = outline_to_object(&flat)?;
    o.transform = nib;
    Some(o)
}

/// The subpaths of `p`, each its own path.
pub fn subpaths(p: &BezPath) -> Vec<BezPath> {
    let mut out: Vec<BezPath> = vec![];
    for el in p.iter() {
        if matches!(el, PathEl::MoveTo(_)) || out.is_empty() {
            out.push(BezPath::new());
        }
        out.last_mut().unwrap().push(el);
    }
    out.retain(|s| s.elements().len() > 1);
    out
}

fn ends(p: &BezPath) -> (Point, Point) {
    let els = p.elements();
    let start = match els.first() {
        Some(PathEl::MoveTo(q)) => *q,
        _ => Point::ZERO,
    };
    let end = els.iter().rev().find_map(|e| e.end_point()).unwrap_or(start);
    (start, end)
}

fn is_closed(p: &BezPath) -> bool {
    matches!(p.elements().last(), Some(PathEl::ClosePath))
}

/// Appends `b` to `a`, bridging the gap with a line when the ends do not meet.
fn append(a: &mut BezPath, b: &BezPath) {
    let (s, _) = ends(b);
    let (_, e) = ends(a);
    if (s - e).hypot() > 1e-9 {
        a.line_to(s);
    }
    b.iter().skip(1).for_each(|el| a.push(el));
}

/// Joins open subpaths whose ends lie within `tol` of each other into longer
/// ones, closing a chain whose two ends meet (Object > Join Curves).
pub fn join_curves(p: &BezPath, tol: f64) -> BezPath {
    let (closed, mut open): (Vec<BezPath>, Vec<BezPath>) = subpaths(p).into_iter().partition(is_closed);
    let mut chains = vec![];
    while !open.is_empty() {
        let mut chain = open.remove(0);
        for _ in 0..2 {
            // Grow at the end; then turn round and grow at the other end.
            loop {
                let (_, e) = ends(&chain);
                let found = open.iter().enumerate().find_map(|(i, c)| {
                    let (s, f) = ends(c);
                    if (s - e).hypot() <= tol {
                        Some((i, false))
                    } else if (f - e).hypot() <= tol {
                        Some((i, true))
                    } else {
                        None
                    }
                });
                let Some((i, rev)) = found else { break };
                let next = open.remove(i);
                append(&mut chain, &if rev { next.reverse_subpaths() } else { next });
            }
            chain = chain.reverse_subpaths();
        }
        let (s, e) = ends(&chain);
        if (s - e).hypot() <= tol && chain.elements().len() > 2 {
            if (s - e).hypot() > 1e-9 {
                chain.line_to(s);
            }
            chain.close_path();
        }
        chains.push(chain);
    }
    closed.into_iter().chain(chains).flat_map(|c| c.into_iter()).collect()
}

/// A spiral of `turns` turns filling the ellipse of radii `rx`, `ry` round the
/// origin. `expansion` 1 gives evenly spaced turns; more makes them widen outwards.
pub fn spiral(turns: f64, rx: f64, ry: f64, expansion: f64) -> BezPath {
    let n = (turns * 48.0).ceil().max(8.0) as usize;
    let k = (expansion.max(1.0) - 1.0) * 3.0;
    let r = |t: f64| if k < 1e-9 { t } else { ((k * t).exp() - 1.0) / (k.exp() - 1.0) };
    let mut poly = BezPath::new();
    for i in 0..=n {
        let t = i as f64 / n as f64;
        let a = t * turns * std::f64::consts::TAU;
        let q = Point::new(r(t) * rx * a.cos(), r(t) * ry * a.sin());
        if i == 0 { poly.move_to(q) } else { poly.line_to(q) }
    }
    crate::fit::curves(poly, (rx.max(ry) * 0.002).max(0.01))
}

/// A grid of `cols` × `rows` rectangles filling `w` × `h` from the origin, as a group.
pub fn graph_paper(cols: u32, rows: u32, w: f64, h: f64) -> Geometry {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let (cw, ch) = (w / cols as f64, h / rows as f64);
    let cells = (0..rows)
        .flat_map(|j| (0..cols).map(move |i| (i, j)))
        .map(|(i, j)| Shape::new(Geometry::Rect { w: cw, h: ch, radius: 0.0 }, Affine::translate((i as f64 * cw, j as f64 * ch))))
        .collect();
    Geometry::Group(cells)
}

/// The rotation and local coordinates of a three-point gesture: `a`→`b` is
/// the base line, `c` a point off it, given in the base line's frame.
fn frame(a: Point, b: Point, c: Point) -> (Affine, f64, Point) {
    let d = b - a;
    let place = Affine::translate(a.to_vec2()) * Affine::rotate(d.y.atan2(d.x));
    (place, d.hypot(), place.inverse() * c)
}

/// 3-Point Rectangle: one side from `a` to `b`, the opposite side through `c`.
pub fn three_point_rect(a: Point, b: Point, c: Point) -> Shape {
    let (place, w, q) = frame(a, b, c);
    let shift = if q.y < 0.0 { Affine::translate((0.0, q.y)) } else { Affine::IDENTITY };
    Shape::new(Geometry::Rect { w, h: q.y.abs().max(1e-3), radius: 0.0 }, place * shift)
}

/// 3-Point Ellipse: one axis from `a` to `b`, the ellipse reaching out to `c`.
pub fn three_point_ellipse(a: Point, b: Point, c: Point) -> Shape {
    let (place, w, q) = frame(a, b, c);
    Shape::new(Geometry::Ellipse { rx: w / 2.0, ry: q.y.abs().max(1e-3) }, place * Affine::translate((w / 2.0, 0.0)))
}

/// 3-Point Curve: from `a` to `b`, bowing out through `c`.
pub fn three_point_curve(a: Point, b: Point, c: Point) -> Shape {
    let mid = a.midpoint(b);
    let ctrl = c + (c - mid);
    let mut p = BezPath::new();
    p.move_to(a);
    p.quad_to(ctrl, b);
    Shape::new(Geometry::Path(p), Affine::IDENTITY)
}

/// The area swept by an eraser of `width` along `track` (page space).
pub fn eraser_area(track: &[Point], width: f64) -> BezPath {
    let mut poly = BezPath::new();
    for (i, q) in track.iter().enumerate() {
        if i == 0 { poly.move_to(*q) } else { poly.line_to(*q) }
    }
    if track.len() == 1 {
        poly.line_to(track[0] + Vec2::new(1e-3, 0.0));
    }
    let pen = kurbo::Stroke::new(width.max(0.01)).with_caps(kurbo::Cap::Round).with_join(kurbo::Join::Round);
    crate::close_subpaths(&kurbo::stroke(poly.iter(), &pen, &Default::default(), (width * 0.01).max(0.01)))
}

/// `s` with `area` cut out of it, as a curve in page space; None if the eraser
/// missed it or it cannot be erased.
pub fn erase(s: &Shape, area: &BezPath) -> Option<Shape> {
    if !matches!(s.geometry, Geometry::Rect { .. } | Geometry::Ellipse { .. } | Geometry::Pie { .. } | Geometry::Polygon { .. } | Geometry::Path(_)) {
        return None;
    }
    let full = s.to_path();
    let path = outline::closed_only(&full);
    if path.is_empty() {
        // An open curve: the eraser takes out the stretches it passes over.
        let cut = erase_open(&full, area)?;
        let mut out = s.clone();
        (out.geometry, out.transform) = (Geometry::Path(cut), Affine::IDENTITY);
        return Some(out);
    }
    if !path.bounding_box().overlaps(area.bounding_box()) {
        return None;
    }
    // Even-odd holes untangled first, so the non-zero cut keeps them as holes.
    let path = outline::closed_only(&crate::shaping::untangled(s));
    let cut = boolean(&path, area, crate::BoolOp::Difference).ok()?;
    let mut out = s.clone();
    (out.geometry, out.transform, out.even_odd) = (Geometry::Path(cut), Affine::IDENTITY, false);
    Some(out)
}

/// `path` without the stretches inside `area`; None when the area misses it.
/// Each segment is sampled and its crossings of the area's edge found by bisection.
fn erase_open(path: &BezPath, area: &BezPath) -> Option<BezPath> {
    use kurbo::{ParamCurve, Shape as _};
    if !path.bounding_box().overlaps(area.bounding_box()) {
        return None;
    }
    let inside = |p: Point| area.contains(p);
    let (mut out, mut hit) = (BezPath::new(), false);
    let mut end: Option<Point> = None;
    for seg in path.segments() {
        const N: usize = 32;
        // Parameter intervals of this segment that lie outside the area.
        let mut keep: Vec<(f64, f64)> = vec![];
        let mut from = (!inside(seg.eval(0.0))).then_some(0.0);
        for k in 1..=N {
            let (t0, t1) = ((k - 1) as f64 / N as f64, k as f64 / N as f64);
            let (a, b) = (inside(seg.eval(t0)), inside(seg.eval(t1)));
            if a != b {
                let (mut lo, mut hi) = (t0, t1);
                for _ in 0..24 {
                    let m = (lo + hi) / 2.0;
                    if inside(seg.eval(m)) == a { lo = m } else { hi = m }
                }
                let t = (lo + hi) / 2.0;
                match from.take() {
                    Some(f) => keep.push((f, t)),
                    None => from = Some(t),
                }
            }
        }
        if let Some(f) = from {
            keep.push((f, 1.0));
        }
        if keep.len() != 1 || keep[0] != (0.0, 1.0) {
            hit = true;
        }
        for (a, b) in keep {
            if b - a < 1e-9 {
                continue;
            }
            let piece = seg.subsegment(a..b);
            if end.map_or(true, |e| (e - piece.start()).hypot() > 1e-6) {
                out.move_to(piece.start());
            }
            out.push(piece.as_path_el());
            end = Some(piece.end());
        }
    }
    hit.then_some(out)
}

/// What Edit > Find and Replace looks for. Unset fields match anything.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// The object type as [`Geometry::kind_name`] gives it.
    pub kind: Option<String>,
    pub fill: Option<Color>,
    pub outline: Option<Color>,
    /// Text containing this (case-insensitive).
    pub text: Option<String>,
}

/// The distinct colours used anywhere in objects `ids` (fills, outlines, fountain stops,
/// group contents) that print the same as `like`: what Replace Colour maps.
pub fn close_colours(doc: &Document, ids: &[ShapeId], like: Color) -> Vec<Color> {
    let seen = std::cell::RefCell::new(Vec::<Color>::new());
    for s in ids.iter().filter_map(|&id| doc.find(id)) {
        crate::map_shape_colors(s, |c| {
            let mut v = seen.borrow_mut();
            if same_color(c, like) && !v.contains(&c) {
                v.push(c);
            }
            None
        });
    }
    seen.into_inner()
}

/// Two colours print the same (to within half a percent per ink).
pub fn same_color(a: Color, b: Color) -> bool {
    match (a, b) {
        (Color::Spot { ink: x, tint: s, .. }, Color::Spot { ink: y, tint: t, .. }) => x == y && (s - t).abs() < 0.005,
        (Color::Spot { .. }, _) | (_, Color::Spot { .. }) => false,
        (Color::Rgb { .. }, Color::Rgb { .. }) => a.to_rgb().iter().zip(b.to_rgb()).all(|(p, q)| (p - q).abs() < 0.005),
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => [c - c2, m - m2, y - y2, k - k2].iter().all(|d| d.abs() < 0.005),
        _ => false,
    }
}

impl Query {
    pub fn matches(&self, s: &Shape) -> bool {
        let kind = self.kind.as_ref().is_none_or(|k| s.geometry.kind_name().eq_ignore_ascii_case(k));
        let fill = self.fill.is_none_or(|c| matches!(s.fill, Fill::Solid(f) if same_color(f, c)));
        let line = self.outline.is_none_or(|c| s.stroke.as_ref().is_some_and(|st| same_color(st.color, c)));
        let text = self.text.as_ref().is_none_or(|t| match &s.geometry {
            Geometry::Text { text, spans, .. } => {
                let plain = if spans.is_empty() { text.clone() } else { text::plain(spans) };
                plain.to_lowercase().contains(&t.to_lowercase())
            }
            _ => false,
        });
        kind && fill && line && text
    }
}

/// Top-level objects of `page` (all pages if None) matching `q`.
pub fn find(doc: &Document, page: Option<usize>, q: &Query) -> Vec<ShapeId> {
    // Searching every page covers the master layers (shown on every page) too.
    let master = if page.is_none() { &doc.master[..] } else { &[] };
    doc.pages
        .iter()
        .enumerate()
        .filter(|(i, _)| page.is_none_or(|p| p == *i))
        .flat_map(|(_, p)| &p.layers)
        .chain(master)
        .flat_map(|l| &l.shapes)
        .filter(|s| q.matches(s))
        .map(|s| s.id)
        .collect()
}

/// Convert All to Curves: rectangles, ellipses, polygons and text become
/// curves, inside groups and PowerClips too. None if nothing changes.
pub fn curves_deep(g: &Geometry) -> Option<Geometry> {
    let kids = |v: &[Shape]| -> Option<Vec<Shape>> {
        let new: Vec<Option<Geometry>> = v.iter().map(|c| curves_deep(&c.geometry)).collect();
        new.iter().any(Option::is_some).then(|| v.iter().zip(new).map(|(c, n)| Shape { geometry: n.unwrap_or_else(|| c.geometry.clone()), ..c.clone() }).collect())
    };
    match g {
        Geometry::Rect { .. } | Geometry::Ellipse { .. } | Geometry::Pie { .. } | Geometry::Polygon { .. } | Geometry::Text { .. } => Some(Geometry::Path(g.to_local_path())),
        Geometry::Group(v) => kids(v).map(Geometry::Group),
        Geometry::Clip { frame, contents } => {
            let f = curves_deep(&frame.geometry);
            let c = kids(contents);
            (f.is_some() || c.is_some()).then(|| Geometry::Clip {
                frame: Box::new(Shape { geometry: f.unwrap_or_else(|| frame.geometry.clone()), ..(**frame).clone() }),
                contents: c.unwrap_or_else(|| contents.clone()),
            })
        }
        _ => None,
    }
}

/// Saved queries, as CorelDRAW ships in Draw\Find (and a few more for prepress checks).
pub const FIND_PRESETS: &[&str] = &[
    "Overprinted outlines",
    "Spot-colour fills",
    "Spot-colour outlines",
    "Text with RGB fills",
    "RGB fills and outlines",
    "Hairlines (under 0.25 pt)",
    "Bitmaps",
    "Objects with transparency",
];

fn is_spot(c: &Color) -> bool {
    matches!(c, Color::Spot { .. })
}

fn is_rgb(c: &Color) -> bool {
    matches!(c, Color::Rgb { .. })
}

/// Whether `s` matches the saved query `FIND_PRESETS[i]` (fountain stops count as fill colours).
pub fn preset_matches(i: usize, s: &Shape) -> bool {
    let fill_colours: Vec<Color> = match &s.fill {
        Fill::Solid(c) => vec![*c],
        Fill::Fountain(f) => f.stops.iter().map(|st| st.color).collect(),
        Fill::Linear { start, end, .. } => vec![*start, *end],
        _ => vec![],
    };
    let line = s.stroke.as_ref();
    match i {
        0 => line.is_some() && s.overprint_line,
        1 => fill_colours.iter().any(is_spot),
        2 => line.is_some_and(|l| is_spot(&l.color)),
        3 => matches!(s.geometry, Geometry::Text { .. }) && fill_colours.iter().any(is_rgb),
        4 => fill_colours.iter().any(is_rgb) || line.is_some_and(|l| is_rgb(&l.color)),
        5 => line.is_some_and(|l| l.width > 0.0 && l.width < 0.25),
        6 => matches!(s.geometry, Geometry::Image { .. }),
        7 => s.opacity < 1.0 || s.fade.is_some() || s.mask.is_some(),
        _ => false,
    }
}

/// Objects on `page` matching a saved query, looking inside groups (the group is returned).
pub fn find_preset(doc: &Document, page: usize, i: usize) -> Vec<ShapeId> {
    doc.pages[page].layers.iter().flat_map(|l| &l.shapes).filter(|s| s.leaves().iter().any(|x| preset_matches(i, x))).map(|s| s.id).collect()
}

/// Text geometry with `find` replaced by `with` (case-insensitive), or None if
/// it does not occur.
/// A match may span differently styled runs.
pub fn replace_text(g: &Geometry, find: &str, with: &str) -> Option<Geometry> {
    let Geometry::Text { text: t, font, size, spans, align, wrap, para } = g else { return None };
    if find.is_empty() {
        return None;
    }
    // Case-insensitive, character by character (each character's own lowercase
    // compared), so text whose case changes its length (İ, ß ...) still matches.
    let fold = |c: char| -> String { c.to_lowercase().collect() };
    let needle: Vec<String> = find.chars().map(fold).collect();
    let mut runs = text::runs(t, spans);
    let chars: Vec<String> = text::plain(&runs).chars().map(fold).collect();
    let mut found = vec![];
    let mut i = 0;
    while i + needle.len() <= chars.len() {
        if chars[i..i + needle.len()] == needle {
            found.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    // Last first, so the earlier places stay put. The new text looks like the first character it replaces.
    for &at in found.iter().rev() {
        runs = text::replace(&runs, at + 1..at + needle.len(), with);
        runs = text::replace(&runs, at..at + 1, "");
    }
    let new_text = text::plain(&runs);
    let new_spans = if spans.is_empty() { vec![] } else { runs };
    (new_text != *t).then(|| Geometry::Text { text: new_text, font: font.clone(), size: *size, spans: new_spans, align: *align, wrap: *wrap, para: para.clone() })
}

/// A named set of properties (Object Styles). Objects that use it change when it does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObjectStyle {
    pub name: String,
    /// None = the style leaves the fill alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Fill>,
    /// None = leaves the outline alone; Some(None) = no outline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<Option<Stroke>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    /// Text styles: font, size and paragraph settings for text objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub para: Option<text::Para>,
    /// The objects using it.
    #[serde(default)]
    pub members: Vec<ShapeId>,
}

impl ObjectStyle {
    /// A style holding the fill, outline and transparency of `s`.
    pub fn from_shape(name: &str, s: &Shape) -> ObjectStyle {
        let (font, size, para) = match &s.geometry {
            Geometry::Text { font, size, para, .. } => (Some(font.clone()), Some(*size), Some(para.clone())),
            _ => (None, None, None),
        };
        ObjectStyle { name: name.into(), fill: Some(s.fill.clone()), outline: Some(s.stroke.clone()), opacity: Some(s.opacity), font, size, para, members: vec![] }
    }

    pub fn apply_to(&self, s: &mut Shape) {
        if let Some(f) = &self.fill {
            s.fill = f.clone();
        }
        if let Some(o) = &self.outline {
            s.stroke = o.clone();
        }
        if let Some(a) = self.opacity {
            s.opacity = a;
        }
        if let Geometry::Text { font, size, para, .. } = &mut s.geometry {
            if let Some(f) = &self.font {
                *font = f.clone();
            }
            if let Some(z) = self.size {
                *size = z;
            }
            if let Some(p) = &self.para {
                *para = p.clone();
            }
        }
    }
}

/// A named colour (Colour Styles): changing it changes it everywhere it is used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorStyle {
    pub name: String,
    pub color: Color,
}

/// A page-number field: text on a page showing `template` with `{page}` and
/// `{pages}` filled in (Layout > Insert Page Number).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageField {
    pub id: ShapeId,
    pub template: String,
}

/// Fills in page-number fields and drops styles' and fields' links to deleted objects.
/// Page numbering styles (Layout > Page Number Settings).
pub const NUMBER_STYLES: [&str; 5] = ["1, 2, 3", "i, ii, iii", "I, II, III", "a, b, c", "A, B, C"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageNumbering {
    /// The first page's number (1 when unset).
    pub start: u32,
    /// Index into [`NUMBER_STYLES`].
    pub style: u8,
}

impl Default for PageNumbering {
    fn default() -> Self {
        PageNumbering { start: 1, style: 0 }
    }
}

impl PageNumbering {
    pub fn is_default(&self) -> bool {
        *self == PageNumbering::default()
    }
}

/// `n` written in numbering style `style` (roman numerals, or letters a..z, aa..).
pub fn page_number(n: u32, style: u8) -> String {
    let roman = |mut n: u32| {
        let mut out = String::new();
        for (v, s) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
            while n >= v {
                out.push_str(s);
                n -= v;
            }
        }
        out
    };
    // Letters as CorelDRAW counts them: a..z, then aa..zz, aaa..
    let letters = |n: u32| {
        let n = n.max(1) - 1;
        let c = (b'a' + (n % 26) as u8) as char;
        c.to_string().repeat((n / 26 + 1) as usize)
    };
    match style {
        1 => roman(n),
        2 => roman(n).to_uppercase(),
        3 => letters(n),
        4 => letters(n).to_uppercase(),
        _ => n.to_string(),
    }
}

pub fn update_fields(doc: &mut Document) {
    let count = doc.pages.len();
    let mut fields = std::mem::take(&mut doc.page_fields);
    let in_master = |id: ShapeId| doc.master.iter().flat_map(|l| &l.shapes).any(|s| s.id == id);
    fields.retain(|f| doc.find(f.id).is_some() || in_master(f.id));
    for f in &fields {
        let Some(n) = doc.pages.iter().position(|p| p.layers.iter().any(|l| l.shapes.iter().any(|s| s.id == f.id))) else { continue };
        let pn = doc.page_numbering;
        let want = f.template.replace("{page}", &page_number(n as u32 + pn.start.max(1), pn.style)).replace("{pages}", &page_number(count as u32 + pn.start.max(1) - 1, pn.style));
        if let Ok(s) = doc.find_mut(f.id) {
            if let Geometry::Text { text, spans, .. } = &mut s.geometry {
                if *text != want {
                    *text = want.clone();
                    // Keep the first run's look for the new number.
                    if let Some(first) = spans.first().cloned() {
                        *spans = vec![text::TextSpan { text: want, ..first }];
                    }
                }
            }
        }
    }
    doc.page_fields = fields;
    // Members may sit inside groups or on master layers (styles are applied there too).
    let mut styles = std::mem::take(&mut doc.styles);
    for st in &mut styles {
        st.members.retain(|id| doc.find_deep(*id).is_some());
    }
    doc.styles = styles;
    // Object data of objects anywhere (inside groups too) stays; that of deleted ones goes.
    if !doc.object_data.is_empty() {
        let in_master = |id: ShapeId| doc.master.iter().flat_map(|l| &l.shapes).any(|s| s.id == id);
        let gone: Vec<ShapeId> = doc.object_data.keys().copied().filter(|id| doc.find_deep(*id).is_none() && !in_master(*id)).collect();
        gone.iter().for_each(|id| drop(doc.object_data.remove(id)));
    }
}

/// Text > Change Case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Sentence,
    Lower,
    Upper,
    Title,
    Toggle,
}

/// `s` in `case`, one character for one character (so styled runs keep their extent).
pub fn change_case(s: &str, case: Case) -> String {
    let one = |c: char, up: bool| -> char { if up { c.to_uppercase().next().unwrap_or(c) } else { c.to_lowercase().next().unwrap_or(c) } };
    let mut out = String::with_capacity(s.len());
    let (mut sentence_start, mut word_start) = (true, true);
    for c in s.chars() {
        let n = match case {
            Case::Lower => one(c, false),
            Case::Upper => one(c, true),
            Case::Toggle => one(c, !c.is_uppercase()),
            Case::Title => one(c, word_start),
            Case::Sentence => one(c, sentence_start),
        };
        out.push(n);
        if c.is_alphanumeric() {
            (sentence_start, word_start) = (false, false);
        } else if c.is_whitespace() || c == '-' {
            word_start = true;
        }
        if matches!(c, '.' | '!' | '?' | '\n') {
            sentence_start = true;
        }
    }
    out
}

/// Text geometry with its content changed by `f`, one character for one, styles kept.
pub fn map_text(g: &Geometry, f: impl Fn(&str) -> String) -> Option<Geometry> {
    let Geometry::Text { text: t, font, size, spans, align, wrap, para } = g else { return None };
    let plain = if spans.is_empty() { t.clone() } else { text::plain(spans) };
    let new = f(&plain);
    if new.chars().count() != plain.chars().count() {
        return None;
    }
    // Hand the new characters back to the runs they came from.
    let mut chars = new.chars();
    let spans = spans.iter().map(|s| text::TextSpan { text: chars.by_ref().take(s.text.chars().count()).collect(), ..s.clone() }).collect();
    Some(Geometry::Text { text: new, font: font.clone(), size: *size, spans, align: *align, wrap: *wrap, para: para.clone() })
}

/// `s` with optional hyphens (U+00AD) at the places US English words may be
/// broken, so paragraph text can hyphenate there (Text > Hyphenate).
// Limitation: US English patterns only; other languages need their embed_* feature.
pub fn hyphenate(s: &str) -> String {
    use hyphenation::{Hyphenator, Language, Load, Standard};
    static EN: std::sync::OnceLock<Option<Standard>> = std::sync::OnceLock::new();
    let Some(en) = EN.get_or_init(|| Standard::from_embedded(Language::EnglishUS).ok()) else { return s.to_string() };
    let mut out = String::with_capacity(s.len() + s.len() / 4);
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.chars().count() >= 5 && !word.contains('\u{AD}') {
            let breaks = en.hyphenate(word).breaks;
            let mut last = 0;
            for b in breaks {
                out.push_str(&word[last..b]);
                out.push('\u{AD}');
                last = b;
            }
            out.push_str(&word[last..]);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in s.chars() {
        if c.is_alphabetic() || c == '\u{AD}' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Text geometry with every run's text changed by `f` (characters may come and go).
pub fn map_runs(g: &Geometry, f: impl Fn(&str) -> String) -> Option<Geometry> {
    let Geometry::Text { text: t, font, size, spans, align, wrap, para } = g else { return None };
    let spans: Vec<text::TextSpan> = spans.iter().map(|s| text::TextSpan { text: f(&s.text), ..s.clone() }).collect();
    let new = if spans.is_empty() { f(t) } else { text::plain(&spans) };
    (new != *t).then(|| Geometry::Text { text: new, font: font.clone(), size: *size, spans, align: *align, wrap: *wrap, para: para.clone() })
}

/// QuickCorrect rules: what is typed, and what it becomes.
pub const QUICK_CORRECT: [(&str, &str); 16] = [
    ("teh", "the"), ("adn", "and"), ("recieve", "receive"), ("seperate", "separate"), ("occured", "occurred"), ("definately", "definitely"), ("wich", "which"), ("thier", "their"),
    ("(c)", "©"), ("(r)", "®"), ("(tm)", "™"), ("--", "—"), ("->", "→"), ("<-", "←"), ("1/2", "½"), ("...", "…"),
];

/// QuickCorrect after a word ends: `before` is the text up to the character
/// just typed (a space or punctuation, not included). Returns how many
/// characters at its end to replace, and with what: a listed correction, two
/// initial capitals fixed ("THe"), or a sentence's first letter capitalised.
pub fn quick_correct(before: &str, rules: &[(String, String)]) -> Option<(usize, String)> {
    let word: String = before.chars().rev().take_while(|c| !c.is_whitespace()).collect::<Vec<_>>().into_iter().rev().collect();
    if word.is_empty() {
        return None;
    }
    let n = word.chars().count();
    for (from, to) in rules {
        // Whole words match without regard to case (keeping a capital); symbols match at the word's end.
        if word.eq_ignore_ascii_case(from) && from.chars().all(char::is_alphabetic) {
            let mut fixed = to.clone();
            if word.starts_with(|c: char| c.is_uppercase()) {
                fixed = change_case(&fixed, Case::Sentence);
            }
            return (fixed != word).then_some((n, fixed));
        }
        if !from.chars().all(char::is_alphabetic) && word.ends_with(from.as_str()) {
            return Some((from.chars().count(), to.clone()));
        }
    }
    let chars: Vec<char> = word.chars().collect();
    if chars.len() >= 3 && chars[0].is_uppercase() && chars[1].is_uppercase() && chars[2..].iter().all(|c| c.is_lowercase()) {
        let fixed: String = std::iter::once(chars[0]).chain(chars[1].to_lowercase()).chain(chars[2..].iter().copied()).collect();
        return Some((n, fixed));
    }
    // Names of days start with a capital.
    const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    if chars[0].is_lowercase() && DAYS.contains(&word.as_str()) {
        return Some((n, change_case(&word, Case::Sentence)));
    }
    // The first word of a sentence starts with a capital.
    let rest = before[..before.len() - word.len()].trim_end();
    let starts_sentence = rest.is_empty() || rest.ends_with(['.', '!', '?', '\n']);
    if starts_sentence && chars[0].is_lowercase() && chars.iter().all(|c| c.is_alphabetic()) {
        return Some((n, change_case(&word, Case::Sentence)));
    }
    None
}

/// Text > Bullets: the text with a list, or without the one it has. With characters `range`
/// picked, only their paragraphs join or leave it.
pub fn toggle_list(g: &Geometry, range: Option<std::ops::Range<usize>>) -> Option<Geometry> {
    use crate::text::{self, List};
    let mut g = g.clone();
    let Geometry::Text { text: plain, size, spans, para, .. } = &mut g else { return None };
    let mut runs = text::runs(plain, spans);
    let all = text::char_count(&runs);
    let add = List { indent: 1.5 * *size, ..Default::default() };
    match range {
        None => {
            para.list = if para.list.is_some() { None } else { Some(add) };
            runs = text::restyle(&runs, 0..all, |s| s.no_list = false);
        }
        Some(r) => {
            let r = text::paragraphs(&runs, r);
            let join = para.list.is_none() || text::slice(&runs, r.clone()).iter().any(|s| s.no_list);
            if para.list.is_none() {
                para.list = Some(add);
                runs = text::restyle(&runs, 0..all, |s| s.no_list = true);
            }
            runs = text::restyle(&runs, r, |s| s.no_list = !join);
            if runs.iter().all(|s| s.no_list) {
                para.list = None;
                runs = text::restyle(&runs, 0..all, |s| s.no_list = false);
            }
        }
    }
    *spans = if runs.iter().all(text::is_unstyled) { vec![] } else { runs };
    Some(g)
}

/// Word, character and line counts of some text (Text > Text Statistics).
pub fn text_stats(s: &str) -> (usize, usize, usize) {
    (s.split_whitespace().count(), s.chars().filter(|c| !c.is_whitespace()).count(), s.lines().count().max(1))
}

/// Reads a CorelDRAW XML palette (`<color name=".." cs="CMYK" tints="c,m,y,k">`)
/// or a GIMP / Inkscape `.gpl` palette into named colours.
pub fn read_palette(src: &str) -> Result<Vec<(String, Color)>, String> {
    if src.trim_start().starts_with("GIMP Palette") {
        let mut out = vec![];
        for line in src.lines().skip(1) {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || l.contains(':') && !l.chars().next().unwrap().is_ascii_digit() {
                continue;
            }
            let mut parts = l.split_whitespace();
            let rgb: Vec<f64> = parts.by_ref().take(3).filter_map(|v| v.parse().ok()).collect();
            if let [r, g, b] = rgb[..] {
                let name = parts.collect::<Vec<_>>().join(" ");
                out.push((name, Color::Rgb { r: r / 255.0, g: g / 255.0, b: b / 255.0 }));
            }
        }
        return Ok(out);
    }
    let attr = |tag: &str, key: &str| -> Option<String> {
        let at = tag.find(&format!(" {key}=\""))? + key.len() + 3;
        let end = tag[at..].find('"')? + at;
        Some(tag[at..end].replace("&amp;", "&").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&apos;", "'"))
    };
    let mut out = vec![];
    // Named colour spaces (PANTONE and other spot libraries): each holds its colour as Lab.
    if src.contains("<colorspaces>") {
        for block in src.split("<cs ").skip(1) {
            let head = &block[..block.find('>').unwrap_or(block.len())];
            let Some(name) = attr(&format!(" {head}"), "name") else { continue };
            let inner = &block[..block.find("</cs>").unwrap_or(block.len())];
            if let Some(c) = inner.split("<color").skip(1).find_map(|c| color_tag(&c[..c.find('>').unwrap_or(c.len())], &attr)) {
                out.push((name, c));
            }
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    for chunk in src.split("<color").skip(1) {
        let tag = &chunk[..chunk.find('>').unwrap_or(chunk.len())];
        let name = attr(tag, "name").unwrap_or_default();
        let Some(col) = color_tag(tag, &attr) else { continue };
        out.push((name, col));
    }
    if out.is_empty() {
        return Err("no colours this program can read were found in this palette".into());
    }
    Ok(out)
}

/// One `<color cs=.. tints=..>` tag's colour (Lab as its screen RGB).
fn color_tag(tag: &str, attr: &dyn Fn(&str, &str) -> Option<String>) -> Option<Color> {
    {
        let v: Vec<f64> = attr(tag, "tints").unwrap_or_default().split(',').filter_map(|t| t.trim().parse().ok()).collect();
        let cs = attr(tag, "cs").unwrap_or_default().to_uppercase();
        match (cs.as_str(), &v[..]) {
            ("CMYK", [c, m, y, k]) => Some(Color::Cmyk { c: *c, m: *m, y: *y, k: *k }),
            ("RGB", [r, g, b]) => Some(Color::Rgb { r: *r, g: *g, b: *b }),
            ("GRAY" | "GREY", [g]) => Some(Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 - g }),
            // CorelDRAW stores L 0..1 and a, b as 0..1 for -128..127.
            ("LAB", [l, a, b]) => Some(lab_to_rgb(l * 100.0, a * 255.0 - 128.0, b * 255.0 - 128.0)),
            // Colours referring to another colour space by name are skipped.
            _ => None,
        }
    }
}

/// CIE L*a*b* (D50, as palettes use) to sRGB.
pub fn lab_to_rgb(l: f64, a: f64, b: f64) -> Color {
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let f = |t: f64| if t > 6.0 / 29.0 { t * t * t } else { 3.0 * (6.0f64 / 29.0).powi(2) * (t - 4.0 / 29.0) };
    let (x, y, z) = (0.9642 * f(fx), f(fy), 0.8249 * f(fz));
    // Bradford-adapted D50 XYZ to linear sRGB.
    let lin = [3.1339 * x - 1.6169 * y - 0.4906 * z, -0.9788 * x + 1.9161 * y + 0.0335 * z, 0.0719 * x - 0.2290 * y + 1.4052 * z];
    let g = |v: f64| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    };
    Color::Rgb { r: g(lin[0]), g: g(lin[1]), b: g(lin[2]) }
}

/// A CorelDRAW XML palette of `colours` (opens in CorelDRAW and in Curvexa).
pub fn write_palette(name: &str, colours: &[(String, Color)]) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
    let mut s = format!("<?xml version=\"1.0\"?>\n<palette name=\"{}\">\n<colors>\n<page>\n", esc(name));
    for (n, c) in colours {
        let line = match c.process() {
            Color::Rgb { r, g, b } => format!("<color name=\"{}\" cs=\"RGB\" tints=\"{r:.4},{g:.4},{b:.4}\"/>\n", esc(n)),
            Color::Cmyk { c, m, y, k } => format!("<color name=\"{}\" cs=\"CMYK\" tints=\"{c:.4},{m:.4},{y:.4},{k:.4}\"/>\n", esc(n)),
            Color::Spot { .. } => unreachable!(),
        };
        s.push_str(&line);
    }
    s.push_str("</page>\n</colors>\n</palette>\n");
    s
}

/// The distinct solid fill and outline colours used by `shapes`, in order of first use.
pub fn colours_of<'a>(shapes: impl Iterator<Item = &'a Shape>) -> Vec<Color> {
    let mut out: Vec<Color> = vec![];
    let mut add = |c: Color| {
        if !out.iter().any(|o| same_color(*o, c)) {
            out.push(c);
        }
    };
    for s in shapes {
        for l in s.leaves() {
            if let Fill::Solid(c) = l.fill {
                add(c);
            }
            if let Some(st) = &l.stroke {
                add(st.color);
            }
        }
    }
    out
}

/// A palette name for a colour: its ink percentages.
pub fn colour_name(c: Color) -> String {
    let p = |v: f64| (v * 100.0).round();
    match c.process() {
        Color::Cmyk { c, m, y, k } => format!("C{} M{} Y{} K{}", p(c), p(m), p(y), p(k)),
        Color::Rgb { r, g, b } => format!("R{} G{} B{}", (r * 255.0).round(), (g * 255.0).round(), (b * 255.0).round()),
        Color::Spot { .. } => unreachable!(),
    }
}

/// Every text object in the document, groups included (and the master layers).
fn texts_deep(doc: &Document) -> Vec<&Shape> {
    fn walk<'a>(s: &'a Shape, out: &mut Vec<&'a Shape>) {
        match &s.geometry {
            Geometry::Group(children) => children.iter().for_each(|c| walk(c, out)),
            Geometry::Text { .. } => out.push(s),
            _ => {}
        }
    }
    let mut out = vec![];
    for s in doc.shapes().chain(doc.master.iter().flat_map(|l| &l.shapes)) {
        walk(s, &mut out);
    }
    out
}

/// The font families the document's text uses, with how many text objects use each.
pub fn fonts_used(doc: &Document) -> std::collections::BTreeMap<String, usize> {
    let mut out = std::collections::BTreeMap::new();
    for s in texts_deep(doc) {
        let Geometry::Text { font, spans, .. } = &s.geometry else { continue };
        let mut mine: Vec<&str> = vec![font];
        mine.extend(spans.iter().filter_map(|r| r.font.as_deref()));
        mine.sort();
        mine.dedup();
        for f in mine {
            *out.entry(f.to_string()).or_insert(0) += 1;
        }
    }
    out
}

/// Commands giving every text in font `from` (whole objects and styled runs) font `to` instead.
pub fn replace_font(doc: &Document, from: &str, to: &str) -> Vec<crate::Command> {
    texts_deep(doc).into_iter().filter_map(|s| {
        let Geometry::Text { text, font, size, spans, align, wrap, para } = &s.geometry else { return None };
        let swap = |f: &str| if f.eq_ignore_ascii_case(from) { to.to_string() } else { f.to_string() };
        let spans2: Vec<text::TextSpan> = spans.iter().map(|r| text::TextSpan { font: r.font.as_deref().map(swap), ..r.clone() }).collect();
        let font2 = swap(font);
        (font2 != *font || spans2 != *spans).then(|| crate::Command::SetGeometry { id: s.id, geometry: Geometry::Text { text: text.clone(), font: font2, size: *size, spans: spans2, align: *align, wrap: *wrap, para: para.clone() } })
    }).collect()
}
/// Colour harmonies: hue turns (degrees) from a base colour.
pub const HARMONIES: [(&str, &[f64]); 6] = [
    ("Complementary", &[180.0]),
    ("Analogous", &[-30.0, 30.0]),
    ("Triad", &[120.0, 240.0]),
    ("Split complementary", &[150.0, 210.0]),
    ("Tetrad (rectangle)", &[60.0, 180.0, 240.0]),
    ("Square", &[90.0, 180.0, 270.0]),
];

/// `c` with its hue turned by `deg`, saturation and brightness kept; given in
/// the same colour model (RGB stays RGB, anything else comes back as CMYK).
pub fn turn_hue(c: Color, deg: f64) -> Color {
    let [r, g, b] = c.to_rgb();
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d < 1e-9 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let (s, v) = (if max > 0.0 { d / max } else { 0.0 }, max);
    let h = (h + deg).rem_euclid(360.0) / 60.0;
    let x = |n: f64| {
        let k = (n + h).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    let (r, g, b) = (x(5.0), x(3.0), x(1.0));
    match c {
        Color::Rgb { .. } => Color::Rgb { r, g, b },
        _ => {
            let k = 1.0 - r.max(g).max(b);
            let f = |x: f64| if k < 1.0 { (1.0 - x - k) / (1.0 - k) } else { 0.0 };
            Color::cmyk(f(r), f(g), f(b), k)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Engine};
    use kurbo::ParamCurve;

    fn line(a: (f64, f64), b: (f64, f64)) -> BezPath {
        let mut p = BezPath::new();
        p.move_to(a);
        p.line_to(b);
        p
    }

    /// Outlines as objects, checked point by point: what lies within half the width of the line is in.
    #[test]
    fn outlines_are_right_everywhere() {
        use crate::tests::{drawn, inside, lines, random, seeds};
        let (first, many) = seeds(60);
        let mut wrong = vec![];
        for seed in first..first + many {
            let mut rnd = random(seed);
            let mut p = drawn(&mut rnd);
            let open = rnd() < 0.5;
            if open {
                // A line of a few bends, some of them tight.
                p = BezPath::new();
                let mut at = || Point::new(rnd() * 60.0, rnd() * 60.0);
                p.move_to(at());
                for k in 0..4 {
                    if (seed + k) % 3 == 0 { p.line_to(at()) } else { p.curve_to(at(), at(), at()) }
                }
            }
            if p.elements().is_empty() {
                continue; // no such font on this machine
            }
            let size = p.bounding_box().width().min(p.bounding_box().height());
            let half = size * [0.01, 0.05, 0.2, 0.6][(rnd() * 4.0) as usize];
            let mut s = Shape::new(Geometry::Path(p.clone()), Affine::IDENTITY);
            let mut st = Stroke::solid(Color::BLACK, 2.0 * half);
            (st.join, st.cap) = (outline::Join::Round, outline::Cap::Round);
            s.stroke = Some(st);
            let r = outline_to_object(&s).unwrap().to_path();
            let lr = lines(&r, 0.002);
            // The line itself, not closed.
            let mut flat = BezPath::new();
            kurbo::flatten(p.iter(), 0.002, |e| flat.push(e));
            let line: Vec<_> = flat.segments().collect();
            let all = p.bounding_box().inflate(half * 1.3, half * 1.3);
            let mut off = vec![];
            for _ in 0..400 {
                let q = Point::new(all.x0 + rnd() * all.width(), all.y0 + rnd() * all.height());
                let far = line.iter().map(|l| kurbo::ParamCurveNearest::nearest(l, q, 1e-9).distance_sq).fold(f64::MAX, f64::min).sqrt();
                if (far - half).abs() > 0.03 * half + 0.05 && inside(&lr, q) != (far < half) {
                    off.push(q);
                }
            }
            if !off.is_empty() {
                wrong.push(format!("{seed}{} by {half:.2}: {} points", if open { " open" } else { "" }, off.len()));
                if let Ok(to) = std::env::var("SHAPING_SVG") {
                    let marks = off.iter().map(|p| format!("<circle cx='{}' cy='{}' r='.4'/>", p.x, p.y)).collect::<String>();
                    std::fs::write(format!("{to}/o{seed}.svg"), format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='{} {} {} {}' width='600' height='600'><path d='{}' fill='#f00' fill-opacity='.25' stroke='#f00' stroke-width='.1'/><path d='{}' fill='none' stroke='#00f' stroke-width='.3'/>{marks}</svg>", all.x0, all.y0, all.width(), all.height(), r.to_svg(), p.to_svg())).unwrap();
                }
            }
        }
        println!("{} wrong {:?}", wrong.len(), &wrong[..wrong.len().min(40)]);
        assert!(wrong.is_empty());
    }

    #[test]
    fn outline_becomes_a_filled_object() {
        let mut s = Shape::new(Geometry::Path(line((0.0, 0.0), (100.0, 0.0))), Affine::IDENTITY);
        s.stroke = Some(Stroke::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0), 10.0));
        let o = outline_to_object(&s).unwrap();
        let b = o.bbox();
        assert!((b.height() - 10.0).abs() < 0.1 && (b.width() - 100.0).abs() < 0.1, "{b:?}");
        assert_eq!(o.fill, Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        assert!(o.stroke.is_none());
        assert!(o.hit(Point::new(50.0, 4.0), 0.0) && !o.hit(Point::new(50.0, 6.0), 0.0));
        // Dashes give separate pieces.
        s.stroke.as_mut().unwrap().dash = vec![1.0, 1.0];
        let d = outline_to_object(&s).unwrap();
        assert!(!d.hit(Point::new(15.0, 0.0), 0.0) && d.hit(Point::new(5.0, 0.0), 0.0));
        s.stroke = None;
        assert!(outline_to_object(&s).is_none());
    }

    #[test]
    fn all_to_curves_reaches_into_groups() {
        let r = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY);
        let p = Shape::new(Geometry::Path(line((0.0, 0.0), (5.0, 5.0))), Affine::IDENTITY);
        let g = Geometry::Group(vec![r, p.clone()]);
        let Some(Geometry::Group(k)) = curves_deep(&g) else { panic!() };
        assert!(k.iter().all(|s| matches!(s.geometry, Geometry::Path(_))));
        assert!(curves_deep(&Geometry::Group(vec![p])).is_none());
    }

    #[test]
    fn saved_find_queries() {
        let mut t = Shape::new(Geometry::Text { text: "Hi".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: crate::text::Align::Left, wrap: None, para: Default::default() }, Affine::IDENTITY);
        t.fill = Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 });
        let mut r = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY);
        r.fill = Fill::Solid(Color::Spot { ink: 1, tint: 1.0, c: 0.0, m: 1.0, y: 0.0, k: 0.0 });
        r.stroke = Some(Stroke::solid(Color::BLACK, 0.1));
        r.overprint_line = true;
        let name = |n: &str| FIND_PRESETS.iter().position(|p| p.starts_with(n)).unwrap();
        assert!(preset_matches(name("Text with RGB"), &t) && !preset_matches(name("Text with RGB"), &r));
        assert!(preset_matches(name("Spot-colour fills"), &r) && !preset_matches(name("Spot-colour fills"), &t));
        assert!(preset_matches(name("Overprinted"), &r) && preset_matches(name("Hairlines"), &r));
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let g = Shape::new(Geometry::Group(vec![r.clone()]), Affine::IDENTITY);
        e.apply(Command::AddShape { page: 0, layer: 0, shape: g }).unwrap();
        e.apply(Command::AddShape { page: 0, layer: 0, shape: t }).unwrap();
        assert_eq!(find_preset(&e.doc, 0, name("Spot-colour fills")).len(), 1);
    }

    #[test]
    fn curves_join_end_to_end() {
        // Three sides of a square, one drawn backwards, with a small gap: one closed curve.
        let mut p = line((0.0, 0.0), (10.0, 0.0));
        p.extend(line((10.0, 10.0), (10.0, 0.2)));
        p.extend(line((10.0, 10.0), (0.0, 10.0)));
        p.extend(line((0.0, 10.0), (0.0, 0.1)));
        let j = join_curves(&p, 0.5);
        let subs = subpaths(&j);
        assert_eq!(subs.len(), 1, "{j:?}");
        assert!(is_closed(&subs[0]));
        assert!((j.area().abs() - 100.0).abs() < 3.0);
        // Far apart: left alone.
        let mut q = line((0.0, 0.0), (1.0, 0.0));
        q.extend(line((5.0, 5.0), (6.0, 5.0)));
        assert_eq!(subpaths(&join_curves(&q, 0.5)).len(), 2);
    }

    #[test]
    fn spiral_and_graph_paper() {
        let s = spiral(3.0, 50.0, 50.0, 1.0);
        let b = s.bounding_box();
        assert!(b.width() > 90.0 && b.width() < 101.0, "{b:?}");
        let Geometry::Group(cells) = graph_paper(4, 3, 40.0, 30.0) else { panic!() };
        assert_eq!(cells.len(), 12);
        assert_eq!(cells[5].transform * Point::ZERO, Point::new(10.0, 10.0));
        // Cells get their own ids when added.
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(graph_paper(2, 2, 10.0, 10.0), Affine::IDENTITY) }).unwrap()[0];
        e.apply(Command::Ungroup { id }).unwrap();
        let ids: std::collections::HashSet<_> = e.doc.shapes().map(|s| s.id).collect();
        assert_eq!(ids.len(), 4);
        assert!(!ids.contains(&0));
    }

    #[test]
    fn three_point_shapes() {
        let (a, b) = (Point::new(0.0, 0.0), Point::new(10.0, 10.0));
        let mut r = three_point_rect(a, b, Point::new(0.0, 10.0));
        r.fill = Fill::Solid(Color::BLACK);
        assert!((r.to_path().area().abs() - 200.0f64.sqrt() * 50.0f64.sqrt()).abs() < 1e-6);
        assert!(r.hit(Point::new(4.0, 5.0), 0.0) && !r.hit(Point::new(6.0, 4.0), 0.0));
        let e = three_point_ellipse(Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(10.0, 5.0));
        let eb = e.bbox();
        assert!((eb.width() - 20.0).abs() < 1e-6 && (eb.height() - 10.0).abs() < 1e-6, "{eb:?}");
        let c = three_point_curve(Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(5.0, 5.0));
        let Geometry::Path(p) = &c.geometry else { panic!() };
        let mid = p.segments().next().unwrap().eval(0.5);
        assert!((mid - Point::new(5.0, 5.0)).hypot() < 1e-9, "passes through the third point");
    }

    #[test]
    fn eraser_cuts_a_channel() {
        let mut s = Shape::new(Geometry::Rect { w: 100.0, h: 20.0, radius: 0.0 }, Affine::IDENTITY);
        s.fill = Fill::Solid(Color::BLACK);
        let area = eraser_area(&[Point::new(50.0, -10.0), Point::new(50.0, 30.0)], 10.0);
        let cut = erase(&s, &area).unwrap();
        assert!(!cut.hit(Point::new(50.0, 10.0), 0.0) && cut.hit(Point::new(20.0, 10.0), 0.0) && cut.hit(Point::new(80.0, 10.0), 0.0));
        let far = eraser_area(&[Point::new(500.0, 0.0)], 10.0);
        assert!(erase(&s, &far).is_none());
    }

    #[test]
    fn find_and_replace() {
        let mut d = Document::new(100.0, 100.0);
        let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        let mut a = Shape::new(Geometry::Rect { w: 1.0, h: 1.0, radius: 0.0 }, Affine::IDENTITY);
        (a.id, a.fill) = (1, Fill::Solid(red));
        let mut t = Shape::new(Geometry::Text { text: "Hello World".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() }, Affine::IDENTITY);
        t.id = 2;
        d.pages[0].layers[0].shapes = vec![a, t.clone()];
        assert_eq!(find(&d, None, &Query { fill: Some(Color::cmyk(0.0, 0.999, 1.0, 0.0)), ..Default::default() }), vec![1]);
        assert_eq!(find(&d, None, &Query { kind: Some("text".into()), ..Default::default() }), vec![2]);
        assert_eq!(find(&d, Some(0), &Query { text: Some("WORLD".into()), ..Default::default() }), vec![2]);
        let Some(Geometry::Text { text, .. }) = replace_text(&t.geometry, "world", "Moon") else { panic!() };
        assert_eq!(text, "Hello Moon");
        assert!(replace_text(&t.geometry, "xyz", "q").is_none());
        // A match over two styles is replaced, in the style it starts with.
        let run = |s: &str, bold| text::TextSpan { text: s.into(), bold, ..Default::default() };
        let mut styled = t.geometry.clone();
        let Geometry::Text { text, spans, .. } = &mut styled else { panic!() };
        (*text, *spans) = ("a FeSiO3 b feSiO3".into(), vec![run("a ", false), run("Fe", true), run("SiO3 b feSiO3", false)]);
        let Some(Geometry::Text { text, spans, .. }) = replace_text(&styled, "fesio3", "MgO") else { panic!() };
        assert_eq!((text.as_str(), spans), ("a MgO b MgO", vec![run("a ", false), run("MgO", true), run(" b MgO", false)]));
    }

    #[test]
    fn hyphenation_points() {
        let h = hyphenate("Hyphenation of extraordinary meteorites, 2026.");
        assert!(h.starts_with("Hy\u{AD}phen\u{AD}"), "{h:?}");
        assert!(h.contains("mete\u{AD}orites") || h.contains("me\u{AD}te\u{AD}orites"), "{h:?}");
        assert_eq!(h.replace('\u{AD}', ""), "Hyphenation of extraordinary meteorites, 2026.");
        assert_eq!(hyphenate(&h), h, "running it twice changes nothing");
        let g = Geometry::Text { text: "remarkable".into(), font: "Arial".into(), size: 10.0, spans: vec![], align: Default::default(), wrap: Some(30.0), para: Default::default() };
        let Some(Geometry::Text { text, .. }) = map_runs(&g, hyphenate) else { panic!() };
        assert!(text.contains('\u{AD}'));
        assert!(map_runs(&g, |s| s.to_string()).is_none());
    }

    #[test]
    fn quick_corrections() {
        let rules: Vec<(String, String)> = QUICK_CORRECT.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(quick_correct("I saw teh", &rules), Some((3, "the".into())));
        // Replacing ignores case even beside characters whose lowercase is longer.
        let g = Geometry::Text { text: "İstanbul STRASSE straße".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: crate::text::Align::Left, wrap: None, para: Default::default() };
        let Some(Geometry::Text { text, .. }) = replace_text(&g, "strasse", "road") else { panic!() };
        assert_eq!(text, "İstanbul road straße");
        assert_eq!(quick_correct("Teh", &rules), Some((3, "The".into())));
        assert_eq!(quick_correct("Copyright (c)", &rules), Some((3, "©".into())));
        assert_eq!(quick_correct("see you on monday", &rules), Some((6, "Monday".into())));
        assert_eq!(quick_correct("wait...", &rules), Some((3, "…".into())));
        assert_eq!(quick_correct("METeorite", &rules), None, "only two initial capitals are fixed");
        assert_eq!(quick_correct("the THis", &rules), Some((4, "This".into())));
        assert_eq!(quick_correct("Done. next", &rules), Some((4, "Next".into())));
        assert_eq!(quick_correct("the next", &rules), None);
        assert_eq!(quick_correct("", &rules), None);
    }

    #[test]
    fn text_styles_carry_font_and_paragraph() {
        let t = Shape::new(Geometry::Text { text: "x".into(), font: "Georgia".into(), size: 30.0, spans: vec![], align: Default::default(), wrap: None, para: text::Para { line_spacing: 1.5, ..Default::default() } }, Affine::IDENTITY);
        let st = ObjectStyle::from_shape("Heading", &t);
        let mut other = Shape::new(Geometry::Text { text: "y".into(), font: "Arial".into(), size: 10.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() }, Affine::IDENTITY);
        st.apply_to(&mut other);
        let Geometry::Text { font, size, para, .. } = &other.geometry else { panic!() };
        assert_eq!((font.as_str(), *size, para.line_spacing), ("Georgia", 30.0, 1.5));
    }

    #[test]
    fn bullets_for_some_paragraphs() {
        let g = Geometry::Text { text: "Head\none\ntwo".into(), font: "Arial".into(), size: 10.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() };
        let some = toggle_list(&g, Some(6..10)).unwrap();
        let (runs, .., para) = some.text_runs().unwrap();
        assert_eq!((text::listed(&runs, &para), runs.len()), (2, 2), "{runs:?}");
        // The heading stays at the left edge, the others stand in.
        let c = text::carets_para(&runs, "Arial", 10.0, 12.0, text::Align::Left, &para);
        assert_eq!([0, 5, 9].map(|i| c[i].0), [0.0, 15.0, 15.0]);
        // Out again one by one: the list goes with the last.
        let one = toggle_list(&some, Some(5..5)).unwrap();
        assert_eq!(text::listed(&one.text_runs().unwrap().0, &para), 1);
        assert_eq!(toggle_list(&one, Some(9..9)).unwrap(), g);
        assert_eq!(toggle_list(&toggle_list(&g, None).unwrap(), None).unwrap(), g);
    }

    #[test]
    fn cases_of_text() {
        assert_eq!(change_case("hello world. bye now", Case::Sentence), "Hello world. Bye now");
        assert_eq!(change_case("hello big-world", Case::Title), "Hello Big-World");
        assert_eq!(change_case("AbC", Case::Toggle), "aBc");
        assert_eq!(text_stats("two words\nhere"), (3, 12, 2));
        // Styled runs keep their length.
        let spans = vec![text::TextSpan { text: "ab".into(), ..Default::default() }, text::TextSpan { text: "cd".into(), bold: true, ..Default::default() }];
        let g = Geometry::Text { text: "abcd".into(), font: "Arial".into(), size: 10.0, spans, align: Default::default(), wrap: None, para: Default::default() };
        let Some(Geometry::Text { spans, .. }) = map_text(&g, |s| change_case(s, Case::Upper)) else { panic!() };
        assert_eq!((spans[0].text.as_str(), spans[1].text.as_str(), spans[1].bold), ("AB", "CD", true));
    }

    fn engine_with_two_rects() -> (Engine, ShapeId, ShapeId) {
        let mut e = Engine::new(Document::new(200.0, 200.0));
        let r = |x: f64| Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((x, 0.0))) };
        let a = e.apply(r(0.0)).unwrap()[0];
        let b = e.apply(r(50.0)).unwrap()[0];
        (e, a, b)
    }

    #[test]
    fn undo_history_and_repeat() {
        let (mut e, a, b) = engine_with_two_rects();
        let red = Fill::Solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
        e.apply(Command::SetFill { id: a, fill: red.clone() }).unwrap();
        assert_eq!(e.history().0, ["Add object", "Add object", "Set fill"]);
        // Repeat gives the next selection the same fill.
        e.repeat(&[b]).unwrap();
        assert_eq!(e.doc.find(b).unwrap().fill, red);
        e.undo();
        assert_eq!(e.history().1, [&"Set fill".to_string()]);
        // Jump back to after the first object, then forward again.
        e.go_to(1);
        assert_eq!(e.doc.shapes().count(), 1);
        e.go_to(3);
        assert_eq!(e.doc.find(a).unwrap().fill, red);
        // Dragging (a preview) is remembered too.
        e.preview(Command::Transform { id: a, by: Affine::translate((5.0, 0.0)) }).unwrap();
        e.commit();
        assert_eq!(e.history().0.last().unwrap(), "Transform");
        e.repeat(&[b]).unwrap();
        assert_eq!(e.doc.find(b).unwrap().bbox().x0, 55.0);
        assert!(e.repeat(&[]).is_ok(), "an object-free change repeats as it was");
    }

    #[test]
    fn styles_follow_their_definition() {
        let (mut e, a, b) = engine_with_two_rects();
        let blue = Color::cmyk(1.0, 0.5, 0.0, 0.0);
        let style = ObjectStyle { name: "Heading".into(), fill: Some(Fill::Solid(blue)), outline: Some(None), opacity: None, font: None, size: None, para: None, members: vec![] };
        e.apply(Command::SetObjectStyle { style }).unwrap();
        e.apply(Command::ApplyObjectStyle { name: "heading".into(), ids: vec![a, b] }).unwrap();
        assert!(e.doc.find(b).unwrap().stroke.is_none());
        let green = Fill::Solid(Color::cmyk(1.0, 0.0, 1.0, 0.0));
        let changed = ObjectStyle { fill: Some(green.clone()), ..e.doc.styles[0].clone() };
        e.apply(Command::SetObjectStyle { style: ObjectStyle { members: vec![], ..changed } }).unwrap();
        assert_eq!(e.doc.find(a).unwrap().fill, green, "members kept when the definition changes");
        e.apply(Command::DeleteShape { id: b }).unwrap();
        assert_eq!(e.doc.styles[0].members, vec![a]);
        // Colour styles: changing one recolours every use.
        e.apply(Command::SetColorStyle { name: "Brand".into(), color: Color::cmyk(1.0, 0.0, 1.0, 0.0) }).unwrap();
        e.apply(Command::SetColorStyle { name: "Brand".into(), color: Color::cmyk(0.0, 0.0, 1.0, 0.0) }).unwrap();
        assert_eq!(e.doc.find(a).unwrap().fill, Fill::Solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
        assert!(e.apply(Command::SetColorStyle { name: " ".into(), color: blue }).is_err());
    }

    #[test]
    fn page_numbers_stay_current() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        e.apply(Command::AddPage { width: 100.0, height: 100.0 }).unwrap();
        let ins = |page| Command::InsertPageNumber { page, layer: 0, at: Point::new(10.0, 90.0), template: "Page {page} of {pages}".into(), font: "Arial".into(), size: 10.0 };
        let ids = e.apply(Command::Batch(vec![ins(0), ins(1)])).unwrap();
        let text = |e: &Engine, id| match &e.doc.find(id).unwrap().geometry {
            Geometry::Text { text, .. } => text.clone(),
            _ => panic!(),
        };
        assert_eq!(text(&e, ids[1]), "Page 2 of 2");
        e.apply(Command::AddPage { width: 100.0, height: 100.0 }).unwrap();
        assert_eq!(text(&e, ids[0]), "Page 1 of 3");
        e.apply(Command::DeletePage { page: 0 }).unwrap();
        assert_eq!(text(&e, ids[1]), "Page 1 of 2");
        assert_eq!(e.doc.page_fields.len(), 1);
        e.apply(Command::RenamePage { page: 0, name: " Cover ".into() }).unwrap();
        assert_eq!(e.doc.pages[0].name, "Cover");
    }

    /// Reads every palette of an installed CorelDRAW (path in CORELDRAW_PALETTES).
    #[test]
    #[ignore]
    fn installed_corel_palettes() {
        let dir = std::env::var("CORELDRAW_PALETTES").expect("set CORELDRAW_PALETTES");
        let mut stack = vec![std::path::PathBuf::from(dir)];
        let (mut ok, mut empty) = (0, vec![]);
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "xml") {
                    match read_palette(&std::fs::read_to_string(&p).unwrap_or_default()) {
                        Ok(c) if !c.is_empty() => ok += 1,
                        _ => empty.push(p.file_name().unwrap().to_string_lossy().into_owned()),
                    }
                }
            }
        }
        println!("read {ok}; without process colours: {empty:?}");
        assert!(ok > 100);
    }

    #[test]
    fn palettes_read_and_write() {
        let corel = r#"<?xml version="1.0"?><palette><colors><page>
            <color name="C0 M39 Y37 K0" cs="CMYK" tints="0,0.39,0.37,0"></color>
            <color name="Sky &amp; Sea" cs="RGB" tints="0.2,0.4,1"/>
            <color name="Lab one" cs="LAB" tints="0.5,0.5,0.5"/><color name="By name" cs="PANTONE 1 C" tints="1"/></page></colors></palette>"#;
        let p = read_palette(corel).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].1, Color::cmyk(0.0, 0.39, 0.37, 0.0));
        assert_eq!(p[1].0, "Sky & Sea");
        let back = read_palette(&write_palette("mine", &p)).unwrap();
        assert_eq!(back.len(), 3);
        assert!(same_color(back[1].1, p[1].1));
        let gpl = "GIMP Palette\nName: x\nColumns: 4\n#\n255   0   0\tRed\n  0 128 255 Blue sky\n";
        let g = read_palette(gpl).unwrap();
        assert_eq!(g[1].0, "Blue sky");
        assert!(same_color(g[0].1, Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }));
        assert!(read_palette("<palette/>").is_err());
        // Lab colours, and spot libraries kept as named colour spaces.
        let white = lab_to_rgb(100.0, 0.0, 0.0).to_rgb();
        assert!(white.iter().all(|v| (v - 1.0).abs() < 0.01), "{white:?}");
        let spot = r#"<palette><colorspaces><cs name="PANTONE X C" fixedID="1"><color cs="LAB" tints="0.5,0.50196,0.50196"/></cs></colorspaces><colors><page><color cs="PANTONE X C" tints="1"/></page></colors></palette>"#;
        let s = read_palette(spot).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].0, "PANTONE X C");
        let grey = s[0].1.to_rgb();
        assert!((grey[0] - 0.466).abs() < 0.01 && (grey[0] - grey[2]).abs() < 0.01, "{grey:?}");
    }

    #[test]
    fn fonts_used_and_replaced() {
        let mut e = crate::Engine::new(Document::default());
        let t = |font: &str| Shape::new(Geometry::Text { text: "Ab".into(), font: font.into(), size: 12.0, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() }, Affine::IDENTITY);
        e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: t("Gone Sans") }).unwrap();
        let inner = t("Gone Sans");
        e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Group(vec![inner, t("Arial")]), Affine::IDENTITY) }).unwrap();
        let used = fonts_used(&e.doc);
        assert_eq!((used["Gone Sans"], used["Arial"]), (2, 1));
        let cmds = replace_font(&e.doc, "gone sans", "Arial");
        assert_eq!(cmds.len(), 2, "both, the one in the group too");
        e.apply(crate::Command::Batch(cmds)).unwrap();
        assert_eq!(fonts_used(&e.doc).into_iter().collect::<Vec<_>>(), vec![("Arial".to_string(), 3)]);
    }

    #[test]
    fn hue_turns_for_harmonies() {
        let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
        let near = |a: Color, b: [f64; 3]| a.to_rgb().iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
        assert!(near(turn_hue(red, 180.0), [0.0, 1.0, 1.0]), "complement of red is cyan");
        assert!(near(turn_hue(red, 120.0), [0.0, 1.0, 0.0]));
        assert!(near(turn_hue(red, 240.0), [0.0, 0.0, 1.0]));
        // CMYK in, CMYK out; greys have no hue to turn.
        assert!(matches!(turn_hue(Color::cmyk(0.0, 1.0, 1.0, 0.0), 180.0), Color::Cmyk { .. }));
        let grey = Color::Rgb { r: 0.5, g: 0.5, b: 0.5 };
        assert!(near(turn_hue(grey, 90.0), [0.5, 0.5, 0.5]));
    }}

/// Text > Convert: artistic text becomes paragraph text in a frame as wide
/// as the text, and paragraph text becomes artistic text (no frame).
pub fn convert_text(g: &Geometry) -> Option<Geometry> {
    let Geometry::Text { text, font, size, spans, align, wrap, para } = g else { return None };
    let new_wrap = match wrap {
        Some(_) => None,
        None => Some(kurbo::Shape::bounding_box(&g.to_local_path()).width().max(*size) + 1.0),
    };
    let mut para = para.clone();
    if new_wrap.is_none() {
        (para.frame_height, para.columns) = (0.0, para.columns.min(1));
    }
    Some(Geometry::Text { text: text.clone(), font: font.clone(), size: *size, spans: spans.clone(), align: *align, wrap: new_wrap, para })
}

/// The frame of a paragraph text on the page, and whether the text runs past it. A frame without a height of its
/// own ends with the text. None for other objects, and for text on a path, turned or skewed.
pub fn text_frame(s: &Shape) -> Option<(kurbo::Rect, bool)> {
    let r = local_frame(s)?;
    let ink = (s.transform.inverse()).transform_rect_bbox(s.bbox());
    let Geometry::Text { size, text, .. } = &s.geometry else { return None };
    let past = !text.trim().is_empty() && (ink.y1 > r.y1 + 0.05 * size || ink.x1 > r.x1 + size);
    Some((s.transform.transform_rect_bbox(r), past))
}

/// The same in the text's own space.
fn local_frame(s: &Shape) -> Option<kurbo::Rect> {
    let Geometry::Text { text, font, size, spans, align, wrap: Some(width), para } = &s.geometry else { return None };
    let [a, b, c, d, ..] = s.transform.as_coeffs();
    if b != 0.0 || c != 0.0 || a == 0.0 || d == 0.0 || para.on_path.is_some() {
        return None;
    }
    let first = spans.first();
    let (up, down) = crate::text::reach(first.and_then(|r| r.font.as_deref()).unwrap_or(font), first.is_some_and(|r| r.bold), first.is_some_and(|r| r.italic));
    let top = -up * first.and_then(|r| r.size).unwrap_or(*size);
    let bottom = if para.frame_height > 0.0 {
        top + para.frame_height
    } else if text.trim().is_empty() {
        down * size
    } else {
        s.transform.inverse().transform_rect_bbox(s.bbox()).y1.max(down * size)
    };
    let left = -align.origin(*width);
    Some(kurbo::Rect::new(left, top, left + width, bottom))
}

/// Paragraph text in the frame `to` (on the page): the lines wrap anew, the letters keep their size.
pub fn set_text_frame(s: &Shape, to: kurbo::Rect) -> Option<Command> {
    let old = local_frame(s)?;
    let Geometry::Text { text, font, size, spans, align, para, .. } = &s.geometry else { return None };
    let to = s.transform.inverse().transform_rect_bbox(to);
    // Not smaller than a letter: the side that did not move stays.
    let side = |old: (f64, f64), to: (f64, f64), least: f64| match to {
        (a, b) if b - a >= least => to,
        (a, b) if (b - old.1).abs() < (a - old.0).abs() => (b - least, b),
        (a, _) => (a, a + least),
    };
    let (x0, x1) = side((old.x0, old.x1), (to.x0, to.x1), *size);
    let (y0, y1) = side((old.y0, old.y1), (to.y0, to.y1), para.line_height(*size));
    let mut para = para.clone();
    // A height is only set where it changes: a frame without one grows with its text.
    if ((y1 - y0) - old.height()).abs() > 1e-6 * size {
        para.frame_height = y1 - y0;
    }
    // The text hangs from its alignment's edge.
    let by = kurbo::Affine::translate(s.transform * kurbo::Point::new(x0 + align.origin(x1 - x0), y0 - old.y0) - s.transform * kurbo::Point::ORIGIN);
    let geometry = Geometry::Text { text: text.clone(), font: font.clone(), size: *size, spans: spans.clone(), align: *align, wrap: Some(x1 - x0), para };
    Some(Command::Batch(vec![Command::Transform { id: s.id, by }, Command::SetGeometry { id: s.id, geometry }]))
}

/// Text > Paragraph Text Frame > Fit Text to Frame: the size (and every
/// run's own size, in proportion) that fills the frame's height without
/// running past it. None for artistic text or a frame with no height.
pub fn fit_text_to_frame(g: &Geometry) -> Option<Geometry> {
    let Geometry::Text { text, font, size, spans, align, wrap, para } = g else { return None };
    if wrap.is_none() || para.frame_height <= 0.0 {
        return None;
    }
    let scaled = |k: f64| {
        let spans: Vec<crate::text::TextSpan> = spans.iter().map(|s| crate::text::TextSpan { size: s.size.map(|v| v * k), ..s.clone() }).collect();
        Geometry::Text { text: text.clone(), font: font.clone(), size: size * k, spans, align: *align, wrap: *wrap, para: crate::text::Para { frame_height: 0.0, ..para.clone() } }
    };
    // The text's height at scale k, measured with the frame unlimited.
    let height = |k: f64| {
        let r = kurbo::Shape::bounding_box(&scaled(k).to_local_path());
        if r.height().is_finite() { r.y1 + size * k * 0.3 } else { 0.0 }
    };
    let (mut lo, mut hi) = (0.05, 20.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if height(mid) <= para.frame_height { lo = mid } else { hi = mid }
    }
    let Geometry::Text { text, font, size, spans, align, wrap, .. } = scaled(lo) else { unreachable!() };
    Some(Geometry::Text { text, font, size, spans, align, wrap, para: para.clone() })
}

#[cfg(test)]
mod convert_tests {
    use super::*;

    #[test]
    fn frames_are_set_from_every_handle() {
        use crate::text::Align;
        let words = "The minerals of the lower mantle of the Earth are found in the melt veins of these stones.";
        for (align, a, d) in [(Align::Justify, 1.0, 1.0), (Align::Right, 2.0, 1.0), (Align::Center, -1.0, 1.5), (Align::Left, 1.0, -1.0)] {
            // Which sides move, inwards by 50 and out by 30 points.
            for [l, t, r, b] in [[50.0, 0.0, 0.0, 0.0], [0.0, 0.0, -50.0, 0.0], [0.0, -30.0, 0.0, 0.0], [0.0, 0.0, 0.0, 30.0], [50.0, -30.0, 0.0, 0.0], [0.0, 0.0, -50.0, 30.0]] {
                let mut doc = crate::Document::new(900.0, 400.0);
                let s = Shape::new(Geometry::Text { text: words.into(), font: "Arial".into(), size: 10.0, spans: vec![], align, wrap: Some(200.0), para: Default::default() }, kurbo::Affine::new([a, 0.0, 0.0, d, 450.0, 100.0]));
                doc.pages[0].layers[0].shapes.push(Shape { id: 1, ..s });
                doc.next_id = 2;
                let mut e = crate::Engine::new(doc);
                let (was, past) = text_frame(e.doc.find(1).unwrap()).unwrap();
                assert!(!past);
                let want = kurbo::Rect::new(was.x0 + l, was.y0 + t, was.x1 + r, was.y1 + b);
                let cmd = set_text_frame(e.doc.find(1).unwrap(), want).unwrap();
                e.apply(cmd).unwrap();
                let (now, _) = text_frame(e.doc.find(1).unwrap()).unwrap();
                let Geometry::Text { size, para, .. } = &e.doc.find(1).unwrap().geometry else { panic!() };
                assert_eq!((*size, para.frame_height > 0.0), (10.0, t != 0.0 || b != 0.0));
                // A frame narrower but with no height of its own ends where its text does.
                let foot = para.frame_height > 0.0;
                let off = (now.x0 - want.x0).abs() + (now.x1 - want.x1).abs() + if foot { (now.y0 - want.y0).abs() + (now.y1 - want.y1).abs() } else { 0.0 };
                assert!(off < 1e-6, "{align:?} {a} {d}: {want:?} {now:?}");
            }
        }
        // Too low for its text.
        let s = Shape::new(Geometry::Text { text: words.into(), font: "Arial".into(), size: 10.0, spans: vec![], align: Align::Left, wrap: Some(100.0), para: crate::text::Para { frame_height: 24.0, ..Default::default() } }, kurbo::Affine::IDENTITY);
        assert!(text_frame(&s).unwrap().1);
    }

    #[test]
    fn text_converts_and_fits_its_frame() {
        let art = Geometry::Text { text: "Hello world".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: crate::text::Align::Left, wrap: None, para: Default::default() };
        let Some(Geometry::Text { wrap: Some(w), .. }) = convert_text(&art) else { panic!() };
        assert!(w > 20.0);
        let para = convert_text(&art).unwrap();
        assert!(matches!(convert_text(&para), Some(Geometry::Text { wrap: None, .. })));
        assert!(fit_text_to_frame(&art).is_none());
        let framed = Geometry::Text { text: "one two three four five six".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: crate::text::Align::Left, wrap: Some(80.0), para: crate::text::Para { frame_height: 200.0, ..Default::default() } };
        let Some(Geometry::Text { size, .. }) = fit_text_to_frame(&framed) else { panic!() };
        assert!(size > 12.0, "grows to fill the tall frame: {size}");
    }
}

#[cfg(test)]
mod numbering_tests {
    #[test]
    fn page_numbers_in_every_style() {
        use super::page_number as p;
        assert_eq!((p(4, 0), p(4, 1), p(14, 2), p(3, 3), p(28, 4)), ("4".into(), "iv".into(), "XIV".into(), "c".into(), "BB".into()));
    }
}

/// Text > Align to Baseline Grid: `s` (text) with its first baseline on the
/// nearest line of a grid every `g` points and its lines a whole number of
/// grid steps apart. Returns the new geometry and transform.
pub fn align_to_baseline_grid(s: &Shape, g: f64) -> Option<(Geometry, kurbo::Affine)> {
    let Geometry::Text { text, font, size, spans, align, wrap, para } = &s.geometry else { return None };
    if g <= 0.0 {
        return None;
    }
    let steps = (para.line_height(*size) / g).round().max(1.0);
    let para = crate::text::Para { line_spacing: steps * g / size, ..para.clone() };
    let y = (s.transform * kurbo::Point::ORIGIN).y;
    let t = kurbo::Affine::translate((0.0, (y / g).round() * g - y)) * s.transform;
    Some((Geometry::Text { text: text.clone(), font: font.clone(), size: *size, spans: spans.clone(), align: *align, wrap: *wrap, para }, t))
}

#[cfg(test)]
mod baseline_tests {
    use super::*;

    #[test]
    fn text_lands_on_the_baseline_grid() {
        let g = Geometry::Text { text: "a
b".into(), font: "Arial".into(), size: 10.0, spans: vec![], align: crate::text::Align::Left, wrap: None, para: Default::default() };
        let s = Shape::new(g, kurbo::Affine::translate((5.0, 33.0)));
        let (geo, t) = align_to_baseline_grid(&s, 14.0).unwrap();
        assert!(((t * kurbo::Point::ORIGIN).y - 28.0).abs() < 1e-9);
        let Geometry::Text { para, size, .. } = geo else { panic!() };
        assert!((para.line_height(size) - 14.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod erase_open_tests {
    use super::*;
    #[test]
    fn eraser_splits_an_open_line() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        let area = kurbo::Rect::new(40.0, -10.0, 60.0, 10.0).to_path(0.1);
        let out = erase_open(&p, &area).unwrap();
        let segs: Vec<_> = out.segments().collect();
        assert_eq!(segs.len(), 2);
        assert!((segs[0].as_line().unwrap().p1.x - 40.0).abs() < 1e-3);
        assert!((segs[1].as_line().unwrap().p0.x - 60.0).abs() < 1e-3);
        assert!(erase_open(&p, &kurbo::Rect::new(0.0, 50.0, 10.0, 60.0).to_path(0.1)).is_none());
    }
}

#[cfg(test)]
mod even_odd_tests {
    use super::*;

    #[test]
    fn erasing_an_even_odd_ring_keeps_its_hole() {
        // Two squares wound the same way: a ring under even-odd, a solid square under non-zero.
        let mut p = kurbo::Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        kurbo::Rect::new(30.0, 30.0, 70.0, 70.0).to_path(0.1).iter().for_each(|e| p.push(e));
        let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
        (s.fill, s.even_odd) = (crate::Fill::Solid(crate::Color::BLACK), true);
        // Erase a strip off the right edge, nowhere near the hole.
        let strip = kurbo::Rect::new(90.0, -10.0, 110.0, 110.0).to_path(0.1);
        let out = erase(&s, &strip).unwrap();
        assert!(!out.even_odd);
        assert!(!out.hit(kurbo::Point::new(50.0, 50.0), 0.1), "the hole stays empty");
        assert!(out.hit(kurbo::Point::new(10.0, 50.0), 0.1));
    }
}
