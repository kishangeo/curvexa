//! CMX export (Corel Presentation Exchange, version 2, 32-bit coordinates).
//!
//! Written to the layout the vendored CorelDRAW reader decodes
//! (`third_party/tracedraw/crates/cdr/src/cmx.rs`): a RIFF form `CMX1` with
//! a `cont` header, one `page` chunk per page holding instructions (begin
//! page, begin layer, groups, poly-curves, end layer, end page), then the
//! tables the instructions refer to by 1-based index (`rclr` colours,
//! `rpen` pens, `rott` line types, `rdot` dash patterns, `rotl` outlines,
//! `rota` arrowhead pairs). Coordinates are in 0.0001 mm from the page's
//! centre, y up.
//!
//! Everything is written as curves: shapes, text (as outlines) and effect
//! objects (their drawn pieces). Patterns, textures and meshes are written as
//! pictures clipped to the shape. Checked by reading files back and in
//! CorelDRAW 2018.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Cap, Color, Document, Fill, Geometry, Join, Shape};
use kurbo::{Affine, BezPath, PathEl, Point};

const MM: f64 = 72.0 / 25.4;
/// CMX units per millimetre (the unit is 1e-7 m).
const UNITS: f64 = 10_000.0;

/// What the export simplified.
#[derive(Debug, Default)]
pub struct Report {
    pub approximations: std::collections::BTreeMap<&'static str, usize>,
}

impl Report {
    fn note(&mut self, what: &'static str) {
        *self.approximations.entry(what).or_default() += 1;
    }

    pub fn summary(&self) -> String {
        let mut s = String::from("CMX");
        for (w, n) in &self.approximations {
            s.push_str(&format!("; {n} {w}"));
        }
        s
    }
}

fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = tag.to_vec();
    c.extend((data.len() as u32).to_le_bytes());
    c.extend_from_slice(data);
    if data.len() % 2 == 1 {
        c.push(0);
    }
    c
}

/// A field: tag, u16 length counting its 3 header bytes, data.
fn fld(tag: u8, data: &[u8]) -> Vec<u8> {
    let mut f = vec![tag];
    f.extend(((data.len() + 3) as u16).to_le_bytes());
    f.extend_from_slice(data);
    f
}

/// A field list: the fields and 0xff.
fn flist(fields: &[Vec<u8>]) -> Vec<u8> {
    let mut l = fields.concat();
    l.push(0xff);
    l
}

/// An instruction: u16 size (whole), i16 code, field list. Long bodies use
/// the long form (0xFFFF, a u32 size, the code).
fn instr(code: i16, fields: &[Vec<u8>]) -> Vec<u8> {
    // As CorelDRAW writes them: no field list on instructions without fields
    // (end layer, end page ...), and every instruction an even number of bytes.
    let mut body = if fields.is_empty() { vec![] } else { flist(fields) };
    if body.len() % 2 == 1 {
        body.push(0);
    }
    // CorelDRAW reads the short size as a signed number.
    if body.len() + 4 < 0x8000 {
        let mut i = ((body.len() + 4) as u16).to_le_bytes().to_vec();
        i.extend(code.to_le_bytes());
        i.extend(body);
        i
    } else {
        let mut i = 0xFFFFu16.to_le_bytes().to_vec();
        i.extend(((body.len() + 8) as u32).to_le_bytes());
        i.extend(code.to_le_bytes());
        i.extend(body);
        i
    }
}

fn table(tag: &[u8; 4], entries: &[Vec<u8>]) -> Vec<u8> {
    let mut d = (entries.len() as u16).to_le_bytes().to_vec();
    for e in entries {
        d.extend_from_slice(e);
    }
    chunk(tag, &d)
}

fn le(v: &[i32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn u16s(v: &[u16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn cont() -> Vec<u8> {
    let mut c = vec![0u8; 180];
    c[..24].copy_from_slice(b"{Corel Binary Meta File}");
    c[32..43].copy_from_slice(b"Windows 3.1");
    c[48] = b'2';
    c[52] = b'4'; // 32-bit coordinates
    c[54] = b'2';
    c[58] = b'0';
    c[62] = 35;
    c[64..72].copy_from_slice(&1e-7f64.to_le_bytes());
    chunk(b"cont", &c)
}

/// A colour entry: the `.cdr`-style record (field 10) and the older model/value fields.
/// `grey`: a level of transparency, which files hold as a grey.
fn color_entry(c: Color, grey: bool) -> Vec<u8> {
    let pct = |v: f64| (v.clamp(0.0, 1.0) * 100.0).round() as u8;
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (model, record, old) = match c {
        Color::Rgb { r, .. } if grey => (9u16, [byte(r), 0, 0, 0], vec![byte(r)]),
        Color::Cmyk { c, m, y, k } => (2, [pct(c), pct(m), pct(y), pct(k)], vec![pct(c), pct(m), pct(y), pct(k)]),
        Color::Spot { tint, c, m, y, k, .. } => (2, [pct(c * tint), pct(m * tint), pct(y * tint), pct(k * tint)], vec![pct(c * tint), pct(m * tint), pct(y * tint), pct(k * tint)]),
        Color::Rgb { r, g, b } => (5, [byte(b), byte(g), byte(r), 0], vec![byte(r), byte(g), byte(b)]),
    };
    let mut part = vec![1u8];
    part.extend(12u32.to_le_bytes());
    part.extend(model.to_le_bytes());
    part.extend(5u16.to_le_bytes());
    part.extend([0; 4]);
    part.extend(record);
    // Part 7 (16 bytes, zero), then an empty part 0 that ends the record, as CorelDRAW 2018 writes.
    part.push(7);
    part.extend(16u32.to_le_bytes());
    part.extend([0; 16]);
    part.push(0);
    part.extend(0u32.to_le_bytes());
    let mut rec = (part.len() as u32).to_le_bytes().to_vec();
    rec.extend(part);
    flist(&[fld(10, &rec), fld(1, &[model as u8, 5]), fld(2, &old)])
}

/// The tables, built as objects ask for entries (1-based indices).
#[derive(Default)]
struct Tables {
    colors: Vec<(Color, bool)>,
    /// The colours asked for now are levels of transparency.
    grey: bool,
    /// Pen widths in CMX units.
    pens: Vec<u32>,
    /// Line types: (flags, caps | join << 4).
    line_types: Vec<(u8, u8)>,
    dashes: Vec<Vec<u16>>,
    /// Outlines: line type, colour, pen.
    outlines: Vec<(u16, u16, u16, u16)>,
}

impl Tables {
    fn index<T: PartialEq>(v: &mut Vec<T>, x: T) -> u16 {
        match v.iter().position(|y| *y == x) {
            Some(i) => i as u16 + 1,
            None => {
                v.push(x);
                v.len() as u16
            }
        }
    }

    fn color(&mut self, c: Color) -> u16 {
        Self::index(&mut self.colors, (c, self.grey))
    }

    fn outline(&mut self, s: &curvexa_core::Stroke) -> u16 {
        let caps = match s.cap {
            Cap::Butt => 0,
            Cap::Round => 1,
            Cap::Square => 2,
        };
        let join = match s.join {
            Join::Miter => 0,
            Join::Round => 1,
            Join::Bevel => 2,
        };
        // Dash lengths are whole pen widths here. Dots are dashes of no length with
        // round caps. Limitation: where the dashes start can't be told.
        let dash: Vec<u16> = if s.dash_lengths().is_empty() { vec![] } else { s.dash.iter().enumerate().map(|(i, d)| d.round().clamp(if i % 2 == 0 && s.cap != Cap::Butt { 0.0 } else { 1.0 }, 1000.0) as u16).collect() };
        // Solid or dashed.
        let lt = Self::index(&mut self.line_types, (if dash.is_empty() { 2 } else { 4 }, caps | (join << 4)));
        // The first pattern is always the empty one.
        let dash = if dash.is_empty() { 1 } else { Self::index(&mut self.dashes, dash) + 1 };
        let col = self.color(s.color);
        let pen = Self::index(&mut self.pens, ((s.width / MM) * UNITS).round().max(1.0) as u32);
        Self::index(&mut self.outlines, (lt, col, pen, dash))
    }

    /// The tables as (master index id, chunk), in CorelDRAW's order; the
    /// outline tables only when something has an outline.
    fn chunks(&self) -> Vec<(u16, Vec<u8>)> {
        let mut out = vec![];
        if !self.outlines.is_empty() {
            let rotl: Vec<Vec<u8>> = self.outlines.iter().map(|&(lt, c, pen, dash)| flist(&[fld(1, &u16s(&[lt, 1, c, 1, pen, dash]))])).collect();
            let rott: Vec<Vec<u8>> = self.line_types.iter().map(|&(f, cj)| flist(&[fld(1, &[f, cj])])).collect();
            let rpen: Vec<Vec<u8>> = self
                .pens
                .iter()
                .map(|&w| {
                    let mut p = w.to_le_bytes().to_vec();
                    p.extend(100u16.to_le_bytes()); // aspect, percent
                    p.extend(0i32.to_le_bytes()); // nib angle
                    p.extend(1u16.to_le_bytes()); // matrix type: identity
                    flist(&[fld(1, &p)])
                })
                .collect();
            let rdot: Vec<Vec<u8>> = std::iter::once(&vec![]).chain(&self.dashes).map(|d| flist(&[fld(1, &u16s(&[&[d.len() as u16], d.as_slice()].concat()))])).collect();
            let mut pairs = 1u16.to_le_bytes().to_vec();
            pairs.extend(u16s(&[0, 0]));
            out.push((0x0f, table(b"rotl", &rotl)));
            out.push((0x10, table(b"rott", &rott)));
            out.push((0x13, table(b"rpen", &rpen)));
            out.push((0x14, table(b"rdot", &rdot)));
            out.push((0x11, chunk(b"rota", &pairs)));
        }
        let rclr: Vec<Vec<u8>> = self.colors.iter().map(|&(c, grey)| color_entry(c, grey)).collect();
        out.push((0x15, table(b"rclr", &rclr)));
        out
    }
}

/// Rendering attributes: mask (1 fill, 2 outline, 4 transparency), then the field lists of each.
fn attrs(fill: Option<Vec<u8>>, outline: Option<u16>, lens: Option<Vec<u8>>) -> Vec<u8> {
    let mut a = vec![u8::from(fill.is_some()) | (u8::from(outline.is_some()) << 1) | (u8::from(lens.is_some()) << 2)];
    if let Some(f) = fill {
        a.extend(flist(&[fld(1, &f)]));
    }
    if let Some(o) = outline {
        a.extend(flist(&[fld(1, &u16s(&[o])), fld(2, &[0; 4]), fld(4, &le(&[5_000_000]))]));
    }
    a.extend(lens.unwrap_or_default());
    a
}

/// A uniform fill: type 1, the colour's number and the screen.
fn solid(t: &mut Tables, c: Color) -> Vec<u8> {
    let mut f = 1u16.to_le_bytes().to_vec();
    f.extend(flist(&[fld(1, &u16s(&[t.color(c), 1]))]));
    f
}

/// The transparency of `l` as a field list, if it has any; `plane` is its number among the
/// file's planes and procedures. A fade is a fountain of greys, white where the object is opaque.
fn lens(t: &mut Tables, l: &Shape, plane: u16, to: &dyn Fn(Point) -> (i32, i32)) -> Vec<u8> {
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let mut how = match &l.fade {
        None => {
            let mut h = flist(&[fld(1, &solid(t, black))]);
            h.extend([0, 0]);
            h.extend(((1.0 - l.opacity) * 100.0).to_le_bytes());
            h
        }
        Some(fade) => {
            let b = l.bbox();
            let fade = curvexa_core::Fade { start: fade.start * l.opacity, end: fade.end * l.opacity, ..*fade };
            t.grey = true;
            let mut h = flist(&[fld(1, &fountain(t, &fade.fountain(b), b))]);
            t.grey = false;
            h.extend([0, 1]);
            h.extend(le(&[1]));
            h.extend(u16s(&[if fade.radial { 2 } else { 1 }]));
            let (from, till) = fade.ends(b);
            let (from, till) = (to(from), to(till));
            h.extend(le(&[from.0, from.1, till.0, till.1]));
            h.extend(0f64.to_le_bytes());
            h
        }
    };
    how.extend(100f64.to_le_bytes());
    how.extend(u16s(&[plane]));
    let merge = tracedraw_cdr::write::merge_number(crate::cdr_write::merge_mode(l.blend));
    flist(&[fld(1, &u16s(&[1, 500, t.color(black), 1])), fld(3, &[0; 16]), fld(4, &[0]), fld(5, &how), fld(6, &merge.to_le_bytes()), fld(7, &le(&[2]))])
}

/// The curve's points (CMX units) and node types (00 move, 01 line, 10
/// curve end, 11 control; 0x08 closes; 0x04 set on nodes as files carry it).
fn nodes(p: &BezPath, to: impl Fn(Point) -> (i32, i32)) -> (Vec<(i32, i32)>, Vec<u8>) {
    let (mut pts, mut ty) = (vec![], vec![]);
    let mut start = Point::ZERO;
    let mut last = Point::ZERO;
    let mut move_at = 0usize;
    for el in p.elements() {
        match *el {
            PathEl::MoveTo(a) => {
                (start, last) = (a, a);
                pts.push(to(a));
                ty.push(0x04);
                move_at = ty.len() - 1;
            }
            PathEl::LineTo(a) => {
                last = a;
                pts.push(to(a));
                ty.push(0x44);
            }
            PathEl::QuadTo(c, a) => {
                // As a cubic.
                let (c1, c2) = (last + (c - last) * (2.0 / 3.0), a + (c - a) * (2.0 / 3.0));
                pts.extend([to(c1), to(c2), to(a)]);
                ty.extend([0xC0, 0xC0, 0x84]);
                last = a;
            }
            PathEl::CurveTo(c1, c2, a) => {
                pts.extend([to(c1), to(c2), to(a)]);
                ty.extend([0xC0, 0xC0, 0x84]);
                last = a;
            }
            PathEl::ClosePath => {
                if (last - start).hypot() > 1e-9 {
                    pts.push(to(start));
                    ty.push(0x44);
                }
                // CorelDRAW marks a closed subpath on its first node (0x08 added) and on its
                // last (0x08, without 0x04).
                if let Some(t) = ty.last_mut() {
                    *t = (*t & !0x04) | 0x08;
                }
                ty[move_at] |= 0x08;
                last = start;
            }
        }
    }
    (pts, ty)
}

fn curve(attrs: &[u8], pts: &[(i32, i32)], types: &[u8], bb: [i32; 4]) -> Vec<u8> {
    let mut g = (pts.len() as u16).to_le_bytes().to_vec();
    for &(x, y) in pts {
        g.extend(le(&[x, y]));
    }
    g.extend_from_slice(types);
    instr(67, &[fld(1, attrs), fld(2, &g), fld(3, &le(&bb)), fld(4, &[])])
}

/// Circles, squares and cones are drawn as pictures; a CMX file holds them as fills, but no
/// stretched ones. Those it holds pass as lines, marked in the edge pad (see `fountain`).
fn plain_fills(s: &Shape, rep: &mut Report) -> Shape {
    use curvexa_core::fountain::Kind;
    let mut s = s.clone();
    let b = s.bbox();
    if let Fill::Fountain(f) = &mut s.fill {
        let exact = f.even(b);
        let kind = [Kind::Linear, Kind::Radial, Kind::Conical, Kind::Square].iter().position(|k| *k == f.kind).unwrap_or(0);
        if kind > 0 && exact {
            (f.kind, f.edge_pad) = (Kind::Linear, f.edge_pad.clamp(0.0, 0.49) + kind as f64);
        }
    }
    if s.shadow.take().is_some() {
        rep.note("shadows left out");
    }
    match &mut s.geometry {
        Geometry::Group(kids) => *kids = kids.iter().map(|k| plain_fills(k, rep)).collect(),
        Geometry::Clip { frame, contents } => {
            **frame = plain_fills(frame, rep);
            *contents = contents.iter().map(|k| plain_fills(k, rep)).collect();
        }
        _ => {}
    }
    s
}

/// A bitmap as CMX image data (`LIST imag`: `info`, then `data` holding a
/// 24-bit "RI" block, rows bottom first, blue green red), transparency
/// laid over white.
fn image_data(png: &[u8]) -> Option<Vec<u8>> {
    let (w, h, px) = tracedraw_cdr::write::bgr_rows(png).or_else(|| {
        let (w, h, rgba) = curvexa_trace_free_decode(png)?;
        let mut px = vec![0; (w as usize * 3).div_ceil(4) * 4 * h as usize];
        for (to, row) in px.chunks_exact_mut((w as usize * 3).div_ceil(4) * 4).rev().zip(rgba.chunks_exact(w as usize * 4)) {
            for (t, [r, g, b, a]) in to.as_chunks_mut::<3>().0.iter_mut().zip(row.as_chunks::<4>().0) {
                *t = [b, g, r].map(|c| ((*c as u32 * *a as u32 + 255 * (255 - *a as u32)) / 255) as u8);
            }
        }
        Some((w, h, px))
    })?;
    // "RI", its length and nothing, then the header.
    let size = 78 + px.len() as u32;
    let mut ri = b"RI".to_vec();
    let row = px.len() as u32 / h;
    ri.extend([size, 0, 78, 1, 1, w, h, 1, 24, row, px.len() as u32].iter().flat_map(|v| v.to_le_bytes()));
    ri.resize(78, 0);
    // The resolution, pixels a metre (72 dpi; the placement gives the size).
    ri[10 + 40..10 + 48].copy_from_slice(&le(&[2835 * 1000; 2]));
    ri[10 + 52] = 64; // CorelDRAW drops the image without this
    let info = chunk(b"info", &flist(&[fld(1, &[u16s(&[16, 1]), le(&[size as i32; 2])].concat()), fld(4, &[0, 0, 0xff])]));
    // The one field of the data, and the end of the fields: without it CorelDRAW drops the image.
    let data = size + 6;
    // Large ones are put together in one go.
    let mut list = Vec::with_capacity(px.len() + 200);
    list.extend(b"LIST");
    list.extend((4 + info.len() as u32 + 8 + data + data % 2).to_le_bytes());
    list.extend(b"imag");
    list.extend(info);
    list.extend(b"data");
    list.extend(data.to_le_bytes());
    list.push(2);
    list.extend((size + 5).to_le_bytes());
    list.extend(ri);
    list.extend(px);
    list.push(0xff);
    list.resize(list.len() + data as usize % 2, 0);
    Some(list)
}

/// PNG pixels as (width, height, RGBA), through the PNG decoder Curvexa's renderer uses.
fn curvexa_trace_free_decode(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let pm = tiny_skia::Pixmap::decode_png(png).ok()?;
    let (w, h) = (pm.width(), pm.height());
    let rgba = pm.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    Some((w, h, rgba))
}

/// A fountain fill (type 2): settings (kind, screen, edge pad %, angle in
/// millionths of a degree, centre offsets in % with y up, steps, blend,
/// rate) and colours (index, position %), thinned to at most 100 stops.
fn fountain(t: &mut Tables, f: &curvexa_core::fountain::Fountain, b: kurbo::Rect) -> Vec<u8> {
    use curvexa_core::fountain::Kind;
    let mut f = f.clone();
    if f.edge_pad >= 1.0 {
        f.kind = [Kind::Radial, Kind::Conical, Kind::Square][(f.edge_pad as usize - 1).min(2)];
        f.edge_pad = f.edge_pad.fract();
    }
    let kind = match f.kind {
        Kind::Linear => 0,
        Kind::Radial => 1,
        Kind::Conical => 2,
        Kind::Square => 3,
    };
    // Placed by nearly the same rule as in CDR files of old.
    let plain = match crate::cdr_write::fill(&Fill::Fountain(Box::new(f.clone())), b) {
        Some(tracedraw_core::Fill::Fountain(g)) => tracedraw_cdr::by_rule(&g, tracedraw_core::Rect::new(0.0, 0.0, b.width(), b.height()), true),
        _ => unreachable!("a fountain stays one"),
    };
    let mut picked: Vec<(u16, u16)> = vec![];
    for s in &plain.stops {
        let (pos, c) = (s.pos, crate::cdr::color(s.color));
        let p = (pos.clamp(0.0, 1.0) * 100.0).round() as u16;
        if picked.last().is_some_and(|l| l.1 == p) {
            continue;
        }
        picked.push((t.color(c), p));
    }
    // Files list the colours of circles and squares from the rim inwards.
    if matches!(f.kind, Kind::Radial | Kind::Square) {
        picked = picked.iter().rev().map(|&(c, p)| (c, 100 - p)).collect();
    }
    let mut settings = u16s(&[kind, 1, (plain.edge_pad.clamp(0.0, 0.49) * 100.0).round() as u16]);
    settings.extend(le(&[(plain.angle * 1_000_000.0).round() as i32, (plain.offset.x * 50.0).round() as i32, (plain.offset.y * 50.0).round() as i32]));
    settings.extend(u16s(&[0, 3, 0, 50]));
    let mut colours = (picked.len() as u16).to_le_bytes().to_vec();
    for (c, p) in picked {
        colours.extend(u16s(&[c, p]));
    }
    let mut f = 2u16.to_le_bytes().to_vec();
    f.extend(flist(&[fld(1, &settings), fld(2, &colours)]));
    f
}

/// Where instructions are being written: straight on a page's layer, or in a procedure (the
/// contents of a clip). Both are named by their file offset, which transparency refers to.
#[derive(Clone, Copy)]
enum Home {
    Layer { page: u16, layer: u16, at: u32 },
    Procedure { number: u16, at: u32 },
}

/// Something with a number that attributes refer to: transparency (a chunk of its own, `plns`)
/// or a procedure, where its chunk is and what it refers to in turn.
enum Numbered {
    Plane(Vec<u8>),
    Procedure { at: u32, refs: Vec<Vec<u8>> },
}

/// Writes the instructions of a page.
struct Writer<'a> {
    ins: Vec<u8>,
    /// The file offset of the first instruction.
    start: usize,
    page_to_cmx: Affine,
    t: &'a mut Tables,
    rep: &'a mut Report,
    numbered: &'a mut Vec<Numbered>,
    images: &'a mut Images,
}

/// Where each image's list is in the file, and the images, by number.
#[derive(Default)]
struct Images {
    at: Vec<u32>,
    png: Vec<curvexa_core::Shape>,
}

impl Writer<'_> {
    fn at(&self) -> u32 {
        (self.start + self.ins.len()) as u32
    }

    fn to(&self, p: Point) -> (i32, i32) {
        let q = self.page_to_cmx * p;
        (q.x.round() as i32, q.y.round() as i32)
    }

    /// `r` as CMX stores boxes: left, top, right, bottom.
    fn corners(&self, r: kurbo::Rect) -> [i32; 4] {
        let (a, b) = (self.to(r.origin()), self.to(Point::new(r.x1, r.y1)));
        [a.0, a.1, b.0, b.1]
    }

    /// The transparency of `l`, drawn by the instruction about to be written.
    fn lens(&mut self, l: &Shape, home: Home, refs: &mut Vec<Vec<u8>>) -> Option<Vec<u8>> {
        if l.mask_pieces.is_some() {
            self.rep.note("pattern and texture transparency left out");
        }
        if l.opacity >= 1.0 && l.fade.is_none() && l.blend.is_normal() {
            return None;
        }
        let at = self.at();
        let mut plane = match home {
            Home::Layer { page, layer, at } => [u16s(&[9, page, layer]), at.to_le_bytes().to_vec()].concat(),
            Home::Procedure { number, at } => [u16s(&[4, 0xffff, number]), at.to_le_bytes().to_vec()].concat(),
        };
        plane.extend(at.to_le_bytes());
        plane.extend(le(&self.corners(l.bbox())));
        plane.extend(u16s(&[4, 18]));
        self.numbered.push(Numbered::Plane(chunk(b"plns", &plane)));
        refs.push([u16s(&[1, 0]), at.to_le_bytes().to_vec()].concat());
        let (number, map) = (self.numbered.len() as u16, self.page_to_cmx);
        Some(lens(self.t, l, number, &|p| {
            let q = map * p;
            (q.x.round() as i32, q.y.round() as i32)
        }))
    }

    /// Jumps over `skipped`, which is written at the file offset passed to it.
    fn embed(&mut self, skipped: impl FnOnce(&mut Self)) {
        let jump = self.ins.len();
        self.ins.extend(instr(111, &[fld(1, &[0; 4])]));
        skipped(self);
        let target = self.at();
        self.ins[jump + 7..jump + 11].copy_from_slice(&target.to_le_bytes());
    }

    /// Draws `leaves`, those with a clip beyond the first `depth` inside a clipping curve;
    /// returns how many instructions that took, as the file counts them.
    fn draw(&mut self, leaves: &[Shape], depth: usize, home: Home, refs: &mut Vec<Vec<u8>>) -> u32 {
        let (mut n, mut i) = (0, 0);
        while let Some(l) = leaves.get(i) {
            let Some(clip) = l.clip.get(depth) else {
                n += self.leaf(l, home, refs);
                i += 1;
                continue;
            };
            let run = &leaves[i..i + leaves[i..].iter().take_while(|k| k.clip.get(depth) == Some(clip)).count()];
            i += run.len();
            let frame = curvexa_core::close_subpaths(&clip.0);
            let r = kurbo::Shape::bounding_box(&frame);
            if frame.elements().is_empty() || r.area() == 0.0 {
                continue;
            }
            // A clip that is a plain rectangle round every piece takes nothing away.
            let whole = (kurbo::Shape::area(&frame).abs() - r.area()).abs() <= 1e-6 * r.area()
                && run.iter().all(|k| r.union(k.bbox().inflate(k.stroke.as_ref().map_or(0.0, |s| s.width / 2.0), k.stroke.as_ref().map_or(0.0, |s| s.width / 2.0))).area() - r.area() <= 1e-6 * r.area());
            let (pts, ty) = nodes(&frame, |p| self.to(p));
            if whole || pts.len() > u16::MAX as usize {
                if !whole {
                    self.rep.note("contents of clips too long for CMX written unclipped");
                }
                n += self.draw(run, depth + 1, home, refs);
                continue;
            }
            self.numbered.push(Numbered::Procedure { at: 0, refs: vec![] });
            let number = self.numbered.len() as u16;
            refs.push(u16s(&[2, 11, number]));
            // Mask 16: this curve is the frame of procedure `number`.
            let mut frame = vec![16u8];
            frame.extend(flist(&[fld(1, &[u16s(&[number]), vec![1]].concat())]));
            let bb = self.corners(r);
            self.ins.extend(curve(&frame, &pts, &ty, bb));
            n += 1;
            let inside = run.iter().map(|k| k.bbox()).reduce(|a, b| a.union(b)).unwrap_or(r);
            let bb = self.corners(inside);
            self.embed(|w| {
                let at = w.at();
                w.ins.extend(b"proc\0\0\0\0");
                let first = w.ins.len();
                w.ins.extend(instr(17, &[fld(1, &[le(&[0]), le(&bb), le(&[0]), u16s(&[1, 0, 0])].concat())]));
                w.ins.extend(instr(106, &[fld(1, &[0])]));
                let group = w.ins.len();
                w.ins.extend(instr(13, &[fld(1, &[le(&bb), u16s(&[0]), le(&[0, 0])].concat()), fld(2, &[vec![1], le(&bb)].concat())]));
                let mut inner = vec![];
                let count = w.draw(run, depth + 1, Home::Procedure { number, at }, &mut inner);
                w.ins.extend(instr(14, &[]));
                let after = w.at();
                w.ins.extend(instr(106, &[fld(1, &[0])]));
                let end = w.at();
                w.ins.extend(instr(18, &[]));
                // The counts and the ends, now that they are known.
                w.ins[group + 25..group + 29].copy_from_slice(&(count + 2).to_le_bytes());
                w.ins[group + 29..group + 33].copy_from_slice(&after.to_le_bytes());
                w.ins[first + 27..first + 31].copy_from_slice(&end.to_le_bytes());
                w.ins[first + 33..first + 37].copy_from_slice(&(count + 3).to_le_bytes());
                let size = (w.ins.len() - first) as u32;
                w.ins[first - 4..first].copy_from_slice(&size.to_le_bytes());
                w.numbered[number as usize - 1] = Numbered::Procedure { at, refs: inner };
            });
        }
        n
    }

    /// One piece, without its clips.
    fn leaf(&mut self, l: &Shape, home: Home, refs: &mut Vec<Vec<u8>>) -> u32 {
        if l.shadow.is_some() {
            return 0;
        }
        if let Geometry::Image { w, h, png } = &l.geometry {
            // A picture drawn before (a tile) is not written again.
            let known = self.images.png.iter().position(|k| matches!(&k.geometry, Geometry::Image { png: p, .. } if p == png));
            let data = match known {
                Some(_) => None,
                None => match image_data(png) {
                    Some(d) => Some(d),
                    None => {
                        self.rep.note("unreadable bitmaps left out");
                        return 0;
                    }
                },
            };
            // Image space: CMX units, y up from its bottom-left; to page points, then to the page's CMX space.
            let (wu, hu) = ((w / MM * UNITS).round() as i32, (h / MM * UNITS).round() as i32);
            let local = Affine::new([MM / UNITS, 0.0, 0.0, -MM / UNITS, 0.0, *h]);
            let m = (self.page_to_cmx * l.transform * local).as_coeffs();
            let mut g = le(&[0, hu, wu, 0, 0, hu, wu, 0]);
            g.extend(u16s(&[2]));
            for v in m {
                g.extend(v.to_le_bytes());
            }
            // With the image's number.
            g.extend(u16s(&[5, known.unwrap_or(self.images.at.len()) as u16 + 1, 0]));
            // Its box, as CorelDRAW opens every image with.
            let mut frame = u16s(&[3]);
            frame.extend(le(&self.corners(l.bbox())));
            self.ins.extend(instr(88, &[fld(1, &frame), fld(2, &u16s(&[2, 1]))]));
            let attrs = attrs(None, None, self.lens(l, home, refs));
            self.ins.extend(instr(69, &[fld(1, &attrs), fld(2, &g), fld(5, &[0])]));
            if let Some(data) = data {
                self.images.png.push(l.clone());
                self.embed(|w| {
                    let at = w.at();
                    w.images.at.push(at);
                    w.ins.extend(data);
                });
            }
            self.ins.extend(instr(89, &[]));
            // The jump does not count.
            return 3;
        }
        let fill = match &l.fill {
            Fill::None => None,
            Fill::Solid(c) => Some(solid(self.t, *c)),
            Fill::Linear { start, end, angle } => Some(fountain(self.t, &curvexa_core::fountain::Fountain::two(curvexa_core::fountain::Kind::Linear, *start, *end, *angle), l.bbox())),
            Fill::Fountain(f) => Some(fountain(self.t, f, l.bbox())),
            // Only fills too fine to draw are left as these.
            Fill::Pattern(p) => Some(solid(self.t, p.average())),
            Fill::Texture(x) => Some(solid(self.t, x.average())),
            Fill::Mesh(m) => Some(solid(self.t, m.average())),
        };
        // Curvexa fills a shape's open subpaths as if closed; CorelDRAW fills only closed ones.
        let whole = l.to_path();
        // Arrowheads become shapes of their own, and the line stops where they start.
        let (line, heads) = match &l.stroke {
            Some(st) if st.start_arrow.is_some() || st.end_arrow.is_some() => curvexa_core::outline::arrows(&whole, st),
            _ => (whole.clone(), vec![]),
        };
        let o = l.stroke.as_ref().map(|st| self.t.outline(st));
        let mut parts = vec![];
        if heads.is_empty() {
            parts.push((if fill.is_some() { curvexa_core::close_subpaths(&whole) } else { whole }, fill, o));
        } else {
            if fill.is_some() {
                parts.push((curvexa_core::close_subpaths(&whole), fill, None));
            }
            parts.push((line, None, o));
            let colour = l.stroke.as_ref().map(|st| solid(self.t, st.color));
            parts.extend(heads.into_iter().map(|h| (h, colour.clone(), None)));
        }
        let mut n = 0;
        for (path, fill, o) in parts {
            // Nothing to see: the back or front of a clip's frame.
            if path.elements().is_empty() || (fill.is_none() && o.is_none()) {
                continue;
            }
            let (pts, ty) = nodes(&path, |p| self.to(p));
            if pts.is_empty() || pts.len() > u16::MAX as usize {
                self.rep.note("curves too long for CMX left out");
                continue;
            }
            // The curve's own box (not its control points').
            let bb = self.corners(kurbo::Shape::bounding_box(&path));
            let lens = self.lens(l, home, refs);
            self.ins.extend(curve(&attrs(fill, o, lens), &pts, &ty, bb));
            n += 1;
        }
        n
    }
}

/// `rlst` as CorelDRAW 2018 writes it (one reference list).
const RLST: [u8; 8] = [1, 0, 2, 0, 9, 0, 1, 0];
/// `rscr` as CorelDRAW 2018 writes it in 32-bit files (one default screen).
const RSCR: [u8; 19] = [0x01, 0x00, 0x01, 0x10, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0xa5, 0xae, 0x02, 0x00, 0xff];

/// Instruction 127, the colour context CorelDRAW 2018 writes after begin
/// page: a u32 character count, the XML in UTF-16, then 1, 1, 1, 0.
fn color_context() -> Vec<u8> {
    let xml = "<?xml version=\"1.0\"?>\r\n<BUDIColorContext><ColorContext><ColorProfile id=\"Rgb\">sRGB IEC61966-2.1</ColorProfile><ColorProfile id=\"Cmyk\">U.S. Web Coated (SWOP) v2</ColorProfile><ColorProfile id=\"Grayscale\">Dot Gain 20%</ColorProfile><ColorModel>Rgb</ColorModel><RenderingIntent>RelativeColorimetric</RenderingIntent></ColorContext></BUDIColorContext>\r\n\0";
    let units: Vec<u16> = xml.encode_utf16().collect();
    let mut body = (units.len() as u32).to_le_bytes().to_vec();
    body.extend(u16s(&units));
    body.extend([1, 1, 1, 0]);
    let mut i = ((body.len() + 4) as u16).to_le_bytes().to_vec();
    i.extend(127i16.to_le_bytes());
    i.extend(body);
    i
}

/// A small white thumbnail (`DISP`: clipboard format 8, a 24-bit DIB).
fn disp() -> Vec<u8> {
    let (w, h) = (16u32, 16u32);
    let row = (w as usize * 3).div_ceil(4) * 4;
    let mut d = 8u32.to_le_bytes().to_vec();
    for v in [40u32, w, h] {
        d.extend(v.to_le_bytes());
    }
    d.extend(1u16.to_le_bytes());
    d.extend(24u16.to_le_bytes());
    for v in [0u32, (row * h as usize) as u32, 2835, 2835, 0, 0] {
        d.extend(v.to_le_bytes());
    }
    d.extend(vec![255u8; row * h as usize]);
    chunk(b"DISP", &d)
}

/// Builds the file chunk by chunk, knowing where each lands.
struct File {
    bytes: Vec<u8>,
}

impl File {
    /// Appends a chunk; returns the file offset of its tag.
    fn push(&mut self, c: &[u8]) -> u32 {
        let at = self.bytes.len() as u32;
        self.bytes.extend_from_slice(c);
        at
    }
}

/// The document as a CMX file, laid out as CorelDRAW 2018 writes 32-bit CMX:
/// `cont`, `DISP`, the pages, the tables, `LIST indx` (`ixlr` per page,
/// `ixtl`, `ixpg`, `ixmr`) and `LIST INFO`, with `cont` and the indexes
/// holding the file offsets.
pub fn export(doc: &Document) -> (Vec<u8>, Report) {
    let mut t = Tables::default();
    let mut rep = Report::default();
    // RIFF header (filled in last), then cont (patched last), then the thumbnail.
    let mut f = File { bytes: b"RIFF\0\0\0\0CMX1".to_vec() };
    let cont_at = f.push(&cont()) as usize;
    let disp_at = f.push(&disp());
    let mut page_at = vec![];
    let mut images = Images::default();
    let mut numbered: Vec<Numbered> = vec![];
    let mut page_bbox = [0i32; 4];
    let mut page_count = 0u16;
    // Layer names per page, for the layer indexes.
    // Each page's layers: the name, and where its instruction is in the file.
    let mut layer_names: Vec<Vec<(String, u32, Vec<Vec<u8>>)>> = vec![];
    for (pi, _) in doc.pages.iter().enumerate() {
        // Master layers are drawn on every page, as the other exporters do.
        let mut page = curvexa_core::library::composed(doc, pi);
        for _ in 0..crate::lenses_to_groups(&mut page) {
            rep.note("lenses written as what they show");
        }
        let (wmm, hmm) = (page.width / MM, page.height / MM);
        let page_to_cmx = Affine::new([UNITS / MM, 0.0, 0.0, -UNITS / MM, -wmm / 2.0 * UNITS, hmm / 2.0 * UNITS]);
        let to = move |p: Point| {
            let q = page_to_cmx * p;
            (q.x.round() as i32, q.y.round() as i32)
        };
        let (w, h) = ((wmm * UNITS).round() as i32, (hmm * UNITS).round() as i32);
        // The extent of what the page draws (CorelDRAW's begin page and cont hold this, not the page size).
        let drawn = page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).filter(|s| !s.hidden).map(|s| s.bbox()).reduce(|a, b| a.union(b));
        let bbox = match drawn {
            Some(r) => {
                let (a, b) = (to(Point::new(r.x0, r.y0)), to(Point::new(r.x1, r.y1)));
                [a.0, a.1, b.0, b.1]
            }
            None => [-w / 2, h / 2, w / 2, -h / 2],
        };
        if pi == 0 {
            page_bbox = bbox;
        }
        let this_at = f.bytes.len();
        let data_start = this_at + 8;
        let mut ins: Vec<u8> = vec![];
        let mut count = 0u16;
        let mut f1 = u16s(&[(pi + 1) as u16]);
        f1.extend([0; 4]);
        f1.extend(le(&bbox));
        f1.extend(le(&[0])); // end-page offset, patched below
        f1.extend(u16s(&[1, 0, 0])); // 1, instruction count (patched), 0
        ins.extend(instr(9, &[fld(1, &f1), fld(2, &u16s(&[1])), fld(3, &[0]), fld(4, &le(&[w, h]))]));
        ins.extend(color_context());
        count += 1;
        let mut names = vec![];
        for (li, layer) in page.layers.iter().enumerate() {
            if !layer.visible {
                rep.note("hidden layers left out");
                continue;
            }
            names.push((layer.name.clone(), (data_start + ins.len()) as u32, vec![]));
            let ascii: String = layer.name.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
            let mut f1 = u16s(&[names.len() as u16, 1]);
            f1.extend([0; 4]);
            f1.extend(le(&[0])); // the layer's instruction count, patched below
            f1.extend((ascii.len() as u16).to_le_bytes());
            f1.extend(ascii.as_bytes());
            let units: Vec<u16> = layer.name.encode_utf16().collect();
            let mut f4 = (units.len() as u32).to_le_bytes().to_vec();
            f4.extend(u16s(&units));
            let layer_at = ins.len();
            ins.extend(instr(11, &[fld(1, &f1), fld(2, &u16s(&[1])), fld(3, &[0]), fld(4, &f4)]));
            count += 1;
            let _ = li;
            // Limitation: objects are written ungrouped.
            let leaves: Vec<Shape> = layer.shapes.iter().filter(|s| !s.hidden).flat_map(|s| plain_fills(s, &mut rep).leaves()).collect();
            let mut w = Writer { ins, start: data_start, page_to_cmx, t: &mut t, rep: &mut rep, numbered: &mut numbered, images: &mut images };
            let home = Home::Layer { page: (pi + 1) as u16, layer: names.len() as u16, at: (data_start + layer_at) as u32 };
            let mut in_layer = w.draw(&leaves, 0, home, &mut names.last_mut().unwrap().2);
            ins = w.ins;
            ins.extend(instr(12, &[]));
            // The layer's begin and end are counted too.
            in_layer += 2;
            // Field 1's data starts 7 bytes in (4 instruction + 3 field header); the count at +8.
            ins[layer_at + 7 + 8..layer_at + 7 + 12].copy_from_slice(&in_layer.to_le_bytes());
            count = count.saturating_add(in_layer as u16);
        }
        let end_at = (data_start + ins.len()) as u32;
        ins.extend(instr(10, &[]));
        // The count leaves out the begin-page instruction itself.
        ins[7 + 22..7 + 26].copy_from_slice(&end_at.to_le_bytes());
        ins[7 + 28..7 + 30].copy_from_slice(&count.to_le_bytes());
        if pi == 0 {
            page_count = count;
        }
        // (Not by `chunk`: pages can be large.)
        page_at.push(f.push(b"page"));
        f.push(&(ins.len() as u32).to_le_bytes());
        f.bytes.reserve_exact(ins.len() + 4096);
        f.push(&ins);
        f.bytes.resize(f.bytes.len() + ins.len() % 2, 0);
        layer_names.push(names);
    }
    // Tables (CorelDRAW leaves out the outline tables when nothing has an outline).
    let rlst_at = f.push(&chunk(b"rlst", &RLST));
    // What each layer and each procedure refers to, then the transparencies.
    let list = |f: &mut File, refs: &[Vec<u8>]| match refs.len() {
        0 => u32::MAX,
        n => f.push(&chunk(b"rlst", &[u16s(&[n as u16]), refs.concat()].concat())),
    };
    let layer_refs: Vec<Vec<u32>> = layer_names.iter().map(|p| p.iter().map(|l| list(&mut f, &l.2)).collect()).collect();
    // Each number's own list and its place.
    let mut places: Vec<[u32; 2]> = numbered.iter().map(|n| match n {
        Numbered::Plane(_) => [u32::MAX; 2],
        Numbered::Procedure { at, refs } => [list(&mut f, refs), *at],
    }).collect();
    for (n, place) in numbered.iter().zip(&mut places) {
        if let Numbered::Plane(c) = n {
            place[1] = f.push(c);
        }
    }
    let mut ids: Vec<(u16, u32)> = vec![];
    for (id, c) in t.chunks() {
        ids.push((id, f.push(&c)));
    }
    ids.push((0x12, f.push(&chunk(b"rscr", &RSCR))));
    // The index list: its LIST header, then each index; offsets are of the chunk tags.
    let mut idx: Vec<u8> = vec![];
    let list_at = f.bytes.len() + 12;
    let mut ixlr_at = vec![];
    for (names, refs) in layer_names.iter().zip(&layer_refs) {
        let mut d = (names.len() as u16).to_le_bytes().to_vec();
        for (i, ((n, at, _), refs)) in names.iter().zip(refs).enumerate() {
            let ascii: String = n.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
            d.extend(((i + 1) as u16).to_le_bytes());
            d.extend(15u16.to_le_bytes());
            d.extend(at.to_le_bytes());
            d.extend((ascii.len() as u16).to_le_bytes());
            d.extend(ascii.as_bytes());
            d.extend(refs.to_le_bytes());
        }
        ixlr_at.push((list_at + idx.len()) as u32);
        idx.extend(chunk(b"ixlr", &d));
    }
    let ixtl_at = (list_at + idx.len()) as u32;
    let mut d = u16s(&[1, 4, 3]);
    d.extend(ixlr_at.first().copied().unwrap_or(0).to_le_bytes());
    idx.extend(chunk(b"ixtl", &d));
    let ixpg_at = (list_at + idx.len()) as u32;
    let mut d = u16s(&[page_at.len() as u16, 16]);
    for (p, l) in page_at.iter().zip(&ixlr_at) {
        d.extend(p.to_le_bytes());
        d.extend(l.to_le_bytes());
        d.extend((-1i32).to_le_bytes());
        d.extend(rlst_at.to_le_bytes());
    }
    idx.extend(chunk(b"ixpg", &d));
    let mut all = vec![(2u16, ixpg_at), (3, ixtl_at)];
    if !places.is_empty() {
        all.push((4, (list_at + idx.len()) as u32));
        let mut d = u16s(&[places.len() as u16]);
        for [refs, at] in &places {
            d.extend([u16s(&[8]), refs.to_le_bytes().to_vec(), at.to_le_bytes().to_vec()].concat());
        }
        idx.extend(chunk(b"ixpc", &d));
    }
    // The images; CorelDRAW leaves them empty without this.
    if !images.at.is_empty() {
        all.push((8, (list_at + idx.len()) as u32));
        let mut d = u16s(&[images.at.len() as u16]);
        for at in &images.at {
            d.extend(6u16.to_le_bytes());
            d.extend(at.to_le_bytes());
            d.extend(0x11u16.to_le_bytes());
        }
        idx.extend(chunk(b"ixef", &d));
    }
    let ixmr_at = (list_at + idx.len()) as u32;
    all.push((1, ixmr_at));
    all.extend(ids);
    all.sort_by_key(|r| r.0);
    let mut d = u16s(&[1, 0x19, all.len() as u16]);
    for (id, at) in &all {
        d.extend(id.to_le_bytes());
        d.extend(at.to_le_bytes());
    }
    idx.extend(chunk(b"ixmr", &d));
    let mut l = b"indx".to_vec();
    l.extend(idx);
    f.push(&chunk(b"LIST", &l));
    let mut info = b"INFO".to_vec();
    info.extend([chunk(b"IKEY", &[0; 32]), chunk(b"ICMT", &[0; 32])].concat());
    let info_at = f.push(&chunk(b"LIST", &info));
    // cont: offsets of the master index, INFO and the thumbnail; the first page's box and instruction count.
    let c = cont_at + 8;
    f.bytes[c + 84..c + 88].copy_from_slice(&ixmr_at.to_le_bytes());
    f.bytes[c + 88..c + 92].copy_from_slice(&info_at.to_le_bytes());
    f.bytes[c + 92..c + 96].copy_from_slice(&disp_at.to_le_bytes());
    for (k, v) in page_bbox.iter().enumerate() {
        f.bytes[c + 96 + k * 4..c + 100 + k * 4].copy_from_slice(&v.to_le_bytes());
    }
    f.bytes[c + 112..c + 116].copy_from_slice(&(page_count as u32).to_le_bytes());
    let size = (f.bytes.len() - 8) as u32;
    f.bytes[4..8].copy_from_slice(&size.to_le_bytes());
    (f.bytes, rep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Command, Engine, Stroke};

    #[test]
    fn gradients_round_trip() {
        // Limitation: slanted lines end short of the corners in CMX files, so the middle counts.
        // Squares as wide as a rectangle go out as pictures.
        for f in crate::cdr_write::tests::gradients(false).into_iter().filter(|f| f.kind != curvexa_core::fountain::Kind::Square) {
            let e = crate::cdr_write::tests::gradient_error(&f, 0.6, |d| crate::cdr::import(&export(d).0).unwrap().0);
            assert!(e < 0.06, "off by {e:.3}: {f:?}");
        }
    }

    /// Clips in clips, transparency, fades, merge modes and a lens look the same after a round trip.
    #[test]
    fn clips_and_transparency_round_trip() {
        let c = |r, g, b| Fill::Solid(Color::Rgb { r, g, b });
        let shape = |g: Geometry, x: f64, y: f64, f: Fill| {
            let mut s = Shape::new(g, Affine::translate((x, y)));
            (s.fill, s.stroke) = (f, None);
            s
        };
        let rect = |w, h| Geometry::Rect { w, h, radius: 0.0 };
        let oval = |rx, ry| Geometry::Path(curvexa_core::close_subpaths(&kurbo::Shape::to_path(&kurbo::Ellipse::new((0.0, 0.0), (rx, ry), 0.0), 0.01)));
        let clip = |frame: Shape, contents| shape(Geometry::Clip { frame: Box::new(frame), contents }, 0.0, 0.0, Fill::None);
        let inner = clip(shape(oval(40.0, 20.0), 60.0, 40.0, c(0.1, 0.6, 0.3)), vec![shape(rect(40.0, 30.0), 20.0, 10.0, c(0.9, 0.1, 0.1))]);
        let mut veil = shape(rect(30.0, 60.0), 70.0, 10.0, c(0.1, 0.2, 0.8));
        veil.opacity = 0.5;
        let nested = clip(shape(rect(70.0, 40.0), 30.0, 25.0, c(0.9, 0.9, 0.9)), vec![inner, veil]);
        let mut fade = shape(rect(60.0, 40.0), 130.0, 20.0, c(0.1, 0.2, 0.8));
        fade.fade = Some(curvexa_core::Fade { radial: false, angle: 0.0, start: 1.0, end: 0.0 });
        let mut mixed = shape(oval(25.0, 25.0), 60.0, 90.0, c(1.0, 0.8, 0.0));
        mixed.blend = curvexa_core::Blend::Multiply;
        let mut lens = shape(oval(20.0, 20.0), 150.0, 90.0, Fill::None);
        lens.lens = Some(curvexa_core::lens::Lens::Invert);
        let mut doc = Document::new(200.0, 130.0);
        doc.pages[0].layers[0].shapes = [shape(rect(180.0, 14.0), 10.0, 85.0, c(0.1, 0.6, 0.3)), nested, fade, mixed, lens].into_iter().enumerate().map(|(i, s)| Shape { id: i as u64 + 1, ..s }).collect();
        let look = |d: &Document| curvexa_render::render_page(d, 0, 72.0).unwrap();
        let want = look(&doc);
        for (name, back) in [("CMX", crate::cdr::import(&export(&doc).0).unwrap().0), ("CDR", crate::cdr::import(&crate::cdr_write::export(&doc, 20).0).unwrap().0)] {
            let got = look(&back);
            // The page may come back a rounding error wider, and so a pixel.
            let differs = |x, y| {
                let (a, b) = (want.pixel(x, y).unwrap(), got.pixel(x, y).unwrap());
                a.red().abs_diff(b.red()).max(a.green().abs_diff(b.green())).max(a.blue().abs_diff(b.blue())) > 40
            };
            let off = (0..200 * 130).filter(|i| differs(i % 200, i / 200)).count() as f64 / (200.0 * 130.0);
            assert!(off < 0.01, "{name}: {:.1} % of the picture differs", off * 100.0);
        }
    }

    /// What CorelDRAW needs to show a file's pictures and what comes after a long curve.
    #[test]
    fn files_corel_can_read() {
        let mut doc = Document::new(300.0, 300.0);
        for i in 0..3u64 {
            // The third is the second again, and is not stored twice.
            let png = tiny_skia::Pixmap::new(3, 2 + i.min(1) as u32).unwrap().encode_png().unwrap();
            let mut s = Shape::new(Geometry::Image { w: 30.0, h: 20.0, png: png.into() }, Affine::translate((40.0 * i as f64, 10.0)));
            (s.id, s.stroke) = (i + 1, None);
            doc.pages[0].layers[0].shapes.push(s);
        }
        let mut long = BezPath::new();
        long.move_to((0.0, 0.0));
        (0..5000).for_each(|i| long.line_to((i as f64 * 0.05, (i % 7) as f64)));
        let mut s = Shape::new(Geometry::Path(long), Affine::translate((10.0, 100.0)));
        s.stroke = Some(Stroke { dash: vec![0.0, 2.0], cap: Cap::Round, end_arrow: Some(curvexa_core::Arrow::standard(0.5)), ..Stroke::solid(Color::BLACK, 2.0) });
        doc.pages[0].layers[0].shapes.push(s);
        let bytes = export(&doc).0;
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let find = |tag: &[u8]| bytes.windows(4).position(|w| w == tag).unwrap();
        let (images, layers, list) = (find(b"ixef") + 8, find(b"ixlr") + 8, find(b"ixmr") + 8);
        assert_eq!(bytes[images..images + 2], [2, 0]);
        for k in 0..2 {
            let at = u32_at(images + 4 + 8 * k);
            assert_eq!(&bytes[at..at + 4], b"LIST");
            assert_eq!(&bytes[at + 8..at + 12], b"imag");
        }
        assert_eq!(bytes[u32_at(layers + 6) + 2..][..2], [11, 0], "the layer's own instruction");
        assert!((0..bytes[list + 4] as usize).any(|k| bytes[list + 6 + 6 * k] == 8 && u32_at(list + 8 + 6 * k) == images - 8));
        // The long line's size does not fit a signed number, so it takes the long form.
        assert!(bytes.windows(8).any(|w| w[..2] == [0xff, 0xff] && w[6..] == [67, 0]));
        let back = crate::cdr::import(&bytes).unwrap().0;
        let shapes = &back.pages[0].layers[0].shapes;
        assert_eq!(shapes.len(), 5, "three pictures, the line and its arrowhead");
        assert_eq!(shapes[3].stroke.as_ref().unwrap().dash, [0.0, 2.0]);
    }

    #[test]
    fn curves_of_many_nodes_survive() {
        let mut p = BezPath::new();
        p.move_to((100.0, 100.0));
        (1..9000).for_each(|i| p.line_to((100.0 + (i % 90) as f64, 100.0 + (i / 90) as f64)));
        let mut doc = Document::default();
        doc.pages[0].layers[0].shapes = vec![Shape::new(Geometry::Path(p), Affine::IDENTITY)];
        let (back, report) = crate::cdr::import(&export(&doc).0).unwrap();
        assert!(report.approximations.is_empty(), "{report:?}");
        assert_eq!(back.pages[0].layers[0].shapes[0].to_path().elements().len(), 9000);
    }

    #[test]
    fn dashes_survive() {
        let mut e = Engine::new(Document::new(300.0, 300.0));
        let dashes = [vec![], vec![4.0, 2.0], vec![8.0, 2.0, 1.0, 2.0]];
        for (i, d) in dashes.iter().enumerate() {
            let mut r = Shape::new(Geometry::Rect { w: 100.0, h: 50.0, radius: 0.0 }, Affine::translate((50.0, 20.0 + 80.0 * i as f64)));
            r.stroke = Some(curvexa_core::Stroke { dash: d.clone(), ..curvexa_core::Stroke::solid(Color::BLACK, 2.0) });
            e.apply(Command::AddShape { page: 0, layer: 0, shape: r }).unwrap();
        }
        let (doc, _) = crate::cdr::import(&export(&e.doc).0).unwrap();
        let got: Vec<Vec<f64>> = doc.pages[0].layers.iter().flat_map(|l| &l.shapes).flat_map(|s| s.leaves()).filter_map(|s| s.stroke).map(|s| s.dash).collect();
        assert_eq!(got, dashes);
    }

    #[test]
    fn round_trips_through_the_cmx_reader() {
        let mut e = Engine::new(Document::new(595.0, 842.0));
        let mut r = Shape::new(Geometry::Rect { w: 100.0, h: 50.0, radius: 0.0 }, Affine::translate((50.0, 60.0)));
        r.fill = Fill::Solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
        r.stroke = Some(Stroke::solid(Color::BLACK, 2.0));
        e.apply(Command::AddShape { page: 0, layer: 0, shape: r }).unwrap();
        // An ellipse drawn as an unclosed curve: still written closed, so CorelDRAW fills it.
        let open: BezPath = kurbo::Shape::path_elements(&kurbo::Ellipse::new((0.0, 0.0), (40.0, 20.0), 0.0), 0.1).filter(|e| !matches!(e, PathEl::ClosePath)).collect();
        let mut c = Shape::new(Geometry::Path(open), Affine::translate((300.0, 400.0)));
        (c.fill, c.stroke) = (Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }), None);
        let mut g = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((400.0, 50.0)));
        g.fill = Fill::Fountain(Box::new(curvexa_core::fountain::Fountain::two(curvexa_core::fountain::Kind::Radial, Color::BLACK, Color::cmyk(0.0, 0.0, 1.0, 0.0), 30.0)));
        e.apply(Command::AddShape { page: 0, layer: 0, shape: g }).unwrap();
        e.apply(Command::AddShape { page: 0, layer: 0, shape: c }).unwrap();
        // A 2 x 1 px bitmap (red, blue), 20 x 10 pt at (100, 300).
        let mut px = tiny_skia::Pixmap::new(2, 1).unwrap();
        px.pixels_mut()[0] = tiny_skia::PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        px.pixels_mut()[1] = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
        let mut img = Shape::new(Geometry::Image { w: 20.0, h: 10.0, png: px.encode_png().unwrap().into() }, Affine::translate((100.0, 300.0)));
        img.stroke = None;
        e.apply(Command::AddShape { page: 0, layer: 0, shape: img }).unwrap();
        e.apply(Command::AddPage { width: 300.0, height: 200.0 }).unwrap();
        let (bytes, _) = export(&e.doc);
        let (back, _) = crate::cdr::import(&bytes).expect("reads back");
        assert_eq!(back.pages.len(), 2);
        assert!((back.pages[0].width - 595.0).abs() < 0.1 && (back.pages[0].height - 842.0).abs() < 0.1);
        let shapes: Vec<&Shape> = back.pages[0].layers.iter().flat_map(|l| &l.shapes).collect();
        assert_eq!(shapes.len(), 4);
        match &shapes[1].fill {
            Fill::Fountain(f) => assert!(matches!(f.kind, curvexa_core::fountain::Kind::Radial) && f.stops.len() == 2 && f.stops[1].color == Color::cmyk(0.0, 0.0, 1.0, 0.0)),
            other => panic!("{other:?}"),
        }
        let ib = shapes[3].bbox();
        assert!(matches!(shapes[3].geometry, Geometry::Image { .. }));
        assert!((ib.x0 - 100.0).abs() < 0.5 && (ib.y0 - 300.0).abs() < 0.5 && (ib.width() - 20.0).abs() < 0.5 && (ib.height() - 10.0).abs() < 0.5, "{ib:?}");
        let b = shapes[0].bbox();
        assert!((b.x0 - 50.0).abs() < 0.5 && (b.y0 - 60.0).abs() < 0.5 && (b.width() - 100.0).abs() < 0.5, "{b:?}");
        assert_eq!(shapes[0].fill, Fill::Solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)));
        let st = shapes[0].stroke.as_ref().expect("outline");
        assert!((st.width - 2.0).abs() < 0.05, "{}", st.width);
        let e2 = shapes[2].bbox();
        assert!((e2.center().x - 300.0).abs() < 0.5 && (e2.width() - 80.0).abs() < 0.5, "{e2:?}");
        assert!(matches!(shapes[2].fill, Fill::Solid(Color::Rgb { b, .. }) if b > 0.99));
        assert!(shapes[2].stroke.is_none());
        assert!(shapes[2].to_path().elements().iter().any(|e| matches!(e, PathEl::ClosePath)), "filled curves are written closed");
    }
}
