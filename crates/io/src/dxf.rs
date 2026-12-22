//! DXF (AutoCAD drawing exchange) import and export, through the `dxf`
//! crate (MIT): versions R12 to 2018.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! DXF is millimetres with Y up; Curvexa is points with Y down. Export writes
//! every drawn piece's outline as polylines (curves flattened to 0.01 mm) on
//! layers named after Curvexa's, which is what CAD, laser and CNC programs
//! expect; fills and bitmaps are not carried. Import reads lines, polylines
//! (with arcs), circles, arcs, ellipses, splines, text and block inserts.

use curvexa_core::text::Align;
use curvexa_core::{Color, Document, Fill, Geometry, Layer, Page, Shape, Stroke};
use dxf::entities::{self as de, EntityType};
use dxf::enums::{AcadVersion, Units};
use kurbo::{Affine, BezPath, PathEl, Point, Shape as _};
use std::collections::BTreeMap;

const MM: f64 = 72.0 / 25.4;

/// AutoCAD 2000: what laser, CNC and older CAD programs read most widely.
pub const DEFAULT_VERSION: AcadVersion = AcadVersion::R2000;

/// The versions offered for export: (label, version).
pub const VERSIONS: [(&str, AcadVersion); 6] = [
    ("R12", AcadVersion::R12),
    ("2000", AcadVersion::R2000),
    ("2004", AcadVersion::R2004),
    ("2007", AcadVersion::R2007),
    ("2013", AcadVersion::R2013),
    ("2018", AcadVersion::R2018),
];

/// AutoCAD colour index -> RGB (0..1).
fn aci(i: u8) -> [f64; 3] {
    const BASE: [[f64; 3]; 10] = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 0.0, 0.0], [0.5, 0.5, 0.5], [0.75, 0.75, 0.75]];
    match i {
        0..=9 => BASE[i as usize],
        250..=255 => [0.2 + (i - 250) as f64 * 0.16; 3],
        _ => {
            // 10..249: 24 hues of 10 shades (light/full saturation alternating, darker down the group).
            let k = (i - 10) as f64;
            let hue = (k / 10.0).floor() * 15.0;
            let shade = (i - 10) % 10;
            let v = [1.0, 1.0, 0.65, 0.65, 0.5, 0.5, 0.3, 0.3, 0.15, 0.15][shade as usize];
            let s = if shade % 2 == 0 { 1.0 } else { 0.5 };
            let f = |n: f64| {
                let k = (n + hue / 60.0) % 6.0;
                v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
            };
            [f(5.0), f(3.0), f(1.0)]
        }
    }
}

fn nearest_aci(rgb: [f64; 3]) -> u8 {
    (1..=255u8).filter(|&i| i != 7 || rgb.iter().all(|v| *v < 0.5)).min_by(|&a, &b| {
        let d = |i: u8| aci(i).iter().zip(rgb).map(|(x, y)| (x - y).powi(2)).sum::<f64>();
        d(a).total_cmp(&d(b))
    }).unwrap_or(7)
}

// ---------------------------------------------------------------- export

/// One page as DXF text.
pub fn to_dxf(doc: &Document, page: usize, version: AcadVersion) -> Result<Vec<u8>, String> {
    let composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let pg = &composed;
    let mut d = dxf::Drawing::new();
    d.header.version = version;
    d.header.default_drawing_units = Units::Millimeters;
    // Page points, Y down -> millimetres, Y up.
    let to_mm = Affine::new([1.0 / MM, 0.0, 0.0, -1.0 / MM, 0.0, pg.height / MM]);
    for l in &pg.layers {
        let mut layer = dxf::tables::Layer::default();
        layer.name = layer_name(&l.name);
        d.add_layer(layer);
    }
    for (li, piece) in crate::export_pieces(pg) {
        if matches!(piece.geometry, Geometry::Image { .. }) || piece.shadow.is_some() {
            continue;
        }
        let colour = piece.stroke.as_ref().map(|s| s.color).or(match &piece.fill {
            Fill::Solid(c) => Some(*c),
            _ => None,
        });
        let path = to_mm * piece.to_path();
        for (pts, closed) in polylines(&path, 0.01) {
            let mut common = de::EntityCommon::default();
            common.layer = layer_name(&pg.layers[li].name);
            if let Some(c) = colour {
                let rgb = c.to_rgb();
                common.color = dxf::Color::from_index(nearest_aci(rgb));
                if version >= AcadVersion::R2004 {
                    let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
                    common.color_24_bit = (r << 16) | (g << 8) | b;
                }
            }
            let specific = if version >= AcadVersion::R2000 {
                let mut lw = de::LwPolyline::default();
                lw.vertices = pts.iter().map(|p| dxf::LwPolylineVertex { x: p.x, y: p.y, ..Default::default() }).collect();
                lw.set_is_closed(closed);
                EntityType::LwPolyline(lw)
            } else {
                let mut pl = de::Polyline::default();
                pl.set_is_closed(closed);
                for p in &pts {
                    pl.add_vertex(&mut d, de::Vertex::new(dxf::Point::new(p.x, p.y, 0.0)));
                }
                EntityType::Polyline(pl)
            };
            d.add_entity(de::Entity { common, specific });
        }
    }
    let mut out = vec![];
    d.save(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// DXF layer names can't hold <>/\":;?*|=`
fn layer_name(n: &str) -> String {
    let s: String = n.chars().map(|c| if "<>/\\\":;?*|=`".contains(c) { '_' } else { c }).collect();
    if s.trim().is_empty() { "0".into() } else { s }
}

/// Each subpath as points, curves flattened within `tol`, and whether it closes.
pub(crate) fn polylines(p: &BezPath, tol: f64) -> Vec<(Vec<Point>, bool)> {
    let mut out: Vec<(Vec<Point>, bool)> = vec![];
    kurbo::flatten(p.iter(), tol, |el| match el {
        PathEl::MoveTo(q) => out.push((vec![q], false)),
        PathEl::LineTo(q) => {
            if let Some(last) = out.last_mut() {
                // Repeated points (zero-length steps) are dropped.
                if last.0.last().is_none_or(|l| (*l - q).hypot() > 1e-9) {
                    last.0.push(q);
                }
            }
        }
        PathEl::ClosePath => {
            if let Some(last) = out.last_mut() {
                last.1 = true;
                if last.0.len() > 1 && last.0.first() == last.0.last() {
                    last.0.pop();
                }
            }
        }
        _ => {}
    });
    out.retain(|(pts, _)| pts.len() > 1);
    out
}

// ---------------------------------------------------------------- import

/// What the import left out.
#[derive(Debug, Default)]
pub struct Report {
    pub objects: usize,
    pub skipped: BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("DXF: {} objects", self.objects);
        for (k, n) in &self.skipped {
            s.push_str(&format!("; {n} {k} left out"));
        }
        s
    }
}

/// A DXF drawing as a document: one page fitted round the drawing with a 10 mm margin.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<(Document, Report), String> {
    let d = dxf::Drawing::load(&mut std::io::Cursor::new(bytes)).map_err(|e| format!("not a readable DXF: {e}"))?;
    let unit = match d.header.default_drawing_units {
        Units::Inches => 25.4,
        Units::Feet => 304.8,
        Units::Centimeters => 10.0,
        Units::Meters => 1000.0,
        Units::Microinches => 25.4e-6,
        Units::Mils => 0.0254,
        _ => 1.0,
    };
    let layer_colour: BTreeMap<String, u8> = d.layers().map(|l| (l.name.clone(), l.color.index().unwrap_or(7))).collect();
    let blocks: BTreeMap<String, &dxf::Block> = d.blocks().map(|b| (b.name.clone(), b)).collect();
    let mut report = Report::default();
    // (layer, path in drawing units with Y up, colour, text)
    let mut items: Vec<Item> = vec![];
    for e in d.entities().filter(|e| !e.common.is_in_paper_space) {
        collect(e, Affine::IDENTITY, &blocks, &layer_colour, 0, &mut items, &mut report);
    }
    if items.is_empty() {
        return Err("the DXF has no drawing in model space".into());
    }
    // Fit the page round everything (in millimetres), Y flipped.
    let bounds = items.iter().map(|it| it.bounds(unit)).reduce(|a, b| a.union(b)).unwrap();
    let margin = 10.0;
    let (w, h) = ((bounds.width() + 2.0 * margin) * MM, (bounds.height() + 2.0 * margin) * MM);
    let to_page = Affine::new([MM, 0.0, 0.0, -MM, (margin - bounds.x0) * MM, (bounds.y1 + margin) * MM]) * Affine::scale(unit);
    let mut layers: Vec<Layer> = vec![];
    let mut next = 1;
    for it in items {
        let li = match layers.iter().position(|l| l.name == it.layer) {
            Some(i) => i,
            None => {
                layers.push(Layer::new(it.layer.clone()));
                layers.len() - 1
            }
        };
        let [r, g, b] = it.colour;
        let c = Color::Rgb { r, g, b };
        let mut s = match &it.text {
            Some((words, height, at, angle)) => {
                // Text: baseline at `at`, rotated counter-clockwise; height in drawing units.
                let p = to_page * *at;
                let g = Geometry::Text { text: words.clone(), font: "Arial".into(), size: height * unit * MM / 0.72, spans: vec![], align: Align::Left, wrap: None, para: Default::default() };
                let mut s = Shape::new(g, Affine::translate(p.to_vec2()) * Affine::rotate(-angle.to_radians()));
                (s.fill, s.stroke) = (Fill::Solid(c), None);
                s
            }
            None => {
                let mut s = Shape::new(Geometry::Path(to_page * it.path.clone()), Affine::IDENTITY);
                (s.fill, s.stroke) = (Fill::None, Some(Stroke::solid(c, 0.5)));
                s
            }
        };
        s.id = next;
        next += 1;
        layers[li].shapes.push(s);
        report.objects += 1;
    }
    let doc = Document { pages: vec![Page { width: w, height: h, layers, guides: vec![], name: String::new() }], next_id: next, ..Document::default() };
    Ok((doc, report))
}

struct Item {
    layer: String,
    path: BezPath,
    colour: [f64; 3],
    /// Text, height, baseline point and angle (degrees), in drawing units.
    text: Option<(String, f64, Point, f64)>,
}

impl Item {
    fn bounds(&self, unit: f64) -> kurbo::Rect {
        match &self.text {
            Some((t, h, at, _)) => kurbo::Rect::new(at.x, at.y, at.x + h * 0.6 * t.chars().count() as f64, at.y + h).scale_from_origin(unit),
            None => self.path.bounding_box().scale_from_origin(unit),
        }
    }
}

fn pt(p: &dxf::Point) -> Point {
    Point::new(p.x, p.y)
}

/// A polyline with DXF bulges (tan of a quarter of each arc's sweep) as a path.
fn bulged(pts: &[(Point, f64)], closed: bool) -> BezPath {
    let mut p = BezPath::new();
    let Some(first) = pts.first() else { return p };
    p.move_to(first.0);
    let n = pts.len();
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let (a, bulge) = pts[i];
        let b = pts[(i + 1) % n].0;
        if bulge.abs() < 1e-9 {
            p.line_to(b);
        } else {
            let sweep = 4.0 * bulge.atan();
            let chord = (b - a).hypot();
            let r = chord / (2.0 * (sweep / 2.0).sin()).abs();
            let arc = kurbo::SvgArc { from: a, to: b, radii: kurbo::Vec2::new(r, r), x_rotation: 0.0, large_arc: sweep.abs() > std::f64::consts::PI, sweep: sweep > 0.0 };
            match kurbo::Arc::from_svg_arc(&arc) {
                Some(arc) => arc.to_cubic_beziers(0.01, |p1, p2, p3| p.curve_to(p1, p2, p3)),
                None => p.line_to(b),
            }
        }
    }
    if closed {
        p.close_path();
    }
    p
}

/// A B-spline (any degree, optional weights) sampled into a polyline.
// Limitation: sampled at 16 points a span; convert to exact Béziers by knot insertion if users need editable splines.
fn spline(s: &de::Spline) -> BezPath {
    let ctrl: Vec<Point> = s.control_points.iter().map(pt).collect();
    let mut p = BezPath::new();
    if ctrl.len() < 2 {
        let fit: Vec<Point> = s.fit_points.iter().map(pt).collect();
        for (i, q) in fit.iter().enumerate() {
            if i == 0 { p.move_to(*q) } else { p.line_to(*q) }
        }
        return p;
    }
    let k = (s.degree_of_curve.max(1) as usize).min(ctrl.len() - 1);
    let knots: Vec<f64> = if s.knot_values.len() == ctrl.len() + k + 1 {
        s.knot_values.clone()
    } else {
        // Clamped uniform.
        let m = ctrl.len() + k + 1;
        (0..m).map(|i| (i.saturating_sub(k)).min(ctrl.len() - k) as f64).collect()
    };
    let w: Vec<f64> = if s.weight_values.len() == ctrl.len() { s.weight_values.clone() } else { vec![1.0; ctrl.len()] };
    let eval = |t: f64| -> Point {
        // de Boor in homogeneous coordinates.
        let mut span = k;
        while span < ctrl.len() - 1 && t >= knots[span + 1] {
            span += 1;
        }
        let mut d: Vec<(f64, f64, f64)> = (0..=k).map(|j| {
            let c = ctrl[j + span - k];
            let wj = w[j + span - k];
            (c.x * wj, c.y * wj, wj)
        }).collect();
        for r in 1..=k {
            for j in (r..=k).rev() {
                let i = j + span - k;
                let den = knots[i + k + 1 - r] - knots[i];
                let a = if den.abs() < 1e-12 { 0.0 } else { (t - knots[i]) / den };
                d[j] = (d[j - 1].0 * (1.0 - a) + d[j].0 * a, d[j - 1].1 * (1.0 - a) + d[j].1 * a, d[j - 1].2 * (1.0 - a) + d[j].2 * a);
            }
        }
        let (x, y, ww) = d[k];
        Point::new(x / ww, y / ww)
    };
    let (t0, t1) = (knots[k], knots[ctrl.len()]);
    let steps = 16 * (ctrl.len() - k).max(1);
    for i in 0..=steps {
        let t = t0 + (t1 - t0) * i as f64 / steps as f64;
        let q = eval(t.min(t1 - 1e-12).max(t0));
        if i == 0 { p.move_to(q) } else { p.line_to(q) }
    }
    if s.flags & 1 != 0 {
        p.close_path();
    }
    p
}

/// MTEXT formatting codes removed, paragraph breaks kept.
fn plain_mtext(s: &str) -> String {
    let s = s.replace("\\P", "\n").replace("\\~", " ");
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => {}
            '\\' => {
                // \X...; codes run to a semicolon; single-letter switches (\L \l \O \o) are one char.
                match chars.next() {
                    Some('L' | 'l' | 'O' | 'o' | 'K' | 'k') => {}
                    Some('\\') => out.push('\\'),
                    Some(_) => {
                        for c in chars.by_ref() {
                            if c == ';' {
                                break;
                            }
                        }
                    }
                    None => {}
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn collect(e: &de::Entity, at: Affine, blocks: &BTreeMap<String, &dxf::Block>, layer_colour: &BTreeMap<String, u8>, depth: u32, items: &mut Vec<Item>, report: &mut Report) {
    let index = e.common.color.index().filter(|i| (1..=255).contains(i)).unwrap_or_else(|| layer_colour.get(&e.common.layer).copied().unwrap_or(7));
    let colour = if e.common.color_24_bit > 0 {
        let v = e.common.color_24_bit;
        [((v >> 16) & 255) as f64 / 255.0, ((v >> 8) & 255) as f64 / 255.0, (v & 255) as f64 / 255.0]
    } else {
        aci(index)
    };
    let mut push = |path: BezPath| items.push(Item { layer: e.common.layer.clone(), path: at * path, colour, text: None });
    let mut skip = |what: &str| *report.skipped.entry(what.to_string()).or_default() += 1;
    match &e.specific {
        EntityType::Line(l) => {
            let mut p = BezPath::new();
            p.move_to(pt(&l.p1));
            p.line_to(pt(&l.p2));
            push(p);
        }
        EntityType::LwPolyline(l) => push(bulged(&l.vertices.iter().map(|v| (Point::new(v.x, v.y), v.bulge)).collect::<Vec<_>>(), l.flags & 1 != 0)),
        EntityType::Polyline(l) => push(bulged(&l.vertices().map(|v| (pt(&v.location), v.bulge)).collect::<Vec<_>>(), l.flags & 1 != 0)),
        EntityType::Circle(c) => push(kurbo::Circle::new(pt(&c.center), c.radius).to_path(0.01)),
        EntityType::Arc(a) => {
            let start = a.start_angle.to_radians();
            let mut sweep = a.end_angle.to_radians() - start;
            if sweep <= 0.0 {
                sweep += std::f64::consts::TAU;
            }
            let arc = kurbo::Arc::new(pt(&a.center), (a.radius, a.radius), start, sweep, 0.0);
            push(arc.path_elements(0.01).collect());
        }
        EntityType::Ellipse(el) => {
            let major = kurbo::Vec2::new(el.major_axis.x, el.major_axis.y);
            let (rx, ry) = (major.hypot(), major.hypot() * el.minor_axis_ratio);
            let mut sweep = el.end_parameter - el.start_parameter;
            if sweep <= 0.0 {
                sweep += std::f64::consts::TAU;
            }
            let arc = kurbo::Arc::new(pt(&el.center), (rx, ry), el.start_parameter, sweep, major.atan2());
            let mut p: BezPath = arc.path_elements(0.01).collect();
            if (sweep - std::f64::consts::TAU).abs() < 1e-9 {
                p.close_path();
            }
            push(p);
        }
        EntityType::Spline(s) => push(spline(s)),
        EntityType::Solid(s) => {
            let mut p = BezPath::new();
            p.move_to(pt(&s.first_corner));
            p.line_to(pt(&s.second_corner));
            p.line_to(pt(&s.fourth_corner));
            p.line_to(pt(&s.third_corner));
            p.close_path();
            push(p);
        }
        EntityType::Text(t) => {
            let base = at * pt(&t.location);
            let turn = at.as_coeffs()[1].atan2(at.as_coeffs()[0]).to_degrees();
            let scale = at.determinant().abs().sqrt();
            items.push(Item { layer: e.common.layer.clone(), path: BezPath::new(), colour, text: Some((t.value.clone(), t.text_height * scale, base, t.rotation + turn)) });
        }
        EntityType::MText(t) => {
            let base = at * pt(&t.insertion_point);
            let turn = at.as_coeffs()[1].atan2(at.as_coeffs()[0]).to_degrees();
            let scale = at.determinant().abs().sqrt();
            let words = plain_mtext(&format!("{}{}", t.extended_text.join(""), t.text));
            // MTEXT's insertion point is the top of the first line (for the usual top-left attachment).
            let first = base - kurbo::Vec2::new(0.0, t.initial_text_height * scale);
            items.push(Item { layer: e.common.layer.clone(), path: BezPath::new(), colour, text: Some((words, t.initial_text_height * scale, first, t.rotation_angle.to_degrees() + turn)) });
        }
        EntityType::Insert(ins) => {
            let Some(b) = blocks.get(&ins.name) else { return skip("inserts of missing blocks") };
            if depth > 8 {
                return skip("blocks nested too deep");
            }
            let (sx, sy) = (if ins.x_scale_factor == 0.0 { 1.0 } else { ins.x_scale_factor }, if ins.y_scale_factor == 0.0 { 1.0 } else { ins.y_scale_factor });
            let (cols, rows) = (ins.column_count.max(1), ins.row_count.max(1));
            for r in 0..rows {
                for c in 0..cols {
                    let place = Affine::translate((ins.location.x, ins.location.y))
                        * Affine::rotate(ins.rotation.to_radians())
                        * Affine::translate((c as f64 * ins.column_spacing, r as f64 * ins.row_spacing))
                        * Affine::scale_non_uniform(sx, sy)
                        * Affine::translate((-b.base_point.x, -b.base_point.y));
                    for child in &b.entities {
                        collect(child, at * place, blocks, layer_colour, depth + 1, items, report);
                    }
                }
            }
        }
        EntityType::ModelPoint(_) | EntityType::ProxyEntity(_) | EntityType::Attribute(_) | EntityType::AttributeDefinition(_) => {}
        other => skip(&format!("{other:?}").split(['(', ' ', '{']).next().unwrap_or("other").to_lowercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_every_version() {
        let doc = curvexa_core::sample();
        for (name, v) in VERSIONS {
            let bytes = to_dxf(&doc, 0, v).unwrap();
            let (back, report) = import(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(report.objects >= 4, "{name}: {}", report.summary());
            // The rectangle's outline: same size, in millimetres.
            let page = &back.pages[0];
            let sizes: Vec<(f64, f64)> = page.layers.iter().flat_map(|l| &l.shapes).map(|s| {
                let b = s.bbox();
                (b.width(), b.height())
            }).collect();
            let rect = doc.pages[0].layers[0].shapes[0].bbox();
            assert!(sizes.iter().any(|(w, h)| (w - rect.width()).abs() < 1.0 && (h - rect.height()).abs() < 1.0), "{name}: {sizes:?} vs {rect:?}");
        }
    }

    #[test]
    fn reads_arcs_circles_and_blocks() {
        let mut d = dxf::Drawing::new();
        d.header.version = AcadVersion::R2000;
        d.header.default_drawing_units = Units::Millimeters;
        d.add_entity(de::Entity::new(EntityType::Circle(de::Circle::new(dxf::Point::new(50.0, 50.0, 0.0), 20.0))));
        // A 10 x 10 square with one rounded side (bulge 1 = half circle).
        let mut lw = de::LwPolyline::default();
        lw.vertices = vec![(0.0, 0.0, 0.0), (10.0, 0.0, 1.0), (10.0, 10.0, 0.0), (0.0, 10.0, 0.0)].into_iter().map(|(x, y, bulge)| dxf::LwPolylineVertex { x, y, bulge, ..Default::default() }).collect();
        lw.set_is_closed(true);
        let mut block = dxf::Block::default();
        block.name = "TILE".into();
        block.entities.push(de::Entity::new(EntityType::LwPolyline(lw)));
        d.add_block(block);
        let mut ins = de::Insert::default();
        ins.name = "TILE".into();
        ins.location = dxf::Point::new(100.0, 0.0, 0.0);
        ins.x_scale_factor = 2.0;
        ins.y_scale_factor = 2.0;
        d.add_entity(de::Entity::new(EntityType::Insert(ins)));
        let mut out = vec![];
        d.save(&mut out).unwrap();
        let (doc, report) = import(&out).unwrap();
        assert_eq!(report.objects, 2, "{}", report.summary());
        let shapes: Vec<&Shape> = doc.pages[0].layers.iter().flat_map(|l| &l.shapes).collect();
        let circle = shapes[0].bbox();
        assert!((circle.width() - 40.0 * MM).abs() < 0.1);
        // The tile doubled: 20 mm square plus a bulge of radius 10 mm to the right.
        let tile = shapes[1].bbox();
        assert!((tile.width() - 30.0 * MM).abs() < 0.2 && (tile.height() - 20.0 * MM).abs() < 0.2, "{tile:?}");
        // Positions: the circle's centre is 50 mm right of the tile's left edge (x 100) minus 50.
        assert!((tile.x0 - circle.center().x - 50.0 * MM).abs() < 0.2);
    }
}
