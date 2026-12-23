//! Web output: rollover buttons (HTML with an SVG per state, swapped on hover
//! and press) and Flash (.swf) export of a page as vector shapes.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Document, Fill, Shape};
use kurbo::{Affine, BezPath, PathEl, Point};

/// One object on a page of its own size, as SVG.
fn object_svg(s: &Shape, size: kurbo::Rect) -> Result<String, String> {
    let mut d = Document::new(size.width().max(1.0), size.height().max(1.0));
    let mut c = s.clone();
    c.transform = Affine::translate(-size.origin().to_vec2()) * c.transform;
    d.pages[0].layers[0].shapes.push(c);
    let svg = crate::to_svg(&d, 0)?;
    // Inline in HTML: drop the XML declaration.
    Ok(svg.trim_start_matches(|c| c != '<').split_once("?>").map_or(svg.clone(), |(_, rest)| rest.trim_start().to_string()))
}

/// A rollover button: `normal`, and the optional `over` (pointer on it) and
/// `down` (pressed) looks, as a web page that needs no script. All states are
/// placed in the box they share, so they line up as they do on the page.
pub fn rollover_html(normal: &Shape, over: Option<&Shape>, down: Option<&Shape>, link: &str) -> Result<String, String> {
    let all: Vec<&Shape> = [Some(normal), over, down].into_iter().flatten().collect();
    let size = all.iter().map(|s| s.bbox()).reduce(|a, b| a.union(b)).ok_or("nothing to export")?;
    let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let mut states = String::new();
    for (cls, s) in [("normal", Some(normal)), ("over", over), ("down", down)] {
        if let Some(s) = s {
            states.push_str(&format!("<span class=\"{cls}\">{}</span>\n", object_svg(s, size)?));
        }
    }
    Ok(format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>Button</title>\n<style>\n.btn {{ display: inline-block; position: relative; line-height: 0; }}\n.btn span {{ display: none; }}\n.btn .normal {{ display: block; }}\n.btn.has-over:hover .normal {{ display: none; }}\n.btn.has-over:hover .over {{ display: block; }}\n.btn.has-down:active .normal, .btn.has-down:active .over {{ display: none; }}\n.btn.has-down:active .down {{ display: block; }}\n</style></head><body>\n<a class=\"btn{}{}\" href=\"{}\">\n{states}</a>\n</body></html>\n",
        if over.is_some() { " has-over" } else { "" },
        if down.is_some() { " has-down" } else { "" },
        esc(link)
    ))
}

/// Bits written most significant first, as SWF packs them.
struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn new() -> Bits {
        Bits { out: vec![], acc: 0, n: 0 }
    }
    fn put(&mut self, v: u32, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((v >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                (self.acc, self.n) = (0, 0);
            }
        }
    }
    fn signed(&mut self, v: i32, bits: u32) {
        self.put(v as u32 & ((1u64 << bits) - 1) as u32, bits);
    }
    fn flush(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push((self.acc << (8 - self.n)) as u8);
        }
        self.out
    }
}

/// Bits needed for a signed value.
fn sbits(vals: &[i32]) -> u32 {
    vals.iter().map(|&v| 33 - if v < 0 { (!v).leading_zeros() } else { v.leading_zeros() }).max().unwrap_or(1).max(2)
}

fn rect(b: &mut Bits, x0: i32, x1: i32, y0: i32, y1: i32) {
    let n = sbits(&[x0, x1, y0, y1]);
    b.put(n, 5);
    for v in [x0, x1, y0, y1] {
        b.signed(v, n);
    }
}

fn tag(out: &mut Vec<u8>, code: u16, body: &[u8]) {
    if body.len() < 0x3F {
        out.extend((code << 6 | body.len() as u16).to_le_bytes());
    } else {
        out.extend((code << 6 | 0x3F).to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
    }
    out.extend(body);
}

fn rgba(c: curvexa_core::Color, opacity: f64) -> [u8; 4] {
    let [r, g, b] = c.to_rgb();
    let q = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(r), q(g), q(b), q(opacity)]
}

/// The edges of `p` (page points) as SWF shape records, `t` = twips.
fn edges(p: &BezPath, b: &mut Bits, fill: bool, line: bool) {
    let t = |q: Point| ((q.x * 20.0).round() as i32, (q.y * 20.0).round() as i32);
    let mut cur = (0, 0);
    let mut start = (0, 0);
    let mut first = true;
    let line_to = |b: &mut Bits, cur: &mut (i32, i32), to: (i32, i32)| {
        let (dx, dy) = (to.0 - cur.0, to.1 - cur.1);
        if dx == 0 && dy == 0 {
            return;
        }
        let n = sbits(&[dx, dy]);
        b.put(1, 1);
        b.put(1, 1);
        b.put(n - 2, 4);
        b.put(1, 1);
        b.signed(dx, n);
        b.signed(dy, n);
        *cur = to;
    };
    let mut els: Vec<PathEl> = vec![];
    // Cubics become quadratics, which is all SWF draws.
    let mut last = Point::ZERO;
    for el in p.iter() {
        match el {
            PathEl::CurveTo(a, c, e) => {
                for (_, _, q) in kurbo::CubicBez::new(last, a, c, e).to_quads(0.05) {
                    els.push(PathEl::QuadTo(q.p1, q.p2));
                }
            }
            other => els.push(other),
        }
        if let Some(e) = el.end_point() {
            last = e;
        }
    }
    for el in els {
        match el {
            PathEl::MoveTo(q) => {
                let to = t(q);
                // Style change: move to, and on the first one choose the styles.
                b.put(0, 1);
                b.put(0, 1);
                b.put((first && line) as u32, 1);
                b.put(0, 1);
                b.put((first && fill) as u32, 1);
                b.put(1, 1);
                let n = sbits(&[to.0, to.1]);
                b.put(n, 5);
                b.signed(to.0, n);
                b.signed(to.1, n);
                if first && fill {
                    b.put(1, 1);
                }
                if first && line {
                    b.put(1, 1);
                }
                (cur, start, first) = (to, to, false);
            }
            PathEl::LineTo(q) => line_to(b, &mut cur, t(q)),
            PathEl::QuadTo(c, e) => {
                let (c, e) = (t(c), t(e));
                let v = [c.0 - cur.0, c.1 - cur.1, e.0 - c.0, e.1 - c.1];
                let n = sbits(&v);
                b.put(1, 1);
                b.put(0, 1);
                b.put(n - 2, 4);
                v.iter().for_each(|&d| b.signed(d, n));
                cur = e;
            }
            PathEl::CurveTo(..) => unreachable!(),
            PathEl::ClosePath => line_to(b, &mut cur, start),
        }
    }
    b.put(0, 6);
}

/// Page `page` as a Flash movie of one frame: every drawn piece a shape with a
/// solid fill and outline (other fills take their first colour).
// Limitation: bitmaps and gradients are not written as such; gradients take their first colour.
pub fn to_swf(doc: &Document, page: usize) -> Result<Vec<u8>, String> {
    let composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or("no such page")?;
    let pg = &composed;
    let mut body = Vec::new();
    let mut hb = Bits::new();
    rect(&mut hb, 0, (pg.width * 20.0).round() as i32, 0, (pg.height * 20.0).round() as i32);
    body.extend(hb.flush());
    body.extend([0, 24]); // 24 frames a second (8.8 fixed)
    body.extend(1u16.to_le_bytes());
    tag(&mut body, 9, &[255, 255, 255]);
    let mut id = 1u16;
    for (_, s) in pg.drawn_flat() {
        let fill = match &s.fill {
            Fill::Solid(c) => Some(*c),
            Fill::Linear { start, .. } => Some(*start),
            Fill::Fountain(f) => f.stops.first().map(|st| st.color),
            _ => None,
        };
        let path = s.to_path();
        if path.elements().len() < 2 || (fill.is_none() && s.stroke.is_none()) || matches!(s.geometry, curvexa_core::Geometry::Image { .. }) {
            continue;
        }
        let bb = kurbo::Shape::bounding_box(&path).inflate(s.stroke.as_ref().map_or(0.0, |st| st.width), s.stroke.as_ref().map_or(0.0, |st| st.width));
        let mut def = id.to_le_bytes().to_vec();
        let mut rb = Bits::new();
        rect(&mut rb, (bb.x0 * 20.0) as i32, (bb.x1 * 20.0).ceil() as i32, (bb.y0 * 20.0) as i32, (bb.y1 * 20.0).ceil() as i32);
        def.extend(rb.flush());
        match fill {
            Some(c) => def.extend([1, 0x00].into_iter().chain(rgba(c, s.opacity))),
            None => def.push(0),
        }
        match &s.stroke {
            Some(st) => {
                def.push(1);
                def.extend(((st.width.max(0.05) * 20.0).round() as u16).to_le_bytes());
                def.extend(rgba(st.color, s.opacity));
            }
            None => def.push(0),
        }
        def.push((fill.is_some() as u8) << 4 | s.stroke.is_some() as u8);
        let mut eb = Bits::new();
        edges(&path, &mut eb, fill.is_some(), s.stroke.is_some());
        def.extend(eb.flush());
        tag(&mut body, 32, &def);
        let mut place = vec![0x02];
        place.extend(id.to_le_bytes());
        place.extend(id.to_le_bytes());
        tag(&mut body, 26, &place);
        id = id.checked_add(1).ok_or("too many objects for one Flash frame")?;
    }
    tag(&mut body, 1, &[]);
    tag(&mut body, 0, &[]);
    let mut out = b"FWS".to_vec();
    out.push(10);
    out.extend(((body.len() + 8) as u32).to_le_bytes());
    out.extend(body);
    Ok(out)
}

/// An HTML page showing the exported picture `img` of `page` with an image map:
/// a hotspot over every linked object, shaped like it where it is one simple
/// outline (a box otherwise), with its alternative text. `area` is the part of
/// the page the picture shows and `px` its pixels per point.
pub fn image_map_html(doc: &curvexa_core::Document, page: usize, img: &str, area: kurbo::Rect, px: f64) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let at = |p: kurbo::Point| (((p.x - area.x0) * px).round() as i64, ((p.y - area.y0) * px).round() as i64);
    let mut areas = String::new();
    for h in crate::hotspots(doc, page) {
        let Some(url) = &h.url else { continue };
        let mut pts = vec![];
        let mut subpaths = 0;
        kurbo::flatten(h.outline.iter(), 0.5, |el| match el {
            kurbo::PathEl::MoveTo(p) => {
                subpaths += 1;
                pts.push(at(p));
            }
            kurbo::PathEl::LineTo(p) => pts.push(at(p)),
            _ => {}
        });
        pts.dedup();
        let (shape, coords) = if subpaths == 1 && (3..=200).contains(&pts.len()) {
            ("poly", pts.iter().map(|(x, y)| format!("{x},{y}")).collect::<Vec<_>>().join(","))
        } else {
            let (a, b) = (at(h.rect.origin()), at(kurbo::Point::new(h.rect.x1, h.rect.y1)));
            ("rect", format!("{},{},{},{}", a.0, a.1, b.0, b.1))
        };
        let alt = esc(h.alt.as_deref().unwrap_or(url));
        areas.push_str(&format!("  <area shape=\"{shape}\" coords=\"{coords}\" href=\"{}\" alt=\"{alt}\" title=\"{alt}\">\n", esc(url)));
    }
    let title = doc.info.get("Title").map_or("Drawing".to_string(), |t| esc(t));
    format!("<!DOCTYPE html>\n<html>\n<head><meta charset=\"utf-8\"><title>{title}</title></head>\n<body>\n<img src=\"{}\" alt=\"{title}\" usemap=\"#hotspots\" width=\"{}\" height=\"{}\">\n<map name=\"hotspots\">\n{areas}</map>\n</body>\n</html>\n", esc(img), (area.width() * px).round(), (area.height() * px).round())
}
#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Color, Geometry, Stroke};

    fn rect_shape(x: f64, colour: Color) -> Shape {
        let mut s = Shape::new(Geometry::Rect { w: 40.0, h: 20.0, radius: 5.0 }, Affine::translate((x, 10.0)));
        s.fill = Fill::Solid(colour);
        s
    }

    #[test]
    fn rollover_page_has_each_state() {
        let html = rollover_html(&rect_shape(0.0, Color::BLACK), Some(&rect_shape(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0))), None, "https://example.org/?a=1&b=2").unwrap();
        assert_eq!(html.matches("<svg").count(), 2);
        assert!(html.contains("class=\"btn has-over\"") && html.contains("a=1&amp;b=2"));
        assert!(html.contains(".btn.has-over:hover .over"));
    }

    /// Walks the movie's tags: (code, length).
    fn tags(swf: &[u8]) -> Vec<(u16, usize)> {
        let nbits = (swf[8] >> 3) as usize;
        let mut at = 8 + (5 + 4 * nbits).div_ceil(8) + 4;
        let mut out = vec![];
        while at + 2 <= swf.len() {
            let h = u16::from_le_bytes([swf[at], swf[at + 1]]);
            let (code, mut len) = (h >> 6, (h & 0x3F) as usize);
            at += 2;
            if len == 0x3F {
                len = u32::from_le_bytes(swf[at..at + 4].try_into().unwrap()) as usize;
                at += 4;
            }
            out.push((code, len));
            at += len;
        }
        out
    }

    #[test]
    fn swf_holds_one_shape_per_object() {
        let mut d = Document::new(200.0, 100.0);
        let mut a = rect_shape(10.0, Color::cmyk(0.0, 1.0, 1.0, 0.0));
        a.stroke = Some(Stroke::solid(Color::BLACK, 1.0));
        let mut b = Shape::new(Geometry::Ellipse { rx: 20.0, ry: 15.0 }, Affine::translate((120.0, 50.0)));
        b.fill = Fill::Solid(Color::BLACK);
        d.pages[0].layers[0].shapes = vec![a, b];
        let swf = to_swf(&d, 0).unwrap();
        assert_eq!(&swf[..3], b"FWS");
        assert_eq!(u32::from_le_bytes(swf[4..8].try_into().unwrap()) as usize, swf.len(), "length in the header");
        let codes: Vec<u16> = tags(&swf).iter().map(|t| t.0).collect();
        assert_eq!(codes, [9, 32, 26, 32, 26, 1, 0]);
        // The frame is the page in twips.
        let mut r = Bits::new();
        rect(&mut r, 0, 4000, 0, 2000);
        let frame = r.flush();
        assert_eq!(&swf[8..8 + frame.len()], &frame[..]);
    }

    #[test]
    fn bits_pack_most_significant_first() {
        let mut b = Bits::new();
        b.put(0b101, 3);
        b.signed(-1, 3);
        b.put(1, 2);
        assert_eq!(b.flush(), [0b1011_1101]);
        assert_eq!(sbits(&[0]), 2);
        assert_eq!(sbits(&[3]), 3);
        assert_eq!(sbits(&[-4]), 3);
    }

    #[test]
    fn image_map_has_shaped_hotspots_with_alt_text() {
        let mut e = curvexa_core::Engine::new(curvexa_core::Document::default());
        let tri = kurbo::BezPath::from_svg("M10 10 L110 10 L60 90 Z").unwrap();
        let id = e.apply(curvexa_core::Command::AddShape { page: 0, layer: 0, shape: curvexa_core::Shape::new(curvexa_core::Geometry::Path(tri), kurbo::Affine::IDENTITY) }).unwrap()[0];
        e.apply(curvexa_core::Command::SetObjectData { id, key: crate::URL_FIELD.into(), value: Some("https://example.org/?a=1&b=2".into()) }).unwrap();
        e.apply(curvexa_core::Command::SetObjectData { id, key: crate::ALT_FIELD.into(), value: Some("A \"red\" triangle".into()) }).unwrap();
        let html = image_map_html(&e.doc, 0, "page.png", kurbo::Rect::new(0.0, 0.0, 200.0, 100.0), 2.0);
        assert!(html.contains("shape=\"poly\" coords=\"20,20,220,20,120,180") && html.contains("href=\"https://example.org/?a=1&amp;b=2\""), "{html}");
        assert!(html.contains("alt=\"A &quot;red&quot; triangle\"") && html.contains("width=\"400\""));
        let svg = crate::to_svg(&e.doc, 0).unwrap();
        assert!(svg.contains("<title>A &quot;red&quot; triangle</title>"), "alt text in SVG");
    }}
