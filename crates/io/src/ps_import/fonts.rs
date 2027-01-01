//! Fonts of PostScript programs. The letters that are used go into the PDF as fonts of their own,
//! whatever kind the program has them in: outlines, TrueType, drawn by procedures, or only named.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use super::draw::{G, Letter, matrix, matrix_obj, turned};
use super::{Dict, E, F, Key, Obj, Ps, R, RANGE, Slice, TYPE, V, decrypt, num};
use curvexa_core::text::{self, fontdb, ttf_parser};
use hayro_interpret::font::StandardFont;
use kurbo::{Affine, BezPath, PathEl, Point, Shape as _, Vec2};
use lopdf::{Object, Stream, dictionary};
use read_fonts::ps::{PredefinedEncoding, agl, charstring};
use read_fonts::ps::cff::CffFontRef;
use read_fonts::{model::Error, types::{Fixed, GlyphId}};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

/// A letter, 1000 units to the type size, y up.
pub(super) struct Glyph {
    path: BezPath,
    wide: Vec2,
    text: Option<String>,
    /// Drawn anew each time: it has colours or pictures.
    drawn: bool,
}

/// Where a letter comes from: its outlines and widths in memory, its matrix, name and code.
type From = (usize, usize, [i64; 4], u32, u8);

struct Made {
    name: String,
    of: usize,
    letters: Vec<Rc<Glyph>>,
}

#[derive(Default)]
pub(super) struct Fonts {
    glyphs: HashMap<From, Rc<Glyph>>,
    outlines: HashMap<usize, Rc<Type1>>,
    files: HashMap<usize, Rc<Vec<u8>>>,
    /// Those that stand in for named ones.
    faces: Vec<Face>,
    /// Fonts whose letters are known: they stay, so that nothing else gets their place in memory.
    pub kept: Vec<Rc<Dict>>,
    made: Vec<Made>,
    codes: HashMap<From, (usize, u8)>,
}

/// A font that stands in for one only named: installed here, or built in (Symbol and
/// ZapfDingbats, which few computers have).
#[derive(Clone, Copy)]
enum Face {
    Here(fontdb::ID),
    Ours(StandardFont),
}

struct Type1 {
    subrs: Vec<Vec<u8>>,
    letters: HashMap<Rc<str>, Vec<u8>>,
}

impl charstring::CharstringContext for Type1 {
    fn kind(&self) -> charstring::CharstringKind {
        charstring::CharstringKind::Type1
    }
    fn seac_components(&self, base: i32, accent: i32) -> Result<[&[u8]; 2], Error> {
        let get = |c: i32| self.letters.get(PredefinedEncoding::Standard.name(c as u8)).map(|v| &v[..]).ok_or(Error::Malformed);
        Ok([get(base)?, get(accent)?])
    }
    fn global_subr(&self, _: i32) -> Result<&[u8], Error> {
        Err(Error::MissingResource)
    }
    fn subr(&self, i: i32) -> Result<&[u8], Error> {
        self.subrs.get(i as usize).map(|v| &v[..]).ok_or(Error::Malformed)
    }
}

#[derive(Default)]
struct Pen(BezPath);

fn at(x: Fixed, y: Fixed) -> Point {
    Point::new(x.to_f64(), y.to_f64())
}

impl charstring::CommandSink for Pen {
    fn move_to(&mut self, x: Fixed, y: Fixed) {
        self.0.move_to(at(x, y));
    }
    fn line_to(&mut self, x: Fixed, y: Fixed) {
        self.0.line_to(at(x, y));
    }
    fn curve_to(&mut self, a: Fixed, b: Fixed, c: Fixed, d: Fixed, x: Fixed, y: Fixed) {
        self.0.curve_to(at(a, b), at(c, d), at(x, y));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((x as f64, y as f64));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((x as f64, y as f64));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to((a as f64, b as f64), (x as f64, y as f64));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.curve_to((a as f64, b as f64), (c as f64, d as f64), (x as f64, y as f64));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

/// Codes 32 to 126 and 160 to 254 of the Symbol font.
const SYMBOL: &str = "space exclam universal numbersign existential percent ampersand suchthat parenleft parenright asteriskmath plus comma minus period slash zero one two three four five six seven eight nine colon semicolon less equal greater question congruent Alpha Beta Chi Delta Epsilon Phi Gamma Eta Iota theta1 Kappa Lambda Mu Nu Omicron Pi Theta Rho Sigma Tau Upsilon sigma1 Omega Xi Psi Zeta bracketleft therefore bracketright perpendicular underscore radicalex alpha beta chi delta epsilon phi gamma eta iota phi1 kappa lambda mu nu omicron pi theta rho sigma tau upsilon omega1 omega xi psi zeta braceleft bar braceright similar Euro Upsilon1 minute lessequal fraction infinity florin club diamond heart spade arrowboth arrowleft arrowup arrowright arrowdown degree plusminus second greaterequal multiply proportional partialdiff bullet divide notequal equivalence approxequal ellipsis arrowvertex arrowhorizex carriagereturn aleph Ifraktur Rfraktur weierstrass circlemultiply circleplus emptyset intersection union propersuperset reflexsuperset notsubset propersubset reflexsubset element notelement angle gradient registerserif copyrightserif trademarkserif product radical dotmath logicalnot logicaland logicalor arrowdblboth arrowdblleft arrowdblup arrowdblright arrowdbldown lozenge angleleft registersans copyrightsans trademarksans summation parenlefttp parenleftex parenleftbt bracketlefttp bracketleftex bracketleftbt bracelefttp braceleftmid braceleftbt braceex .notdef angleright integral integraltp integralex integralbt parenrighttp parenrightex parenrightbt bracketrighttp bracketrightex bracketrightbt bracerighttp bracerightmid bracerightbt";

/// Codes 32 to 126, 128 to 141 and 161 to 254 of ZapfDingbats.
const DINGBATS: &str = "space a1 a2 a202 a3 a4 a5 a119 a118 a117 a11 a12 a13 a14 a15 a16 a105 a17 a18 a19 a20 a21 a22 a23 a24 a25 a26 a27 a28 a6 a7 a8 a9 a10 a29 a30 a31 a32 a33 a34 a35 a36 a37 a38 a39 a40 a41 a42 a43 a44 a45 a46 a47 a48 a49 a50 a51 a52 a53 a54 a55 a56 a57 a58 a59 a60 a61 a62 a63 a64 a65 a66 a67 a68 a69 a70 a71 a72 a73 a74 a203 a75 a204 a76 a77 a78 a79 a81 a82 a83 a84 a97 a98 a99 a100 a89 a90 a93 a94 a91 a92 a205 a85 a206 a86 a87 a88 a95 a96 a101 a102 a103 a104 a106 a107 a108 a112 a111 a110 a109 a120 a121 a122 a123 a124 a125 a126 a127 a128 a129 a130 a131 a132 a133 a134 a135 a136 a137 a138 a139 a140 a141 a142 a143 a144 a145 a146 a147 a148 a149 a150 a151 a152 a153 a154 a155 a156 a157 a158 a159 a160 a161 a163 a164 a196 a165 a192 a166 a167 a168 a169 a170 a171 a172 a173 a162 a174 a175 a176 a177 a178 a179 a193 a180 a199 a181 a200 a182 .notdef a201 a183 a184 a197 a185 a194 a198 a186 a195 a187 a188 a189 a190 a191";

fn dingbat(code: u8) -> Option<&'static str> {
    let i = match code {
        32..=126 => code - 32,
        128..=141 => code - 128 + 95,
        161..=254 => code - 161 + 109,
        _ => return None,
    };
    DINGBATS.split(' ').nth(i as usize)
}

fn symbol(code: u8) -> Option<&'static str> {
    let i = match code {
        32..=126 => code - 32,
        160..=254 => code - 160 + 95,
        _ => return None,
    };
    SYMBOL.split(' ').nth(i as usize)
}

/// Codes 128 to 159 as Windows has them.
const WINDOWS: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}Ž\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}žŸ";

fn letters_only(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The installed font of this name: as PostScript knows it, or family and style in one word.
fn installed(name: &str) -> Option<&'static fontdb::FaceInfo> {
    let plain = letters_only(name);
    let style = |f: &fontdb::FaceInfo| match (f.weight.0 >= 600, f.style != fontdb::Style::Normal) {
        (false, false) => "",
        (true, false) => "bold",
        (false, true) => "italic",
        (true, true) => "bolditalic",
    };
    let db = text::fonts();
    db.faces().find(|f| f.post_script_name == name).or_else(|| db.faces().find(|f| letters_only(&f.post_script_name) == plain || f.families.iter().any(|(n, _)| letters_only(n) + style(f) == plain)))
}

/// The font's name without what programs put before it.
fn own_name(s: &str) -> &str {
    let s = s.split_once('+').filter(|x| x.0.len() == 6).map_or(s, |x| x.1);
    // MC1_Arial, _R123-ArialMT
    let cut = |s: &str, start: &str, end: char| s.strip_prefix(start).and_then(|r| r.split_once(end)).filter(|x| !x.0.is_empty() && x.0.bytes().all(|c| c.is_ascii_digit()) && !x.1.is_empty()).map(|x| s.len() - x.1.len());
    &s[cut(s, "MC", '_').or(cut(s, "_R", '-')).unwrap_or(0)..]
}

/// What a letter says, from its name or, where that is only a number, its code.
fn says(name: &str, code: u8, font: &str) -> Option<String> {
    let greek = letters_only(font).contains("symbol");
    if letters_only(font).contains("dingbat") {
        return dingbat(code).filter(|_| name.is_empty()).or(Some(name)).and_then(agl::name_to_char).map(String::from);
    }
    let known = |n: &str| match (n, greek) {
        ("Delta", true) => Some("Δ".to_string()),
        ("Omega", true) => Some("Ω".into()),
        ("mu", true) => Some("μ".into()),
        (".notdef", _) => None,
        _ => Some(agl::name_to_chars(n).collect::<String>()).filter(|s| !s.is_empty()),
    };
    // s65, c65, G65, uni0041 and the like.
    let digits = name.trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '_');
    let numbered = name.len() - digits.len() <= 1 && !digits.is_empty();
    let by_code = |c: u32| match c {
        c if greek => known(symbol(c as u8)?),
        128..=159 => WINDOWS.chars().nth(c as usize - 128).map(String::from),
        c => char::from_u32(c).filter(|c| !c.is_control()).map(String::from),
    };
    if numbered {
        if let Some(c) = digits.parse::<u32>().ok().filter(|c| *c >= 32) {
            return by_code(c);
        }
    }
    known(name).or_else(|| (numbered || name.is_empty()).then(|| by_code(code as u32)).flatten())
}

/// What `show` does with the letters.
#[derive(Clone, Copy, PartialEq)]
enum To {
    Page,
    Path,
    Nowhere,
}

/// A letter from an installed font, or from one that has it if it does not.
fn from_face(face: fontdb::ID, s: &str, code: u8) -> (BezPath, f64) {
    let db = text::fonts();
    let serif = db.query(&fontdb::Query { families: &[fontdb::Family::Serif], ..Default::default() });
    for (id, own) in [(Some(face), true), (serif, false)] {
        let found = db.with_face_data(id.unwrap_or(face), |data, i| {
            let f = ttf_parser::Face::parse(data, i).ok()?;
            // Symbol, Wingdings and the like have their letters by code, in a table of their own.
            let by_code = |f: &ttf_parser::Face| f.tables().cmap?.subtables.into_iter().find(|t| t.platform_id == ttf_parser::PlatformId::Windows && t.encoding_id == 0)?.glyph_index(0xF000 + code as u32);
            let g = Some(&f).filter(|_| own).and_then(by_code).or_else(|| f.glyph_index(s.chars().next()?))?;
            let mut pen = Pen::default();
            f.outline_glyph(g, &mut pen);
            let k = 1000.0 / f.units_per_em() as f64;
            Some((Affine::scale(k) * pen.0, f.glyph_hor_advance(g).unwrap_or(0) as f64 * k))
        });
        if let Some(Some(v)) = found {
            return v;
        }
    }
    (BezPath::new(), if s.is_empty() { 0.0 } else { 500.0 })
}

/// A letter of a font that is built in.
fn built_in(font: StandardFont, name: &str) -> Option<(BezPath, f64)> {
    let data = font.get_font_data().0;
    let f = CffFontRef::new_cff((*data).as_ref(), 0, None).ok()?;
    let names = f.charset()?;
    let g = (0..f.num_glyphs()).map(GlyphId::new).find(|g| names.string_id(*g).and_then(|s| f.string(s)) == Some(name.as_bytes()))?;
    let mut pen = Pen::default();
    let wide = f.evaluate_charstring(&f.subfont(0, &[]).ok()?, g, &[], &mut pen).ok()??;
    Some((pen.0, wide.to_f64()))
}

impl Ps {
    pub(super) fn encodings(&mut self) {
        for (n, e) in [("StandardEncoding", PredefinedEncoding::Standard), ("ISOLatin1Encoding", PredefinedEncoding::IsoLatin1)] {
            let v = (0..=255).map(|c| V::Name(self.name(e.name(c))).into()).collect();
            let (k, v) = (self.key(n), Obj::from(V::Arr(Slice::new(v))));
            self.system.put(k, v.clone());
            self.category("Encoding").put(k, v);
        }
        let v = (0..=255).map(|c| V::Name(self.name(symbol(c).unwrap_or(".notdef"))).into()).collect();
        let k = self.key("SymbolEncoding");
        self.category("Encoding").put(k, V::Arr(Slice::new(v)).into());
        let v = (0..=255).map(|c| V::Name(self.name(dingbat(c).unwrap_or(".notdef"))).into()).collect();
        let k = self.key("ZapfDingbatsEncoding");
        self.category("Encoding").put(k, V::Arr(Slice::new(v)).into());
    }

    fn font_matrix(&mut self, font: &Rc<Dict>, key: &str) -> R<Affine> {
        let m = self.at(font, key).ok_or(E::Err("invalidfont"))?;
        matrix(&m)
    }

    pub(super) fn define_font(&mut self) -> R {
        let (font, name) = (self.dict()?, self.pop()?);
        let k = self.as_key(&name)?;
        // Its letters are kept in the matrix it starts with.
        if self.at(&font, "\0base").is_none() {
            let m = self.font_matrix(&font, "FontMatrix")?;
            let k = self.key("\0base");
            font.put(k, V::Arr(Slice::new(matrix_obj(m))).into());
        }
        let id = self.key("FID");
        font.put(id, V::Int(0).into());
        if self.at(&font, "FontName").is_none() {
            let n = self.key("FontName");
            font.put(n, name);
        }
        self.category("Font").put(k, V::Dict(font.clone()).into());
        self.push(V::Dict(font));
        Ok(())
    }

    /// The font of a name: the program's, or one installed here that looks like it.
    pub(super) fn find_font(&mut self) -> R {
        let name = self.pop()?;
        let k = self.as_key(&name)?;
        if let Some(f) = self.category("Font").get(k) {
            self.stack.push(f);
            return Ok(());
        }
        let n = self.as_name(&name).ok_or(TYPE)?;
        let n = self.names[n as usize].to_string();
        let (low, db) = (n.to_lowercase(), text::fonts());
        let has = |w: &[&str]| w.iter().any(|w| low.contains(w));
        let (greek, dingbats) = (low.contains("symbol"), low.contains("dingbat"));
        let face = installed(own_name(&n)).filter(|_| !dingbats).map(|f| Face::Here(f.id)).or_else(|| {
            if greek || dingbats {
                return Some(Face::Ours(if greek { StandardFont::Symbol } else { StandardFont::ZapfDingBats }));
            }
            use fontdb::Family;
            let family = if has(&["courier", "mono", "consol"]) { Family::Monospace } else if has(&["times", "roman", "serif", "garamond", "book", "palat", "cmr"]) && !has(&["sans"]) { Family::Serif } else { Family::SansSerif };
            let own = own_name(&n).split(['-', ',']).next().unwrap_or("");
            let weight = if has(&["bold", "black", "heavy"]) { fontdb::Weight::BOLD } else { fontdb::Weight::NORMAL };
            let style = if has(&["italic", "oblique"]) { fontdb::Style::Italic } else { fontdb::Style::Normal };
            db.query(&fontdb::Query { families: &[Family::Name(own), family], weight, style, ..Default::default() }).map(Face::Here)
        });
        let face = face.ok_or(E::Err("invalidfont"))?;
        self.text.faces.push(face);
        let d: Rc<Dict> = Default::default();
        let list = if greek { "SymbolEncoding" } else if dingbats { "ZapfDingbatsEncoding" } else { "StandardEncoding" };
        let k_list = self.key(list);
        let codes = self.category("Encoding").get(k_list).ok_or(TYPE)?;
        // The names programs ask for.
        let all: Rc<Dict> = Default::default();
        for e in [list, if greek || dingbats { list } else { "ISOLatin1Encoding" }] {
            let e = self.key(e);
            if let Some(Obj { v: V::Arr(a), .. }) = self.category("Encoding").get(e) {
                a.vec().iter().for_each(|n| {
                    if let V::Name(n) = n.v {
                        all.put(Key::Name(n), V::Int(0).into());
                    }
                });
            }
        }
        let reals = |v: &[f64]| V::Arr(Slice::new(v.iter().map(|v| V::Real(*v).into()).collect()));
        let base = matrix_obj(Affine::scale(0.001));
        // (An encoding of its own: programs write in it.)
        let V::Arr(codes) = codes.v else { return Err(TYPE) };
        for (k, v) in [
            ("FontType", V::Int(1)),
            ("PaintType", V::Int(0)),
            ("FontName", name.v.clone()),
            ("FontMatrix", V::Arr(Slice::new(base.clone()))),
            ("\0base", V::Arr(Slice::new(base))),
            ("\0face", V::Int(self.text.faces.len() as i64 - 1)),
            ("FontBBox", reals(&[-200.0, -250.0, 1100.0, 1000.0])),
            ("Encoding", V::Arr(Slice::new(codes.vec()))),
            ("FontInfo", V::Dict(Default::default())),
            ("Private", V::Dict(Default::default())),
            ("CharStrings", V::Dict(all)),
            ("FID", V::Int(0)),
        ] {
            let k = self.key(k);
            d.put(k, v.into());
        }
        self.category("Font").put(k, V::Dict(d.clone()).into());
        self.push(V::Dict(d));
        Ok(())
    }

    fn scaled(&mut self, font: &Rc<Dict>, m: Affine) -> R<Rc<Dict>> {
        let d: Rc<Dict> = Default::default();
        font.all().into_iter().for_each(|(k, v)| d.put(k, v));
        let own = self.font_matrix(font, "FontMatrix")?;
        let k = self.key("FontMatrix");
        d.put(k, V::Arr(Slice::new(matrix_obj(m * own))).into());
        Ok(d)
    }

    /// The matrix or size given with a font.
    fn font_size(&mut self) -> R<Affine> {
        let o = self.pop()?;
        if let V::Arr(_) = o.v { matrix(&o) } else { Ok(Affine::scale(num(&o)?)) }
    }

    /// The letters of a string: the font each is in, what is done to it besides, and its code.
    fn split(&mut self, font: &Rc<Dict>, s: &[u8]) -> R<Vec<(Rc<Dict>, Affine, u8)>> {
        if self.at(font, "FontType").and_then(|o| num(&o).ok()) != Some(0.0) {
            return Ok(s.iter().map(|c| (font.clone(), Affine::IDENTITY, *c)).collect());
        }
        let way = self.at(font, "FMapType").and_then(|o| num(&o).ok()).unwrap_or(0.0) as i64;
        let outer = self.font_matrix(font, "FontMatrix")?;
        let (Some(V::Arr(list)), Some(V::Arr(fonts))) = (self.at(font, "Encoding").map(|o| o.v), self.at(font, "FDepVector").map(|o| o.v)) else { return Err(E::Err("invalidfont")) };
        let pick = |i: usize| match fonts.get(num(&list.get(i)?)? as usize)?.v {
            V::Dict(d) => Ok(d),
            _ => Err(E::Err("invalidfont")),
        };
        let mut out = vec![];
        match way {
            2 | 4 | 5 => {
                let pairs: Vec<(usize, u8)> = match way {
                    2 => s.as_chunks::<2>().0.iter().map(|c| (c[0] as usize, c[1])).collect(),
                    4 => s.iter().map(|c| ((c >> 7) as usize, c & 127)).collect(),
                    _ => s.as_chunks::<2>().0.iter().map(|c| ((c[0] >> 7) as usize, c[1])).collect(),
                };
                for (i, c) in pairs {
                    out.push((pick(i)?, outer, c));
                }
            }
            3 => {
                let escape = self.at(font, "EscChar").and_then(|o| num(&o).ok()).unwrap_or(255.0) as u8;
                let (mut now, mut it) = (pick(0)?, s.iter());
                while let Some(c) = it.next() {
                    if *c == escape { now = pick(it.next().map_or(0, |c| *c as usize))? } else { out.push((now.clone(), outer, *c)) }
                }
            }
            _ => self.note("texts in fonts with many thousands of letters left out"),
        }
        Ok(out)
    }

    fn glyph(&mut self, font: &Rc<Dict>, code: u8, name: Option<u32>) -> R<(From, Rc<Glyph>)> {
        let name = match name {
            Some(n) => n,
            None => match self.at(font, "Encoding").map(|o| o.v) {
                Some(V::Arr(a)) => a.get(code as usize).ok().and_then(|o| self.as_name(&o)),
                _ => None,
            }
            .unwrap_or_else(|| self.name(".notdef")),
        };
        let base = match self.font_matrix(font, "\0base") {
            Ok(m) => m,
            Err(_) => self.font_matrix(font, "FontMatrix")?,
        };
        let dict = |o: Option<Obj>| match o.map(|o| o.v) {
            Some(V::Dict(d)) => Some(d),
            _ => None,
        };
        let shapes = dict(self.at(font, "CharStrings")).or_else(|| dict(self.at(font, "CharProcs")));
        let widths = dict(self.at(font, "Metrics"));
        let id = |d: &Option<Rc<Dict>>| d.as_ref().map_or(0, |d| Rc::as_ptr(d) as usize);
        let place = |v: usize| if v == 0 { Rc::as_ptr(font) as usize } else { v };
        let [a, b, c, d, ..] = base.as_coeffs().map(|v| (v * 1e9).round() as i64);
        let from: From = (place(id(&shapes)), id(&widths), [a, b, c, d], name, code);
        if let Some(g) = self.text.glyphs.get(&from) {
            return Ok((from, g.clone()));
        }
        let to = turned(base).then_scale(1000.0);
        let kind = self.at(font, "FontType").and_then(|o| num(&o).ok()).unwrap_or(1.0) as i64;
        let word = self.names[name as usize].clone();
        let called = self.called(font);
        let what = shapes.as_ref().and_then(|d| d.get(Key::Name(name)).or_else(|| d.get(Key::Name(self.name(".notdef")))));
        let said = says(&word, code, &called);
        let (path, mut wide, drawn) = match (self.at(font, "\0face"), kind, what.map(|o| o.v)) {
            (Some(f), ..) => {
                let face = self.text.faces[num(&f)? as usize];
                let (p, w) = match face {
                    Face::Here(id) => from_face(id, said.as_deref().unwrap_or(""), code),
                    Face::Ours(f) => built_in(f, &word).unwrap_or_default(),
                };
                (p, Vec2::new(w, 0.0), false)
            }
            (_, 3, _) => {
                let l = self.by_procedure(font, name, code, to)?;
                (l.path, l.wide, l.drawn)
            }
            (_, 42 | 11, Some(i)) => {
                let (p, w) = self.from_file(font, num(&i.into())? as u16)?;
                (to * p, (to * Point::new(w, 0.0)).to_vec2(), false)
            }
            (_, 1 | 2, Some(V::Str(s))) => {
                let (p, w) = self.from_outlines(font, from.0, &s.vec())?;
                (to * p, (to * Point::new(w, 0.0)).to_vec2(), false)
            }
            _ => (BezPath::new(), Vec2::ZERO, false),
        };
        // Widths set apart from the letters.
        if let Some(o) = widths.and_then(|d| d.get(Key::Name(name))) {
            let v = match &o.v {
                V::Arr(a) => a.vec().iter().map(num).collect::<R<Vec<f64>>>()?,
                _ => vec![num(&o)?],
            };
            let v = match v[..] {
                [w] | [_, w] => Vec2::new(w, 0.0),
                [_, _, x, y] => Vec2::new(x, y),
                _ => return Err(RANGE),
            };
            wide = (to * v.to_point()).to_vec2();
        }
        let g = Rc::new(Glyph { path, wide, text: said, drawn });
        self.text.kept.push(font.clone());
        self.text.glyphs.insert(from, g.clone());
        Ok((from, g))
    }

    fn called(&mut self, font: &Rc<Dict>) -> String {
        // One that stands in goes by its own name.
        match self.at(font, "\0face").and_then(|o| num(&o).ok()).map(|i| self.text.faces[i as usize]) {
            Some(Face::Here(id)) => return text::fonts().face(id).map_or(String::new(), |f| f.post_script_name.clone()),
            Some(Face::Ours(f)) => return f.postscript_name().to_string(),
            None => {}
        }
        let n = self.at(font, "FontName").and_then(|o| self.as_name(&o));
        let n = n.map_or("Font".to_string(), |n| self.names[n as usize].to_string());
        own_name(&n).to_string()
    }

    /// From the TrueType file inside the font, in parts of the type size.
    fn from_file(&mut self, font: &Rc<Dict>, glyph: u16) -> R<(BezPath, f64)> {
        let Some(V::Arr(parts)) = self.at(font, "sfnts").map(|o| o.v) else { return Err(E::Err("invalidfont")) };
        let id = Rc::as_ptr(&parts.data) as usize;
        if !self.text.files.contains_key(&id) {
            let mut all = vec![];
            for p in parts.vec() {
                let V::Str(s) = p.v else { return Err(TYPE) };
                // A string of odd length ends in one byte too many.
                all.extend(&s.vec()[..s.len & !1]);
            }
            self.text.files.insert(id, Rc::new(all));
        }
        let data = self.text.files[&id].clone();
        let f = ttf_parser::Face::parse(&data, 0).map_err(|_| E::Err("invalidfont"))?;
        let (mut pen, k) = (Pen::default(), 1.0 / f.units_per_em() as f64);
        f.outline_glyph(ttf_parser::GlyphId(glyph), &mut pen);
        Ok((Affine::scale(k) * pen.0, f.glyph_hor_advance(ttf_parser::GlyphId(glyph)).unwrap_or(0) as f64 * k))
    }

    /// From an outline font's own code.
    fn from_outlines(&mut self, font: &Rc<Dict>, id: usize, code: &[u8]) -> R<(BezPath, f64)> {
        let private = match self.at(font, "Private").map(|o| o.v) {
            Some(V::Dict(d)) => d,
            _ => return Err(E::Err("invalidfont")),
        };
        let skip = self.at(&private, "lenIV").and_then(|o| num(&o).ok()).unwrap_or(4.0);
        let open = |b: &[u8]| if skip < 0.0 { b.to_vec() } else { decrypt(b, 4330, skip as usize) };
        if !self.text.outlines.contains_key(&id) {
            let subrs = match self.at(&private, "Subrs").map(|o| o.v) {
                Some(V::Arr(a)) => a.vec().iter().map(|o| if let V::Str(s) = &o.v { open(&s.vec()) } else { vec![] }).collect(),
                _ => vec![],
            };
            let mut letters = HashMap::new();
            if let Some(V::Dict(d)) = self.at(font, "CharStrings").map(|o| o.v) {
                for (k, v) in d.all() {
                    if let (Key::Name(n), V::Str(s)) = (k, v.v) {
                        letters.insert(self.names[n as usize].clone(), open(&s.vec()));
                    }
                }
            }
            self.text.outlines.insert(id, Rc::new(Type1 { subrs, letters }));
        }
        let t = self.text.outlines[&id].clone();
        let mut pen = Pen::default();
        let wide = charstring::evaluate(&*t, None, &open(code), &mut pen).map_err(|_| E::Err("invalidfont"))?;
        Ok((pen.0, wide.map_or(0.0, |w| w.to_f64())))
    }

    /// Runs the procedure that draws a letter.
    fn run_letter(&mut self, font: &Rc<Dict>, name: u32, code: u8) -> R {
        self.push(V::Dict(font.clone()));
        let (body, arg) = match self.at(font, "BuildGlyph") {
            Some(b) => (b, V::Name(name)),
            None => (self.at(font, "BuildChar").ok_or(E::Err("invalidfont"))?, V::Int(code as i64)),
        };
        self.push(arg);
        let (depth, saves) = (self.gs.len(), self.saves.len());
        let r = self.exec(Obj { v: body.v, x: true });
        self.gs.truncate(depth);
        self.saves.truncate(saves);
        r
    }

    fn by_procedure(&mut self, font: &Rc<Dict>, name: u32, code: u8, to: Affine) -> R<Letter> {
        let mut fresh = G::default();
        (fresh.ctm, fresh.font, fresh.root) = (to, Some(font.clone()), self.g.font.clone());
        let g = std::mem::replace(&mut self.g, fresh);
        let before = self.out.letter.replace(Letter::default());
        let r = self.run_letter(font, name, code);
        self.g = g;
        let l = std::mem::replace(&mut self.out.letter, before);
        r?;
        Ok(l.unwrap_or_default())
    }

    /// Shows the letters of `s`, or adds them to the path, from the current point on. `more` is how
    /// much further each goes on, given the letter's own way.
    fn letters_of(&mut self, s: &[u8], name: Option<u32>, to: To, mut more: impl FnMut(&mut Ps, usize, u8, Vec2) -> R<Vec2>) -> R {
        let font = self.g.font.clone().ok_or(E::Err("invalidfont"))?;
        let mut line: Vec<(usize, u8, Affine)> = vec![];
        for (i, (font, outer, code)) in self.split(&font, s)?.into_iter().enumerate() {
            let (from, g) = self.glyph(&font, code, name)?;
            let own = self.font_matrix(&font, "FontMatrix")?;
            let base = self.font_matrix(&font, "\0base").unwrap_or(own);
            let user = outer * own * base.inverse();
            let at = self.g.at.ok_or(E::Err("nocurrentpoint"))?;
            let m = Affine::translate(at.to_vec2()) * turned(self.g.ctm) * user;
            let seen = || Affine::scale(0.001);
            if g.drawn {
                self.lines_out(&mut line)?;
                if to == To::Page {
                    let mut now = self.g.clone();
                    now.ctm = m * base;
                    now.root = now.font.replace(font.clone());
                    let before = std::mem::replace(&mut self.g, now);
                    self.new_path();
                    let r = self.run_letter(&font, from.3, code);
                    self.g = before;
                    r?;
                }
            } else if !g.path.elements().is_empty() {
                match to {
                    To::Page if self.out.letter.is_some() => self.paint(Rc::new(m * seen() * &g.path), false)?,
                    To::Page => {
                        let (f, c) = self.code(from, &font, &g);
                        line.push((f, c, m));
                    }
                    To::Path => self.append(&(m * seen() * &g.path)),
                    To::Nowhere => {}
                }
            } else if to == To::Page && g.text.as_deref() == Some(" ") && self.out.letter.is_none() {
                // Blanks go along: they part the words.
                let (f, c) = self.code(from, &font, &g);
                line.push((f, c, m));
            }
            let go = turned(user) * (g.wide / 1000.0).to_point();
            let go = go.to_vec2() + more(self, i, code, go.to_vec2())?;
            let at = at + (turned(self.g.ctm) * go.to_point()).to_vec2();
            self.move_on(at);
        }
        self.lines_out(&mut line)
    }

    fn move_on(&mut self, p: Point) {
        self.g.at = Some(p);
        self.g.stop_line();
    }

    /// Writes the letters so far, those of one font together.
    fn lines_out(&mut self, line: &mut Vec<(usize, u8, Affine)>) -> R {
        for run in std::mem::take(line).chunk_by(|a, b| a.0 == b.0) {
            let v: Vec<(u8, Affine)> = run.iter().map(|l| (l.1, l.2)).collect();
            self.letters(&format!("F{}", run[0].0), &v)?;
        }
        Ok(())
    }

    /// The font in the PDF that has this letter, and its code there.
    fn code(&mut self, from: From, font: &Rc<Dict>, g: &Rc<Glyph>) -> (usize, u8) {
        if let Some(c) = self.text.codes.get(&from) {
            return *c;
        }
        let i = match self.text.made.iter().position(|m| m.of == from.0 && m.letters.len() < 250) {
            Some(i) => i,
            None => {
                let n = self.called(font);
                let name = installed(&n).map_or(n, |f| f.post_script_name.clone());
                self.text.made.push(Made { name, of: from.0, letters: vec![] });
                self.text.made.len() - 1
            }
        };
        let m = &mut self.text.made[i];
        m.letters.push(g.clone());
        let c = (i, m.letters.len() as u8);
        self.text.codes.insert(from, c);
        c
    }

    fn show(&mut self, s: &[u8], to: To) -> R {
        self.letters_of(s, None, to, |_, _, _, _| Ok(Vec2::ZERO))
    }

    fn pair(&mut self) -> R<Vec2> {
        let (y, x) = (self.num()?, self.num()?);
        Ok(Vec2::new(x, y))
    }

    /// `xshow` and its kind: each letter goes as far as the program says.
    fn show_far(&mut self, x: bool, y: bool) -> R {
        let (far, s) = (self.pop()?, self.str()?);
        let V::Arr(far) = &far.v else { return Err(TYPE) };
        let far = far.vec().iter().map(num).collect::<R<Vec<f64>>>()?;
        let each = x as usize + y as usize;
        self.letters_of(&s.vec(), None, To::Page, |_, i, _, own| {
            let v = far.get(i * each..i * each + each).ok_or(RANGE)?;
            Ok(Vec2::new(if x { v[0] } else { 0.0 }, if y { v[each - 1] } else { 0.0 }) - own)
        })
    }

    pub(super) fn write_fonts(&mut self) {
        let made = std::mem::take(&mut self.text.made);
        for m in made {
            let b = m.letters.iter().map(|g| g.path.bounding_box()).reduce(|a, b| a.union(b)).unwrap_or_default();
            let b = [b.x0.floor(), b.y0.floor(), b.x1.ceil(), b.y1.ceil()];
            let name: String = m.name.chars().filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).collect();
            let name = if name.is_empty() { "Font".into() } else { name };
            let (file, lengths) = type1(&name, &m.letters, b);
            let file = self.out.add(Stream::new(dictionary! { "Length1" => lengths[0] as i64, "Length2" => lengths[1] as i64, "Length3" => lengths[2] as i64 }, file));
            let (bold, slanted) = (name.contains("Bold"), name.contains("Italic") || name.contains("Oblique"));
            let about = dictionary! {
                "Type" => "FontDescriptor", "FontName" => Object::Name(name.clone().into_bytes()), "Flags" => if slanted { 68 } else { 4 },
                "FontBBox" => b.map(|v| Object::Integer(v as i64)).to_vec(), "ItalicAngle" => if slanted { -12 } else { 0 },
                "Ascent" => b[3] as i64, "Descent" => b[1] as i64, "CapHeight" => b[3] as i64, "StemV" => if bold { 140 } else { 80 }, "FontFile" => file
            };
            let about = self.out.add(about);
            let mut says = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapName /Said def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
            let known: Vec<(usize, &String)> = m.letters.iter().enumerate().filter_map(|(i, g)| Some((i + 1, g.text.as_ref()?))).collect();
            for part in known.chunks(100) {
                let _ = writeln!(says, "{} beginbfchar", part.len());
                for (c, t) in part {
                    let _ = writeln!(says, "<{c:02X}> <{}>", t.encode_utf16().map(|u| format!("{u:04X}")).collect::<String>());
                }
                says.push_str("endbfchar\n");
            }
            says.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
            let says = self.out.add(Stream::new(Default::default(), says.into_bytes()));
            let names: Vec<Object> = std::iter::once(Object::Integer(1)).chain((1..=m.letters.len()).map(|i| Object::Name(format!("g{i}").into_bytes()))).collect();
            let widths: Vec<Object> = m.letters.iter().map(|g| Object::Real(g.wide.x as f32)).collect();
            let font = dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => Object::Name(name.into_bytes()), "FirstChar" => 1, "LastChar" => m.letters.len() as i64,
                "Widths" => widths, "FontDescriptor" => about, "Encoding" => dictionary! { "Type" => "Encoding", "Differences" => names }, "ToUnicode" => says
            };
            self.out.share(0, font.into());
        }
    }
}

/// Encrypts a font's part or glyph, four bytes of noise first.
fn encrypt(b: &[u8], mut key: u16) -> Vec<u8> {
    [0u8; 4]
        .iter()
        .chain(b)
        .map(|v| {
            let c = v ^ (key >> 8) as u8;
            key = (c as u16).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
            c
        })
        .collect()
}

/// Units a thousandth of the type size is cut into.
const CUT: f64 = 4.0;

/// The letters as a Type 1 font file, named g1, g2 and so on, and how long its three parts are.
fn type1(name: &str, letters: &[Rc<Glyph>], b: [f64; 4]) -> (Vec<u8>, [usize; 3]) {
    fn int(out: &mut Vec<u8>, v: i32) {
        match v {
            -107..=107 => out.push((v + 139) as u8),
            108..=1131 => out.extend([((v - 108) / 256 + 247) as u8, ((v - 108) % 256) as u8]),
            -1131..=-108 => out.extend([((-v - 108) / 256 + 251) as u8, ((-v - 108) % 256) as u8]),
            _ => {
                out.push(255);
                out.extend(v.to_be_bytes());
            }
        }
    }
    let outline = |g: &Glyph| {
        let (mut out, mut last) = (vec![], (0, 0));
        int(&mut out, 0);
        int(&mut out, (g.wide.x * CUT).round() as i32);
        out.push(13);
        let mut to = |out: &mut Vec<u8>, p: Point| {
            let p = ((p.x * CUT).round() as i32, (p.y * CUT).round() as i32);
            int(out, p.0 - last.0);
            int(out, p.1 - last.1);
            last = p;
        };
        let mut from = Point::ZERO;
        for el in g.path.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    to(&mut out, p);
                    out.push(21);
                }
                PathEl::LineTo(p) => {
                    to(&mut out, p);
                    out.push(5);
                }
                PathEl::QuadTo(a, p) => {
                    [from + (a - from) * (2.0 / 3.0), p + (a - p) * (2.0 / 3.0), p].into_iter().for_each(|p| to(&mut out, p));
                    out.push(8);
                }
                PathEl::CurveTo(a, b, p) => {
                    [a, b, p].into_iter().for_each(|p| to(&mut out, p));
                    out.push(8);
                }
                PathEl::ClosePath => out.push(9),
            }
            from = el.end_point().unwrap_or(from);
        }
        out.push(14);
        encrypt(&out, 4330)
    };
    let [x0, y0, x1, y1] = b.map(|v| v * CUT);
    let k = 0.001 / CUT;
    let mut out = format!("%!PS-AdobeFont-1.0: {name}\n11 dict begin\n/FontName /{name} def\n/PaintType 0 def\n/FontType 1 def\n/FontMatrix [{k} 0 0 {k} 0 0] readonly def\n/Encoding StandardEncoding def\n/FontBBox {{{x0} {y0} {x1} {y1}}} readonly def\ncurrentdict end\ncurrentfile eexec\n").into_bytes();
    let first = out.len();
    let mut inner = format!("dup /Private 8 dict dup begin\n/RD {{string currentfile exch readstring pop}} executeonly def\n/ND {{noaccess def}} executeonly def\n/NP {{noaccess put}} executeonly def\n/BlueValues [] def\n/MinFeature {{16 16}} def\n/password 5839 def\n/lenIV 4 def\n2 index /CharStrings {} dict dup begin\n", letters.len() + 1).into_bytes();
    let blank = Glyph { path: BezPath::new(), wide: Vec2::ZERO, text: None, drawn: false };
    for (n, g) in std::iter::once((".notdef".to_string(), &blank)).chain(letters.iter().enumerate().map(|(i, g)| (format!("g{}", i + 1), &**g))) {
        let b = outline(g);
        inner.extend(format!("/{n} {} RD ", b.len()).into_bytes());
        inner.extend(b);
        inner.extend(b" ND\n");
    }
    inner.extend(b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\nmark currentfile closefile\n");
    out.extend(encrypt(&inner, 55665));
    let second = out.len() - first;
    let end = "0".repeat(64) + "\n";
    out.extend(format!("\n{}cleartomark\n", end.repeat(8)).into_bytes());
    let third = out.len() - first - second;
    (out, [first, second, third])
}

pub(super) const FONTS: &[(&str, F)] = &[
    ("definefont", Ps::define_font),
    ("undefinefont", |p| {
        let k = p.pop()?;
        let k = p.as_key(&k)?;
        p.category("Font").cut(k);
        Ok(())
    }),
    ("findfont", Ps::find_font),
    ("scalefont", |p| {
        let (k, f) = (p.num()?, p.dict()?);
        let d = p.scaled(&f, Affine::scale(k))?;
        p.push(V::Dict(d));
        Ok(())
    }),
    ("makefont", |p| {
        let (m, f) = (p.font_size()?, p.dict()?);
        let d = p.scaled(&f, m)?;
        p.push(V::Dict(d));
        Ok(())
    }),
    ("selectfont", |p| {
        let m = p.font_size()?;
        if !matches!(p.stack.last(), Some(Obj { v: V::Dict(_), .. })) {
            p.find_font()?;
        }
        let f = p.dict()?;
        let d = p.scaled(&f, m)?;
        (p.g.font, p.g.root) = (Some(d), None);
        Ok(())
    }),
    ("setfont", |p| {
        let f = p.dict()?;
        (p.g.font, p.g.root) = (Some(f), None);
        Ok(())
    }),
    ("currentfont", |p| {
        let f = p.g.font.clone().unwrap_or_default();
        p.push(V::Dict(f));
        Ok(())
    }),
    ("rootfont", |p| {
        let f = p.g.root.clone().or(p.g.font.clone()).unwrap_or_default();
        p.push(V::Dict(f));
        Ok(())
    }),
    ("show", |p| {
        let s = p.str()?.vec();
        p.show(&s, To::Page)
    }),
    ("ashow", |p| {
        let (s, by) = (p.str()?.vec(), p.pair()?);
        p.letters_of(&s, None, To::Page, |_, _, _, _| Ok(by))
    }),
    ("widthshow", |p| {
        let (s, c, by) = (p.str()?.vec(), p.int()?, p.pair()?);
        p.letters_of(&s, None, To::Page, |_, _, code, _| Ok(if code as i64 == c { by } else { Vec2::ZERO }))
    }),
    ("awidthshow", |p| {
        let (s, all, c, by) = (p.str()?.vec(), p.pair()?, p.int()?, p.pair()?);
        p.letters_of(&s, None, To::Page, |_, _, code, _| Ok(if code as i64 == c { all + by } else { all }))
    }),
    ("xshow", |p| p.show_far(true, false)),
    ("yshow", |p| p.show_far(false, true)),
    ("xyshow", |p| p.show_far(true, true)),
    ("kshow", |p| {
        let (s, body) = (p.str()?.vec(), p.pop()?);
        for (i, c) in s.iter().enumerate() {
            p.show(&[*c], To::Page)?;
            if let Some(next) = s.get(i + 1) {
                p.push(V::Int(*c as i64));
                p.push(V::Int(*next as i64));
                p.exec(body.clone())?;
            }
        }
        Ok(())
    }),
    ("cshow", |p| {
        let (s, body) = (p.str()?.vec(), p.pop()?);
        let font = p.g.font.clone().ok_or(E::Err("invalidfont"))?;
        for c in s {
            let (_, g) = p.glyph(&font, c, None)?;
            let (own, base) = (p.font_matrix(&font, "FontMatrix")?, p.font_matrix(&font, "\0base")?);
            let far = turned(own * base.inverse()) * (g.wide / 1000.0).to_point();
            p.push(V::Int(c as i64));
            p.push(V::Real(far.x));
            p.push(V::Real(far.y));
            p.exec(body.clone())?;
        }
        Ok(())
    }),
    ("glyphshow", |p| {
        let n = p.sym()?;
        p.letters_of(&[0], Some(n), To::Page, |_, _, _, _| Ok(Vec2::ZERO))
    }),
    ("stringwidth", |p| {
        let s = p.str()?.vec();
        let before = (p.g.clone(), p.g.ctm);
        p.move_on(Point::ZERO);
        p.show(&s, To::Nowhere)?;
        let end = p.g.at.unwrap_or_default();
        p.g = before.0;
        let v = turned(before.1).inverse() * end;
        p.push(V::Real(v.x));
        p.push(V::Real(v.y));
        Ok(())
    }),
    ("charpath", |p| {
        p.bool()?;
        let s = p.str()?.vec();
        p.show(&s, To::Path)
    }),
    // Said by procedures that draw letters.
    ("setcharwidth", |p| {
        let v = p.pair()?;
        p.letter_width(v);
        Ok(())
    }),
    ("setcachedevice", |p| {
        (0..4).try_for_each(|_| p.num().map(drop))?;
        let v = p.pair()?;
        p.letter_width(v);
        Ok(())
    }),
    ("setcachedevice2", |p| {
        (0..8).try_for_each(|_| p.num().map(drop))?;
        let v = p.pair()?;
        p.letter_width(v);
        Ok(())
    }),
    ("cachestatus", |p| {
        p.stack.extend((0..7).map(|_| Obj::from(V::Int(1000))));
        Ok(())
    }),
    ("setcachelimit", |p| p.pop().map(drop)),
    ("setcacheparams", |p| p.marked().map(drop)),
    ("currentcacheparams", |p| {
        p.stack.extend([V::Mark, V::Int(1000), V::Int(1000)].map(Obj::from));
        Ok(())
    }),
    ("findencoding", |p| {
        let k = p.pop()?;
        let k = p.as_key(&k)?;
        let v = p.category("Encoding").get(k).ok_or(E::Err("undefinedresource"))?;
        p.stack.push(v);
        Ok(())
    }),
];

impl Ps {
    fn letter_width(&mut self, v: Vec2) {
        let v = (turned(self.g.ctm) * v.to_point()).to_vec2();
        if let Some(l) = &mut self.out.letter {
            l.wide = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_fonts_have_every_letter() {
        assert_eq!((dingbat(33), dingbat(141), dingbat(254), symbol(97)), (Some("a1"), Some("a96"), Some("a191"), Some("alpha")));
        for (font, code_to_name) in [(StandardFont::Symbol, symbol as fn(u8) -> _), (StandardFont::ZapfDingBats, dingbat)] {
            for name in (33..=255).filter_map(code_to_name).filter(|n| *n != ".notdef") {
                let (path, wide) = built_in(font, name).unwrap_or_else(|| panic!("no {name}"));
                assert!(wide > 0.0 && !path.elements().is_empty(), "{name}");
            }
        }
        assert_eq!((says("a20", 52, "ZapfDingbats"), says("", 52, "ZapfDingbats")), (Some("✔".into()), Some("✔".into())));
    }
}
