//! SVG import: paths, rectangles, circles, ellipses, lines, polylines,
//! polygons, groups and their transforms, text and embedded images; fill,
//! stroke, widths, opacity and linear gradients, from attributes or style.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use base64::Engine as _;
use curvexa_core::{Color, Document, Fill, Geometry, Shape, Stroke, text};
use kurbo::{Affine, BezPath, Point, Shape as _};
use roxmltree::Node;
use std::collections::HashMap;

#[derive(Default, Debug)]
pub struct Report {
    pub objects: usize,
    pub skipped: std::collections::BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("SVG: {} objects", self.objects);
        for (k, n) in &self.skipped {
            s.push_str(&format!("; {n} {k} left out"));
        }
        s
    }
}

/// A length in points (px are 1/96 in; plain numbers are px).
fn length(s: &str) -> Option<f64> {
    let s = s.trim();
    let (num, unit) = s.find(|c: char| c.is_ascii_alphabetic() || c == '%').map_or((s, ""), |i| (&s[..i], &s[i..]));
    let v: f64 = num.trim().parse().ok()?;
    Some(v * match unit {
        "pt" => 1.0,
        "mm" => 72.0 / 25.4,
        "cm" => 72.0 / 2.54,
        "in" => 72.0,
        "pc" => 12.0,
        _ => 0.75,
    })
}

fn named(name: &str) -> Option<[u8; 3]> {
    Some(match name {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "lime" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" | "aqua" => [0, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255],
        "gray" | "grey" => [128, 128, 128],
        "silver" => [192, 192, 192],
        "maroon" => [128, 0, 0],
        "navy" => [0, 0, 128],
        "olive" => [128, 128, 0],
        "purple" => [128, 0, 128],
        "teal" => [0, 128, 128],
        "orange" => [255, 165, 0],
        "brown" => [165, 42, 42],
        "pink" => [255, 192, 203],
        _ => return None,
    })
}

fn colour(s: &str) -> Option<Color> {
    let s = s.trim().to_lowercase();
    let rgb = |c: [u8; 3]| Color::Rgb { r: c[0] as f64 / 255.0, g: c[1] as f64 / 255.0, b: c[2] as f64 / 255.0 };
    if let Some(h) = s.strip_prefix('#') {
        let v = |a: &str| u8::from_str_radix(a, 16).ok();
        return match h.len() {
            3 => Some(rgb([v(&h[0..1].repeat(2))?, v(&h[1..2].repeat(2))?, v(&h[2..3].repeat(2))?])),
            6 | 8 => Some(rgb([v(&h[0..2])?, v(&h[2..4])?, v(&h[4..6])?])),
            _ => None,
        };
    }
    if let Some(inner) = s.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        let p: Vec<f64> = inner.split(',').filter_map(|x| {
            let x = x.trim();
            x.strip_suffix('%').map_or_else(|| x.parse().ok(), |pc| pc.parse::<f64>().ok().map(|v| v * 2.55))
        }).collect();
        return (p.len() == 3).then(|| rgb([p[0].clamp(0.0, 255.0) as u8, p[1].clamp(0.0, 255.0) as u8, p[2].clamp(0.0, 255.0) as u8]));
    }
    named(&s).map(rgb)
}

/// An SVG transform list.
fn transform(s: &str) -> Affine {
    let mut m = Affine::IDENTITY;
    for part in s.split(')') {
        let Some((name, args)) = part.split_once('(') else { continue };
        let a: Vec<f64> = args.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|x| x.parse().ok()).collect();
        let g = |i: usize, d: f64| a.get(i).copied().unwrap_or(d);
        let t = match name.trim() {
            "matrix" if a.len() == 6 => Affine::new([a[0], a[1], a[2], a[3], a[4], a[5]]),
            "translate" => Affine::translate((g(0, 0.0), g(1, 0.0))),
            "scale" => Affine::scale_non_uniform(g(0, 1.0), g(1, g(0, 1.0))),
            "rotate" => Affine::rotate_about(g(0, 0.0).to_radians(), Point::new(g(1, 0.0), g(2, 0.0))),
            "skewX" => Affine::new([1.0, 0.0, g(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0]),
            "skewY" => Affine::new([1.0, g(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => Affine::IDENTITY,
        };
        m = m * t;
    }
    m
}

/// Style properties: from `style="a: b; ..."` over the attributes, inheriting from the parent.
#[derive(Clone)]
struct Style(HashMap<String, String>);

impl Style {
    fn child(&self, n: Node) -> Style {
        let mut m = self.0.clone();
        // Not inherited.
        m.remove("opacity");
        for a in n.attributes() {
            if matches!(a.name(), "fill" | "stroke" | "stroke-width" | "opacity" | "fill-opacity" | "stroke-opacity" | "fill-rule" | "font-size" | "font-family" | "display" | "visibility" | "stroke-linecap" | "stroke-linejoin") {
                m.insert(a.name().into(), a.value().into());
            }
        }
        if let Some(st) = n.attribute("style") {
            for decl in st.split(';') {
                if let Some((k, v)) = decl.split_once(':') {
                    m.insert(k.trim().into(), v.trim().into());
                }
            }
        }
        Style(m)
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str)
    }
}

struct Ctx<'a> {
    gradients: HashMap<String, (Vec<Color>, (f64, f64, f64, f64))>,
    report: Report,
    _doc: std::marker::PhantomData<&'a ()>,
}

impl Ctx<'_> {
    fn paint(&self, v: Option<&str>) -> Option<Fill> {
        let v = v?.trim();
        if v == "none" {
            return Some(Fill::None);
        }
        if let Some(id) = v.strip_prefix("url(#").and_then(|x| x.split(')').next()) {
            let (stops, (x1, y1, x2, y2)) = self.gradients.get(id)?;
            return Some(match stops.as_slice() {
                [] => Fill::None,
                [c] => Fill::Solid(*c),
                // CorelDRAW angles: counter-clockwise from pointing right, y up.
                [a, .., b] => Fill::Linear { start: *a, end: *b, angle: (-(y2 - y1)).atan2(x2 - x1).to_degrees() },
            });
        }
        colour(v).map(Fill::Solid)
    }

    fn style(&self, s: &mut Shape, st: &Style, scale: f64) {
        s.fill = self.paint(st.get("fill")).unwrap_or(Fill::Solid(Color::BLACK));
        s.even_odd = st.get("fill-rule") == Some("evenodd");
        s.stroke = match self.paint(st.get("stroke")) {
            Some(Fill::Solid(c)) => {
                let w = st.get("stroke-width").and_then(length).map_or(1.0, |v| v / 0.75) * scale;
                let mut k = Stroke::solid(c, w);
                k.cap = match st.get("stroke-linecap") {
                    Some("round") => curvexa_core::Cap::Round,
                    Some("square") => curvexa_core::Cap::Square,
                    _ => curvexa_core::Cap::Butt,
                };
                k.join = match st.get("stroke-linejoin") {
                    Some("round") => curvexa_core::Join::Round,
                    Some("bevel") => curvexa_core::Join::Bevel,
                    _ => curvexa_core::Join::Miter,
                };
                Some(k)
            }
            Some(Fill::Linear { start, .. }) => Some(Stroke::solid(start, st.get("stroke-width").and_then(length).map_or(1.0, |v| v / 0.75) * scale)),
            _ => None,
        };
        let num = |k: &str| st.get(k).and_then(|v| v.trim().parse::<f64>().ok());
        s.opacity = num("opacity").unwrap_or(1.0) * num("fill-opacity").unwrap_or(1.0);
    }

    fn walk(&mut self, n: Node, parent: &Style, m: Affine, out: &mut Vec<Shape>) {
        let st = parent.child(n);
        if st.get("display") == Some("none") || st.get("visibility") == Some("hidden") {
            return;
        }
        let m = n.attribute("transform").map_or(m, |t| m * transform(t));
        let f = |k: &str| n.attribute(k).and_then(length).map(|v| v / 0.75).unwrap_or(0.0);
        let scale = m.determinant().abs().sqrt();
        let path: Option<BezPath> = match n.tag_name().name() {
            "g" | "svg" | "a" | "switch" => {
                for c in n.children().filter(|c| c.is_element()) {
                    self.walk(c, &st, m, out);
                }
                return;
            }
            "path" => n.attribute("d").and_then(|d| BezPath::from_svg(d).ok()),
            "rect" => {
                let (rx, ry) = (f("rx"), f("ry"));
                let r = kurbo::Rect::new(f("x"), f("y"), f("x") + f("width"), f("y") + f("height"));
                Some(if rx > 0.0 || ry > 0.0 { kurbo::RoundedRect::from_rect(r, rx.max(ry)).to_path(0.01) } else { r.to_path(0.01) })
            }
            "circle" => Some(kurbo::Circle::new((f("cx"), f("cy")), f("r")).to_path(0.01)),
            "ellipse" => Some(kurbo::Ellipse::new((f("cx"), f("cy")), (f("rx"), f("ry")), 0.0).to_path(0.01)),
            "line" => {
                let mut p = BezPath::new();
                p.move_to((f("x1"), f("y1")));
                p.line_to((f("x2"), f("y2")));
                Some(p)
            }
            "polyline" | "polygon" => {
                let v: Vec<f64> = n.attribute("points").unwrap_or("").split(|c: char| c == ',' || c.is_whitespace()).filter_map(|x| x.parse().ok()).collect();
                let mut p = BezPath::new();
                for (i, q) in v.chunks_exact(2).enumerate() {
                    if i == 0 { p.move_to((q[0], q[1])) } else { p.line_to((q[0], q[1])) }
                }
                if n.tag_name().name() == "polygon" {
                    p.close_path();
                }
                Some(p)
            }
            "text" => {
                let t: String = n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect::<Vec<_>>().join("");
                let first_child = n.children().find(|c| c.has_tag_name("tspan"));
                let pos = |k: &str| n.attribute(k).or_else(|| first_child.and_then(|c| c.attribute(k))).and_then(|v| v.split_whitespace().next()).and_then(length).map(|v| v / 0.75).unwrap_or(0.0);
                let size = st.get("font-size").and_then(length).map_or(16.0, |v| v / 0.75) * scale;
                let fam = st.get("font-family").map(|f| f.split(',').next().unwrap_or("Arial").trim().trim_matches(['\'', '"']).to_string()).unwrap_or_else(|| "Arial".into());
                if !t.trim().is_empty() {
                    let at = m * Point::new(pos("x"), pos("y"));
                    let geometry = Geometry::Text { text: t.trim().to_string(), font: fam, size, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() };
                    let mut s = Shape::new(geometry, Affine::translate(at.to_vec2()));
                    s.fill = self.paint(st.get("fill")).unwrap_or(Fill::Solid(Color::BLACK));
                    s.stroke = None;
                    out.push(s);
                    self.report.objects += 1;
                }
                return;
            }
            "image" => {
                let href = n.attributes().find(|a| a.name() == "href").map(|a| a.value()).unwrap_or("");
                if let Some(data) = href.split_once("base64,").map(|x| x.1) {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.trim()) {
                        if let Some(png) = to_png(&bytes) {
                            let (w, h) = (f("width"), f("height"));
                            let mut s = Shape::new(Geometry::Image { w, h, png: png.into() }, m * Affine::translate((f("x"), f("y"))));
                            s.stroke = None;
                            out.push(s);
                            self.report.objects += 1;
                            return;
                        }
                    }
                }
                *self.report.skipped.entry("linked images".into()).or_default() += 1;
                return;
            }
            "defs" | "title" | "desc" | "metadata" | "style" | "linearGradient" | "radialGradient" | "clipPath" | "mask" | "symbol" | "marker" | "pattern" => return,
            other => {
                *self.report.skipped.entry(format!("<{other}> elements")).or_default() += 1;
                return;
            }
        };
        let Some(p) = path.filter(|p| p.elements().len() > 1) else { return };
        let mut s = Shape::new(Geometry::Path(m * p), Affine::IDENTITY);
        self.style(&mut s, &st, scale);
        out.push(s);
        self.report.objects += 1;
    }
}

/// PNG bytes as they are; a JPEG made a PNG.
fn to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Some(bytes.to_vec());
    }
    let pm = tiny_skia::Pixmap::decode_png(bytes).ok()?;
    pm.encode_png().ok()
}

/// Reads an SVG into a one-page document of the drawing's size (px are 1/96 inch).
pub fn import(src: &str) -> Result<(Document, Report), String> {
    crate::guarded(|| read(src))
}

fn read(src: &str) -> Result<(Document, Report), String> {
    let x = roxmltree::Document::parse(src).map_err(|e| format!("not readable SVG: {e}"))?;
    let root = x.root_element();
    if root.tag_name().name() != "svg" {
        return Err("not an SVG file".into());
    }
    let vb: Vec<f64> = root.attribute("viewBox").map(|v| v.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
    let (w, h) = (root.attribute("width").and_then(length), root.attribute("height").and_then(length));
    // User units to points: the viewBox fitted to width × height, else 1 unit = 1 px.
    let (page_w, page_h, m) = match (vb.as_slice(), w, h) {
        ([x0, y0, vw, vh], Some(w), Some(h)) => (w, h, Affine::scale_non_uniform(w / vw, h / vh) * Affine::translate((-x0, -y0))),
        ([x0, y0, vw, vh], _, _) => (vw * 0.75, vh * 0.75, Affine::scale(0.75) * Affine::translate((-x0, -y0))),
        (_, w, h) => (w.unwrap_or(595.0), h.unwrap_or(842.0), Affine::scale(0.75)),
    };
    let mut ctx = Ctx { gradients: HashMap::new(), report: Report::default(), _doc: std::marker::PhantomData };
    for g in x.descendants().filter(|n| n.has_tag_name("linearGradient") || n.has_tag_name("radialGradient")) {
        let Some(id) = g.attribute("id") else { continue };
        // Stops may come from another gradient (xlink:href).
        let src = g.attributes().find(|a| a.name() == "href").and_then(|a| x.descendants().find(|n| n.attribute("id") == a.value().strip_prefix('#')));
        let stops: Vec<Color> = [Some(g), src].into_iter().flatten().flat_map(|n| n.children().filter(|c| c.has_tag_name("stop"))).filter_map(|s| {
            let st = Style(HashMap::new()).child(s);
            colour(s.attribute("stop-color").or(st.0.get("stop-color").map(String::as_str)).unwrap_or("black"))
        }).collect();
        let num = |k: &str, d: f64| g.attribute(k).and_then(|v| v.trim_end_matches('%').parse::<f64>().ok()).unwrap_or(d);
        ctx.gradients.insert(id.into(), (stops, (num("x1", 0.0), num("y1", 0.0), num("x2", 1.0), num("y2", 0.0))));
    }
    let mut shapes = vec![];
    ctx.walk(root, &Style(HashMap::new()), m, &mut shapes);
    let mut doc = Document::new(page_w.max(1.0), page_h.max(1.0));
    for (i, mut s) in shapes.into_iter().enumerate() {
        s.id = i as u64 + 1;
        doc.pages[0].layers[0].shapes.push(s);
    }
    doc.next_id = doc.pages[0].layers[0].shapes.len() as u64 + 1;
    Ok((doc, ctx.report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_common_svg() {
        let src = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="100mm" viewBox="0 0 200 100">
            <defs><linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="blue"/></linearGradient></defs>
            <rect x="10" y="10" width="50" height="20" fill="#0f0" stroke="black" stroke-width="2"/>
            <g transform="translate(100,0)" style="fill: rgb(0, 0, 255)">
              <circle cx="20" cy="50" r="10"/>
              <path d="M0 80 L40 80 L20 95 Z" fill="url(#g)" opacity="0.5"/>
            </g>
            <polyline points="0,0 10,10 20,0" fill="none" stroke="red"/>
            <text x="10" y="90" font-size="8" font-family="'Times New Roman', serif">Achondrite</text>
            <rect width="5" height="5" style="display:none"/>
          </svg>"##;
        let (doc, report) = import(src).unwrap();
        assert_eq!(report.objects, 5, "{}", report.summary());
        let mm = 72.0 / 25.4;
        assert!((doc.pages[0].width - 200.0 * mm).abs() < 1e-6);
        let s = &doc.pages[0].layers[0].shapes;
        let r = s[0].bbox();
        assert!((r.x0 - 10.0 * mm).abs() < 1e-6 && (r.width() - 50.0 * mm).abs() < 1e-6, "{r:?}");
        assert_eq!(s[0].fill, Fill::Solid(Color::Rgb { r: 0.0, g: 1.0, b: 0.0 }));
        assert!((s[0].stroke.as_ref().unwrap().width - 2.0 * mm).abs() < 1e-6);
        assert_eq!(s[1].fill, Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }), "inherited from the group's style");
        assert!((s[1].bbox().center().x - 120.0 * mm).abs() < 1e-6, "group transform");
        assert!(matches!(s[2].fill, Fill::Linear { .. }) && (s[2].opacity - 0.5).abs() < 1e-9);
        assert_eq!(s[3].fill, Fill::None);
        let Geometry::Text { text, font, .. } = &s[4].geometry else { panic!() };
        assert_eq!((text.as_str(), font.as_str()), ("Achondrite", "Times New Roman"));
        assert!(import("<html/>").is_err());
    }

    #[test]
    fn units_and_transforms() {
        assert_eq!(length("96"), Some(72.0));
        assert_eq!(length("1in"), Some(72.0));
        let m = transform("translate(10, 5) scale(2)");
        assert_eq!(m * Point::new(1.0, 1.0), Point::new(12.0, 7.0));
        assert_eq!(colour("#abc"), Some(Color::Rgb { r: 0xaa as f64 / 255.0, g: 0xbb as f64 / 255.0, b: 0xcc as f64 / 255.0 }));
    }
}
