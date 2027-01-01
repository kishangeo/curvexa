//! Windows metafile import: EMF (enhanced) and WMF (16-bit, with or without
//! the placeable header). Lines, polygons, Béziers, rectangles, ellipses,
//! arcs, paths, clips, pens, brushes, pictures, mapping modes, world transforms and text.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::art;
use curvexa_core::pattern::{Pattern, Tile};
use curvexa_core::text::TextSpan;
use curvexa_core::{Blend, BoolOp, Cap, Color, Document, Fill, Geometry, Join, Shape, Stroke, boolean, text};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape as _};
use std::{collections::BTreeMap, rc::Rc};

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

/// A font as the metafile asks for it, its family one this system has.
#[derive(Clone, Debug)]
struct Font {
    /// Logical units: above 0 the height of the line, below 0 that of the letters.
    height: f64,
    /// Degrees, anticlockwise.
    turn: f64,
    family: String,
    /// Not the family asked for, but one like it.
    stand_in: bool,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    charset: u8,
}

impl Font {
    fn new(face: &str, pitch: u8) -> Font {
        let (family, bold, italic, stand_in) = family(face, pitch);
        Font { height: 12.0, turn: 0.0, family, stand_in, bold, italic, underline: false, strike: false, charset: 0 }
    }
}

/// The installed family for a font's name, and the style the name itself asks for ("Verdana Bold").
/// A font this system lacks gets one of the kind (`pitch`) that Windows would take.
fn family(face: &str, pitch: u8) -> (String, bool, bool, bool) {
    static KNOWN: std::sync::LazyLock<std::collections::HashMap<String, String>> =
        std::sync::LazyLock::new(|| text::fonts().faces().flat_map(|f| f.families.iter().map(|(n, _)| (n.to_lowercase(), n.clone()))).collect());
    let (mut name, mut bold, mut italic) = (face.trim(), false, false);
    loop {
        if let Some(n) = KNOWN.get(&name.to_lowercase()) {
            return (n.clone(), bold, italic, false);
        }
        let low = name.to_lowercase();
        let Some((style, n)) = ["bold", "italic", "oblique", "regular"].iter().find_map(|w| low.ends_with(w).then(|| (*w, name.len() - w.len()))) else { break };
        (bold, italic) = (bold || style == "bold", italic || matches!(style, "italic" | "oblique"));
        name = name.get(..n).unwrap_or("").trim_end_matches([' ', '-', ',']);
    }
    let low = name.to_lowercase();
    let like = match pitch >> 4 {
        _ if low.starts_with("helv") || low.starts_with("arial") => "Arial",
        _ if low.starts_with("times") || low.starts_with("tms") => "Times New Roman",
        _ if low.starts_with("courier") => "Courier New",
        1 => "Times New Roman",
        3 => "Courier New",
        _ => "Arial",
    };
    (like.into(), bold, italic, true)
}

#[derive(Clone, Debug)]
struct Pen {
    width: f64,
    color: Color,
    none: bool,
    /// As wide as it says; others are a hairline up to one unit.
    exact: bool,
    /// As in [`Stroke::dash`].
    dash: Vec<f64>,
    cap: Cap,
    join: Join,
}

impl Pen {
    fn thin(color: Color, none: bool) -> Pen {
        Pen { width: 1.0, color, none, exact: false, dash: vec![], cap: Cap::Butt, join: Join::Miter }
    }

    /// From a pen's style word; `own` are the lengths a pen with its own dashes lists.
    fn styled(style: u32, width: f64, color: Color, own: &[f64]) -> Pen {
        let exact = style & 0x1_0000 != 0;
        // A plain pen of more than one unit is always solid, with round ends.
        let wide = !exact && width > 1.0;
        let dash: &[f64] = match (style & 0xF, exact) {
            _ if wide => &[],
            (1, true) => &[3.0, 1.0],
            (2, true) => &[1.0, 1.0],
            (3, true) => &[3.0, 1.0, 1.0, 1.0],
            (4, true) => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
            // Pixels of the screen, as points.
            (1, _) => &[13.5, 4.5],
            (2, _) => &[2.25, 2.25],
            (3, _) => &[6.75, 4.5, 2.25, 4.5],
            (4, _) => &[6.75, 2.25, 2.25, 2.25, 2.25, 2.25],
            (7, _) => own,
            _ => &[],
        };
        let per = if style & 0xF == 7 && exact { 1.0 / width.max(1e-9) } else { 1.0 };
        Pen {
            width,
            color,
            none: style & 0xF == 5,
            exact,
            dash: dash.iter().map(|d| d * per).collect(),
            cap: match style & 0xF00 {
                _ if !exact && !wide => Cap::Butt,
                0x100 => Cap::Square,
                0x200 => Cap::Butt,
                _ => Cap::Round,
            },
            join: match style & 0xF000 {
                _ if !exact && !wide => Join::Miter,
                0x1000 => Join::Bevel,
                0x2000 => Join::Miter,
                _ => Join::Round,
            },
        }
    }
}

#[derive(Clone, Debug)]
enum Obj {
    Pen(Pen),
    Brush(Fill, bool),
    Font(Rc<Font>),
}

/// The area drawing is kept to, in page points, and whether it is filled even-odd.
type Clip = Rc<(BezPath, bool)>;

#[derive(Clone)]
struct State {
    pen: Pen,
    /// What fills, and whether it is a pattern in the colours of text and its background.
    brush: (Fill, bool),
    font: Rc<Font>,
    text_color: Color,
    /// What lies behind text, and whether it shows.
    back: (Color, bool),
    /// Windows' TA_ flags.
    align: u32,
    /// Extra room after each letter (logical units).
    spread: f64,
    even_odd: bool,
    map_mode: u32,
    win_org: Point,
    win_ext: (f64, f64),
    vp_org: Point,
    vp_ext: (f64, f64),
    world: Affine,
    cur: Point,
    clip: Option<Clip>,
}

impl State {
    fn new() -> State {
        State {
            pen: Pen::thin(Color::BLACK, false),
            brush: (Fill::Solid(Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }), false),
            font: Rc::new(Font::new("Arial", 0)),
            text_color: Color::BLACK,
            back: (Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }, true),
            align: 0,
            spread: 0.0,
            even_odd: true,
            map_mode: 1,
            win_org: Point::ZERO,
            win_ext: (1.0, 1.0),
            vp_org: Point::ZERO,
            vp_ext: (1.0, 1.0),
            world: Affine::IDENTITY,
            cur: Point::ZERO,
            clip: None,
        }
    }

    /// Keeps drawing to `by` (page points) as well (mode 1), or takes the other modes of
    /// Windows' regions: 2 or, 3 xor, 4 without, 5 only `by`.
    fn cut(&mut self, by: BezPath, mode: u32) {
        let (by, even_odd) = (art::force_closed(&by), self.even_odd);
        let all = || Rc::new((Rect::new(-1e5, -1e5, 1e5, 1e5).to_path(0.1), false));
        let new = match (mode, self.clip.clone()) {
            (5, _) | (1, None) => (by, even_odd),
            (1, Some(c)) => match (art::as_rect(&c.0), art::as_rect(&by)) {
                _ if c.0.elements().is_empty() || by.elements().is_empty() => (BezPath::new(), false),
                (Some(a), Some(b)) => {
                    let r = Rect::new(a.x0.max(b.x0), a.y0.max(b.y0), a.x1.min(b.x1), a.y1.min(b.y1));
                    (if r.x1 > r.x0 && r.y1 > r.y0 { r.to_path(0.1) } else { BezPath::new() }, false)
                }
                (Some(a), None) if art::covers(a, by.bounding_box()) => (by, even_odd),
                (None, Some(b)) if art::covers(b, c.0.bounding_box()) => return,
                // Where the outlines are too tangled to combine, the smaller one counts.
                _ => (boolean(&c.0, &by, BoolOp::Intersect).unwrap_or_else(|_| if c.0.bounding_box().area() < by.bounding_box().area() { c.0.clone() } else { by }), false),
            },
            (_, c) => {
                let op = if mode == 2 { BoolOp::Union } else if mode == 3 { BoolOp::Xor } else { BoolOp::Difference };
                match boolean(&c.unwrap_or_else(all).0, &by, op) {
                    Ok(p) => (p, false),
                    Err(_) => return,
                }
            }
        };
        self.clip = Some(Rc::new(new));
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
    fn u8(&self, at: usize) -> u8 {
        self.b.get(at).copied().unwrap_or(0)
    }
    fn rect32(&self, at: usize) -> Rect {
        Rect::new(self.i32(at) as f64, self.i32(at + 4) as f64, self.i32(at + 8) as f64, self.i32(at + 12) as f64)
    }
    /// The rectangles of a region (RGNDATA) at `at`, in device units.
    fn region(&self, at: usize) -> BezPath {
        let n = (self.u32(at + 8) as usize).min(self.b.len() / 16);
        (0..n).flat_map(|i| self.rect32(at + 32 + i * 16).to_path(0.1)).collect()
    }
}

/// Collects the drawing: logical coordinates go to page points through the
/// current mapping.
struct Out {
    shapes: Vec<Shape>,
    /// The objects since the clip last changed, and that clip.
    run: Vec<Shape>,
    under: Option<Clip>,
    /// Device units to page points.
    device_to_pt: Affine,
    /// Points that one device unit stands for by the file's own word: what lengths in millimetres go by.
    unit: (f64, f64),
    report: Report,
}

impl Out {
    fn new(device_to_pt: Affine, unit: (f64, f64)) -> Out {
        Out { shapes: vec![], run: vec![], under: None, device_to_pt, unit, report: Report::default() }
    }

    fn to_page(&self, st: &State) -> Affine {
        let (sx, sy) = match st.map_mode {
            // Anisotropic / isotropic: window to viewport.
            7 | 8 => (st.vp_ext.0 / st.win_ext.0, st.vp_ext.1 / st.win_ext.1),
            // Fixed physical modes: logical units are a set size, y up.
            m @ 2..=6 => {
                let u = [0.1 * MM, 0.01 * MM, 0.254 * MM, 0.0254 * MM, 0.05][m as usize - 2];
                (u / self.unit.0, -u / self.unit.1)
            }
            _ => (1.0, 1.0),
        };
        let logical = Affine::translate(st.vp_org.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-st.win_org.to_vec2());
        self.device_to_pt * logical * st.world
    }

    /// Adds an object, which shows inside the clip only.
    fn push(&mut self, st: &State, s: Shape) {
        let same = match (&self.under, &st.clip) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b) || a == b,
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            self.settle();
            self.under = st.clip.clone();
        }
        if let Some(c) = &st.clip {
            let w = s.stroke.as_ref().map_or(0.0, |k| k.width);
            let (a, b) = (s.bbox().inflate(w, w), c.0.bounding_box());
            if c.0.elements().is_empty() || a.x1 < b.x0 || a.x0 > b.x1 || a.y1 < b.y0 || a.y0 > b.y1 {
                return;
            }
        }
        self.run.push(s);
        self.report.objects += 1;
    }

    fn settle(&mut self) {
        let run = std::mem::take(&mut self.run);
        self.shapes.extend(match &self.under {
            Some(c) => art::clip(&c.0, c.1, run),
            None => run,
        });
    }

    fn emit(&mut self, st: &State, path: BezPath, fill: bool, stroke: bool) {
        self.emit_page(st, self.to_page(st) * path, fill, stroke);
    }

    /// As [`Out::emit`], for a path in page points already.
    fn emit_page(&mut self, st: &State, page: BezPath, fill: bool, stroke: bool) {
        if page.elements().len() < 2 {
            return;
        }
        // A fill closes what it fills, and tiles need it closed.
        let tiled = fill && matches!(st.brush.0, Fill::Pattern(_));
        let mut s = Shape::new(Geometry::Path(if tiled { art::force_closed(&page) } else { page }), Affine::IDENTITY);
        s.even_odd = st.even_odd;
        s.fill = if fill { self.brush(st, s.bbox()) } else { Fill::None };
        let scale = self.to_page(st).determinant().abs().sqrt();
        s.stroke = (stroke && !st.pen.none).then(|| {
            let mut k = Stroke::solid(st.pen.color, if st.pen.exact || st.pen.width > 1.0 { st.pen.width * scale } else { 0.0 });
            (k.dash, k.cap, k.join) = (st.pen.dash.clone(), st.pen.cap, st.pen.join);
            k
        });
        if s.fill == Fill::None && s.stroke.is_none() {
            return;
        }
        self.push(st, s);
    }

    /// The fill of the brush in use, for an object filling `area` (page points).
    fn brush(&self, st: &State, area: Rect) -> Fill {
        let mut fill = st.brush.0.clone();
        if let Fill::Pattern(p) = &mut fill {
            if let Tile::TwoColor { fore, back, .. } = &mut p.tile {
                if st.brush.1 {
                    (*fore, *back) = (st.text_color, Some(st.back.0));
                } else {
                    // Between the lines of a hatch the background shows, if it is on.
                    *back = st.back.1.then_some(st.back.0);
                }
            }
            // Tiles are as many device pixels wide everywhere; for a fine device they grow until
            // they can be seen and drawn.
            (p.w, p.h) = (p.w * self.unit.0, p.h * self.unit.1);
            let k = (4.0 / p.w.min(p.h).max(1e-6)).max((area.area() / (p.w * p.h).max(1e-9) / 15_000.0).sqrt()).ceil().max(1.0);
            (p.w, p.h) = (p.w * k, p.h * k);
        }
        fill
    }

    /// An area filled with `fill` (a blit without a picture, a cell's background).
    fn area(&mut self, st: &State, area: Rect, fill: Fill) {
        let mut s = Shape::new(Geometry::Path(self.to_page(st) * area.to_path(0.1)), Affine::IDENTITY);
        (s.fill, s.stroke) = (fill, None);
        if area.width() != 0.0 && area.height() != 0.0 && s.fill != Fill::None {
            self.push(st, s);
        }
    }

    /// The area a blit without a picture fills: with the brush, black or white.
    fn blit(&mut self, st: &State, area: Rect, rop: u32) {
        let grey = |v| Fill::Solid(Color::Rgb { r: v, g: v, b: v });
        match rop {
            0x00F0_0021 => self.area(st, area, self.brush(st, self.to_page(st).transform_rect_bbox(area))),
            0x0000_0042 => self.area(st, area, grey(0.0)),
            0x00FF_0062 => self.area(st, area, grey(1.0)),
            _ => {}
        }
    }

    /// Text at `at`; `steps` are the ways from each letter to the next (logical units), if given.
    fn text(&mut self, st: &mut State, at: Point, s: String, steps: &[f64]) {
        let f = st.font.clone();
        let m = self.to_page(st);
        let c = m.as_coeffs();
        let (sx, sy) = (c[0].hypot(c[1]), c[2].hypot(c[3]));
        let (up, down) = text::reach(&f.family, f.bold, f.italic);
        let em = match f.height {
            0.0 => 12.0,
            h if h > 0.0 => h / (up + down),
            h => -h,
        };
        let size = (em * sy).max(0.1);
        let n = s.chars().count();
        let run = TextSpan { text: s.clone(), bold: f.bold, italic: f.italic, underline: f.underline, strike: f.strike, ..Default::default() };
        let carets = text::carets(std::slice::from_ref(&run), &f.family, size, size, text::Align::Left);
        let natural = carets.last().map_or(0.0, |c| c.0);
        let given = steps.iter().sum::<f64>() * sx;
        let width = if given > 0.0 { given } else { natural + st.spread * sx * n as f64 };
        // Up to where the last letter begins: some programs give that one no step.
        let (natural, width_set) = match steps.split_last() {
            Some((_, rest)) if n > 1 && given > 0.0 => (if carets.len() > n { carets[n - 1].0 } else { natural }, if carets.len() > n { rest.iter().sum::<f64>() * sx } else { given }),
            _ => (natural, width),
        };
        // Set as wide as the metafile says: a justified line by its spaces, others by a stretch.
        let (mut stretch, mut para) = (1.0, text::Para::default());
        let spaces = s.chars().filter(|c| *c == ' ').count();
        if natural > 0.0 && n > 1 && width_set > 0.0 {
            stretch = (width_set / natural).clamp(0.3, 3.0);
            if stretch > 1.03 && spaces > 0 && !f.stand_in {
                (stretch, para.word_spacing) = (1.0, (width_set - natural) / spaces as f64);
            }
        }
        let from = if st.align & 1 != 0 { st.cur } else { at };
        if st.align & 1 != 0 {
            st.cur.x += width / sx.max(1e-9);
        }
        if s.trim().is_empty() {
            return;
        }
        let x = match st.align & 6 {
            6 => -width / 2.0,
            2 => -width,
            _ => 0.0,
        };
        let y = match st.align & 24 {
            24 => 0.0,
            8 => -down * size,
            _ => up * size,
        };
        let w = st.world.as_coeffs();
        let turned = if w[1] != 0.0 || w[2] != 0.0 || w[0] < 0.0 { c[1].atan2(c[0]) } else { 0.0 };
        let place = Affine::translate((m * from).to_vec2()) * Affine::rotate(turned - f.turn.to_radians()) * Affine::translate((x, y));
        if st.back.1 && st.back.0 != (Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }) {
            let mut b = Shape::new(Geometry::Path(place * Rect::new(0.0, -up * size, width, down * size).to_path(0.1)), Affine::IDENTITY);
            (b.fill, b.stroke) = (Fill::Solid(st.back.0), None);
            self.push(st, b);
        }
        let plain = !(f.bold || f.italic || f.underline || f.strike);
        let geometry = Geometry::Text { text: s, font: f.family.clone(), size, spans: if plain { vec![] } else { vec![run] }, align: text::Align::Left, wrap: None, para };
        let mut t = Shape::new(geometry, if (stretch - 1.0).abs() > 0.002 { place * Affine::scale_non_uniform(stretch, 1.0) } else { place });
        (t.fill, t.stroke) = (Fill::Solid(st.text_color), None);
        self.push(st, t);
    }

    /// A device-independent bitmap (`header` = BITMAPINFO, `bits` = pixel rows) drawn
    /// into the logical rectangle at `dest` (origin, size), from source pixels `src` (x, y, w, h).
    fn bitmap(&mut self, st: &State, header: &[u8], bits: &[u8], dest: (Point, (f64, f64)), src: (i32, i32, i32, i32), how: Blit) {
        let Some((w, h, mut rgba)) = decode_dib(header, bits) else { return self.skip("unreadable bitmaps".into()) };
        // The part of the bitmap the record copies.
        let (sx, sy) = (src.0.clamp(0, w as i32) as u32, src.1.clamp(0, h as i32) as u32);
        let (sw, sh) = (if src.2 > 0 { src.2 as u32 } else { w }.min(w - sx), if src.3 > 0 { src.3 as u32 } else { h }.min(h - sy));
        if sw == 0 || sh == 0 {
            return;
        }
        match how {
            Blit::Alpha(_, true) => rgba.chunks_mut(4).filter(|p| p[3] > 0).for_each(|p| (0..3).for_each(|i| p[i] = (p[i] as u32 * 255 / p[3] as u32).min(255) as u8)),
            Blit::Alpha(_, false) => rgba.chunks_mut(4).for_each(|p| p[3] = 255),
            Blit::Without(c) => rgba.chunks_mut(4).filter(|p| p[..3] == c.to_le_bytes()[..3]).for_each(|p| p[3] = 0),
            Blit::Rop(0x0033_0008) => rgba.chunks_mut(4).for_each(|p| (0..3).for_each(|i| p[i] = 255 - p[i])),
            Blit::Rop(_) => {}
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
        // A see-through picture comes as its mask ("and") and then its colours ("or").
        s.blend = match how {
            Blit::Rop(0x0088_00C6) => Blend::Multiply,
            Blit::Rop(0x00EE_0086) => Blend::Screen,
            _ => s.blend,
        };
        if let Blit::Alpha(a, _) = how {
            s.opacity = a as f64 / 255.0;
        }
        self.push(st, s);
    }

    fn skip(&mut self, what: String) {
        *self.report.skipped.entry(what).or_default() += 1;
    }
}

/// How a picture goes onto what lies beneath it.
#[derive(Clone, Copy)]
enum Blit {
    /// Windows' raster operation.
    Rop(u32),
    /// As opaque as said (255 = all), by its own alpha too if so.
    Alpha(u8, bool),
    /// Without the pixels of this colour.
    Without(u32),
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

/// The part of the ellipse in `r` from the ray through `a` to that through `b`, anticlockwise
/// as seen unless `clockwise`; `kind` 1 closes it with a line, 2 through the centre.
fn arc(r: Rect, a: Point, b: Point, clockwise: bool, kind: u8) -> BezPath {
    let (r, c) = (r.abs(), r.center());
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    if rx <= 0.0 || ry <= 0.0 {
        return BezPath::new();
    }
    let angle = |p: Point| ((p.y - c.y) / ry).atan2((p.x - c.x) / rx);
    let (start, whole) = (angle(a), std::f64::consts::TAU);
    let mut sweep = (angle(b) - start).rem_euclid(whole);
    if !clockwise {
        sweep -= whole;
    }
    if sweep.abs() < 1e-9 {
        sweep = whole;
    }
    let mut p: BezPath = kurbo::Arc::new(c, (rx, ry), start, sweep, 0.0).path_elements(0.1).collect();
    if kind == 2 {
        p.line_to(c);
    }
    if kind > 0 {
        p.close_path();
    }
    p
}

fn stock(i: u32, st: &mut State) {
    let grey = |v: f64| Color::Rgb { r: v, g: v, b: v };
    match i & 0xFF {
        0 => st.brush = (Fill::Solid(grey(1.0)), false),
        1 => st.brush = (Fill::Solid(grey(0.75)), false),
        2 => st.brush = (Fill::Solid(grey(0.5)), false),
        3 => st.brush = (Fill::Solid(grey(0.25)), false),
        4 => st.brush = (Fill::Solid(grey(0.0)), false),
        5 => st.brush = (Fill::None, false),
        6 => st.pen = Pen::thin(grey(1.0), false),
        7 => st.pen = Pen::thin(grey(0.0), false),
        8 => st.pen.none = true,
        10 | 11 | 16 => st.font = Rc::new(Font::new("Courier New", 0)),
        12..=14 | 17 => st.font = Rc::new(Font::new("Arial", 0)),
        _ => {}
    }
}

fn select(o: &Obj, st: &mut State) {
    match o {
        Obj::Pen(p) => st.pen = p.clone(),
        Obj::Brush(fill, own) => st.brush = (fill.clone(), *own),
        Obj::Font(f) => st.font = f.clone(),
    }
}

/// A brush by its style: 1 none, 2 hatched, others solid.
fn brush(style: u32, color: Color, hatch: u32) -> Obj {
    let on = |x: usize, y: usize| match hatch {
        0 => y == 3,
        1 => x == 4,
        2 => x == y,
        3 => (x + y) % 8 == 0,
        4 => y == 3 || x == 4,
        _ => x == y || (x + y) % 8 == 0,
    };
    let rows = || (0..8).map(|y| (0..8).map(|x| if on(x, y) { '#' } else { '.' }).collect()).collect();
    Obj::Brush(
        match style {
            1 => Fill::None,
            2 => Fill::Pattern(Box::new(Pattern::new(Tile::TwoColor { rows: rows(), fore: color, back: None }, 8.0, 8.0))),
            _ => Fill::Solid(color),
        },
        false,
    )
}

/// A brush that repeats a picture; a black and white one (`mono`) takes the colours of text and its background.
fn tiles(dib: Option<(&[u8], &[u8])>, mono: bool) -> Obj {
    let Some((w, h, px)) = dib.and_then(|(a, b)| decode_dib(a, b)).filter(|d| d.0 > 0 && d.1 > 0) else {
        return Obj::Brush(Fill::Solid(Color::Rgb { r: 0.5, g: 0.5, b: 0.5 }), false);
    };
    let tile = if mono {
        Tile::TwoColor { rows: px.chunks(4 * w as usize).map(|r| r.chunks(4).map(|p| if p[1] < 128 { '#' } else { '.' }).collect()).collect(), fore: Color::BLACK, back: None }
    } else {
        match crate::psd::png(w, h, &px) {
            Some(png) => Tile::Bitmap { png: png.into() },
            None => return Obj::Brush(Fill::None, false),
        }
    };
    Obj::Brush(Fill::Pattern(Box::new(Pattern::new(tile, w as f64, h as f64))), mono)
}

fn utf16(r: &Reader, at: usize, n: usize) -> String {
    String::from_utf16_lossy(&(0..n.min(r.b.len())).map(|i| r.u16(at + 2 * i)).collect::<Vec<_>>())
}

/// Text in the letters of a font's character set (Windows' code pages).
fn letters(b: &[u8], charset: u8) -> String {
    let page = match charset {
        2 => return b.iter().map(|&c| c as char).collect(),
        77 => encoding_rs::MACINTOSH,
        128 => encoding_rs::SHIFT_JIS,
        129 => encoding_rs::EUC_KR,
        134 => encoding_rs::GBK,
        136 => encoding_rs::BIG5,
        161 => encoding_rs::WINDOWS_1253,
        162 => encoding_rs::WINDOWS_1254,
        163 => encoding_rs::WINDOWS_1258,
        177 => encoding_rs::WINDOWS_1255,
        178 => encoding_rs::WINDOWS_1256,
        186 => encoding_rs::WINDOWS_1257,
        204 => encoding_rs::WINDOWS_1251,
        222 => encoding_rs::WINDOWS_874,
        238 => encoding_rs::WINDOWS_1250,
        _ => encoding_rs::WINDOWS_1252,
    };
    page.decode_without_bom_handling(b).0.into_owned()
}

/// The letters for glyph numbers of a font; None if one has no letter (a ligature, a formula's big bracket).
fn unglyph(f: &Font, ids: &[u16]) -> Option<String> {
    use text::fontdb::{Family, Query, Style, Weight};
    let db = text::fonts();
    let id = db.query(&Query { families: &[Family::Name(&f.family)], weight: if f.bold { Weight::BOLD } else { Weight::NORMAL }, style: if f.italic { Style::Italic } else { Style::Normal }, ..Default::default() })?;
    db.with_face_data(id, |data, i| {
        let face = text::ttf_parser::Face::parse(data, i).ok()?;
        let mut of = std::collections::HashMap::new();
        for t in face.tables().cmap?.subtables.into_iter().filter(|t| t.is_unicode()) {
            t.codepoints(|c| {
                if let (Some(c), Some(g)) = (char::from_u32(c), t.glyph_index(c)) {
                    of.entry(g.0).or_insert(c);
                }
            });
        }
        ids.iter().map(|g| of.get(g).copied()).collect::<Option<String>>()
    })?
}

/// What a metafile holds: its objects, what was left out, and the size it says it has (points).
type Played = (Vec<Shape>, Report, Option<(f64, f64)>);

/// `fit` is the size to bring the picture to, if not its own.
fn import_emf(b: &[u8], fit: Option<(f64, f64)>) -> Result<Played, String> {
    let r = Reader { b };
    if r.u32(0) != 1 || r.u32(40) != 0x464D_4520 {
        return Err("not an EMF file".into());
    }
    // Frame (0.01 mm) and the reference device's size in pixels and millimetres.
    let frame = r.rect32(24);
    let (dev_px, dev_py, dev_mx, dev_my) = (r.i32(72) as f64, r.i32(76) as f64, r.i32(80) as f64, r.i32(84) as f64);
    // The size in micrometres (newer headers) is exact; whole millimetres are not.
    let (um_x, um_y) = (r.i32(100) as f64, r.i32(104) as f64);
    let said = if r.u32(4) >= 108 && um_x > 0.0 && um_y > 0.0 { (um_x / 1000.0 / dev_px.max(1.0), um_y / 1000.0 / dev_py.max(1.0)) } else { (dev_mx / dev_px.max(1.0), dev_my / dev_py.max(1.0)) };
    // A screen as reference device: Windows draws in 96-dpi logical pixels while the header
    // gives the monitor's physical size, so the header's resolution is not the drawing's.
    // Limitation: screen-referenced files are taken as 96 dpi; a high-dpi recording comes in at the wrong size.
    let dpi = 25.4 / said.0.max(1e-9);
    let px_mm = if (50.0..170.0).contains(&dpi) { (25.4 / 96.0, 25.4 / 96.0) } else { said };
    // The frame is measured with the header's resolution, as the drawing is.
    let unit = (MM / 100.0 * px_mm.0 / said.0.max(1e-9), MM / 100.0 * px_mm.1 / said.1.max(1e-9));
    let device_to_pt = Affine::translate((-frame.x0 * unit.0, -frame.y0 * unit.1)) * Affine::scale_non_uniform(px_mm.0 * MM, px_mm.1 * MM);
    let whole = (frame.width() * unit.0, frame.height() * unit.1);
    let (device_to_pt, whole) = match fit {
        Some(f) if whole.0 > 0.0 && whole.1 > 0.0 => (Affine::scale_non_uniform(f.0 / whole.0, f.1 / whole.1) * device_to_pt, f),
        _ => (device_to_pt, whole),
    };
    let mut out = Out::new(device_to_pt, (said.0.max(1e-9) * MM, said.1.max(1e-9) * MM));
    let mut st = State::new();
    let mut saved: Vec<State> = vec![];
    let mut objects: BTreeMap<u32, Obj> = BTreeMap::new();
    // The open path, in page points: the mapping can change while it is drawn.
    let mut path: Option<BezPath> = None;
    let mut clockwise = false;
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
            Some(acc) => acc.extend(out.to_page(st) * p),
            None => out.emit(st, p, fill, true),
        };
        // One that goes on from the current point: in a path, its figure goes on.
        let go_on = |p: BezPath, st: &State, path: &mut Option<BezPath>, out: &mut Out| match path {
            Some(acc) => {
                let p = out.to_page(st) * p;
                let open = matches!(acc.elements().last(), Some(e) if !matches!(e, PathEl::ClosePath));
                acc.extend(p.iter().skip(usize::from(open)));
            }
            None => out.emit(st, p, false, true),
        };
        // A bitmap's two parts, by where the record says they are.
        let dib = |i: usize| {
            let (o, n) = (r.u32(i) as usize, r.u32(i + 4) as usize);
            b.get(at + o..at + o + n).filter(|s| !s.is_empty())
        };
        match kind {
            14 => break,
            9 => st.win_ext = (r.i32(d) as f64, r.i32(d + 4) as f64),
            10 => st.win_org = pt32(d),
            11 => st.vp_ext = (r.i32(d) as f64, r.i32(d + 4) as f64),
            12 => st.vp_org = pt32(d),
            17 => st.map_mode = r.u32(d),
            18 => st.back.1 = r.u32(d) == 2,
            19 => st.even_odd = r.u32(d) == 1,
            22 => st.align = r.u32(d),
            24 => st.text_color = rgb(r.u32(d)),
            25 => st.back.0 = rgb(r.u32(d)),
            27 => {
                st.cur = pt32(d);
                if let Some(acc) = &mut path {
                    acc.move_to(out.to_page(&st) * st.cur);
                }
            }
            // OFFSETCLIPRGN, EXCLUDECLIPRECT, INTERSECTCLIPRECT.
            26 => {
                let m = out.to_page(&st).as_coeffs();
                let v = kurbo::Vec2::new(m[0] * r.i32(d) as f64, m[3] * r.i32(d + 4) as f64);
                st.clip = st.clip.map(|c| Rc::new((Affine::translate(v) * c.0.clone(), c.1)));
            }
            29 | 30 => st.cut(out.to_page(&st) * r.rect32(d).to_path(0.1), if kind == 29 { 4 } else { 1 }),
            // SELECTCLIPPATH, EXTSELECTCLIPRGN.
            67 => {
                if let Some(p) = path.take() {
                    st.cut(p, r.u32(d));
                }
            }
            75 if r.u32(d) < 32 => st.clip = None,
            75 => st.cut(out.device_to_pt * r.region(d + 8), r.u32(d + 4)),
            33 => saved.push(st.clone()),
            34 => {
                // How many states back (below 0), or which one.
                let n = r.i32(d);
                let keep = if n < 0 { saved.len().saturating_sub(n.unsigned_abs() as usize) } else { (n.max(1) - 1) as usize };
                if keep < saved.len() {
                    st = saved[keep].clone();
                    saved.truncate(keep);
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
                    select(o, &mut st);
                }
            }
            38 => drop(objects.insert(r.u32(d), Obj::Pen(Pen::styled(r.u32(d + 4) & 0xFF, r.i32(d + 8) as f64, rgb(r.u32(d + 16)), &[])))),
            95 => {
                let own: Vec<f64> = (0..(r.u32(d + 40) as usize).min(16)).map(|i| r.u32(d + 44 + 4 * i) as f64).collect();
                objects.insert(r.u32(d), Obj::Pen(Pen::styled(r.u32(d + 20), r.u32(d + 24) as f64, rgb(r.u32(d + 32)), &own)));
            }
            39 => drop(objects.insert(r.u32(d), brush(r.u32(d + 4), rgb(r.u32(d + 8)), r.u32(d + 12)))),
            93 | 94 => drop(objects.insert(r.u32(d), tiles(dib(d + 8).zip(dib(d + 16)), kind == 93))),
            82 => {
                let face = utf16(&r, d + 32, 32);
                let mut f = Font::new(face.split('\0').next().unwrap_or(""), r.u8(d + 31));
                (f.height, f.turn, f.charset) = (r.i32(d + 4) as f64, r.i32(d + 12) as f64 / 10.0, r.u8(d + 27));
                (f.bold, f.italic) = (f.bold || r.i32(d + 20) >= 600, f.italic || r.u8(d + 24) != 0);
                (f.underline, f.strike) = (r.u8(d + 25) != 0, r.u8(d + 26) != 0);
                objects.insert(r.u32(d), Obj::Font(Rc::new(f)));
            }
            40 => drop(objects.remove(&r.u32(d))),
            54 => {
                let p = pt32(d);
                go_on(poly(&[st.cur, p], false), &st, &mut path, &mut out);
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
                    go_on(p, &st, &mut path, &mut out);
                    st.cur = *pts.last().unwrap_or(&st.cur);
                } else {
                    draw(p, k == 3, &st, &mut path, &mut out);
                }
            }
            7 | 8 | 90 | 91 => {
                let wide = kind < 90;
                let polys = r.u32(d + 16) as usize;
                let counts: Vec<usize> = (0..polys.min(r.b.len())).map(|i| r.u32(d + 24 + i * 4) as usize).collect();
                let mut at_pt = d + 24 + polys.min(r.b.len()) * 4;
                let mut all = BezPath::new();
                let closed = matches!(kind, 8 | 91);
                for c in counts {
                    let pts: Vec<Point> = (0..c.min(r.b.len())).map(|i| if wide { pt32(at_pt + i * 8) } else { pt16(at_pt + i * 4) }).collect();
                    at_pt = at_pt.saturating_add(c * if wide { 8 } else { 4 });
                    all.extend(poly(&pts, closed));
                }
                draw(all, closed, &st, &mut path, &mut out);
            }
            42 | 43 | 44 => {
                let rect = r.rect32(d);
                let p = match kind {
                    42 => kurbo::Ellipse::from_rect(rect).to_path(0.1),
                    43 => rect.to_path(0.1),
                    _ => kurbo::RoundedRect::from_rect(rect, (r.i32(d + 16) as f64 / 2.0).min(r.i32(d + 20) as f64 / 2.0)).to_path(0.1),
                };
                draw(p, true, &st, &mut path, &mut out);
            }
            57 => clockwise = r.u32(d) == 2,
            // ARC, CHORD, PIE, ARCTO.
            45..=47 | 55 => {
                let p = arc(r.rect32(d), pt32(d + 16), pt32(d + 24), clockwise, if kind == 55 { 0 } else { kind as u8 - 45 });
                if kind == 55 {
                    let end = p.elements().last().and_then(|e| e.end_point()).unwrap_or(st.cur);
                    let first = poly(&[st.cur], false).into_iter().chain(p.into_iter().map(|e| if let PathEl::MoveTo(q) = e { PathEl::LineTo(q) } else { e })).collect();
                    go_on(first, &st, &mut path, &mut out);
                    st.cur = end;
                } else {
                    draw(p, kind > 45, &st, &mut path, &mut out);
                }
            }
            59 => path = Some(BezPath::new()),
            61 => {
                if let Some(acc) = path.as_mut().filter(|p| !p.elements().is_empty()) {
                    acc.close_path();
                }
            }
            60 => {}
            68 => path = None,
            62..=64 => {
                if let Some(p) = path.take() {
                    out.emit_page(&st, p, kind != 64, kind != 62);
                }
            }
            // FILLRGN, PAINTRGN.
            71 | 74 => {
                let now = st.brush.clone();
                if let (71, Some(o @ Obj::Brush(..))) = (kind, objects.get(&r.u32(d + 20))) {
                    select(o, &mut st);
                }
                out.emit_page(&st, out.device_to_pt * r.region(d + if kind == 71 { 24 } else { 20 }), true, false);
                st.brush = now;
            }
            83 | 84 => {
                // EXTTEXTOUT: reference point, then the string's length, its offset (from the
                // record's start), options, the area behind it and the offset of the letters' steps.
                let (n, off, options, steps) = (r.u32(d + 36) as usize, r.u32(d + 40) as usize, r.u32(d + 44), r.u32(d + 64) as usize);
                if options & 2 != 0 {
                    out.area(&st, r.rect32(d + 48), Fill::Solid(st.back.0));
                }
                let n = n.min(b.len());
                let s = if kind == 84 { utf16(&r, at + off, n) } else { letters(b.get(at + off..at + off + n).unwrap_or_default(), st.font.charset) };
                // With ETO_PDY the steps come as pairs (right, down).
                let each = if options & 0x2000 != 0 { 8 } else { 4 };
                let steps: Vec<f64> = if steps > 0 && steps + n * each <= size { (0..n).map(|i| r.i32(at + steps + i * each) as f64).collect() } else { vec![] };
                if options & 0x10 == 0 {
                    out.text(&mut st, pt32(d + 28), s, &steps);
                } else if let Some(s) = unglyph(&st.font, &(0..n).map(|i| r.u16(at + off + 2 * i)).collect::<Vec<_>>()) {
                    out.text(&mut st, pt32(d + 28), s, &steps);
                } else {
                    out.skip("texts given by glyph numbers".into());
                }
            }
            // SMALLTEXTOUT: with an area only if the options do not say there is none.
            108 => {
                let (n, options) = ((r.u32(d + 8) as usize).min(b.len()), r.u32(d + 12));
                let o = d + if options & 0x100 != 0 { 28 } else { 44 };
                let s = if options & 0x200 != 0 { b.get(o..o + n).unwrap_or_default().iter().map(|&c| c as char).collect() } else { utf16(&r, o, n) };
                out.text(&mut st, pt32(d), s, &[]);
            }
            // Bitmaps: STRETCHDIBITS, BITBLT, STRETCHBLT, SETDIBITSTODEVICE, ALPHABLEND, TRANSPARENTBLT.
            // Offsets count from the record start.
            76 | 77 | 80 | 81 | 114 | 116 => {
                let size32 = |i: usize| (r.i32(i) as f64, r.i32(i + 4) as f64);
                let (dest, mut src, parts) = match kind {
                    81 => ((pt32(d + 16), size32(d + 64)), (r.i32(d + 24), r.i32(d + 28), r.i32(d + 32), r.i32(d + 36)), (d + 40, d + 48)),
                    80 => ((pt32(d + 16), size32(d + 32)), (r.i32(d + 24), r.i32(d + 28), r.i32(d + 32), r.i32(d + 36)), (d + 40, d + 48)),
                    76 => ((pt32(d + 16), size32(d + 24)), (r.i32(d + 36), r.i32(d + 40), r.i32(d + 24), r.i32(d + 28)), (d + 76, d + 84)),
                    _ => ((pt32(d + 16), size32(d + 24)), (r.i32(d + 36), r.i32(d + 40), r.i32(d + 92), r.i32(d + 96)), (d + 76, d + 84)),
                };
                let word = r.u32(d + if kind == 81 { 60 } else { 32 });
                let how = match kind {
                    114 => Blit::Alpha((word >> 16) as u8, word >> 24 & 1 != 0),
                    116 => Blit::Without(word & 0xFF_FFFF),
                    80 => Blit::Rop(0x00CC_0020),
                    _ => Blit::Rop(word),
                };
                match (dib(parts.0), dib(parts.1)) {
                    (Some(h), Some(px)) => {
                        // These two count rows from the bottom of a bitmap stored bottom first.
                        let high = Reader { b: h }.i32(8);
                        if matches!(kind, 80 | 81) && high > 0 && src.3 > 0 {
                            src.1 = (high - src.1 - src.3).max(0);
                        }
                        out.bitmap(&st, h, px, dest, src, how);
                    }
                    _ => out.blit(&st, Rect::from_origin_size(dest.0, dest.1), word),
                }
            }
            15 => out.skip("single pixels".into()),
            53 => out.skip("flood fills".into()),
            56 | 92 => out.skip("mixed curves".into()),
            // GRADIENTFILL: corners with their colours, then rectangles (two corners) or triangles.
            118 => {
                let (corners, parts, mode) = (r.u32(d + 16) as usize, r.u32(d + 20) as usize, r.u32(d + 24));
                let corner = |i: u32| {
                    let o = (d + 28).saturating_add(16 * i as usize);
                    let c = |k: usize| r.u16(o + 8 + 2 * k) as f64 / 65535.0;
                    (pt32(o), [c(0), c(1), c(2)])
                };
                let (k, list) = (if mode == 2 { 3 } else { 2 }, d + 28 + 16 * corners.min(b.len()));
                for i in 0..parts.min(size / (4 * k)) {
                    let v: Vec<_> = (0..k).map(|j| corner(r.u32(list + 4 * (k * i + j)))).collect();
                    let colour = |c: [f64; 3]| Color::Rgb { r: c[0], g: c[1], b: c[2] };
                    let (path, fill) = if mode == 2 {
                        // Limitation: a triangle has one colour, the mean of its corners'.
                        (poly(&[v[0].0, v[1].0, v[2].0], true), Fill::Solid(colour([0, 1, 2].map(|j| v.iter().map(|c| c.1[j]).sum::<f64>() / 3.0))))
                    } else {
                        (Rect::from_points(v[0].0, v[1].0).to_path(0.1), Fill::Linear { start: colour(v[0].1), end: colour(v[1].1), angle: if mode == 1 { -90.0 } else { 0.0 } })
                    };
                    let mut s = Shape::new(Geometry::Path(out.to_page(&st) * path), Affine::IDENTITY);
                    (s.fill, s.stroke) = (fill, None);
                    out.push(&st, s);
                }
            }
            _ => {}
        }
        at += size;
    }
    out.settle();
    Ok((out.shapes, out.report, (whole.0 > 0.5 && whole.1 > 0.5).then_some(whole)))
}

fn import_wmf(b: &[u8]) -> Result<Played, String> {
    let r = Reader { b };
    let mut at = 0usize;
    let mut st = State::new();
    let mut whole = None;
    let device_to_pt = if r.u32(0) == 0x9AC6_CDD7 {
        // Placeable header: the picture's box and how many units make an inch. The
        // window is mapped onto that box.
        let inch = r.u16(14).max(1) as f64;
        let (l, t, rr, bb) = (r.i16(6) as f64, r.i16(8) as f64, r.i16(10) as f64, r.i16(12) as f64);
        (st.map_mode, st.win_org, st.vp_org) = (8, Point::new(l, t), Point::new(l, t));
        (st.win_ext, st.vp_ext) = (((rr - l).max(1.0), (bb - t).max(1.0)), ((rr - l).max(1.0), (bb - t).max(1.0)));
        at = 22;
        whole = (rr > l && bb > t).then(|| ((rr - l) * 72.0 / inch, (bb - t) * 72.0 / inch));
        Affine::scale(72.0 / inch) * Affine::translate((-l, -t))
    } else {
        // No header: screen pixels at 96 dpi.
        Affine::scale(72.0 / 96.0)
    };
    if r.u16(at) > 2 || r.u16(at + 2) != 9 {
        return Err("not a WMF file".into());
    }
    at += 18;
    let unit = device_to_pt.as_coeffs()[0];
    let mut out = Out::new(device_to_pt, (unit, unit));
    let mut table: Vec<Option<Obj>> = vec![];
    let add = |table: &mut Vec<Option<Obj>>, o: Obj| match table.iter().position(Option::is_none) {
        Some(i) => table[i] = Some(o),
        None => table.push(Some(o)),
    };
    // The same picture as an EMF, which Windows and Office hide in comments.
    let mut better: Vec<u8> = vec![];
    // A placeable header sets the viewport; otherwise SetViewportExt does, if anything.
    let mut vp_set = r.u32(0) == 0x9AC6_CDD7;
    let mut saved: Vec<State> = vec![];
    while at + 6 <= b.len() {
        let size = (r.u32(at) as usize).saturating_mul(2);
        let f = r.u16(at + 4);
        if size < 6 || size > b.len() - at || f == 0 {
            break;
        }
        let d = at + 6;
        // WMF stores parameters last-first: (y, x).
        let pt = |i: usize| Point::new(r.i16(i + 2) as f64, r.i16(i) as f64);
        // bottom, right, top, left
        let rect = |i: usize| Rect::new(r.i16(i + 6) as f64, r.i16(i + 4) as f64, r.i16(i + 2) as f64, r.i16(i) as f64);
        match f {
            0x0626 if r.u16(d) == 15 && r.u32(d + 4) == 0x4346_4D57 && r.u32(d + 8) == 1 => {
                better.extend(b.get(d + 38..(d + 38).saturating_add(r.u32(d + 26) as usize)).unwrap_or_default());
                if r.u32(d + 30) == 0 && better.len() >= r.u32(d + 34) as usize {
                    if let Some(p) = import_emf(&better, whole).ok().filter(|p| !p.0.is_empty()) {
                        return Ok(p);
                    }
                }
            }
            0x020B => st.win_org = pt(d),
            0x020C => {
                st.win_ext = (r.i16(d + 2) as f64, r.i16(d) as f64);
                // Without a viewport of its own (a picture cached by an OLE object), the window maps 1:1.
                if !vp_set {
                    st.vp_ext = st.win_ext;
                    whole = whole.or(Some((st.win_ext.0.abs() * 0.75, st.win_ext.1.abs() * 0.75)).filter(|w| w.0 > 0.0 && w.1 > 0.0));
                }
            }
            0x020E => {
                st.vp_ext = (r.i16(d + 2) as f64, r.i16(d) as f64);
                vp_set = true;
            }
            0x020D => st.vp_org = pt(d),
            0x0102 => st.back.1 = r.u16(d) == 2,
            0x0103 => st.map_mode = r.u16(d) as u32,
            0x0106 => st.even_odd = r.u16(d) == 1,
            0x0108 => st.spread = r.i16(d) as f64,
            0x012E => st.align = r.u16(d) as u32,
            0x0201 => st.back.0 = rgb(r.u32(d)),
            0x0209 => st.text_color = rgb(r.u32(d)),
            0x001E => saved.push(st.clone()),
            0x0127 => {
                let n = r.i16(d);
                let keep = if n < 0 { saved.len().saturating_sub(n.unsigned_abs() as usize) } else { (n.max(1) - 1) as usize };
                if keep < saved.len() {
                    st = saved[keep].clone();
                    saved.truncate(keep);
                }
            }
            0x0415 | 0x0416 => st.cut(out.to_page(&st) * rect(d).to_path(0.1), if f == 0x0415 { 4 } else { 1 }),
            // Limitation: a region as the clip is taken as none.
            0x012C => st.clip = None,
            0x0214 => st.cur = pt(d),
            0x0213 => {
                let p = pt(d);
                out.emit(&st, poly(&[st.cur, p], false), false, true);
                st.cur = p;
            }
            0x02FA => add(&mut table, Obj::Pen(Pen::styled((r.u16(d) & 0xFF) as u32, r.i16(d + 2) as f64, rgb(r.u32(d + 6)), &[]))),
            0x02FC => add(&mut table, brush(r.u16(d) as u32, rgb(r.u32(d + 2)), r.u16(d + 6) as u32)),
            0x02FB => {
                let face = b.get(d + 18..(d + 50).min(at + size)).unwrap_or_default();
                let mut font = Font::new(&letters(face.split(|c| *c == 0).next().unwrap_or_default(), 0), r.u8(d + 17));
                (font.height, font.turn, font.charset) = (r.i16(d) as f64, r.i16(d + 4) as f64 / 10.0, r.u8(d + 13));
                (font.bold, font.italic) = (font.bold || r.i16(d + 8) >= 600, font.italic || r.u8(d + 10) != 0);
                (font.underline, font.strike) = (r.u8(d + 11) != 0, r.u8(d + 12) != 0);
                add(&mut table, Obj::Font(Rc::new(font)));
            }
            // A pattern brush: its style, what its colours mean, then the DIB.
            0x0142 if d + 44 <= (at + size).min(b.len()) => {
                let dib = &b[d + 4..(at + size).min(b.len())];
                let bits = (r.u32(d + 4) as usize).saturating_add(4 * dib_palette_len(dib)).min(dib.len());
                add(&mut table, tiles(Some(dib.split_at(bits)), r.u16(d) == 3));
            }
            0x01F9 | 0x00F7 | 0x0142 | 0x06FF => add(&mut table, Obj::Brush(st.brush.0.clone(), st.brush.1)),
            0x012D => {
                if let Some(Some(o)) = table.get(r.u16(d) as usize) {
                    select(o, &mut st);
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
                    all.extend(poly(&pts, true));
                }
                out.emit(&st, all, true, true);
            }
            0x041B | 0x0418 | 0x061C => {
                let rect = rect(d + if f == 0x061C { 4 } else { 0 });
                let p = match f {
                    0x0418 => kurbo::Ellipse::from_rect(rect).to_path(0.1),
                    0x041B => rect.to_path(0.1),
                    _ => kurbo::RoundedRect::from_rect(rect, (r.i16(d + 2) as f64 / 2.0).abs().min(r.i16(d) as f64 / 2.0).abs()).to_path(0.1),
                };
                out.emit(&st, p, true, true);
            }
            // ARC, CHORD, PIE: the end, the start, then the box.
            0x0817 | 0x0830 | 0x081A => {
                let kind = [0x0817, 0x0830, 0x081A].iter().position(|k| *k == f).unwrap_or(0) as u8;
                out.emit(&st, arc(rect(d + 8), pt(d + 4), pt(d), false, kind), kind > 0, true);
            }
            0x0521 => {
                let n = r.u16(d) as usize;
                let s = letters(b.get(d + 2..(d + 2 + n).min(b.len())).unwrap_or_default(), st.font.charset);
                let q = d + 2 + n + (n & 1);
                out.text(&mut st, pt(q), s, &[]);
            }
            0x0A32 => {
                let (n, opts) = (r.u16(d + 4) as usize, r.u16(d + 6));
                let boxed = opts & 0x0006 != 0;
                if opts & 2 != 0 {
                    let side = |i: usize| r.i16(d + 8 + i) as f64;
                    out.area(&st, Rect::new(side(0), side(2), side(4), side(6)), Fill::Solid(st.back.0));
                }
                let s0 = d + 8 + if boxed { 8 } else { 0 };
                let s = letters(b.get(s0..(s0 + n).min(b.len())).unwrap_or_default(), st.font.charset);
                let s1 = s0 + n + (n & 1);
                let steps: Vec<f64> = if s1 + 2 * n <= at + size { (0..n).map(|i| r.i16(s1 + 2 * i) as f64).collect() } else { vec![] };
                out.text(&mut st, pt(d), s, &steps);
            }
            // PATBLT, and a blit without a picture.
            0x061D => out.blit(&st, Rect::from_origin_size(pt(d + 8), (r.i16(d + 6) as f64, r.i16(d + 4) as f64)), r.u32(d)),
            0x0940 if size == 24 => out.blit(&st, Rect::from_origin_size(pt(d + 14), (r.i16(d + 12) as f64, r.i16(d + 10) as f64)), r.u32(d)),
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
                    let split = dib_at.saturating_add(hsize).saturating_add(colours * 4).min(end);
                    out.bitmap(&st, &b[dib_at..split], &b[split..end], dest, src, Blit::Rop(r.u32(d)));
                }
            }
            _ => {}
        }
        at += size;
    }
    out.settle();
    Ok((out.shapes, out.report, whole))
}

/// Reads an EMF or WMF file into a one-page document the size of the picture.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    sized(bytes).map(|(d, r, _)| (d, r))
}

/// As [`import`], with the picture's own size (points).
pub fn sized(bytes: &[u8]) -> Result<(Document, Report, (f64, f64)), String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<(Document, Report, (f64, f64)), String> {
    let (shapes, report, whole) = if bytes.len() > 44 && u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) == 0x464D_4520 { import_emf(bytes, None)? } else { import_wmf(bytes)? };
    if shapes.is_empty() {
        return Err("the metafile has nothing this program can read".into());
    }
    let bb = shapes.iter().map(Shape::bbox).reduce(|a, b| a.union(b)).unwrap();
    let size = whole.unwrap_or((bb.x1.max(10.0), bb.y1.max(10.0)));
    // A picture that does not say how large it is gets a little room for outlines past the edge.
    let room = if whole.is_some() { 0.0 } else { 4.0 };
    let mut doc = Document::new(size.0 + room, size.1 + room);
    for (i, mut s) in shapes.into_iter().enumerate() {
        s.id = i as u64 + 1;
        doc.pages[0].layers[0].shapes.push(s);
    }
    doc.next_id = doc.pages[0].layers[0].shapes.len() as u64 + 1;
    Ok((doc, report, size))
}

/// How many palette entries follow a BITMAPINFOHEADER.
fn dib_palette_len(h: &[u8]) -> usize {
    let r = Reader { b: h };
    let (bpp, used) = (r.u16(14) as usize, r.u32(32) as usize);
    let masks = if r.u32(16) == 3 && r.u32(0) == 40 { 3 } else { 0 };
    masks + if used > 0 { used } else if bpp <= 8 { 1 << bpp } else { 0 }
}

/// A bitmap as the clipboard holds it (header, palette, rows) as a BMP file.
pub fn bmp(dib: &[u8]) -> Vec<u8> {
    let head = if dib.len() < 40 { 0 } else { Reader { b: dib }.u32(0) as usize + 4 * dib_palette_len(dib) };
    let mut f = b"BM".to_vec();
    [dib.len() as u32 + 14, 0, head as u32 + 14].iter().for_each(|v| f.extend(v.to_le_bytes()));
    f.extend(dib);
    f
}

/// Decodes an uncompressed DIB (1, 4, 8, 16, 24 or 32 bits a pixel) to
/// straight RGBA, top row first.
// Limitation: RLE-compressed bitmaps are skipped.
fn decode_dib(header: &[u8], bits: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let r = Reader { b: header };
    let hsize = r.u32(0) as usize;
    if hsize < 40 {
        return None;
    }
    let (w, hh, bpp, comp) = (r.i32(4), r.i32(8), r.u16(14) as u32, r.u32(16));
    // A whole JPEG or PNG file in place of the rows.
    if matches!(comp, 4 | 5) {
        let i = image::load_from_memory(bits).ok()?.into_rgba8();
        return Some((i.width(), i.height(), i.into_raw()));
    }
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
        // Two colours without a table: black and white.
        header.get(o..o + 3).map_or(if bpp == 1 && i == 1 { [255; 4] } else { [0, 0, 0, 255] }, |c| [c[2], c[1], c[0], 255])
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
    /// An EMF built record by record: a screen of 96 dpi, and a frame of 400 × 200 pixels (300 × 150 pt).
    fn emf(records: &[(u32, Vec<i32>)]) -> Vec<u8> {
        let mut b: Vec<u8> = vec![];
        let frame = [0, 0, (400.0 * 2540.0 / 96.0) as i32, (200.0 * 2540.0 / 96.0) as i32];
        // 9600 pixels are 2540 mm.
        for v in [1, 88, 0, 0, 400, 200].into_iter().chain(frame).chain([0x464D_4520, 0x10000, 0, 0, 1, 0, 0, 0, 9600, 9600, 2540, 2540]) {
            b.extend(v.to_le_bytes());
        }
        for (kind, d) in records.iter().chain([&(14, vec![0, 16, 20])]) {
            b.extend(kind.to_le_bytes());
            b.extend((8 + 4 * d.len() as u32).to_le_bytes());
            d.iter().for_each(|v| b.extend(v.to_le_bytes()));
        }
        b
    }

    /// EXTCREATEFONTINDIRECTW: object 1 in `face`, and its selection.
    fn font(face: &str, height: i32, turn: i32, weight: i32, italic: bool) -> [(u32, Vec<i32>); 2] {
        let mut name: Vec<u16> = face.encode_utf16().collect();
        name.resize(32, 0);
        let mut d = vec![1, height, 0, turn, turn, weight, italic as i32, 0];
        d.extend(name.chunks(2).map(|c| c[0] as i32 | (c[1] as i32) << 16));
        [(82, d), (37, vec![1])]
    }

    /// EXTTEXTOUTW of `s` at (x, y) with these steps.
    fn words(s: &str, x: i32, y: i32, steps: &[i32]) -> (u32, Vec<i32>) {
        let mut t: Vec<u16> = s.encode_utf16().collect();
        let n = t.len() as i32;
        t.resize(t.len().next_multiple_of(2), 0);
        let mut d = vec![0, 0, -1, -1, 2, 0, 0, x, y, n, 76, 0, 0, 0, -1, -1, if steps.is_empty() { 0 } else { 76 + 2 * t.len() as i32 }];
        d.extend(t.chunks(2).map(|c| c[0] as i32 | (c[1] as i32) << 16));
        d.extend(steps);
        (84, d)
    }

    fn near(a: Rect, b: Rect) -> bool {
        (a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1e-6
    }

    fn shapes_of(b: &[u8]) -> Vec<Shape> {
        import(b).unwrap().0.pages[0].layers[0].shapes.clone()
    }

    #[test]
    fn text_keeps_its_font_place_turn_and_width() {
        let mut r = font("Times New Roman", -40, 900, 700, true).to_vec();
        r.extend([(22, vec![24 | 6]), (24, vec![0xFF]), words("AB", 200, 100, &[60, 0])]);
        let s = shapes_of(&emf(&r));
        let Geometry::Text { text, size, spans, .. } = &s[0].geometry else { panic!() };
        assert_eq!((text.as_str(), s[0].fill.clone()), ("AB", Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 })));
        assert!((size - 30.0).abs() < 1e-9 && spans[0].bold && spans[0].italic, "{size} {spans:?}");
        // Centred on (150, 75) pt and running up the page: 60 units are 45 pt, half of them below.
        let c = s[0].transform.as_coeffs();
        assert!(c[0].abs() < 1e-9 && c[1] < 0.0 && (c[4] - 150.0).abs() < 1e-6 && (c[5] - 97.5).abs() < 1e-6, "{c:?}");
        // B begins 45 pt after A, whatever the last step says.
        let Geometry::Text { font, .. } = &s[0].geometry else { panic!() };
        let natural = text::carets(spans, font, *size, *size, text::Align::Left)[1].0;
        assert!((-c[1] * natural - 45.0).abs() < 1e-6, "{c:?} {natural}");
    }

    #[test]
    fn clips_keep_what_is_drawn_inside_and_go_with_the_state() {
        let boxed = |a: [i32; 4]| (43, a.to_vec());
        let r = [(33, vec![]), (30, vec![0, 0, 100, 100]), boxed([50, 50, 300, 90]), boxed([200, 10, 300, 90]), (34, vec![-1]), boxed([50, 50, 300, 90])];
        let s = shapes_of(&emf(&r));
        // The second box lies outside the clip; the last is drawn after it is gone.
        assert_eq!(s.len(), 2);
        let Geometry::Clip { frame, contents } = &s[0].geometry else { panic!() };
        assert!(contents.len() == 1 && near(frame.bbox(), Rect::new(0.0, 0.0, 75.0, 75.0)), "{:?}", frame.bbox());
        assert!(matches!(s[1].geometry, Geometry::Path(_)));
        // A slanted clip path left open, and a second one with it: both count.
        let path = |points: &[i32]| [(59, vec![]), (27, points[..2].to_vec()), (4, [&[0, 0, -1, -1, points.len() as i32 / 2], points].concat()), (60, vec![]), (67, vec![1])];
        let mut r = path(&[0, 0, 200, 0, 0, 200]).to_vec();
        r.extend(path(&[0, 0, 200, 0, 200, 200]));
        r.push(boxed([0, 0, 300, 300]));
        let s = shapes_of(&emf(&r));
        let Geometry::Clip { frame, .. } = &s[0].geometry else { panic!() };
        assert!(near(frame.bbox(), Rect::new(0.0, 0.0, 150.0, 75.0)), "{:?}", frame.bbox());
    }

    /// A page is as large as the picture's frame, blits without a picture fill their area, and dashed pens stay dashed.
    #[test]
    fn frame_fills_and_dashes() {
        let pen = (95, vec![1, 0, 0, 0, 0, 0x1_0000 | 0x200 | 1, 4, 0, 0, 0, 0]);
        let blit = (76, [vec![0, 0, 0, 0, 40, 20, 80, 40, 0x00F0_0021], vec![0; 14]].concat());
        let b = emf(&[(39, vec![2, 0, 0xFF00, 0]), (37, vec![2]), blit, pen, (37, vec![1]), (27, vec![0, 0]), (54, vec![80, 0])]);
        let (doc, _) = import(&b).unwrap();
        assert!((doc.pages[0].width - 300.0).abs() < 0.1 && (doc.pages[0].height - 150.0).abs() < 0.1);
        let s = &doc.pages[0].layers[0].shapes;
        assert!(s[0].fill == Fill::Solid(Color::Rgb { r: 0.0, g: 1.0, b: 0.0 }) && near(s[0].bbox(), Rect::new(30.0, 15.0, 90.0, 45.0)));
        let k = s[1].stroke.as_ref().unwrap();
        assert!((k.width - 3.0).abs() < 1e-9 && k.dash == [3.0, 1.0], "{k:?}");
    }

    /// Office's WMF files carry the same picture as an EMF, in parts inside comments: that one counts.
    /// Hatches keep their lines and take the background, one-bit patterns take the colours of text,
    /// and a pattern fills an ellipse too.
    #[test]
    fn hatches_and_patterns_fill() {
        let mut mono = vec![13, 2, 36, 40, 76, 32, 0x2000_0000, 40, 8, 8, 1 | 1 << 16, 0, 32, 0, 0, 0, 0];
        mono.extend([0xF0, 0xF0, 0xF0, 0xF0, 0x0F, 0x0F, 0x0F, 0x0F]);
        let v = shapes_of(&emf(&[
            (39, vec![1, 2, 0xFF, 2]),
            (37, vec![1]),
            (18, vec![1]),
            (43, vec![100, 100, 300, 200]),
            (18, vec![2]),
            (43, vec![100, 300, 300, 400]),
            (24, vec![0xFF0000]),
            (93, mono),
            (37, vec![13]),
            (42, vec![400, 100, 600, 200]),
        ]));
        let of = |s: &Shape| match &s.fill {
            Fill::Pattern(p) => match &p.tile {
                Tile::TwoColor { rows, fore, back } => (rows[0].clone(), fore.to_rgb(), back.map(|b| b.to_rgb())),
                _ => panic!("{p:?}"),
            },
            f => panic!("{f:?}"),
        };
        assert_eq!(v.len(), 3);
        assert_eq!(of(&v[0]), ("#.......".into(), [1.0, 0.0, 0.0], None));
        assert_eq!(of(&v[1]), ("#.......".into(), [1.0, 0.0, 0.0], Some([1.0; 3])));
        assert_eq!(of(&v[2]), ("####....".into(), [0.0, 0.0, 1.0], Some([1.0; 3])));
        assert!(v.iter().all(|s| s.leaves().len() > 1), "nothing drawn in the tiles");
    }

    #[test]
    fn an_emf_inside_a_wmf_is_taken() {
        let mut r = font("Arial", -40, 0, 400, false).to_vec();
        r.push(words("Δ", 40, 40, &[]));
        let (inner, outer) = (emf(&r), wmf());
        // Right after the WMF's two headers (22 + 18 bytes).
        let mut b = outer[..40].to_vec();
        let half = inner.len() / 2 & !1;
        for (i, part) in [&inner[..half], &inner[half..]].into_iter().enumerate() {
            let mut d: Vec<u8> = vec![];
            d.extend(15u16.to_le_bytes());
            d.extend((part.len() as u16 + 34).to_le_bytes());
            for v in [0x4346_4D57u32, 1, 0x10000] {
                d.extend(v.to_le_bytes());
            }
            d.extend([0; 6]);
            for v in [2, part.len() as u32, if i == 0 { (inner.len() - half) as u32 } else { 0 }, inner.len() as u32] {
                d.extend(v.to_le_bytes());
            }
            d.extend(part);
            b.extend((3 + d.len() as u32 / 2).to_le_bytes());
            b.extend(0x0626u16.to_le_bytes());
            b.extend(d);
        }
        b.extend(&outer[40..]);
        let (doc, _) = import(&b).unwrap();
        let s = &doc.pages[0].layers[0].shapes;
        assert!(matches!(&s[0].geometry, Geometry::Text { text, .. } if text == "Δ") && s.len() == 1);
        // As large as the WMF says: 3 × 3 inches.
        assert!((doc.pages[0].width - 216.0).abs() < 0.1);
    }
}
