//! Windows metafile import: EMF (enhanced) and WMF (16-bit, with or without
//! the placeable header). Lines, polygons, Béziers, rectangles, ellipses,
//! paths, pens, brushes, mapping modes, world transforms and text.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Color, Document, Fill, Geometry, Shape, Stroke, text};
use kurbo::{Affine, BezPath, Point, Shape as _};
use std::collections::BTreeMap;

const MM: f64 = 72.0 / 25.4;

#[derive(Default, Debug)]
pub struct Report {
    pub objects: usize,
    /// Record kind -> how many were left out.
    pub skipped: BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("Metafile: {} objects", self.objects);
        for (k, n) in &self.skipped {
            s.push_str(&format!("; {n} {k} left out"));
        }
        s
    }
}

#[derive(Clone, Copy, Debug)]
enum Obj {
    Pen { width: f64, color: Color, none: bool },
    Brush { color: Color, none: bool },
    Font { height: f64 },
}

#[derive(Clone)]
struct State {
    pen: (f64, Color, bool),
    brush: (Color, bool),
    font: f64,
    text_color: Color,
    even_odd: bool,
    map_mode: u32,
    win_org: Point,
    win_ext: (f64, f64),
    vp_org: Point,
    vp_ext: (f64, f64),
    world: Affine,
    cur: Point,
}

impl State {
    fn new() -> State {
        State {
            pen: (1.0, Color::BLACK, false),
            brush: (Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }, false),
            font: 12.0,
            text_color: Color::BLACK,
            even_odd: true,
            map_mode: 1,
            win_org: Point::ZERO,
            win_ext: (1.0, 1.0),
            vp_org: Point::ZERO,
            vp_ext: (1.0, 1.0),
            world: Affine::IDENTITY,
            cur: Point::ZERO,
        }
    }
}

fn rgb(c: u32) -> Color {
    let b = |s: u32| ((c >> s) & 0xFF) as f64 / 255.0;
    Color::Rgb { r: b(0), g: b(8), b: b(16) }
}

struct Reader<'a> {
    b: &'a [u8],
}

impl Reader<'_> {
    fn u16(&self, at: usize) -> u16 {
        self.b.get(at..at + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
    }
    fn i16(&self, at: usize) -> i16 {
        self.u16(at) as i16
    }
    fn u32(&self, at: usize) -> u32 {
        self.b.get(at..at + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&self, at: usize) -> i32 {
        self.u32(at) as i32
    }
    fn f32(&self, at: usize) -> f64 {
        f32::from_bits(self.u32(at)) as f64
    }
}

/// Collects the drawing: logical coordinates go to page points through the
/// current mapping.
struct Out {
    shapes: Vec<Shape>,
    /// Logical (world) units to page points, outside the window/viewport mapping.
    device_to_pt: Affine,
    report: Report,
}

impl Out {
    fn to_page(&self, st: &State) -> Affine {
        let (sx, sy) = match st.map_mode {
            // Anisotropic / isotropic: window to viewport.
            7 | 8 => (st.vp_ext.0 / st.win_ext.0, st.vp_ext.1 / st.win_ext.1),
            _ => (1.0, 1.0),
        };
        let logical = Affine::translate(st.vp_org.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-st.win_org.to_vec2());
        // Fixed physical modes: logical units are a set size, y up.
        let physical = match st.map_mode {
            2 => Some(0.1 * MM),
            3 => Some(0.01 * MM),
            4 => Some(0.254 * MM),
            5 => Some(0.0254 * MM),
            6 => Some(72.0 / 1440.0),
            _ => None,
        };
        match physical {
            Some(u) => Affine::scale_non_uniform(u, -u) * Affine::translate(-st.win_org.to_vec2()) * st.world,
            None => self.device_to_pt * logical * st.world,
        }
    }

    fn emit(&mut self, st: &State, path: BezPath, fill: bool, stroke: bool) {
        if path.elements().len() < 2 {
            return;
        }
        let m = self.to_page(st);
        let page = m * path;
        let mut s = Shape::new(Geometry::Path(page), Affine::IDENTITY);
        s.even_odd = st.even_odd;
        s.fill = if fill && !st.brush.1 { Fill::Solid(st.brush.0) } else { Fill::None };
        let scale = m.determinant().abs().sqrt();
        s.stroke = (stroke && !st.pen.2).then(|| Stroke::solid(st.pen.1, if st.pen.0 <= 1.0 { 0.0 } else { st.pen.0 * scale }));
        if s.fill == Fill::None && s.stroke.is_none() {
            return;
        }
        self.shapes.push(s);
        self.report.objects += 1;
    }

    fn text(&mut self, st: &State, at: Point, s: String) {
        if s.trim().is_empty() {
            return;
        }
        let m = self.to_page(st);
        let size = (st.font.abs() * m.determinant().abs().sqrt()).max(1.0);
        // Metafile text is placed by its top-left corner (TA_TOP, the default).
        let p = m * at + kurbo::Vec2::new(0.0, size * 0.85);
        let geometry = Geometry::Text { text: s, font: "Arial".into(), size, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() };
        let mut t = Shape::new(geometry, Affine::translate(p.to_vec2()));
        (t.fill, t.stroke) = (Fill::Solid(st.text_color), None);
        self.shapes.push(t);
        self.report.objects += 1;
    }

    /// A device-independent bitmap (`header` = BITMAPINFO, `bits` = pixel rows) drawn
    /// into the logical rectangle at `dest` (origin, size), from source pixels `src` (x, y, w, h).
    fn bitmap(&mut self, st: &State, header: &[u8], bits: &[u8], dest: (Point, (f64, f64)), src: (i32, i32, i32, i32)) {
        let Some((w, h, rgba)) = decode_dib(header, bits) else { return self.skip("unreadable bitmaps".into()) };
        // The part of the bitmap the record copies.
        let (sx, sy) = (src.0.clamp(0, w as i32) as u32, src.1.clamp(0, h as i32) as u32);
        let (sw, sh) = (if src.2 > 0 { src.2 as u32 } else { w }.min(w - sx), if src.3 > 0 { src.3 as u32 } else { h }.min(h - sy));
        if sw == 0 || sh == 0 {
            return;
        }
        let mut part = Vec::with_capacity(sw as usize * sh as usize * 4);
        for y in sy..sy + sh {
            let row = ((y * w + sx) * 4) as usize;
            part.extend_from_slice(&rgba[row..row + (sw * 4) as usize]);
        }
        let Some(png) = crate::psd::png(sw, sh, &part) else { return };
        let (o, (cw, ch)) = dest;
        // A negative size mirrors the picture.
        let local = Affine::translate(o.to_vec2()) * Affine::scale_non_uniform(cw.signum(), ch.signum());
        let mut s = Shape::new(Geometry::Image { w: cw.abs(), h: ch.abs(), png: png.into() }, self.to_page(st) * local);
        s.stroke = None;
        self.shapes.push(s);
        self.report.objects += 1;
    }

    fn skip(&mut self, what: String) {
        *self.report.skipped.entry(what).or_default() += 1;
    }
}

fn poly(points: &[Point], close: bool) -> BezPath {
    let mut p = BezPath::new();
    if let Some(&first) = points.first() {
        p.move_to(first);
        points[1..].iter().for_each(|&q| p.line_to(q));
        if close {
            p.close_path();
        }
    }
    p
}

/// Points for a Bézier record: start, then (c1, c2, end) triples.
fn bezier(points: &[Point], from: Option<Point>, p: &mut BezPath) {
    let (start, rest) = match from {
        Some(f) => (f, points),
        None => match points.split_first() {
            Some((s, r)) => (*s, r),
            None => return,
        },
    };
    if p.elements().is_empty() {
        p.move_to(start);
    }
    for c in rest.chunks_exact(3) {
        p.curve_to(c[0], c[1], c[2]);
    }
}

fn stock(i: u32, st: &mut State) {
    let grey = |v: f64| Color::Rgb { r: v, g: v, b: v };
    match i & 0x7FFF_FFFF {
        0 => st.brush = (grey(1.0), false),
        1 => st.brush = (grey(0.75), false),
        2 => st.brush = (grey(0.5), false),
        3 => st.brush = (grey(0.25), false),
        4 => st.brush = (grey(0.0), false),
        5 => st.brush.1 = true,
        6 => st.pen = (1.0, grey(1.0), false),
        7 => st.pen = (1.0, grey(0.0), false),
        8 => st.pen.2 = true,
        _ => {}
    }
}

fn select(o: Obj, st: &mut State) {
    match o {
        Obj::Pen { width, color, none } => st.pen = (width, color, none),
        Obj::Brush { color, none } => st.brush = (color, none),
        Obj::Font { height } => st.font = height,
    }
}

fn utf16(r: &Reader, at: usize, n: usize) -> String {
    String::from_utf16_lossy(&(0..n.min(r.b.len())).map(|i| r.u16(at + 2 * i)).collect::<Vec<_>>())
}

fn import_emf(b: &[u8]) -> Result<(Vec<Shape>, Report), String> {
    let r = Reader { b };
    if r.u32(0) != 1 || r.u32(40) != 0x464D_4520 {
        return Err("not an EMF file".into());
    }
    // Frame (0.01 mm) and the reference device's size in pixels and millimetres.
    let (fx0, fy0) = (r.i32(24) as f64, r.i32(28) as f64);
    let (dev_px, dev_py, dev_mx, dev_my) = (r.i32(72) as f64, r.i32(76) as f64, r.i32(80) as f64, r.i32(84) as f64);
    // The size in micrometres (newer headers) is exact; whole millimetres are not.
    let (um_x, um_y) = (r.i32(100) as f64, r.i32(104) as f64);
    let px_mm = if r.u32(4) >= 108 && um_x > 0.0 && um_y > 0.0 { (um_x / 1000.0 / dev_px.max(1.0), um_y / 1000.0 / dev_py.max(1.0)) } else { (dev_mx / dev_px.max(1.0), dev_my / dev_py.max(1.0)) };
    // A screen as reference device: Windows draws in 96-dpi logical pixels while the header
    // gives the monitor's physical size, so the header's resolution is not the drawing's.
    // Limitation: screen-referenced files are taken as 96 dpi; a high-dpi recording comes in at the wrong size.
    let dpi = 25.4 / px_mm.0.max(1e-9);
    let px_mm = if (50.0..170.0).contains(&dpi) { (25.4 / 96.0, 25.4 / 96.0) } else { px_mm };
    let device_to_pt = Affine::translate((-fx0 / 100.0 * MM, -fy0 / 100.0 * MM)) * Affine::scale_non_uniform(px_mm.0 * MM, px_mm.1 * MM);
    let mut out = Out { shapes: vec![], device_to_pt, report: Report::default() };
    let mut st = State::new();
    let mut saved: Vec<State> = vec![];
    let mut objects: BTreeMap<u32, Obj> = BTreeMap::new();
    let mut path: Option<BezPath> = None;
    let mut at = 0usize;
    while at + 8 <= b.len() {
        let (kind, size) = (r.u32(at), r.u32(at + 4) as usize);
        if size < 8 || at + size > b.len() {
            break;
        }
        let d = at + 8;
        let pt32 = |i: usize| Point::new(r.i32(i) as f64, r.i32(i + 4) as f64);
        let pt16 = |i: usize| Point::new(r.i16(i) as f64, r.i16(i + 2) as f64);
        // A drawing goes into the open path (between BEGINPATH and ENDPATH), or straight out.
        let draw = |p: BezPath, fill: bool, st: &State, path: &mut Option<BezPath>, out: &mut Out| match path {
            Some(acc) => p.iter().for_each(|e| acc.push(e)),
            None => out.emit(st, p, fill, true),
        };
        match kind {
            14 => break,
            9 => st.win_ext = (r.i32(d) as f64, r.i32(d + 4) as f64),
            10 => st.win_org = pt32(d),
            11 => st.vp_ext = (r.i32(d) as f64, r.i32(d + 4) as f64),
            12 => st.vp_org = pt32(d),
            17 => st.map_mode = r.u32(d),
            19 => st.even_odd = r.u32(d) == 1,
            24 => st.text_color = rgb(r.u32(d)),
            27 => st.cur = pt32(d),
            33 => saved.push(st.clone()),
            34 => {
                if let Some(s) = saved.pop() {
                    st = s;
                }
            }
            35 | 36 => {
                let m = Affine::new([r.f32(d), r.f32(d + 4), r.f32(d + 8), r.f32(d + 12), r.f32(d + 16), r.f32(d + 20)]);
                st.world = match (kind, r.u32(d + 24)) {
                    (35, _) | (36, 4) => m,
                    (36, 1) => Affine::IDENTITY,
                    (36, 2) => st.world * m,
                    (36, 3) => m * st.world,
                    _ => st.world,
                };
            }
            37 => {
                let i = r.u32(d);
                if i & 0x8000_0000 != 0 {
                    stock(i, &mut st);
                } else if let Some(o) = objects.get(&i) {
                    select(*o, &mut st);
                }
            }
            38 => {
                let style = r.u32(d + 4);
                objects.insert(r.u32(d), Obj::Pen { width: r.i32(d + 8) as f64, color: rgb(r.u32(d + 16)), none: style & 0xF == 5 });
            }
            95 => {
                let style = r.u32(d + 20);
                objects.insert(r.u32(d), Obj::Pen { width: r.u32(d + 24) as f64, color: rgb(r.u32(d + 32)), none: style & 0xF == 5 });
            }
            39 => objects.insert(r.u32(d), Obj::Brush { color: rgb(r.u32(d + 8)), none: r.u32(d + 4) == 1 }).map_or((), |_| ()),
            82 => objects.insert(r.u32(d), Obj::Font { height: r.i32(d + 4) as f64 }).map_or((), |_| ()),
            40 => drop(objects.remove(&r.u32(d))),
            54 => {
                let p = pt32(d);
                match &mut path {
                    Some(acc) => {
                        if acc.elements().is_empty() {
                            acc.move_to(st.cur);
                        }
                        acc.line_to(p);
                    }
                    None => out.emit(&st, poly(&[st.cur, p], false), false, true),
                }
                st.cur = p;
            }
            2..=6 | 85..=89 => {
                let wide = kind < 85;
                let n = r.u32(d + 16) as usize;
                let first = d + 20;
                let pts: Vec<Point> = (0..n.min(r.b.len())).map(|i| if wide { pt32(first + i * 8) } else { pt16(first + i * 4) }).collect();
                let k = if wide { kind } else { kind - 83 };
                let p = match k {
                    2 => {
                        let mut p = BezPath::new();
                        bezier(&pts, None, &mut p);
                        p
                    }
                    3 => poly(&pts, true),
                    4 => poly(&pts, false),
                    5 => {
                        let mut p = BezPath::new();
                        bezier(&pts, Some(st.cur), &mut p);
                        p
                    }
                    _ => poly(&[&[st.cur][..], &pts].concat(), false),
                };
                if matches!(k, 5 | 6) {
                    st.cur = *pts.last().unwrap_or(&st.cur);
                    match &mut path {
                        // Inside a path the figure continues from the current point.
                        Some(acc) => {
                            if acc.elements().is_empty() {
                                acc.move_to(p.elements().first().and_then(|e| e.end_point()).unwrap_or(st.cur));
                            }
                            p.iter().skip(1).for_each(|e| acc.push(e));
                        }
                        None => out.emit(&st, p, false, true),
                    }
                } else {
                    draw(p, k == 3, &st, &mut path, &mut out);
                }
            }
            7 | 8 | 90 | 91 => {
                let wide = kind < 90;
                let (polys, count) = (r.u32(d + 16) as usize, r.u32(d + 20) as usize);
                let counts: Vec<usize> = (0..polys.min(r.b.len())).map(|i| r.u32(d + 24 + i * 4) as usize).collect();
                let mut at_pt = d + 24 + polys * 4;
                let mut all = BezPath::new();
                let closed = matches!(kind, 8 | 91);
                for c in counts {
                    let pts: Vec<Point> = (0..c.min(r.b.len())).map(|i| if wide { pt32(at_pt + i * 8) } else { pt16(at_pt + i * 4) }).collect();
                    at_pt += c * if wide { 8 } else { 4 };
                    poly(&pts, closed).iter().for_each(|e| all.push(e));
                }
                let _ = count;
                draw(all, closed, &st, &mut path, &mut out);
            }
            42 | 43 | 44 => {
                let rect = kurbo::Rect::new(r.i32(d) as f64, r.i32(d + 4) as f64, r.i32(d + 8) as f64, r.i32(d + 12) as f64);
                let p = match kind {
                    42 => kurbo::Ellipse::from_rect(rect).to_path(0.1),
                    43 => rect.to_path(0.1),
                    _ => kurbo::RoundedRect::from_rect(rect, (r.i32(d + 16) as f64 / 2.0).min(r.i32(d + 20) as f64 / 2.0)).to_path(0.1),
                };
                draw(p, true, &st, &mut path, &mut out);
            }
            59 => path = Some(BezPath::new()),
            61 => {
                if let Some(acc) = &mut path {
                    acc.close_path();
                }
            }
            60 => {}
            62..=64 => {
                if let Some(p) = path.take() {
                    out.emit(&st, p, kind != 64, kind != 62);
                }
            }
            84 => {
                // EXTTEXTOUTW: reference point, then the string's length and offset (from the record start).
                let reference = pt32(d + 28);
                let (n, off) = (r.u32(d + 36) as usize, r.u32(d + 40) as usize);
                let s = utf16(&r, at + off, n);
                out.text(&st, reference, s);
            }
            1 | 70 | 21 | 22 | 25 | 18 | 20 => {}
            // Bitmaps: STRETCHDIBITS, BITBLT, STRETCHBLT, SETDIBITSTODEVICE. Offsets count from the record start.
            81 | 76 | 77 | 80 => {
                let (dest, src, (bmi, bits)) = match kind {
                    81 => ((pt32(d + 16), (r.i32(d + 64) as f64, r.i32(d + 68) as f64)), (r.i32(d + 24), r.i32(d + 28), r.i32(d + 32), r.i32(d + 36)), (d + 40, d + 48)),
                    80 => ((pt32(d + 16), (r.i32(d + 32) as f64, r.i32(d + 36) as f64)), (r.i32(d + 24), r.i32(d + 28), r.i32(d + 32), r.i32(d + 36)), (d + 40, d + 48)),
                    76 => ((pt32(d + 16), (r.i32(d + 24) as f64, r.i32(d + 28) as f64)), (r.i32(d + 36), r.i32(d + 40), r.i32(d + 24), r.i32(d + 28)), (d + 76, d + 84)),
                    _ => ((pt32(d + 16), (r.i32(d + 24) as f64, r.i32(d + 28) as f64)), (r.i32(d + 36), r.i32(d + 40), r.i32(d + 92), r.i32(d + 96)), (d + 76, d + 84)),
                };
                let (ob, cb, obits, cbits) = (r.u32(bmi) as usize, r.u32(bmi + 4) as usize, r.u32(bits) as usize, r.u32(bits + 4) as usize);
                let dib = (cb > 0).then(|| (b.get(at + ob..at + ob + cb), b.get(at + obits..at + obits + cbits)));
                match dib {
                    Some((Some(h), Some(px))) => out.bitmap(&st, h, px, dest, src),
                    // No bitmap: a pattern or colour fill of the area (BITBLT with only a raster operation).
                    _ => {}
                }
            }
            _ => {}
        }
        at += size;
    }
    Ok((out.shapes, out.report))
}

fn import_wmf(b: &[u8]) -> Result<(Vec<Shape>, Report), String> {
    let r = Reader { b };
    let mut at = 0usize;
    let mut st = State::new();
    let device_to_pt = if r.u32(0) == 0x9AC6_CDD7 {
        // Placeable header: the picture's box and how many units make an inch. The
        // window is mapped onto that box.
        let inch = r.u16(14).max(1) as f64;
        let (l, t, rr, bb) = (r.i16(6) as f64, r.i16(8) as f64, r.i16(10) as f64, r.i16(12) as f64);
        (st.map_mode, st.win_org, st.vp_org) = (8, Point::new(l, t), Point::new(l, t));
        (st.win_ext, st.vp_ext) = (((rr - l).max(1.0), (bb - t).max(1.0)), ((rr - l).max(1.0), (bb - t).max(1.0)));
        at = 22;
        Affine::scale(72.0 / inch) * Affine::translate((-l, -t))
    } else {
        // No header: screen pixels at 96 dpi.
        Affine::scale(72.0 / 96.0)
    };
    if r.u16(at) > 2 || r.u16(at + 2) != 9 {
        return Err("not a WMF file".into());
    }
    at += 18;
    let mut out = Out { shapes: vec![], device_to_pt, report: Report::default() };
    let mut table: Vec<Option<Obj>> = vec![];
    let add = |table: &mut Vec<Option<Obj>>, o: Obj| match table.iter().position(Option::is_none) {
        Some(i) => table[i] = Some(o),
        None => table.push(Some(o)),
    };
    // A placeable header sets the viewport; otherwise SetViewportExt does, if anything.
    let mut vp_set = r.u32(0) == 0x9AC6_CDD7;
    let mut saved: Vec<State> = vec![];
    while at + 6 <= b.len() {
        let size = r.u32(at) as usize * 2;
        let f = r.u16(at + 4);
        if size < 6 || at + size > b.len() || f == 0 {
            break;
        }
        let d = at + 6;
        // WMF stores parameters last-first: (y, x).
        let pt = |i: usize| Point::new(r.i16(i + 2) as f64, r.i16(i) as f64);
        match f {
            0x020B => st.win_org = pt(d),
            0x020C => {
                st.win_ext = (r.i16(d + 2) as f64, r.i16(d) as f64);
                // Without a viewport of its own (a picture cached by an OLE object), the window maps 1:1.
                if !vp_set {
                    st.vp_ext = st.win_ext;
                }
            }
            0x020E => {
                st.vp_ext = (r.i16(d + 2) as f64, r.i16(d) as f64);
                vp_set = true;
            }
            0x020D => st.vp_org = pt(d),
            0x0103 => st.map_mode = r.u16(d) as u32,
            0x0106 => st.even_odd = r.u16(d) == 1,
            0x0209 => st.text_color = rgb(r.u32(d)),
            0x001E => saved.push(st.clone()),
            0x0127 => {
                if let Some(s) = saved.pop() {
                    st = s;
                }
            }
            0x0214 => st.cur = pt(d),
            0x0213 => {
                let p = pt(d);
                out.emit(&st, poly(&[st.cur, p], false), false, true);
                st.cur = p;
            }
            0x02FA => add(&mut table, Obj::Pen { width: r.i16(d + 2) as f64, color: rgb(r.u32(d + 6)), none: r.u16(d) & 0xF == 5 }),
            0x02FC => add(&mut table, Obj::Brush { color: rgb(r.u32(d + 2)), none: r.u16(d) == 1 }),
            0x02FB => add(&mut table, Obj::Font { height: r.i16(d) as f64 }),
            0x01F9 | 0x00F7 | 0x0142 | 0x06FF => add(&mut table, Obj::Brush { color: st.brush.0, none: st.brush.1 }),
            0x012D => {
                if let Some(Some(o)) = table.get(r.u16(d) as usize) {
                    select(*o, &mut st);
                }
            }
            0x01F0 => {
                if let Some(slot) = table.get_mut(r.u16(d) as usize) {
                    *slot = None;
                }
            }
            0x0324 | 0x0325 => {
                let n = r.i16(d) as usize;
                let pts: Vec<Point> = (0..n.min(r.b.len())).map(|i| Point::new(r.i16(d + 2 + i * 4) as f64, r.i16(d + 4 + i * 4) as f64)).collect();
                out.emit(&st, poly(&pts, f == 0x0324), f == 0x0324, true);
            }
            0x0538 => {
                let polys = r.u16(d) as usize;
                let counts: Vec<usize> = (0..polys.min(r.b.len())).map(|i| r.u16(d + 2 + i * 2) as usize).collect();
                let mut p_at = d + 2 + polys * 2;
                let mut all = BezPath::new();
                for c in counts {
                    let pts: Vec<Point> = (0..c.min(r.b.len())).map(|i| Point::new(r.i16(p_at + i * 4) as f64, r.i16(p_at + 2 + i * 4) as f64)).collect();
                    p_at += c * 4;
                    poly(&pts, true).iter().for_each(|e| all.push(e));
                }
                out.emit(&st, all, true, true);
            }
            0x041B | 0x0418 | 0x061C => {
                let o = if f == 0x061C { 4 } else { 0 };
                // bottom, right, top, left
                let rect = kurbo::Rect::new(r.i16(d + o + 6) as f64, r.i16(d + o + 4) as f64, r.i16(d + o + 2) as f64, r.i16(d + o) as f64);
                let p = match f {
                    0x0418 => kurbo::Ellipse::from_rect(rect).to_path(0.1),
                    0x041B => rect.to_path(0.1),
                    _ => kurbo::RoundedRect::from_rect(rect, (r.i16(d + 2) as f64 / 2.0).abs().min(r.i16(d) as f64 / 2.0).abs()).to_path(0.1),
                };
                out.emit(&st, p, true, true);
            }
            0x0521 => {
                let n = r.u16(d) as usize;
                let s: String = b[d + 2..(d + 2 + n).min(b.len())].iter().map(|&c| c as char).collect();
                let q = d + 2 + n + (n & 1);
                out.text(&st, Point::new(r.i16(q + 2) as f64, r.i16(q) as f64), s);
            }
            0x0A32 => {
                let at_pt = Point::new(r.i16(d + 2) as f64, r.i16(d) as f64);
                let (n, opts) = (r.u16(d + 4) as usize, r.u16(d + 6));
                let s0 = d + 8 + if opts & 0x0006 != 0 { 8 } else { 0 };
                let s: String = b[s0..(s0 + n).min(b.len())].iter().map(|&c| c as char).collect();
                out.text(&st, at_pt, s);
            }
            // Bitmaps: STRETCHDIB, DIBSTRETCHBLT, DIBBITBLT. Parameters run last-first; the DIB follows them.
            0x0F43 | 0x0B41 | 0x0940 => {
                let i16 = |o: usize| r.i16(d + o) as i32;
                let (dest, src, dib_at) = match f {
                    0x0F43 => ((Point::new(i16(20) as f64, i16(18) as f64), (i16(16) as f64, i16(14) as f64)), (i16(12), i16(10), i16(8), i16(6)), d + 22),
                    0x0B41 => ((Point::new(i16(18) as f64, i16(16) as f64), (i16(14) as f64, i16(12) as f64)), (i16(10), i16(8), i16(6), i16(4)), d + 20),
                    _ => ((Point::new(i16(14) as f64, i16(12) as f64), (i16(10) as f64, i16(8) as f64)), (i16(6), i16(4), i16(10), i16(8)), d + 16),
                };
                let end = (at + size).min(b.len());
                if dib_at + 40 <= end {
                    let hsize = r.u32(dib_at) as usize;
                    let colours = dib_palette_len(&b[dib_at..end]);
                    let split = (dib_at + hsize + colours * 4).min(end);
                    out.bitmap(&st, &b[dib_at..split], &b[split..end], dest, src);
                }
            }
            _ => {}
        }
        at += size;
    }
    Ok((out.shapes, out.report))
}

/// Reads an EMF or WMF file into a one-page document sized to the drawing.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<(Document, Report), String> {
    let (shapes, report) = if bytes.len() > 44 && u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) == 0x464D_4520 { import_emf(bytes)? } else { import_wmf(bytes)? };
    if shapes.is_empty() {
        return Err("the metafile has nothing this program can read".into());
    }
    let bb = shapes.iter().map(Shape::bbox).reduce(|a, b| a.union(b)).unwrap();
    // A little room for outlines past the edge.
    let mut doc = Document::new(bb.x1.max(10.0) + 4.0, bb.y1.max(10.0) + 4.0);
    for (i, mut s) in shapes.into_iter().enumerate() {
        s.id = i as u64 + 1;
        doc.pages[0].layers[0].shapes.push(s);
    }
    doc.next_id = doc.pages[0].layers[0].shapes.len() as u64 + 1;
    Ok((doc, report))
}

/// How many palette entries follow a BITMAPINFOHEADER.
fn dib_palette_len(h: &[u8]) -> usize {
    let r = Reader { b: h };
    let (bpp, used) = (r.u16(14) as usize, r.u32(32) as usize);
    let masks = if r.u32(16) == 3 && r.u32(0) == 40 { 3 } else { 0 };
    masks + if used > 0 { used } else if bpp <= 8 { 1 << bpp } else { 0 }
}

/// Decodes an uncompressed DIB (1, 4, 8, 16, 24 or 32 bits a pixel) to
/// straight RGBA, top row first.
// Limitation: RLE-compressed and JPEG/PNG-in-DIB bitmaps are skipped.
fn decode_dib(header: &[u8], bits: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let r = Reader { b: header };
    let hsize = r.u32(0) as usize;
    if hsize < 40 {
        return None;
    }
    let (w, hh, bpp, comp) = (r.i32(4), r.i32(8), r.u16(14) as u32, r.u32(16));
    if w <= 0 || hh == 0 || !(comp == 0 || comp == 3) {
        return None;
    }
    let (w, h, top_down) = (w as u32, hh.unsigned_abs(), hh < 0);
    // More pixels than any real picture: a damaged size.
    if w as u64 * h as u64 > 1 << 28 || bpp > 32 {
        return None;
    }
    let pal_at = hsize + if comp == 3 && hsize == 40 { 12 } else { 0 };
    let pal = |i: usize| -> [u8; 4] {
        let o = pal_at + i * 4;
        header.get(o..o + 3).map_or([0, 0, 0, 255], |c| [c[2], c[1], c[0], 255])
    };
    let stride = ((w * bpp).div_ceil(32) * 4) as usize;
    if bits.len() < stride * (h as usize - 1) + ((w * bpp).div_ceil(8) as usize) {
        return None;
    }
    let mut out = vec![0u8; (w * h * 4) as usize];
    let mut alpha_seen = false;
    for y in 0..h {
        let row = &bits[stride * (if top_down { y } else { h - 1 - y }) as usize..];
        for x in 0..w as usize {
            let p = match bpp {
                1 => pal(((row[x / 8] >> (7 - x % 8)) & 1) as usize),
                4 => pal(((row[x / 2] >> if x % 2 == 0 { 4 } else { 0 }) & 0xF) as usize),
                8 => pal(row[x] as usize),
                16 => {
                    let v = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
                    let c = |s: u32| (((v >> s) & 0x1F) as u32 * 255 / 31) as u8;
                    [c(10), c(5), c(0), 255]
                }
                24 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3], 255],
                32 => {
                    alpha_seen |= row[x * 4 + 3] != 0;
                    [row[x * 4 + 2], row[x * 4 + 1], row[x * 4], row[x * 4 + 3]]
                }
                _ => return None,
            };
            let o = ((y * w + x as u32) * 4) as usize;
            out[o..o + 4].copy_from_slice(&p);
        }
    }
    // 32-bit bitmaps with an empty alpha byte are opaque.
    if bpp == 32 && !alpha_seen {
        out.chunks_mut(4).for_each(|p| p[3] = 255);
    }
    Some((w, h, out))
}
#[cfg(test)]
pub mod tests {
    use super::*;

    /// A WMF built record by record: placeable header (1440 units an inch), a red
    /// brush, a rectangle 1 inch square at (1, 1) inch, and a polyline.
    pub fn wmf() -> Vec<u8> {
        let mut b = vec![];
        let w16 = |b: &mut Vec<u8>, v: i16| b.extend(v.to_le_bytes());
        b.extend(0x9AC6_CDD7u32.to_le_bytes());
        w16(&mut b, 0);
        for v in [0i16, 0, 4320, 4320, 1440] {
            w16(&mut b, v);
        }
        b.extend(0u32.to_le_bytes());
        w16(&mut b, 0);
        // Header.
        for v in [1i16, 9, 0x300] {
            w16(&mut b, v);
        }
        b.extend(0u32.to_le_bytes());
        w16(&mut b, 1);
        b.extend(0u32.to_le_bytes());
        w16(&mut b, 0);
        let rec = |b: &mut Vec<u8>, f: u16, params: &[i16]| {
            b.extend(((3 + params.len()) as u32).to_le_bytes());
            b.extend(f.to_le_bytes());
            params.iter().for_each(|p| b.extend(p.to_le_bytes()));
        };
        rec(&mut b, 0x020C, &[4320, 4320]);
        // CREATEBRUSHINDIRECT: style solid, colour 0x0000FF (red), hatch.
        rec(&mut b, 0x02FC, &[0, 0xFF, 0, 0]);
        rec(&mut b, 0x012D, &[0]);
        // RECTANGLE: bottom, right, top, left.
        rec(&mut b, 0x041B, &[2880, 2880, 1440, 1440]);
        rec(&mut b, 0x0325, &[2, 0, 0, 720, 720]);
        // DIBSTRETCHBLT: a 2 × 1 px 24-bit bitmap (blue, green) stretched over (0, 3000)-(1440, 3720).
        let mut dib: Vec<i16> = vec![];
        let mut bytes: Vec<u8> = vec![];
        bytes.extend(40u32.to_le_bytes());
        bytes.extend(2i32.to_le_bytes());
        bytes.extend(1i32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(24u16.to_le_bytes());
        bytes.extend([0u8; 24]);
        bytes.extend([255, 0, 0, 0, 255, 0, 0, 0]);
        for c in bytes.chunks(2) {
            dib.push(i16::from_le_bytes([c[0], c[1]]));
        }
        let mut params = vec![0x0020i16, 0x00CC, 1, 2, 0, 0, 720, 1440, 3000, 0];
        params.extend(dib);
        rec(&mut b, 0x0B41, &params);
        rec(&mut b, 0, &[]);
        b
    }

    #[test]
    fn headerless_wmf_maps_its_window_one_to_one() {
        // The same records without the placeable header, in anisotropic mode with no viewport
        // (as OLE objects cache their pictures): window units are 96 dpi pixels.
        let full = wmf();
        let mut b = full[22..].to_vec();
        let rec = |b: &mut Vec<u8>, f: u16, params: &[i16]| {
            let mut r = vec![];
            r.extend(((3 + params.len()) as u32).to_le_bytes());
            r.extend(f.to_le_bytes());
            params.iter().for_each(|p| r.extend(p.to_le_bytes()));
            b.splice(18..18, r);
        };
        rec(&mut b, 0x0103, &[8]);
        let (doc, _) = import(&b).unwrap();
        let r = doc.pages[0].layers[0].shapes[0].bbox();
        assert!((r.x0 - 1440.0 * 0.75).abs() < 1.0 && (r.width() - 1440.0 * 0.75).abs() < 1.0, "{r:?}");
    }

    #[test]
    fn reads_a_wmf() {
        let (doc, report) = import(&wmf()).unwrap();
        assert_eq!(report.objects, 3);
        let s = &doc.pages[0].layers[0].shapes;
        let b = s[0].bbox();
        assert!((b.x0 - 72.0).abs() < 1e-6 && (b.width() - 72.0).abs() < 1e-6, "{b:?}");
        assert_eq!(s[0].fill, Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }));
        assert!(matches!(s[1].fill, Fill::None) && s[1].stroke.is_some());
        // The bitmap: 1 × 0.5 inch at (0, 3000/1440) inch.
        let img = s[2].bbox();
        assert!((img.width() - 72.0).abs() < 1e-6 && (img.height() - 36.0).abs() < 1e-6 && (img.y0 - 150.0).abs() < 1e-6, "{img:?}");
        let Geometry::Image { png, .. } = &s[2].geometry else { panic!() };
        let pm = tiny_skia::Pixmap::decode_png(png).unwrap();
        assert_eq!((pm.width(), pm.pixel(0, 0).unwrap().blue(), pm.pixel(1, 0).unwrap().green()), (2, 255, 255));
    }

    /// An EMF that Windows itself wrote (GDI+ via PowerShell, see tests/data/README).
    #[test]
    fn reads_an_emf_made_by_windows() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/shapes.emf")).unwrap();
        let (doc, report) = import(&bytes).unwrap();
        let shapes = &doc.pages[0].layers[0].shapes;
        assert!(report.objects >= 4, "{}", report.summary());
        // The 40 × 20 mm blue rectangle drawn at (10, 10) mm.
        let blue = shapes.iter().find(|s| matches!(s.fill, Fill::Solid(Color::Rgb { b, r, .. }) if b > 0.9 && r < 0.1)).expect("blue rectangle");
        let bb = blue.bbox();
        assert!((bb.width() - 40.0 * MM).abs() < 1.5 && (bb.height() - 20.0 * MM).abs() < 1.5, "{bb:?}");
        assert!(shapes.iter().any(|s| matches!(&s.geometry, Geometry::Text { text, .. } if text.contains("Meteorite"))), "text comes in");
    }

    /// A picture drawn by GDI+ (40 × 20 mm at (10, 10) mm): it arrives as one bitmap, left blue, right red.
    #[test]
    fn reads_bitmaps_from_an_emf() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/picture.emf")).unwrap();
        let (doc, _) = import(&bytes).unwrap();
        let s = &doc.pages[0].layers[0].shapes[0];
        let b = s.bbox();
        assert!((b.width() - 40.0 * MM).abs() < 1.5 && (b.x0 - 10.0 * MM).abs() < 1.5, "{b:?}");
        let Geometry::Image { png, .. } = &s.geometry else { panic!() };
        let pm = tiny_skia::Pixmap::decode_png(png).unwrap();
        let (l, r) = (pm.pixel(0, 5).unwrap(), pm.pixel(pm.width() - 1, 5).unwrap());
        assert!(l.blue() > 200 && r.red() > 200, "{l:?} {r:?}");
    }
}
