//! tracedraw-cdr: a clean-room reader for `.cdr` files.
//!
//! What we know about the format comes from public reverse-engineering notes
//! and from observing real files, never from any vendor's code.
//!
//! Two containers exist:
//! - **RIFF** (CDR versions 7 through version 13, and the inner stream of newer files):
//!   `RIFF <size> CDR<v>` followed by nested `LIST` chunks.
//! - **ZIP** (version 14 and later): a ZIP archive whose `content/riffData.cdr`
//!   holds the RIFF stream; large payloads live in `content/data/*.dat`
//!   and are referenced from the stream.
//!
//! The reader has three layers:
//! 1. [`container`]: detect the container, hand back the RIFF bytes.
//! 2. [`riff`]: walk the chunk tree without interpreting it.
//! 3. [`parse`]: turn chunks into a [`tracedraw_core::Document`] (best effort).
//!
//! The first two, with the embedded font and compound file readers, live
//! in the `tracedraw-cdr-format` crate, which knows no document model;
//! they are re-exported here under their old paths.
//!
//! Anything we do not understand is skipped with a logged warning, never a
//! failure: opening a file must always yield a document.
#![forbid(unsafe_code)]

pub mod artistic;
mod bitmap_effects;
mod blend_record;
pub mod check;
pub mod cmx;
pub mod container;
mod kept_blends;
mod kept_data;
mod kept_document;
mod kept_effects;
pub mod parse;
mod shadow_image;
pub mod spot;
mod text;
pub mod wl;
pub mod write;

use std::path::Path;
use std::sync::Arc;

pub use container::{Container, Version};
pub use parse::{parse_document, parse_document_with, ParseReport};
pub use tracedraw_cdr_format::raw::{self, RawTable};
pub use tracedraw_cdr_format::{eot, loda, ole, riff, Error, Result};

/// Files list a radial or square gradient's colours from its edge to its
/// centre (a sun drawn red in the middle stores yellow first); ours run
/// from the centre out. The same mirror turns either order into the
/// other.
pub(crate) fn mirror_centred_stops(f: &mut tracedraw_core::Fountain) {
    use tracedraw_core::FountainKind;
    if matches!(f.kind, FountainKind::Radial | FountainKind::Square) {
        for s in &mut f.stops {
            s.pos = 1.0 - s.pos;
        }
        f.stops.reverse();
    }
}

/// Curvexa's patch: how far from its centre a fill of versions before 17 reaches over a box of
/// half sizes `hw` and `hh`, as CorelDRAW 2018 opens them: a radial one to the farthest corner,
/// a square one (square on the page, turned by its angle) until it holds the whole box.
fn old_reach(kind: tracedraw_core::FountainKind, angle: f64, at: tracedraw_core::Point, hw: f64, hh: f64, cmx: bool) -> f64 {
    // Circles in CMX files reach as far wherever their centre is.
    if cmx && kind == tracedraw_core::FountainKind::Radial {
        return hw.hypot(hh);
    }
    let (s, c) = angle.to_radians().sin_cos();
    [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
        .iter()
        .map(|(x, y)| {
            let (x, y) = ((x - at.x) * hw, (y - at.y) * hh);
            if kind == tracedraw_core::FountainKind::Radial {
                x.hypot(y)
            } else {
                (x * c + y * s).abs().max((y * c - x * s).abs())
            }
        })
        .fold(1e-9, f64::max)
}

/// Curvexa's patch: the nodes that place a fill the way versions before 17 (and CMX files) do by
/// angle, centre and edge pad, over the object's box `b`. A line's run is measured in units
/// of the box, its bands square to it on the page; a cone starts opposite to its angle.
pub(crate) fn place_by_rule(f: &mut tracedraw_core::Fountain, angle: f64, b: tracedraw_core::Rect, cmx: bool) {
    use tracedraw_core::{FountainKind, Point};
    let (hw, hh) = ((b.width() / 2.0).max(1e-9), (b.height() / 2.0).max(1e-9));
    let (sin, cos) = angle.to_radians().sin_cos();
    let run = 1.0 - 2.0 * f.edge_pad;
    let o = f.offset;
    let (start, end, skew) = match f.kind {
        FountainKind::Linear => {
            let s = Point::new(o.x - run * cos, o.y - run * sin);
            let side = Point::new(s.x - run * sin * hh / hw, s.y + run * cos * hw / hh);
            (s, Point::new(o.x + run * cos, o.y + run * sin), side)
        }
        // Cones in CMX files start by the angle in units of the box, and go once round, clockwise.
        FountainKind::Conical if cmx => {
            f.once_round = true;
            let (x, y) = (-cos * hw, -sin * hh);
            (o, Point::new(o.x + x / hw, o.y + y / hh), Point::new(o.x + y / hw, o.y - x / hh))
        }
        FountainKind::Conical => (o, Point::new(o.x - cos / hw, o.y - sin / hh), Point::new(o.x - sin / hw, o.y + cos / hh)),
        FountainKind::Radial | FountainKind::Square => {
            let r = run * old_reach(f.kind, angle, o, hw, hh, cmx);
            (o, Point::new(o.x + r * cos / hw, o.y + r * sin / hh), Point::new(o.x - r * sin / hw, o.y + r * cos / hh))
        }
        _ => return,
    };
    if f.kind != FountainKind::Conical {
        f.edge_pad = 0.0;
    }
    f.handles = Some(tracedraw_core::style::FountainHandles { start, end, skew });
}

/// Curvexa's patch: circles, squares and cones a file keeps from being stretched with their object
/// (from version 17), over its box `b`. Files made from CMX ones hold axes of the box, which stand
/// for the fill the CMX rule places.
pub(crate) fn place_unstretched(f: &mut tracedraw_core::Fountain, b: tracedraw_core::Rect) {
    use tracedraw_core::FountainKind;
    let (Some(h), FountainKind::Radial | FountainKind::Square | FountainKind::Conical) = (f.handles, f.kind) else { return };
    let (x, y) = (h.end - h.start, h.skew - h.start);
    let on_page = |v: tracedraw_core::Vec2| tracedraw_core::Vec2::new(v.x * b.width(), v.y * b.height());
    let (px, py) = (on_page(x), on_page(y));
    if (px.hypot() - py.hypot()).abs() < 0.01 * px.hypot() && px.dot(py).abs() < 0.01 * px.hypot2() {
        return;
    }
    let turn = if f.kind == FountainKind::Conical { 180.0 } else { 0.0 };
    f.offset = h.start;
    f.edge_pad = if f.kind == FountainKind::Conical { 0.0 } else { (1.0 - x.hypot()) / 2.0 };
    let once = f.once_round;
    place_by_rule(f, x.y.atan2(x.x).to_degrees() + turn, b, true);
    f.once_round = once;
}

/// Curvexa's patch: the other way round, the angle, centre, edge pad and stops that show the fill
/// its nodes place over `b` in versions before 17 and CMX files. Those hold no stretched or
/// slanted circles, squares and cones: these come out even.
pub fn by_rule(f: &tracedraw_core::Fountain, b: tracedraw_core::Rect, cmx: bool) -> tracedraw_core::Fountain {
    use tracedraw_core::{style::Stop, FountainKind};
    let Some(h) = f.handles else { return f.clone() };
    let mut out = f.to_plain(64);
    out.handles = None;
    out.edge_pad = 0.0;
    let (hw, hh) = ((b.width() / 2.0).max(1e-9), (b.height() / 2.0).max(1e-9));
    let (e, k) = (h.end - h.start, h.skew - h.start);
    // The part of the fill's run, from `from` to `to`, that the plain fill's own run shows.
    let mut show = |from: f64, to: f64| {
        let all = out.clone();
        let mut stops = vec![Stop::new(0.0, all.color_at(from))];
        stops.extend(all.stops.iter().map(|s| Stop { pos: (s.pos - from) / (to - from), ..*s }).filter(|s| s.pos > 0.001 && s.pos < 0.999));
        stops.push(Stop::new(1.0, all.color_at(to)));
        out.stops = stops;
    };
    match f.kind {
        FountainKind::Linear => {
            let det = e.x * k.y - e.y * k.x;
            if det.abs() < 1e-12 {
                return out;
            }
            let (gx, gy) = (k.y / det, -k.x / det);
            // How the colours run on the page, and how far over the plain fill's half run.
            let (px, py) = (gx / hw, gy / hh);
            let angle = (py / hh).atan2(px / hw);
            let steep = px * hw * angle.cos() + py * hh * angle.sin();
            let middle = -gx * h.start.x - gy * h.start.y;
            let run = 0.5 / steep;
            if (middle - 0.5).abs() < 1e-3 && run < 1.005 {
                out.edge_pad = ((1.0 - run) / 2.0).max(0.0);
            } else {
                show(middle - steep, middle + steep);
            }
            out.angle = angle.to_degrees();
            // Counted in `middle`: a line's own centre means nothing.
            out.offset = tracedraw_core::Point::ZERO;
        }
        FountainKind::Radial | FountainKind::Conical | FountainKind::Square => {
            if cmx && f.kind == FountainKind::Conical {
                // Once round and clockwise: there and back is the run and its mirror image.
                if !out.once_round {
                    let back: Vec<Stop> = out.stops.iter().rev().skip(1).map(|s| Stop { pos: 1.0 - s.pos / 2.0, ..*s }).collect();
                    out.stops.iter_mut().for_each(|s| s.pos /= 2.0);
                    out.stops.extend(back);
                } else if (e.x * k.y - e.y * k.x) > 0.0 {
                    out.stops.reverse();
                    out.stops.iter_mut().for_each(|s| s.pos = 1.0 - s.pos);
                }
                (out.offset, out.angle) = (h.start, e.y.atan2(e.x).to_degrees() + 180.0);
                return out;
            }
            let turned = (e.y * hh).atan2(e.x * hw).to_degrees();
            let r = (e.x * hw).hypot(e.y * hh);
            let angle = match f.kind {
                FountainKind::Conical => turned + 180.0,
                FountainKind::Square => turned,
                _ => 0.0,
            };
            if f.kind != FountainKind::Conical {
                let part = r / old_reach(f.kind, angle, h.start, hw, hh, cmx);
                if (0.02..=1.001).contains(&part) {
                    out.edge_pad = ((1.0 - part) / 2.0).max(0.0);
                } else if part > 1.0 {
                    show(0.0, 1.0 / part);
                }
            }
            out.offset = h.start;
            out.angle = angle;
        }
        _ => {}
    }
    out
}

/// Files measure a fountain fill's angle from its object's own x axis:
/// the fill turns with the object (#1257); ours is an angle on the page.
/// Turn `f` by `sign` times the angle the object's matrix `t` turns its x
/// axis by (1 reading, -1 writing). The matrix's stretch and skew leave
/// the angle as it is, as does a mirror (only where the x axis goes
/// counts). A matrix that does not turn the x axis changes nothing.
pub(crate) fn turn_fountain(
    f: &mut tracedraw_core::Fountain,
    t: tracedraw_core::Affine,
    sign: f64,
) {
    let [a, b, ..] = t.as_coeffs();
    let unturned = a > 0.0 && b.abs() <= 1e-12 * a;
    if !(a.is_finite() && b.is_finite()) || unturned || a.hypot(b) < 1e-12 {
        return;
    }
    let turned = f.angle + sign * b.atan2(a).to_degrees();
    if !turned.is_finite() {
        return;
    }
    // Kept within (-180, 180].
    let mut angle = turned.rem_euclid(360.0);
    if angle > 180.0 {
        angle -= 360.0;
    }
    f.angle = angle;
}

/// Read a `.cdr` file into a document. The report lists what was skipped.
pub fn open(path: impl AsRef<Path>) -> Result<(tracedraw_core::Document, ParseReport)> {
    let bytes = std::fs::read(path.as_ref())?;
    let title = path
        .as_ref()
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string();
    open_bytes(&bytes, &title)
}

/// Same as [`open`], from memory. CMX exchange files (RIFF form `CMX1`)
/// are read as well, by [`cmx::open_bytes`].
pub fn open_bytes(bytes: &[u8], title: &str) -> Result<(tracedraw_core::Document, ParseReport)> {
    open_bytes_keeping(bytes, title).map(|(doc, report, _)| (doc, report))
}

/// [`open_bytes`] for a file refused as damaged ([`Error::Damaged`]),
/// opened anyway at the user's word (#4332): the damaged streams give
/// what could be read, the report's warnings name them and the objects
/// that could not be read from them are counted as skipped.
pub fn open_bytes_damaged(
    bytes: &[u8],
    title: &str,
) -> Result<(tracedraw_core::Document, ParseReport)> {
    let (read, damaged) = container::accept_damaged(|| open_bytes(bytes, title));
    let (doc, mut report) = read?;
    for d in damaged {
        report
            .warnings
            .push(format!("damaged stream read as far as it goes: {d}"));
    }
    Ok((doc, report))
}

/// Tell the reader how much RAM is free, so it can sample large pictures
/// and raise the inflate ceiling before it starts. Call this before
/// [`open_bytes`]. `free` of 0 means unknown (a 2 GiB desktop is assumed).
pub fn set_open_ram(free: u64) {
    parse::set_free_ram(free);
    let cap = if free >= 1 << 30 {
        (free / 4 * 3).clamp(1 << 30, 6 << 30)
    } else {
        1 << 30
    };
    riff::set_inflate_total_cap(cap);
}

/// [`open_bytes`] that also hands back the records the reader left
/// uninterpreted (the chunks and `loda` arguments it does not read),
/// keyed by object, as bytes shared with the file's streams. Empty for
/// CMX and `WL` files. The writer does not use it yet; it is what a
/// later save will put back untouched.
pub fn open_bytes_keeping(
    bytes: &[u8],
    title: &str,
) -> Result<(tracedraw_core::Document, ParseReport, RawTable)> {
    if cmx::is_cmx(bytes) {
        return cmx::open_bytes(bytes, title).map(|(d, r)| (d, r, RawTable::default()));
    }
    if wl::is_wl(bytes) {
        return wl::open_bytes(bytes, title).map(|(d, r)| (d, r, RawTable::default()));
    }
    let container = container::detect(bytes)?;
    let riff = Arc::new(container::riff_stream(bytes, &container)?);
    let externals = container::external_streams(bytes, &container);
    let root = riff::parse_with_externals(&riff, externals, container.version.0)?;
    let cmyk_profile = container::cmyk_profile(bytes, &container);
    // Blends TraceDraw saved as groups open live again (#986).
    let kept = container::own_member(
        bytes,
        &container,
        kept_blends::MEMBER,
        kept_blends::MAX_MEMBER,
    )
    .map(|b| kept_blends::decode(&b))
    .unwrap_or_default();
    // Objects TraceDraw saved as what their effects and shadows draw open
    // live again too (#1031).
    let kept_effects = container::own_member(
        bytes,
        &container,
        kept_effects::MEMBER,
        kept_effects::MAX_MEMBER,
    )
    .map(|b| kept_effects::decode(&b))
    .unwrap_or_default();
    // Object data, a clone's link to its master among it (#2879).
    let kept_data =
        container::own_member(bytes, &container, kept_data::MEMBER, kept_data::MAX_MEMBER)
            .map(|b| kept_data::decode(&b))
            .unwrap_or_default();
    let mut doc_report = parse::parse_document_kept_data(
        &root,
        &riff,
        container.version,
        cmyk_profile.as_ref().map(|p| p.data.as_slice()),
        (&kept, &kept_effects),
        &kept_data,
    );
    doc_report.0.title = title.to_string();
    doc_report.0.palette = container::document_palette(bytes, &container)
        .into_iter()
        .map(|(_, c)| c)
        .collect();
    // Spot library colours take what the file's page preview shows; a
    // version 3 file's thumbnail (`imhd`, a `.bmp` of the drawing) serves
    // the same way.
    if !doc_report.0.inks.is_empty() {
        let thumbnail = || {
            let mut found = None;
            root.root.walk(&mut |c, _| {
                if c.is(b"imhd") && found.is_none() {
                    found = Some(c.clone());
                }
            });
            let c = found?;
            let mut p = spot::Preview::decode(root.data(&riff, &c))?;
            p.covers_drawing = true;
            Some(p)
        };
        // RIFF files from version 4 to 13 carry a `DISP` picture of the
        // drawing fitted into a square.
        let disp = || {
            let mut found = None;
            root.root.walk(&mut |c, _| {
                if c.is(b"DISP") && found.is_none() {
                    found = Some(c.clone());
                }
            });
            spot::Preview::from_disp(root.data(&riff, &found?))
        };
        let preview = if container.version.0 < 4 {
            thumbnail()
        } else {
            container::page_preview(bytes, &container).or_else(disp)
        };
        if let Some(preview) = preview {
            let n = spot::colours_from_preview(&mut doc_report.0, &preview);
            if n > 0 {
                doc_report.1.warn(format!(
                    "{n} spot colour(s) take their look from the file's preview"
                ));
            }
        }
    }
    // The palette, inks and styles TraceDraw keeps in a member of its
    // own, where the file gives none (after the spot inks the file
    // names take their look from its preview).
    if let Some(k) = container::own_member(
        bytes,
        &container,
        kept_document::MEMBER,
        kept_document::MAX_MEMBER,
    )
    .and_then(|b| kept_document::decode(&b))
    {
        kept_document::restore(&mut doc_report.0, k);
    }
    let (fonts, notes) = container::embedded_fonts(bytes, &container);
    doc_report.0.fonts = fonts;
    doc_report.0.cmyk_profile = cmyk_profile;
    // An RGB document stays one (#3425).
    if let Some(mode) = container::primary_color_mode(bytes, &container) {
        doc_report.0.metadata.primary_color_mode = mode;
    }
    // Author, subject, keywords, copyright, notes and rating (#3411).
    if let Some(info) = container::document_info(bytes, &container) {
        let md = &mut doc_report.0.metadata;
        for (field, value) in [
            (&mut md.author, info.author),
            (&mut md.subject, info.subject),
            (&mut md.keywords, info.keywords),
            (&mut md.copyright, info.copyright),
            (&mut md.notes, info.notes),
        ] {
            if !value.is_empty() {
                *field = value;
            }
        }
        if info.rating > 0 {
            md.rating = info.rating;
        }
    }
    for n in notes {
        doc_report.1.warn(n);
    }
    // What the reader left, by object: the records a later save can put
    // back. The version the report settled on reads the argument tables.
    let version = doc_report.1.version.unwrap_or(container.version).0;
    let kept = raw::collect(&root, riff, version, &parse::known());
    doc_report.1.unknown = kept.summary();
    Ok((doc_report.0, doc_report.1, kept))
}
