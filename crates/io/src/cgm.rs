//! Computer Graphics Metafile import (binary CGM, ISO 8632-3): polylines,
//! polygons and polygon sets, rectangles, circles, ellipses, arcs, Béziers and
//! text, with line, fill and edge attributes, colour tables, precisions and
//! metric or abstract scaling. One picture per page.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Color, Document, Fill, Geometry, Layer, Page, Shape, Stroke, text};
use kurbo::{Affine, Arc, BezPath, Point, Shape as _, Vec2};
use std::collections::BTreeMap;

const MM: f64 = 72.0 / 25.4;

#[derive(Default, Debug)]
pub struct Report {
    pub pictures: usize,
    pub objects: usize,
    pub skipped: BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("CGM: {} pictures, {} objects", self.pictures, self.objects);
        for (k, n) in &self.skipped {
            s.push_str(&format!("; {n} {k} left out"));
        }
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Real {
    Fixed(u32, u32),
    Float(u32),
}

#[derive(Clone)]
struct State {
    vdc_real: bool,
    int_prec: u32,
    vdc_int: u32,
    real: Real,
    vdc_real_prec: Real,
    index_prec: u32,
    colour_prec: u32,
    colour_index_prec: u32,
    direct: bool,
    /// Colour value extent: black and white levels.
    cmin: [f64; 3],
    cmax: [f64; 3],
    table: Vec<[f64; 3]>,
    extent: (Point, Point),
    metric: Option<f64>,
    line_width_abs: bool,
    edge_width_abs: bool,
    line: (Color, f64, bool),
    fill: (Color, i64),
    edge: (Color, f64, bool),
    text_colour: Color,
    char_height: f64,
}

impl Default for State {
    fn default() -> Self {
        let mut table = vec![[1.0, 1.0, 1.0], [0.0, 0.0, 0.0]];
        table.resize(256, [0.0, 0.0, 0.0]);
        State {
            vdc_real: false,
            int_prec: 16,
            vdc_int: 16,
            real: Real::Fixed(16, 16),
            vdc_real_prec: Real::Fixed(16, 16),
            index_prec: 16,
            colour_prec: 8,
            colour_index_prec: 8,
            direct: false,
            cmin: [0.0; 3],
            cmax: [255.0; 3],
            table,
            extent: (Point::ZERO, Point::new(32767.0, 32767.0)),
            metric: None,
            line_width_abs: false,
            edge_width_abs: false,
            line: (Color::BLACK, 1.0, true),
            fill: (Color::BLACK, 0),
            edge: (Color::BLACK, 1.0, false),
            text_colour: Color::BLACK,
            char_height: 0.0,
        }
    }
}

/// Reads a command's parameters.
struct Params<'a> {
    b: &'a [u8],
    at: usize,
}

impl Params<'_> {
    fn left(&self) -> usize {
        self.b.len().saturating_sub(self.at)
    }
    fn uint(&mut self, bits: u32) -> u64 {
        let n = (bits / 8) as usize;
        let mut v = 0u64;
        for i in 0..n {
            v = (v << 8) | *self.b.get(self.at + i).unwrap_or(&0) as u64;
        }
        self.at += n;
        v
    }
    fn int(&mut self, bits: u32) -> i64 {
        let v = self.uint(bits);
        let shift = 64 - bits;
        ((v << shift) as i64) >> shift
    }
    fn real(&mut self, r: Real) -> f64 {
        match r {
            Real::Fixed(w, f) => {
                let whole = self.int(w) as f64;
                let frac = self.uint(f) as f64 / 2f64.powi(f as i32);
                whole + frac
            }
            Real::Float(64) => f64::from_bits(self.uint(64)),
            Real::Float(_) => f32::from_bits(self.uint(32) as u32) as f64,
        }
    }
    fn vdc(&mut self, st: &State) -> f64 {
        if st.vdc_real { self.real(st.vdc_real_prec) } else { self.int(st.vdc_int) as f64 }
    }
    fn point(&mut self, st: &State) -> Point {
        let x = self.vdc(st);
        Point::new(x, self.vdc(st))
    }
    fn points(&mut self, st: &State) -> Vec<Point> {
        let mut v = vec![];
        let size = if st.vdc_real { real_bits(st.vdc_real_prec) / 4 } else { st.vdc_int as usize / 4 };
        while self.left() >= size.max(1) {
            v.push(self.point(st));
        }
        v
    }
    fn colour(&mut self, st: &State) -> Color {
        if st.direct {
            let mut c = [0.0; 3];
            for (i, v) in c.iter_mut().enumerate() {
                let raw = self.uint(st.colour_prec) as f64;
                *v = ((raw - st.cmin[i]) / (st.cmax[i] - st.cmin[i]).max(1e-9)).clamp(0.0, 1.0);
            }
            Color::Rgb { r: c[0], g: c[1], b: c[2] }
        } else {
            let i = self.uint(st.colour_index_prec) as usize;
            let c = st.table.get(i).copied().unwrap_or([0.0; 3]);
            Color::Rgb { r: c[0], g: c[1], b: c[2] }
        }
    }
    fn string(&mut self) -> String {
        let mut n = self.uint(8) as usize;
        if n == 255 {
            n = (self.uint(16) & 0x7FFF) as usize;
        }
        let s = self.b.get(self.at..(self.at + n).min(self.b.len())).unwrap_or(&[]);
        self.at += n;
        s.iter().map(|&c| c as char).collect()
    }
}

fn real_bits(r: Real) -> usize {
    match r {
        Real::Fixed(w, f) => (w + f) as usize,
        Real::Float(b) => b as usize,
    }
}

fn real_prec(p: &mut Params, st: &State) -> Real {
    let form = p.int(st.int_prec);
    let (a, b) = (p.int(st.int_prec) as u32, p.int(st.int_prec) as u32);
    if form == 0 { Real::Float(if a > 9 { 64 } else { 32 }) } else { Real::Fixed(a, b) }
}

struct Out {
    shapes: Vec<Shape>,
    report: Report,
}

impl Out {
    fn width(st: &State, w: f64, abs: bool) -> f64 {
        // Scaled widths are multiples of a nominal width, 1/1000 of the picture.
        if abs { w } else { w * (st.extent.1 - st.extent.0).hypot() / 1000.0 / std::f64::consts::SQRT_2 }
    }

    fn draw(&mut self, st: &State, path: BezPath, area: bool) {
        let mut s = Shape::new(Geometry::Path(path), Affine::IDENTITY);
        if area {
            // Interior style: 0 hollow, 1 solid, 4 empty; patterns and hatches come in solid.
            s.fill = if matches!(st.fill.1, 1..=3) { Fill::Solid(st.fill.0) } else { Fill::None };
            s.stroke = if st.edge.2 || st.fill.1 == 0 { Some(Stroke::solid(if st.edge.2 { st.edge.0 } else { st.fill.0 }, Self::width(st, st.edge.1, st.edge_width_abs))) } else { None };
        } else {
            s.fill = Fill::None;
            s.stroke = Some(Stroke::solid(st.line.0, Self::width(st, st.line.1, st.line_width_abs)));
        }
        if s.fill == Fill::None && s.stroke.is_none() {
            return;
        }
        self.shapes.push(s);
        self.report.objects += 1;
    }
}

fn poly(pts: &[Point], close: bool) -> BezPath {
    let mut p = BezPath::new();
    if let Some(&f) = pts.first() {
        p.move_to(f);
        pts[1..].iter().for_each(|&q| p.line_to(q));
        if close {
            p.close_path();
        }
    }
    p
}

/// Reads a binary CGM into a document, one page per picture.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<(Document, Report), String> {
    let mut st = State::default();
    let mut defaults = st.clone();
    let mut out = Out { shapes: vec![], report: Report::default() };
    let mut pages: Vec<(State, Vec<Shape>)> = vec![];
    let mut at = 0usize;
    let mut started = false;
    let be16 = |at: usize| bytes.get(at..at + 2).map_or(0, |s| u16::from_be_bytes([s[0], s[1]]));
    while at + 2 <= bytes.len() {
        let head = be16(at);
        let (class, id) = (head >> 12, (head >> 5) & 0x7F);
        let mut len = (head & 0x1F) as usize;
        at += 2;
        let mut data = vec![];
        if len == 31 {
            // Long form, possibly in several partitions.
            loop {
                let w = be16(at);
                let (more, n) = (w & 0x8000 != 0, (w & 0x7FFF) as usize);
                at += 2;
                data.extend_from_slice(bytes.get(at..at + n).ok_or("the CGM file is cut short")?);
                at += n + (n & 1);
                if !more {
                    break;
                }
            }
            len = data.len();
        } else {
            data.extend_from_slice(bytes.get(at..at + len).ok_or("the CGM file is cut short")?);
            at += len + (len & 1);
        }
        let _ = len;
        if !started {
            if (class, id) != (0, 1) {
                return Err("not a binary CGM file".into());
            }
            started = true;
        }
        let mut p = Params { b: &data, at: 0 };
        match (class, id) {
            (0, 2) => break,
            (0, 3) => {
                st = defaults.clone();
                out.shapes.clear();
            }
            (0, 5) => {
                pages.push((st.clone(), std::mem::take(&mut out.shapes)));
                out.report.pictures += 1;
            }
            (1, 3) => st.vdc_real = p.int(16) == 1,
            (1, 4) => st.int_prec = p.int(st.int_prec) as u32,
            (1, 5) => st.real = real_prec(&mut p, &st),
            (1, 6) => st.index_prec = p.int(st.int_prec) as u32,
            (1, 7) => st.colour_prec = p.int(st.int_prec) as u32,
            (1, 8) => st.colour_index_prec = p.int(st.int_prec) as u32,
            (1, 10) => {
                for i in 0..3 {
                    st.cmin[i] = p.uint(st.colour_prec) as f64;
                }
                for i in 0..3 {
                    st.cmax[i] = p.uint(st.colour_prec) as f64;
                }
            }
            // Defaults replacement: the elements inside apply to every picture.
            (1, 12) => {}
            (2, 1) => {
                let mode = p.int(16);
                let factor = p.real(st.real);
                st.metric = (mode == 1 && factor > 0.0).then_some(factor);
            }
            (2, 2) => st.direct = p.int(16) == 1,
            (2, 3) => st.line_width_abs = p.int(16) == 0,
            (2, 5) => st.edge_width_abs = p.int(16) == 0,
            (2, 6) => {
                let (a, b) = (p.point(&st), p.point(&st));
                st.extent = (a, b);
            }
            (3, 1) => st.vdc_int = p.int(st.int_prec) as u32,
            (3, 2) => st.vdc_real_prec = real_prec(&mut p, &st),
            (4, 1) | (4, 2) => {
                let pts = p.points(&st);
                if id == 1 {
                    out.draw(&st, poly(&pts, false), false);
                } else {
                    let mut path = BezPath::new();
                    for pair in pts.chunks_exact(2) {
                        path.move_to(pair[0]);
                        path.line_to(pair[1]);
                    }
                    out.draw(&st, path, false);
                }
            }
            (4, 4) => {
                let at = p.point(&st);
                let _final = p.int(16);
                let s = p.string();
                let size = st.char_height.max(1e-9);
                let geometry = Geometry::Text { text: s, font: "Arial".into(), size, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() };
                // Placed in VDC space; the page transform below turns it upright.
                let mut t = Shape::new(geometry, Affine::translate(at.to_vec2()) * Affine::FLIP_Y);
                (t.fill, t.stroke) = (Fill::Solid(st.text_colour), None);
                out.shapes.push(t);
                out.report.objects += 1;
            }
            (4, 7) => {
                let pts = p.points(&st);
                out.draw(&st, poly(&pts, true), true);
            }
            (4, 8) => {
                // Points each followed by an edge flag; 2 and 3 close a polygon.
                let mut path = BezPath::new();
                let mut first = true;
                while p.left() > 0 {
                    let q = p.point(&st);
                    let flag = p.int(16);
                    if first {
                        path.move_to(q);
                        first = false;
                    } else {
                        path.line_to(q);
                    }
                    if flag >= 2 {
                        path.close_path();
                        first = true;
                    }
                }
                out.draw(&st, path, true);
            }
            (4, 11) => {
                let (a, b) = (p.point(&st), p.point(&st));
                out.draw(&st, kurbo::Rect::from_points(a, b).to_path(0.1), true);
            }
            (4, 12) => {
                let c = p.point(&st);
                let r = p.vdc(&st).abs();
                out.draw(&st, kurbo::Circle::new(c, r).to_path(0.01), true);
            }
            (4, 13) | (4, 14) => {
                let (a, m, b) = (p.point(&st), p.point(&st), p.point(&st));
                let mut path = BezPath::new();
                path.move_to(a);
                arc3(&mut path, a, m, b);
                if id == 14 {
                    path.close_path();
                }
                out.draw(&st, path, id == 14);
            }
            (4, 15) | (4, 16) => {
                let c = p.point(&st);
                let (s, e) = (p.point(&st) - Point::ZERO, p.point(&st) - Point::ZERO);
                let r = p.vdc(&st).abs();
                let a0 = s.atan2();
                let sweep = (e.atan2() - a0).rem_euclid(std::f64::consts::TAU);
                let mut path = BezPath::new();
                path.move_to(c + Vec2::from_angle(a0) * r);
                Arc::new(c, (r, r), a0, sweep, 0.0).append_iter(0.01).for_each(|el| path.push(el));
                if id == 16 {
                    path.close_path();
                }
                out.draw(&st, path, id == 16);
            }
            (4, 17) => {
                let (c, d1, d2) = (p.point(&st), p.point(&st), p.point(&st));
                let m = Affine::new([d1.x - c.x, d1.y - c.y, d2.x - c.x, d2.y - c.y, c.x, c.y]);
                out.draw(&st, m * kurbo::Circle::new(Point::ZERO, 1.0).to_path(0.001), true);
            }
            (4, 26) => {
                // POLYBEZIER: continuity 1 = separate curves of 4 points, 2 = joined (3 more each).
                let cont = p.int(st.index_prec);
                let pts = p.points(&st);
                let mut path = BezPath::new();
                if cont == 1 {
                    for c in pts.chunks_exact(4) {
                        path.move_to(c[0]);
                        path.curve_to(c[1], c[2], c[3]);
                    }
                } else if let Some((f, rest)) = pts.split_first() {
                    path.move_to(*f);
                    for c in rest.chunks_exact(3) {
                        path.curve_to(c[0], c[1], c[2]);
                    }
                }
                out.draw(&st, path, false);
            }
            (5, 3) => st.line.1 = if st.line_width_abs { p.vdc(&st) } else { p.real(st.real) },
            (5, 2) => st.line.2 = p.int(st.index_prec) != 0,
            (5, 4) => st.line.0 = p.colour(&st),
            (5, 14) => st.text_colour = p.colour(&st),
            (5, 15) => st.char_height = p.vdc(&st),
            (5, 22) => st.fill.1 = p.int(16),
            (5, 23) => st.fill.0 = p.colour(&st),
            (5, 28) => st.edge.1 = if st.edge_width_abs { p.vdc(&st) } else { p.real(st.real) },
            (5, 29) => st.edge.0 = p.colour(&st),
            (5, 30) => st.edge.2 = p.int(16) == 1,
            (5, 34) => {
                let start = p.uint(st.colour_index_prec) as usize;
                let mut i = start;
                while p.left() >= (3 * st.colour_prec / 8) as usize && i < 4096 {
                    let mut c = [0.0; 3];
                    for (k, v) in c.iter_mut().enumerate() {
                        *v = ((p.uint(st.colour_prec) as f64 - st.cmin[k]) / (st.cmax[k] - st.cmin[k]).max(1e-9)).clamp(0.0, 1.0);
                    }
                    if i >= st.table.len() {
                        st.table.resize(i + 1, [0.0; 3]);
                    }
                    st.table[i] = c;
                    i += 1;
                }
            }
            (4, 9) => *out.report.skipped.entry("cell arrays (bitmaps)".into()).or_default() += 1,
            _ => {}
        }
        // Settings made in the metafile descriptor apply to every picture.
        if class == 1 || (class == 3 && !matches!(id, 1 | 2)) {
            defaults = st.clone();
        } else if class == 3 {
            defaults.vdc_int = st.vdc_int;
            defaults.vdc_real_prec = st.vdc_real_prec;
        }
    }
    if pages.is_empty() && !out.shapes.is_empty() {
        pages.push((st.clone(), std::mem::take(&mut out.shapes)));
        out.report.pictures += 1;
    }
    if pages.is_empty() {
        return Err("the CGM has no pictures".into());
    }
    let mut doc = Document::default();
    doc.pages.clear();
    for (st, shapes) in pages {
        let (a, b) = st.extent;
        let (w, h) = ((b.x - a.x).abs().max(1e-9), (b.y - a.y).abs().max(1e-9));
        // Metric scaling gives millimetres per VDC unit; abstract pictures are fitted to 200 mm.
        let k = match st.metric {
            Some(mm) => mm * MM,
            None => 200.0 * MM / w.max(h),
        };
        // VDC y grows upward when the extent's second corner is above the first.
        let flip = b.y > a.y;
        let to_page = Affine::new([k * (b.x - a.x).signum(), 0.0, 0.0, if flip { -k } else { k }, -a.x.min(b.x) * k, if flip { b.y * k } else { -a.y * k }]);
        let mut layer = Layer::new("Layer 1");
        for mut s in shapes {
            if let Geometry::Path(p) = &s.geometry {
                s.geometry = Geometry::Path(to_page * p.clone());
            } else {
                // Text keeps its VDC height; the page transform scales it with the rest.
                s.transform = to_page * s.transform;
            }
            if let Some(st) = &mut s.stroke {
                st.width *= k;
            }
            s.id = doc.next_id;
            doc.next_id += 1;
            layer.shapes.push(s);
        }
        doc.pages.push(Page { width: w * k, height: h * k, layers: vec![layer], guides: vec![], name: String::new() });
    }
    Ok((doc, out.report))
}

/// Appends the circular arc from `a` through `m` to `b`.
fn arc3(p: &mut BezPath, a: Point, m: Point, b: Point) {
    let d = 2.0 * (a.x * (m.y - b.y) + m.x * (b.y - a.y) + b.x * (a.y - m.y));
    if d.abs() < 1e-12 {
        p.line_to(b);
        return;
    }
    let sq = |q: Point| q.x * q.x + q.y * q.y;
    let c = Point::new((sq(a) * (m.y - b.y) + sq(m) * (b.y - a.y) + sq(b) * (a.y - m.y)) / d, (sq(a) * (b.x - m.x) + sq(m) * (a.x - b.x) + sq(b) * (m.x - a.x)) / d);
    let r = (a - c).hypot();
    let ang = |q: Point| (q - c).atan2();
    let norm = |x: f64| x.rem_euclid(std::f64::consts::TAU);
    let (a0, am, a1) = (ang(a), ang(m), ang(b));
    let sweep = if norm(am - a0) < norm(a1 - a0) { norm(a1 - a0) } else { -norm(a0 - a1) };
    Arc::new(c, (r, r), a0, sweep, 0.0).append_iter(0.01).for_each(|e| p.push(e));
}

#[cfg(test)]
pub mod tests {
    use super::*;

    struct W(Vec<u8>);

    impl W {
        fn cmd(&mut self, class: u16, id: u16, params: &[u8]) {
            if params.len() < 31 {
                self.0.extend(((class << 12) | (id << 5) | params.len() as u16).to_be_bytes());
            } else {
                self.0.extend(((class << 12) | (id << 5) | 31).to_be_bytes());
                self.0.extend((params.len() as u16).to_be_bytes());
            }
            self.0.extend(params);
            if params.len() % 2 == 1 {
                self.0.push(0);
            }
        }
    }

    fn i16s(v: &[i16]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_be_bytes()).collect()
    }

    /// A metafile written by hand: 16-bit integer VDC, 0.1 mm per unit (metric),
    /// direct colour, absolute widths; a red filled square, a blue line, a green
    /// circle outline and text, in a picture 1000 × 800 units with y up.
    pub fn cgm() -> Vec<u8> {
        let mut w = W(vec![]);
        w.cmd(0, 1, &[4, b'T', b'e', b's', b't']);
        w.cmd(0, 3, &[1, b'P']);
        // Metric scaling: mode 1, factor 0.1 as fixed 16.16.
        let mut sm = 1i16.to_be_bytes().to_vec();
        sm.extend(0i16.to_be_bytes());
        sm.extend(((0.1f64 * 65536.0) as u16).to_be_bytes());
        w.cmd(2, 1, &sm);
        w.cmd(2, 2, &i16s(&[1]));
        w.cmd(2, 3, &i16s(&[0]));
        w.cmd(2, 5, &i16s(&[0]));
        w.cmd(2, 6, &i16s(&[0, 0, 1000, 800]));
        w.cmd(0, 4, &[]);
        w.cmd(5, 22, &i16s(&[1]));
        w.cmd(5, 23, &[255, 0, 0]);
        w.cmd(5, 30, &i16s(&[0]));
        // A 200 × 200 unit square from (100, 500) to (300, 700): 20 mm, 10 mm in, 10 mm from the top.
        w.cmd(4, 7, &i16s(&[100, 500, 300, 500, 300, 700, 100, 700]));
        w.cmd(5, 4, &[0, 0, 255]);
        w.cmd(5, 3, &i16s(&[5]));
        w.cmd(4, 1, &i16s(&[100, 100, 900, 100]));
        w.cmd(5, 22, &i16s(&[4]));
        w.cmd(5, 30, &i16s(&[1]));
        w.cmd(5, 29, &[0, 160, 0]);
        w.cmd(5, 28, &i16s(&[3]));
        w.cmd(4, 12, &i16s(&[700, 400, 150]));
        w.cmd(5, 15, &i16s(&[50]));
        w.cmd(5, 14, &[0, 0, 0]);
        let mut t = i16s(&[100, 300, 1]);
        t.push(7);
        t.extend(b"Olivine");
        w.cmd(4, 4, &t);
        w.cmd(0, 5, &[]);
        w.cmd(0, 2, &[]);
        w.0
    }

    #[test]
    fn reads_a_binary_cgm() {
        let (doc, report) = import(&cgm()).unwrap();
        assert_eq!((report.pictures, report.objects), (1, 4), "{}", report.summary());
        let pg = &doc.pages[0];
        // 0.1 mm as 16.16 fixed point is 0.09998 mm, so sizes are a hair small.
        assert!((pg.width - 100.0 * MM).abs() < 0.05 && (pg.height - 80.0 * MM).abs() < 0.05);
        let s = &pg.layers[0].shapes;
        let sq = s[0].bbox();
        assert!((sq.x0 - 10.0 * MM).abs() < 0.05 && (sq.width() - 20.0 * MM).abs() < 0.05 && (sq.y0 - 10.0 * MM).abs() < 0.05, "{sq:?}");
        assert_eq!(s[0].fill, Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }));
        assert!(s[0].stroke.is_none(), "edge off");
        let line = &s[1];
        assert!((line.stroke.as_ref().unwrap().width - 0.5 * MM).abs() < 0.01, "5 units = 0.5 mm");
        assert!((line.bbox().y0 - 70.0 * MM).abs() < 0.05, "y up: 10 mm from the bottom");
        let c = &s[2];
        assert_eq!(c.fill, Fill::None);
        assert!((c.bbox().width() - 30.0 * MM).abs() < 0.1);
        let Geometry::Text { text, .. } = &s[3].geometry else { panic!() };
        assert_eq!(text, "Olivine");
        // Upright: the text's height on the page is about 5 mm, its baseline 30 mm from the bottom.
        let tb = s[3].bbox();
        assert!(tb.height() > 2.0 * MM && tb.height() < 7.0 * MM && (tb.y1 - 50.0 * MM).abs() < 1.5 * MM, "{tb:?}");
        assert!(import(b"\x00\x22nope").is_err() || import(b"%PDF").is_err());
    }
}
