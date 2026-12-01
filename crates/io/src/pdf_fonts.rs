//! Real text in PDF exports: each text object's glyphs written with the font they were
//! laid out in, embedded as a subset (only the glyphs used) with a map back to Unicode,
//! so the PDF can be searched and copied from and stays small. The text is either an
//! invisible layer over the outlines (the default) or the visible text itself.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::text::{fontdb, ttf_parser};
use curvexa_core::{Fill, Shape};
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, TextRenderingMode, UnicodeCmap};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Ref, Str};
use std::collections::{BTreeMap, HashMap};

struct FontUse {
    face: fontdb::ID,
    remap: subsetter::GlyphRemapper,
    /// New glyph id -> the text it stands for.
    unicode: BTreeMap<u16, String>,
    /// Type0 font, CID font, descriptor, font file, ToUnicode map.
    refs: [Ref; 5],
    resource: String,
}

/// The fonts a PDF uses, gathered page by page and written at the end.
#[derive(Default)]
pub struct PdfFonts {
    fonts: Vec<FontUse>,
    /// Faces already looked at: the font's index, or None when it may not be embedded.
    by_face: HashMap<fontdb::ID, Option<usize>>,
}

/// Whether a face may be embedded (its licence allows it) and has outlines the PDF can hold.
fn embeddable(face: fontdb::ID) -> bool {
    curvexa_core::text::fonts()
        .with_face_data(face, |data, index| {
            let Ok(f) = ttf_parser::Face::parse(data, index) else { return false };
            let licensed = !matches!(f.permissions(), Some(ttf_parser::Permissions::Restricted));
            licensed && (f.tables().glyf.is_some() || f.tables().cff.is_some())
        })
        .unwrap_or(false)
}

/// Text objects whose visible text can be real PDF text: solid fill, no outline, no effects.
pub fn plain_text(s: &Shape) -> bool {
    let Some((runs, ..)) = s.geometry.text_runs() else { return false };
    matches!(s.fill, Fill::Solid(_))
        && s.stroke.is_none()
        && s.opacity >= 1.0
        && s.fade.is_none()
        && s.mask.is_none()
        && s.shadow.is_none()
        && s.lens.is_none()
        && s.blend.is_normal()
        && runs.iter().all(|r| !r.underline && !r.strike && r.color.is_none())
        && {
            // Every glyph's font must be embeddable, or letters would go missing.
            let Some((runs, font, size, align, para)) = s.geometry.text_runs() else { return false };
            let glyphs = curvexa_core::text::glyphs_para(&runs, font, size, para.line_height(size), align, &para);
            let mut faces: Vec<fontdb::ID> = glyphs.iter().map(|g| g.face).collect();
            faces.dedup();
            !glyphs.is_empty() && faces.into_iter().all(embeddable)
        }
}

impl PdfFonts {
    fn font(&mut self, face: fontdb::ID, alloc: &mut dyn FnMut() -> Ref) -> Option<usize> {
        if let Some(i) = self.by_face.get(&face) {
            return *i;
        }
        let i = embeddable(face).then(|| {
            self.fonts.push(FontUse {
                face,
                remap: subsetter::GlyphRemapper::new(),
                unicode: BTreeMap::new(),
                refs: [alloc(), alloc(), alloc(), alloc(), alloc()],
                resource: format!("Fn{}", self.fonts.len()),
            });
            self.fonts.len() - 1
        });
        self.by_face.insert(face, i);
        i
    }

    /// Writes text object `s` (page space) as PDF text into `c`: invisible over its outlines,
    /// or, when `visible`, drawn in its fill colour (already set by the caller). Returns the
    /// font resources used, and false when some glyph's font could not be embedded.
    pub fn write_text(&mut self, c: &mut Content, s: &Shape, visible: bool, alloc: &mut dyn FnMut() -> Ref) -> (Vec<(String, Ref)>, bool) {
        let Some((runs, font, size, align, para)) = s.geometry.text_runs() else { return (vec![], true) };
        let glyphs = curvexa_core::text::glyphs_para(&runs, font, size, para.line_height(size), align, &para);
        let mut used: Vec<(String, Ref)> = vec![];
        let mut complete = true;
        c.save_state();
        c.begin_text();
        c.set_text_rendering_mode(if visible { TextRenderingMode::Fill } else { TextRenderingMode::Invisible });
        let mut current: Option<usize> = None;
        for g in &glyphs {
            let Some(i) = self.font(g.face, alloc) else {
                complete = false;
                continue;
            };
            let f = &mut self.fonts[i];
            if current != Some(i) {
                c.set_font(Name(f.resource.as_bytes()), 1.0);
                current = Some(i);
                if !used.iter().any(|u| u.0 == f.resource) {
                    used.push((f.resource.clone(), f.refs[0]));
                }
            }
            let cid = f.remap.remap(g.glyph);
            if !g.text.is_empty() {
                f.unicode.entry(cid).or_insert_with(|| g.text.clone());
            }
            // Font units (one em = units_per_em) to page space; with font size 1, text space is in ems.
            let m = s.transform * g.transform * kurbo::Affine::scale(g.units_per_em as f64);
            c.set_text_matrix(m.as_coeffs().map(|v| v as f32));
            c.show(Str(&cid.to_be_bytes()));
        }
        c.end_text();
        c.restore_state();
        (used, complete)
    }

    /// Writes every font used: subset, embedded, with widths and a Unicode map.
    pub fn finish(self, pdf: &mut Pdf) {
        let db = curvexa_core::text::fonts();
        for f in self.fonts {
            let [type0, cid, desc, file, cmap] = f.refs;
            let written = db.with_face_data(f.face, |data, index| {
                let face = ttf_parser::Face::parse(data, index).ok()?;
                let sub = subsetter::subset(data, index, &f.remap).ok()?;
                let cff = face.tables().cff.is_some();
                let upem = face.units_per_em() as f32;
                let k = 1000.0 / upem;
                let family = db.face(f.face).map_or_else(|| "Font".to_string(), |i| i.post_script_name.clone());
                // Subset fonts are named with a six-letter tag.
                let tag: String = (0..6).map(|n| (b'A' + ((f.face_hash() >> (n * 4)) % 26) as u8) as char).collect();
                let name = format!("{tag}+{}", family.replace(' ', ""));

                pdf.type0_font(type0).base_font(Name(name.as_bytes())).encoding_predefined(Name(b"Identity-H")).descendant_font(cid).to_unicode(cmap);
                let mut cf = pdf.cid_font(cid);
                cf.subtype(if cff { CidFontType::Type0 } else { CidFontType::Type2 });
                cf.base_font(Name(name.as_bytes()));
                cf.system_info(SystemInfo { registry: Str(b"Adobe"), ordering: Str(b"Identity"), supplement: 0 });
                cf.font_descriptor(desc);
                cf.default_width(0.0);
                if !cff {
                    cf.cid_to_gid_map_predefined(Name(b"Identity"));
                }
                // Advance widths, by new glyph id (the subset numbers glyphs from 0 in order).
                let widths: Vec<f32> = f.remap.remapped_gids().map(|old| face.glyph_hor_advance(ttf_parser::GlyphId(old)).unwrap_or(0) as f32 * k).collect();
                cf.widths().consecutive(0, widths);
                cf.finish();

                let bb = face.global_bounding_box();
                let mut fd = pdf.font_descriptor(desc);
                fd.name(Name(name.as_bytes()))
                    .flags(FontFlags::SYMBOLIC)
                    .bbox(pdf_writer::Rect::new(bb.x_min as f32 * k, bb.y_min as f32 * k, bb.x_max as f32 * k, bb.y_max as f32 * k))
                    .italic_angle(face.italic_angle())
                    .ascent(face.ascender() as f32 * k)
                    .descent(face.descender() as f32 * k)
                    .cap_height(face.capital_height().unwrap_or(face.ascender()) as f32 * k)
                    .stem_v(80.0);
                if cff { fd.font_file3(file) } else { fd.font_file2(file) };
                fd.finish();

                let packed = miniz(&sub);
                let mut st = pdf.stream(file, &packed);
                st.filter(Filter::FlateDecode);
                if cff {
                    st.pair(Name(b"Subtype"), Name(b"OpenType"));
                }
                st.finish();

                let mut map = UnicodeCmap::new(Name(b"Curvexa-UCS"), SystemInfo { registry: Str(b"Adobe"), ordering: Str(b"UCS"), supplement: 0 });
                for (g, t) in &f.unicode {
                    map.pair_with_multiple(*g, t.chars());
                }
                pdf.stream(cmap, &map.finish().into_vec());
                Some(())
            });
            debug_assert!(written.flatten().is_some(), "font {:?} could not be written", f.face);
        }
    }
}

impl FontUse {
    /// A stable number from the face and its glyphs, for the subset tag.
    fn face_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", self.face).hash(&mut h);
        self.remap.remapped_gids().for_each(|g| g.hash(&mut h));
        Hasher::finish(&h)
    }
}

fn miniz(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(data).expect("in memory");
    z.finish().expect("in memory")
}
