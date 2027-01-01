//! What a PostScript program draws, written as the pages of a PDF.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use super::{Dict, E, F, Filter, Obj, Ps, R, RANGE, Slice, TYPE, V, num};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape as _, Vec2};
use lopdf::{Dictionary, Object, Stream, dictionary};
use std::fmt::Write as _;
use std::rc::Rc;

/// Device units in a point: programs round to whole ones.
const FINE: f64 = 100.0;

impl G {
    /// The next line starts anew.
    pub fn stop_line(&mut self) {
        (self.from, self.going) = (self.at.unwrap_or_default(), false);
    }
}

/// The area something is seen through, inside those before it.
pub(super) struct Clip {
    before: Option<Rc<Clip>>,
    path: Rc<BezPath>,
    even_odd: bool,
    seen: Rect,
    is_box: bool,
}

pub(super) enum Space {
    Grey,
    Rgb,
    Cmyk,
    /// The range of a and b, and white.
    Lab([f64; 4], [f64; 3]),
    Indexed(Rc<Space>, usize, Vec<u8>),
    /// Inks by name, what they look like in another space, and how.
    Inks(Vec<String>, Rc<Space>, Obj),
    Pattern(Option<Rc<Space>>),
}

impl Space {
    fn parts(&self) -> usize {
        match self {
            Space::Grey | Space::Indexed(..) => 1,
            Space::Rgb | Space::Lab(..) => 3,
            Space::Cmyk => 4,
            Space::Inks(n, ..) => n.len(),
            Space::Pattern(under) => under.as_ref().map_or(0, |u| u.parts()),
        }
    }
    fn start(&self) -> Vec<f64> {
        match self {
            Space::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Space::Inks(n, ..) => vec![1.0; n.len()],
            s => vec![0.0; s.parts()],
        }
    }
}

#[derive(Clone)]
pub(super) struct Paint {
    space: Rc<Space>,
    /// The colour space as the program gave it.
    said: Obj,
    v: Vec<f64>,
    pattern: Option<Rc<Dict>>,
}

/// The graphics state.
#[derive(Clone)]
pub(super) struct G {
    pub ctm: Affine,
    /// On the page, in device units.
    pub path: Rc<BezPath>,
    pub at: Option<Point>,
    from: Point,
    /// Lines go on from the path's last point, without a new start.
    going: bool,
    clip: Option<Rc<Clip>>,
    /// Clips kept by `clipsave`.
    clips: Vec<Option<Rc<Clip>>>,
    paint: Paint,
    width: f64,
    cap: i64,
    join: i64,
    miter: f64,
    dash: (Vec<f64>, f64),
    pub font: Option<Rc<Dict>>,
    /// The font the letter under way was shown in, when `font` is only a part of it.
    pub root: Option<Rc<Dict>>,
}

impl Default for G {
    fn default() -> G {
        let paint = Paint { space: Rc::new(Space::Grey), said: V::Null.into(), v: vec![0.0], pattern: None };
        G { ctm: Affine::scale(FINE), path: Default::default(), at: None, from: Point::ZERO, going: false, clip: None, clips: vec![], paint, width: 1.0, cap: 0, join: 0, miter: 10.0, dash: (vec![], 0.0), font: None, root: None }
    }
}

/// A letter drawn by a procedure, as one outline.
#[derive(Default)]
pub(super) struct Letter {
    pub path: BezPath,
    pub wide: Vec2,
    /// Has its own colours, or pictures: not an outline.
    pub drawn: bool,
}

/// A page's content under way: the clips open in it.
#[derive(Default)]
struct Sheet {
    text: String,
    open: Vec<Rc<Clip>>,
    /// The last filled path, where its writing starts, and how it is filled: an outline of the same is one object with it.
    filled: Option<(usize, usize, Rc<BezPath>, bool, String)>,
}

pub(super) struct Out {
    pdf: lopdf::Document,
    tree: lopdf::ObjectId,
    shared: lopdf::ObjectId,
    pages: Vec<Object>,
    /// Fonts, pictures, colours, patterns and gradients by name; all pages share them.
    names: [Dictionary; 5],
    sheet: Sheet,
    page: Rect,
    eps: bool,
    pub letter: Option<Letter>,
    patterns: std::collections::HashMap<(usize, String), String>,
    notes: std::collections::BTreeSet<&'static str>,
}

const KINDS: [&str; 5] = ["Font", "XObject", "ColorSpace", "Pattern", "Shading"];

impl Out {
    pub fn new(b: &[u8]) -> Out {
        // The size is in a comment, at the start or, where that says so, at the end.
        let numbers = |b: &[u8], key: &[u8]| -> Option<Rect> {
            let mut found = b.windows(key.len()).enumerate().filter(|(i, w)| *w == key && (*i == 0 || matches!(b[i - 1], 10 | 13))).map(|(i, _)| {
                let line = &b[i + key.len()..(i + key.len() + 200).min(b.len())];
                let line = &line[..line.iter().position(|c| matches!(c, 10 | 13)).unwrap_or(line.len())];
                let v: Vec<f64> = String::from_utf8_lossy(line).split_whitespace().filter_map(|w| w.parse().ok()).collect();
                (v.len() == 4 && v[2] > v[0] && v[3] > v[1] && v.iter().all(|v| v.abs() < 1e5)).then(|| Rect::new(v[0], v[1], v[2], v[3]))
            });
            found.find_map(|r| r)
        };
        let (head, tail) = (&b[..b.len().min(20_000)], &b[b.len().saturating_sub(20_000)..]);
        let size = [&b"%%HiResBoundingBox:"[..], b"%%BoundingBox:"].iter().find_map(|k| numbers(head, k).or_else(|| numbers(tail, k)));
        let first = &b[..b.iter().position(|c| matches!(c, 10 | 13)).unwrap_or(b.len()).min(200)];
        let eps = first.windows(4).any(|w| w == b"EPSF");
        let a4 = Rect::new(0.0, 0.0, 595.28, 841.89);
        let page = size.filter(|r| eps || !a4.inflate(1.0, 1.0).contains_rect(*r)).unwrap_or(a4);
        let mut pdf = lopdf::Document::with_version("1.7");
        let (tree, shared) = (pdf.new_object_id(), pdf.new_object_id());
        Out { pdf, tree, shared, pages: vec![], names: Default::default(), sheet: Default::default(), page, eps, letter: None, patterns: Default::default(), notes: Default::default() }
    }

    /// Puts `o` with the shared things of its kind; the name it gets.
    pub fn share(&mut self, kind: usize, o: Object) -> String {
        // (Readers do not follow a reference that is all of an object.)
        let id = o.as_reference().unwrap_or_else(|_| self.pdf.add_object(o));
        let n = format!("{}{}", ["F", "I", "C", "P", "S"][kind], self.names[kind].len());
        self.names[kind].set(n.clone(), id);
        n
    }

    pub fn add(&mut self, o: impl Into<Object>) -> lopdf::ObjectId {
        self.pdf.add_object(o)
    }
}

/// A number as PDF writes it.
fn n(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

fn six(m: Affine) -> String {
    // (A scale may be small, a place is not.)
    let [a, b, c, d, e, f] = m.as_coeffs();
    let s = |v: f64| if v.abs() < 1e-9 { "0".into() } else { format!("{v:.9}") };
    format!("{} {} {} {} {} {}", s(a), s(b), s(c), s(d), n(e), n(f))
}

fn write_path(out: &mut String, p: &BezPath, m: Affine) {
    let mut last = Point::ZERO;
    for el in p.elements() {
        match m * *el {
            PathEl::MoveTo(p) => (_ = write!(out, "{} {} m ", n(p.x), n(p.y)), last = p).1,
            PathEl::LineTo(p) => (_ = write!(out, "{} {} l ", n(p.x), n(p.y)), last = p).1,
            PathEl::QuadTo(a, p) => {
                let (b, c) = (last + (a - last) * (2.0 / 3.0), p + (a - p) * (2.0 / 3.0));
                (_ = write!(out, "{} {} {} {} {} {} c ", n(b.x), n(b.y), n(c.x), n(c.y), n(p.x), n(p.y)), last = p).1
            }
            PathEl::CurveTo(a, b, p) => (_ = write!(out, "{} {} {} {} {} {} c ", n(a.x), n(a.y), n(b.x), n(b.y), n(p.x), n(p.y)), last = p).1,
            PathEl::ClosePath => out.push_str("h "),
        }
    }
}

/// The matrix without its shift.
pub(super) fn turned(m: Affine) -> Affine {
    let [a, b, c, d, ..] = m.as_coeffs();
    Affine::new([a, b, c, d, 0.0, 0.0])
}

fn a_box(p: &BezPath) -> bool {
    let b = p.bounding_box();
    p.elements().len() <= 6 && !p.elements().iter().any(|e| matches!(e, PathEl::CurveTo(..) | PathEl::QuadTo(..))) && (p.area().abs() - b.area()).abs() <= 1e-6 * b.area()
}

pub(super) fn matrix(o: &Obj) -> R<Affine> {
    let V::Arr(a) = &o.v else { return Err(TYPE) };
    if a.len != 6 {
        return Err(RANGE);
    }
    let v = a.vec().iter().map(num).collect::<R<Vec<f64>>>()?;
    Ok(Affine::new([v[0], v[1], v[2], v[3], v[4], v[5]]))
}

pub(super) fn matrix_obj(m: Affine) -> Vec<Obj> {
    m.as_coeffs().map(|v| V::Real(v).into()).to_vec()
}

fn grey(r: f64, g: f64, b: f64) -> f64 {
    0.3 * r + 0.59 * g + 0.11 * b
}

impl Ps {
    pub(super) fn reset(&mut self) {
        let start = G { font: self.g.font.clone(), ..Default::default() };
        self.g = start;
    }

    fn place(&mut self) -> R<Point> {
        let (y, x) = (self.num()?, self.num()?);
        Ok(Point::new(x, y))
    }

    fn here(&self) -> R<Point> {
        self.g.at.ok_or(E::Err("nocurrentpoint"))
    }

    fn move_to(&mut self, p: Point) {
        (self.g.at, self.g.from, self.g.going) = (Some(p), p, false);
    }

    /// The path, with the current point in it.
    fn drawn(&mut self) -> R<&mut BezPath> {
        let p = self.here()?;
        let path = Rc::make_mut(&mut self.g.path);
        if !std::mem::replace(&mut self.g.going, true) {
            path.move_to(p);
        }
        Ok(path)
    }

    fn line_to(&mut self, p: Point) -> R {
        self.drawn()?.line_to(p);
        self.g.at = Some(p);
        Ok(())
    }

    fn curve_to(&mut self, a: Point, b: Point, p: Point) -> R {
        self.drawn()?.curve_to(a, b, p);
        self.g.at = Some(p);
        Ok(())
    }

    fn close(&mut self) {
        if std::mem::replace(&mut self.g.going, false) {
            Rc::make_mut(&mut self.g.path).close_path();
            self.g.at = Some(self.g.from);
        }
    }

    pub(super) fn new_path(&mut self) {
        (self.g.path, self.g.at, self.g.going) = (Default::default(), None, false);
    }

    pub(super) fn append(&mut self, p: &BezPath) {
        Rc::make_mut(&mut self.g.path).extend(p.iter());
        self.g.going = false;
    }

    fn arc(&mut self, back: bool) -> R {
        let (mut to, from, r) = (self.num()?, self.num()?, self.num()?);
        let c = self.place()?;
        if back {
            while to > from {
                to -= 360.0;
            }
        } else {
            while to < from {
                to += 360.0;
            }
        }
        let arc = kurbo::Arc::new(c, (r, r), from.to_radians(), (to - from).to_radians(), 0.0);
        let m = self.g.ctm;
        let start = m * (c + r * Vec2::from_angle(from.to_radians()));
        if self.g.at.is_some() { self.line_to(start)? } else { self.move_to(start) }
        // (Whole turns come out closed to the last digit.)
        for el in arc.append_iter(0.0001 * r.abs().max(1e-6)) {
            if let PathEl::CurveTo(a, b, p) = m * el {
                self.curve_to(a, b, p)?;
            }
        }
        Ok(())
    }

    /// An arc between two lines, touching both.
    fn arc_to(&mut self) -> R<[Point; 2]> {
        let r = self.num()?;
        let (b, a) = (self.place()?, self.place()?);
        let m = self.g.ctm;
        let from = m.inverse() * self.here()?;
        let (u, v) = ((from - a).normalize(), (b - a).normalize());
        let half = (u.dot(v).clamp(-1.0, 1.0)).acos() / 2.0;
        if !half.is_finite() || half.sin().abs() < 1e-6 || half.cos().abs() < 1e-6 {
            self.line_to(m * a)?;
            return Ok([a, a]);
        }
        let far = r / half.tan();
        let (t1, t2) = (a + u * far, a + v * far);
        let k = 4.0 / 3.0 * ((std::f64::consts::PI - 2.0 * half) / 4.0).tan() * r;
        self.line_to(m * t1)?;
        self.curve_to(m * (t1 - u * k), m * (t2 - v * k), m * t2)?;
        Ok([t1, t2])
    }

    fn rect_path(&mut self) -> R<BezPath> {
        let top = self.pop()?;
        let v = match &top.v {
            V::Arr(a) => a.vec().iter().map(num).collect::<R<Vec<f64>>>()?,
            V::Str(_) => return Err(TYPE),
            _ => {
                let (w, y, x) = (self.num()?, self.num()?, self.num()?);
                vec![x, y, w, num(&top)?]
            }
        };
        let mut p = BezPath::new();
        for r in v.as_chunks::<4>().0 {
            p.extend(Rect::new(r[0], r[1], r[0] + r[2], r[1] + r[3]).path_elements(0.1));
        }
        Ok(p)
    }

    // Clips

    fn clip(&mut self, path: BezPath, even_odd: bool) {
        let g = &mut self.g;
        let b = path.bounding_box();
        let is_box = a_box(&path);
        let seen = g.clip.as_ref().map_or(Affine::scale(FINE).transform_rect_bbox(self.out.page), |c| c.seen);
        if is_box && b.inflate(0.5, 0.5).contains_rect(seen) {
            return;
        }
        let (mut before, mut path, mut seen) = (g.clip.clone(), path, seen.intersect(b));
        if seen.width() <= 0.0 || seen.height() <= 0.0 {
            seen = Rect::ZERO;
        }
        // One box in another is one box.
        if is_box {
            if let Some(c) = before.clone().filter(|c| c.is_box) {
                (before, path) = (c.before.clone(), seen.to_path(0.1));
            }
        }
        g.clip = Some(Rc::new(Clip { before, path: Rc::new(path), even_odd, seen, is_box }));
    }

    /// Whether anything drawn now would be seen.
    fn seen(&self) -> bool {
        self.g.clip.as_ref().is_none_or(|c| c.seen != Rect::ZERO)
    }

    /// Opens and closes clips until those of the page are those of the state.
    fn sync(&mut self) {
        let mut want = vec![];
        let mut c = self.g.clip.clone();
        while let Some(x) = c {
            c = x.before.clone();
            want.push(x);
        }
        want.reverse();
        let s = &mut self.out.sheet;
        let same = want.iter().zip(&s.open).take_while(|(a, b)| Rc::ptr_eq(a, b)).count();
        for _ in same..s.open.len() {
            s.text.push_str("Q\n");
        }
        for c in &want[same..] {
            s.text.push_str("q ");
            write_path(&mut s.text, &c.path, Affine::scale(1.0 / FINE));
            s.text.push_str(if c.even_odd { "W* n\n" } else { "W n\n" });
        }
        s.open = want;
    }

    // Colours

    /// Runs a colour's procedure.
    fn turn_into(&mut self, f: &Obj, v: &[f64], parts: usize) -> R<Vec<f64>> {
        let depth = self.stack.len();
        self.stack.extend(v.iter().map(|v| Obj::from(V::Real(*v))));
        self.exec(Obj { v: f.v.clone(), x: true })?;
        let mut out = (0..parts).map(|_| self.num()).collect::<R<Vec<f64>>>()?;
        out.reverse();
        self.stack.truncate(depth);
        Ok(out)
    }

    /// The colour in a space every program knows.
    fn plain(&mut self, s: &Rc<Space>, v: &[f64]) -> R<(Rc<Space>, Vec<f64>)> {
        match &**s {
            Space::Indexed(base, most, table) => {
                let i = (v.first().copied().unwrap_or(0.0).max(0.0) as usize).min(*most) * base.parts();
                let lab = matches!(**base, Space::Lab(..));
                let v: Vec<f64> = (0..base.parts()).map(|k| table.get(i + k).copied().unwrap_or(0) as f64 / 255.0).collect();
                self.plain(&base.clone(), &if lab { vec![v[0] * 100.0, v[1] * 255.0 - 128.0, v[2] * 255.0 - 128.0] } else { v })
            }
            Space::Inks(_, alt, f) => {
                let v = self.turn_into(f, v, alt.parts())?;
                self.plain(&alt.clone(), &v)
            }
            _ => Ok((s.clone(), v.to_vec())),
        }
    }

    fn rgb(&mut self) -> R<[f64; 3]> {
        let (s, v) = (self.g.paint.space.clone(), self.g.paint.v.clone());
        let (s, v) = self.plain(&s, &v)?;
        Ok(match (&*s, &v[..]) {
            (Space::Grey, [g]) => [*g; 3],
            (Space::Rgb, [r, g, b]) => [*r, *g, *b],
            (Space::Cmyk, [c, m, y, k]) => [c, m, y].map(|v| 1.0 - (v + k).min(1.0)),
            (Space::Lab(..), [l, ..]) => [l / 100.0; 3],
            _ => [0.0; 3],
        })
    }

    fn space(&mut self, o: &Obj) -> R<Rc<Space>> {
        let (list, kind) = match &o.v {
            V::Arr(a) => (a.vec(), a.get(0)?),
            _ => (vec![], o.clone()),
        };
        let kind = self.as_name(&kind).ok_or(TYPE)?;
        let name = self.names[kind as usize].to_string();
        let part = |i: usize| list.get(i).cloned().ok_or(RANGE);
        Ok(Rc::new(match name.as_str() {
            "DeviceGray" | "CIEBasedA" => Space::Grey,
            "DeviceRGB" | "CIEBasedDEF" => Space::Rgb,
            "DeviceCMYK" | "CIEBasedDEFG" => Space::Cmyk,
            "CIEBasedABC" => {
                let V::Dict(d) = part(1)?.v else { return Err(TYPE) };
                let mut list = |k: &str| match self.at(&d, k).map(|o| o.v) {
                    Some(V::Arr(a)) => a.vec().iter().filter_map(|o| num(o).ok()).collect::<Vec<f64>>(),
                    _ => vec![],
                };
                match (&list("RangeABC")[..], &list("WhitePoint")[..]) {
                    ([0.0, l, a, b, c, d], [x, y, z]) if *l == 100.0 => Space::Lab([*a, *b, *c, *d], [*x, *y, *z]),
                    _ => Space::Rgb,
                }
            }
            "ICCBased" => {
                let V::Dict(d) = part(1)?.v else { return Err(TYPE) };
                match self.at(&d, "N").and_then(|o| num(&o).ok()) {
                    Some(1.0) => Space::Grey,
                    Some(4.0) => Space::Cmyk,
                    _ => Space::Rgb,
                }
            }
            "Indexed" => {
                let (base, most, table) = (self.space(&part(1)?)?, num(&part(2)?)?.clamp(0.0, 4095.0) as usize, part(3)?);
                let table = match &table.v {
                    V::Str(s) => s.vec(),
                    V::Arr(_) => {
                        let mut t = vec![];
                        for i in 0..=most {
                            t.extend(self.turn_into(&table, &[i as f64], base.parts())?.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                        }
                        t
                    }
                    _ => return Err(TYPE),
                };
                Space::Indexed(base, most, table)
            }
            "Separation" | "DeviceN" => {
                let names = match part(1)?.v {
                    V::Arr(a) => a.vec(),
                    v => vec![v.into()],
                };
                let names = names.iter().map(|o| self.as_name(o).map(|n| self.names[n as usize].to_string()).ok_or(TYPE)).collect::<R<Vec<String>>>()?;
                Space::Inks(names, self.space(&part(2)?)?, part(3)?)
            }
            "Pattern" => Space::Pattern(list.get(1).map(|o| self.space(o)).transpose()?),
            _ => {
                let known = self.category("ColorSpace").get(super::Key::Name(kind)).ok_or(E::Err("undefinedresource"))?;
                return self.space(&known);
            }
        }))
    }

    fn set_space(&mut self, o: Obj) -> R {
        let space = self.space(&o)?;
        self.g.paint = Paint { v: space.start(), space, said: o, pattern: None };
        Ok(())
    }

    fn set_plain(&mut self, name: &str, space: Space) -> R {
        let mut v = (0..space.parts()).map(|_| self.num().map(|v| v.clamp(0.0, 1.0))).collect::<R<Vec<f64>>>()?;
        v.reverse();
        let said = V::Name(self.name(name)).into();
        self.g.paint = Paint { space: Rc::new(space), said, v, pattern: None };
        self.coloured();
        Ok(())
    }

    /// A letter that sets colours is not an outline.
    fn coloured(&mut self) {
        if let Some(l) = &mut self.out.letter {
            l.drawn = true;
        }
    }

    fn set_colour(&mut self) -> R {
        let space = self.g.paint.space.clone();
        let mut pattern = None;
        if let Space::Pattern(_) = &*space {
            pattern = Some(self.dict()?);
        }
        let count = match (&*space, &pattern) {
            (Space::Pattern(_), Some(d)) if self.at(&d.clone(), "PaintType").is_none_or(|o| num(&o) != Ok(2.0)) => 0,
            _ => space.parts(),
        };
        let mut v = (0..count).map(|_| self.num()).collect::<R<Vec<f64>>>()?;
        v.reverse();
        (self.g.paint.v, self.g.paint.pattern) = (v, pattern);
        self.coloured();
        Ok(())
    }

    /// The space as PDF has it.
    fn space_pdf(&mut self, s: &Rc<Space>) -> R<Object> {
        let name = |s: &str| Object::Name(s.as_bytes().to_vec());
        Ok(match &**s {
            Space::Grey => name("DeviceGray"),
            Space::Rgb => name("DeviceRGB"),
            Space::Cmyk => name("DeviceCMYK"),
            Space::Lab(range, white) => {
                let real = |v: &[f64]| Object::Array(v.iter().map(|v| Object::Real(*v as f32)).collect());
                vec![name("Lab"), dictionary! { "WhitePoint" => real(white), "Range" => real(range) }.into()].into()
            }
            Space::Indexed(base, most, table) => vec![name("Indexed"), self.space_pdf(base)?, (*most as i64).into(), Object::string_literal(table.clone())].into(),
            Space::Inks(names, alt, f) if names.len() == 1 => {
                let mut at = |t: f64| self.turn_into(f, &[t], alt.parts());
                let ([a, mid, b], real) = ([at(0.0)?, at(0.5)?, at(1.0)?], |v: &[f64]| Object::Array(v.iter().map(|v| Object::Real(*v as f32)).collect()));
                let straight = a.iter().zip(&b).zip(&mid).all(|((a, b), m)| ((a + b) / 2.0 - m).abs() < 2e-3);
                let look: Object = if straight {
                    dictionary! { "FunctionType" => 2, "Domain" => vec![0.into(), 1.into()], "C0" => real(&a), "C1" => real(&b), "N" => 1 }.into()
                } else {
                    // Values from the lowest to the highest the space has.
                    let range: Vec<f64> = if let Space::Lab(r, _) = &**alt { [&[0.0, 100.0], &r[..]].concat() } else { [0.0, 1.0].repeat(alt.parts()) };
                    let mut data = vec![];
                    for i in 0..=64 {
                        for (v, r) in at(i as f64 / 64.0)?.iter().zip(range.as_chunks::<2>().0) {
                            data.extend(((((v - r[0]) / (r[1] - r[0])).clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes());
                        }
                    }
                    let id = self.out.add(Stream::new(dictionary! { "FunctionType" => 0, "Domain" => vec![0.into(), 1.into()], "Range" => real(&range), "Size" => vec![65.into()], "BitsPerSample" => 16 }, data));
                    id.into()
                };
                vec![name("Separation"), name(&names[0]), self.space_pdf(alt)?, look].into()
            }
            Space::Inks(_, alt, _) => self.space_pdf(alt)?,
            Space::Pattern(_) => name("Pattern"),
        })
    }

    /// The writing that sets the colour, for lines or areas. None: nothing is to be drawn.
    fn colour(&mut self, line: bool) -> R<Option<String>> {
        let p = self.g.paint.clone();
        let list = |v: &[f64]| v.iter().map(|v| n(*v) + " ").collect::<String>();
        let either = |a: &str, b: &str| if line { a.to_string() } else { b.to_string() };
        if let Some(d) = &p.pattern {
            let Some(name) = self.pattern(&d.clone())? else { return Ok(None) };
            return Ok(Some(either(&format!("/Pattern CS /{name} SCN "), &format!("/Pattern cs /{name} scn "))));
        }
        let (space, v) = match &*p.space {
            Space::Inks(names, ..) if names.iter().all(|n| n == "None") => return Ok(None),
            Space::Inks(names, ..) if names.len() == 1 && names[0] != "All" => (p.space.clone(), p.v.clone()),
            Space::Pattern(_) => return Ok(None),
            _ => self.plain(&p.space, &p.v)?,
        };
        Ok(Some(match &*space {
            Space::Grey => list(&v) + &either("G ", "g "),
            Space::Rgb => list(&v) + &either("RG ", "rg "),
            Space::Cmyk => list(&v) + &either("K ", "k "),
            _ => {
                let o = self.space_pdf(&space)?;
                // The same space again has the same name.
                let known = self.out.names[2].iter().find(|(_, id)| id.as_reference().is_ok_and(|id| self.out.pdf.get_object(id).is_ok_and(|x| *x == o))).map(|(k, _)| String::from_utf8_lossy(k).into_owned());
                let name = known.unwrap_or_else(|| self.out.share(2, o));
                either(&format!("/{name} CS {}SCN ", list(&v)), &format!("/{name} cs {}scn ", list(&v)))
            }
        }))
    }

    // Patterns and gradients

    /// A value as PDF writes it: gradients and their formulas are the same in both.
    fn pdf(&mut self, o: &Obj) -> R<Object> {
        Ok(match &o.v {
            V::Bool(b) => (*b).into(),
            V::Int(i) => (*i).into(),
            V::Real(r) => (*r as f32).into(),
            V::Name(n) => Object::Name(self.names[*n as usize].as_bytes().to_vec()),
            V::Str(s) => Object::string_literal(s.vec()),
            V::Arr(a) => {
                let v = a.vec();
                Object::Array(v.iter().map(|o| self.pdf(o)).collect::<R<Vec<Object>>>()?)
            }
            V::Dict(d) => {
                let mut to = Dictionary::new();
                let mut data = None;
                for (k, v) in d.all() {
                    let super::Key::Name(k) = k else { continue };
                    let k = self.names[k as usize].to_string();
                    match k.as_str() {
                        "ColorSpace" => {
                            let s = self.space(&v)?;
                            let s = self.space_pdf(&s)?;
                            to.set(k, s);
                        }
                        "DataSource" => {
                            let v = if let V::Arr(a) = &v.v { mesh(&a.vec(), &mut to)? } else { self.pull(&v, if let V::Str(s) = &v.v { s.len } else { usize::MAX }, None)? };
                            data = Some(v);
                        }
                        _ if k.starts_with('\0') => {}
                        _ => {
                            let v = self.pdf(&v)?;
                            if !to.has(k.as_bytes()) {
                                to.set(k, v);
                            }
                        }
                    }
                }
                match data {
                    Some(b) => self.out.add(Stream::new(to, b)).into(),
                    None => to.into(),
                }
            }
            _ => Object::Null,
        })
    }

    fn make_pattern(&mut self) -> R {
        let m = self.pop()?;
        let (m, d) = (matrix(&m)?, self.dict()?);
        let new: Rc<Dict> = Default::default();
        d.all().into_iter().for_each(|(k, v)| new.put(k, v));
        let k = self.key("\0matrix");
        new.put(k, V::Arr(Slice::new(matrix_obj(self.g.ctm * m))).into());
        self.push(V::Dict(new));
        Ok(())
    }

    fn pattern(&mut self, d: &Rc<Dict>) -> R<Option<String>> {
        let place = self.at(d, "\0matrix").ok_or(TYPE)?;
        let place = Affine::scale(1.0 / FINE) * matrix(&place)?;
        let real = |v: &[f64]| Object::Array(v.iter().map(|v| Object::Real(*v as f32)).collect());
        let under = if let Space::Pattern(Some(s)) = &*self.g.paint.space { Some(s.clone()) } else { None };
        let key = (Rc::as_ptr(d) as usize, format!("{:?}", self.g.paint.v));
        if let Some(n) = self.out.patterns.get(&key) {
            return Ok(Some(n.clone()));
        }
        let num_of = |p: &mut Ps, k: &str| p.at(d, k).and_then(|o| num(&o).ok());
        let made: Object = if num_of(self, "PatternType") == Some(2.0) {
            let s = self.at(d, "Shading").ok_or(TYPE)?;
            let s = self.pdf(&s)?;
            dictionary! { "Type" => "Pattern", "PatternType" => 2, "Shading" => s, "Matrix" => real(&place.as_coeffs()) }.into()
        } else {
            let (b, x, y) = (self.at(d, "BBox").ok_or(TYPE)?, num_of(self, "XStep").ok_or(TYPE)?, num_of(self, "YStep").ok_or(TYPE)?);
            let V::Arr(b) = &b.v else { return Err(TYPE) };
            let b = b.vec().iter().map(num).collect::<R<Vec<f64>>>()?;
            let body = self.at(d, "PaintProc").ok_or(TYPE)?;
            // The tile is a page of its own.
            let (sheet, page) = (std::mem::take(&mut self.out.sheet), self.out.page);
            let letter = self.out.letter.take();
            let before = self.g.clone();
            let mut g = G { font: before.font.clone(), ..Default::default() };
            if let Some(s) = under {
                g.paint = Paint { space: s, said: V::Null.into(), v: before.paint.v.clone(), pattern: None };
            }
            self.g = g;
            let depth = self.gs.len();
            self.out.page = Rect::new(-1e6, -1e6, 1e6, 1e6);
            self.push(V::Dict(d.clone()));
            let r = self.exec(Obj { v: body.v, x: true });
            self.gs.truncate(depth);
            self.g = before;
            // (Closes the tile's own clips.)
            let clip = self.g.clip.take();
            self.sync();
            self.g.clip = clip;
            let tile = std::mem::replace(&mut self.out.sheet, sheet);
            (self.out.page, self.out.letter) = (page, letter);
            r?;
            let shared = self.out.shared;
            Stream::new(dictionary! { "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1, "BBox" => real(&b), "XStep" => x as f32, "YStep" => y as f32, "Resources" => shared, "Matrix" => real(&place.as_coeffs()) }, tile.text.into_bytes()).into()
        };
        let name = self.out.share(3, made);
        self.out.patterns.insert(key, name.clone());
        // (Kept, so that no other gets its place in memory.)
        self.text.kept.push(d.clone());
        Ok(Some(name))
    }

    fn shade(&mut self) -> R {
        let d = self.pop()?;
        let made = self.pdf(&d)?;
        if self.out.letter.is_some() {
            self.coloured();
            return Ok(());
        }
        if !self.seen() {
            return Ok(());
        }
        let name = self.out.share(4, made);
        self.sync();
        let m = six(Affine::scale(1.0 / FINE) * self.g.ctm);
        let _ = writeln!(self.out.sheet.text, "q {m} cm /{name} sh Q");
        Ok(())
    }

    // Painting

    pub(super) fn paint(&mut self, path: Rc<BezPath>, even_odd: bool) -> R {
        if let Some(l) = &mut self.out.letter {
            // (Holes made by counting are not those of a letter.)
            l.drawn |= even_odd && path.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count() > 1;
            l.path.extend(path.iter());
            return Ok(());
        }
        if path.elements().len() < 2 || !self.seen() {
            return Ok(());
        }
        let Some(colour) = self.colour(false)? else { return Ok(()) };
        self.sync();
        let s = &mut self.out.sheet;
        let from = s.text.len();
        s.text.push_str(&colour);
        write_path(&mut s.text, &path, Affine::scale(1.0 / FINE));
        s.text.push_str(if even_odd { "f*\n" } else { "f\n" });
        s.filled = Some((from, s.text.len(), path, even_odd, colour));
        Ok(())
    }

    fn stroke(&mut self, path: Rc<BezPath>) -> R {
        let m = self.g.ctm;
        let size = m.determinant().abs().sqrt();
        if path.elements().len() < 2 || size < 1e-12 || !size.is_finite() {
            return Ok(());
        }
        if self.out.letter.is_some() {
            let p = m * curvexa_core::outline::swept(&(m.inverse() * &*path), &self.style(), 0.1 / size);
            self.out.letter.as_mut().unwrap().path.extend(p.iter());
            return Ok(());
        }
        if !self.seen() {
            return Ok(());
        }
        let Some(colour) = self.colour(true)? else { return Ok(()) };
        self.sync();
        let [a, b, c, d, ..] = m.as_coeffs();
        let even = (a * c + b * d).abs() < 1e-6 * size * size && (a.hypot(b) - c.hypot(d)).abs() < 1e-4 * size;
        // Where the pen is not round, the path is written as the program sees it.
        let (seen, k) = if even { (Affine::scale(1.0 / FINE), size / FINE) } else { (m.inverse(), 1.0) };
        let g = &self.g;
        let dash: String = g.dash.0.iter().map(|v| n(v * k) + " ").collect();
        let pen = format!("{} w {} J {} j {} M [{dash}] {} d ", n(g.width * k), g.cap.clamp(0, 2), g.join.clamp(0, 2), n(g.miter.max(1.0)), n(g.dash.1 * k));
        let s = &mut self.out.sheet;
        let filled = s.filled.take().filter(|f| even && f.1 == s.text.len() && (Rc::ptr_eq(&f.2, &path) || *f.2 == *path));
        let mut end = "S";
        match &filled {
            Some(f) => {
                s.text.truncate(f.0);
                s.text.push_str(&f.4);
                end = if f.3 { "B*" } else { "B" };
            }
            None if !even => _ = write!(s.text, "q {} cm ", six(Affine::scale(1.0 / FINE) * m)),
            None => {}
        }
        s.text.push_str(&colour);
        s.text.push_str(&pen);
        write_path(&mut s.text, &path, seen);
        s.text.push_str(end);
        s.text.push_str(if even { "\n" } else { " Q\n" });
        Ok(())
    }

    /// More drawn than anyone can use: the path, or the page.
    pub(super) fn much(&self) -> bool {
        self.g.path.elements().len() > 5_000_000 || self.out.sheet.text.len() > 48 << 20 || self.out.pages.len() > 5000
    }

    fn style(&self) -> kurbo::Stroke {
        let g = &self.g;
        let cap = [kurbo::Cap::Butt, kurbo::Cap::Round, kurbo::Cap::Square][g.cap.clamp(0, 2) as usize];
        let join = [kurbo::Join::Miter, kurbo::Join::Round, kurbo::Join::Bevel][g.join.clamp(0, 2) as usize];
        let s = kurbo::Stroke::new(g.width).with_caps(cap).with_join(join).with_miter_limit(g.miter);
        if g.dash.0.iter().sum::<f64>() > 0.0 { s.with_dashes(g.dash.1, g.dash.0.clone()) } else { s }
    }

    /// Letters of one font, by code, each with where it stands.
    pub(super) fn letters(&mut self, font: &str, line: &[(u8, Affine)]) -> R {
        if !self.seen() || line.is_empty() {
            return Ok(());
        }
        let Some(colour) = self.colour(false)? else { return Ok(()) };
        self.sync();
        let s = &mut self.out.sheet;
        let _ = write!(s.text, "{colour}BT /{font} 1 Tf ");
        for (code, m) in line {
            let _ = write!(s.text, "{} Tm <{code:02x}> Tj ", six(Affine::scale(1.0 / FINE) * *m));
        }
        s.text.push_str("ET\n");
        Ok(())
    }

    // Pictures

    /// The samples of a picture: one source, or one for each part of the colour.
    fn samples(&mut self, sources: &[Obj], w: usize, h: usize, bits: usize, parts: usize) -> R<Vec<u8>> {
        let row = |parts: usize| (w * bits * parts).div_ceil(8);
        let need = row(if sources.len() > 1 { 1 } else { parts }).checked_mul(h).filter(|n| *n < 1 << 32).ok_or(E::Err("limitcheck"))?;
        let mut out = if let [one] = sources {
            self.pull(one, need, None)?
        } else {
            // Procedures give their parts in turn, a piece at a time.
            let mut each = vec![vec![]; sources.len()];
            if sources.iter().all(|s| matches!(s.v, V::Arr(_))) {
                'all: while each[sources.len() - 1].len() < need {
                    for (s, to) in sources.iter().zip(&mut each) {
                        self.exec(Obj { v: s.v.clone(), x: true })?;
                        let b = self.str()?.vec();
                        if b.is_empty() {
                            break 'all;
                        }
                        to.extend(b);
                    }
                }
            } else {
                for (s, to) in sources.iter().zip(&mut each) {
                    *to = self.pull(s, need, None)?;
                }
            }
            // As one, a byte a sample.
            let one = |b: &[u8], y: usize, x: usize| sample(b, row(1), bits, y, x);
            (0..h).flat_map(|y| (0..w).map(move |x| (y, x))).flat_map(|(y, x)| each.iter().map(move |b| one(b, y, x))).collect()
        };
        let need = if sources.len() > 1 { w * h * parts } else { need };
        if out.len() < need {
            self.out.notes.insert("a picture ends early");
        }
        out.resize(need, 0);
        Ok(out)
    }

    fn picture(&mut self, d: &Rc<Dict>, mask: bool, more: Option<(&str, Object)>) -> R {
        let get = |p: &mut Ps, k: &str| p.at(d, k).ok_or(E::Err("undefined"));
        let size = |p: &mut Ps, k: &str| get(p, k).and_then(|o| num(&o)).map(|v| v.max(0.0) as usize);
        let (w, h) = (size(self, "Width")?, size(self, "Height")?);
        let bits = if mask { 1 } else { size(self, "BitsPerComponent")? };
        if ![1, 2, 4, 8, 12, 16].contains(&bits) {
            return Err(RANGE);
        }
        let m = get(self, "ImageMatrix")?;
        let m = matrix(&m)?;
        let space = self.g.paint.space.clone();
        let parts = if mask { 1 } else { space.parts() };
        let source = get(self, "DataSource")?;
        let many = self.at(d, "MultipleDataSources").is_some_and(|o| matches!(o.v, V::Bool(true)));
        let sources = match &source.v {
            V::Arr(a) if many => a.vec(),
            _ => vec![source.clone()],
        };
        let decode = match self.at(d, "Decode").map(|o| o.v) {
            Some(V::Arr(a)) => Some(a.vec().iter().map(|o| num(o).map(|v| Object::Real(v as f32))).collect::<R<Vec<_>>>()?),
            _ => None,
        };
        let mut dict = dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64 };
        if let Some(v) = decode {
            dict.set("Decode", v);
        }
        if let Some((k, v)) = more {
            dict.set(k, v);
        }
        // A JPEG goes in as it is.
        let jpeg = match &source.v {
            V::File(f) if !many && !mask && bits == 8 && matches!(&*f.from.borrow(), Some((_, Filter::Jpeg))) => Some(f.clone()),
            _ => None,
        };
        let data = match jpeg.and_then(|f| f.from.borrow_mut().take()) {
            Some((from, _)) => {
                let b = self.pull(&from, 0, None).and_then(|_| match &from.v {
                    V::File(f) => {
                        let d = f.data.borrow().clone();
                        let at = f.pos.get().min(d.len());
                        let used = super::jpeg_length(&d[at..]);
                        f.pos.set(at + used);
                        Ok(d[at..at + used].to_vec())
                    }
                    V::Str(s) => Ok(s.vec()),
                    _ => self.pull(&from, usize::MAX, None),
                })?;
                dict.set("Filter", "DCTDecode");
                b
            }
            None => {
                let b = self.samples(&sources, w, h, bits, parts)?;
                // PDF has no 12 bits: the upper 8 do.
                if bits == 12 && sources.len() == 1 { (0..h).flat_map(|y| (0..w * parts).map(move |x| (y, x))).map(|(y, x)| sample(&b, (w * 12 * parts).div_ceil(8), 12, y, x)).collect() } else { b }
            }
        };
        if self.out.letter.is_some() {
            self.coloured();
            return Ok(());
        }
        if w == 0 || h == 0 || !self.seen() {
            return Ok(());
        }
        let mut colour = String::new();
        if mask {
            dict.set("ImageMask", true);
            dict.set("BitsPerComponent", 1);
            let Some(c) = self.colour(false)? else { return Ok(()) };
            colour = c;
        } else {
            dict.set("BitsPerComponent", if sources.len() > 1 || bits == 12 { 8 } else { bits as i64 });
            let s = if let Space::Inks(names, alt, f) = &*space && names.len() > 1 {
                // Several inks at once: what they look like together.
                let (parts, alt, f) = (names.len(), alt.clone(), f.clone());
                let mut known = std::collections::HashMap::new();
                let mut out = Vec::with_capacity(data.len() / parts * alt.parts());
                for px in data.chunks_exact(parts) {
                    if !known.contains_key(px) {
                        let v = self.turn_into(&f, &px.iter().map(|v| *v as f64 / 255.0).collect::<Vec<_>>(), alt.parts())?;
                        known.insert(px.to_vec(), v.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect::<Vec<u8>>());
                    }
                    out.extend(&known[px]);
                }
                let s = self.space_pdf(&alt)?;
                dict.set("ColorSpace", s);
                dict.remove(b"Decode");
                Some(out)
            } else {
                let s = self.space_pdf(&space)?;
                dict.set("ColorSpace", s);
                None
            };
            if let Some(b) = s {
                return self.put_picture(dict, b, m, w, h, colour);
            }
        }
        self.put_picture(dict, data, m, w, h, colour)
    }

    fn put_picture(&mut self, dict: Dictionary, data: Vec<u8>, m: Affine, w: usize, h: usize, colour: String) -> R {
        if m.determinant().abs() < 1e-30 {
            return Err(E::Err("undefinedresult"));
        }
        let name = self.out.share(1, Stream::new(dict, data).with_compression(false).into());
        self.sync();
        let m = Affine::scale(1.0 / FINE) * self.g.ctm * m.inverse() * Affine::new([w as f64, 0.0, 0.0, -(h as f64), 0.0, h as f64]);
        let _ = writeln!(self.out.sheet.text, "q {colour}{} cm /{name} Do Q", six(m));
        Ok(())
    }

    /// A picture with a mask or a colour that is left out.
    fn picture_of(&mut self, d: Rc<Dict>, mask: bool) -> R {
        let kind = self.at(&d, "ImageType").and_then(|o| num(&o).ok()).unwrap_or(1.0);
        if kind == 4.0 {
            let c = self.at(&d, "MaskColor").ok_or(TYPE)?;
            let V::Arr(c) = &c.v else { return Err(TYPE) };
            let c = c.vec().iter().map(num).collect::<R<Vec<f64>>>()?;
            // One value for each part, or the lowest and the highest.
            let c: Vec<Object> = if c.len() == self.g.paint.space.parts() { c.iter().flat_map(|v| [*v, *v]).map(|v| Object::Integer(v as i64)).collect() } else { c.iter().map(|v| Object::Integer(*v as i64)).collect() };
            return self.picture(&d, false, Some(("Mask", c.into())));
        }
        if kind != 3.0 {
            return self.picture(&d, mask, None);
        }
        let (Some(V::Dict(data)), Some(V::Dict(hide))) = (self.at(&d, "DataDict").map(|o| o.v), self.at(&d, "MaskDict").map(|o| o.v)) else { return Err(TYPE) };
        let way = self.at(&d, "InterleaveType").and_then(|o| num(&o).ok()).unwrap_or(3.0) as i64;
        let get = |p: &mut Ps, d: &Rc<Dict>, k: &str| p.at(d, k).and_then(|o| num(&o).ok()).map_or(0, |v| v as usize);
        let (w, h, bits) = (get(self, &data, "Width"), get(self, &data, "Height"), get(self, &data, "BitsPerComponent"));
        let (mw, mh) = (get(self, &hide, "Width"), get(self, &hide, "Height"));
        let parts = self.g.paint.space.parts();
        let copy: Rc<Dict> = Default::default();
        data.all().into_iter().for_each(|(k, v)| copy.put(k, v));
        let stencil = match way {
            // The mask's own source.
            3 => {
                let s = self.at(&hide, "DataSource").ok_or(TYPE)?;
                // (Where both read one file, the mask comes row by row before the picture; seldom.)
                self.samples(&[s], mw, mh, 1, 1)?
            }
            1 | 2 if bits == 8 => {
                let s = self.at(&data, "DataSource").ok_or(TYPE)?;
                let (mut seen, mut holes) = (Vec::with_capacity(w * h * parts), vec![]);
                if way == 1 {
                    let all = self.pull(&s, w * h * (parts + 1), None)?;
                    for row in all.chunks((w * (parts + 1)).max(1)) {
                        let mut bit = vec![0u8; w.div_ceil(8)];
                        for (x, px) in row.chunks_exact(parts + 1).enumerate() {
                            bit[x / 8] |= ((px[0] != 0) as u8) << (7 - x % 8);
                            seen.extend(&px[1..]);
                        }
                        holes.extend(bit);
                    }
                } else {
                    // So many rows of the mask before each of the picture.
                    let (rows, each) = ((mh / h.max(1)).max(1), mw.div_ceil(8));
                    let all = self.pull(&s, h * (w * parts + rows * each), None)?;
                    for piece in all.chunks((w * parts + rows * each).max(1)) {
                        let cut = (rows * each).min(piece.len());
                        holes.extend(&piece[..cut]);
                        seen.extend(&piece[cut..]);
                    }
                }
                let k = self.key("DataSource");
                copy.put(k, V::File(super::File::new(seen)).into());
                holes
            }
            _ => return Err(RANGE),
        };
        let (mw, mh) = if way == 1 { (w, h) } else { (mw, mh) };
        let mut dict = dictionary! { "Type" => "XObject", "Subtype" => "Image", "ImageMask" => true, "BitsPerComponent" => 1, "Width" => mw as i64, "Height" => mh as i64 };
        if let Some(V::Arr(a)) = self.at(&hide, "Decode").map(|o| o.v) {
            dict.set("Decode", a.vec().iter().map(|o| num(o).map(|v| Object::Real(v as f32))).collect::<R<Vec<_>>>()?);
        }
        let id = self.out.add(Stream::new(dict, stencil));
        self.picture(&copy, false, Some(("Mask", id.into())))
    }

    /// The older way: everything on the stack.
    fn picture_from(&mut self, mask: bool, coloured: bool) -> R {
        if !mask && !coloured {
            if let Some(Obj { v: V::Dict(d), .. }) = self.stack.last().cloned() {
                self.pop()?;
                return self.picture_of(d, false);
            }
        }
        if mask {
            if let Some(Obj { v: V::Dict(d), .. }) = self.stack.last().cloned() {
                self.pop()?;
                return self.picture(&d, true, None);
            }
        }
        let (parts, many) = if coloured { (self.count()?, self.bool()?) } else { (1, false) };
        let source = if many {
            let mut v = (0..parts).map(|_| self.pop()).collect::<R<Vec<Obj>>>()?;
            v.reverse();
            V::Arr(Slice::new(v)).into()
        } else {
            self.pop()?
        };
        let (m, bits, h, w) = (self.pop()?, self.pop()?, self.pop()?, self.pop()?);
        let d: Rc<Dict> = Default::default();
        let mut set = |k: &str, v: Obj| {
            let k = self.key(k);
            d.put(k, v);
        };
        for (k, v) in [("Width", w), ("Height", h), ("ImageMatrix", m), ("DataSource", source), ("MultipleDataSources", V::Bool(many).into())] {
            set(k, v);
        }
        if mask {
            // Whether the ones are painted, or the zeros.
            let ones = matches!(bits.v, V::Bool(true));
            set("Decode", V::Arr(Slice::new(if ones { vec![V::Int(1).into(), V::Int(0).into()] } else { vec![V::Int(0).into(), V::Int(1).into()] })).into());
            return self.picture(&d, true, None);
        }
        set("BitsPerComponent", bits);
        let before = self.g.paint.clone();
        self.g.paint.space = Rc::new([Space::Grey, Space::Rgb, Space::Cmyk].into_iter().find(|s| s.parts() == parts).ok_or(RANGE)?);
        let r = self.picture(&d, false, None);
        self.g.paint = before;
        r
    }

    // Pages

    fn page_done(&mut self) {
        let clip = self.g.clip.take();
        self.sync();
        self.g.clip = clip;
        let sheet = std::mem::take(&mut self.out.sheet);
        if sheet.text.is_empty() {
            return;
        }
        let o = &mut self.out;
        let c = o.pdf.add_object(Stream::new(Dictionary::new(), sheet.text.into_bytes()));
        let b = [o.page.x0, o.page.y0, o.page.x1, o.page.y1].map(|v| Object::Real(v as f32)).to_vec();
        let id = o.pdf.add_object(dictionary! { "Type" => "Page", "Parent" => o.tree, "Contents" => c, "Resources" => o.shared, "MediaBox" => b });
        o.pages.push(id.into());
    }

    fn show_page(&mut self) -> R {
        self.page_done();
        self.reset();
        // What comes after the one page of an EPS is not on it.
        if self.out.eps && !self.out.pages.is_empty() { Err(E::Quit) } else { Ok(()) }
    }

    pub(super) fn finish(mut self, stopped: String) -> Result<(Vec<u8>, String), String> {
        self.page_done();
        self.write_fonts();
        let mut o = self.out;
        let mut notes: Vec<String> = o.notes.iter().map(|s| s.to_string()).collect();
        if o.pages.is_empty() {
            return Err(if stopped.is_empty() { "the file draws nothing".into() } else { format!("the PostScript program does not run: {stopped}") });
        }
        if !stopped.is_empty() {
            notes.insert(0, format!("error in the PostScript program ({stopped}): what comes after it is missing"));
        }
        let mut shared = Dictionary::new();
        for (k, d) in KINDS.iter().zip(o.names) {
            shared.set(*k, d);
        }
        o.pdf.objects.insert(o.shared, shared.into());
        let count = o.pages.len() as i64;
        o.pdf.objects.insert(o.tree, dictionary! { "Type" => "Pages", "Kids" => o.pages, "Count" => count }.into());
        let cat = o.pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => o.tree });
        o.pdf.trailer.set("Root", cat);
        let mut b = vec![];
        o.pdf.save_to(&mut b).map_err(|e| e.to_string())?;
        Ok((b, notes.join("; ")))
    }

    pub(super) fn note(&mut self, s: &'static str) {
        self.out.notes.insert(s);
    }

    fn numbers(&mut self, v: &[f64]) -> R {
        self.stack.extend(v.iter().map(|v| Obj::from(V::Real(*v))));
        Ok(())
    }

    /// A matrix on the stack to fill, or none.
    fn with_matrix(&mut self, f: impl FnOnce(&mut Ps) -> R<Affine>) -> R {
        if matches!(self.stack.last(), Some(Obj { v: V::Arr(_), .. })) {
            let to = self.arr()?;
            let m = f(self)?;
            to.write(0, &matrix_obj(m))?;
            self.push(V::Arr(to));
        } else {
            let m = f(self)?;
            self.g.ctm *= m;
        }
        Ok(())
    }

    /// The matrix given, or the one in use.
    fn seen_by(&mut self) -> R<Affine> {
        if let Some(o @ Obj { v: V::Arr(_), .. }) = self.stack.last().cloned() {
            self.pop()?;
            return matrix(&o);
        }
        Ok(self.g.ctm)
    }
}

/// The triangles and patches of a gradient given as numbers, as PDF has them: bytes.
fn mesh(v: &[Obj], to: &mut Dictionary) -> R<Vec<u8>> {
    // ponytail: read as free triangles in one colour space of three parts; lattices and patches given so are not seen in files.
    let v = v.iter().map(num).collect::<R<Vec<f64>>>()?;
    let parts = 3;
    let (lo, hi) = v.chunks_exact(3 + parts).flat_map(|c| [c[1], c[2]]).fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    if lo >= hi {
        return Err(RANGE);
    }
    let mut b = vec![];
    for c in v.chunks_exact(3 + parts) {
        b.push(c[0] as u8);
        c[1..3].iter().for_each(|v| b.extend(((((v - lo) / (hi - lo)) * u32::MAX as f64).round() as u32).to_be_bytes()));
        c[3..].iter().for_each(|v| b.push((v.clamp(0.0, 1.0) * 255.0).round() as u8));
    }
    to.set("BitsPerCoordinate", 32);
    to.set("BitsPerComponent", 8);
    to.set("BitsPerFlag", 8);
    to.set("Decode", [lo, hi, lo, hi, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0].map(|v| Object::Real(v as f32)).to_vec());
    Ok(b)
}

/// The upper 8 bits of a sample, or all it has spread over them.
fn sample(b: &[u8], row: usize, bits: usize, y: usize, x: usize) -> u8 {
    let at = y * row + x * bits / 8;
    let v = |i: usize| b.get(i).copied().unwrap_or(0) as u32;
    match bits {
        8 | 16 => v(at) as u8,
        12 => if x % 2 == 0 { v(at) as u8 } else { (v(at) << 4 | v(at + 1) >> 4) as u8 },
        _ => ((v(at) >> (8 - bits - x * bits % 8) & ((1 << bits) - 1)) * 255 / ((1 << bits) - 1)) as u8,
    }
}

fn hsb(h: f64, s: f64, b: f64) -> [f64; 3] {
    [5.0, 3.0, 1.0].map(|k: f64| {
        let k = (k + h * 6.0) % 6.0;
        b - b * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

pub(super) const DRAWING: &[(&str, F)] = &[
    ("gsave", |p| {
        if p.gs.len() > 100_000 {
            return Err(E::Err("limitcheck"));
        }
        p.gs.push(p.g.clone());
        Ok(())
    }),
    ("grestore", |p| {
        // Those of before a save stay.
        if p.gs.len() > p.saves.last().map_or(0, |s| s.0) {
            p.g = p.gs.pop().unwrap();
        } else if let Some(s) = p.saves.last() {
            p.g = s.1.clone();
        }
        Ok(())
    }),
    ("grestoreall", |p| {
        let depth = p.saves.last().map_or(0, |s| s.0);
        if let Some(g) = p.gs.drain(depth..).next().or(p.saves.last().map(|s| s.1.clone())) {
            p.g = g;
        }
        Ok(())
    }),
    ("initgraphics", |p| {
        p.reset();
        Ok(())
    }),
    // The way units lie on the page
    ("matrix", |p| {
        p.push(V::Arr(Slice::new(matrix_obj(Affine::IDENTITY))));
        Ok(())
    }),
    ("identmatrix", |p| {
        let a = p.arr()?;
        a.write(0, &matrix_obj(Affine::IDENTITY))?;
        p.push(V::Arr(a));
        Ok(())
    }),
    ("currentmatrix", |p| {
        let a = p.arr()?;
        a.write(0, &matrix_obj(p.g.ctm))?;
        p.push(V::Arr(a));
        Ok(())
    }),
    ("defaultmatrix", |p| {
        let a = p.arr()?;
        a.write(0, &matrix_obj(Affine::scale(FINE)))?;
        p.push(V::Arr(a));
        Ok(())
    }),
    ("setmatrix", |p| {
        let m = p.pop()?;
        p.g.ctm = matrix(&m)?;
        Ok(())
    }),
    ("initmatrix", |p| {
        p.g.ctm = Affine::scale(FINE);
        Ok(())
    }),
    ("translate", |p| p.with_matrix(|p| p.place().map(|v| Affine::translate(v.to_vec2())))),
    ("scale", |p| p.with_matrix(|p| p.place().map(|v| Affine::scale_non_uniform(v.x, v.y)))),
    ("rotate", |p| p.with_matrix(|p| p.num().map(|a| Affine::rotate(a.to_radians())))),
    ("concat", |p| {
        let m = p.pop()?;
        p.g.ctm *= matrix(&m)?;
        Ok(())
    }),
    ("concatmatrix", |p| {
        let (to, b, a) = (p.arr()?, p.pop()?, p.pop()?);
        to.write(0, &matrix_obj(matrix(&b)? * matrix(&a)?))?;
        p.push(V::Arr(to));
        Ok(())
    }),
    ("invertmatrix", |p| {
        let (to, a) = (p.arr()?, p.pop()?);
        let a = matrix(&a)?;
        if a.determinant() == 0.0 {
            return Err(E::Err("undefinedresult"));
        }
        to.write(0, &matrix_obj(a.inverse()))?;
        p.push(V::Arr(to));
        Ok(())
    }),
    ("transform", |p| {
        let m = p.seen_by()?;
        let v = m * p.place()?;
        p.numbers(&[v.x, v.y])
    }),
    ("itransform", |p| {
        let m = p.seen_by()?.inverse();
        let v = m * p.place()?;
        p.numbers(&[v.x, v.y])
    }),
    ("dtransform", |p| {
        let m = turned(p.seen_by()?);
        let v = m * p.place()?;
        p.numbers(&[v.x, v.y])
    }),
    ("idtransform", |p| {
        let m = turned(p.seen_by()?).inverse();
        let v = m * p.place()?;
        p.numbers(&[v.x, v.y])
    }),
    // Paths
    ("newpath", |p| {
        p.new_path();
        Ok(())
    }),
    ("currentpoint", |p| {
        let v = p.g.ctm.inverse() * p.here()?;
        p.numbers(&[v.x, v.y])
    }),
    ("moveto", |p| {
        let v = p.g.ctm * p.place()?;
        p.move_to(v);
        Ok(())
    }),
    ("rmoveto", |p| {
        let v = turned(p.g.ctm) * p.place()?;
        let v = p.here()? + v.to_vec2();
        p.move_to(v);
        Ok(())
    }),
    ("lineto", |p| {
        let v = p.g.ctm * p.place()?;
        p.line_to(v)
    }),
    ("rlineto", |p| {
        let v = turned(p.g.ctm) * p.place()?;
        let v = p.here()? + v.to_vec2();
        p.line_to(v)
    }),
    ("curveto", |p| {
        let m = p.g.ctm;
        let (c, b, a) = (m * p.place()?, m * p.place()?, m * p.place()?);
        p.curve_to(a, b, c)
    }),
    ("rcurveto", |p| {
        let m = turned(p.g.ctm);
        let (c, b, a) = (m * p.place()?, m * p.place()?, m * p.place()?);
        let o = p.here()?;
        p.curve_to(o + a.to_vec2(), o + b.to_vec2(), o + c.to_vec2())
    }),
    ("arc", |p| p.arc(false)),
    ("arcn", |p| p.arc(true)),
    ("arct", |p| p.arc_to().map(drop)),
    ("arcto", |p| {
        let [a, b] = p.arc_to()?;
        p.numbers(&[a.x, a.y, b.x, b.y])
    }),
    ("closepath", |p| {
        p.close();
        Ok(())
    }),
    ("rectfill", |p| {
        let r = p.rect_path()?;
        p.paint(Rc::new(p.g.ctm * r), false)
    }),
    ("rectstroke", |p| {
        let mut pen = Affine::IDENTITY;
        // Six numbers after a rectangle are the pen's matrix.
        if matches!(p.stack.last(), Some(Obj { v: V::Arr(a), .. }) if a.len == 6) {
            pen = matrix(&p.pop()?)?;
        }
        let r = p.rect_path()?;
        let m = p.g.ctm;
        p.g.ctm = m * pen;
        let r = p.stroke(Rc::new(m * r));
        p.g.ctm = m;
        r
    }),
    ("rectclip", |p| {
        let r = p.rect_path()?;
        p.clip(p.g.ctm * r, false);
        p.new_path();
        Ok(())
    }),
    ("flattenpath", |p| {
        let mut flat = BezPath::new();
        kurbo::flatten(p.g.path.iter(), 1.0, |e| flat.push(e));
        p.g.path = Rc::new(flat);
        Ok(())
    }),
    ("reversepath", |p| {
        p.g.path = Rc::new(p.g.path.reverse_subpaths());
        Ok(())
    }),
    ("strokepath", |p| {
        let m = p.g.ctm;
        let size = m.determinant().abs().sqrt().max(1e-12);
        let (path, style) = (m.inverse() * &*p.g.path, p.style());
        let long: f64 = path.segments().map(|s| (kurbo::ParamCurve::end(&s) - kurbo::ParamCurve::start(&s)).hypot()).sum();
        if long * style.dash_pattern.len() as f64 > 1e6 * style.dash_pattern.iter().sum::<f64>() {
            return Err(E::Err("limitcheck"));
        }
        let s = m * curvexa_core::outline::swept(&path, &style, 0.5 / size);
        (p.g.path, p.g.going) = (Rc::new(s), false);
        Ok(())
    }),
    ("clippath", |p| {
        let path = p.g.clip.as_ref().map(|c| c.path.clone()).unwrap_or_else(|| Rc::new(Affine::scale(FINE) * p.out.page.to_path(0.1)));
        p.new_path();
        if let Some(PathEl::MoveTo(at)) = path.elements().first() {
            p.move_to(*at);
        }
        p.g.path = path;
        Ok(())
    }),
    ("pathbbox", |p| {
        let mut b = if p.g.path.elements().is_empty() { Rect::from_points(p.here()?, p.here()?) } else { p.g.path.control_box() };
        if let Some(at) = p.g.at.filter(|_| !p.g.going) {
            b = b.union_pt(at);
        }
        let b = p.g.ctm.inverse().transform_rect_bbox(b);
        p.numbers(&[b.x0, b.y0, b.x1, b.y1])
    }),
    ("setbbox", |p| p.place().and_then(|_| p.place()).map(drop)),
    ("ucache", |_| Ok(())),
    ("uappend", |p| {
        let o = p.pop()?;
        p.exec(Obj { v: o.v, x: true })
    }),
    ("pathforall", |p| {
        let (close, curve, line, start) = (p.pop()?, p.pop()?, p.pop()?, p.pop()?);
        let (path, m) = (p.g.path.clone(), p.g.ctm.inverse());
        for el in path.elements() {
            let body = match m * *el {
                PathEl::MoveTo(a) => (p.numbers(&[a.x, a.y])?, &start).1,
                PathEl::LineTo(a) => (p.numbers(&[a.x, a.y])?, &line).1,
                PathEl::QuadTo(a, b) => (p.numbers(&[a.x, a.y, a.x, a.y, b.x, b.y])?, &curve).1,
                PathEl::CurveTo(a, b, c) => (p.numbers(&[a.x, a.y, b.x, b.y, c.x, c.y])?, &curve).1,
                PathEl::ClosePath => &close,
            };
            if !p.round(body)? {
                break;
            }
        }
        Ok(())
    }),
    // Painting
    ("fill", |p| {
        let path = p.g.path.clone();
        p.paint(path, false)?;
        p.new_path();
        Ok(())
    }),
    ("eofill", |p| {
        let path = p.g.path.clone();
        p.paint(path, true)?;
        p.new_path();
        Ok(())
    }),
    ("stroke", |p| {
        let path = p.g.path.clone();
        p.stroke(path)?;
        p.new_path();
        Ok(())
    }),
    ("clip", |p| {
        let path = (*p.g.path).clone();
        p.clip(path, false);
        Ok(())
    }),
    ("eoclip", |p| {
        let path = (*p.g.path).clone();
        p.clip(path, true);
        Ok(())
    }),
    ("initclip", |p| {
        p.g.clip = None;
        Ok(())
    }),
    ("clipsave", |p| {
        if p.g.clips.len() > 1000 {
            return Err(E::Err("limitcheck"));
        }
        p.g.clips.push(p.g.clip.clone());
        Ok(())
    }),
    ("cliprestore", |p| {
        if let Some(c) = p.g.clips.pop() {
            p.g.clip = c;
        }
        Ok(())
    }),
    ("execform", |p| {
        let program = b"gsave dup /Matrix get concat dup /BBox get aload pop 2 index sub exch 3 index sub exch rectclip newpath dup /PaintProc get exec grestore";
        p.exec(Obj { v: V::Str(Slice::new(program.to_vec())), x: true })
    }),
    ("erasepage", |_| Ok(())),
    ("shfill", Ps::shade),
    ("image", |p| p.picture_from(false, false)),
    ("colorimage", |p| p.picture_from(false, true)),
    ("imagemask", |p| p.picture_from(true, false)),
    ("makepattern", Ps::make_pattern),
    ("setpattern", |p| {
        if !matches!(*p.g.paint.space, Space::Pattern(_)) {
            let under = p.g.paint.space.clone();
            let said = V::Arr(Slice::new(vec![V::Name(p.name("Pattern")).into()])).into();
            p.g.paint = Paint { space: Rc::new(Space::Pattern(Some(under))), said, v: vec![], pattern: None };
        }
        p.set_colour()
    }),
    // The pen
    ("setlinewidth", |p| {
        p.g.width = p.num()?.abs();
        Ok(())
    }),
    ("currentlinewidth", |p| p.numbers(&[p.g.width])),
    ("setlinecap", |p| {
        p.g.cap = p.int()?;
        Ok(())
    }),
    ("currentlinecap", |p| {
        p.push(V::Int(p.g.cap));
        Ok(())
    }),
    ("setlinejoin", |p| {
        p.g.join = p.int()?;
        Ok(())
    }),
    ("currentlinejoin", |p| {
        p.push(V::Int(p.g.join));
        Ok(())
    }),
    ("setmiterlimit", |p| {
        p.g.miter = p.num()?;
        Ok(())
    }),
    ("currentmiterlimit", |p| p.numbers(&[p.g.miter])),
    ("setdash", |p| {
        let (at, a) = (p.num()?, p.arr()?);
        let v = a.vec().iter().map(num).collect::<R<Vec<f64>>>()?;
        p.g.dash = if v.iter().sum::<f64>() > 0.0 { (v, at) } else { (vec![], 0.0) };
        Ok(())
    }),
    ("currentdash", |p| {
        let (v, at) = p.g.dash.clone();
        p.push(V::Arr(Slice::new(v.into_iter().map(|v| V::Real(v).into()).collect())));
        p.numbers(&[at])
    }),
    ("setflat", |p| p.num().map(drop)),
    ("currentflat", |p| p.numbers(&[1.0])),
    ("setsmoothness", |p| p.num().map(drop)),
    ("currentsmoothness", |p| p.numbers(&[0.02])),
    ("setstrokeadjust", |p| p.bool().map(drop)),
    ("currentstrokeadjust", |p| {
        p.push(V::Bool(false));
        Ok(())
    }),
    // Colours
    ("setgray", |p| p.set_plain("DeviceGray", Space::Grey)),
    ("setrgbcolor", |p| p.set_plain("DeviceRGB", Space::Rgb)),
    ("setcmykcolor", |p| p.set_plain("DeviceCMYK", Space::Cmyk)),
    ("sethsbcolor", |p| {
        let (b, s, h) = (p.num()?, p.num()?, p.num()?);
        p.numbers(&hsb(h, s, b))?;
        p.set_plain("DeviceRGB", Space::Rgb)
    }),
    ("setcolorspace", |p| {
        let o = p.pop()?;
        p.set_space(o)
    }),
    ("setcolor", Ps::set_colour),
    ("currentcolor", |p| {
        let v = p.g.paint.v.clone();
        p.numbers(&v)?;
        if let Some(d) = p.g.paint.pattern.clone() {
            p.push(V::Dict(d));
        }
        Ok(())
    }),
    ("currentcolorspace", |p| {
        let o = match &p.g.paint.said.v {
            V::Arr(_) => p.g.paint.said.clone(),
            V::Null => V::Arr(Slice::new(vec![V::Name(p.name("DeviceGray")).into()])).into(),
            _ => V::Arr(Slice::new(vec![p.g.paint.said.clone()])).into(),
        };
        p.stack.push(o);
        Ok(())
    }),
    ("currentgray", |p| {
        let [r, g, b] = p.rgb()?;
        p.numbers(&[grey(r, g, b)])
    }),
    ("currentrgbcolor", |p| {
        let v = p.rgb()?;
        p.numbers(&v)
    }),
    ("currenthsbcolor", |p| {
        let [r, g, b] = p.rgb()?;
        let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
        let d = hi - lo;
        let h = if d == 0.0 { 0.0 } else if hi == r { ((g - b) / d).rem_euclid(6.0) } else if hi == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
        p.numbers(&[h / 6.0, if hi == 0.0 { 0.0 } else { d / hi }, hi])
    }),
    ("currentcmykcolor", |p| {
        let (s, v) = (p.g.paint.space.clone(), p.g.paint.v.clone());
        let (s, v) = p.plain(&s, &v)?;
        if matches!(*s, Space::Cmyk) {
            return p.numbers(&v);
        }
        let [r, g, b] = p.rgb()?;
        let k = 1.0 - r.max(g).max(b);
        p.numbers(&[1.0 - r - k, 1.0 - g - k, 1.0 - b - k, k])
    }),
    // Said to printers
    ("setoverprint", |p| p.bool().map(drop)),
    ("currentoverprint", |p| {
        p.push(V::Bool(false));
        Ok(())
    }),
    ("setscreen", |p| (0..3).try_for_each(|_| p.pop().map(drop))),
    ("currentscreen", |p| {
        p.numbers(&[60.0, 45.0])?;
        p.stack.push(Obj { v: V::Arr(Slice::new(vec![])), x: true });
        Ok(())
    }),
    ("setcolorscreen", |p| (0..12).try_for_each(|_| p.pop().map(drop))),
    ("currentcolorscreen", |p| {
        for _ in 0..4 {
            p.numbers(&[60.0, 45.0])?;
            p.stack.push(Obj { v: V::Arr(Slice::new(vec![])), x: true });
        }
        Ok(())
    }),
    ("sethalftone", |p| p.pop().map(drop)),
    ("currenthalftone", |p| {
        let d: Rc<Dict> = Default::default();
        let k = p.key("HalftoneType");
        d.put(k, V::Int(1).into());
        p.push(V::Dict(d));
        Ok(())
    }),
    ("sethalftonephase", |p| p.place().map(drop)),
    ("settransfer", |p| p.pop().map(drop)),
    ("currenttransfer", |p| {
        p.stack.push(Obj { v: V::Arr(Slice::new(vec![])), x: true });
        Ok(())
    }),
    ("setcolortransfer", |p| (0..4).try_for_each(|_| p.pop().map(drop))),
    ("currentcolortransfer", |p| {
        p.stack.extend(vec![Obj { v: V::Arr(Slice::new(vec![])), x: true }; 4]);
        Ok(())
    }),
    ("setblackgeneration", |p| p.pop().map(drop)),
    ("setundercolorremoval", |p| p.pop().map(drop)),
    ("currentblackgeneration", |p| {
        p.stack.push(Obj { v: V::Arr(Slice::new(vec![])), x: true });
        Ok(())
    }),
    ("currentundercolorremoval", |p| {
        p.stack.push(Obj { v: V::Arr(Slice::new(vec![])), x: true });
        Ok(())
    }),
    ("setcolorrendering", |p| p.pop().map(drop)),
    ("currentcolorrendering", |p| {
        p.push(V::Dict(Default::default()));
        Ok(())
    }),
    ("findcolorrendering", |p| {
        p.pop()?;
        let n = p.name("DefaultColorRendering");
        p.push(V::Name(n));
        p.push(V::Bool(false));
        Ok(())
    }),
    // Pages
    ("showpage", Ps::show_page),
    ("copypage", |_| Ok(())),
    ("setpagedevice", |p| {
        let d = p.dict()?;
        if let Some(V::Arr(a)) = p.at(&d, "PageSize").map(|o| o.v) {
            let v = a.vec().iter().map(num).collect::<R<Vec<f64>>>()?;
            if let ([w, h], false) = (&v[..], p.out.eps) {
                if *w > 0.0 && *h > 0.0 {
                    p.page_done();
                    p.out.page = Rect::new(0.0, 0.0, *w, *h);
                }
            }
        }
        Ok(())
    }),
    ("currentpagedevice", |p| {
        let d: Rc<Dict> = Default::default();
        let list = |v: [f64; 2]| V::Arr(Slice::new(v.map(|v| V::Real(v).into()).to_vec()));
        let page = p.out.page;
        for (k, v) in [("PageSize", list([page.width(), page.height()])), ("HWResolution", list([72.0 * FINE; 2])), ("Separations", V::Bool(false)), ("ProcessColorModel", V::Name(p.name("DeviceCMYK")))] {
            let k = p.key(k);
            d.put(k, v.into());
        }
        p.push(V::Dict(d));
        Ok(())
    }),
    ("nulldevice", |_| Ok(())),
];
