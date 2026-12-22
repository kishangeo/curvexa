//! PDF import (also Illustrator files saved with PDF content): each page's
//! paths with their fills and outlines (RGB, grey and CMYK colours, line
//! widths, caps, joins, dashes), text as text, and images, through nested
//! forms. Clipping and shading are not applied.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Color, Document, Fill, Geometry, Layer, Page, Shape, Stroke, text};
use kurbo::{Affine, BezPath, Point};
use lopdf::{Dictionary, Object, content::Content};
use std::collections::BTreeMap;

#[derive(Default, Debug)]
pub struct Report {
    pub pages: usize,
    pub objects: usize,
    pub skipped: BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("PDF: {} pages, {} objects", self.pages, self.objects);
        for (k, n) in &self.skipped {
            s.push_str(&format!("; {n} {k}"));
        }
        s
    }
    fn note(&mut self, what: &str) {
        *self.skipped.entry(what.to_string()).or_default() += 1;
    }
}

fn num(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r as f64),
        _ => None,
    }
}

fn nums(ops: &[Object]) -> Vec<f64> {
    ops.iter().filter_map(num).collect()
}

#[derive(Clone)]
struct Gs {
    ctm: Affine,
    fill: Color,
    stroke: Color,
    width: f64,
    cap: curvexa_core::Cap,
    join: curvexa_core::Join,
    dash: Vec<f64>,
    fill_alpha: f64,
    // Text state.
    font_size: f64,
    leading: f64,
    char_space: f64,
    word_space: f64,
    hscale: f64,
    /// Text rendering mode 3: invisible (a searchable layer over outlines or a scan).
    invisible: bool,
}

impl Default for Gs {
    fn default() -> Self {
        Gs { ctm: Affine::IDENTITY, fill: Color::BLACK, stroke: Color::BLACK, width: 1.0, cap: Default::default(), join: Default::default(), dash: vec![], fill_alpha: 1.0, font_size: 12.0, leading: 0.0, char_space: 0.0, word_space: 0.0, hscale: 1.0, invisible: false }
    }
}

fn colour(v: &[f64]) -> Option<Color> {
    Some(match v.len() {
        1 => Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 - v[0] },
        3 => Color::Rgb { r: v[0], g: v[1], b: v[2] },
        4 => Color::Cmyk { c: v[0], m: v[1], y: v[2], k: v[3] },
        _ => return None,
    })
}

/// A PDF string's text: UTF-16 with a byte-order mark, else read as Windows-1252/Latin-1.
fn pdf_text(b: &[u8]) -> String {
    if b.starts_with(&[0xFE, 0xFF]) {
        return String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>());
    }
    crate::text_import::plain(b)
}

struct Interp<'a> {
    doc: &'a lopdf::Document,
    page_h: f64,
    out: Vec<Shape>,
    report: Report,
}

impl Interp<'_> {
    /// PDF user space (y up) to Curvexa page points (y down).
    fn to_page(&self, gs: &Gs) -> Affine {
        Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, self.page_h]) * gs.ctm
    }

    fn emit(&mut self, gs: &Gs, path: &BezPath, fill: bool, stroke: bool, even_odd: bool) {
        if path.elements().len() < 2 {
            return;
        }
        let m = self.to_page(gs);
        let mut s = Shape::new(Geometry::Path(m * path.clone()), Affine::IDENTITY);
        s.fill = if fill { Fill::Solid(gs.fill) } else { Fill::None };
        s.even_odd = even_odd;
        let scale = m.determinant().abs().sqrt();
        s.stroke = stroke.then(|| {
            let mut st = Stroke::solid(gs.stroke, gs.width * scale);
            (st.cap, st.join) = (gs.cap, gs.join);
            if !gs.dash.is_empty() && gs.width > 0.0 {
                st.dash = gs.dash.iter().map(|d| d / gs.width).collect();
            }
            st
        });
        s.opacity = gs.fill_alpha;
        self.out.push(s);
        self.report.objects += 1;
    }

    fn image(&mut self, gs: &Gs, stream: &lopdf::Stream) {
        let d = &stream.dict;
        let filter = d.get(b"Filter").ok().and_then(|f| match f {
            Object::Name(n) => Some(n.clone()),
            Object::Array(a) => a.last().and_then(|x| x.as_name().ok()).map(|n| n.to_vec()),
            _ => None,
        });
        let png = if filter.as_deref() == Some(b"DCTDecode") {
            image::load_from_memory_with_format(&stream.content, image::ImageFormat::Jpeg).ok().map(|i| {
                let i = i.to_rgba8();
                crate::psd::png(i.width(), i.height(), i.as_raw())
            })
        } else {
            (|| {
                let raw = stream.decompressed_content().ok().unwrap_or_else(|| stream.content.clone());
                let w = d.get(b"Width").ok().and_then(num)? as u32;
                let h = d.get(b"Height").ok().and_then(num)? as u32;
                let bpc = d.get(b"BitsPerComponent").ok().and_then(num).unwrap_or(8.0) as u32;
                let cs = d.get(b"ColorSpace").ok().and_then(|c| c.as_name().ok()).unwrap_or(b"DeviceRGB");
                let comps = match cs {
                    b"DeviceGray" => 1,
                    b"DeviceCMYK" => 4,
                    _ => 3,
                };
                if bpc != 8 || w.checked_mul(h).and_then(|n| n.checked_mul(4)).is_none_or(|_| raw.len() < (w * h * comps) as usize) {
                    return None;
                }
                let mut rgba = Vec::with_capacity((w * h * 4) as usize);
                for p in raw.chunks_exact(comps as usize).take((w * h) as usize) {
                    rgba.extend(match comps {
                        1 => [p[0], p[0], p[0], 255],
                        4 => {
                            let k = 255 - p[3] as u32;
                            let f = |c: u8| ((255 - c as u32) * k / 255) as u8;
                            [f(p[0]), f(p[1]), f(p[2]), 255]
                        }
                        _ => [p[0], p[1], p[2], 255],
                    });
                }
                Some(crate::psd::png(w, h, &rgba))
            })()
        }
        .flatten();
        let Some(png) = png else {
            self.report.note("images in a form this reader can't decode");
            return;
        };
        // An image fills the unit square of its space, top row at y = 1.
        let place = self.to_page(gs) * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 1.0]);
        let mut s = Shape::new(Geometry::Image { w: 1.0, h: 1.0, png: png.into() }, place);
        s.stroke = None;
        self.out.push(s);
        self.report.objects += 1;
    }

    fn run(&mut self, content: &[u8], resources: Option<&Dictionary>, gs0: Gs, depth: u32) {
        let Ok(ops) = Content::decode(content) else {
            self.report.note("unreadable content streams");
            return;
        };
        let mut gs = gs0;
        let mut stack: Vec<Gs> = vec![];
        let mut path = BezPath::new();
        let mut cur = Point::ZERO;
        let mut start = Point::ZERO;
        // Text: the text matrix and the line matrix.
        let (mut tm, mut tlm) = (Affine::IDENTITY, Affine::IDENTITY);
        let lookup = |cat: &[u8], name: &[u8]| -> Option<&Object> {
            let d = resources?.get(cat).ok()?;
            let d = match d {
                Object::Reference(r) => self.doc.get_dictionary(*r).ok()?,
                Object::Dictionary(d) => d,
                _ => return None,
            };
            let o = d.get(name).ok()?;
            self.doc.dereference(o).ok().map(|x| x.1)
        };
        for op in &ops.operations {
            let a = nums(&op.operands);
            let p = |i: usize| Point::new(a.get(i).copied().unwrap_or(0.0), a.get(i + 1).copied().unwrap_or(0.0));
            // A path that does not say where it starts.
            if path.elements().is_empty() && matches!(op.operator.as_str(), "l" | "c" | "v" | "y") {
                path.move_to(cur);
            }
            match op.operator.as_str() {
                "q" => stack.push(gs.clone()),
                "Q" => gs = stack.pop().unwrap_or_default(),
                "cm" if a.len() == 6 => gs.ctm = gs.ctm * Affine::new([a[0], a[1], a[2], a[3], a[4], a[5]]),
                "w" => gs.width = a.first().copied().unwrap_or(1.0),
                "J" => gs.cap = match a.first().copied().unwrap_or(0.0) as i32 { 1 => curvexa_core::Cap::Round, 2 => curvexa_core::Cap::Square, _ => curvexa_core::Cap::Butt },
                "j" => gs.join = match a.first().copied().unwrap_or(0.0) as i32 { 1 => curvexa_core::Join::Round, 2 => curvexa_core::Join::Bevel, _ => curvexa_core::Join::Miter },
                "d" => gs.dash = op.operands.first().and_then(|x| x.as_array().ok()).map(|v| v.iter().filter_map(num).collect()).unwrap_or_default(),
                "g" | "rg" | "k" => gs.fill = colour(&a).unwrap_or(gs.fill),
                "G" | "RG" | "K" => gs.stroke = colour(&a).unwrap_or(gs.stroke),
                // Colours in a named space: their components as given (spot tints come in as grey).
                "sc" | "scn" => gs.fill = colour(&a).unwrap_or(gs.fill),
                "SC" | "SCN" => gs.stroke = colour(&a).unwrap_or(gs.stroke),
                "gs" => {
                    if let Some(Object::Dictionary(d)) = op.operands.first().and_then(|n| n.as_name().ok()).and_then(|n| lookup(b"ExtGState", n)) {
                        if let Some(ca) = d.get(b"ca").ok().and_then(num) {
                            gs.fill_alpha = ca;
                        }
                        if let Some(lw) = d.get(b"LW").ok().and_then(num) {
                            gs.width = lw;
                        }
                    }
                }
                "m" => {
                    cur = p(0);
                    start = cur;
                    path.move_to(cur);
                }
                "l" => {
                    cur = p(0);
                    path.line_to(cur);
                }
                "c" => {
                    path.curve_to(p(0), p(2), p(4));
                    cur = p(4);
                }
                "v" => {
                    path.curve_to(cur, p(0), p(2));
                    cur = p(2);
                }
                "y" => {
                    path.curve_to(p(0), p(2), p(2));
                    cur = p(2);
                }
                "h" => {
                    if !path.elements().is_empty() {
                        path.close_path();
                    }
                    cur = start;
                }
                "re" if a.len() == 4 => {
                    path.move_to((a[0], a[1]));
                    path.line_to((a[0] + a[2], a[1]));
                    path.line_to((a[0] + a[2], a[1] + a[3]));
                    path.line_to((a[0], a[1] + a[3]));
                    path.close_path();
                }
                "f" | "F" | "f*" | "S" | "s" | "B" | "B*" | "b" | "b*" | "n" => {
                    let o = op.operator.as_str();
                    if matches!(o, "s" | "b" | "b*") && !path.elements().is_empty() {
                        path.close_path();
                    }
                    let fill = matches!(o, "f" | "F" | "f*" | "B" | "B*" | "b" | "b*");
                    let stroke = matches!(o, "S" | "s" | "B" | "B*" | "b" | "b*");
                    if o != "n" {
                        self.emit(&gs, &path, fill, stroke, o.ends_with('*'));
                    }
                    path = BezPath::new();
                }
                "W" | "W*" => {}
                "BT" => (tm, tlm) = (Affine::IDENTITY, Affine::IDENTITY),
                "Tf" => gs.font_size = a.first().copied().unwrap_or(12.0),
                "TL" => gs.leading = a.first().copied().unwrap_or(0.0),
                "Tc" => gs.char_space = a.first().copied().unwrap_or(0.0),
                "Tw" => gs.word_space = a.first().copied().unwrap_or(0.0),
                "Tr" => gs.invisible = a.first().copied().unwrap_or(0.0) as i32 == 3,
                "Tz" => gs.hscale = a.first().copied().unwrap_or(100.0) / 100.0,
                "Td" | "TD" if a.len() == 2 => {
                    if op.operator == "TD" {
                        gs.leading = -a[1];
                    }
                    tlm = tlm * Affine::translate((a[0], a[1]));
                    tm = tlm;
                }
                "Tm" if a.len() == 6 => {
                    tlm = Affine::new([a[0], a[1], a[2], a[3], a[4], a[5]]);
                    tm = tlm;
                }
                "T*" => {
                    tlm = tlm * Affine::translate((0.0, -gs.leading));
                    tm = tlm;
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    if matches!(op.operator.as_str(), "'" | "\"") {
                        tlm = tlm * Affine::translate((0.0, -gs.leading));
                        tm = tlm;
                    }
                    let mut s = String::new();
                    for o in &op.operands {
                        match o {
                            Object::String(b, _) => s.push_str(&pdf_text(b)),
                            Object::Array(v) => {
                                for x in v {
                                    match x {
                                        Object::String(b, _) => s.push_str(&pdf_text(b)),
                                        // A big negative kern is a word space.
                                        x if num(x).is_some_and(|k| k < -200.0) => s.push(' '),
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if s.trim().is_empty() || gs.invisible {
                        continue;
                    }
                    let m = self.to_page(&gs) * tm;
                    // The glyphs' scale and slant from the text matrix; the baseline's start on the page.
                    let size = gs.font_size * (m.as_coeffs()[2].powi(2) + m.as_coeffs()[3].powi(2)).sqrt();
                    let at = m * Point::ZERO;
                    let angle = -(m.as_coeffs()[1]).atan2(m.as_coeffs()[0]);
                    let font = op_font(&ops.operations, op) ;
                    let geometry = Geometry::Text { text: s.clone(), font: font.unwrap_or_else(|| "Arial".into()), size: size.max(1.0), spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() };
                    let mut t = Shape::new(geometry, Affine::translate(at.to_vec2()) * Affine::rotate(-angle));
                    (t.fill, t.stroke, t.opacity) = (Fill::Solid(gs.fill), None, gs.fill_alpha);
                    // Move on along the line by roughly the text's width (for following runs).
                    let adv = s.chars().count() as f64 * (gs.font_size * 0.5 + gs.char_space) * gs.hscale;
                    tm = tm * Affine::translate((adv, 0.0));
                    self.out.push(t);
                    self.report.objects += 1;
                }
                "Do" => {
                    let Some(name) = op.operands.first().and_then(|n| n.as_name().ok()) else { continue };
                    let Some(Object::Stream(st)) = lookup(b"XObject", name) else { continue };
                    match st.dict.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) {
                        Some(b"Image") => self.image(&gs, st),
                        Some(b"Form") if depth < 12 => {
                            let mut inner = gs.clone();
                            if let Some(m) = st.dict.get(b"Matrix").ok().and_then(|m| m.as_array().ok()).map(|v| nums(v)).filter(|v| v.len() == 6) {
                                inner.ctm = inner.ctm * Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]);
                            }
                            let res = st.dict.get(b"Resources").ok().and_then(|r| self.doc.dereference(r).ok()).and_then(|x| x.1.as_dict().ok()).or(resources);
                            let body = st.decompressed_content().unwrap_or_else(|_| st.content.clone());
                            self.run(&body, res, inner, depth + 1);
                        }
                        _ => {}
                    }
                }
                "sh" => self.report.note("shadings left out"),
                "BI" | "ID" | "EI" => self.report.note("inline images left out"),
                _ => {}
            }
        }
    }
}

/// The font name in effect for a text operation: the last Tf before it (by its resource name).
fn op_font(ops: &[lopdf::content::Operation], at: &lopdf::content::Operation) -> Option<String> {
    let idx = ops.iter().position(|o| std::ptr::eq(o, at))?;
    ops[..idx].iter().rev().find(|o| o.operator == "Tf").and_then(|o| o.operands.first()?.as_name().ok().map(|n| String::from_utf8_lossy(n).into_owned())).map(|n| {
        // Resource names (F1, TT2 ...) say nothing of the face; keep the usual sans for those.
        if n.len() <= 4 && n.chars().any(|c| c.is_ascii_digit()) { "Arial".to_string() } else { n }
    })
}

/// Reads a PDF (or a PDF-compatible .ai) into a document, page by page.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<(Document, Report), String> {
    let pdf = lopdf::Document::load_mem(bytes).map_err(|e| format!("not a readable PDF: {e}"))?;
    let mut doc = Document::default();
    doc.pages.clear();
    let mut report = Report::default();
    for (_, page_id) in pdf.get_pages() {
        // The page box, inherited from the page tree if need be.
        let mut media = None;
        let mut node = Some(page_id);
        while let (Some(id), None) = (node, media.as_ref()) {
            let Ok(d) = pdf.get_dictionary(id) else { break };
            media = d.get(b"CropBox").or_else(|_| d.get(b"MediaBox")).ok().and_then(|m| pdf.dereference(m).ok()).and_then(|x| x.1.as_array().ok()).map(|v| nums(v));
            node = d.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
        }
        let b = media.filter(|v| v.len() == 4).unwrap_or(vec![0.0, 0.0, 612.0, 792.0]);
        let (w, h) = ((b[2] - b[0]).abs(), (b[3] - b[1]).abs());
        let (res, _) = pdf.get_page_resources(page_id).unwrap_or((None, vec![]));
        let mut it = Interp { doc: &pdf, page_h: h, out: vec![], report: std::mem::take(&mut report) };
        let gs = Gs { ctm: Affine::translate((-b[0].min(b[2]), -b[1].min(b[3]))), ..Default::default() };
        let content = pdf.get_page_content(page_id);
        it.run(&content, res, gs, 0);
        report = it.report;
        report.pages += 1;
        let mut layer = Layer::new("Layer 1");
        for mut s in it.out {
            s.id = doc.next_id;
            doc.next_id += 1;
            layer.shapes.push(s);
        }
        doc.pages.push(Page { width: w, height: h, layers: vec![layer], guides: vec![], name: String::new() });
    }
    if doc.pages.is_empty() {
        return Err("the PDF has no pages".into());
    }
    Ok((doc, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_curvexa_pdf_output() {
        let src = curvexa_core::sample();
        let pdf = crate::to_pdf(&src);
        let (doc, report) = import(&pdf).unwrap();
        assert_eq!(report.pages, 1);
        assert_eq!((doc.pages[0].width, doc.pages[0].height), (src.pages[0].width, src.pages[0].height));
        // The sample's rectangle comes back where it was.
        let want = src.find(1).unwrap().bbox();
        let got = doc.pages[0].layers[0].shapes.iter().map(Shape::bbox).find(|b| (b.x0 - want.x0).abs() < 0.6 && (b.y0 - want.y0).abs() < 0.6);
        assert!(got.is_some(), "{want:?} not among {:?}", doc.pages[0].layers[0].shapes.iter().map(Shape::bbox).collect::<Vec<_>>());
    }

    #[test]
    fn reads_paths_colours_and_text() {
        // A hand-written page: a red filled square, a blue line 2 pt wide, and text.
        let content = b"1 0 0 rg 10 10 50 50 re f 0 0 1 RG 2 w 100 100 m 200 100 l S BT /F1 24 Tf 20 150 Td (Hello PDF) Tj ET";
        let mut d = lopdf::Document::with_version("1.5");
        let stream = d.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), content.to_vec()));
        let pages = d.new_object_id();
        let page = d.add_object(lopdf::dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => stream, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()] });
        d.objects.insert(pages, lopdf::Object::Dictionary(lopdf::dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let cat = d.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages });
        d.trailer.set("Root", cat);
        let mut bytes = vec![];
        d.save_to(&mut bytes).unwrap();
        let (doc, _) = import(&bytes).unwrap();
        let s = &doc.pages[0].layers[0].shapes;
        assert_eq!(s.len(), 3);
        // y flipped: the square spans 140..190 down the 200 pt page.
        assert_eq!(s[0].bbox(), kurbo::Rect::new(10.0, 140.0, 60.0, 190.0));
        assert_eq!(s[0].fill, Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }));
        assert_eq!(s[1].stroke.as_ref().unwrap().width, 2.0);
        let Geometry::Text { text, size, .. } = &s[2].geometry else { panic!() };
        assert_eq!((text.as_str(), *size), ("Hello PDF", 24.0));
        assert_eq!(s[2].transform * Point::ZERO, Point::new(20.0, 50.0));
    }
}
