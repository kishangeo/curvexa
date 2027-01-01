//! Artistic text: system font lookup, shaping (rustybuzz) and glyph outlines.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use kurbo::{Affine, BezPath, Shape as _};
use rustybuzz::ttf_parser::OutlineBuilder;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// The font libraries, for code that embeds the fonts text was laid out with.
pub use fontdb;
pub use rustybuzz::ttf_parser;

/// The generic families (what a missing font falls back to) set to fonts this system has.
/// fontdb's defaults are Windows names (Arial, Times New Roman, Courier New), which most
/// Linux systems lack, so text in a missing font would otherwise draw nothing.
fn set_fallbacks(db: &mut fontdb::Database) {
    let has = |db: &fontdb::Database, name: &str| db.faces().any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)));
    let pick = |db: &fontdb::Database, names: &[&str]| names.iter().find(|n| has(db, n)).map(|n| n.to_string());
    let sans = pick(db, &["Arial", "Helvetica", "Liberation Sans", "DejaVu Sans", "Noto Sans", "Cantarell", "Ubuntu", "FreeSans"])
        // Any font at all beats drawing nothing.
        .or_else(|| db.faces().next().and_then(|f| f.families.first()).map(|(n, _)| n.clone()));
    if let Some(f) = &sans {
        db.set_sans_serif_family(f.clone());
    }
    let serif = pick(db, &["Times New Roman", "Times", "Liberation Serif", "DejaVu Serif", "Noto Serif", "FreeSerif"]).or(sans.clone());
    if let Some(f) = serif {
        db.set_serif_family(f);
    }
    let mono = pick(db, &["Courier New", "Menlo", "Liberation Mono", "DejaVu Sans Mono", "Noto Sans Mono", "FreeMono"]).or(sans);
    if let Some(f) = mono {
        db.set_monospace_family(f);
    }
}

/// System fonts, loaded once on first use.
pub fn fonts() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        set_fallbacks(&mut db);
        db
    })
}

/// The files holding the faces of `family` (for collecting fonts for output).
pub fn font_files(family: &str) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for f in fonts().faces().filter(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(family))) {
        if let fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) = &f.source {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
    }
    out
}

/// Sorted, de-duplicated font family names.
pub fn families() -> Vec<String> {
    let mut v: Vec<String> = fonts().faces().filter_map(|f| f.families.first().map(|(n, _)| n.clone())).collect();
    v.sort_unstable_by_key(|s| s.to_lowercase());
    v.dedup();
    v
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Script {
    #[default]
    Normal,
    Super,
    Sub,
}

/// A run of characters with its own look. `None` fields take the text object's value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextSpan {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Size in the text's local units (points for text made in Curvexa).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "is_normal")]
    pub script: Script,
    /// Baseline shift in local units, positive = up.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shift: f64,
    /// Extra space after each character, as a fraction of the size.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tracking: f64,
    /// Character colour; `None` = the object's fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<crate::Color>,
    /// Each character turned this many degrees counter-clockwise about its own origin.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub angle: f64,
    /// Character width change: 0 = normal, 0.5 = half as wide again, -0.3 = narrower.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hscale: f64,
    /// Characters moved along by this share of the size (without moving the ones after).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset_x: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strike: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overline: bool,
    /// A paragraph that starts with these characters has no bullet or number (see [`Para::list`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_list: bool,
    /// Alignment of a paragraph that starts with these characters, where it is not the text's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    /// Spacing and indents of a paragraph that starts with these characters, where they are not the text's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apart: Option<Apart>,
}

/// What each paragraph of a text can have its own of (see the fields of the same names in [`Para`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Apart {
    pub line_spacing: f64,
    /// Extra room above the paragraph (points).
    pub space: f64,
    pub indent_left: f64,
    pub indent_first: f64,
    pub indent_right: f64,
}

impl Apart {
    /// `self` with what changed between `old` and `new`.
    pub fn changed(self, old: Apart, new: Apart) -> Apart {
        let pick = |own: f64, old: f64, new: f64| if old == new { own } else { new };
        Apart {
            line_spacing: pick(self.line_spacing, old.line_spacing, new.line_spacing),
            space: pick(self.space, old.space, new.space),
            indent_left: pick(self.indent_left, old.indent_left, new.indent_left),
            indent_first: pick(self.indent_first, old.indent_first, new.indent_first),
            indent_right: pick(self.indent_right, old.indent_right, new.indent_right),
        }
    }
}

pub(crate) fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_normal(s: &Script) -> bool {
    *s == Script::Normal
}

/// Size and baseline raise of synthetic superscripts and subscripts, as
/// fractions of the full size (the values CorelDRAW-compatible editors use).
pub const SCRIPT_SCALE: f64 = 0.58;
pub const SUPER_RAISE: f64 = 0.33;
pub const SUB_DROP: f64 = 0.15;
/// Slant for italics a family has no italic face for (about 12°).
const SYNTHETIC_SLANT: f64 = 0.21;

struct Builder(BezPath);

impl OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((x as f64, y as f64));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((x as f64, y as f64));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to((x1 as f64, y1 as f64), (x as f64, y as f64));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.curve_to((x1 as f64, y1 as f64), (x2 as f64, y2 as f64), (x as f64, y as f64));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

/// Font face for a family and style, falling back to the default sans-serif.
/// The flag is true when italic was asked for but the face is upright.
fn face(family: &str, bold: bool, italic: bool) -> Option<(fontdb::ID, bool)> {
    type Known = std::collections::HashMap<String, [Option<Option<(fontdb::ID, bool)>>; 4]>;
    static KNOWN: std::sync::LazyLock<std::sync::RwLock<Known>> = std::sync::LazyLock::new(Default::default);
    let look = usize::from(bold) + 2 * usize::from(italic);
    if let Some(f) = KNOWN.read().unwrap().get(family).and_then(|k| k[look]) {
        return f;
    }
    let found = find_face(family, bold, italic);
    KNOWN.write().unwrap().entry(family.to_string()).or_default()[look] = Some(found);
    found
}

fn find_face(family: &str, bold: bool, italic: bool) -> Option<(fontdb::ID, bool)> {
    let db = fonts();
    let query = fontdb::Query {
        families: &[fontdb::Family::Name(family), fontdb::Family::SansSerif],
        weight: if bold { fontdb::Weight::BOLD } else { fontdb::Weight::NORMAL },
        style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
        ..Default::default()
    };
    let id = db.query(&query)?;
    let upright = db.face(id).is_some_and(|f| f.style == fontdb::Style::Normal);
    Some((id, italic && upright))
}

/// Works with a font. One in use stays ready: opening and reading its file for each line took
/// most of the time of setting text. One only looked at (in a list of fonts) does not.
// Limitation: fonts kept ready stay in memory until the program ends.
fn with_font<T>(id: fontdb::ID, work: impl FnOnce(&rustybuzz::Face) -> T) -> Option<T> {
    enum Font {
        Seen(u8),
        Ready(&'static rustybuzz::Face<'static>),
    }
    static FONTS: std::sync::LazyLock<std::sync::RwLock<std::collections::HashMap<fontdb::ID, Font>>> = std::sync::LazyLock::new(Default::default);
    let ready = |f: Option<&Font>| if let Some(Font::Ready(f)) = f { Some(*f) } else { None };
    let mut found = ready(FONTS.read().unwrap().get(&id));
    if found.is_none() {
        let mut all = FONTS.write().unwrap();
        let entry = all.entry(id).or_insert(Font::Seen(0));
        match entry {
            Font::Seen(n) if *n < 2 => *n += 1,
            Font::Seen(_) => {
                // Held while reading, so that two threads do not both keep it.
                let (data, index) = fonts().with_face_data(id, |data, index| (data.to_vec(), index))?;
                // Damaged ones are not kept.
                rustybuzz::Face::from_slice(&data, index)?;
                *entry = Font::Ready(Box::leak(Box::new(rustybuzz::Face::from_slice(Vec::leak(data), index)?)));
            }
            Font::Ready(_) => {}
        }
        found = ready(Some(entry));
    }
    match found {
        Some(f) => Some(work(f)),
        None => fonts().with_face_data(id, |data, index| rustybuzz::Face::from_slice(data, index).map(|f| work(&f)))?,
    }
}

/// How far the font's letters reach above and below the baseline, as parts of the type size.
pub fn reach(family: &str, bold: bool, italic: bool) -> (f64, f64) {
    face(family, bold, italic)
        .and_then(|(id, _)| {
            with_font(id, |f| {
                // Windows' own measures where the font has them: CorelDRAW spaces its lines by those.
                let (up, down) = f.tables().os2.map_or((f.ascender(), f.descender()), |o| (o.windows_ascender(), o.windows_descender()));
                let em = f.units_per_em() as f64;
                (up > 0).then_some((up as f64 / em, -(down as f64) / em))
            })
        })
        .flatten()
        .unwrap_or((0.9, 0.2))
}

/// Where each line sits relative to the text's origin (x = 0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Align {
    /// Lines start at the origin.
    #[default]
    Left,
    /// Lines are centred on the origin.
    Center,
    /// Lines end at the origin.
    Right,
    /// As `Left`, and in a frame every line but a paragraph's last is spread to the frame's full width.
    Justify,
}

impl Align {
    /// How far right of the left edge of a frame `width` wide the text's origin is.
    pub fn origin(self, width: f64) -> f64 {
        match self {
            Align::Left | Align::Justify => 0.0,
            Align::Center => width / 2.0,
            Align::Right => width,
        }
    }
}

impl Align {
    pub fn is_left(&self) -> bool {
        *self == Align::Left
    }
}

/// Paragraph settings of a text object.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Para {
    /// Break rules: no line starts with one of these characters (empty = no rule).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub no_start: String,
    /// Break rules: no line ends with one of these characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub no_end: String,
    /// Tab stop positions from the line start (points), in order; past the
    /// last one, tabs fall on every [`TAB_STOP`]. Empty = every [`TAB_STOP`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<f64>,
    /// Drop cap: the first letter spans this many lines (0 = none).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub drop_cap: u32,
    /// Room between the drop cap and the lines beside it (points); the letter itself is then as tall as the
    /// lines, small letters too. None, in drawings from before 2027: a tenth of the size, letters as tall as capitals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_gap: Option<f64>,
    /// Line spacing as a multiple of the type size (0 = the usual 1.2).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub line_spacing: f64,
    /// Extra space after every character, and after every space (points).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub char_spacing: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub word_spacing: f64,
    /// Indents (points): all lines from the left, the first line of each paragraph further, and from the right.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub indent_left: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub indent_first: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub indent_right: f64,
    /// OpenType features on or off, as "liga", "-liga", "smcp", "onum" ...
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Paragraph text in this many columns (0 or 1: one), `gutter` apart.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub columns: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gutter: f64,
    /// The frame's height (points): a column holds as many lines as fit. 0 = columns of equal length.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub frame_height: f64,
    /// The frame's width (filled in when laid out, from the text's wrap width).
    #[serde(skip)]
    pub frame_width: f64,
    /// Areas other objects keep clear (x0, y0, x1, y1: x from the frame's left edge, y from the first baseline):
    /// lines beside them are shortened. Kept up to date from the document's wrap list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wrap_around: Vec<[f64; 4]>,
    /// Text fitted to a path (text-local space): glyphs sit along it, the baseline on the path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_path: Option<OnPath>,
    /// Text on a path mirrored: left to right (it runs back from the path's end) and
    /// top to bottom (it hangs on the other side of the path).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub path_mirror_h: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub path_mirror_v: bool,
    /// Only this many lines are drawn (0: all): the rest flows on into a linked frame.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub max_lines: usize,
    /// Extra room between paragraphs (points).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub space_after: f64,
    /// Bullets or numbers in front of the paragraphs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<List>,
    /// The first line carries on a paragraph of the frame before (set for linked frames).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continued: bool,
    /// Justified lines may squeeze their spaces to this share of their width to fit another word,
    /// and a paragraph's last line does (0: spaces only stretch).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub min_space: f64,
    /// With `min_space`: only lines that need it are squeezed, so last lines keep their own spaces, and spaces
    /// stretch as far as it takes (as page layout programs set justified text; paragraphs out of PDFs have it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub squeeze_as_needed: bool,
    /// Line ends to keep, for paragraphs whose program chose them over the whole paragraph (see [`Kept`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Kept>,
    /// Room above each line besides the line spacing (filled in when laid out).
    #[serde(skip)]
    pub steps: Vec<f64>,
}

/// The line ends a paragraph text came with: they hold until its words, their look or the frame change,
/// and then the lines are broken anew.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// The characters (spaces and hyphens) lines end at.
    pub ends: Vec<usize>,
    /// How many times the width of the frame its words are long.
    pub long: f64,
}

/// Bullets or numbers standing out to the left of their paragraphs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    /// 0: `bullet`; else numbers, in style `numbers - 1` of [`crate::edit::page_number`].
    pub numbers: u8,
    pub bullet: String,
    /// Written after a number.
    pub suffix: String,
    /// The first paragraph's number.
    pub start: u32,
    /// How far the text stands in from the bullet (points).
    pub indent: f64,
    /// The bullet's font (empty: the text's) and its size, as a multiple of the text's.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub font: String,
    pub scale: f64,
}

impl Default for List {
    fn default() -> Self {
        List { numbers: 0, bullet: "\u{2022}".into(), suffix: ".".into(), start: 1, indent: 14.0, font: String::new(), scale: 1.0 }
    }
}

impl List {
    /// What stands in front of the `n`th paragraph with text in it (from 0).
    pub fn marker(&self, n: usize) -> String {
        match self.numbers {
            0 => self.bullet.clone(),
            style => format!("{}{}", crate::edit::page_number(self.start.saturating_add(n as u32).min(9999), style - 1), self.suffix),
        }
    }
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

/// Where fitted text runs: along `path` from `offset` points in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OnPath {
    pub path: BezPath,
    pub offset: f64,
}

impl OnPath {
    /// The path flattened: points with the distance along to each.
    fn samples(&self) -> Vec<(kurbo::Point, f64)> {
        let mut pts: Vec<kurbo::Point> = vec![];
        kurbo::flatten(self.path.iter(), 0.1, |el| match el {
            kurbo::PathEl::MoveTo(p) if pts.is_empty() => pts.push(p),
            kurbo::PathEl::MoveTo(_) => {}
            kurbo::PathEl::LineTo(p) => pts.push(p),
            kurbo::PathEl::ClosePath => {
                if let Some(&p) = pts.first() {
                    pts.push(p)
                }
            }
            _ => {}
        });
        pts.dedup_by(|a, b| (*a - *b).hypot() < 1e-9);
        let mut d = 0.0;
        pts.iter().enumerate().map(|(i, &p)| {
            if i > 0 {
                d += (p - pts[i - 1]).hypot();
            }
            (p, d)
        }).collect()
    }
}

/// The map taking a glyph centred at `x` on a straight baseline (y = 0) to its place along the path.
fn along(samples: &[(kurbo::Point, f64)], offset: f64, x: f64, mirror: (bool, bool)) -> Affine {
    if samples.len() < 2 {
        return Affine::IDENTITY;
    }
    let s = if mirror.0 { samples[samples.len() - 1].1 - x - offset } else { x + offset };
    // The segment holding `s` (the end ones carry on straight past the path's ends).
    let i = samples.partition_point(|p| p.1 < s).clamp(1, samples.len() - 1);
    let ((a, da), (b, db)) = (samples[i - 1], samples[i]);
    let dir = (b - a) / (db - da).max(1e-12);
    let p = a + dir * (s - da);
    let flip = Affine::scale_non_uniform(if mirror.0 { -1.0 } else { 1.0 }, if mirror.1 { -1.0 } else { 1.0 });
    Affine::translate(p.to_vec2()) * Affine::rotate(dir.y.atan2(dir.x)) * flip * Affine::translate((-x, 0.0))
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

impl Para {
    pub fn is_default(&self) -> bool {
        *self == Para::default()
    }

    /// Distance between baselines for type of `size`.
    pub fn line_height(&self, size: f64) -> f64 {
        size * if self.line_spacing > 0.0 { self.line_spacing } else { 1.2 }
    }

    /// Whether justified lines squeeze their spaces (not beside objects: such lines may jump one).
    fn squeezes(&self) -> bool {
        self.min_space > 0.0 && self.min_space < 1.0 && self.frame_width > 0.0 && self.wrap_around.is_empty()
    }

    fn cols(&self) -> usize {
        if self.frame_width > 0.0 { self.columns.max(1) as usize } else { 1 }
    }

    /// Width of one column of a frame `width` wide.
    pub fn column_width(&self, width: f64) -> f64 {
        let n = self.cols() as f64;
        ((width - self.gutter * (n - 1.0)) / n).max(1.0)
    }

    /// Where the text of a paragraph starts: past the left indent and any bullet (`bare`: it has none).
    fn left(&self, own: Option<Apart>, bare: bool) -> f64 {
        own.map_or(self.indent_left, |a| a.indent_left) + self.list.as_ref().filter(|_| !bare && self.on_path.is_none()).map_or(0.0, |l| l.indent)
    }

    /// The spacing and indents of the paragraphs that have none of their own.
    pub fn apart(&self) -> Apart {
        Apart { line_spacing: self.line_spacing, space: self.space_after, indent_left: self.indent_left, indent_first: self.indent_first, indent_right: self.indent_right }
    }

    pub fn set_apart(&mut self, a: Apart) {
        (self.line_spacing, self.space_after, self.indent_left, self.indent_first, self.indent_right) = (a.line_spacing, a.space, a.indent_left, a.indent_first, a.indent_right);
    }

    /// Room above a line besides the text's line spacing, in a paragraph with its `own` settings.
    fn step(&self, own: Option<Apart>, starts: bool, size: f64) -> f64 {
        let a = own.unwrap_or(self.apart());
        Para { line_spacing: a.line_spacing, ..Default::default() }.line_height(size) - self.line_height(size) + if starts { a.space } else { 0.0 }
    }

    /// Fills in the room above the lines of the (wrapped) `spans`, for type of `size`.
    pub fn with_steps(mut self, spans: &[TextSpan], size: f64) -> Para {
        self.steps.clear();
        if self.space_after != 0.0 || spans.iter().any(|s| s.apart.is_some()) {
            let own = by_line(spans, |s| s.apart);
            let breaks = spans.iter().flat_map(|s| s.text.chars()).filter(|c| LINE_ENDS.contains(c));
            self.steps = std::iter::once(0.0).chain(breaks.zip(own.iter().skip(1)).map(|(c, &own)| self.step(own, c == '\n', size))).collect();
        }
        self
    }

    /// How tall the columns are, for `lines` lines in all of type `size`. Even columns grow
    /// to make up for the room objects and the space between paragraphs take.
    pub fn column_height(&self, lines: usize, line_h: f64, size: f64) -> f64 {
        let n = self.cols();
        if n == 1 {
            return f64::INFINITY;
        }
        if self.frame_height > 0.0 {
            return self.frame_height;
        }
        let mut per = lines.div_ceil(n).max(1);
        while per < MAX_ROWS && self.places_in(per as f64 * line_h, lines, line_h, size).last().is_some_and(|p| p.0 >= n) {
            per += 1;
        }
        per as f64 * line_h
    }

    /// How many of `lines` lines fit in the frame (at least one).
    pub fn lines_that_fit(&self, lines: usize, line_h: f64, size: f64) -> usize {
        self.places_in(self.frame_height, lines, line_h, size).iter().take_while(|p| p.0 < self.cols()).count().max(1)
    }

    /// The first place (column, how far down) at or after `at` with room for text, in columns `height` tall.
    fn next_place(&self, mut at: (usize, f64), height: f64, line_h: f64, size: f64) -> (usize, f64) {
        for _ in 0..MAX_ROWS {
            if at.1 > 0.0 && at.1 + line_h > height + 1e-6 {
                at = (at.0 + 1, 0.0);
            }
            if self.room_at(at, size).is_some() {
                break;
            }
            at.1 += line_h;
        }
        at
    }

    /// The column of each of `lines` lines and how far down it is: rows an object leaves no room on are skipped.
    pub fn places(&self, lines: usize, line_h: f64, size: f64) -> Vec<(usize, f64)> {
        self.places_in(self.column_height(lines, line_h, size), lines, line_h, size)
    }

    fn places_in(&self, height: f64, lines: usize, line_h: f64, size: f64) -> Vec<(usize, f64)> {
        let mut at = (0, 0.0);
        (0..lines)
            .map(|line| {
                at.1 += self.steps.get(line).unwrap_or(&0.0);
                let here = self.next_place(at, height, line_h, size);
                at = (here.0, here.1 + line_h);
                here
            })
            .collect()
    }

    /// How far right of the frame's left edge column `col` starts.
    fn column_x(&self, col: usize) -> f64 {
        col as f64 * (self.column_width(self.frame_width) + self.gutter)
    }

    /// The baseline of each of `lines` lines of type `size`, down from the first row's.
    pub fn baselines(&self, lines: usize, line_h: f64, size: f64) -> Vec<f64> {
        self.places(lines, line_h, size).iter().map(|p| p.1).collect()
    }

    /// The line at local point (`x`, `y`) (`x` from the frame's left edge, `y` from the first row's top).
    pub fn line_at(&self, x: f64, y: f64, lines: usize, line_h: f64, size: f64) -> usize {
        let places = self.places(lines, line_h, size);
        let step = self.column_x(1);
        let last = places.last().map_or(0, |p| p.0);
        let col = if self.cols() > 1 { ((x / step).floor().max(0.0) as usize).min(last) } else { 0 };
        // The last line at or above the point, or its column's first.
        places.iter().rposition(|p| p.0 == col && p.1 <= y.max(0.0)).or_else(|| places.iter().position(|p| p.0 == col)).unwrap_or(0)
    }

    /// Room for the line `y` down column `col`, beside objects text wraps round, from the
    /// column's left edge: (extra left indent, right end), plus the gap an object in
    /// the middle leaves (text runs on both sides of it, jumping from the gap's start
    /// to its end). An object on the left half pushes the line's start past it; one on
    /// the right half ends the line before it. None: no room worth using.
    fn room_at(&self, (col, y): (usize, f64), size: f64) -> Option<Room> {
        let width = if self.frame_width > 0.0 { self.column_width(self.frame_width) } else { 0.0 };
        let (mut left, mut right) = (0.0f64, width);
        if self.wrap_around.is_empty() || width <= 0.0 {
            return Some(((left, right), None));
        }
        let (top, bottom) = (y - size, y + 0.3 * size);
        let cx = self.column_x(col);
        // Room for a few words.
        let enough = 3.0 * size;
        let mut gap: Option<(f64, f64)> = None;
        for &[x0, y0, x1, y1] in &self.wrap_around {
            let (x0, x1) = (x0 - cx, x1 - cx);
            if y1 <= top || y0 >= bottom || x1 <= 0.0 || x0 >= width {
                continue;
            }
            // Room on both sides: the text straddles it.
            if x0 >= enough && width - x1 >= enough {
                gap = Some(gap.map_or((x0, x1), |(a, b)| (a.min(x0), b.max(x1))));
            } else if (x0 + x1) / 2.0 < width / 2.0 {
                left = left.max(x1)
            } else {
                right = right.min(x0)
            }
        }
        if (left > 0.0 || right < width) && right - left < enough {
            return None;
        }
        Some(((left, right), gap.filter(|g| g.0 > left && g.1 < right)))
    }

    /// Where a tab at `x` jumps to.
    pub fn next_tab(&self, x: f64) -> f64 {
        if let Some(&t) = self.tabs.iter().find(|&&t| t > x + 1e-9) {
            return t;
        }
        let from = self.tabs.last().copied().unwrap_or(0.0).max(0.0);
        from + (((x - from + 1e-9) / TAB_STOP).floor() + 1.0) * TAB_STOP
    }
}

/// A line's left indent and right end, and the gap in it (see [`Para::room_at`]).
type Room = ((f64, f64), Option<(f64, f64)>);

/// Where looking for a row clear of objects gives up.
const MAX_ROWS: usize = 10_000;

/// Distance between tab stops: half an inch.
pub const TAB_STOP: f64 = 36.0;

/// Outlines of styled spans, one path per span, with the first line's
/// baseline at y = 0 and each line placed on x = 0 by `align`. A '\n' in any
/// span starts a new line, `line_height` apart. Y points down.
// Limitation: each span is shaped on its own (no kerning across span joins) and reshaped on every call;
// cache by content if text-heavy pages get slow.
pub fn layout(spans: &[TextSpan], font: &str, size: f64, line_height: f64, align: Align) -> Vec<BezPath> {
    shape_spans(spans, font, size, line_height, align, &Para::default(), true).0
}

/// Text taken apart one step (Break Apart): several lines into lines, one line into words, one word
/// into letters, each a text of its own where it stood. Empty when there is nothing to part.
pub fn taken_apart(s: &crate::Shape) -> Vec<crate::Shape> {
    let Some((runs, font, size, align, para)) = s.geometry.text_runs() else { return vec![] };
    let line_h = para.line_height(size);
    let chars: Vec<char> = plain(&runs).chars().collect();
    let carets = carets_para(&runs, font, size, line_h, align, &para);
    let glyphs = glyphs_para(&runs, font, size, line_h, align, &para);
    let down = para.baselines(1 + chars.iter().filter(|c| LINE_ENDS.contains(c)).count(), line_h, size);
    let place = |i: usize| Affine::translate((carets[i].0, down.get(carets[i].1).copied().unwrap_or(0.0)));
    let text = |mut spans: Vec<TextSpan>, word_spacing: f64, at: Affine| {
        spans.iter_mut().for_each(|s| (s.align, s.apart, s.no_list) = (None, None, false));
        let text = plain(&spans);
        if spans.iter().all(is_unstyled) {
            spans.clear();
        }
        let para = Para { line_spacing: para.line_spacing, char_spacing: para.char_spacing, word_spacing, features: para.features.clone(), ..Default::default() };
        let geometry = crate::Geometry::Text { text, font: font.to_string(), size, spans, align: Align::Left, wrap: None, para };
        crate::Shape { id: 0, geometry, transform: s.transform * at, ..s.clone() }
    };
    let split = |ends: &dyn Fn(char) -> bool| {
        let (mut out, mut from) = (vec![], 0);
        for i in 0..=chars.len() {
            if i == chars.len() || ends(chars[i]) {
                if chars[from..i].iter().any(|c| !c.is_whitespace()) {
                    out.push(from..i);
                }
                from = i + 1;
            }
        }
        out
    };
    let mut out = vec![];
    if para.on_path.is_none() {
        // Lines; also parted where they jump an object or a tab, which the pieces could not do again.
        let mut lines = split(&|c| LINE_ENDS.contains(&c) || c == GAP_JUMP || c == '\t');
        // The bullets and numbers.
        if let Some(l) = &para.list {
            let (mut first, mut fresh, mut n) = (true, !para.continued, 0);
            for (i, c) in chars.iter().enumerate() {
                if LINE_ENDS.contains(c) {
                    (first, fresh) = (true, fresh || *c == '\n');
                } else if std::mem::take(&mut first) && std::mem::take(&mut fresh) {
                    let mut look = slice(&runs, i..i + 1).remove(0);
                    if !look.no_list {
                        (look.text, look.size) = (l.marker(n), Some(look.size.unwrap_or(size) * l.scale));
                        if !l.font.is_empty() {
                            look.font = Some(l.font.clone());
                        }
                        out.push(text(vec![look], 0.0, Affine::translate((-l.indent, 0.0)) * place(i)));
                        n += 1;
                    }
                }
            }
        }
        // A drop cap, as large as it is.
        if let Some(line) = lines.first_mut().filter(|_| para.drop_cap > 0) {
            if let Some(g) = glyphs.iter().find(|g| g.text.starts_with(chars[line.start])) {
                let [a, _, _, _, x, y] = g.transform.as_coeffs();
                let mut look = slice(&runs, line.start..line.start + 1);
                (look[0].size, look[0].shift) = (Some(a * g.units_per_em as f64), 0.0);
                out.push(text(look, 0.0, Affine::translate((x, y))));
                line.start += 1;
            }
        }
        if out.len() + lines.len() > 1 {
            for r in lines.into_iter().filter(|r| !r.is_empty()) {
                let mut words = slice(&runs, r.clone());
                if let (Some(dash), Some(last)) = (chars.get(r.end).and_then(|&c| end_dash(c)), words.last_mut()) {
                    last.text.push(dash);
                }
                // As wide as it was: justified lines have wider spaces.
                let gaps = plain(&words).matches(' ').count();
                let own = Para { frame_width: 0.0, ..para.clone() };
                let own = Para { char_spacing: own.char_spacing, word_spacing: own.word_spacing, features: own.features, ..Default::default() };
                let wide = carets_para(&words, font, size, line_h, Align::Left, &own).last().map_or(0.0, |c| c.0);
                let more = carets[r.end].0 - carets[r.start].0 - wide;
                out.push(text(words, para.word_spacing + if gaps > 0 && more.abs() > 0.01 { more / gaps as f64 } else { 0.0 }, place(r.start)));
            }
            return out;
        }
        let words = split(&|c| c.is_whitespace());
        if words.len() > 1 {
            return words.into_iter().map(|r| text(slice(&runs, r.clone()), para.word_spacing, place(r.start))).collect();
        }
    }
    // Letters: characters without a width of their own (accents, parts of a ligature) stay with the one before.
    let mut letters: Vec<std::ops::Range<usize>> = vec![];
    for i in (0..chars.len()).filter(|&i| !chars[i].is_whitespace()) {
        match letters.last_mut() {
            Some(l) if l.end == i && carets[i].0 == carets[i + 1].0 => l.end += 1,
            _ => letters.push(i..i + 1),
        }
    }
    let seen: Vec<&PlacedGlyph> = glyphs.iter().filter(|g| !g.text.trim().is_empty()).collect();
    if letters.len() < 2 || (para.on_path.is_some() && seen.len() != letters.len()) {
        return vec![];
    }
    let letter = |(k, r): (usize, std::ops::Range<usize>)| {
        let mut look = slice(&runs, r.clone());
        let mut at = place(r.start);
        if para.on_path.is_some() {
            // Turned as it stands on the path.
            let ([a, b, _, _, x, y], turned) = (seen[k].transform.as_coeffs(), look[0].angle.to_radians());
            at = Affine::translate((x, y)) * Affine::rotate(b.atan2(a) + turned);
            look.iter_mut().for_each(|s| (s.shift, s.offset_x) = (0.0, 0.0));
        }
        text(look, 0.0, at)
    };
    letters.into_iter().enumerate().map(letter).collect()
}

/// One glyph as laid out: which font face and glyph, where it goes, and the text it stands for.
#[derive(Clone, Debug)]
pub struct PlacedGlyph {
    /// The span (of the spans given) it belongs to.
    pub span: usize,
    pub face: fontdb::ID,
    pub glyph: u16,
    /// Font units (Y up, one em = `units_per_em`) to the text's own space (Y down).
    pub transform: Affine,
    /// The characters it shows (empty for the second and later glyphs of one cluster).
    pub text: String,
    pub units_per_em: u16,
}

/// Every glyph of the text, placed exactly as [`layout_para`] draws it (for PDF text).
pub fn glyphs_para(spans: &[TextSpan], font: &str, size: f64, line_height: f64, align: Align, para: &Para) -> Vec<PlacedGlyph> {
    shape_spans(spans, font, size, line_height, align, para, false).2
}

/// As [`layout`], with tab stops and a drop cap.
pub fn layout_para(spans: &[TextSpan], font: &str, size: f64, line_height: f64, align: Align, para: &Para) -> Vec<BezPath> {
    shape_spans(spans, font, size, line_height, align, para, true).0
}

/// Caret positions as (x, line) for every character boundary: entry `i` is just
/// before character `i`, and there is one more after the last. Same placement as [`layout`].
pub fn carets(spans: &[TextSpan], font: &str, size: f64, line_height: f64, align: Align) -> Vec<(f64, usize)> {
    shape_spans(spans, font, size, line_height, align, &Para::default(), false).1
}

/// As [`carets`], with tab stops and a drop cap.
pub fn carets_para(spans: &[TextSpan], font: &str, size: f64, line_height: f64, align: Align, para: &Para) -> Vec<(f64, usize)> {
    shape_spans(spans, font, size, line_height, align, para, false).1
}

/// A line break that shows a hyphen at the end of its line: what an optional
/// hyphen (U+00AD) becomes where [`wrap`] breaks a line at it.
pub const HYPHEN_BREAK: char = '\u{2028}';

/// A line break [`wrap`] makes (so it is not the end of a paragraph): a
/// space that became the end of a line.
pub const SOFT_BREAK: char = '\u{0085}';

/// Line breaks after an em dash and an en dash, which show at the end of the line.
const EM_BREAK: char = '\u{FDD1}';
const EN_BREAK: char = '\u{FDD2}';

/// Everything that ends a line of a wrapped text; all but the first are breaks [`wrap`] made.
pub const LINE_ENDS: [char; 5] = ['\n', HYPHEN_BREAK, SOFT_BREAK, EM_BREAK, EN_BREAK];

/// The dash a line break shows at the end of its line.
pub fn end_dash(c: char) -> Option<char> {
    match c {
        HYPHEN_BREAK => Some('-'),
        EM_BREAK => Some('\u{2014}'),
        EN_BREAK => Some('\u{2013}'),
        _ => None,
    }
}

/// The line break in place of `c`, where a line can end at it.
pub fn break_at(c: char) -> Option<char> {
    match c {
        ' ' => Some(SOFT_BREAK),
        '-' | '\u{AD}' => Some(HYPHEN_BREAK),
        '\u{2014}' => Some(EM_BREAK),
        '\u{2013}' => Some(EN_BREAK),
        _ => None,
    }
}

/// A space [`wrap`] turned into a jump over an object the line straddles
/// (text continues on the same line, past the object).
pub const GAP_JUMP: char = '\u{E0A0}';

/// The drop cap's span: the first character on its own, big enough to reach from the
/// top of the first line to the baseline of line `n`, its baseline lowered to there.
/// Returns the spans and, for each, the span it came from.
fn with_drop_cap(spans: &[TextSpan], font: &str, size: f64, line_height: f64, para: &Para) -> (Vec<TextSpan>, Vec<usize>) {
    let n = para.drop_cap;
    let first = spans.iter().position(|s| !s.text.is_empty());
    let Some(fi) = first.filter(|&i| n >= 2 && !spans[i].text.starts_with(|c: char| c.is_whitespace())) else {
        return (spans.to_vec(), (0..spans.len()).collect());
    };
    let s = &spans[fi];
    let base = s.size.unwrap_or(size);
    let drop = (n - 1) as f64 * line_height;
    // Capitals are about 0.72 of the type size.
    let mut big = (drop + 0.72 * base) / 0.72;
    let ch = s.text.chars().next().unwrap();
    if para.cap_gap.is_some() {
        let one = TextSpan { text: ch.to_string(), size: None, shift: 0.0, script: Script::Normal, ..s.clone() };
        let tall = -layout(&[one], font, 1.0, 1.0, Align::Left)[0].bounding_box().y0;
        if tall > 0.2 {
            big = (drop + reach(s.font.as_deref().unwrap_or(font), s.bold, s.italic).0 * base) / tall;
        }
    }
    let cap = TextSpan { text: ch.to_string(), size: Some(big), shift: s.shift - drop, ..s.clone() };
    let rest = TextSpan { text: s.text[ch.len_utf8()..].to_string(), ..s.clone() };
    let mut out: Vec<TextSpan> = spans[..fi].to_vec();
    let mut origin: Vec<usize> = (0..fi).collect();
    out.extend([cap, rest]);
    origin.extend([fi, fi]);
    out.extend(spans[fi + 1..].iter().cloned());
    origin.extend(fi + 1..spans.len());
    (out, origin)
}

/// Fonts of symbols (Wingdings) keep their glyphs at U+F000 on, by the character's code in
/// Windows' Western set: the character to look up for `ch`.
/// Returns it with its glyph.
fn symbol_char(ch: char, face: &rustybuzz::ttf_parser::Face) -> (char, Option<rustybuzz::ttf_parser::GlyphId>) {
    // Codes 0x80 to 0x9F; the others are the character's own.
    const HIGH: &str = "\u{20AC}\u{81}\u{201A}\u{192}\u{201E}\u{2026}\u{2020}\u{2021}\u{2C6}\u{2030}\u{160}\u{2039}\u{152}\u{8D}\u{17D}\u{8F}\u{90}\u{2018}\u{2019}\u{201C}\u{201D}\u{2022}\u{2013}\u{2014}\u{2DC}\u{2122}\u{161}\u{203A}\u{153}\u{9D}\u{17E}\u{178}";
    let gid = face.glyph_index(ch);
    let tables = face.tables().cmap.map(|c| c.subtables);
    let Some(symbols) = tables.filter(|_| !ch.is_control() || !ch.is_ascii()).and_then(|t| t.into_iter().find(|s| s.platform_id == rustybuzz::ttf_parser::PlatformId::Windows && s.encoding_id == 0)) else { return (ch, gid) };
    if gid.is_some() {
        return (ch, gid);
    }
    let code = HIGH.chars().position(|c| c == ch).map_or(ch as u32, |i| 0x80 + i as u32);
    // Characters already there (U+F0..) are looked up as they are.
    let code = if code < 0x100 { 0xF000 + code } else { code };
    match (symbols.glyph_index(code), char::from_u32(code)) {
        (Some(g), Some(c)) => (c, Some(g)),
        _ => (ch, None),
    }
}

/// Width of `text` set in `family` at `size`.
pub fn width(text: &str, family: &str, size: f64) -> f64 {
    let run = TextSpan { text: text.into(), ..Default::default() };
    carets(&[run], family, size, size, Align::Left).last().map_or(0.0, |c| c.0)
}

fn span_size(s: &TextSpan, size: f64) -> f64 {
    s.size.unwrap_or(size)
}

/// A bullet or number set in one line from the origin: each glyph's outline and what it is.
/// A font without the bullet borrows Arial's.
fn marker_glyphs(text: &str, family: &str, bold: bool, italic: bool, size: f64) -> Vec<(BezPath, PlacedGlyph)> {
    let set = |family: &str, whole: bool| {
        let (id, slant) = face(family, bold, italic)?;
        fonts().with_face_data(id, |data, index| {
            let face = rustybuzz::ttf_parser::Face::parse(data, index).ok()?;
            let scale = size / face.units_per_em() as f64;
            let (mut x, mut out) = (0.0, vec![]);
            for ch in text.chars() {
                let Some(gid) = symbol_char(ch, &face).1 else {
                    if whole { return None } else { continue }
                };
                let transform = Affine::translate((x, 0.0)) * Affine::scale_non_uniform(scale, -scale) * Affine::new([1.0, 0.0, if slant { SYNTHETIC_SLANT } else { 0.0 }, 1.0, 0.0, 0.0]);
                let mut b = Builder(BezPath::new());
                face.outline_glyph(gid, &mut b);
                out.push((transform * b.0, PlacedGlyph { span: 0, face: id, glyph: gid.0, transform, text: ch.into(), units_per_em: face.units_per_em() }));
                x += face.glyph_hor_advance(gid).unwrap_or(0) as f64 * scale;
            }
            Some(out)
        })?
    };
    set(family, true).or_else(|| set("Arial", false)).unwrap_or_default()
}

/// For each line, what `of` says of the characters its paragraph starts with.
fn by_line<T: Copy + Default>(spans: &[TextSpan], of: impl Fn(&TextSpan) -> T) -> Vec<T> {
    let (mut out, mut fresh) = (vec![], true);
    for (ch, v) in spans.iter().flat_map(|s| { let v = of(s); s.text.chars().map(move |c| (c, v)) }) {
        if fresh {
            out.push(v);
        }
        fresh = ch == '\n';
        if ch != '\n' && LINE_ENDS.contains(&ch) {
            out.push(out.last().copied().unwrap_or_default());
        }
    }
    if fresh {
        out.push(T::default());
    }
    out
}

/// Characters `range` grown to whole paragraphs, with their line breaks.
pub fn paragraphs(spans: &[TextSpan], range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let chars: Vec<char> = plain(spans).chars().collect();
    let (start, end) = (range.start.min(chars.len()), range.end.min(chars.len()));
    // A selection that takes in a line break stops there.
    let last = if end > start && chars[end - 1] == '\n' { end - 1 } else { end };
    let a = chars[..start].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1);
    a..chars[last..].iter().position(|&c| c == '\n').map_or(chars.len(), |i| last + i + 1)
}

/// The alignment of the paragraphs of characters `range` set to `to`, in a text aligned as `text`.
pub fn align_paragraphs(spans: &[TextSpan], range: std::ops::Range<usize>, to: Align, text: Align) -> Vec<TextSpan> {
    restyle(spans, paragraphs(spans, range), |s| s.align = (to != text).then_some(to))
}

/// The paragraphs of characters `range` set apart: what changed between `old` and `new`, in a text set as `text`.
pub fn set_paragraphs_apart(spans: &[TextSpan], range: std::ops::Range<usize>, old: Apart, new: Apart, text: Apart) -> Vec<TextSpan> {
    restyle(spans, paragraphs(spans, range), |s| s.apart = Some(s.apart.unwrap_or(text).changed(old, new)).filter(|a| *a != text))
}

/// The spacing and indents of the paragraph character `at` is in, if it has its own.
pub fn apart_at(spans: &[TextSpan], at: usize) -> Option<Apart> {
    slice(spans, paragraphs(spans, at..at)).first().and_then(|s| s.apart)
}

/// The alignment of the paragraph character `at` is in, if it has its own.
pub fn align_at(spans: &[TextSpan], at: usize) -> Option<Align> {
    slice(spans, paragraphs(spans, at..at)).first().and_then(|s| s.align)
}

/// How many paragraphs of `spans` get a bullet or number.
pub fn listed(spans: &[TextSpan], para: &Para) -> usize {
    let bare = by_line(spans, |s| s.no_list);
    plain(spans).split('\n').enumerate().filter(|&(i, p)| !p.is_empty() && !bare[i] && (i > 0 || !para.continued)).count()
}

// Limitation: caret lookup is O(chars x glyphs) per run and ligatures put inner carets after the ligature; fine for artistic text.
/// `draw`: with the outlines, which take most of the time; else the paths stay empty but for lines under letters.
fn shape_spans(spans: &[TextSpan], font: &str, size: f64, line_height: f64, align: Align, para: &Para, draw: bool) -> (Vec<BezPath>, Vec<(f64, usize)>, Vec<PlacedGlyph>) {
    let Some((split, from)) = with_borrowed(spans, font) else { return shape_stretched(spans, font, size, line_height, align, para, None, draw) };
    let (parts, carets, mut glyphs) = shape_stretched(&split, font, size, line_height, align, para, None, draw);
    let mut paths = vec![BezPath::new(); spans.len()];
    for (p, &i) in parts.iter().zip(&from) {
        paths[i].extend(p.iter());
    }
    glyphs.iter_mut().for_each(|g| g.span = from[g.span]);
    (paths, carets, glyphs)
}

/// The spans with the characters their fonts lack in fonts that have them, and for each the span
/// it came from; `None` where nothing is missing.
fn with_borrowed(spans: &[TextSpan], font: &str) -> Option<(Vec<TextSpan>, Vec<usize>)> {
    if spans.iter().all(|s| s.text.is_ascii()) {
        return None;
    }
    let (mut out, mut from) = (vec![], vec![]);
    for (i, s) in spans.iter().enumerate() {
        let mut parts: Vec<(Option<String>, String)> = vec![];
        for c in s.text.chars() {
            // Accents and joiners go with the letter before them.
            let follows = matches!(c as u32, 0x300..=0x36F | 0x200C | 0x200D | 0xFE00..=0xFE0F);
            let own = match parts.last() {
                Some(p) if follows => p.0.clone(),
                _ => borrowed(s.font.as_deref().unwrap_or(font), s.bold, s.italic, c),
            };
            // The spaces between borrowed words go with them: fewer, longer runs.
            if let [.., before, spaces] = &mut parts[..] {
                if own.is_some() && before.0 == own && spaces.1.trim_matches(' ').is_empty() {
                    before.1.push_str(&spaces.1);
                    parts.pop();
                }
            }
            match parts.last_mut() {
                Some(p) if p.0 == own => p.1.push(c),
                _ => parts.push((own, c.into())),
            }
        }
        if parts.is_empty() {
            parts.push((None, String::new()));
        }
        for (own, text) in parts {
            out.push(TextSpan { font: own.or_else(|| s.font.clone()), text, ..s.clone() });
            from.push(i);
        }
    }
    (out.len() > spans.len() || out.iter().zip(spans).any(|(a, b)| a.font != b.font)).then_some((out, from))
}

/// The family to take `c` from if `family` has no such character and another has.
fn borrowed(family: &str, bold: bool, italic: bool, c: char) -> Option<String> {
    // Ones not drawn, and those that mean something else in every font.
    if c.is_ascii() || c.is_control() || c.is_whitespace() || matches!(c as u32, 0xAD | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0xE000..=0xF8FF | 0xFDD0..=0xFDEF | 0xFEFF) {
        return None;
    }
    type Known = std::collections::HashMap<(String, bool, bool, char), Option<String>>;
    static KNOWN: std::sync::LazyLock<std::sync::Mutex<Known>> = std::sync::LazyLock::new(Default::default);
    let key = (family.to_string(), bold, italic, c);
    if let Some(f) = KNOWN.lock().unwrap().get(&key) {
        return f.clone();
    }
    let has = |id: fontdb::ID| {
        let drawn = |data: &[u8], index| {
            let f = rustybuzz::ttf_parser::Face::parse(data, index).ok()?;
            f.outline_glyph(symbol_char(c, &f).1?, &mut Builder(BezPath::new()))
        };
        fonts().with_face_data(id, |data, index| drawn(data, index).is_some()).unwrap_or(false)
    };
    let set = |name: &str| face(name, bold, italic).is_some_and(|f| has(f.0));
    // Like the text's own first, then those with many signs, then any.
    const FIRST: [&str; 12] = ["Arial", "Times New Roman", "Segoe UI", "Cambria Math", "Segoe UI Symbol", "Nirmala UI", "Microsoft YaHei", "Arial Unicode MS", "Apple Symbols", "DejaVu Sans", "Noto Sans", "Noto Sans Symbols2"];
    let installed = |name: &str| fonts().faces().any(|f| f.families.iter().any(|(n, _)| n == name));
    let found = if set(family) {
        None
    } else {
        FIRST.iter().find(|n| installed(n) && set(n)).map(|n| n.to_string()).or_else(|| {
            fonts().faces().filter(|f| f.style == fontdb::Style::Normal && has(f.id)).filter_map(|f| f.families.first()).map(|(n, _)| n.clone()).find(|n| set(n))
        })
    };
    KNOWN.lock().unwrap().insert(key, found.clone());
    found
}

/// `stretch`: extra room after every space of each line, which justified text works out for itself in a first pass.
fn shape_stretched(spans: &[TextSpan], font: &str, size: f64, line_height: f64, align: Align, para: &Para, stretch: Option<&[(f64, f64)]>, draw: bool) -> (Vec<BezPath>, Vec<(f64, usize)>, Vec<PlacedGlyph>) {
    let para = &para.clone().with_steps(spans, size);
    let fits = |align: Align| if align == Align::Justify && (para.frame_width <= 0.0 || para.on_path.is_some()) { Align::Left } else { align };
    let align = fits(align);
    // On a path, centred or right-aligned text is moved along the path by the room left over
    // (measured off the path first: ponytail, shapes twice, fine for path-length text).
    if let Some(f) = para.on_path.as_ref().filter(|_| align != Align::Left) {
        let flat = Para { on_path: None, ..para.clone() };
        let w = shape_spans(spans, font, size, line_height, Align::Left, &flat, false).1.iter().filter(|c| c.1 == 0).map(|c| c.0).fold(0.0, f64::max);
        let len = f.samples().last().map_or(0.0, |s| s.1);
        let spare = len - f.offset - w;
        let offset = f.offset + if align == Align::Center { spare / 2.0 } else { spare };
        let moved = Para { on_path: Some(OnPath { path: f.path.clone(), offset }), ..para.clone() };
        return shape_spans(spans, font, size, line_height, Align::Left, &moved, draw);
    }
    let n_out = spans.len();
    let spans_in = spans;
    let (spans, origin) = with_drop_cap(spans, font, size, line_height, para);
    let spans = &spans[..];
    // Lines beside a drop cap start after it (set once the cap is shaped).
    let mut indent: Option<f64> = None;
    let cap_lines = if origin.len() > n_out { para.drop_cap as usize } else { 0 };
    let lines = 1 + spans.iter().flat_map(|s| s.text.chars()).filter(|c| LINE_ENDS.contains(c)).count();
    let places = para.places(lines, line_height, size);
    let rooms: Vec<Room> = places.iter().map(|&p| para.room_at(p, size).unwrap_or_default()).collect();
    // Where a line starts: past a drop cap beside it, the left indent, and the first-line indent in a new paragraph.
    let bare = by_line(spans, |s| s.no_list);
    let aligns: Vec<Align> = by_line(spans, |s| s.align).into_iter().map(|a| fits(a.unwrap_or(align))).collect();
    let own = by_line(spans, |s| s.apart);
    let line_x = |line: usize, indent: Option<f64>, new_para: bool| {
        rooms[line].0.0 + if line < cap_lines { indent.unwrap_or(0.0) } else { 0.0 } + para.left(own[line], bare[line]) + if new_para { own[line].map_or(para.indent_first, |a| a.indent_first) } else { 0.0 }
    };
    let on_path = para.on_path.as_ref().map(|f| (f.samples(), f.offset));
    let features: Vec<rustybuzz::Feature> = para.features.iter().filter_map(|f| f.parse().ok()).collect();
    let mut carets: Vec<(f64, usize)> = vec![];
    let (mut x, mut line) = (line_x(0, None, !para.continued), 0usize);
    // Glyph runs as (span, line, outline), placed once every line's width is known.
    // The flag: past the object the line jumps over.
    let mut pieces: Vec<(usize, (usize, bool), BezPath)> = vec![];
    // The same glyphs one by one, as (line, glyph), placed with the pieces.
    let mut placed: Vec<((usize, bool), PlacedGlyph)> = vec![];
    let mut widths: Vec<f64> = vec![0.0];
    // Where each line that jumps an object leaves off and goes on.
    let mut jumped: std::collections::HashMap<usize, (f64, f64)> = Default::default();
    // The bullet or number the next letter stands behind, and how many there were.
    let list = para.list.as_ref().filter(|_| on_path.is_none());
    let (mut fresh, mut marked) = (list.is_some() && !para.continued, 0usize);
    let cap_si = if cap_lines > 0 { (0..origin.len() - 1).find(|&i| origin[i] == origin[i + 1]) } else { None };
    for (si, span) in spans.iter().enumerate() {
        let full = span.size.unwrap_or(size);
        let (glyph_size, raise) = match span.script {
            Script::Normal => (full, 0.0),
            Script::Super => (full * SCRIPT_SCALE, full * SUPER_RAISE),
            Script::Sub => (full * SCRIPT_SCALE, -full * SUB_DROP),
        };
        let family = span.font.as_deref().unwrap_or(font);
        let shaped = face(family, span.bold, span.italic).and_then(|(face_id, slant)| {
            let id = face_id;
            with_font(id, |face| {
            let scale = glyph_size / face.units_per_em() as f64;
            // Underline, strikethrough and overline: bars along the run from `start` to `x`.
            let bars = |path: &mut BezPath, start: f64, x: f64, baseline: f64| {
                for (on, y, thick) in [(span.underline, baseline + 0.12 * glyph_size, 0.06), (span.strike, baseline - 0.3 * glyph_size, 0.05), (span.overline, baseline - 0.92 * glyph_size, 0.06)] {
                    if !on || x <= start {
                        continue;
                    }
                    let h = thick * glyph_size;
                    match &on_path {
                        // On a path the bar bends with it: short slices, each placed like a glyph (slightly overlapping).
                        Some((samples, offset)) => {
                            let step = (glyph_size * 0.2).max(0.5);
                            let mut a = start;
                            while a < x {
                                let b = (a + step).min(x);
                                let t = along(samples, *offset, (a + b) / 2.0, (para.path_mirror_h, para.path_mirror_v));
                                path.extend((t * kurbo::Rect::new(a, y - h / 2.0, b + step * 0.1, y + h / 2.0).to_path(0.1)).iter());
                                a = b;
                            }
                        }
                        None => path.extend(kurbo::Rect::new(start, y - h / 2.0, x, y + h / 2.0).path_elements(0.1)),
                    }
                }
            };
            let seps: Vec<char> = span.text.chars().filter(|c| LINE_ENDS.contains(c)).collect();
            for (i, piece) in span.text.split(LINE_ENDS).enumerate() {
                if i > 0 {
                    carets.push((x, line)); // before the line break
                    line += 1;
                    x = line_x(line, indent, seps[i - 1] == '\n');
                    widths.push(0.0);
                    fresh = list.is_some() && (fresh || seps[i - 1] == '\n');
                }
                if let Some(l) = list.filter(|_| fresh && !bare[line] && !piece.is_empty()) {
                    // In the look of the paragraph's first letter, at that size (a drop cap's is not).
                    let size = if Some(si) == cap_si { span_size(&spans[si + 1], size) } else { full };
                    let at = Affine::translate((x - l.indent, line as f64 * line_height));
                    for (path, mut g) in marker_glyphs(&l.marker(marked), if l.font.is_empty() { family } else { &l.font }, span.bold, span.italic, size * l.scale) {
                        g.span = origin[si];
                        g.transform = at * g.transform;
                        pieces.push((si, (line, false), at * path));
                        placed.push(((line, false), g));
                    }
                    (fresh, marked) = (false, marked + 1);
                }
                let start = x;
                let mut glyph_x: Vec<(usize, f64)> = vec![];
                // Where the run's part on this side of any object starts.
                let mut part = start;
                let mut path = BezPath::new();
                let mut buf = rustybuzz::UnicodeBuffer::new();
                piece.char_indices().for_each(|(i, ch)| buf.add(symbol_char(ch, face).0, i as u32));
                let dash = seps.get(i).and_then(|&c| end_dash(c));
                if let Some(c) = dash {
                    buf.add(c, piece.len() as u32);
                }
                let glyphs = rustybuzz::shape(face, &features, buf);
                let baseline = line as f64 * line_height - raise - span.shift;
                // The characters each glyph stands for: its cluster up to the next one.
                let mut clusters: Vec<usize> = glyphs.glyph_infos().iter().map(|g| g.cluster as usize).collect();
                clusters.sort_unstable();
                let mut said: std::collections::HashSet<usize> = Default::default();
                let mut shown = piece.to_string();
                shown.extend(dash);
                for (info, pos) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
                    glyph_x.push((info.cluster as usize, x));
                    // A tab jumps to the next tab stop.
                    if piece.get(info.cluster as usize..).is_some_and(|r| r.starts_with('\t')) {
                        x = para.next_tab(x);
                        continue;
                    }
                    // A jump over an object in the middle: on past it (or a space's width if there is none).
                    if piece.get(info.cluster as usize..).is_some_and(|r| r.starts_with(GAP_JUMP)) {
                        let Some((_, to)) = rooms[line].1 else {
                            x += 0.25 * glyph_size;
                            continue;
                        };
                        bars(&mut path, part, x, baseline);
                        pieces.push((si, (line, false), std::mem::take(&mut path)));
                        jumped.insert(line, (x, to));
                        (x, part) = (to, to);
                        continue;
                    }
                    let gx = x + pos.x_offset as f64 * scale;
                    let gy = baseline - pos.y_offset as f64 * scale;
                    // Font units are Y up; flip to Y down, slanting first if italic is synthetic.
                    let skew = Affine::new([1.0, 0.0, if slant { SYNTHETIC_SLANT } else { 0.0 }, 1.0, 0.0, 0.0]);
                    let wide = 1.0 + span.hscale;
                    let t = Affine::translate((gx + span.offset_x * glyph_size, gy))
                        * Affine::rotate(-span.angle.to_radians())
                        * Affine::scale_non_uniform(scale * wide, -scale)
                        * skew;
                    let t = match &on_path {
                        Some((samples, offset)) => along(samples, *offset, gx + pos.x_advance as f64 * scale * wide / 2.0, (para.path_mirror_h, para.path_mirror_v)) * t,
                        None => t,
                    };
                    let mut b = Builder(BezPath::new());
                    if draw && face.outline_glyph(rustybuzz::ttf_parser::GlyphId(info.glyph_id as u16), &mut b).is_some() {
                        path.extend((t * b.0).iter());
                    }
                    let c = info.cluster as usize;
                    let text = if said.insert(c) {
                        let end = clusters.get(clusters.partition_point(|&k| k <= c)).copied().unwrap_or(shown.len());
                        shown.get(c..end).unwrap_or("").to_string()
                    } else {
                        String::new()
                    };
                    placed.push(((line, jumped.contains_key(&line)), PlacedGlyph { span: origin[si], face: face_id, glyph: info.glyph_id as u16, transform: t, text, units_per_em: face.units_per_em() as u16 }));
                    x += pos.x_advance as f64 * scale * (1.0 + span.hscale) + span.tracking * glyph_size + para.char_spacing;
                    if piece.get(info.cluster as usize..).is_some_and(|r| r.starts_with(' ')) {
                        x += para.word_spacing + stretch.map_or(0.0, |s| s[line].0);
                    } else if piece.get(info.cluster as usize..).and_then(|r| r.chars().nth(1)).is_some_and(|c| !c.is_whitespace() && !LINE_ENDS.contains(&c)) {
                        // Between the letters inside a word.
                        x += stretch.map_or(0.0, |s| s[line].1);
                    }
                }
                bars(&mut path, part, x, baseline);
                // For each glyph, by character: the leftmost of it and those after.
                glyph_x.sort_by_key(|g| g.0);
                for i in (1..glyph_x.len()).rev() {
                    glyph_x[i - 1].1 = glyph_x[i - 1].1.min(glyph_x[i].1);
                }
                for (b, _) in piece.char_indices() {
                    let cx = glyph_x.get(glyph_x.partition_point(|g| g.0 < b)).map_or(f64::INFINITY, |g| g.1);
                    carets.push((if cx.is_finite() { cx.max(start) } else { x }, line));
                }
                widths[line] = x;
                pieces.push((si, (line, jumped.contains_key(&line)), path));
            }
            true
            })
        });
        if shaped != Some(true) {
            // No usable font: the characters take no room but still get carets.
            for ch in span.text.chars() {
                carets.push((x, line));
                if LINE_ENDS.contains(&ch) {
                    line += 1;
                    x = line_x(line, indent, ch == '\n');
                    widths.push(0.0);
                }
            }
        }
        if Some(si) == cap_si {
            indent = Some(x + para.cap_gap.unwrap_or(0.1 * size));
            x = indent.unwrap();
        }
    }
    carets.push((x, line));
    if aligns.contains(&Align::Justify) && stretch.is_none() {
        let text = plain(spans);
        // Per line: extra room at each space, and between letters.
        let mut extra: Vec<(f64, f64)> = vec![];
        // Room left once the spaces are as wide as they get.
        let mut left = vec![0.0; lines];
        let mut at = 0;
        for (l, words) in text.split_inclusive(LINE_ENDS).enumerate() {
            let gaps = words.chars().filter(|&c| c == ' ').count();
            let room = rooms[l].0.1 - own[l].map_or(para.indent_right, |a| a.indent_right) - widths[l];
            // Not a paragraph's last line, nor one that jumps an object.
            let full = aligns[l] == Align::Justify && !words.ends_with('\n') && words.ends_with(LINE_ENDS) && gaps > 0 && !jumped.contains_key(&l);
            // Squeezed as far as it goes: filled lines hold no more than fits, last ones stay so.
            // Measured in CorelDRAW 2018, whose widest space is 300 %: they stretch to 150 % past the narrowest.
            let spaces = words.chars().enumerate().filter(|c| c.1 == ' ').map(|(i, _)| carets[at + i + 1].0 - carets[at + i].0).sum::<f64>();
            let tight = (para.min_space - 1.0) * spaces;
            let wide = if para.squeeze_as_needed { f64::INFINITY } else { (para.min_space + 0.5) * spaces };
            at += words.chars().count();
            let squeezed = para.squeezes() && aligns[l] == Align::Justify && gaps > 0;
            if full && squeezed {
                left[l] = (room - wide).max(0.0);
            }
            let space = match (full, squeezed) {
                (true, true) => room.clamp(tight, wide) / gaps as f64,
                (true, false) => room.max(0.0) / gaps as f64,
                (false, true) if para.squeeze_as_needed => room.clamp(tight, 0.0) / gaps as f64,
                (false, true) => tight / gaps as f64,
                (false, false) => 0.0,
            };
            extra.push((space, 0.0));
        }
        extra.resize(lines, (0.0, 0.0));
        if left.iter().any(|r| *r > 0.0) {
            // How much a line grows for each point between its letters.
            let ends = |extra: &[(f64, f64)]| {
                let mut out = vec![0.0f64; lines];
                for (x, l) in shape_stretched(spans_in, font, size, line_height, Align::Left, &Para { min_space: 0.0, ..para.clone() }, Some(extra), false).1 {
                    out[l] = out[l].max(x);
                }
                out
            };
            let (plain, spread) = (ends(&vec![(0.0, 0.0); lines]), ends(&vec![(0.0, 1.0); lines]));
            for (l, e) in extra.iter_mut().enumerate().filter(|(l, _)| left[*l] > 0.0) {
                let letters = spread[l] - plain[l];
                if letters > 0.5 {
                    e.1 = left[l] / letters;
                } else {
                    e.0 += left[l] / text.split(LINE_ENDS).nth(l).map_or(1, |w| w.matches(' ').count().max(1)) as f64;
                }
            }
        }
        // The spans went in with any drop cap split off already; start again from the ones given.
        return shape_stretched(spans_in, font, size, line_height, align, para, Some(&extra), draw);
    }
    let dx = |(line, past): (usize, bool)| {
        let (text, align) = if on_path.is_some() { (Align::Left, Align::Left) } else { (align, aligns[line]) };
        // The room the text is aligned in, from the column's left edge, and where the text ends.
        let (w, (mut room, gap), mut end) = (para.frame_width, rooms[line], widths[line]);
        if w > 0.0 {
            room.1 -= own[line].map_or(para.indent_right, |a| a.indent_right);
        }
        if let Some(g) = gap {
            if past {
                room.0 = g.1;
            } else {
                end = jumped.get(&line).map_or(end, |j| j.0);
                // A short last line stays on its side of the object.
                if end <= g.0 {
                    room.1 = g.0;
                }
            }
        }
        // The text's own origin counts, wherever this line's alignment would have it.
        align.origin(w) - text.origin(w) + match align {
            Align::Left | Align::Justify => 0.0,
            Align::Center => (room.1 - end - w) / 2.0,
            Align::Right => room.1 - end - w,
        }
    };
    // Columns: each line moved into its column (lines were laid out one under the other).
    let shift = |l: usize| (para.column_x(places[l].0), places[l].1 - l as f64 * line_height);
    let mut out = vec![BezPath::new(); n_out];
    for (si, at, path) in pieces {
        let line = at.0;
        if para.max_lines > 0 && line >= para.max_lines {
            continue;
        }
        let (cx, cy) = shift(line);
        out[origin[si]].extend((Affine::translate((dx(at) + cx, cy)) * path).iter());
    }
    for c in &mut carets {
        let past = jumped.get(&c.1).is_some_and(|j| c.0 >= j.1);
        c.0 += dx((c.1, past)) + shift(c.1).0;
    }
    let glyphs = placed
        .into_iter()
        .filter(|(at, _)| para.max_lines == 0 || at.0 < para.max_lines)
        .map(|(at, mut g)| {
            let (cx, cy) = shift(at.0);
            g.transform = Affine::translate((dx(at) + cx, cy)) * g.transform;
            g
        })
        .collect();
    (out, carets, glyphs)
}

// ---- Editing styled text by character index ----

/// The runs of a text object: its spans, or one plain run holding `text`.
pub fn runs(text: &str, spans: &[TextSpan]) -> Vec<TextSpan> {
    if spans.is_empty() { vec![TextSpan { text: text.into(), ..Default::default() }] } else { spans.to_vec() }
}

pub fn plain(spans: &[TextSpan]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

pub fn char_count(spans: &[TextSpan]) -> usize {
    spans.iter().map(|s| s.text.chars().count()).sum()
}

/// True when the run has no styling of its own.
pub fn is_unstyled(s: &TextSpan) -> bool {
    *s == TextSpan { text: s.text.clone(), ..Default::default() }
}

fn same_style(a: &TextSpan, b: &TextSpan) -> bool {
    TextSpan { text: String::new(), ..a.clone() } == TextSpan { text: String::new(), ..b.clone() }
}

/// Makes a run boundary at character `at`; returns the index of the run starting there.
fn split_at(spans: &mut Vec<TextSpan>, at: usize) -> usize {
    let mut pos = 0;
    for i in 0..spans.len() {
        let n = spans[i].text.chars().count();
        if at == pos {
            return i;
        }
        if at < pos + n {
            let b = spans[i].text.char_indices().nth(at - pos).map_or(spans[i].text.len(), |(b, _)| b);
            let text = spans[i].text.split_off(b);
            let tail = TextSpan { text, ..spans[i].clone() };
            spans.insert(i + 1, tail);
            return i + 1;
        }
        pos += n;
    }
    spans.len()
}

/// Joins neighbouring runs that look the same and drops empty ones, keeping
/// one (empty) run so the style survives deleting everything.
fn merge(spans: Vec<TextSpan>) -> Vec<TextSpan> {
    let first = spans.first().cloned().unwrap_or_default();
    let mut out: Vec<TextSpan> = vec![];
    for s in spans.into_iter().filter(|s| !s.text.is_empty()) {
        match out.last_mut() {
            Some(last) if same_style(last, &s) => last.text.push_str(&s.text),
            _ => out.push(s),
        }
    }
    if out.is_empty() {
        out.push(TextSpan { text: String::new(), ..first });
    }
    out
}

/// The style typing at `at` gets: that of the character before it (or the first).
pub fn style_at(spans: &[TextSpan], at: usize) -> TextSpan {
    let mut pos = 0;
    for s in spans {
        let n = s.text.chars().count();
        if at > pos && at <= pos + n {
            return TextSpan { text: String::new(), ..s.clone() };
        }
        pos += n;
    }
    spans.first().map(|s| TextSpan { text: String::new(), ..s.clone() }).unwrap_or_default()
}

/// Replaces characters `range` with `s`, which takes the style at the range start.
pub fn replace(spans: &[TextSpan], range: std::ops::Range<usize>, s: &str) -> Vec<TextSpan> {
    let style = style_at(spans, range.start);
    replace_runs(spans, range, &[TextSpan { text: s.into(), ..style }])
}

/// Replaces characters `range` with styled runs. A font, size or colour they leave open is that
/// of the text there.
pub fn replace_runs(spans: &[TextSpan], range: std::ops::Range<usize>, new: &[TextSpan]) -> Vec<TextSpan> {
    let here = style_at(spans, range.start);
    let mut v = spans.to_vec();
    let a = split_at(&mut v, range.start);
    let b = split_at(&mut v, range.end.max(range.start));
    v.splice(a..b, new.iter().map(|s| TextSpan { font: s.font.clone().or(here.font.clone()), size: s.size.or(here.size), color: s.color.or(here.color), ..s.clone() }));
    merge(v)
}

/// Applies `f` to the style of characters `range`.
pub fn restyle(spans: &[TextSpan], range: std::ops::Range<usize>, f: impl Fn(&mut TextSpan)) -> Vec<TextSpan> {
    let mut v = spans.to_vec();
    let a = split_at(&mut v, range.start);
    let b = split_at(&mut v, range.end);
    v[a..b].iter_mut().for_each(f);
    merge(v)
}

/// The runs covering characters `range` (pieces cut to fit).
pub fn slice(spans: &[TextSpan], range: std::ops::Range<usize>) -> Vec<TextSpan> {
    let mut v = spans.to_vec();
    let a = split_at(&mut v, range.start);
    let b = split_at(&mut v, range.end);
    v[a..b].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str) -> TextSpan {
        TextSpan { text: t.into(), ..Default::default() }
    }

    /// Taken apart, every piece of the text is drawn where the whole drew it.
    #[test]
    fn text_taken_apart_stays_where_it_was() {
        let make = |text: &str, wrap: Option<f64>, align: Align, para: Para| {
            let mut s = crate::Shape::new(crate::Geometry::Text { text: text.into(), font: "Arial".into(), size: 12.0, spans: vec![], align, wrap, para }, Affine::translate((40.0, 60.0)) * Affine::rotate(0.3));
            s.id = 7;
            s
        };
        let words = |v: &[crate::Shape]| v.iter().map(|s| match &s.geometry { crate::Geometry::Text { text, .. } => text.trim().to_string(), _ => "?".into() }).collect::<Vec<_>>();
        // The corners of every outline, sorted: the same ink wherever it is kept.
        let ink = |v: &[crate::Shape]| {
            let mut b: Vec<[i64; 4]> = v.iter().flat_map(|s| crate::edit::subpaths(&s.to_path())).map(|p| p.bounding_box()).map(|b| [b.x0, b.y0, b.x1, b.y1].map(|c| (c * 20.0).round() as i64)).collect();
            b.sort();
            b
        };
        let same = |a: &crate::Shape, parts: &[crate::Shape]| {
            let (a, b) = (ink(std::slice::from_ref(a)), ink(parts));
            assert_eq!(a.len(), b.len());
            for p in &a {
                assert!(b.iter().any(|q| p.iter().zip(q).all(|(x, y)| (x - y).abs() <= 2)), "{p:?} is not in {b:?}");
            }
        };
        let two = make("Some words\nof two lines", None, Align::Center, Para::default());
        let lines = taken_apart(&two);
        assert_eq!(words(&lines), ["Some words", "of two lines"]);
        same(&two, &lines);
        let w = taken_apart(&lines[1]);
        assert_eq!(words(&w), ["of", "two", "lines"]);
        same(&lines[1], &w);
        let l = taken_apart(&w[1]);
        assert_eq!(words(&l), ["t", "w", "o"]);
        same(&w[1], &l);
        assert!(taken_apart(&l[0]).is_empty(), "one letter is as far as it goes");
        // Justified, with bullets, with a drop cap, in columns, with tabs, on a path.
        let long = "Chondrules are round grains found in most stony meteorites\nand they formed early";
        let just = make(long, Some(90.0), Align::Justify, Para::default());
        same(&just, &taken_apart(&just));
        let list = make(long, Some(120.0), Align::Left, Para { list: Some(List { numbers: 1, ..Default::default() }), ..Default::default() });
        let parts = taken_apart(&list);
        assert_eq!(words(&parts)[..2], ["1.", "2."]);
        same(&list, &parts);
        let cap = make(long, Some(120.0), Align::Left, Para { drop_cap: 3, cap_gap: Some(3.0), ..Default::default() });
        let parts = taken_apart(&cap);
        assert_eq!(words(&parts)[0], "C");
        same(&cap, &parts);
        let cols = make(long, Some(150.0), Align::Right, Para { columns: 2, gutter: 10.0, ..Default::default() });
        same(&cols, &taken_apart(&cols));
        let tab = make("a\tb\nc\td", None, Align::Left, Para::default());
        assert_eq!(words(&taken_apart(&tab)), ["a", "b", "c", "d"]);
        same(&tab, &taken_apart(&tab));
        let round = BezPath::from_svg("M0 0 C40 -60 80 -60 120 0").unwrap();
        let bent = make("round it", None, Align::Left, Para { on_path: Some(OnPath { path: round, offset: 5.0 }), ..Default::default() });
        let parts = taken_apart(&bent);
        assert_eq!(words(&parts).concat(), "roundit");
        same(&bent, &parts);
    }

    #[test]
    fn editing_runs_by_character() {
        let v = vec![run("héllo")];
        let v = replace(&v, 1..1, "X");
        assert_eq!(plain(&v), "hXéllo");
        let bold = restyle(&v, 2..4, |s| s.bold = true);
        assert_eq!(bold.len(), 3);
        assert_eq!((bold[1].text.as_str(), bold[1].bold), ("él", true));
        // Typing after a bold character continues bold, and like runs join up.
        let more = replace(&bold, 4..4, "!");
        assert_eq!(more[1].text, "él!");
        assert_eq!(plain(&slice(&more, 3..5)), "l!");
        // Unbolding brings back one run; deleting all keeps the style.
        assert_eq!(restyle(&more, 2..5, |s| s.bold = false).len(), 1);
        let gone = replace(&more, 0..char_count(&more), "");
        assert_eq!((gone.len(), gone[0].text.as_str()), (1, ""));
        assert!(is_unstyled(&gone[0]) && !is_unstyled(&more[1]));
    }

    #[test]
    fn character_angle_width_and_lines() {
        let plain = layout(&[run("HH")], "Arial", 100.0, 120.0, Align::Left)[0].bounding_box();
        let wide = TextSpan { hscale: 0.5, ..run("HH") };
        let w = layout(&[wide], "Arial", 100.0, 120.0, Align::Left)[0].bounding_box();
        assert!((w.width() / plain.width() - 1.5).abs() < 0.05, "{} {}", w.width(), plain.width());
        let turned = TextSpan { angle: 90.0, ..run("H") };
        let t = layout(&[turned], "Arial", 100.0, 120.0, Align::Left)[0].bounding_box();
        assert!(t.x1 < 1e-6 && t.x0 < -40.0, "turned anticlockwise, the H's top points left: {t:?}");
        let under = TextSpan { underline: true, ..run("HH") };
        let u = layout(&[under], "Arial", 100.0, 120.0, Align::Left)[0].bounding_box();
        assert!(u.y1 > 10.0 && plain.y1 < 1.0, "the bar hangs below the baseline");
        // On a path running straight down, the underline runs down with the text.
        let mut down = BezPath::new();
        down.move_to((0.0, 0.0));
        down.line_to((0.0, 1000.0));
        let para = Para { on_path: Some(OnPath { path: down, offset: 0.0 }), ..Default::default() };
        let under = TextSpan { underline: true, ..run("HHHH") };
        let p = layout_para(&[under], "Arial", 100.0, 120.0, Align::Left, &para)[0].bounding_box();
        assert!(p.height() > 200.0 && p.width() < 120.0, "{p:?}");
        // Centred on that 1000 pt path, the text sits round its middle; right-aligned, at its end.
        let mid = layout_para(&[run("HH")], "Arial", 100.0, 120.0, Align::Center, &para)[0].bounding_box();
        assert!(((mid.y0 + mid.y1) / 2.0 - 500.0).abs() < 5.0, "{mid:?}");
        let end = layout_para(&[run("HH")], "Arial", 100.0, 120.0, Align::Right, &para)[0].bounding_box();
        assert!((end.y1 - 1000.0).abs() < 15.0, "{end:?}");
    }

    #[test]
    fn paragraphs_wrap_at_spaces() {
        let spans = vec![run("iron nickel troilite schreibersite")];
        let one = carets(&spans, "Arial", 10.0, 12.0, Align::Left);
        let wrapped = wrap(&spans, "Arial", 10.0, one[12].0);
        assert_eq!(plain(&wrapped), "iron nickel\u{85}troilite\u{85}schreibersite");
        assert_eq!(char_count(&wrapped), char_count(&spans));
        assert_eq!(plain(&wrap(&spans, "Arial", 10.0, 1e6)), plain(&spans), "wide enough: unchanged");
    }

    #[test]
    fn tabs_jump_to_stops() {
        let c = carets(&[run("a\tb\tc")], "Arial", 10.0, 12.0, Align::Left);
        assert!((c[2].0 - TAB_STOP).abs() < 1e-6 && (c[4].0 - 2.0 * TAB_STOP).abs() < 1e-6, "{c:?}");
    }

    #[test]
    fn set_tab_stops() {
        let para = Para { tabs: vec![50.0, 100.0], ..Default::default() };
        let c = carets_para(&[run("a\tb\tc\td")], "Arial", 10.0, 12.0, Align::Left, &para);
        assert!((c[2].0 - 50.0).abs() < 1e-6 && (c[4].0 - 100.0).abs() < 1e-6 && (c[6].0 - 136.0).abs() < 1e-6, "{c:?}");
    }

    #[test]
    fn a_paragraph_below_a_drop_cap_has_the_whole_width() {
        let para = Para { drop_cap: 2, cap_gap: Some(3.0), ..Default::default() };
        let spans = [run("one two three four five six seven eight nine ten eleven twelve\nsecond paragraph with some more words in it")];
        let wrapped = plain(&wrap_para(&spans, "Arial", 11.0, 110.0, &para));
        assert!(wrapped.contains("\nsecond paragraph"), "{wrapped:?}");
    }

    #[test]
    fn drop_cap_spans_lines_and_indents_them() {
        let para = Para { drop_cap: 3, ..Default::default() };
        let spans = vec![run("Meteorites fall to earth every single day of the year, most of them into the sea or onto ice")];
        let wrapped = wrap_para(&spans, "Arial", 10.0, 120.0, &para);
        assert_eq!(char_count(&wrapped), char_count(&spans));
        let c = carets_para(&wrapped, "Arial", 10.0, 12.0, Align::Left, &para);
        let first_x = |line: usize| c.iter().find(|q| q.1 == line).map(|q| q.0).unwrap();
        let indent = c[1].0;
        assert!(indent > 20.0, "the big M pushes the first line's text along: {indent}");
        assert!((first_x(1) - indent).abs() < 1e-6 && (first_x(2) - indent).abs() < 1e-6, "lines 2 and 3 sit beside the cap");
        assert!(c.iter().any(|q| q.1 >= 3), "{wrapped:?}");
        assert_eq!(first_x(3), 0.0, "line 4 is back at the margin");
        // The cap reaches down to the third line's baseline.
        let paths = layout_para(&wrapped, "Arial", 10.0, 12.0, Align::Left, &para);
        let cap_bottom = paths[0].bounding_box().y1;
        assert!(cap_bottom > 23.0, "{cap_bottom}");
    }

    #[test]
    fn text_straddles_an_object_in_the_middle() {
        let para = Para { frame_width: 300.0, wrap_around: vec![[120.0, -20.0, 180.0, 40.0]], ..Default::default() };
        let words = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor ".repeat(4);
        let spans = wrap_para(&[run(&words)], "Arial", 10.0, 300.0, &para);
        assert!(plain(&spans).contains(GAP_JUMP), "{:?}", plain(&spans));
        let carets = carets_para(&spans, "Arial", 10.0, 12.0, Align::Left, &para);
        // Lines beside the object have text after it, and nothing inside it.
        assert!(carets.iter().any(|c| c.1 == 0 && c.0 > 180.0));
        let chars: Vec<char> = plain(&spans).chars().collect();
        for (i, c) in carets.iter().enumerate().take(chars.len()) {
            if c.1 <= 2 && chars[i] != GAP_JUMP {
                assert!(c.0 <= 121.0 || c.0 >= 179.0, "char {i} {:?} at {c:?}", chars[i]);
            }
        }
        // An underline stops at the object and picks up after it.
        let under: Vec<TextSpan> = spans.iter().map(|s| TextSpan { underline: true, ..s.clone() }).collect();
        let out = layout_para(&under, "Arial", 10.0, 12.0, Align::Left, &para);
        let inside = out.iter().flat_map(|p| p.segments()).any(|s| {
            let b = s.bounding_box();
            b.x0 < 170.0 && b.x1 > 130.0 && b.y1 < 30.0
        });
        assert!(!inside, "nothing drawn over the object");
        // Centred and right-aligned text keeps clear of it too, each part in its own side.
        for (align, origin) in [(Align::Center, 150.0), (Align::Right, 300.0)] {
            let out = layout_para(&under, "Arial", 10.0, 12.0, align, &para);
            for b in out.iter().flat_map(|p| p.segments()).map(|s| s.bounding_box()) {
                let (x0, x1) = (b.x0 + origin, b.x1 + origin);
                assert!(x0 >= -1.0 && x1 <= 301.0, "{align:?} {b:?}");
                assert!(b.y1 >= 30.0 || x1 <= 121.0 || x0 >= 179.0, "{align:?} {b:?}");
            }
        }
        // Below the object, lines are whole again.
        assert!(!plain(&spans).split(['\u{0085}', '\n']).nth(5).unwrap().contains(GAP_JUMP));
    }

    #[test]
    fn optional_hyphens_break_with_a_hyphen() {
        let w = |s: &str| layout(&[run(s)], "Arial", 10.0, 12.0, Align::Left)[0].bounding_box().width();
        assert!((w("abcd") - w("ab\u{AD}cd")).abs() < 0.01, "invisible inside a line");
        let spans = vec![run("aaaa extra\u{AD}ordinary")];
        let wrapped = wrap_para(&spans, "Arial", 10.0, super::width("aaaa extra-", "Arial", 10.0), &Para::default());
        assert_eq!(plain(&wrapped), "aaaa extra\u{2028}ordinary");
        // A hard hyphen inside a word breaks the same way; a leading one ("-5") does not.
        let hard = wrap_para(&[run("aaaa extra-ordinary")], "Arial", 10.0, super::width("aaaa extra-", "Arial", 10.0), &Para::default());
        assert_eq!(plain(&hard), "aaaa extra\u{2028}ordinary");
        assert_eq!(plain(&wrap_para(&[run("aaaa -ordinary")], "Arial", 10.0, w("aaaa -"), &Para::default())), "aaaa\u{0085}-ordinary");
        let c = carets(&wrapped, "Arial", 10.0, 12.0, Align::Left);
        assert_eq!(c.last().unwrap().1, 1, "two lines");
        let two = layout(&wrapped, "Arial", 10.0, 12.0, Align::Left)[0].bounding_box();
        assert!(two.width() > w("aaaa extra") + 1.0, "the first line ends in a hyphen");
    }

    #[test]
    fn lines_end_after_dashes() {
        let w = |t: &str| super::width(t, "Arial", 10.0);
        if w("a") == 0.0 {
            return; // no such font here
        }
        let set = |t: &str, width: f64| plain(&wrap(&[run(t)], "Arial", 10.0, width));
        assert_eq!(set("minerals\u{2014}Kretz used", w("minerals\u{2014}Kr")), "minerals\u{FDD1}Kretz used");
        assert_eq!(set("the years 1990\u{2013}2000", w("the years 1990\u{2013}20")), "the years 1990\u{FDD2}2000");
        // Not where the dash itself, or an optional hyphen, would stick out.
        assert_eq!(set("the minerals\u{2014}Kretz", w("the minerals") + 1.0), "the\u{0085}minerals\u{FDD1}Kretz");
        assert_eq!(set("the min\u{AD}erals", w("the min") + 1.0), "the\u{0085}min\u{2028}erals");
        // The dash is still there, and as wide.
        let whole = |t: &str| glyphs_para(&[run(t)], "Arial", 10.0, 12.0, Align::Left, &Para::default()).iter().map(|g| g.text.clone()).collect::<String>();
        assert_eq!(whole("minerals\u{FDD1}Kretz"), "minerals\u{2014}Kretz");
    }

    #[test]
    fn spacing_indents_and_features() {
        let spans = [run("ab cd\nef")];
        let plain = carets(&spans, "Arial", 10.0, 12.0, Align::Left);
        let spaced = carets_para(&spans, "Arial", 10.0, 12.0, Align::Left, &Para { char_spacing: 2.0, word_spacing: 5.0, ..Default::default() });
        // Five characters before "d": 5 × 2 pt more, plus 5 pt for the space.
        assert!((spaced[4].0 - plain[4].0 - 13.0).abs() < 1e-6, "{} {}", spaced[4].0, plain[4].0);
        let ind = Para { indent_left: 10.0, indent_first: 20.0, ..Default::default() };
        let c = carets_para(&spans, "Arial", 10.0, 12.0, Align::Left, &ind);
        assert_eq!((c[0].0, c[6].0), (30.0, 30.0), "each paragraph's first line: left + first-line indent");
        // A wrapped line in the same paragraph starts at the left indent only.
        let long = [run("aaaa bbbb cccc dddd")];
        let w = wrap_para(&long, "Arial", 10.0, 60.0, &ind);
        let cw = carets_para(&w, "Arial", 10.0, 12.0, Align::Left, &ind);
        let second = cw.iter().find(|q| q.1 == 1).unwrap();
        assert_eq!(second.0, 10.0, "{w:?}");
        assert!(plain_text_has_soft_breaks(&w));
        // Line spacing.
        assert_eq!(Para { line_spacing: 2.0, ..Default::default() }.line_height(10.0), 20.0);
        assert_eq!(Para::default().line_height(10.0), 12.0);
        // Turning ligatures off changes how "fi" is set in fonts that have the ligature.
        let fi = [run("fi")];
        let on = layout(&fi, "Calibri", 40.0, 48.0, Align::Left)[0].bounding_box();
        let off = layout_para(&fi, "Calibri", 40.0, 48.0, Align::Left, &Para { features: vec!["-liga".into()], ..Default::default() })[0].bounding_box();
        assert!(on.width() > 0.0 && off.width() > 0.0);
    }

    fn plain_text_has_soft_breaks(s: &[TextSpan]) -> bool {
        plain(s).contains(SOFT_BREAK) && !plain(s).contains('\n')
    }

    #[test]
    fn font_character_sets() {
        let c = chars_in("Arial");
        assert!(c.contains(&'A') && c.contains(&'é') && c.len() > 200, "{}", c.len());
        assert!(chars_in("No Such Font At All").is_empty() || chars_in("No Such Font At All").contains(&'A'), "a missing font falls back");
    }

    #[test]
    fn text_in_columns() {
        let para = Para { columns: 2, gutter: 20.0, frame_width: 200.0, ..Default::default() };
        let spans = [run("one two three four five six seven eight nine ten eleven twelve")];
        let w = wrap_para(&spans, "Arial", 10.0, 200.0, &para);
        let c = carets_para(&w, "Arial", 10.0, 12.0, Align::Left, &para);
        let lines = c.last().unwrap().1 + 1;
        assert!(lines >= 2, "{w:?}");
        // Lines past the first column's share start at the second column (90 pt + 20 pt gutter in).
        let per = (para.column_height(lines, 12.0, 10.0) / 12.0) as usize;
        let second = c.iter().find(|q| q.1 == per).unwrap();
        assert!((second.0 - 110.0).abs() < 1e-6, "{second:?}");
        // The second column's first line sits at the top again.
        assert_eq!(para.baselines(lines, 12.0, 10.0)[per], 0.0);
        assert_eq!(para.line_at(115.0, 1.0, lines, 12.0, 10.0), per);
        // A frame height sets how many lines a column holds.
        let tall = Para { frame_height: 24.0, ..para.clone() };
        assert_eq!((tall.lines_that_fit(10, 12.0, 10.0), tall.baselines(3, 12.0, 10.0)), (4, vec![0.0, 12.0, 0.0]));
        // Centred and right-aligned lines stay in their own column.
        for (align, origin) in [(Align::Center, 100.0), (Align::Right, 200.0)] {
            for c in carets_para(&w, "Arial", 10.0, 12.0, align, &para) {
                let x = c.0 + origin - if c.1 < per { 0.0 } else { 110.0 };
                assert!((-0.01..=90.01).contains(&x), "{align:?} {c:?}");
            }
        }
    }

    #[test]
    fn paragraphs_align_on_their_own() {
        let words = "Head\none two three four five six seven eight nine ten";
        let para = Para { frame_width: 120.0, ..Default::default() };
        // The same look whichever alignment is the text's.
        for text in [Align::Left, Align::Center, Align::Right, Align::Justify] {
            let runs = align_paragraphs(&align_paragraphs(&[run(words)], 2..2, Align::Center, text), 5..words.len(), Align::Justify, text);
            assert_eq!((align_at(&runs, 0).unwrap_or(text), align_at(&runs, 20).unwrap_or(text)), (Align::Center, Align::Justify));
            let c = carets_para(&wrap_para(&runs, "Arial", 10.0, 120.0, &para), "Arial", 10.0, 12.0, text, &para);
            let ends = |l: usize| c.iter().filter(|q| q.1 == l).map(|q| q.0 + text.origin(120.0)).fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
            let ((a, b), (c, d)) = (ends(0), ends(1));
            assert!(a > 10.0 && (a + b - 120.0).abs() < 1e-6, "centred: {a} {b}");
            assert!(c.abs() < 1e-6 && (d - 120.0).abs() < 1e-6, "full: {c} {d}");
        }
        // An alignment of its own breaks the lines where the text's would.
        let own = align_paragraphs(&[run(words)], 5..words.len(), Align::Right, Align::Left);
        assert_eq!(plain(&wrap_para(&own, "Arial", 10.0, 120.0, &para)), plain(&wrap_para(&[run(words)], "Arial", 10.0, 120.0, &para)));
        assert_eq!(paragraphs(&[run("ab\ncd\nef")], 3..6), 3..6);
        assert_eq!(paragraphs(&[run("ab\ncd\nef")], 7..7), 6..8);
    }

    #[test]
    fn paragraphs_set_apart_on_their_own() {
        let words = "first paragraph here\nsecond one goes over some lines of the frame\nthird";
        let own = Apart { line_spacing: 2.0, space: 5.0, indent_left: 20.0, indent_first: 10.0, indent_right: 30.0 };
        let runs = restyle(&[run(words)], paragraphs(&[run(words)], 25..25), |s| s.apart = Some(own));
        let para = Para { frame_width: 130.0, space_after: 3.0, ..Default::default() };
        let w = wrap_para(&runs, "Arial", 10.0, 130.0, &para);
        let para = para.with_steps(&w, 10.0);
        let c = carets_para(&w, "Arial", 10.0, 12.0, Align::Left, &para);
        let lines = c.last().unwrap().1 + 1;
        let starts: Vec<f64> = (0..lines).map(|l| c.iter().find(|q| q.1 == l).unwrap().0).collect();
        assert!(lines >= 4 && starts[0] == 0.0 && starts[1] == 30.0 && starts[2..lines - 1].iter().all(|x| *x == 20.0) && starts[lines - 1] == 0.0, "{starts:?}");
        // A space at a line's end may stand out by its own width.
        assert!(c.iter().filter(|q| q.1 > 0 && q.1 < lines - 1).all(|q| q.0 <= 103.0), "{c:?}");
        let y = para.baselines(lines, 12.0, 10.0);
        assert_eq!((y[1], y[2] - y[1], y[lines - 1] - y[lines - 2]), (25.0, 20.0, 15.0));
    }

    /// Spaces squeezed to 60 %: one more word on the line, which still ends at the frame's edge.
    #[test]
    fn justified_lines_squeeze() {
        let words = [run("one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty and then the end")];
        let first = |min_space: f64, width: f64| {
            let para = Para { frame_width: width, min_space, ..Default::default() };
            let w = wrap_aligned(&words, "Arial", 12.0, width, &para, Align::Justify);
            let c = carets_para(&w, "Arial", 12.0, 14.4, Align::Justify, &para);
            let last = c.last().unwrap().1;
            assert!((0..last).all(|l| (c.iter().filter(|q| q.1 == l).map(|q| q.0).fold(0.0, f64::max) - width).abs() < 1e-6), "{c:?}");
            plain(&w).split([SOFT_BREAK]).next().unwrap().to_string()
        };
        // Measured: 68 mm holds "eight" with spaces at 63 %; 64 mm does not.
        let mm = 72.0 / 25.4;
        assert_eq!(first(0.6, 68.0 * mm), "one two three four five six seven eight");
        assert_eq!(first(0.6, 64.0 * mm), "one two three four five six seven");
        assert_eq!(first(0.0, 68.0 * mm), "one two three four five six seven");
        // A loose line: spaces of 7 points (measured), the rest between the letters.
        let para = Para { frame_width: 60.0 * mm, min_space: 0.6, ..Default::default() };
        let w = wrap_aligned(&words, "Arial", 12.0, 60.0 * mm, &para, Align::Justify);
        let (c, t) = (carets_para(&w, "Arial", 12.0, 14.4, Align::Justify, &para), plain(&w));
        let at = t.find("nine ten").unwrap() + 4;
        let at = t[..at].chars().count();
        assert!((c[at + 1].0 - c[at].0 - 7.0).abs() < 0.02, "{}", c[at + 1].0 - c[at].0);
        // Squeezed only as needed: the same lines, but the last keeps its spaces and loose ones have all the room in them.
        let para = Para { squeeze_as_needed: true, ..para };
        let as_needed = wrap_aligned(&words, "Arial", 12.0, 60.0 * mm, &para, Align::Justify);
        assert_eq!(plain(&as_needed), t);
        let d = carets_para(&as_needed, "Arial", 12.0, 14.4, Align::Justify, &para);
        let last = t.split(SOFT_BREAK).last().unwrap();
        assert!((d.last().unwrap().0 - width(last, "Arial", 12.0)).abs() < 0.01 && c.last().unwrap().0 < d.last().unwrap().0 - 1.0);
        assert!(d[at + 1].0 - d[at].0 > 7.1);
    }

    #[test]
    fn kept_lines_hold_until_the_text_changes() {
        let words = "The minerals of the lower mantle of the Earth are found in the melt veins of these stones.";
        let set = |t: &str, w: f64, para: &Para| plain(&wrap_aligned(&[run(t)], "Arial", 10.0, w, para, Align::Justify));
        let own = set(words, 200.0, &Para::default());
        if !own.contains(SOFT_BREAK) {
            return; // no such font here
        }
        // The first line ends a word sooner than it need.
        let at = own[..own.find(SOFT_BREAK).unwrap()].rfind(' ').unwrap();
        let mut other = own.replace(SOFT_BREAK, " ");
        other.replace_range(at..at + 1, &SOFT_BREAK.to_string());
        let para = keep_lines(&[run(words)], "Arial", 10.0, 200.0, &Para::default(), Align::Justify, &other);
        assert_eq!(set(words, 200.0, &para), other);
        let again: Para = serde_json::from_str(&serde_json::to_string(&para).unwrap()).unwrap();
        assert_eq!(set(words, 200.0, &again), other);
        // Another width or other words: as ever.
        assert_eq!(set(words, 180.0, &para), set(words, 180.0, &Para::default()));
        assert_eq!(set(&words[4..], 200.0, &para), set(&words[4..], 200.0, &Para::default()));
    }

    #[test]
    fn lists_hang_and_paragraphs_part() {
        let para = Para { frame_width: 100.0, space_after: 6.0, list: Some(List { numbers: 1, start: 9, indent: 20.0, ..Default::default() }), ..Default::default() };
        let w = wrap_para(&[run("one two three four five six seven\n\nlast")], "Arial", 10.0, 100.0, &para);
        let para = para.with_steps(&w, 10.0);
        let c = carets_para(&w, "Arial", 10.0, 12.0, Align::Left, &para);
        let lines = c.last().unwrap().1 + 1;
        // Every line starts past the number, and no line runs out of the frame.
        assert!(lines > 3 && (0..lines).all(|l| c.iter().find(|q| q.1 == l).unwrap().0 == 20.0) && c.iter().all(|q| q.0 < 104.0), "{c:?}");
        let y = para.baselines(lines, 12.0, 10.0);
        assert_eq!((y[1], y[lines - 1]), (12.0, (lines - 1) as f64 * 12.0 + 12.0), "two gaps of 6");
        let said: String = glyphs_para(&w, "Arial", 10.0, 12.0, Align::Left, &para).iter().filter(|g| g.transform.translation().x < 19.9).map(|g| g.text.as_str()).collect();
        assert_eq!(said, "9.10.", "the empty paragraph has no number");
        // A frame that carries a paragraph on starts without one.
        let on = Para { continued: true, ..para };
        assert!(glyphs_para(&w, "Arial", 10.0, 12.0, Align::Left, &on).iter().filter(|g| g.transform.translation().x < 19.9).map(|g| g.text.as_str()).collect::<String>() == "9.");
    }

    /// Where the ink of `out` is, from the frame's left edge, must miss `hole`.
    fn misses(out: &[BezPath], origin: f64, width: f64, hole: [f64; 4]) {
        for b in out.iter().flat_map(|p| p.segments()).map(|s| s.bounding_box()) {
            let (x0, x1) = (b.x0 + origin, b.x1 + origin);
            assert!(x0 >= -1.0 && x1 <= width + 1.0, "in the frame: {b:?}");
            assert!(x1 <= hole[0] + 1.0 || x0 >= hole[2] - 1.0 || b.y1 <= hole[1] || b.y0 >= hole[3], "clear of the object: {b:?}");
        }
    }

    #[test]
    fn columns_flow_round_objects() {
        let words = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor ".repeat(6);
        // Over the gutter and part of both columns; across the whole second column; beside the first.
        for hole in [[100.0, 20.0, 220.0, 70.0], [165.0, 30.0, 320.0, 60.0], [-10.0, -20.0, 60.0, 40.0]] {
            for frame_height in [0.0, 240.0] {
                for (align, origin) in [(Align::Left, 0.0), (Align::Center, 150.0), (Align::Right, 300.0)] {
                    let para = Para { columns: 2, gutter: 20.0, frame_width: 300.0, frame_height, wrap_around: vec![hole], ..Default::default() };
                    let w = wrap_para(&[run(&words)], "Arial", 10.0, 300.0, &para);
                    misses(&layout_para(&w, "Arial", 10.0, 12.0, align, &para), origin, 300.0, hole);
                }
            }
        }
    }

    #[test]
    fn text_skips_rows_an_object_fills() {
        let hole = [-5.0, 10.0, 290.0, 60.0];
        let para = Para { frame_width: 300.0, wrap_around: vec![hole], ..Default::default() };
        let words = "lorem ipsum dolor sit amet consectetur ".repeat(8);
        let w = wrap_para(&[run(&words)], "Arial", 10.0, 300.0, &para);
        misses(&layout_para(&w, "Arial", 10.0, 12.0, Align::Left, &para), 0.0, 300.0, hole);
        let lines = carets_para(&w, "Arial", 10.0, 12.0, Align::Left, &para).last().unwrap().1 + 1;
        let y = para.baselines(lines, 12.0, 10.0);
        assert_eq!((y[0], y[1]), (0.0, 72.0), "the second line carries on below the object");
        // Clicks above and on the object go to the first line, below it to the second.
        assert_eq!([0.0, 40.0, 73.0].map(|y| para.line_at(5.0, y, lines, 12.0, 10.0)), [0, 0, 1]);
    }

    #[test]
    fn break_rules_keep_characters_off_line_ends() {
        let spans = [run("aa ! bb ! cc ! dd !")];
        let width = carets(&[run("aa")], "Arial", 10.0, 12.0, Align::Left)[2].0 + 0.5;
        let free = plain(&wrap(&spans, "Arial", 10.0, width));
        assert!(free.contains("\u{0085}!"), "without rules a line starts with the mark: {free:?}");
        let ruled = plain(&wrap_para(&spans, "Arial", 10.0, width, &Para { no_start: "!".into(), ..Default::default() }));
        assert!(!ruled.contains("\u{0085}!") && ruled.contains('\u{0085}'), "{ruled:?}");
        let ruled = plain(&wrap_para(&spans, "Arial", 10.0, width, &Para { no_end: "!".into(), ..Default::default() }));
        assert!(!ruled.contains("!\u{0085}") && ruled.contains('\u{0085}'), "{ruled:?}");
    }

    #[test]
    fn carets_follow_the_glyphs() {
        let spans = vec![run("AB\nC")];
        let c = carets(&spans, "Arial", 100.0, 120.0, Align::Left);
        assert_eq!(c.len(), 5);
        assert_eq!(c[0], (0.0, 0));
        assert!(c[1].0 > 30.0 && c[2].0 > c[1].0 && c[2].1 == 0, "{c:?}");
        assert_eq!((c[3].0, c[3].1), (0.0, 1));
        assert!(c[4].0 > 30.0 && c[4].1 == 1);
        let centred = carets(&spans, "Arial", 100.0, 120.0, Align::Center);
        assert!((centred[0].0 + centred[2].0).abs() < 1e-9, "line centred on 0");
    }
}

/// `spans` with the spaces where lines must break, to fit `width`, turned into
/// line breaks (greedy, at spaces; a word longer than the width stays whole).
/// The character count does not change, so caret positions still line up.
pub fn wrap(spans: &[TextSpan], font: &str, size: f64, width: f64) -> Vec<TextSpan> {
    wrap_para(spans, font, size, width, &Para::default())
}

/// As [`wrap`], with tab stops and a drop cap (the lines beside it are shorter).
/// Lines also break at optional hyphens (U+00AD), which then show as a hyphen.
pub fn wrap_para(spans: &[TextSpan], font: &str, size: f64, width: f64, para: &Para) -> Vec<TextSpan> {
    wrap_aligned(spans, font, size, width, para, Align::Left)
}

/// As [`wrap_para`], for a text aligned as `align`: justified lines may squeeze their spaces ([`Para::min_space`]).
pub fn wrap_aligned(spans: &[TextSpan], font: &str, size: f64, width: f64, para: &Para, align: Align) -> Vec<TextSpan> {
    let frame = Para { frame_width: width, ..para.clone() };
    let line_h = para.line_height(size);
    // Even columns round an object: how tall they are decides which lines are beside it, and
    // how many lines that makes decides how tall they are.
    // ponytail: settles in a few rounds in practice; gives up after 20, when a line may sit a row out.
    let even = frame.cols() > 1 && para.frame_height <= 0.0 && !para.wrap_around.is_empty();
    let mut tall = if even { line_h } else { frame.column_height(1, line_h, size) };
    for _ in 0..20 {
        let out = wrap_rows(spans, font, size, &frame, tall, align);
        let lines = 1 + plain(&out).chars().filter(|c| LINE_ENDS.contains(c)).count();
        let want = if even { frame.clone().with_steps(&out, size).column_height(lines, line_h, size) } else { tall };
        if want == tall {
            return out;
        }
        tall = want;
    }
    wrap_rows(spans, font, size, &frame, tall, align)
}

/// `spans` with the lines ending at the characters `ends`.
fn broken(spans: &[TextSpan], chars: &[char], ends: &[usize]) -> Vec<TextSpan> {
    ends.iter().fold(spans.to_vec(), |v, &i| replace(&v, i..i + 1, &break_at(chars[i]).unwrap_or(chars[i]).to_string()))
}

/// `para` for a text to keep the line ends it has in `set` (its words as laid out).
pub fn keep_lines(spans: &[TextSpan], font: &str, size: f64, width: f64, para: &Para, align: Align, set: &str) -> Para {
    let ends = set.chars().enumerate().filter(|c| c.1 != '\n' && LINE_ENDS.contains(&c.1)).map(|c| c.0).collect();
    let frame = Para { frame_width: width, ..para.clone() };
    let long = long(&spans_carets(spans, font, size, &frame, align), &frame);
    Para { kept: Some(Kept { ends, long }), ..para.clone() }
}

/// How many times the room in the frame a text's words are long, from their carets.
fn long(carets: &[(f64, usize)], frame: &Para) -> f64 {
    let ends = (0..carets.len()).filter(|&i| carets.get(i + 1).is_none_or(|c| c.1 != carets[i].1));
    ends.map(|i| carets[i].0).sum::<f64>() / (frame.column_width(frame.frame_width) - frame.indent_right).max(1e-9)
}

/// The carets of a text before it is wrapped, justified paragraphs with their spaces squeezed as far as they go.
fn spans_carets(spans: &[TextSpan], font: &str, size: f64, frame: &Para, align: Align) -> Vec<(f64, usize)> {
    let para = &Para { frame_width: 0.0, wrap_around: vec![], ..frame.clone() };
    // Measured from the line's start, whatever the paragraphs' own alignment.
    let left: Vec<TextSpan> = spans.iter().map(|s| TextSpan { align: None, ..s.clone() }).collect();
    let mut carets = carets_para(&left, font, size, para.line_height(size), Align::Left, para);
    if frame.squeezes() {
        let aligns = by_line(spans, |s| s.align);
        let (mut off, mut before) = (0.0, carets[0].0);
        for (i, ch) in plain(spans).chars().enumerate() {
            let (x, line) = carets[i + 1];
            match ch {
                '\n' => off = 0.0,
                ' ' if aligns[line].unwrap_or(align) == Align::Justify => off += (1.0 - frame.min_space) * (x - before),
                _ => {}
            }
            carets[i + 1].0 -= off;
            before = x;
        }
    }
    carets
}

/// [`wrap_para`] for columns `tall` points tall (`frame` has its width set).
fn wrap_rows(spans: &[TextSpan], font: &str, size: f64, frame: &Para, tall: f64, align: Align) -> Vec<TextSpan> {
    let line_h = frame.line_height(size);
    // In columns, lines are as wide as a column.
    let width = frame.column_width(frame.frame_width);
    // The line's place and the room there.
    let room_from = |at: (usize, f64)| {
        let at = frame.next_place(at, tall, line_h, size);
        (at, frame.room_at(at, size).unwrap_or(((0.0, width), None)))
    };
    let (mut at_row, mut room) = room_from((0, 0.0));
    // Whether the current line has already jumped its gap.
    let mut jumped = false;
    let para = &Para { frame_width: 0.0, wrap_around: vec![], ..frame.clone() };
    let carets = spans_carets(spans, font, size, frame, align);
    let chars: Vec<char> = plain(spans).chars().collect();
    if let Some(k) = frame.kept.as_ref().filter(|k| frame.wrap_around.is_empty() && (k.long - long(&carets, frame)).abs() < 1e-7 * k.long) {
        if k.ends.is_sorted() && k.ends.iter().all(|&i| chars.get(i).is_some_and(|c| break_at(*c).is_some())) {
            return broken(spans, &chars, &k.ends);
        }
    }
    // How far the lines beside a drop cap are pushed in (where line 0's text starts).
    let indent = if para.drop_cap >= 2 { carets.get(1).map_or(0.0, |c| c.0) } else { 0.0 };
    let (bare, mut paragraph) = (by_line(spans, |s| s.no_list), 0);
    let own = by_line(spans, |s| s.apart);
    // Whether a line that starts at `from` may end at `x`.
    let fits = |x: f64, from: f64, ((wl, wr), _): Room, paragraph: usize| x - from + wl <= wr.min(width - own[paragraph].map_or(para.indent_right, |a| a.indent_right)) + 1e-6 * width;
    let hyphen = if chars.contains(&'\u{AD}') { self::width("-", font, size) } else { 0.0 };
    let bare_side = 0.08 * size;
    // The last hyphen or dash that did not fit on the line.
    let mut later = None::<usize>;
    let mut breaks: Vec<(usize, char)> = vec![];
    let (mut line_start, mut last_break, mut visual) = (0.0, None::<usize>, 0usize);
    for (i, ch) in chars.iter().enumerate() {
        match ch {
            '\n' => {
                paragraph += 1;
                later = None;
                // Measured as if beside the drop cap, when the paragraphs before it fill fewer lines than here.
                let pushed = (paragraph as u32) < para.drop_cap && visual as u32 + 1 >= para.drop_cap;
                (line_start, last_break, visual, jumped) = (if pushed { indent } else { 0.0 }, None, visual + 1, false);
                (at_row, room) = room_from((at_row.0, at_row.1 + line_h + frame.step(own[paragraph], true, size)));
            }
            // Break rules: not before a character that may not start a line, nor after one that may not end it.
            ' ' if chars.get(i + 1).is_some_and(|c| para.no_start.contains(*c)) || (i > 0 && para.no_end.contains(chars[i - 1])) => {}
            ' ' => (last_break, later) = (Some(i), None),
            // A hyphen or dash that shows at the end of the line has to fit there (but for the room beside its stroke).
            '\u{AD}' => {
                if last_break.is_none() || fits(carets[i].0 + hyphen - bare_side, line_start, room, paragraph) {
                    last_break = Some(i);
                } else {
                    later = Some(i);
                }
            }
            // After a hyphen inside a word ("well-known"), or a dash with no space on either side.
            '-' | '\u{2013}' | '\u{2014}' if i > 0 && chars.get(i + 1).is_some_and(|b| if *ch == '-' { chars[i - 1].is_alphanumeric() && b.is_alphanumeric() } else { !chars[i - 1].is_whitespace() && !b.is_whitespace() }) => {
                if last_break.is_none() || fits(carets[i + 1].0 - bare_side, line_start, room, paragraph) {
                    last_break = Some(i);
                } else {
                    later = Some(i);
                }
            }
            _ => {
                // The right indent narrows every line.
                let ((wl, _), gap) = room;
                let at_x = carets[i + 1].0 - line_start + wl;
                // Before an object in the middle: jump it at the last space (a word that won't fit before it goes after).
                if let Some(g) = gap.filter(|g| !jumped && at_x > g.0) {
                    if let Some(at) = last_break.filter(|&b| chars[b] == ' ') {
                        last_break = None;
                        breaks.push((at, GAP_JUMP));
                        jumped = true;
                        line_start = carets[at + 1].0 - g.1 + wl;
                        continue;
                    }
                }
                if !fits(carets[i + 1].0, line_start, room, paragraph) {
                    if let Some(at) = last_break {
                        // The one that did not fit here is as good as any on the next line.
                        last_break = later.take();
                        jumped = false;
                        breaks.push((at, break_at(chars[at]).unwrap_or(SOFT_BREAK)));
                        visual += 1;
                        (at_row, room) = room_from((at_row.0, at_row.1 + line_h + frame.step(own[paragraph], false, size)));
                        let beside_cap = (visual as u32) < para.drop_cap;
                        // The next line starts at the left indent (no first-line indent: same paragraph).
                        line_start = carets[at + 1].0 - para.left(own[paragraph], bare[paragraph]) - if beside_cap { indent } else { 0.0 };
                    }
                }
            }
        }
    }
    breaks.iter().fold(spans.to_vec(), |v, &(i, with)| replace(&v, i..i + 1, &with.to_string()))
}

/// The characters `family` has glyphs for, in code order (Insert Character).
pub fn chars_in(family: &str) -> Vec<char> {
    let db = fonts();
    let Some((id, _)) = face(family, false, false) else { return vec![] };
    db.with_face_data(id, |data, index| {
        let Ok(face) = rustybuzz::ttf_parser::Face::parse(data, index) else { return vec![] };
        let mut out = std::collections::BTreeSet::new();
        if let Some(cmap) = face.tables().cmap {
            for sub in cmap.subtables.into_iter().filter(|s| s.is_unicode()) {
                sub.codepoints(|cp| {
                    if let Some(c) = char::from_u32(cp).filter(|c| !c.is_control() && !c.is_whitespace()) {
                        out.insert(c);
                    }
                });
            }
        }
        out.into_iter().collect()
    })
    .unwrap_or_default()
}

/// Outline of plain text in one font (see [`layout`]); lines are 1.2 × size apart.
pub fn outline(text: &str, family: &str, size: f64, align: Align) -> BezPath {
    let span = TextSpan { text: text.into(), ..Default::default() };
    layout(&[span], family, size, size * 1.2, align).pop().unwrap_or_default()
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    /// Justified lines fill the frame, a paragraph's last keeps its own width.
    #[test]
    fn justified_lines_fill_the_frame() {
        let words = vec![TextSpan { text: "one two three four five six seven eight nine ten".into(), ..Default::default() }];
        let para = Para { frame_width: 120.0, ..Default::default() };
        let runs = wrap_para(&words, "Arial", 12.0, 120.0, &para);
        let ends = |align| {
            let carets = carets_para(&runs, "Arial", 12.0, 14.4, align, &para);
            let lines = carets.last().unwrap().1;
            (0..=lines).map(|l| carets.iter().filter(|c| c.1 == l).map(|c| c.0).fold(0.0, f64::max)).collect::<Vec<f64>>()
        };
        let (left, full) = (ends(Align::Left), ends(Align::Justify));
        if left.len() < 3 {
            return; // no fonts on this machine
        }
        let last = left.len() - 1;
        assert!(full[..last].iter().all(|x| (x - 120.0).abs() < 1e-6), "{full:?}");
        assert!(left[..last].iter().any(|x| *x < 119.0) && full[last] == left[last], "{left:?} {full:?}");
    }

    #[test]
    fn placed_glyphs_match_the_outlines() {
        let spans = vec![TextSpan { text: "Hi there".into(), ..Default::default() }];
        let para = Para::default();
        let glyphs = glyphs_para(&spans, "Arial", 20.0, 24.0, Align::Center, &para);
        if glyphs.is_empty() {
            return; // no fonts on this machine
        }
        assert_eq!(glyphs.iter().map(|g| g.text.as_str()).collect::<String>(), "Hi there");
        // Drawing each glyph with its transform gives the laid-out outline.
        let mut drawn = BezPath::new();
        fonts().with_face_data(glyphs[0].face, |data, index| {
            let face = rustybuzz::ttf_parser::Face::parse(data, index).unwrap();
            for g in &glyphs {
                let mut b = Builder(BezPath::new());
                if face.outline_glyph(rustybuzz::ttf_parser::GlyphId(g.glyph), &mut b).is_some() {
                    drawn.extend((g.transform * b.0).iter());
                }
            }
        });
        let laid = layout_para(&spans, "Arial", 20.0, 24.0, Align::Center, &para).remove(0);
        assert_eq!(drawn.bounding_box(), laid.bounding_box());
    }
}

#[cfg(test)]
mod fallback_tests {
    #[test]
    fn a_missing_font_falls_back_to_one_this_system_has() {
        let db = super::fonts();
        if db.faces().next().is_none() {
            return; // no fonts at all
        }
        let id = db.query(&fontdb::Query { families: &[fontdb::Family::Name("No Such Font Anywhere"), fontdb::Family::SansSerif], ..Default::default() });
        assert!(id.is_some(), "the sans-serif fallback must be an installed font");
    }

    /// A character the font lacks is drawn from another font, not as an empty box.
    #[test]
    fn missing_characters_are_borrowed() {
        use super::*;
        let texts = [TextSpan { text: "at ".into(), ..Default::default() }, TextSpan { text: "a \u{223C}\u{2192}\u{915} b".into(), underline: true, ..Default::default() }];
        let glyphs = glyphs_para(&texts, "Arial", 20.0, 24.0, Align::Left, &Default::default());
        if borrowed("Arial", false, false, '\u{915}').is_none() {
            return; // no such font here
        }
        assert!(glyphs.iter().all(|g| g.glyph != 0 && g.span < 2), "{glyphs:?}");
        let n = texts.iter().map(|s| s.text.chars().count()).sum::<usize>();
        assert_eq!(carets_para(&texts, "Arial", 20.0, 24.0, Align::Left, &Default::default()).len(), n + 1);
        assert_eq!(layout_para(&texts, "Arial", 20.0, 24.0, Align::Left, &Default::default()).len(), 2);
        assert!(with_borrowed(&[TextSpan { text: "caf\u{e9} \u{2013} e\u{301}".into(), ..Default::default() }], "Arial").is_none(), "nothing is missing");
        // Words of another script stay in one run with their spaces.
        assert_eq!(with_borrowed(&[TextSpan { text: "a \u{915}\u{916} \u{917} \u{915} b".into(), ..Default::default() }], "Arial").unwrap().0.len(), 3);
    }
}
