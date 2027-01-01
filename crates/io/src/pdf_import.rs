//! PDF import (also Illustrator files saved with PDF content). hayro runs each page and
//! hands over what it draws; here that becomes Curvexa objects: paths with their colours
//! (CMYK kept), live text where the font is installed here (outlines where it is not),
//! pictures, fountain fills, transparency, blend modes, PowerClips and soft masks.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::art::{self, Grad, Line};
use curvexa_core::{Blend, Color, Document, Fill, Geometry, Layer, Page, Shape, Stroke, text};
use hayro_interpret::encode::EncodedShadingType;
use hayro_interpret::font::{Glyph, GlyphRun, OutlineGlyph, StandardFont};
use hayro_interpret::gradient::SvgGradientKind;
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::{DecryptionError, LoadPdfError, Pdf, object};
use hayro_interpret::pattern::Pattern;
use hayro_interpret::{Function, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, FillRule, Image, ImageData, ImageDrawProps, InterpreterCache, InterpreterSettings, LumaData, MaskType, Paint, SoftMask, StrokeProps, TransformExt, interpret_page};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Default, Debug)]
pub struct Report {
    pub pages: usize,
    pub objects: usize,
    pub skipped: BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let some = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let mut s = format!("PDF: {}, {}", some(self.pages, "page"), some(self.objects, "object"));
        for (k, n) in &self.skipped {
            s.push_str(&format!("; {n} {k}"));
        }
        s
    }
    pub(crate) fn note(&mut self, what: &str) {
        *self.skipped.entry(what.to_string()).or_default() += 1;
    }
}

fn blend(b: BlendMode) -> Blend {
    use BlendMode as M;
    match b {
        M::Normal => Blend::Normal,
        M::Multiply => Blend::Multiply,
        M::Screen => Blend::Screen,
        M::Overlay => Blend::Overlay,
        M::Darken => Blend::Darken,
        M::Lighten => Blend::Lighten,
        M::ColorDodge => Blend::ColorDodge,
        M::ColorBurn => Blend::ColorBurn,
        M::HardLight => Blend::HardLight,
        M::SoftLight => Blend::SoftLight,
        M::Difference => Blend::Difference,
        M::Exclusion => Blend::Exclusion,
        M::Hue => Blend::Hue,
        M::Saturation => Blend::Saturation,
        M::Color => Blend::Color,
        M::Luminosity => Blend::Luminosity,
    }
}

/// The colour as the file gives it: CMYK and greys as inks, the rest as RGB.
// Limitation: spot colours in pictures and colour meshes come in as the RGB they look like.
fn colour(c: &hayro_interpret::color::Color) -> (Color, f64) {
    let tidy = |v: f32| (v as f64 * 1e5).round() / 1e5;
    let [r, g, b, a] = c.to_rgba().components().map(tidy);
    let v = c.components();
    let col = match c.color_space().num_components() {
        4 if v.len() == 4 => Color::Cmyk { c: tidy(v[0]), m: tidy(v[1]), y: tidy(v[2]), k: tidy(v[3]) },
        1 if (r - g).abs() < 0.004 && (g - b).abs() < 0.004 => Color::cmyk(0.0, 0.0, 0.0, curvexa_core::cms::black(r)),
        _ => Color::Rgb { r, g, b },
    };
    (col, a)
}

/// How the only ink of a colour looks at `tint`, when it is one that darkens paper (a spot colour's).
fn ink_look(s: &hayro_interpret::color::ColorSpace, tint: f32) -> Option<[f32; 3]> {
    let at = |t: f32| {
        let [r, g, b, _] = s.to_rgba(&[t], 1.0).components();
        [r, g, b]
    };
    (s.num_components() == 1 && at(0.0).iter().all(|v| *v > 0.98)).then(|| at(tint))
}

/// The spot inks of the file being read, and its fonts. The reader hands over what a spot colour
/// looks like but not its name, so on the first one the file's inks are listed with how each looks.
#[derive(Default)]
struct Spots {
    file: Arc<Vec<u8>>,
    password: String,
    /// Name, process stand-in, and the look at full strength and at half.
    known: OnceLock<Vec<(String, [f64; 4], [[f32; 3]; 2])>>,
    /// Numbered by their place in `known`, so that pages read side by side agree.
    used: Mutex<BTreeMap<u32, curvexa_core::Ink>>,
    /// Names of the fonts in the file, by the key the reader has for each, and whether a font
    /// that is built in stands in for it: the file only names it.
    fonts: OnceLock<HashMap<u128, (String, bool)>>,
}

impl Spots {
    /// The name of a font the reader gives none for (all Type 1 ones).
    fn font(&self, g: &OutlineGlyph) -> Option<(&str, bool)> {
        use siphasher::sip128::{Hasher128, SipHasher13};
        use std::hash::Hash;
        let names = self.fonts.get_or_init(|| {
            let key = |b: &[u8]| {
                let mut key = SipHasher13::new();
                (b, 0u32).hash(&mut key);
                key.finish128().as_u128()
            };
            use StandardFont::*;
            let ours = [Helvetica, HelveticaBold, HelveticaOblique, HelveticaBoldOblique, Courier, CourierBold, CourierOblique, CourierBoldOblique, TimesRoman, TimesBold, TimesItalic, TimesBoldItalic, ZapfDingBats, Symbol];
            let mut names: HashMap<_, _> = ours.iter().map(|f| (key((*f.get_font_data().0).as_ref()), (f.postscript_name().to_string(), true))).collect();
            let Ok(pdf) = open(self.file.clone(), &self.password) else { return names };
            for o in pdf.objects() {
                let object::Object::Dict(d) = o else { continue };
                let file = d.get::<object::Stream<'_>>("FontFile3").or_else(|| d.get::<object::Stream<'_>>("FontFile"));
                if let (Some(n), Some(b)) = (d.get::<object::Name<'_>>("FontName"), file.and_then(|f| f.decoded().ok())) {
                    names.insert(key(&b), (n.as_str().to_string(), false));
                }
            }
            names
        });
        names.get(&g.identifier().font_key()).map(|n| (n.0.as_str(), n.1))
    }

    /// The ink of `space` at each of `tints`.
    fn inks(&self, space: &hayro_interpret::color::ColorSpace, tints: &[f64]) -> Option<Vec<Color>> {
        let look = [ink_look(space, 1.0)?, ink_look(space, 0.5)?];
        let known = self.known.get_or_init(|| file_inks(&self.file, &self.password).unwrap_or_default());
        let mut same = known.iter().filter(|k| k.2.iter().flatten().zip(look.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.006));
        let (name, cmyk, _) = same.next()?;
        // Two inks that look alike can't be told apart: better no ink than the wrong plate.
        if same.any(|k| k.0 != *name) {
            return None;
        }
        if let Some(i) = ["Cyan", "Magenta", "Yellow", "Black"].iter().position(|p| p == name) {
            let on = |k: usize, t: f64| if k == i { t } else { 0.0 };
            return Some(tints.iter().map(|&t| Color::cmyk(on(0, t), on(1, t), on(2, t), on(3, t))).collect());
        }
        if name == "All" || name == "None" {
            return None;
        }
        let id = known.iter().position(|k| k.0.eq_ignore_ascii_case(name))? as u32 + 1;
        let mut used = self.used.lock().unwrap();
        let ink = used.entry(id).or_insert_with(|| curvexa_core::Ink { id, name: name.clone(), cmyk: *cmyk });
        Some(tints.iter().map(|&t| ink.at(t)).collect())
    }

    fn colour(&self, c: &hayro_interpret::color::Color) -> Option<Color> {
        let t = c.components().first()?.clamp(0.0, 1.0) as f64;
        self.inks(c.color_space(), &[t])?.pop()
    }

    /// Fountain fills made of what one ink looks like, back on that ink.
    fn shade(&self, space: &hayro_interpret::color::ColorSpace, shapes: &mut [Shape]) {
        if ink_look(space, 1.0).is_none() {
            return;
        }
        let looks: Vec<[f32; 3]> = (0..=1000).filter_map(|i| ink_look(space, i as f32 / 1000.0)).collect();
        let tint = |c: Color| {
            let Color::Rgb { r, g, b } = c else { return None };
            let off = |l: &[f32; 3]| (l[0] as f64 - r).abs().max((l[1] as f64 - g).abs()).max((l[2] as f64 - b).abs());
            let (i, d) = looks.iter().map(off).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))?;
            (d < 0.02).then_some(i as f64 / 1000.0)
        };
        for s in shapes {
            match &mut s.fill {
                Fill::Solid(c) => {
                    if let Some(v) = tint(*c).and_then(|t| self.inks(space, &[t])) {
                        *c = v[0];
                    }
                }
                Fill::Fountain(f) => {
                    let t: Option<Vec<f64>> = f.stops.iter().map(|s| tint(s.color)).collect();
                    if let Some((v, t)) = t.and_then(|t| Some((self.inks(space, &t)?, t))) {
                        f.stops.iter_mut().zip(v).for_each(|(s, c)| s.color = c);
                        // What bends on screen is often straight in ink: only the stops that count stay.
                        let p: Vec<(f64, f64)> = f.stops.iter().map(|s| s.pos).zip(t).collect();
                        let mut keep = vec![0];
                        while let Some(&a) = keep.last().filter(|a| **a + 1 < p.len()) {
                            let straight = |b: usize| (a..=b).all(|i| (p[a].1 + (p[b].1 - p[a].1) * (p[i].0 - p[a].0) / (p[b].0 - p[a].0).max(1e-9) - p[i].1).abs() < 0.008);
                            keep.push((a + 1..p.len()).take_while(|b| *b == a + 1 || straight(*b)).last().unwrap_or(a + 1));
                        }
                        f.stops = keep.into_iter().map(|i| f.stops[i].clone()).collect();
                        if let ([a, b], curvexa_core::fountain::Kind::Linear) = (f.stops.as_slice(), f.kind) {
                            s.fill = Fill::Linear { start: a.color, end: b.color, angle: f.angle };
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// Every spot ink the file names, as [`Spots::known`] has them. How they look is found by
/// drawing each on a page of its own making, by the same reader.
fn file_inks(file: &[u8], password: &str) -> Option<Vec<(String, [f64; 4], [[f32; 3]; 2])>> {
    use lopdf::{Dictionary, Object, Stream, dictionary};
    fn walk(o: &Object, out: &mut Vec<(String, Vec<Object>)>) {
        match o {
            Object::Array(a) => {
                let name = match a.as_slice() {
                    [Object::Name(k), Object::Name(n), _, _] if k == b"Separation" => Some(n),
                    [Object::Name(k), Object::Array(n), _, _, ..] if k == b"DeviceN" => match n.as_slice() {
                        [Object::Name(n)] => Some(n),
                        _ => None,
                    },
                    _ => None,
                };
                match name {
                    Some(n) if !out.iter().any(|x| x.1 == *a) => out.push((String::from_utf8_lossy(n).into_owned(), a.clone())),
                    Some(_) => {}
                    None => a.iter().for_each(|o| walk(o, out)),
                }
            }
            Object::Dictionary(d) => d.iter().for_each(|(_, o)| walk(o, out)),
            Object::Stream(s) => s.dict.iter().for_each(|(_, o)| walk(o, out)),
            _ => {}
        }
    }
    let mut pdf = match password {
        "" => lopdf::Document::load_mem(file),
        p => lopdf::Document::load_mem_with_options(file, lopdf::LoadOptions::with_password(p)),
    }
    .ok()?;
    let mut inks = vec![];
    pdf.objects.values().for_each(|o| walk(o, &mut inks));
    let mut spaces = Dictionary::new();
    let mut body = String::new();
    for (i, (_, a)) in inks.iter().enumerate() {
        spaces.set(format!("I{i}"), Object::Array(a.clone()));
        body.push_str(&format!("/I{i} cs 1 scn {i} 0 1 1 re f 0.5 scn {i} 1 1 1 re f "));
    }
    let (tree, w) = (pdf.new_object_id(), inks.len().max(1) as i64);
    let c = pdf.add_object(Stream::new(Dictionary::new(), body.into_bytes()));
    let page = pdf.add_object(dictionary! { "Type" => "Page", "Parent" => tree, "Contents" => c, "Resources" => dictionary! { "ColorSpace" => spaces }, "MediaBox" => vec![0.into(), 0.into(), w.into(), 2.into()] });
    pdf.objects.insert(tree, dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into());
    let cat = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    pdf.trailer = dictionary! { "Root" => cat };
    pdf.prune_objects();
    let mut bytes = vec![];
    pdf.save_to(&mut bytes).ok()?;
    let mut looks = vec![[None; 2]; inks.len()];
    struct Looks<'a>(&'a mut Vec<[Option<[f32; 3]>; 2]>, f64);
    impl<'a> Device<'a> for Looks<'_> {
        fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, _: &DrawMode) {
            let at = (props.transform * path.clone()).bounding_box().center();
            // The page is drawn with its top at 0: full strength lies in the lower row.
            if let (Paint::Color(c), Some(l)) = (&props.paint, self.0.get_mut(at.x.max(0.0) as usize)) {
                let row = (at.y < self.1 / 2.0) as usize;
                l[row] = ink_look(c.color_space(), if row == 0 { 1.0 } else { 0.5 });
            }
        }
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
        fn draw_glyph_run(&mut self, _: &GlyphRun<'_, 'a>, _: DrawProps<'a>, _: &DrawMode) {}
        fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
        fn pop_clip(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }
    let made = Pdf::new(bytes).ok()?;
    let page = made.pages().first()?;
    let cache = InterpreterCache::new();
    let mut cx = Context::new(page.initial_transform(true).to_kurbo(), Rect::new(0.0, 0.0, w as f64, 2.0), &cache, made.xref(), InterpreterSettings::default());
    interpret_page(page, &mut cx, &mut Looks(&mut looks, 2.0));
    // The process stand-in, where the file gives one: a formula with four results.
    let spaces = &page.resources().color_spaces;
    let cmyk: Vec<Option<[f64; 4]>> = (0..inks.len())
        .map(|i| {
            let f = spaces.get::<hayro_interpret::hayro_syntax::object::Array<'_>>(format!("I{i}"))?.iter::<hayro_interpret::hayro_syntax::object::Object<'_>>().nth(3)?;
            let f = Function::new(&f).filter(|f| f.num_inputs() == 1 && f.num_outputs() == 4)?;
            let mut v = [0.0; 4];
            f.eval(&[1.0], &mut v)?;
            Some(v.map(|v| v.clamp(0.0, 1.0) as f64))
        })
        .collect();
    Some(inks.into_iter().zip(cmyk).zip(looks).filter_map(|(((n, _), k), l)| Some((n, k.unwrap_or_else(|| curvexa_core::cms::inks(l[0].unwrap_or_default().map(f64::from))), [l[0]?, l[1]?]))).collect())
}

/// What the pieces drawn since are inside of.
enum Inside {
    Clip(BezPath, bool),
    Group(f64, Option<art::Mask>, Blend),
}

/// "10.", "iv)", "b." or a bullet, by itself.
pub(crate) fn list_marker(s: &str) -> bool {
    let mut letters = s.chars();
    match (letters.next(), letters.as_str()) {
        (Some(c), "") => !c.is_alphanumeric() && !c.is_ascii_punctuation() || matches!(c, '-' | '*'),
        _ => s.len() <= 6 && s.strip_suffix(['.', ')']).is_some_and(|n| n.chars().count() == 1 || n.bytes().all(|b| b.is_ascii_digit()) || n.chars().all(|c| "ivxlcIVXLC".contains(c))),
    }
}

/// Letters of one line in one look.
struct Line1 {
    /// Glyph space of the first letter (1000 units to the size, y up) to the page.
    place: Affine,
    face: Face,
    fill: Color,
    words: String,
    /// Where the last letter ends and the last ink is, in the first one's glyph space.
    end: f64,
    ink: f64,
    /// How far letters inside words stand apart beyond their own widths, and how many pairs; how wide all letters are.
    apart: f64,
    pairs: usize,
    long: f64,
    /// How long the words were, and the five above, before the dots at their end.
    undotted: (usize, f64, f64, f64, usize, f64),
}

impl Line1 {
    /// Glyph space `m` seen from this run's: its scale and where it starts, if it is not turned or slanted.
    fn sees(&self, m: Affine) -> Option<(f64, Point)> {
        let [a, b, c, d, x, y] = (self.place.inverse() * m).as_coeffs();
        (a > 0.0 && b.abs() < 0.01 * a && c.abs() < 0.01 * a && (d - a).abs() < 0.01 * a).then_some((a, Point::new(x, y)))
    }

    /// Whether a letter this far from the last one begins a word, though no space stands between them.
    fn parted(&self, gap: f64) -> bool {
        gap > 180.0 || gap > 130.0 && (self.words.ends_with([',', ';', ':']) || self.pairs > 0 && gap > self.apart / self.pairs as f64 + 100.0)
    }

    /// The room between letters, in shares of the size, that makes the words as long as the page has them:
    /// the font here may be wider or narrower than the page's. None where no two letters stand side by side.
    fn tracking(&self) -> Option<f64> {
        let span = [text::TextSpan { text: self.words.clone(), bold: self.face.bold, italic: self.face.italic, ..Default::default() }];
        let letters: Vec<bool> = self.words.chars().map(|c| !c.is_whitespace()).collect();
        let pairs = letters.windows(2).filter(|p| p[0] && p[1]).count() as f64;
        (pairs > 0.0).then_some(())?;
        let wide = |features: &[&str]| -> f64 {
            let para = text::Para { features: features.iter().map(|f| f.to_string()).collect(), ..Default::default() };
            let carets = text::carets_para(&span, &self.face.family, 1000.0, 1000.0, text::Align::Left, &para);
            carets.windows(2).zip(&letters).filter(|c| *c.1).map(|c| c.0[1].0 - c.0[0].0).sum()
        };
        // In the page's own font only the kerning differs: that is left to the spaces.
        let fit = match (self.long - wide(&["-kern"])).abs() < 3.0 * pairs {
            true => None,
            // Nor where the letters run the other way.
            false => Some((self.long + self.apart - wide(&[])) / pairs).filter(|f| f.abs() < 150.0),
        };
        let fit = fit.unwrap_or(self.apart / self.pairs.max(1) as f64);
        Some(if fit.abs() < 4.0 { 0.0 } else { fit / 1000.0 })
    }
}

/// The run whose size and height the others in the line are measured by: the one with most letters.
fn main_run(line: &[Line1]) -> &Line1 {
    line.iter().rev().max_by_key(|l| l.words.chars().filter(|c| !c.is_whitespace()).count()).unwrap()
}

#[derive(Clone, PartialEq)]
struct Face {
    family: String,
    bold: bool,
    italic: bool,
}

impl Face {
    /// `c` drawn 1000 units high in this font, y down.
    fn outline(&self, c: &str) -> BezPath {
        let spans = vec![text::TextSpan { text: c.into(), bold: self.bold, italic: self.italic, ..Default::default() }];
        Geometry::Text { text: c.into(), font: self.family.clone(), size: 1000.0, spans, align: text::Align::Left, wrap: None, para: Default::default() }.to_local_path()
    }

    /// Its box, y up, and how much of it is ink.
    fn glyph(&self, c: &str) -> (Rect, f64) {
        let p = self.outline(c);
        let b = p.bounding_box();
        (Rect::new(b.x0, -b.y1, b.x1, -b.y0), p.area().abs())
    }
}

/// Fonts found so far, and the boxes of their letters.
#[derive(Default)]
struct Faces {
    boxes: HashMap<(String, bool, bool, String), (Rect, f64)>,
    widths: HashMap<(String, bool, bool, String), f64>,
    /// Names of fonts nothing here looks like, seen on this page: all their text from there on
    /// stays outlines, not only the words with a telling letter.
    unlike: HashSet<String>,
    /// The same for the whole file, with the first page that showed it.
    first: Arc<Mutex<HashMap<String, usize>>>,
    page: usize,
    /// Names of fonts found on this page.
    found: HashSet<String>,
    /// Fonts a longer text in the file was found alike in: which one, bold, slanted. And those
    /// that a short text on this page would have needed.
    proven: Arc<Mutex<HashSet<(String, bool, bool)>>>,
    asked: HashSet<(String, bool, bool)>,
    /// Text is wanted in any case: the letters of each font and whether nothing here looks like some of them, and once
    /// the whole file is seen the face that stands in for each font that lacks one.
    lacking: Arc<Mutex<Lacking>>,
    stand_ins: Arc<OnceLock<StandIns>>,
    lacks: bool,
}

/// A letter `up` or down in pixels, 48 to the size or in a box as high and wide as any: that shows its serifs, weight
/// and slant.
fn ink(p: &BezPath, up: f64, boxed: bool) -> Option<Vec<u8>> {
    // (Room for letters that hang over.)
    let mut m = tiny_skia::Mask::new(80, 72)?;
    let b = p.bounding_box();
    // Strokes lying or standing by themselves (- l) keep their thickness.
    let fit = |long: f64| 40.0 / long.max(250.0);
    let at = if boxed { Affine::new([fit(b.width()), 0.0, 0.0, fit(b.height()) * up, 40.0, 36.0]) * Affine::translate(-b.center().to_vec2()) } else { Affine::new([0.048, 0.0, 0.0, 0.048 * up, 16.0, 54.0]) };
    m.fill_path(&curvexa_render::to_skia(&(at * p.clone()))?, tiny_skia::FillRule::Winding, true, Default::default());
    Some(m.data().to_vec())
}

fn differ(a: &[u8], b: &[u8]) -> u64 {
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b) as u64).sum()
}

/// Codes of signs that few papers use and many files give to others: \u{A2} to a phi, \u{BC} to an =, ^ to a dash.
fn doubtful(c: &str) -> bool {
    c.chars().any(|c| "^\u{A1}\u{A2}\u{A3}\u{A4}\u{A5}\u{A6}\u{A7}\u{AA}\u{AB}\u{AC}\u{B6}\u{BB}\u{BC}\u{BD}\u{BE}\u{BF}\u{D0}\u{D7}\u{DE}\u{F0}\u{F7}\u{FE}\u{20AC}".contains(c))
}

/// How unlike in shape a letter is to a face's, whatever their sizes: 0 the same, 1 nothing in common.
fn unlikeness(f: &Face, c: &str, p: &BezPath) -> f64 {
    let (Some(a), Some(b)) = (ink(p, -1.0, true), ink(&f.outline(c), 1.0, true)) else { return 1.0 };
    differ(&a, &b) as f64 / a.iter().chain(&b).map(|v| *v as u64).sum::<u64>().max(1) as f64
}

/// The same for the first letters of a text.
fn unlike(f: &Face, glyphs: &[(&OutlineGlyph, String)]) -> f64 {
    let (mut off, mut all, mut done) = (0, 0, HashSet::new());
    for (g, c) in glyphs {
        if done.len() == 8 || c.trim().is_empty() || !done.insert(c) {
            continue;
        }
        let (Some(a), Some(b)) = (ink(&g.outline(), -1.0, true), ink(&f.outline(c), 1.0, true)) else { return 1.0 };
        off += differ(&a, &b);
        all += a.iter().chain(&b).map(|v| *v as u64).sum::<u64>();
    }
    off as f64 / all.max(1) as f64
}

#[derive(Default)]
struct StandIns {
    /// The face, and whether most of the font's letters look like its: then it is a text font, and they are what they say.
    fonts: HashMap<String, (Face, bool)>,
    /// Letters of theirs that one of the standard fonts does not have: those of other scripts.
    missing: HashSet<char>,
}

type Lacking = BTreeMap<String, Used>;

/// A font in the file.
#[derive(Default)]
struct Used {
    /// Nothing here looks like some of its text.
    lacks: bool,
    /// How much text is in it.
    signs: usize,
    /// Each letter as on the first page that has it.
    letters: BTreeMap<String, (usize, BezPath)>,
}

/// The installed fonts of exactly this name.
fn called<'a>(name: Option<&'a str>) -> impl Iterator<Item = Face> + 'a {
    text::fonts().faces().filter(move |f| Some(f.post_script_name.as_str()) == name).filter_map(|f| Some(Face { family: f.families.first()?.0.clone(), bold: f.weight.0 >= 600, italic: f.style != usvg::fontdb::Style::Normal }))
}

/// The standard face whose letters cover most nearly what those of each font do.
fn stand_ins(fonts: &Lacking) -> StandIns {
    use usvg::fontdb::Family as F;
    let db = text::fonts();
    let faces: Vec<Face> = [F::Serif, F::SansSerif, F::Monospace]
        .iter()
        .flat_map(|f| [(false, false), (true, false), (false, true), (true, true)].map(|(bold, italic)| Face { family: db.family_name(f).to_string(), bold, italic }))
        .collect();
    let fonts = || fonts.iter().filter(|f| f.1.lacks);
    let letters = || fonts().flat_map(|f| f.1.letters.keys()).flat_map(|c| c.chars());
    let missing: HashSet<char> = [F::Serif, F::SansSerif, F::Monospace].into_iter().flat_map(|f| missing(f, letters())).collect();
    let mut drawn: HashMap<(usize, &str), Option<[Vec<u8>; 2]>> = HashMap::new();
    let mut all = vec![];
    for (name, Used { letters, signs, .. }) in fonts() {
        let (heavy, slanted) = says(Some(name));
        let mut off = vec![0u64; faces.len()];
        // (The first 60 in the alphabet tell enough.)
        for (c, (_, p)) in letters.iter().filter(|l| !l.0.chars().any(|c| missing.contains(&c))).take(60) {
            let (Some(page), Some(boxed)) = (ink(p, -1.0, false), ink(p, -1.0, true)) else { continue };
            for (i, f) in faces.iter().enumerate() {
                let here = drawn.entry((i, c)).or_insert_with(|| Some([ink(&f.outline(c), 1.0, false)?, ink(&f.outline(c), 1.0, true)?]));
                off[i] += here.as_ref().map_or(255 * 3000, |h| 2 * differ(&h[0], &page) + 3 * differ(&h[1], &boxed));
            }
        }
        // The best style of each family.
        let fits = |i: &usize| (faces[*i].bold || !heavy) && (faces[*i].italic || !slanted);
        let best = [0, 4, 8].map(|k| (k..k + 4).filter(fits).map(|i| (off[i], i)).min().unwrap());
        all.push((name, name.split(['-', ',']).next(), best, *signs));
    }
    // The fonts of one family (Gulliver, Gulliver-Italic) get one.
    let family = |kin: Option<&str>| (0..3).min_by_key(|k| all.iter().filter(|a| a.1 == kin).map(|a| a.2[*k].0).sum::<u64>()).unwrap();
    let main = all.iter().max_by_key(|a| a.3).map_or(0, |a| family(a.1));
    let fonts = all
        .iter()
        .map(|(name, kin, best, _)| {
            // Names often don't tell (AdvOT863180fb, AdvOTb92eb7df.I): where it is close, it is that of most of the text.
            // (Of 480 pages: up to 1.12 times as far for the slanted letters of the same family, from 1.2 for another.)
            let own = family(*kin);
            let k = if best[main].0 * 100 <= best[own].0 * 113 { main } else { own };
            let face = called(Some(name)).next().unwrap_or_else(|| faces[best[k].1].clone());
            let told = fonts().find(|f| f.0 == *name).unwrap().1.letters.iter().filter(|l| l.0.chars().all(|c| c.is_alphanumeric() && !missing.contains(&c)) && !doubtful(l.0));
            let (mut alike, mut of) = (0, 0);
            for (c, (_, p)) in told.take(60) {
                of += 1;
                alike += (unlikeness(&face, c, p) < 0.45) as usize;
            }
            (name.to_string(), (face, !name.is_empty() && of >= 3 && alike * 10 >= of * 7))
        })
        .collect();
    StandIns { fonts, missing }
}

/// The serif font, if it has all these letters.
fn serif_with(letters: impl Iterator<Item = char>) -> Option<Face> {
    use usvg::fontdb::Family::Serif;
    missing(Serif, letters).is_empty().then(|| Face { family: text::fonts().family_name(&Serif).to_string(), bold: false, italic: false })
}

/// Those of these letters that a standard font does not have.
fn missing(family: usvg::fontdb::Family<'_>, letters: impl Iterator<Item = char>) -> HashSet<char> {
    let db = text::fonts();
    let letters: HashSet<char> = letters.filter(|c| !c.is_whitespace()).collect();
    let id = db.query(&usvg::fontdb::Query { families: &[family], ..Default::default() });
    let has = id.and_then(|id| {
        db.with_face_data(id, |data, i| {
            let f = text::ttf_parser::Face::parse(data, i).ok()?;
            Some(letters.iter().copied().filter(|c| f.glyph_index(*c).is_none()).collect())
        })
    });
    has.flatten().unwrap_or(letters)
}

/// A font's name without the mark of a part of it (ABCDEF+Name); "" if it has none.
fn bare(name: Option<&str>) -> &str {
    name.map_or("", |n| n.split_once('+').map_or(n, |x| x.1))
}

/// Whether a font's name says that it is bold, and slanted.
fn says(name: Option<&str>) -> (bool, bool) {
    let any = |w: &[&str]| name.is_some_and(|n| w.iter().any(|w| n.contains(w)));
    (any(&["Bold", "Black", "Heavy"]), any(&["Italic", "Oblique"]))
}

impl Faces {
    /// How wide `c` is in a font, in thousandths of the size.
    fn width(&mut self, f: &Face, c: &str) -> f64 {
        *self.widths.entry((f.family.clone(), f.bold, f.italic, c.to_string())).or_insert_with(|| {
            let span = text::TextSpan { text: c.into(), bold: f.bold, italic: f.italic, ..Default::default() };
            text::carets(&[span], &f.family, 1000.0, 1000.0, text::Align::Left).last().map_or(0.0, |c| c.0)
        })
    }

    /// Whether an earlier page showed that nothing looks like this font.
    fn ruled_out(&self, name: &str) -> bool {
        self.first.lock().unwrap().get(name).is_some_and(|p| *p < self.page)
    }

    /// The installed font these glyphs look the same in.
    fn find(&mut self, name: Option<&str>, glyphs: &[(&OutlineGlyph, String)]) -> Option<Face> {
        // Subsets are named ABCDEF+Name.
        let name = name.map(|n| n.split_once('+').map_or(n, |x| x.1));
        if name.is_some_and(|n| self.unlike.contains(n) || self.ruled_out(n)) {
            return None;
        }
        let found = self.look(name, |style| style == says(name), glyphs, 25.0);
        if let Some(n) = name {
            if found.is_some() {
                self.found.insert(n.to_string());
            } else {
                self.unlike.insert(n.to_string());
                let mut first = self.first.lock().unwrap();
                let p = first.entry(n.to_string()).or_insert(self.page);
                *p = self.page.min(*p);
            }
        }
        found
    }

    /// The same for a font the reader has no name for, but the file: such names often say little
    /// (AdvTT5235d5a9), so text that looks alike is enough. A letter or two do by chance: they
    /// count where the name is a well-known one, or a longer text of the font was alike.
    fn find_unnamed(&mut self, name: Option<&str>, glyphs: &[(&OutlineGlyph, String)]) -> Option<Face> {
        let Some(n) = name.map(|n| n.split_once('+').map_or(n, |x| x.1)) else { return self.look(None, |_| true, glyphs, 25.0) };
        let (heavy, slanted) = says(Some(n));
        // A font in parts (AdvTT5235d5a9, AdvTT5235d5a9+fb) is one.
        let own = n.split('+').next().unwrap_or(n);
        let letters: HashSet<&str> = glyphs.iter().map(|g| g.1.trim()).filter(|c| !c.is_empty()).collect();
        if letters.len() > 3 {
            let f = self.look(Some(n), |(bold, italic)| (bold || !heavy) && (italic || !slanted), glyphs, 25.0)?;
            // Upright letters can be as wide and high as slanted ones: a style the name does not tell of must show.
            let f = if (f.bold, f.italic) == (heavy, slanted) || unlike(&f, glyphs) < 0.28 { f } else { self.look(Some(n), |style| style == (heavy, slanted), glyphs, 25.0)? };
            self.proven.lock().unwrap().insert((own.to_string(), f.bold, f.italic));
            self.found.insert(n.to_string());
            return Some(f);
        }
        let known = ["Arial", "Helvetica", "Times", "Courier", "Symbol", "Nimbus", "Liberation"].iter().any(|w| n.contains(w));
        let proven = [(false, false), (true, false), (false, true), (true, true)].map(|(b, i)| {
            let key = (own.to_string(), b, i);
            let yes = known && (b, i) == (heavy, slanted) || self.proven.lock().unwrap().contains(&key);
            if !yes {
                self.asked.insert(key);
            }
            yes
        });
        self.look(Some(n), |(bold, italic)| proven[bold as usize + 2 * italic as usize], glyphs, 25.0)
    }

    /// The face that stands in for a font nothing here looks like. Fonts of signs often have them under the codes of
    /// letters (an 8 for the degrees of 45\u{B0}): there only those come as text that look like what they say.
    fn stand_in(&mut self, name: Option<&str>, glyphs: &[(&OutlineGlyph, String)]) -> Option<Face> {
        let name = bare(name);
        let all = self.stand_ins.get()?;
        let (f, text) = all.fonts.get(name)?.clone();
        if glyphs.iter().any(|g| g.1.chars().any(|c| all.missing.contains(&c))) {
            return None;
        }
        // (Of 480 pages: wrong letters from 0.37 on, right ones up to 0.35; a small + or a low = is still one.)
        let is = |g: &(&OutlineGlyph, String)| {
            let off = unlikeness(&f, &g.1, &g.0.outline());
            if g.1.chars().any(char::is_alphanumeric) { off < 0.3 || off < 0.35 && self.far(&f, &seen(std::slice::from_ref(g))) < 150.0 } else { off < 0.5 }
        };
        (text || glyphs.iter().all(is)).then_some(f)
    }

    /// Keeps a font's letters to choose its stand-in by: all of them, as the few that nothing here looks like (a dash,
    /// an \u{F3}) tell little of the rest. Fonts without a name are many: of those only what `lacks` a face.
    fn keep(&mut self, name: Option<&str>, glyphs: &[(&OutlineGlyph, String)], lacks: bool) {
        let name = bare(name);
        if self.stand_ins.get().is_some() || name.is_empty() && !lacks {
            return;
        }
        self.lacks |= lacks;
        let mut fonts = self.lacking.lock().unwrap();
        let font = fonts.entry(name.to_string()).or_default();
        font.lacks |= lacks;
        font.signs += glyphs.len();
        for (g, c) in glyphs {
            if !c.trim().is_empty() && font.letters.get(c).is_none_or(|l| l.0 > self.page) {
                font.letters.insert(c.clone(), (self.page, g.outline()));
            }
        }
    }

    /// How far these letters are from a face's, in thousandths of the size.
    fn far(&mut self, f: &Face, seen: &[(&str, Rect, f64)]) -> f64 {
        let mut off = 0.0;
        for (c, b, ink) in seen {
            let (a, own) = *self.boxes.entry((f.family.clone(), f.bold, f.italic, c.to_string())).or_insert_with(|| f.glyph(c));
            off += ((a.x0 - b.x0).abs() + (a.x1 - b.x1).abs() + (a.y0 - b.y0).abs() + (a.y1 - b.y1).abs()) / 4.0;
            // A tenth more ink counts as much as ten thousandths of the size.
            off += 100.0 * (own - ink).abs() / own.max(*ink).max(1.0);
        }
        off / seen.len().max(1) as f64
    }

    /// The installed face most like these glyphs, no further off than `most` thousandths of the size.
    fn look(&mut self, name: Option<&str>, style: impl Fn((bool, bool)) -> bool, glyphs: &[(&OutlineGlyph, String)], most: f64) -> Option<Face> {
        let db = text::fonts();
        let mut all: Vec<Face> = called(name).collect();
        // The PDF's own standard fonts have stand-ins.
        use usvg::fontdb::Family as F;
        let kinds = [(F::SansSerif, "Helvetica"), (F::Serif, "Times"), (F::Monospace, "Courier")];
        let own = kinds.iter().position(|k| name.is_some_and(|n| n.contains(k.1)));
        for (i, (f, _)) in kinds.into_iter().enumerate() {
            if own.is_some_and(|o| o != i) {
                continue;
            }
            for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
                if style((bold, italic)) {
                    all.push(Face { family: db.family_name(&f).to_string(), bold, italic });
                }
            }
        }
        let seen = seen(glyphs);
        if all.is_empty() {
            return None;
        }
        // Nothing but spaces: any font will do.
        if seen.is_empty() {
            return all.into_iter().next();
        }
        let mut best: Option<(f64, Face)> = None;
        for f in all {
            let off = self.far(&f, &seen);
            if best.as_ref().is_none_or(|b| off < b.0) {
                best = Some((off, f));
            }
        }
        best.filter(|b| b.0 < most).map(|b| b.1)
    }
}

/// The first letters of a text, each once: their boxes, and how much of them is ink.
fn seen<'a>(glyphs: &'a [(&OutlineGlyph, String)]) -> Vec<(&'a str, Rect, f64)> {
    let mut seen: Vec<(&str, Rect, f64)> = vec![];
    for (g, c) in glyphs {
        if seen.len() < 8 && !c.trim().is_empty() && !seen.iter().any(|s| s.0 == c) {
            let p = g.outline();
            seen.push((c, p.bounding_box(), p.area().abs()));
        }
    }
    seen
}

/// Letters kept as outlines, one object for each word: a page of them one by one is
/// thousands of objects, and nothing anyone can pick up.
struct Word {
    path: BezPath,
    fill: Color,
    opacity: f64,
    /// Where the first letter sits, and where the last one ends, seen from there.
    place: Affine,
    end: f64,
}

#[derive(Default)]
struct Art {
    out: Vec<Shape>,
    open: Vec<(Inside, Vec<Shape>)>,
    /// The line of text under way, and its opacity.
    line: Vec<Line1>,
    see: f64,
    word: Option<Word>,
    /// The last word's room, for the next one.
    room: BezPath,
    faces: Faces,
    report: Report,
    /// How many things were drawn, and the last gradient with where it shows: a mask that
    /// is only a gradient is made a fade.
    drawn: usize,
    grad: Option<(Rect, Grad)>,
    page: Rect,
    spots: Arc<Spots>,
    words: Words,
}

impl Art {
    /// The colour as the file gives it, spot colours as their inks, and its opacity.
    fn colour(&self, c: &hayro_interpret::color::Color) -> (Color, f64) {
        let (look, a) = colour(c);
        (self.spots.colour(c).unwrap_or(look), a)
    }

    /// Adds finished shapes, seen through `mask` and mixed as `mode` says.
    fn put(&mut self, mut v: Vec<Shape>, mask: Option<art::Mask>, mode: Blend) {
        self.drawn += 1;
        if let Some(m) = &mask {
            v = art::mask(v, m);
        }
        if !mode.is_normal() {
            v.iter_mut().for_each(|s| s.blend = mode);
        }
        self.out.extend(v);
    }

    fn outlined(&mut self) {
        match self.words {
            Words::Alike => self.report.note("words kept as outlines (font not installed)"),
            Words::Text => self.report.note("words kept as outlines (no font here has such signs)"),
            Words::Curves => {}
        }
    }

    /// The line of text or the word under way becomes an object.
    fn flush(&mut self) {
        if let Some(w) = self.word.take() {
            self.outlined();
            self.put(vec![art::solid(&w.path, false, w.fill, w.opacity)], None, Blend::Normal);
            self.room = w.path;
            self.room.truncate(0);
        }
        let mut line = std::mem::take(&mut self.line);
        while line.last().is_some_and(|l| l.words.trim().is_empty()) {
            line.pop();
        }
        let whole = if line.len() > 1 { Self::mixed(&line) } else { None };
        let made = whole.map_or_else(|| line.iter().filter_map(Self::single).collect(), |s| vec![s]);
        for mut s in made {
            s.opacity = self.see;
            self.put(vec![s], None, Blend::Normal);
        }
    }

    /// A line in several looks as one text, if its letters can be set where the page has them.
    fn mixed(line: &[Line1]) -> Option<Shape> {
        let main = main_run(line);
        let [_, _, c, d, ..] = main.place.as_coeffs();
        let size = (1000.0 * c.hypot(d) * 1e4).round() / 1e4;
        (size > 0.0).then_some(())?;
        let k = size / 1000.0;
        // Each run's scale and place in the text, y up.
        let seen: Vec<(f64, Point)> = line.iter().map(|l| main.sees(l.place)).collect::<Option<_>>()?;
        let left = seen[0].1.x;
        // The letters of the whole line are spread as the main run's are, others only where that shows.
        let letter = main.tracking().unwrap_or(0.0);
        let bare = text::Para { char_spacing: letter * size, ..Default::default() };
        let mut spans: Vec<text::TextSpan> = line
            .iter()
            .zip(&seen)
            .map(|(l, &(scale, at))| {
                let near = |v: f64, to: f64| (v - to).abs() < 0.02;
                let up = at.y / 1000.0;
                let script = match near(scale, text::SCRIPT_SCALE) {
                    true if near(up, text::SUPER_RAISE) => text::Script::Super,
                    true if near(up, -text::SUB_DROP) => text::Script::Sub,
                    _ => text::Script::Normal,
                };
                let own = script == text::Script::Normal;
                text::TextSpan {
                    text: l.words.clone(),
                    font: (l.face.family != main.face.family).then(|| l.face.family.clone()),
                    size: (own && (scale - 1.0).abs() > 0.01).then_some((size * scale * 1e4).round() / 1e4),
                    bold: l.face.bold,
                    italic: l.face.italic,
                    script,
                    shift: if own && up.abs() > 0.005 { up * size } else { 0.0 },
                    tracking: l.tracking().map(|t| t - letter / scale).filter(|t| t.abs() > 0.006).unwrap_or(0.0),
                    color: (l.fill != main.fill).then_some(l.fill),
                    ..Default::default()
                }
            })
            .collect();
        if let Some(l) = spans.last_mut() {
            l.text.truncate(l.text.trim_end().len());
        }
        let geometry = |spans: &[text::TextSpan], word_spacing: f64| Geometry::Text { text: text::plain(spans), font: main.face.family.clone(), size, spans: spans.to_vec(), align: text::Align::Left, wrap: None, para: text::Para { word_spacing, ..bare.clone() } };
        // How much wider each run is on the page than set in its font.
        let carets = text::carets_para(&spans, &main.face.family, size, size, text::Align::Left, &bare);
        let last = line.len() - 1;
        let ink = (seen[last].1.x + line[last].ink * seen[last].0 - left) * k - geometry(&spans, 0.0).to_local_path().bounding_box().x1;
        let (mut chars, mut off) = (0, vec![0.0]);
        for i in 1..=last {
            chars += spans[i - 1].text.chars().count();
            off.push((seen[i].1.x - left) * k - carets.get(chars)?.0);
        }
        off.push(ink);
        let short: Vec<f64> = off.windows(2).map(|w| w[1] - w[0]).collect();
        // Justified lines: the words are set apart, the same throughout; what is left goes between the run's letters.
        let spaces: Vec<f64> = spans.iter().map(|s| s.text.matches(' ').count() as f64).collect();
        let all: f64 = spaces.iter().sum();
        let mut words = if all > 0.0 { short.iter().zip(&spaces).filter(|s| *s.1 > 0.0).map(|s| s.0).sum::<f64>() / all } else { 0.0 };
        if (words * all).abs() < 0.004 * size {
            words = 0.0;
        }
        let mut left_over = 0.0;
        for (i, s) in spans.iter_mut().enumerate() {
            left_over += short[i] - words * spaces[i];
            if left_over.abs() > 0.01 * size {
                let n = s.text.chars().count().max(1);
                let more = left_over / (n as f64 * size * seen[i].0);
                if more.abs() > if n == 1 { 0.7 } else { 0.15 } {
                    return None;
                }
                (s.tracking, left_over) = (s.tracking + more, 0.0);
            }
        }
        let mut s = Shape::new(geometry(&spans, words), main.place * Affine::translate((left, 0.0)) * Affine::scale_non_uniform(1.0 / k, -1.0 / k));
        (s.fill, s.stroke) = (Fill::Solid(main.fill), None);
        Some(s)
    }

    fn single(l: &Line1) -> Option<Shape> {
        if l.words.trim().is_empty() {
            return None;
        }
        // The size is how high the letters are; what is left is a turn, a slant or a stretch.
        let [_, _, c, d, ..] = l.place.as_coeffs();
        let size = (1000.0 * c.hypot(d) * 1e4).round() / 1e4;
        if size <= 0.0 {
            return None;
        }
        let words = l.words.trim_end().to_string();
        let letter = l.tracking().unwrap_or(0.0) * size;
        let made = |char_spacing: f64, word_spacing: f64| {
            let spans = if l.face.bold || l.face.italic { vec![text::TextSpan { text: words.clone(), bold: l.face.bold, italic: l.face.italic, ..Default::default() }] } else { vec![] };
            Geometry::Text { text: words.clone(), font: l.face.family.clone(), size, spans, align: text::Align::Left, wrap: None, para: text::Para { char_spacing, word_spacing, ..Default::default() } }
        };
        // Justified lines: the words are set apart until the last letter is where the page has it.
        let mut geometry = made(letter, 0.0);
        let short = l.ink * size / 1000.0 - geometry.to_local_path().bounding_box().x1;
        let (spaces, letters) = (words.matches(' ').count(), words.chars().count());
        if short.abs() > 0.004 * size && letters > 1 {
            geometry = if spaces > 0 { made(letter, short / spaces as f64) } else { made(letter + short / (letters - 1) as f64, 0.0) };
        }
        let mut s = Shape::new(geometry, l.place * Affine::scale_non_uniform(1000.0 / size, -1000.0 / size));
        (s.fill, s.stroke) = (Fill::Solid(l.fill), None);
        Some(s)
    }

    /// A soft mask, drawn on its own.
    fn soft<'a>(&mut self, m: Option<&SoftMask<'a>>) -> Option<art::Mask> {
        let m = m?;
        let mut d = Art { page: self.page, ..Default::default() };
        m.interpret(&mut d);
        d.close();
        let grad = d.grad.take().filter(|_| d.drawn == 1);
        let [r, g, b, _] = m.background_color().to_rgba().components().map(f64::from);
        Some(art::Mask { shapes: d.out, grad, luminance: matches!(m.mask_type(), MaskType::Luminosity), backdrop: 0.2126 * r + 0.7152 * g + 0.0722 * b, curve: m.transfer_function().map(|t| {
            let mut v: Vec<u8> = (0..=255).collect();
            t.apply_to(&mut v);
            v
        }) })
    }

    /// Leaves everything still open.
    fn close(&mut self) {
        self.flush();
        while !self.open.is_empty() {
            self.leave();
        }
    }

    fn enter(&mut self, i: Inside) {
        self.flush();
        self.open.push((i, std::mem::take(&mut self.out)));
    }

    fn leave(&mut self) {
        self.flush();
        let Some((i, before)) = self.open.pop() else { return };
        let v = std::mem::replace(&mut self.out, before);
        match i {
            Inside::Clip(path, even_odd) => self.out.extend(art::clip(&path, even_odd, v)),
            Inside::Group(opacity, mask, mode) => {
                let mut v = if opacity < 1.0 || !mode.is_normal() || mask.is_some() { art::group(v).into_iter().collect() } else { v };
                if let Some(m) = &mask {
                    v = art::mask(v, m);
                }
                for s in &mut v {
                    s.together = true;
                    s.opacity *= opacity;
                    s.blend = if mode.is_normal() { s.blend } else { mode };
                }
                self.out.extend(v);
            }
        }
    }

    /// The innermost clip's outline when `path` fills all of it: painting that is the same.
    fn within(&self, path: BezPath, even_odd: bool) -> (BezPath, bool) {
        if let Some((Inside::Clip(c, rule), _)) = self.open.last() {
            let (a, b) = (path.bounding_box().inflate(0.01, 0.01), c.bounding_box());
            if path.elements().len() <= 6 && a.contains(b.origin()) && a.contains(Point::new(b.x1, b.y1)) && (path.area().abs() - path.bounding_box().area()).abs() < 1.0 {
                return (c.clone(), *rule);
            }
        }
        (path, even_odd)
    }

    /// `path` (on the page) filled with `paint`.
    fn paint(&mut self, path: &BezPath, even_odd: bool, paint: &Paint<'_>) -> Vec<Shape> {
        let pattern = match paint {
            Paint::Color(c) => {
                let (c, a) = self.colour(c);
                return vec![art::solid(path, even_odd, c, a)];
            }
            Paint::Pattern(p) => p.as_ref(),
        };
        let (path, even_odd) = if matches!(pattern, Pattern::Shading(_)) { self.within(path.clone(), even_odd) } else { (path.clone(), even_odd) };
        let b = path.bounding_box();
        let mut v = match pattern {
            Pattern::Shading(p) => {
                let e = p.encode();
                let grad = match &e.shading_type {
                    EncodedShadingType::RadialAxial(g) => g.as_svg_gradient(&e, 0.008),
                    _ => None,
                };
                let grad = grad.and_then(|g| {
                    let line = match g.kind {
                        SvgGradientKind::Linear { start, end } => Line::Linear(start, end),
                        SvgGradientKind::Radial { start_center, start_radius, end_center, end_radius } if (start_center - end_center).hypot() < 1e-3 * end_radius as f64 && end_radius > start_radius => Line::Radial(end_center, start_radius as f64, end_radius as f64),
                        _ => return None,
                    };
                    Some(Grad { place: g.transform, line, stops: g.stops.iter().map(|s| (s.offset as f64, s.color.map(f64::from))).collect(), spread: Default::default() })
                });
                let v = match grad {
                    Some(g) => {
                        let seen = self.open.iter().fold(b, |r, i| if let Inside::Clip(c, _) = &i.0 { r.intersect(c.bounding_box()) } else { r });
                        // Shadings come cut off at the page's edge; they go on beyond it.
                        let (page, far) = (self.page.inflate(-0.1, -0.1), 1e6);
                        let past = |cut: bool| if cut { far } else { 0.0 };
                        let seen = Rect::new(seen.x0 - past(seen.x0 <= page.x0), seen.y0 - past(seen.y0 <= page.y0), seen.x1 + past(seen.x1 >= page.x1), seen.y1 + past(seen.y1 >= page.y1));
                        self.grad = Some((seen, g.clone()));
                        let mut v = g.paint(&path, even_odd);
                        self.spots.shade(&p.shading.color_space, &mut v);
                        v
                    }
                    // A mesh, or colours along no simple line: a picture of it.
                    None if b.width() > 0.0 && b.height() > 0.0 => {
                        let t = e.render_texture(b, (1000.0 / b.width().max(b.height())).min(2.0) as f32);
                        let img = art::picture(t.width, t.height, &t.data, t.transform * Affine::scale_non_uniform(t.width as f64, t.height as f64));
                        art::clip(&path, even_odd, img.into_iter().collect())
                    }
                    None => vec![],
                };
                (v, p.opacity)
            }
            Pattern::Tiling(t) => {
                let mut d = Art { spots: self.spots.clone(), ..Default::default() };
                t.interpret(&mut d, Affine::IDENTITY);
                d.close();
                match art::tiled(&path, even_odd, &d.out, t.bbox, (t.x_step as f64, t.y_step as f64), t.matrix) {
                    Some(v) => (v, t.opacity),
                    None => {
                        self.report.note("patterns with too many tiles left out");
                        (vec![], 1.0)
                    }
                }
            }
        };
        v.0.iter_mut().for_each(|s| s.opacity *= v.1 as f64);
        v.0
    }

    fn stroke(st: &StrokeProps, scale: f64, c: Color) -> Stroke {
        let width = st.line_width as f64;
        let mut k = Stroke::solid(c, width * scale);
        k.cap = match st.line_cap {
            kurbo::Cap::Butt => curvexa_core::Cap::Butt,
            kurbo::Cap::Round => curvexa_core::Cap::Round,
            kurbo::Cap::Square => curvexa_core::Cap::Square,
        };
        k.join = match st.line_join {
            kurbo::Join::Miter => curvexa_core::Join::Miter,
            kurbo::Join::Round => curvexa_core::Join::Round,
            kurbo::Join::Bevel => curvexa_core::Join::Bevel,
        };
        k.miter = (2.0 * (1.0 / st.miter_limit.max(1.0) as f64).asin()).to_degrees();
        if width > 0.0 {
            k.dash = st.dash_array.iter().map(|d| *d as f64 / width).collect();
            k.dash_start = st.dash_offset as f64 / width;
        }
        k
    }

    /// `path` (on the page) drawn as `mode` says; `scale` is how much the page enlarges lines.
    fn draw(&mut self, path: BezPath, scale: f64, props: &DrawProps<'_>, mode: &DrawMode) {
        self.flush();
        if path.elements().len() < 2 {
            return;
        }
        let (fill, line) = match mode {
            DrawMode::Fill(r) => (Some(*r), None),
            DrawMode::Stroke(s) => (None, Some(s)),
            DrawMode::FillAndStroke(r, s) => (Some(*r), Some(s)),
            DrawMode::Invisible => return,
        };
        let even_odd = matches!(fill, Some(FillRule::EvenOdd));
        let mut v = if fill.is_some() { self.paint(&path, even_odd, &props.paint) } else { vec![] };
        if let Some(st) = line {
            match &props.paint {
                Paint::Color(c) => {
                    let (c, a) = self.colour(c);
                    let mut l = art::filled_and_stroked(path, even_odd, vec![], Some(Self::stroke(st, scale, c)));
                    l.iter_mut().for_each(|s| s.opacity = a);
                    v.extend(l);
                }
                p => {
                    let area = art::line_area(path, Self::stroke(st, scale, Color::BLACK));
                    v.extend(self.paint(&area, false, p));
                }
            }
        }
        let mask = self.soft(props.soft_mask.as_ref());
        self.put(v, mask, blend(props.blend_mode));
    }

    /// Adds the letters to the line under way, or starts one; false if they can't be live text.
    fn letters(&mut self, run: &GlyphRun<'_, '_>, props: &DrawProps<'_>, mode: &DrawMode) -> bool {
        let Paint::Color(c) = &props.paint else { return false };
        if self.words == Words::Curves || !matches!(mode, DrawMode::Fill(_)) || props.soft_mask.is_some() || !matches!(props.blend_mode, BlendMode::Normal) {
            return false;
        }
        let mut glyphs = vec![];
        for g in run.glyphs() {
            let Glyph::Outline(o) = &**g else { return false };
            let word = match o.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => return false,
            };
            if word.chars().any(|c| c.is_control() || c == '\u{fffd}') {
                return false;
            }
            glyphs.push((o, word));
        }
        let Some(first) = run.glyphs().first() else { return true };
        let name = glyphs[0].0.font_data().and_then(|f| f.postscript_name).or_else(|| self.spots.font(glyphs[0].0).map(|n| n.0.to_string()));
        let (always, named) = (self.words == Words::Text, !bare(name.as_deref()).is_empty());
        // A font with a stand-in has it in the whole file, also where a few letters look like another font's.
        let stand_in = if always && named { self.faces.stand_in(name.as_deref(), &glyphs) } else { None };
        let face = stand_in.or_else(|| match glyphs[0].0.font_data().and_then(|f| f.postscript_name) {
            Some(n) => self.faces.find(Some(&n), &glyphs),
            None => match self.spots.font(glyphs[0].0) {
                // The file has no Symbol of its own to look like: Greek letters are as good in Times.
                Some(("Symbol", true)) => serif_with(glyphs.iter().flat_map(|g| g.1.chars())),
                // Signs, not letters of any text font: they stay shapes.
                Some(("ZapfDingbats", true)) => None,
                // Nor of these: a letter may differ more, as only its style and family are asked for.
                Some((n, true)) => self.faces.look(Some(n), |style| style == says(Some(n)), &glyphs, 60.0),
                n => self.faces.find_unnamed(n.map(|n| n.0), &glyphs),
            },
        });
        let face = face.or_else(|| if always && !named { self.faces.stand_in(None, &glyphs) } else { None });
        if always {
            self.faces.keep(name.as_deref(), &glyphs, face.is_none());
        }
        let Some(face) = face else { return false };
        // One wrong sign among many right letters: the text would say something else.
        if glyphs.iter().any(|(g, c)| doubtful(c) && unlikeness(&face, c, &g.outline()) > 0.4) {
            return false;
        }
        // Letters joined in one sign are the letters they are, to be found and edited: the font joins them again.
        for (_, word) in &mut glyphs {
            for (sign, letters) in [('\u{FB00}', "ff"), ('\u{FB01}', "fi"), ('\u{FB02}', "fl"), ('\u{FB03}', "ffi"), ('\u{FB04}', "ffl")] {
                if word.contains(sign) {
                    *word = word.replace(sign, letters);
                }
            }
        }
        let place = props.transform * first.transform();
        if place.determinant().abs() < 1e-12 {
            return true;
        }
        let (fill, opacity) = self.colour(c);
        // Whether they go on where the last ones stopped, in the same look or in another.
        let blank = glyphs.iter().all(|g| g.1.trim().is_empty());
        let mut same = false;
        let joins = self.see == opacity
            && self.line.last().is_some_and(|l| {
                let Some((scale, at)) = l.sees(place) else { return false };
                let gap = at.x - l.end;
                // A space has no look but its size.
                if (scale - 1.0).abs() < 0.01 && at.y.abs() < 20.0 && gap > -150.0 && gap < 700.0 && (blank || l.face == face && l.fill == fill) {
                    same = true;
                    return true;
                }
                // On the line's height, or small letters above or below it.
                let main = main_run(&self.line);
                let Some((scale, up)) = main.sees(place).map(|m| (m.0, m.1.y)) else { return false };
                let em = l.place.determinant().abs().sqrt() / main.place.determinant().abs().sqrt();
                let gap = gap * em / scale.max(1.0);
                gap > -150.0 && gap < 500.0 && scale > 0.3 && scale < 3.0 && (up.abs() < 20.0 || scale < 0.85 && up.abs() < 600.0 || scale > 1.0 / 0.85 && up.abs() < 600.0 * scale)
            });
        if !joins {
            self.flush();
        }
        self.see = opacity;
        let fresh = |place| Line1 { place, face: face.clone(), fill, words: String::new(), end: 0.0, ink: 0.0, apart: 0.0, pairs: 0, long: 0.0, undotted: Default::default() };
        if joins && !same {
            let l = self.line.last_mut().unwrap();
            let gap = (l.place.inverse() * place * Point::ZERO).x - l.end;
            if list_marker(l.words.trim_end()) && gap > if l.words.ends_with(' ') { 60.0 } else { 340.0 } {
                self.flush();
            } else if l.parted(gap) && !l.words.ends_with(' ') && !glyphs[0].1.starts_with(' ') {
                l.words.push(' ');
            }
            self.line.push(fresh(place));
        }
        // Files that don't carry a font may leave out how wide its letters are.
        let wide: Vec<f64> = glyphs.iter().map(|(o, word)| o.advance_width().map(f64::from).filter(|w| *w > 0.0).unwrap_or_else(|| self.faces.width(&face, word))).collect();
        // The room between the words, past their spaces: even in justified lines, not so in the row of a table.
        let (mut least, mut most) = (f64::INFINITY, f64::NEG_INFINITY);
        for (i, g) in run.glyphs().windows(2).enumerate() {
            let gap = (g[0].transform().inverse() * g[1].transform() * Point::ZERO).x - wide[i];
            if gap > 180.0 || glyphs[i].1.trim().is_empty() {
                (least, most) = (least.min(gap), most.max(gap));
            }
        }
        let cells = most - least > 400.0;
        for ((g, (o, word)), wide) in run.glyphs().iter().zip(&glyphs).zip(wide) {
            let place = props.transform * g.transform();
            // A list's number or bullet stands apart from its text by more than a space: that stays a text of its own.
            // So do the cells of a row.
            if self.line.last().is_some_and(|l| {
                let gap = (l.place.inverse() * place * Point::ZERO).x - l.end;
                !word.trim().is_empty() && (gap > 700.0 && cells || list_marker(l.words.trim_end()) && gap > if l.words.ends_with(' ') { 60.0 } else { 340.0 })
            }) {
                self.flush();
            }
            if self.line.is_empty() {
                self.line.push(fresh(place));
            }
            // The dots of a contents line are over, or there is room for an index after a letter (T = 300 K) that is drawn by itself.
            if self.line.last().is_some_and(|l| {
                let gap = (l.place.inverse() * place * Point::ZERO).x - l.end;
                word != "." && l.words.len() > 4 && l.words.bytes().all(|b| b == b'.') || gap > least.max(0.0) + 200.0 && l.words.chars().count() == 1
            }) {
                self.line.push(fresh(place));
            }
            let l = self.line.last_mut().unwrap();
            if word == "." && !l.words.ends_with('.') {
                l.undotted = (l.words.len(), l.end, l.ink, l.apart, l.pairs, l.long);
            }
            let [scale, .., x, _] = (l.place.inverse() * place).as_coeffs();
            if !l.words.is_empty() && !l.words.ends_with(' ') && word != " " {
                // Words are often set apart by moving on, with no space between them.
                if l.parted(x - l.end) {
                    l.words.push(' ');
                } else {
                    l.apart += x - l.end;
                    l.pairs += 1;
                }
            }
            l.end = x + wide * scale;
            if !word.trim().is_empty() {
                l.long += wide * scale;
                l.ink = x + o.outline().bounding_box().x1 * scale;
            }
            l.words.push_str(word);
            // The dots that lead to a page number are a run of their own, from where the words end: how they are
            // spread is not how the words are.
            let (n, end, ink, apart, pairs, long) = l.undotted;
            if n > 0 && word == "." && l.words[n..].trim_start() == "....." {
                let dots = Line1 { words: ".....".into(), end: l.end - end, ink: l.ink - end, apart: l.apart - apart, pairs: l.pairs - pairs, long: l.long - long, ..fresh(l.place * Affine::translate((end, 0.0))) };
                l.words.truncate(n);
                (l.end, l.ink, l.apart, l.pairs, l.long) = (end, ink, apart, pairs, long);
                self.line.push(dots);
            }
        }
        true
    }
}

/// A picture without transparency as a PNG, packed from the samples as they are: a scan can have 80 million.
fn plain(img: &ImageData) -> Option<Vec<u8>> {
    let (w, h) = (img.width(), img.height());
    let size = w as usize * h as usize;
    use curvexa_trace::pack;
    let whole = match img {
        ImageData::Luma(d) => d.data.len() == size,
        ImageData::Rgb(d) => d.data.len() == size * 3,
    };
    if size == 0 || !whole {
        return None;
    }
    Some(match img {
        ImageData::Luma(d) => pack::greys(w, h, &d.data),
        // Greys are kept as greys.
        ImageData::Rgb(d) if d.data.as_chunks::<3>().0.iter().all(|c| c[0] == c[1] && c[1] == c[2]) => pack::greys(w, h, &d.data.iter().step_by(3).copied().collect::<Vec<_>>()),
        ImageData::Rgb(d) => pack::png(w, h, 3, None, &|y, to| to.copy_from_slice(&d.data[y * to.len()..][..to.len()])),
    })
}

fn rgba(img: &ImageData, a: &LumaData) -> Vec<u8> {
    let (w, h) = (img.width(), img.height());
    let mut out = vec![255; w as usize * h as usize * 4];
    for (i, p) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let c = match img {
            ImageData::Rgb(d) => [d.data[i * 3], d.data[i * 3 + 1], d.data[i * 3 + 2]],
            ImageData::Luma(d) => [d.data[i]; 3],
        };
        let (x, y) = (i as u64 % w as u64, i as u64 / w as u64);
        let a = a.data[((y * a.height as u64 / h as u64) * a.width as u64 + x * a.width as u64 / w as u64) as usize];
        *p = [c[0], c[1], c[2], a];
    }
    out
}

impl<'a> Device<'a> for Art {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        self.draw(props.transform * path.clone(), props.transform.determinant().abs().sqrt(), &props, mode);
    }

    fn push_clip_path(&mut self, c: &ClipPath) {
        self.enter(Inside::Clip(c.path.clone(), matches!(c.fill, FillRule::EvenOdd)));
    }

    fn push_transparency_group(&mut self, opacity: f32, mask: Option<SoftMask<'a>>, mode: BlendMode, _isolated: bool, _knockout: bool) {
        let mask = self.soft(mask.as_ref());
        self.enter(Inside::Group(opacity as f64, mask, blend(mode)));
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        if matches!(mode, DrawMode::Invisible) || self.letters(run, &props, mode) {
            return;
        }
        let mut path = BezPath::new();
        // Where the first and the last letter sit, and how wide the last one is.
        let mut ends: Option<(Affine, Affine, f64)> = None;
        for g in run.glyphs() {
            match &**g {
                Glyph::Outline(o) => {
                    let place = props.transform * g.transform();
                    path.extend(place * o.outline());
                    ends = Some((ends.map_or(place, |e| e.0), place, o.advance_width().unwrap_or(500.0) as f64));
                }
                Glyph::Type3(t) => t.interpret(self, props.transform, g.transform(), &props.paint),
            }
        }
        if path.elements().is_empty() {
            return;
        }
        if let (Some((from, last, wide)), DrawMode::Fill(FillRule::NonZero), Paint::Color(c), None, BlendMode::Normal) = (ends.filter(|e| e.0.determinant().abs() > 1e-12), mode, &props.paint, &props.soft_mask, props.blend_mode) {
            let (fill, opacity) = self.colour(c);
            let goes_on = self.word.as_ref().is_some_and(|w| {
                let [a, b, c, d, x, y] = (w.place.inverse() * from).as_coeffs();
                w.fill == fill && w.opacity == opacity && (a - 1.0).abs() < 0.01 && b.abs() < 0.01 && c.abs() < 0.01 && (d - 1.0).abs() < 0.01 && y.abs() < 20.0 && (-150.0..120.0).contains(&(x - w.end))
            });
            if !goes_on {
                self.flush();
                self.word = Some(Word { path: std::mem::take(&mut self.room), fill, opacity, place: from, end: 0.0 });
            }
            let w = self.word.as_mut().unwrap();
            w.path.extend(path);
            let [scale, .., x, _] = (w.place.inverse() * last).as_coeffs();
            w.end = x + wide * scale;
        } else {
            self.outlined();
            self.draw(path, props.transform.determinant().abs().sqrt(), &props, mode);
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.flush();
        let mut made = None;
        let place = |w: u32, h: u32, k: (f32, f32)| props.transform * Affine::scale_non_uniform(w as f64 * k.0 as f64, h as f64 * k.1 as f64);
        match &image {
            Image::Raster(r) => r.with_rgba(
                |img, alpha| {
                    let (w, h) = (img.width(), img.height());
                    let at = place(w, h, img.scale_factors());
                    made = match alpha {
                        None => plain(&img).map(|png| art::placed(png, at)),
                        Some(a) => art::picture(w, h, &rgba(&img, &a), at),
                    }
                },
                None,
            ),
            Image::Stencil(s) => s.with_stencil(
                |d, paint| {
                    let [r, g, b, a] = match paint {
                        Paint::Color(c) => c.to_rgba().to_rgba8(),
                        _ => [0, 0, 0, 255],
                    };
                    let px: Vec<u8> = d.data.iter().flat_map(|v| [r, g, b, (*v as u16 * a as u16 / 255) as u8]).collect();
                    made = art::picture(d.width, d.height, &px, place(d.width, d.height, d.scale_factors));
                },
                None,
            ),
        }
        match made {
            Some(s) => {
                let mask = self.soft(props.soft_mask.as_ref());
                self.put(vec![s], mask, blend(props.blend_mode));
            }
            None => self.report.note("pictures in a form this reader can't decode"),
        }
    }

    fn pop_clip(&mut self) {
        self.leave();
    }

    fn pop_transparency_group(&mut self) {
        self.leave();
    }
}

/// What becomes of a PDF's words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Words {
    /// Text where a font here looks like the page's, else outlines: the page looks as it should.
    #[default]
    Alike,
    /// Text, in the nearest font where there is none alike.
    Text,
    Curves,
}

/// What is wanted of a PDF, and how.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    pub words: Words,
    /// Pages from 0; None: all.
    pub pages: Option<Vec<usize>>,
    pub password: String,
}

/// The pages that "1-3, 5, 8-" asks for, from 0, of `total`; None where that is no such list, or there are none of them.
pub fn page_list(s: &str, total: usize) -> Option<Vec<usize>> {
    let mut out = vec![];
    for part in s.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = part.split_once(['-', '\u{2013}']).unwrap_or((part, part));
        let number = |s: &str, none: usize| if s.trim().is_empty() { Some(none) } else { s.trim().parse::<usize>().ok() };
        let (a, b) = (number(a, 1)?, number(b, total)?);
        if a == 0 || b < a {
            return None;
        }
        out.extend((a..=b.min(total)).map(|p| p - 1));
    }
    (!out.is_empty()).then_some(out)
}

/// The error of a file that opens with a password only.
pub const LOCKED: &str = "the PDF is locked with a password";

/// Reads a PDF (or a PDF-compatible .ai) into a document, page by page.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    import_as(bytes, &Wanted::default())
}

pub fn import_as(bytes: &[u8], wanted: &Wanted) -> Result<(Document, Report), String> {
    crate::guarded(|| read(bytes, wanted))
}

/// Whether a file is a PDF: Illustrator's are since version 9, whatever their names end with.
pub fn is(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(1024)].windows(5).any(|w| w == b"%PDF-")
}

/// How many pages a PDF has.
pub fn pages(bytes: &[u8], password: &str) -> Result<usize, String> {
    crate::guarded(|| Ok(open(Arc::new(bytes.to_vec()), password)?.pages().len()))
}

fn open(file: Arc<Vec<u8>>, password: &str) -> Result<Pdf, String> {
    Pdf::new_with_password(file, password).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => LOCKED.to_string(),
        LoadPdfError::Decryption(e) => format!("the PDF is locked: {e}"),
        LoadPdfError::Invalid => "not a readable PDF".to_string(),
    })
}

fn read(bytes: &[u8], wanted: &Wanted) -> Result<(Document, Report), String> {
    let file = Arc::new(bytes.to_vec());
    let pdf = open(file.clone(), &wanted.password)?;
    let mut doc = Document::default();
    doc.pages.clear();
    doc.next_id = 1;
    let spots = Arc::new(Spots { file, password: wanted.password.clone(), ..Default::default() });
    let mut report = Report::default();
    // Several pages at a time. One read before an earlier page ruled out one of its fonts, or
    // before a page showed what one is, is read again: a file always reads the same.
    let all = pdf.pages();
    let pages: Vec<_> = match &wanted.pages {
        None => all.iter().collect(),
        Some(l) => l.iter().filter_map(|i| all.get(*i)).collect(),
    };
    if pages.is_empty() {
        return Err(if all.is_empty() { "the PDF has no pages".into() } else { format!("the PDF has {} pages, none of those asked for", all.len()) });
    }
    let pages: Vec<_> = pages.into_iter().map(|p| (p, Mutex::new(None::<Read>))).collect();
    let first = Arc::new(Mutex::new(HashMap::new()));
    let proven = Arc::new(Mutex::new(HashSet::new()));
    let (lacking, stand) = (Arc::new(Mutex::new(Lacking::new())), Arc::new(OnceLock::new()));
    for again in [false, true] {
        if again {
            let _ = stand.set(stand_ins(&lacking.lock().unwrap()));
        }
        let next = AtomicUsize::new(0);
        let work = || {
            let cache = InterpreterCache::new();
            let mut art = Art { spots: spots.clone(), words: wanted.words, ..Default::default() };
            (art.faces.first, art.faces.proven) = (first.clone(), proven.clone());
            (art.faces.lacking, art.faces.stand_ins) = (lacking.clone(), stand.clone());
            loop {
                art.faces.page = next.fetch_add(1, Ordering::Relaxed);
                let Some((page, done)) = pages.get(art.faces.page) else { break };
                let mut done = done.lock().unwrap();
                if !again || done.as_ref().is_some_and(|r| r.lacks || r.found.iter().any(|n| art.faces.ruled_out(n) || stand.get().is_some_and(|s: &StandIns| s.fonts.contains_key(n))) || !r.asked.is_disjoint(&proven.lock().unwrap())) {
                    *done = Some(one_page(&pdf, page, &cache, &mut art));
                }
            }
        };
        std::thread::scope(|s| {
            for _ in 1..std::thread::available_parallelism().map_or(1, |n| n.get().min(8)).min(pages.len()) {
                // Without another thread, those there are do all of it.
                let _ = std::thread::Builder::new().stack_size(16 << 20).spawn_scoped(s, work);
            }
            work();
        });
    }
    for r in pages.into_iter().filter_map(|p| p.1.into_inner().unwrap()) {
        report.pages += 1;
        doc.pages.push(r.page);
        for (what, n) in r.skipped {
            *report.skipped.entry(what).or_default() += n;
        }
    }
    doc.inks = std::mem::take(&mut *spots.used.lock().unwrap()).into_values().collect();
    crate::paragraphs::on_pages(&mut doc.pages);
    for l in doc.pages.iter_mut().flat_map(|p| &mut p.layers) {
        report.objects += l.shapes.len();
        art::number(&mut l.shapes, &mut doc.next_id);
    }
    Ok((doc, report))
}

/// A page read: what could not be, and the fonts found for its text.
struct Read {
    page: Page,
    skipped: BTreeMap<String, usize>,
    found: HashSet<String>,
    asked: HashSet<(String, bool, bool)>,
    lacks: bool,
}

fn one_page<'a>(pdf: &'a Pdf, page: &'a hayro_interpret::hayro_syntax::page::Page<'a>, cache: &InterpreterCache<'a>, art: &mut Art) -> Read {
    art.faces.unlike.clear();
    let (w, h) = page.render_dimensions();
    let (w, h) = (w as f64, h as f64);
    let mut cx = Context::new(page.initial_transform(true).to_kurbo(), Rect::new(0.0, 0.0, w, h), cache, pdf.xref(), InterpreterSettings::default());
    art.page = Rect::new(0.0, 0.0, w, h);
    interpret_page(page, &mut cx, art);
    art.close();
    let mut layer = Layer::new("Layer 1");
    layer.shapes = std::mem::take(&mut art.out);
    art::join_pictures(&mut layer.shapes);
    let page = Page { width: w, height: h, layers: vec![layer], guides: vec![], name: String::new() };
    Read { page, skipped: std::mem::take(&mut art.report.skipped), found: std::mem::take(&mut art.faces.found), asked: std::mem::take(&mut art.faces.asked), lacks: std::mem::take(&mut art.faces.lacks) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symbol_font_only_named_gives_text() {
        let file = |font: &str, s: &str| {
            let c = format!("BT /F 24 Tf 20 50 Td ({s}) Tj ET");
            format!("%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>endobj\n4 0 obj<</Length {}>>stream\n{c}\nendstream\nendobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/{font}>>endobj\ntrailer<</Root 1 0 R>>\n", c.len())
        };
        let text = |f: String| import(f.as_bytes()).unwrap().0.shapes().find_map(|s| if let Geometry::Text { text, spans, .. } = &s.geometry { Some((text.clone(), spans.iter().any(|s| s.italic))) } else { None });
        if text(file("Times-Roman", "abc")).is_none() {
            return; // no such font on this machine
        }
        assert_eq!(text(file("Symbol", "a = 5")), Some(("α = 5".into(), false)));
        assert_eq!(text(file("Times-Italic", "7")), Some(("7".into(), true)));
        // Scissors are no letter of any text font: they stay a shape.
        let (doc, _) = import(file("ZapfDingbats", "!").as_bytes()).unwrap();
        assert!(doc.shapes().any(|s| matches!(s.geometry, Geometry::Path(_))), "{:?}", doc.shapes().map(|s| &s.geometry).collect::<Vec<_>>());
    }

    #[test]
    fn list_numbers_keep_their_distance() {
        for (marker, x) in [("10.", 22.0), ("iii.", 20.0)] {
            let mut doc = curvexa_core::Document::new(300.0, 200.0);
            for (i, (words, x)) in [(marker, 0.0), ("A short one", x)].into_iter().enumerate() {
                let mut s = Shape::new(Geometry::Text { text: words.into(), font: "Arial".into(), size: 11.0, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() }, Affine::translate((50.0 + x, 100.0)));
                (s.id, s.stroke, s.fill) = (i as u64 + 1, None, Fill::Solid(Color::BLACK));
                doc.pages[0].layers[0].shapes.push(s);
            }
            let want = doc.pages[0].layers[0].shapes[1].bbox();
            let (back, _) = import(&crate::to_pdf_with(&doc, &crate::press::PressOptions { text_as_fonts: true, ..Default::default() })).unwrap();
            if !back.shapes().any(|s| matches!(s.geometry, Geometry::Text { .. })) {
                return; // no such font on this machine
            }
            let got = back.shapes().find(|s| matches!(&s.geometry, Geometry::Text { text, .. } if text == "A short one")).unwrap_or_else(|| panic!("{marker} {:?}", back.shapes().map(|s| &s.geometry).collect::<Vec<_>>())).bbox();
            assert!((got.x0 - want.x0).abs() < 0.1 && (got.x1 - want.x1).abs() < 0.1, "{marker} {got:?} {want:?}");
        }
        assert!(list_marker("\u{2022}") && list_marker("b)") && !list_marker("Fig.") && !list_marker("The") && !list_marker("I"));
    }

    #[test]
    fn words_in_missing_fonts_stay_whole_on_every_page() {
        // Impact looks like none of the stand-ins for standard fonts.
        if !text::families().iter().any(|f| f == "Impact") {
            return;
        }
        // More pages than threads, each with its text at a height of its own.
        let mut doc = curvexa_core::Document::new(300.0, 200.0);
        let page = doc.pages[0].clone();
        doc.pages = (0..20).map(|_| page.clone()).collect();
        for (n, page) in doc.pages.iter_mut().enumerate() {
            let mut s = Shape::new(Geometry::Text { text: "Seven words".into(), font: "Impact".into(), size: 20.0, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() }, Affine::translate((50.0, 40.0 + 5.0 * n as f64)));
            (s.id, s.stroke, s.fill) = (n as u64 + 1, None, Fill::Solid(Color::BLACK));
            page.layers[0].shapes.push(s);
        }
        let mut pdf = lopdf::Document::load_mem(&crate::to_pdf_with(&doc, &crate::press::PressOptions { text_as_fonts: true, ..Default::default() })).unwrap();
        for o in pdf.objects.values_mut() {
            let Ok(d) = o.as_dict_mut() else { continue };
            for key in ["BaseFont", "FontName"] {
                if d.has(key.as_bytes()) {
                    d.set(key, lopdf::Object::Name(b"NoSuchFontAnywhere".to_vec()));
                }
            }
        }
        let mut bytes = vec![];
        pdf.save_to(&mut bytes).unwrap();
        let (back, _) = import(&bytes).unwrap();
        assert_eq!(back.pages.len(), 20);
        for (was, is) in doc.pages.iter().zip(&back.pages) {
            let shapes: Vec<_> = is.layers.iter().flat_map(|l| &l.shapes).collect();
            assert!(shapes.len() == 2 && shapes.iter().all(|s| matches!(s.geometry, Geometry::Path(_))), "{:?}", shapes.iter().map(|s| &s.geometry).collect::<Vec<_>>());
            let (want, got) = (was.layers[0].shapes[0].bbox(), shapes[0].bbox().union(shapes[1].bbox()));
            assert!((want.x0 - got.x0).abs() < 0.1 && (want.x1 - got.x1).abs() < 0.1 && (want.y1 - got.y1).abs() < 0.1, "{want:?} {got:?}");
        }
        // Asked for as text, they are, in a heavy font without serifs, as long as they were: here on two of the pages, in that order.
        let (back, _) = import_as(&bytes, &Wanted { words: Words::Text, pages: Some(vec![7, 2]), ..Default::default() }).unwrap();
        let is: Vec<&Shape> = back.shapes().collect();
        assert_eq!((back.pages.len(), is.len()), (2, 2));
        for (s, n) in is.into_iter().zip([7, 2]) {
            let Geometry::Text { text, spans, font, .. } = &s.geometry else { panic!("{:?}", s.geometry) };
            assert!(text == "Seven words" && spans.iter().all(|s| s.bold && !s.italic) && !spans.is_empty() && !font.contains("Times"), "{font} {spans:?}");
            let (want, got) = (doc.pages[n].layers[0].shapes[0].bbox(), s.bbox());
            assert!((want.x0 - got.x0).abs() < 1.0 && (want.x1 - got.x1).abs() < 0.5 && (want.y1 - got.y1).abs() < 0.5, "{want:?} {got:?}");
        }
        assert!(import_as(&bytes, &Wanted { pages: Some(vec![20]), ..Default::default() }).is_err());
    }

    #[test]
    fn signs_under_wrong_codes_stay_shapes() {
        let mut doc = curvexa_core::Document::new(300.0, 200.0);
        let mut s = Shape::new(Geometry::Text { text: "Seven words".into(), font: "Arial".into(), size: 20.0, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() }, Affine::translate((50.0, 40.0)));
        (s.id, s.stroke, s.fill) = (1, None, Fill::Solid(Color::BLACK));
        doc.pages[0].layers[0].shapes.push(s);
        let mut pdf = lopdf::Document::load_mem(&crate::to_pdf_with(&doc, &crate::press::PressOptions { text_as_fonts: true, ..Default::default() })).unwrap();
        let read = |pdf: &mut lopdf::Document, words| {
            let mut bytes = vec![];
            pdf.save_to(&mut bytes).unwrap();
            let doc = import_as(&bytes, &Wanted { words, ..Default::default() }).unwrap().0;
            let text = doc.shapes().filter_map(|s| if let Geometry::Text { text, .. } = &s.geometry { Some(text.as_str()) } else { None }).collect::<String>();
            (text, doc.shapes().filter(|s| matches!(s.geometry, Geometry::Path(_))).count())
        };
        assert_eq!((read(&mut pdf, Words::Alike), read(&mut pdf, Words::Text)), (("Seven words".into(), 0), ("Seven words".into(), 0)));
        // The w has the code of a cent sign.
        let mut changed = 0;
        for o in pdf.objects.values_mut() {
            let Ok(s) = o.as_stream_mut() else { continue };
            let Ok(t) = s.decompressed_content().map(|t| String::from_utf8_lossy(&t).into_owned()) else { continue };
            if t.contains("beginbfchar") && t.contains("<0077>") {
                s.dict.remove(b"Filter");
                s.set_content(t.replace("<0077>", "<00A2>").into_bytes());
                changed += 1;
            }
        }
        assert_eq!(changed, 1);
        for words in [Words::Alike, Words::Text] {
            let (text, shapes) = read(&mut pdf, words);
            assert!(!text.contains('\u{A2}') && shapes > 0, "{words:?}: {text}");
        }
    }

    #[test]
    fn words_come_as_curves_when_asked_for() {
        let pdf = crate::to_pdf_with(&curvexa_core::sample(), &crate::press::PressOptions { text_as_fonts: true, ..Default::default() });
        let texts = |words| import_as(&pdf, &Wanted { words, ..Default::default() }).unwrap().0.shapes().filter(|s| matches!(s.geometry, Geometry::Text { .. })).count();
        assert!(texts(Words::Alike) > 0 && texts(Words::Curves) == 0);
    }

    #[test]
    fn page_lists() {
        let list = |s| page_list(s, 9);
        assert_eq!(list("1-3, 5; 8-"), Some(vec![0, 1, 2, 4, 7, 8]));
        assert_eq!((list("-2"), list("9-4"), list("7,x"), list("0"), list(" , "), list("12")), (Some(vec![0, 1]), None, None, None, None, None));
    }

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
        let page = d.add_object(lopdf::dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => stream, "Resources" => lopdf::dictionary! { "Font" => lopdf::dictionary! { "F1" => lopdf::dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" } } }, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()] });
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

    /// Spot colours come back on their own inks with their tints; the process plates as process.
    #[test]
    fn spot_inks_are_kept() {
        let mut e = curvexa_core::Engine::new(Document::new(200.0, 100.0));
        let mut ids = vec![];
        for (n, k) in [("Deep Gold", [0.0, 0.2, 0.9, 0.1]), ("PANTONE 286 C", [1.0, 0.75, 0.0, 0.0])] {
            ids.push(e.apply(curvexa_core::Command::AddInk { name: n.into(), cmyk: k }).unwrap()[0] as u32);
        }
        let tints = [(1, 0.4), (0, 1.0), (1, 1.0)];
        for (i, (ink, t)) in tints.into_iter().enumerate() {
            let mut s = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((10.0 + 30.0 * i as f64, 10.0)));
            (s.fill, s.stroke) = (Fill::Solid(e.doc.ink(ids[ink]).unwrap().at(t)), None);
            e.apply(curvexa_core::Command::AddShape { page: 0, layer: 0, shape: s }).unwrap();
        }
        let mut s = Shape::new(Geometry::Rect { w: 90.0, h: 20.0, radius: 0.0 }, Affine::translate((10.0, 60.0)));
        let ink = e.doc.ink(ids[1]).unwrap().clone();
        let stop = |pos, t| curvexa_core::fountain::Stop { pos, color: ink.at(t) };
        s.fill = Fill::Fountain(Box::new(curvexa_core::fountain::Fountain { kind: curvexa_core::fountain::Kind::Linear, stops: vec![stop(0.0, 1.0), stop(1.0, 0.2)], angle: 0.0, offset: [0.0, 0.0], edge_pad: 0.0, hue: Default::default(), frame: None, full_turn: false }));
        s.stroke = None;
        e.apply(curvexa_core::Command::AddShape { page: 0, layer: 0, shape: s }).unwrap();
        let (doc, _) = import(&crate::to_pdf(&e.doc)).unwrap();
        assert_eq!(doc.inks.len(), 2);
        let last = doc.pages[0].layers[0].shapes.last().unwrap();
        let Fill::Linear { start, end, .. } = last.fill else { panic!("{last:?}") };
        let ends: Vec<f64> = [start, end].into_iter().map(|c| match c {
            Color::Spot { ink: i, tint, .. } if doc.ink(i).unwrap().name == ink.name => tint,
            c => panic!("{c:?}"),
        }).collect();
        assert!((ends[0] - 1.0).abs() < 0.01 && (ends[1] - 0.2).abs() < 0.01, "{ends:?}");
        for (s, (ink, t)) in doc.pages[0].layers[0].shapes.iter().zip(tints) {
            let Fill::Solid(Color::Spot { ink: i, tint, .. }) = s.fill else { panic!("{:?}", s.fill) };
            let (got, want) = (doc.ink(i).unwrap(), e.doc.ink(ids[ink]).unwrap());
            assert!(got.name == want.name && (tint - t).abs() < 0.001, "{got:?} {tint}");
            assert!((0..4).all(|k| (got.cmyk[k] - want.cmyk[k]).abs() < 0.001), "{got:?}");
        }
    }

    /// A gradient that ends where its object does keeps both end colours, in two stops.
    #[test]
    fn gradients_ending_at_the_edge_keep_their_colours() {
        let mut pdf = lopdf::Document::with_version("1.5");
        use lopdf::{Object, Stream, dictionary};
        let f = dictionary! { "FunctionType" => 2, "Domain" => vec![0.into(), 1.into()], "C0" => vec![1.into(), 0.into(), 0.into()], "C1" => vec![0.into(), 0.into(), 1.into()], "N" => 1 };
        let sh = dictionary! { "ShadingType" => 2, "ColorSpace" => "DeviceRGB", "Coords" => vec![20.into(), 0.into(), 80.into(), 0.into()], "Function" => f };
        let tree = pdf.new_object_id();
        let c = pdf.add_object(Stream::new(Default::default(), b"20 20 60 40 re W n /S sh".to_vec()));
        let page = pdf.add_object(dictionary! { "Type" => "Page", "Parent" => tree, "Contents" => c, "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()], "Resources" => dictionary! { "Shading" => dictionary! { "S" => sh } } });
        pdf.objects.insert(tree, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let cat = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        pdf.trailer.set("Root", cat);
        let mut b = vec![];
        pdf.save_to(&mut b).unwrap();
        let (doc, _) = import(&b).unwrap();
        let s = &doc.pages[0].layers[0].shapes[0];
        let Fill::Linear { start: Color::Rgb { r, .. }, end: Color::Rgb { b, .. }, .. } = s.fill else { panic!("{s:?}") };
        assert!(r > 0.98 && b > 0.98 && s.opacity == 1.0 && s.fade.is_none() && s.mask.is_none(), "{s:?}");
    }

    #[test]
    fn mask_curves_and_word_spacing_are_kept() {
        use lopdf::{Dictionary, Object, Stream, dictionary};
        let mut pdf = lopdf::Document::with_version("1.5");
        let pages = pdf.new_object_id();
        // A mask that covers everything, turned round: the square under it is gone.
        let form = |s: &str| Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()], "Group" => dictionary! { "S" => "Transparency", "I" => true } }, s.as_bytes().to_vec());
        let g = pdf.add_object(form("0 0 300 200 re f"));
        let turn = pdf.add_object(Stream::new(dictionary! { "FunctionType" => 4, "Domain" => vec![0.into(), 1.into()], "Range" => vec![0.into(), 1.into()] }, b"{1 exch sub}".to_vec()));
        let gs = |tr: bool| {
            let mut m: Dictionary = dictionary! { "Type" => "Mask", "S" => "Alpha", "G" => g };
            if tr {
                m.set("TR", Object::Reference(turn));
            }
            dictionary! { "Type" => "ExtGState", "SMask" => m }
        };
        let res = dictionary! { "ExtGState" => dictionary! { "A" => gs(true), "B" => gs(false), "N" => dictionary! { "SMask" => "None" } }, "Font" => dictionary! { "F1" => dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Roman" } } };
        let body = "/A gs 10 10 50 50 re f /B gs 100 10 50 50 re f /N gs BT /F1 20 Tf 9 Tw 10 100 Td (one two three) Tj ET";
        let c = pdf.add_object(Stream::new(Dictionary::new(), body.as_bytes().to_vec()));
        let page = pdf.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => c, "Resources" => res, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()] });
        pdf.objects.insert(pages, dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into());
        let cat = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        pdf.trailer.set("Root", cat);
        let mut bytes = vec![];
        pdf.save_to(&mut bytes).unwrap();
        let (doc, _) = import(&bytes).unwrap();
        let v = &doc.pages[0].layers[0].shapes;
        assert_eq!(v.len(), 2, "{v:#?}");
        assert!((v[0].bbox().x0 - 100.0).abs() < 0.01);
        // Where Times New Roman (or what stands in for it) is not installed, it stays outlines.
        if let Geometry::Text { text, para, .. } = &v[1].geometry {
            assert_eq!(text, "one two three");
            assert!((para.word_spacing - 9.0).abs() < 0.3, "{}", para.word_spacing);
        }
    }

    /// Text set without the font itself: words stay words, the cells of a row are texts of their own, and room left
    /// for an index stays where it is.
    #[test]
    fn words_cells_and_room_for_an_index() {
        let texts = |content: &str| -> Vec<(String, f64, f64)> {
            use lopdf::{Dictionary, Object, Stream, dictionary};
            let mut pdf = lopdf::Document::with_version("1.5");
            let pages = pdf.new_object_id();
            // The file says of no letter how wide it is.
            let about = pdf.add_object(dictionary! { "Type" => "FontDescriptor", "FontName" => "ArialMT", "Flags" => 32 });
            let font = pdf.add_object(dictionary! { "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "ArialMT", "Encoding" => "WinAnsiEncoding", "FirstChar" => 0, "LastChar" => 0, "Widths" => vec![0.into()], "FontDescriptor" => about });
            let content = pdf.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
            let page = pdf.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 600.into(), 200.into()], "Contents" => content, "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } } });
            pdf.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
            let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
            pdf.trailer.set("Root", root);
            let mut bytes = vec![];
            pdf.save_to(&mut bytes).unwrap();
            import(&bytes).unwrap().0.pages[0].layers[0].shapes.iter().filter_map(|s| Some((if let Geometry::Text { text, .. } = &s.geometry { text.clone() } else { return None }, s.bbox().x0, s.bbox().x1))).collect()
        };
        // Each letter put where it goes, as plotting programs do.
        let mut at = 50.0;
        let mut each = String::new();
        for (c, wide) in [("M", 16.66), ("e", 11.12), ("l", 4.44), ("t", 5.56), (" ", 5.56), ("\\(", 6.66), ("K", 13.34), ("\\)", 6.66)] {
            each += &format!("1 0 0 1 {at} 100 Tm ({c}) Tj ");
            at += wide;
        }
        let v = texts(&format!("BT /F1 20 Tf {each} ET"));
        if v.is_empty() {
            return; // no such font here
        }
        assert!(v.len() == 1 && v[0].0 == "Melt (K)" && (v[0].2 - at).abs() < 2.0, "{v:?}, to {at}");
        // The file's widths being none, the letters are moved on by their own, and each word by its room.
        let set = |words: &[(&str, f64)]| {
            let face = Face { family: text::fonts().family_name(&usvg::fontdb::Family::SansSerif).to_string(), bold: false, italic: false };
            let mut faces = Faces::default();
            let mut array = String::new();
            for (w, room) in words {
                for c in w.chars() {
                    array += &format!("({c}) {} ", -faces.width(&face, &c.to_string()));
                }
                array += &format!("{} ", -room);
            }
            texts(&format!("BT /F1 20 Tf 1 0 0 1 50 100 Tm [{array}] TJ ET"))
        };
        let words = |v: &[(String, f64, f64)]| v.iter().map(|t| t.0.clone()).collect::<Vec<_>>();
        assert_eq!(words(&set(&[("Staff capacity ", 5000.0), (".42 ", 4000.0), (".78", 0.0)])), ["Staff capacity", ".42", ".78"]);
        // A justified line in a narrow column.
        assert_eq!(words(&set(&[("Staff ", 900.0), ("capacity ", 900.0), ("grows", 0.0)])), ["Staff capacity grows"]);
        let (near, far) = (set(&[("T = 300 K", 0.0)]), set(&[("T", 450.0), (" = 300 K", 0.0)]));
        assert_eq!((words(&near), words(&far)), (vec!["T = 300 K".to_string()], vec!["T = 300 K".to_string()]));
        assert!((far[0].2 - near[0].2 - 9.0).abs() < 0.5, "{near:?} {far:?}");
    }

    /// A formula, or a line with a coloured or bold word, opens as one text, where it was.
    #[test]
    fn lines_in_several_looks_stay_whole() {
        use text::{Script, TextSpan};
        let run = |t: &str| TextSpan { text: t.into(), ..Default::default() };
        let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
        let spans = vec![TextSpan { script: Script::Super, ..run("1") }, run("Dust: SiO"), TextSpan { script: Script::Sub, ..run("2") }, run(" and "), TextSpan { bold: true, color: Some(red), ..run("much iron") }, run(" at 10"), TextSpan { size: Some(14.0), shift: 5.0, ..run("-3") }, run(" bar")];
        let words = text::plain(&spans);
        let mut s = Shape::new(Geometry::Text { text: words.clone(), font: "Arial".into(), size: 20.0, spans: spans.clone(), align: text::Align::Left, wrap: None, para: text::Para { word_spacing: 3.0, ..Default::default() } }, Affine::translate((20.0, 60.0)) * Affine::rotate(0.2));
        (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
        let mut doc = Document::new(500.0, 200.0);
        doc.pages[0].layers[0].shapes.push(s.clone());
        let (back, _) = import(&crate::to_pdf_with(&doc, &crate::press::PressOptions { text_as_fonts: true, ..Default::default() })).unwrap();
        let got: Vec<Shape> = back.shapes().flat_map(|s| s.leaves()).collect();
        if !back.shapes().any(|s| matches!(s.geometry, Geometry::Text { .. })) {
            return; // no such font here
        }
        let [t] = &back.shapes().collect::<Vec<_>>()[..] else { panic!("{} pieces", got.len()) };
        let Geometry::Text { text: w, spans: had, para, .. } = &t.geometry else { panic!() };
        assert_eq!(*w, words);
        assert!((para.word_spacing - 3.0).abs() < 0.1, "{para:?}");
        assert_eq!(had.iter().map(|s| (s.script, s.bold, s.color.is_some())).collect::<Vec<_>>(), spans.iter().map(|s| (s.script, s.bold, s.color.is_some())).collect::<Vec<_>>());
        let (a, b) = (s.bbox(), t.bbox());
        assert!((a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1.0, "{a:?} {b:?}");
    }
}
