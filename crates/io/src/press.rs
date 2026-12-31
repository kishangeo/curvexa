//! Prepress: bleed and page boxes, printer marks, PDF/X-4 output intent and
//! metadata, finding ICC profiles on the system, and preflight checks.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Color, Document, Fill, Geometry, Page, Shape, ShapeId};
use kurbo::{Affine, Shape as _};
use pdf_writer::types::{OutputIntentSubtype, TrappingStatus};
use pdf_writer::{Content, Date, Name, Pdf, Rect, Ref, TextStr};
use std::path::{Path, PathBuf};

/// How a PDF is made for the press.
#[derive(Clone, Debug, Default)]
pub struct PressOptions {
    /// Bleed beyond the trim (points): artwork there still prints.
    pub bleed: f64,
    /// Crop and registration marks, colour bars and a file-info line.
    pub marks: bool,
    /// Extra room round the page for the marks (points; at least what they need).
    pub slug: f64,
    /// Solid black fills and outlines overprint (no white gaps if plates shift).
    pub overprint_black: bool,
    /// Write PDF/X-4 with this output intent.
    pub pdfx: Option<PdfX>,
    /// Document title (PDF/X needs one).
    pub title: String,
    /// Trap width (points): where two inks meet, the lighter spreads under the
    /// darker by this much (0 = no trapping).
    pub trap: f64,
    /// Bitmaps finer than this many pixels per inch (as placed) are resampled down (0: kept).
    pub max_dpi: f64,
    /// Bitmaps stored as JPEG at this quality, 1 to 100 (0: lossless).
    pub jpeg_quality: u8,
    /// Plain text (solid fill, no outline or effects) goes in as real text in its embedded
    /// font rather than as outlines; other text keeps its outlines with invisible text over them.
    pub text_as_fonts: bool,
}

/// A PDF/X-4 output intent: the press condition the file is made for.
#[derive(Clone, Debug)]
pub struct PdfX {
    /// The press's CMYK ICC profile, embedded.
    pub icc: Vec<u8>,
    /// Output condition identifier, e.g. "FOGRA39".
    pub condition: String,
    /// Human-readable description, e.g. "Coated FOGRA39 (ISO 12647-2:2004)".
    pub info: String,
    /// sRGB profile for RGB colours and images (PDF/X-4 does not allow plain DeviceRGB).
    pub srgb: Option<Vec<u8>>,
}

impl PdfX {
    /// An output intent from an ICC profile file.
    pub fn from_profile(path: &Path) -> Result<PdfX, String> {
        let icc = std::fs::read(path).map_err(|e| e.to_string())?;
        if icc.get(16..20) != Some(b"CMYK") {
            return Err(format!("{} is not a CMYK profile", path.display()));
        }
        let info = profile_name(&icc).unwrap_or_else(|| path.file_stem().map_or("CMYK".into(), |s| s.to_string_lossy().into_owned()));
        Ok(PdfX { condition: condition_id(&info), info, icc, srgb: find_srgb_profile() })
    }
}

/// The registered name of well-known press conditions, else the profile's own name.
fn condition_id(name: &str) -> String {
    let n = name.to_ascii_uppercase();
    for (key, id) in [("FOGRA39", "FOGRA39"), ("FOGRA51", "FOGRA51"), ("FOGRA27", "FOGRA27"), ("FOGRA52", "FOGRA52"), ("GRACOL", "CGATS21_CRPC6"), ("SWOP", "CGATS TR 001"), ("JAPAN COLOR 2001 COATED", "JC200103")] {
        if n.contains(key) {
            return id.into();
        }
    }
    name.into()
}

/// The page boxes in PDF space (points, Y up, origin at the media's bottom left).
pub struct Boxes {
    pub w: f64,
    pub h: f64,
    pub bleed: f64,
    pub slug: f64,
}

impl Boxes {
    pub fn new(w: f64, h: f64, o: &PressOptions) -> Boxes {
        let bleed = o.bleed.max(0.0);
        let slug = if o.marks { o.slug.max(bleed + 36.0) } else { o.slug.max(bleed) };
        Boxes { w, h, bleed, slug }
    }
    fn r(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
        Rect::new(x0 as f32, y0 as f32, x1 as f32, y1 as f32)
    }
    pub fn media(&self) -> Rect {
        Self::r(0.0, 0.0, self.w + 2.0 * self.slug, self.h + 2.0 * self.slug)
    }
    pub fn trim(&self) -> Rect {
        Self::r(self.slug, self.slug, self.slug + self.w, self.slug + self.h)
    }
    pub fn bleed_box(&self) -> Rect {
        let (s, b) = (self.slug, self.bleed);
        Self::r(s - b, s - b, s + self.w + b, s + self.h + b)
    }
}

/// Printer marks in the slug (PDF space), in the Registration colour (`CsAll`).
pub(crate) fn marks(c: &mut Content, b: &Boxes, pg: &Page, doc: &Document, o: &PressOptions, page_no: usize, pages: usize) {
    let (x0, y0, x1, y1) = (b.slug, b.slug, b.slug + pg.width, b.slug + pg.height);
    let gap = b.bleed + 3.0;
    let len = 18.0;
    c.save_state();
    c.set_stroke_color_space(pdf_writer::types::ColorSpaceOperand::Named(Name(b"CsAll"))).set_stroke_color([1.0]);
    c.set_fill_color_space(pdf_writer::types::ColorSpaceOperand::Named(Name(b"CsAll"))).set_fill_color([1.0]);
    c.set_line_width(0.25);
    // Crop marks: short lines in line with each trim edge, outside the bleed.
    for &(x, sx) in &[(x0, -1.0), (x1, 1.0)] {
        for &(y, sy) in &[(y0, -1.0), (y1, 1.0)] {
            c.move_to((x + sx * gap) as f32, y as f32);
            c.line_to((x + sx * (gap + len)) as f32, y as f32);
            c.move_to(x as f32, (y + sy * gap) as f32);
            c.line_to(x as f32, (y + sy * (gap + len)) as f32);
        }
    }
    c.stroke();
    // Registration targets: a circle and cross in the middle of each side.
    let reach = gap + len / 2.0;
    let mid = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    for (cx, cy) in [(mid.0, y1 + reach), (mid.0, y0 - reach), (x0 - reach, mid.1), (x1 + reach, mid.1)] {
        crate::write_path(c, &kurbo::Circle::new((cx, cy), 5.0).to_path(0.05));
        c.move_to((cx - 8.0) as f32, cy as f32);
        c.line_to((cx + 8.0) as f32, cy as f32);
        c.move_to(cx as f32, (cy - 8.0) as f32);
        c.line_to(cx as f32, (cy + 8.0) as f32);
    }
    c.stroke();
    // Colour bar along the top: the process inks, black tints, then the document's spot inks.
    let size = 9.0;
    let mut x = mid.0 + 30.0;
    let y = y1 + gap + 2.0;
    let mut patch = |c: &mut Content, set: &dyn Fn(&mut Content)| {
        if x + size < b.w + 2.0 * b.slug - 4.0 {
            set(c);
            c.rect(x as f32, y as f32, size as f32, size as f32);
            c.fill_nonzero();
        }
        x += size;
    };
    for cmyk in [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 0.0, 0.0], [1.0, 0.0, 1.0, 0.0], [0.0, 1.0, 1.0, 0.0], [0.0, 0.0, 0.0, 0.75], [0.0, 0.0, 0.0, 0.5], [0.0, 0.0, 0.0, 0.25]] {
        patch(c, &|c| {
            c.set_fill_cmyk(cmyk[0], cmyk[1], cmyk[2], cmyk[3]);
        });
    }
    for ink in &doc.inks {
        let name = format!("Ink{}", ink.id);
        patch(c, &|c| {
            c.set_fill_color_space(pdf_writer::types::ColorSpaceOperand::Named(Name(name.as_bytes()))).set_fill_color([1.0]);
        });
    }
    // File info under the page, as outlines (no fonts to embed).
    c.set_fill_color_space(pdf_writer::types::ColorSpaceOperand::Named(Name(b"CsAll"))).set_fill_color([1.0]);
    let (yy, mo, dd, hh, mi, _) = now();
    let title = if o.title.is_empty() { "Untitled".to_string() } else { o.title.clone() };
    let line = format!("{title}   Page {} of {pages}   {yy:04}-{mo:02}-{dd:02} {hh:02}:{mi:02} UTC   Curvexa", page_no + 1);
    let glyphs = curvexa_core::text::outline(&line, "Arial", 6.0, curvexa_core::text::Align::Left);
    let place = Affine::translate((x0, y0 - gap - 10.0)) * Affine::scale_non_uniform(1.0, -1.0);
    crate::write_path(c, &(place * glyphs));
    c.fill_nonzero();
    c.restore_state();
}

/// The catalog of a PDF/X-4 file: pages, XMP metadata and the output intent;
/// and its document information.
pub(crate) fn pdfx_catalog(pdf: &mut Pdf, catalog: Ref, tree: Ref, x: &PdfX, icc: Ref, title: &str, alloc: &mut impl FnMut() -> Ref) {
    let (meta, info) = (alloc(), alloc());
    let (yy, mo, dd, hh, mi, ss) = now();
    let title = if title.is_empty() { "Untitled" } else { title };
    let stamp = format!("{yy:04}-{mo:02}-{dd:02}T{hh:02}:{mi:02}:{ss:02}Z");
    let id = file_id(title, &stamp);
    let uuid = |salt: u8| {
        let h: Vec<String> = id.iter().map(|b| format!("{:02x}", b ^ salt)).collect();
        format!("uuid:{}-{}-{}-{}-{}", h[0..4].concat(), h[4..6].concat(), h[6..8].concat(), h[8..10].concat(), h[10..16].concat())
    };
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let xmp = format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\" xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\">\n\
<dc:format>application/pdf</dc:format>\n\
<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{t}</rdf:li></rdf:Alt></dc:title>\n\
<xmp:CreateDate>{stamp}</xmp:CreateDate><xmp:ModifyDate>{stamp}</xmp:ModifyDate><xmp:MetadataDate>{stamp}</xmp:MetadataDate>\n\
<xmp:CreatorTool>Curvexa</xmp:CreatorTool><pdf:Producer>Curvexa</pdf:Producer><pdf:Trapped>False</pdf:Trapped>\n\
<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>\n\
<xmpMM:DocumentID>{d}</xmpMM:DocumentID><xmpMM:InstanceID>{i}</xmpMM:InstanceID><xmpMM:VersionID>1</xmpMM:VersionID><xmpMM:RenditionClass>default</xmpMM:RenditionClass>\n\
</rdf:Description></rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>",
        t = esc(title),
        d = uuid(0),
        i = uuid(0x5a),
    );
    pdf.metadata(meta, xmp.as_bytes());
    {
        let mut cat = pdf.catalog(catalog);
        cat.pages(tree);
        cat.metadata(meta);
        let mut intents = cat.output_intents();
        let mut oi = intents.push();
        oi.subtype(OutputIntentSubtype::PDFX);
        oi.output_condition_identifier(TextStr(&x.condition));
        oi.registry_name(TextStr("http://www.color.org"));
        oi.info(TextStr(&x.info));
        oi.dest_output_profile(icc);
    }
    let date = Date::new(yy as u16).month(mo as u8).day(dd as u8).hour(hh as u8).minute(mi as u8).second(ss as u8).utc_offset_hour(0).utc_offset_minute(0);
    let mut di = pdf.document_info(info);
    di.title(TextStr(title)).creator(TextStr("Curvexa")).producer(TextStr("Curvexa")).trapped(TrappingStatus::NotTrapped);
    di.creation_date(date).modified_date(date);
    di.pair(Name(b"GTS_PDFXVersion"), TextStr("PDF/X-4"));
    drop(di);
    pdf.set_file_id((id.clone(), id));
}

/// 16 bytes identifying the file (FNV-1a over title and time, spread).
fn file_id(title: &str, stamp: &str) -> Vec<u8> {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut out = vec![];
    for round in 0..2u8 {
        for b in title.bytes().chain(stamp.bytes()).chain([round]) {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        out.extend(h.to_be_bytes());
    }
    out
}

/// The time now in UTC: (year, month, day, hour, minute, second).
fn now() -> (i64, i64, i64, i64, i64, i64) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The description of an ICC profile ('desc' tag, v2 text or v4 multi-language).
pub fn profile_name(icc: &[u8]) -> Option<String> {
    let be = |o: usize| icc.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let count = be(128)?;
    for t in 0..count.min(200) {
        let at = 132 + t * 12;
        if icc.get(at..at + 4)? != b"desc" {
            continue;
        }
        let (off, size) = (be(at + 4)?, be(at + 8)?);
        let tag = icc.get(off..off + size)?;
        return match tag.get(0..4)? {
            b"desc" => {
                let n = u32::from_be_bytes(tag.get(8..12)?.try_into().ok()?) as usize;
                let s = tag.get(12..12 + n)?;
                Some(String::from_utf8_lossy(s).trim_end_matches('\0').trim().to_string())
            }
            b"mluc" => {
                let len = u32::from_be_bytes(tag.get(20..24)?.try_into().ok()?) as usize;
                let o = u32::from_be_bytes(tag.get(24..28)?.try_into().ok()?) as usize;
                let units: Vec<u16> = tag.get(o..o + len)?.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
                Some(String::from_utf16_lossy(&units).trim_end_matches('\0').trim().to_string())
            }
            _ => None,
        };
    }
    None
}

/// Folders where this system keeps colour profiles.
fn profile_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from(r"C:\Windows\System32\spool\drivers\color"),
        PathBuf::from("/usr/share/color/icc"),
        PathBuf::from("/usr/local/share/color/icc"),
        PathBuf::from("/Library/ColorSync/Profiles"),
        PathBuf::from("/System/Library/ColorSync/Profiles"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/color/icc"));
    }
    // Profiles that came with graphics software (CorelDRAW, Adobe ...).
    for base in [r"C:\Program Files\Corel", r"C:\Program Files (x86)\Common Files\Adobe\Color\Profiles", r"C:\Program Files\Common Files\Adobe\Color\Profiles"] {
        let b = PathBuf::from(base);
        dirs.push(b.clone());
        if let Ok(rd) = std::fs::read_dir(&b) {
            dirs.extend(rd.flatten().map(|e| e.path().join("Color")));
        }
    }
    dirs
}

/// CMYK output profiles on this system: (description, file), sorted, without duplicates.
// Limitation: looks one folder level deep in the usual places; a profile elsewhere is picked by file.
pub fn find_cmyk_profiles() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = vec![];
    for d in profile_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase());
            if !matches!(ext.as_deref(), Some("icc" | "icm")) {
                continue;
            }
            let Ok(mut f) = std::fs::File::open(&p) else { continue };
            let mut head = vec![0u8; 132];
            if std::io::Read::read_exact(&mut f, &mut head).is_err() || &head[16..20] != b"CMYK" || &head[12..16] != b"prtr" {
                continue;
            }
            let name = std::fs::read(&p).ok().and_then(|b| profile_name(&b)).unwrap_or_else(|| p.file_stem().unwrap().to_string_lossy().into_owned());
            if !out.iter().any(|(n, _)| *n == name) {
                out.push((name, p));
            }
        }
    }
    out.sort_by_key(|a| a.0.to_lowercase());
    out
}

/// An sRGB profile from the system, for RGB colours in PDF/X files.
pub fn find_srgb_profile() -> Option<Vec<u8>> {
    for d in profile_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            if n.contains("srgb") && (n.ends_with(".icc") || n.ends_with(".icm")) {
                if let Ok(b) = std::fs::read(e.path()) {
                    if b.get(16..20) == Some(b"RGB ") {
                        return Some(b);
                    }
                }
            }
        }
    }
    None
}

// ---- Trapping ----

/// Adds traps between solid CMYK and spot fills that meet: where an object sits
/// on a different ink, the lighter of the two spreads `w` into the darker with
/// an overprinting outline, so no paper shows if the plates shift.
// Limitation: compares each object only with the nearest solid object beneath it, by
// bounding box; gradients, bitmaps and transparent objects are not trapped.
pub fn trap(pieces: &mut Vec<(usize, Shape)>, w: f64) {
    let lum = |c: Color| {
        let [r, g, b] = c.to_rgb();
        0.299 * r + 0.587 * g + 0.114 * b
    };
    let solid = |s: &Shape| match s.fill {
        Fill::Solid(c @ (Color::Cmyk { .. } | Color::Spot { .. })) if s.opacity >= 1.0 && s.shadow.is_none() && s.blend.is_normal() => Some(c),
        _ => None,
    };
    let mut extra: Vec<(usize, (usize, Shape))> = vec![];
    for i in 0..pieces.len() {
        let top = &pieces[i].1;
        let Some(tc) = solid(top) else { continue };
        let tb = top.bbox();
        let Some((bg, bc)) = pieces[..i].iter().rev().find_map(|(_, b)| solid(b).filter(|_| b.bbox().overlaps(tb)).map(|c| (b, c))) else { continue };
        if bc == tc {
            continue;
        }
        // The trap: the top object's outline, overprinting, inside the object beneath.
        // As curves: a text would be found twice.
        let mut t = top.clone();
        (t.geometry, t.transform) = (curvexa_core::Geometry::Path(top.to_path()), kurbo::Affine::IDENTITY);
        let ink = if lum(tc) > lum(bc) { tc } else { bc };
        (t.fill, t.stroke, t.overprint_line, t.lens) = (Fill::None, Some(curvexa_core::Stroke::solid(ink, 2.0 * w)), true, None);
        t.clip.push((curvexa_core::outline::closed_only(&bg.to_path()), bg.even_odd));
        extra.push((i, (pieces[i].0, t)));
    }
    for (i, piece) in extra.into_iter().rev() {
        pieces.insert(i + 1, piece);
    }
}

// ---- Preflight ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// A problem found before printing.
#[derive(Clone, Debug)]
pub struct Issue {
    pub severity: Severity,
    pub page: usize,
    pub message: String,
    /// The objects concerned (top level), to select them.
    pub ids: Vec<ShapeId>,
}

/// Colours an object paints with (fill, outline, fountain stops, mesh nodes ...).
fn colours(s: &Shape) -> Vec<Color> {
    let mut out = vec![];
    match &s.fill {
        Fill::Solid(c) => out.push(*c),
        Fill::Linear { start, end, .. } => out.extend([*start, *end]),
        Fill::Fountain(f) => out.extend(f.stops.iter().map(|st| st.color)),
        Fill::Mesh(m) => out.extend(m.nodes.iter().map(|n| n.color)),
        Fill::Pattern(p) => out.push(p.average()),
        Fill::Texture(t) => out.extend([t.a, t.b]),
        Fill::None => {}
    }
    if let Some(st) = &s.stroke {
        out.push(st.color);
    }
    out
}

/// Checks a document before it goes to press.
// Limitation: checks the common problems print shops reject files for; it does not check every
// PDF/X rule (the export writes those itself).
pub fn preflight(doc: &Document, o: &PressOptions) -> Vec<Issue> {
    let mut out = vec![];
    let mut add = |severity, page, message: String, ids: Vec<ShapeId>| out.push(Issue { severity, page, message, ids });
    if o.pdfx.as_ref().is_some_and(|x| x.srgb.is_none()) {
        add(Severity::Warning, 0, "No sRGB profile found: RGB colours will be written as DeviceRGB, which PDF/X-4 does not allow. Convert them to CMYK.".into(), vec![]);
    }
    let fonts = curvexa_core::text::families();
    let mut spot_used = std::collections::BTreeSet::new();
    for (pi, page) in doc.pages.iter().enumerate() {
        let trim = kurbo::Rect::new(0.0, 0.0, page.width, page.height);
        let bleed = trim.inflate(o.bleed, o.bleed);
        let (mut rgb, mut hair, mut empty, mut offpage, mut short, mut ink, mut white_op, mut lowres, mut hidden) = (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
        let mut missing_fonts = std::collections::BTreeSet::new();
        for layer in &page.layers {
            for top in &layer.shapes {
                if !layer.visible {
                    hidden.push(top.id);
                    continue;
                }
                let b = top.bbox();
                if !b.overlaps(trim) && b.area() >= 0.0 && !(b.x0 >= trim.x0 && b.x1 <= trim.x1 && b.y0 >= trim.y0 && b.y1 <= trim.y1) {
                    offpage.push(top.id);
                }
                // Artwork running off the page edge should reach the bleed.
                let crosses = b.x0 < trim.x0 || b.y0 < trim.y0 || b.x1 > trim.x1 || b.y1 > trim.y1;
                let reaches = (b.x0 >= trim.x0 || b.x0 <= bleed.x0 + 0.5) && (b.y0 >= trim.y0 || b.y0 <= bleed.y0 + 0.5) && (b.x1 <= trim.x1 || b.x1 >= bleed.x1 - 0.5) && (b.y1 <= trim.y1 || b.y1 >= bleed.y1 - 0.5);
                if crosses && b.overlaps(trim) && !reaches {
                    short.push(top.id);
                }
                for l in top.leaves() {
                    let cs = colours(&l);
                    if cs.iter().any(|c| matches!(c, Color::Rgb { .. })) && !rgb.contains(&top.id) {
                        rgb.push(top.id);
                    }
                    for c in &cs {
                        if let Color::Spot { ink, .. } = c {
                            spot_used.insert(*ink);
                        }
                    }
                    if let Some(st) = &l.stroke {
                        if st.width < 0.25 && !hair.contains(&top.id) {
                            hair.push(top.id);
                        }
                    }
                    if let Fill::Solid(Color::Cmyk { c, m, y, k }) = l.fill {
                        if c + m + y + k > 3.0 + 1e-9 && !ink.contains(&top.id) {
                            ink.push(top.id);
                        }
                        if l.overprint_fill && c + m + y + k < 1e-6 {
                            white_op.push(top.id);
                        }
                    }
                    if let Geometry::Image { w, png, .. } = &l.geometry {
                        // Effective resolution: pixels across the placed width.
                        if let Some(px) = png.get(16..20).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])) {
                            let placed = (l.transform * kurbo::Rect::new(0.0, 0.0, *w, 1.0).to_path(0.1)).bounding_box().width().max(1e-6);
                            let ppi = px as f64 / (placed / 72.0);
                            if ppi < 200.0 && !lowres.contains(&top.id) {
                                lowres.push(top.id);
                            }
                        }
                    }
                }
                if let Geometry::Text { text, font, spans, .. } = &top.geometry {
                    if text.trim().is_empty() {
                        empty.push(top.id);
                    }
                    for f in std::iter::once(font).chain(spans.iter().filter_map(|s| s.font.as_ref())) {
                        if !fonts.iter().any(|x| x.eq_ignore_ascii_case(f)) {
                            missing_fonts.insert(f.clone());
                        }
                    }
                }
            }
        }
        let n = |v: &Vec<ShapeId>| v.len();
        let bars = curvexa_core::scalebar::wrong(page);
        if !bars.is_empty() {
            add(Severity::Error, pi, format!("{} scale bar(s) no longer fit their picture: it was made larger or smaller without them. Make new ones with Bitmaps > Scale Bar", n(&bars)), bars);
        }
        if !white_op.is_empty() {
            add(Severity::Error, pi, format!("{} object(s) overprint white: they will vanish on press", n(&white_op)), white_op);
        }
        if !missing_fonts.is_empty() {
            let list: Vec<String> = missing_fonts.into_iter().collect();
            add(Severity::Error, pi, format!("Fonts not on this computer (a substitute is used): {}", list.join(", ")), vec![]);
        }
        if !rgb.is_empty() {
            let how = if o.pdfx.is_some() { "tagged sRGB; the printer converts them" } else { "convert them to CMYK for exact colour" };
            add(Severity::Warning, pi, format!("{} object(s) use RGB colours ({how})", n(&rgb)), rgb);
        }
        if !lowres.is_empty() {
            add(Severity::Warning, pi, format!("{} bitmap(s) below 200 ppi at their printed size", n(&lowres)), lowres);
        }
        if !hair.is_empty() {
            add(Severity::Warning, pi, format!("{} object(s) have outlines thinner than 0.25 pt (may not print)", n(&hair)), hair);
        }
        if !ink.is_empty() {
            add(Severity::Warning, pi, format!("{} object(s) exceed 300% total ink", n(&ink)), ink);
        }
        if !short.is_empty() {
            let why = if o.bleed > 0.0 { "run off the page but stop short of the bleed" } else { "run off the page, and the document has no bleed" };
            add(Severity::Warning, pi, format!("{} object(s) {why}", n(&short)), short);
        }
        if !empty.is_empty() {
            add(Severity::Info, pi, format!("{} empty text object(s)", n(&empty)), empty);
        }
        if !offpage.is_empty() {
            add(Severity::Info, pi, format!("{} object(s) lie wholly off the page (they will not print)", n(&offpage)), offpage);
        }
        if !hidden.is_empty() {
            add(Severity::Info, pi, format!("{} object(s) on hidden layers (they will not print)", n(&hidden)), hidden);
        }
    }
    if spot_used.len() > 2 {
        let names: Vec<String> = spot_used.iter().map(|i| doc.ink(*i).map_or(format!("Spot {i}"), |x| x.name.clone())).collect();
        add(Severity::Info, 0, format!("{} spot inks (each is an extra plate): {}", names.len(), names.join(", ")), vec![]);
    }
    out.sort_by_key(|i| (i.severity, i.page));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Command, Engine, Stroke};

    #[test]
    fn preflight_finds_press_problems() {
        let mut e = Engine::new(Document::new(200.0, 200.0));
        let mut rgb = Shape::new(Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 }, Affine::translate((-5.0, 10.0)));
        rgb.fill = Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 });
        rgb.stroke = Some(Stroke::solid(Color::BLACK, 0.1));
        let mut heavy = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((100.0, 100.0)));
        heavy.fill = Fill::Solid(Color::cmyk(1.0, 1.0, 1.0, 1.0));
        heavy.stroke = None;
        let mut white = heavy.clone();
        white.fill = Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
        white.overprint_fill = true;
        for s in [rgb, heavy, white] {
            e.apply(Command::AddShape { page: 0, layer: 0, shape: s }).unwrap();
        }
        let o = PressOptions { bleed: 9.0, ..Default::default() };
        let issues = preflight(&e.doc, &o);
        let msgs: Vec<&str> = issues.iter().map(|i| i.message.as_str()).collect();
        assert_eq!(issues[0].severity, Severity::Error, "{msgs:?}");
        assert!(msgs[0].contains("overprint white"));
        for want in ["RGB", "0.25 pt", "300%", "stop short of the bleed"] {
            assert!(msgs.iter().any(|m| m.contains(want)), "{want}: {msgs:?}");
        }
    }

    #[test]
    fn pdfx4_structure() {
        // Stand-in profiles: only their headers are read.
        let fake = |class: &[u8; 4], space: &[u8; 4]| {
            let mut b = vec![0u8; 132];
            b[12..16].copy_from_slice(class);
            b[16..20].copy_from_slice(space);
            b
        };
        let x = PdfX { icc: fake(b"prtr", b"CMYK"), condition: "FOGRA39".into(), info: "Coated FOGRA39".into(), srgb: Some(fake(b"mntr", b"RGB ")) };
        let o = PressOptions { bleed: 8.5, marks: true, overprint_black: true, pdfx: Some(x), title: "Test".into(), ..Default::default() };
        let pdf = String::from_utf8_lossy(&crate::to_pdf_with(&curvexa_core::sample(), &o)).into_owned();
        assert!(pdf.starts_with("%PDF-1.6"));
        for need in ["/GTS_PDFX", "/OutputConditionIdentifier (FOGRA39)", "/DestOutputProfile", "/TrimBox", "/BleedBox", "pdfxid:GTS_PDFXVersion>PDF/X-4<", "/Trapped /False", "/ID", "/Separation /All", "/OP"] {
            assert!(pdf.contains(need), "missing {need}");
        }
        assert!(!pdf.contains(" rg\n") && !pdf.contains("/DeviceRGB\n/"), "no plain DeviceRGB colours");
    }

    #[test]
    fn traps_spread_the_lighter_ink() {
        let mut dark = Shape::new(Geometry::Rect { w: 100.0, h: 100.0, radius: 0.0 }, Affine::IDENTITY);
        dark.fill = Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let mut light = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((40.0, 40.0)));
        light.fill = Fill::Solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let mut pieces = vec![(0, dark), (0, light)];
        trap(&mut pieces, 0.25);
        assert_eq!(pieces.len(), 3);
        let t = &pieces[2].1;
        assert_eq!(t.stroke.as_ref().unwrap().color, Color::cmyk(0.0, 0.0, 1.0, 0.0), "yellow (lighter) spreads into black");
        assert!(t.overprint_line && t.fill == Fill::None && t.clip.len() == 1);
    }

    #[test]
    fn boxes_and_dates() {
        let o = PressOptions { bleed: 9.0, marks: true, ..Default::default() };
        let b = Boxes::new(100.0, 50.0, &o);
        assert_eq!(b.slug, 45.0);
        assert_eq!(b.trim(), Rect::new(45.0, 45.0, 145.0, 95.0));
        assert_eq!(b.bleed_box(), Rect::new(36.0, 36.0, 154.0, 104.0));
        let (y, m, d, ..) = now();
        assert!(y >= 2024 && (1..=12).contains(&m) && (1..=31).contains(&d));
        assert_eq!(condition_id("Coated FOGRA39 (ISO 12647-2:2004)"), "FOGRA39");
    }
}
