//! Visio drawing import (.vsdx, the zipped XML format of Visio 2013 and
//! later): every page's shapes with their geometry (lines, arcs, elliptical
//! arcs, ellipses, Béziers, polylines), groups, masters, style sheets, line and
//! fill colours and text. The old binary .vsd format is not read.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Color, Document, Fill, Geometry, Layer, Page, Shape, Stroke, text};
use kurbo::{Affine, Arc, BezPath, Point, Shape as _, Vec2};
use roxmltree::Node;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;

#[derive(Default, Debug)]
pub struct Report {
    pub pages: usize,
    pub objects: usize,
    /// Geometry rows drawn approximately (NURBS, splines) and the like.
    pub approximations: BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("Visio: {} pages, {} objects", self.pages, self.objects);
        for (k, n) in &self.approximations {
            s.push_str(&format!("; {n} {k} approximated"));
        }
        s
    }
}

#[derive(Clone, Debug, Default)]
struct Row {
    kind: String,
    cells: HashMap<String, f64>,
    /// Formulas (PolylineTo keeps its points in one).
    formulas: HashMap<String, String>,
    del: bool,
}

#[derive(Clone, Debug, Default)]
struct Geo {
    cells: HashMap<String, f64>,
    rows: BTreeMap<u32, Row>,
    del: bool,
}

#[derive(Clone, Debug, Default)]
struct VShape {
    id: u32,
    master: Option<u32>,
    master_shape: Option<u32>,
    cells: HashMap<String, String>,
    geos: BTreeMap<u32, Geo>,
    /// Character size (inches) and colour, first row.
    chars: HashMap<String, String>,
    text: Option<String>,
    line_style: Option<u32>,
    fill_style: Option<u32>,
    children: Vec<VShape>,
}

fn num(s: &str) -> Option<f64> {
    s.trim().parse().ok()
}

fn cells_of(n: Node) -> HashMap<String, String> {
    n.children().filter(|c| c.has_tag_name("Cell")).filter_map(|c| Some((c.attribute("N")?.to_string(), c.attribute("V").unwrap_or("").to_string()))).collect()
}

fn parse_shape(n: Node) -> VShape {
    let mut s = VShape {
        id: n.attribute("ID").and_then(|v| v.parse().ok()).unwrap_or(0),
        master: n.attribute("Master").and_then(|v| v.parse().ok()),
        master_shape: n.attribute("MasterShape").and_then(|v| v.parse().ok()),
        cells: cells_of(n),
        line_style: n.attribute("LineStyle").and_then(|v| v.parse().ok()),
        fill_style: n.attribute("FillStyle").and_then(|v| v.parse().ok()),
        ..Default::default()
    };
    for c in n.children() {
        if c.has_tag_name("Section") && c.attribute("N") == Some("Geometry") {
            let ix = c.attribute("IX").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut g = Geo { del: c.attribute("Del") == Some("1"), ..Default::default() };
            g.cells = cells_of(c).into_iter().filter_map(|(k, v)| Some((k, num(&v)?))).collect();
            for (i, r) in c.children().filter(|r| r.has_tag_name("Row")).enumerate() {
                let rix = r.attribute("IX").and_then(|v| v.parse().ok()).unwrap_or(i as u32 + 1);
                let mut row = Row { kind: r.attribute("T").unwrap_or("").to_string(), del: r.attribute("Del") == Some("1"), ..Default::default() };
                for cell in r.children().filter(|x| x.has_tag_name("Cell")) {
                    let name = cell.attribute("N").unwrap_or("").to_string();
                    if let Some(v) = cell.attribute("V").and_then(num) {
                        row.cells.insert(name.clone(), v);
                    }
                    if let Some(f) = cell.attribute("F") {
                        row.formulas.insert(name, f.to_string());
                    }
                }
                g.rows.insert(rix, row);
            }
            s.geos.insert(ix, g);
        } else if c.has_tag_name("Section") && c.attribute("N") == Some("Character") {
            if let Some(r) = c.children().find(|r| r.has_tag_name("Row")) {
                s.chars = cells_of(r);
            }
        } else if c.has_tag_name("Text") {
            let t: String = c.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect();
            s.text = Some(t.trim_end_matches(['\n', '\r']).to_string());
        } else if c.has_tag_name("Shapes") {
            s.children = c.children().filter(|x| x.has_tag_name("Shape") && x.attribute("Del") != Some("1")).map(parse_shape).collect();
        }
    }
    s
}

fn find_shape(list: &[VShape], id: u32) -> Option<&VShape> {
    list.iter().find_map(|s| if s.id == id { Some(s) } else { find_shape(&s.children, id) })
}

struct Ctx<'a> {
    masters: &'a HashMap<u32, Vec<VShape>>,
    styles: &'a HashMap<u32, (HashMap<String, String>, Option<u32>, Option<u32>)>,
    page_h: f64,
    report: Report,
}

/// Colour from a Visio cell value: "#RRGGBB", or an index into the standard colours.
fn colour(v: &str) -> Option<Color> {
    let v = v.trim();
    if let Some(hex) = v.strip_prefix('#') {
        let n = u32::from_str_radix(hex.get(..6)?, 16).ok()?;
        let c = |s: u32| ((n >> s) & 0xFF) as f64 / 255.0;
        return Some(Color::Rgb { r: c(16), g: c(8), b: c(0) });
    }
    const STD: [u32; 24] = [0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0xE6E6E6, 0xCDCDCD, 0xB3B3B3, 0x9A9A9A, 0x808080, 0x666666, 0x4D4D4D, 0x333333, 0x1A1A1A];
    let i: usize = v.parse().ok()?;
    let n = *STD.get(i)?;
    let c = |s: u32| ((n >> s) & 0xFF) as f64 / 255.0;
    Some(Color::Rgb { r: c(16), g: c(8), b: c(0) })
}

impl Ctx<'_> {
    /// The master shape behind `s` (its own, or the one its group's master holds).
    fn master_of(&self, s: &VShape, master: Option<u32>) -> Option<&VShape> {
        let list = self.masters.get(&s.master.or(master)?)?;
        match s.master_shape {
            Some(id) => find_shape(list, id),
            None => list.first(),
        }
    }

    /// A cell's value: the shape's own, its master's, or the style sheets'.
    fn cell(&self, s: &VShape, m: Option<&VShape>, name: &str, line: bool) -> Option<String> {
        if let Some(v) = s.cells.get(name).or_else(|| m.and_then(|m| m.cells.get(name))).filter(|v| !v.is_empty()) {
            return Some(v.clone());
        }
        let mut style = if line { s.line_style.or(m.and_then(|m| m.line_style)) } else { s.fill_style.or(m.and_then(|m| m.fill_style)) };
        for _ in 0..16 {
            let (cells, ls, fs) = self.styles.get(&style?)?;
            if let Some(v) = cells.get(name).filter(|v| !v.is_empty()) {
                return Some(v.clone());
            }
            style = if line { *ls } else { *fs };
        }
        None
    }

    fn f(&self, s: &VShape, m: Option<&VShape>, name: &str, default: f64) -> f64 {
        self.cell(s, m, name, true).and_then(|v| num(&v)).unwrap_or(default)
    }

    /// Geometry sections, the shape's rows over its master's.
    fn geometry(&self, s: &VShape, m: Option<&VShape>) -> Vec<Geo> {
        let mut out: BTreeMap<u32, Geo> = m.map(|m| m.geos.clone()).unwrap_or_default();
        for (ix, g) in &s.geos {
            let e = out.entry(*ix).or_default();
            e.del |= g.del;
            e.cells.extend(g.cells.clone());
            for (r, row) in &g.rows {
                let base = e.rows.entry(*r).or_default();
                if !row.kind.is_empty() {
                    base.kind = row.kind.clone();
                }
                base.del |= row.del;
                base.cells.extend(row.cells.clone());
                base.formulas.extend(row.formulas.clone());
            }
        }
        out.into_values().filter(|g| !g.del).collect()
    }

    fn path(&mut self, g: &Geo, w: f64, h: f64) -> BezPath {
        let mut p = BezPath::new();
        let mut cur = Point::ZERO;
        let mut start = Point::ZERO;
        for row in g.rows.values().filter(|r| !r.del) {
            let c = |n: &str| row.cells.get(n).copied().unwrap_or(0.0);
            let rel = row.kind.starts_with("Rel");
            let pt = |x: f64, y: f64| if rel { Point::new(x * w, y * h) } else { Point::new(x, y) };
            let to = pt(c("X"), c("Y"));
            // A path that does not say where it starts.
            if p.elements().is_empty() && row.kind.contains("To") && !row.kind.ends_with("MoveTo") {
                p.move_to(cur);
            }
            match row.kind.as_str() {
                "MoveTo" | "RelMoveTo" => {
                    p.move_to(to);
                    start = to;
                }
                "LineTo" | "RelLineTo" => p.line_to(to),
                "ArcTo" => {
                    // A: how far the arc's middle stands off its chord.
                    // Limitation: which side a positive A bows to is not checked against Visio itself.
                    let mid = cur.midpoint(to);
                    let d = to - cur;
                    let n = Vec2::new(-d.y, d.x).normalize();
                    arc_through(&mut p, cur, mid + n * -c("A"), to);
                }
                "EllipticalArcTo" | "RelEllipticalArcTo" => {
                    let ctrl = pt(c("A"), c("B"));
                    let (angle, ratio) = (c("C"), c("D").max(1e-9));
                    // Make the ellipse a circle, go round it, and map back.
                    let back = Affine::rotate(angle) * Affine::scale_non_uniform(ratio, 1.0);
                    let fwd = back.inverse();
                    let mut circle = BezPath::new();
                    circle.move_to(fwd * cur);
                    arc_through(&mut circle, fwd * cur, fwd * ctrl, fwd * to);
                    (back * circle).iter().skip(1).for_each(|e| p.push(e));
                }
                "Ellipse" => {
                    let (o, a, b) = (Point::new(c("X"), c("Y")), Point::new(c("A"), c("B")), Point::new(c("C"), c("D")));
                    let m = Affine::new([a.x - o.x, a.y - o.y, b.x - o.x, b.y - o.y, o.x, o.y]);
                    (m * kurbo::Circle::new(Point::ZERO, 1.0).to_path(0.001)).iter().for_each(|e| p.push(e));
                    continue;
                }
                "RelCubBezTo" => p.curve_to(pt(c("A"), c("B")), pt(c("C"), c("D")), to),
                "RelQuadBezTo" => p.quad_to(pt(c("A"), c("B")), to),
                "PolylineTo" => {
                    // A = POLYLINE(xType, yType, x1, y1, ...): type 0 means relative to the size.
                    let nums: Vec<f64> = row.formulas.get("A").map(|f| f.split(['(', ')', ',']).filter_map(num).collect()).unwrap_or_default();
                    if nums.len() >= 2 {
                        let (rx, ry) = (nums[0] == 0.0, nums[1] == 0.0);
                        for q in nums[2..].chunks_exact(2) {
                            p.line_to(Point::new(if rx { q[0] * w } else { q[0] }, if ry { q[1] * h } else { q[1] }));
                        }
                    }
                    p.line_to(to);
                }
                "NURBSTo" | "SplineStart" | "SplineKnot" => {
                    *self.report.approximations.entry("NURBS and spline segments (as lines)".into()).or_default() += 1;
                    p.line_to(to);
                }
                _ => continue,
            }
            cur = to;
        }
        if p.elements().len() > 2 && (cur - start).hypot() < 1e-6 {
            p.close_path();
        }
        p
    }

    /// The drawing shapes for `s` and its children, `outer` mapping its parent's coordinates to the page.
    fn emit(&mut self, s: &VShape, outer: Affine, group_master: Option<u32>, out: &mut Vec<Shape>) {
        let master_id = s.master.or(group_master);
        let m = self.master_of(s, group_master).cloned();
        let m = m.as_ref();
        let (w, h) = (self.f(s, m, "Width", 0.0), self.f(s, m, "Height", 0.0));
        let local = Affine::translate((self.f(s, m, "PinX", 0.0), self.f(s, m, "PinY", 0.0)))
            * Affine::rotate(self.f(s, m, "Angle", 0.0))
            * Affine::scale_non_uniform(if self.f(s, m, "FlipX", 0.0) != 0.0 { -1.0 } else { 1.0 }, if self.f(s, m, "FlipY", 0.0) != 0.0 { -1.0 } else { 1.0 })
            * Affine::translate((-self.f(s, m, "LocPinX", w / 2.0), -self.f(s, m, "LocPinY", h / 2.0)));
        let to_parent = outer * local;
        let to_page = Affine::new([72.0, 0.0, 0.0, -72.0, 0.0, self.page_h * 72.0]) * to_parent;
        let line_on = self.cell(s, m, "LinePattern", true).and_then(|v| num(&v)).unwrap_or(1.0) != 0.0;
        let fill_on = self.cell(s, m, "FillPattern", false).and_then(|v| num(&v)).unwrap_or(1.0) != 0.0;
        let line_col = self.cell(s, m, "LineColor", true).and_then(|v| colour(&v)).unwrap_or(Color::BLACK);
        let fill_col = self.cell(s, m, "FillForegnd", false).and_then(|v| colour(&v)).unwrap_or(Color::Rgb { r: 1.0, g: 1.0, b: 1.0 });
        let weight = self.f(s, m, "LineWeight", 0.01) * 72.0;
        for g in self.geometry(s, m) {
            if g.cells.get("NoShow").copied().unwrap_or(0.0) != 0.0 {
                continue;
            }
            let path = self.path(&g, w, h);
            if path.elements().len() < 2 {
                continue;
            }
            let mut shape = Shape::new(Geometry::Path(to_page * path), Affine::IDENTITY);
            shape.fill = if fill_on && g.cells.get("NoFill").copied().unwrap_or(0.0) == 0.0 { Fill::Solid(fill_col) } else { Fill::None };
            shape.stroke = (line_on && g.cells.get("NoLine").copied().unwrap_or(0.0) == 0.0).then(|| Stroke::solid(line_col, weight));
            if shape.fill != Fill::None || shape.stroke.is_some() {
                out.push(shape);
                self.report.objects += 1;
            }
        }
        for c in &s.children {
            self.emit(c, to_parent, master_id, out);
        }
        let text = s.text.clone().or_else(|| m.and_then(|m| m.text.clone())).filter(|t| !t.trim().is_empty());
        if let Some(t) = text {
            let chars = if s.chars.is_empty() { m.map(|m| m.chars.clone()).unwrap_or_default() } else { s.chars.clone() };
            let size = chars.get("Size").and_then(|v| num(v)).map_or(12.0, |v| v * 72.0);
            let col = chars.get("Color").and_then(|v| colour(v)).unwrap_or(Color::BLACK);
            // Centred in the shape (Visio's default text block), first line's baseline a little below the middle.
            let lines = t.lines().count().max(1) as f64;
            let centre = to_page * Point::new(w / 2.0, h / 2.0);
            let at = centre + Vec2::new(0.0, size * (0.35 - 0.6 * (lines - 1.0)));
            let geometry = Geometry::Text { text: t.replace('\u{2028}', "\n"), font: "Arial".into(), size, spans: vec![], align: text::Align::Center, wrap: None, para: Default::default() };
            let mut ts = Shape::new(geometry, Affine::translate(at.to_vec2()));
            (ts.fill, ts.stroke) = (Fill::Solid(col), None);
            out.push(ts);
            self.report.objects += 1;
        }
    }
}

/// Appends the circular arc from `a` through `m` to `b` (a line when they are in a row).
fn arc_through(p: &mut BezPath, a: Point, m: Point, b: Point) {
    let d = 2.0 * (a.x * (m.y - b.y) + m.x * (b.y - a.y) + b.x * (a.y - m.y));
    if d.abs() < 1e-12 {
        p.line_to(b);
        return;
    }
    let sq = |q: Point| q.x * q.x + q.y * q.y;
    let c = Point::new((sq(a) * (m.y - b.y) + sq(m) * (b.y - a.y) + sq(b) * (a.y - m.y)) / d, (sq(a) * (b.x - m.x) + sq(m) * (a.x - b.x) + sq(b) * (m.x - a.x)) / d);
    let r = (a - c).hypot();
    let ang = |q: Point| (q - c).atan2();
    let (a0, am, a1) = (ang(a), ang(m), ang(b));
    let norm = |x: f64| x.rem_euclid(std::f64::consts::TAU);
    // Go the way round that passes the middle point.
    let ccw = norm(am - a0) < norm(a1 - a0);
    let sweep = if ccw { norm(a1 - a0) } else { -norm(a0 - a1) };
    Arc::new(c, (r, r), a0, sweep, 0.0).append_iter(0.001).for_each(|e| p.push(e));
}

fn read_zip(bytes: &[u8]) -> Result<HashMap<String, String>, String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| "not a .vsdx file (Visio 2013 and later); save older .vsd drawings as .vsdx first".to_string())?;
    let mut out = HashMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().map_err(|e| e.to_string())?.to_string();
        if name.ends_with(".xml") || name.ends_with(".rels") {
            let mut s = String::new();
            f.read_to_string(&mut s).map_err(|e| e.to_string())?;
            out.insert(name, s);
        }
    }
    Ok(out)
}

/// rId -> target file name, from a .rels file.
fn rels(files: &HashMap<String, String>, path: &str) -> HashMap<String, String> {
    let Some(x) = files.get(path) else { return HashMap::new() };
    let Ok(doc) = roxmltree::Document::parse(x) else { return HashMap::new() };
    doc.descendants().filter(|n| n.has_tag_name("Relationship")).filter_map(|n| Some((n.attribute("Id")?.to_string(), n.attribute("Target")?.rsplit('/').next()?.to_string()))).collect()
}

fn rel_id<'a>(n: Node<'a, 'a>) -> Option<&'a str> {
    n.children().find(|c| c.has_tag_name("Rel")).and_then(|r| r.attributes().find(|a| a.name() == "id").map(|a| a.value()))
}

/// Reads a .vsdx into a document: one page per Visio page.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<(Document, Report), String> {
    let files = read_zip(bytes)?;
    let parse = |name: &str| files.get(name).ok_or(format!("{name} missing")).and_then(|x| roxmltree::Document::parse(x).map_err(|e| e.to_string()));
    // Masters.
    let mut masters: HashMap<u32, Vec<VShape>> = HashMap::new();
    if let Ok(list) = parse("visio/masters/masters.xml") {
        let r = rels(&files, "visio/masters/_rels/masters.xml.rels");
        for m in list.descendants().filter(|n| n.has_tag_name("Master")) {
            let (Some(id), Some(file)) = (m.attribute("ID").and_then(|v| v.parse().ok()), rel_id(m).and_then(|i| r.get(i))) else { continue };
            if let Ok(x) = parse(&format!("visio/masters/{file}")) {
                let shapes = x.descendants().find(|n| n.has_tag_name("Shapes")).map(|s| s.children().filter(|c| c.has_tag_name("Shape")).map(parse_shape).collect()).unwrap_or_default();
                masters.insert(id, shapes);
            }
        }
    }
    // Style sheets: cells, and the line / fill styles they are based on.
    let mut styles = HashMap::new();
    if let Ok(d) = parse("visio/document.xml") {
        for s in d.descendants().filter(|n| n.has_tag_name("StyleSheet")) {
            let Some(id) = s.attribute("ID").and_then(|v| v.parse().ok()) else { continue };
            let based = |a: &str| s.attribute(a).and_then(|v| v.parse::<u32>().ok()).filter(|b| *b != id);
            styles.insert(id, (cells_of(s), based("LineStyle"), based("FillStyle")));
        }
    }
    let pages = parse("visio/pages/pages.xml")?;
    let page_rels = rels(&files, "visio/pages/_rels/pages.xml.rels");
    let mut doc = Document::default();
    doc.pages.clear();
    let mut ctx = Ctx { masters: &masters, styles: &styles, page_h: 11.0, report: Report::default() };
    for pg in pages.descendants().filter(|n| n.has_tag_name("Page")) {
        let sheet = pg.children().find(|c| c.has_tag_name("PageSheet")).map(cells_of).unwrap_or_default();
        let (pw, ph) = (sheet.get("PageWidth").and_then(|v| num(v)).unwrap_or(8.5), sheet.get("PageHeight").and_then(|v| num(v)).unwrap_or(11.0));
        ctx.page_h = ph;
        let mut shapes = vec![];
        if let Some(file) = rel_id(pg).and_then(|i| page_rels.get(i)) {
            let x = parse(&format!("visio/pages/{file}"))?;
            if let Some(list) = x.descendants().find(|n| n.has_tag_name("Shapes")) {
                for s in list.children().filter(|c| c.has_tag_name("Shape") && c.attribute("Del") != Some("1")) {
                    ctx.emit(&parse_shape(s), Affine::IDENTITY, None, &mut shapes);
                }
            }
        }
        let mut layer = Layer::new(pg.attribute("Name").unwrap_or("Layer 1"));
        for mut s in shapes {
            s.id = doc.next_id;
            doc.next_id += 1;
            layer.shapes.push(s);
        }
        doc.pages.push(Page { width: pw * 72.0, height: ph * 72.0, layers: vec![layer], guides: vec![], name: pg.attribute("Name").unwrap_or("").to_string() });
        ctx.report.pages += 1;
    }
    if doc.pages.is_empty() {
        return Err("the drawing has no pages".into());
    }
    Ok((doc, ctx.report))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;

    const NS: &str = r#"xmlns="http://schemas.microsoft.com/office/visio/2012/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

    fn rect_geo(fill: bool) -> String {
        format!(
            r#"<Section N="Geometry" IX="0"><Cell N="NoFill" V="{}"/><Row T="RelMoveTo" IX="1"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="RelLineTo" IX="2"><Cell N="X" V="1"/><Cell N="Y" V="0"/></Row><Row T="RelLineTo" IX="3"><Cell N="X" V="1"/><Cell N="Y" V="1"/></Row><Row T="RelLineTo" IX="4"><Cell N="X" V="0"/><Cell N="Y" V="1"/></Row><Row T="RelLineTo" IX="5"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row></Section>"#,
            if fill { 0 } else { 1 }
        )
    }

    /// A small .vsdx: a red-filled 2 × 1 in rectangle at (1, 1) in with text, a
    /// circle, a shape from a master (rectangle geometry, blue fill), and a group.
    pub fn vsdx() -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let mut put = |name: &str, body: String| {
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        };
        put("visio/document.xml", format!(r##"<VisioDocument {NS}><StyleSheets><StyleSheet ID="0"><Cell N="LineWeight" V="0.02"/><Cell N="LineColor" V="#000000"/></StyleSheet></StyleSheets></VisioDocument>"##));
        put("visio/pages/pages.xml", format!(r#"<Pages {NS}><Page ID="0" Name="Plan"><PageSheet><Cell N="PageWidth" V="8"/><Cell N="PageHeight" V="6"/></PageSheet><Rel r:id="rId1"/></Page></Pages>"#));
        put("visio/pages/_rels/pages.xml.rels", r#"<Relationships><Relationship Id="rId1" Target="page1.xml"/></Relationships>"#.into());
        put("visio/masters/masters.xml", format!(r#"<Masters {NS}><Master ID="2" Name="Box"><Rel r:id="rId1"/></Master></Masters>"#));
        put("visio/masters/_rels/masters.xml.rels", r#"<Relationships><Relationship Id="rId1" Target="master1.xml"/></Relationships>"#.into());
        put("visio/masters/master1.xml", format!(r##"<MasterContents {NS}><Shapes><Shape ID="5" LineStyle="0"><Cell N="Width" V="1"/><Cell N="Height" V="1"/><Cell N="FillForegnd" V="#0000FF"/>{}</Shape></Shapes></MasterContents>"##, rect_geo(true)));
        let shapes = format!(
            r##"<Shape ID="1" LineStyle="0"><Cell N="PinX" V="2"/><Cell N="PinY" V="1.5"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Cell N="FillForegnd" V="#FF0000"/>{rect}<Section N="Character"><Row IX="0"><Cell N="Size" V="0.25"/></Row></Section><Text>Kamacite</Text></Shape>
            <Shape ID="2"><Cell N="PinX" V="5"/><Cell N="PinY" V="4"/><Cell N="Width" V="1"/><Cell N="Height" V="1"/><Cell N="FillPattern" V="0"/><Section N="Geometry" IX="0"><Row T="Ellipse" IX="1"><Cell N="X" V="0.5"/><Cell N="Y" V="0.5"/><Cell N="A" V="1"/><Cell N="B" V="0.5"/><Cell N="C" V="0.5"/><Cell N="D" V="1"/></Row></Section></Shape>
            <Shape ID="3" Master="2"><Cell N="PinX" V="6"/><Cell N="PinY" V="1"/><Cell N="Width" V="1"/><Cell N="Height" V="0.5"/></Shape>
            <Shape ID="4" Type="Group"><Cell N="PinX" V="3"/><Cell N="PinY" V="4"/><Cell N="Width" V="2"/><Cell N="Height" V="2"/><Cell N="Angle" V="1.5707963267949"/><Shapes><Shape ID="6"><Cell N="PinX" V="0.5"/><Cell N="PinY" V="1"/><Cell N="Width" V="1"/><Cell N="Height" V="2"/>{line}</Shape></Shapes></Shape>"##,
            rect = rect_geo(true),
            line = rect_geo(false)
        );
        put("visio/pages/page1.xml", format!(r#"<PageContents {NS}><Shapes>{shapes}</Shapes></PageContents>"#));
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_shapes_masters_groups_and_text() {
        let (doc, report) = import(&vsdx()).unwrap();
        assert_eq!((report.pages, doc.pages[0].width, doc.pages[0].height), (1, 576.0, 432.0));
        assert_eq!(doc.pages[0].name, "Plan");
        let s = &doc.pages[0].layers[0].shapes;
        // The rectangle: 1..3 in across, 1..2 in up = 72..216 pt, and 432 - 144 .. 432 - 72 down.
        let r = s[0].bbox();
        assert!((r.x0 - 72.0).abs() < 1e-6 && (r.x1 - 216.0).abs() < 1e-6 && (r.y0 - 288.0).abs() < 1e-6 && (r.y1 - 360.0).abs() < 1e-6, "{r:?}");
        assert_eq!(s[0].fill, Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }));
        assert!((s[0].stroke.as_ref().unwrap().width - 1.44).abs() < 1e-9, "line weight from the style sheet");
        assert!(matches!(&s[1].geometry, Geometry::Text { text, size, .. } if text == "Kamacite" && (*size - 18.0).abs() < 1e-9));
        // The circle: 1 in across, centred at (5, 4) in; not filled.
        let c = s[2].bbox();
        assert!((c.width() - 72.0).abs() < 0.1 && (c.center().x - 360.0).abs() < 0.1 && (c.center().y - 144.0).abs() < 0.1, "{c:?}");
        assert_eq!(s[2].fill, Fill::None);
        // From the master: its rectangle and blue fill, at this shape's size.
        let m = s[3].bbox();
        assert!((m.width() - 72.0).abs() < 1e-6 && (m.height() - 36.0).abs() < 1e-6, "{m:?}");
        assert_eq!(s[3].fill, Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }));
        // In the turned group, the 1 × 2 in child lies on its side.
        let g = s[4].bbox();
        assert!((g.width() - 144.0).abs() < 1e-6 && (g.height() - 72.0).abs() < 1e-6, "{g:?}");
        assert!(import(b"PK\x03\x04 not really").is_err());
    }

    #[test]
    fn arcs_pass_through_their_middle() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        arc_through(&mut p, Point::new(0.0, 0.0), Point::new(1.0, 1.0), Point::new(2.0, 0.0));
        let b = p.bounding_box();
        assert!((b.y1 - 1.0).abs() < 1e-3 && b.y0.abs() < 1e-9, "{b:?}");
        let mut q = BezPath::new();
        q.move_to((0.0, 0.0));
        arc_through(&mut q, Point::new(0.0, 0.0), Point::new(1.0, -1.0), Point::new(2.0, 0.0));
        assert!((q.bounding_box().y0 + 1.0).abs() < 1e-3);
    }
}
