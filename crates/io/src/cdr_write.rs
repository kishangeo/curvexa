//! CorelDRAW export (.cdr, versions 7 to 27) through TraceDraw's writer
//! (tracedraw-cdr, MIT OR Apache-2.0): the Curvexa model turned into
//! TraceDraw's, the reverse of [`crate::cdr`].
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! Rectangles, ellipses, curves, text, bitmaps, groups and PowerClips stay
//! editable objects with solid or fountain fills. Live effects (blend,
//! contour, envelope, distort, extrude, artistic media) and pattern, texture
//! and mesh fills go out as the pieces they draw.

use curvexa_core::text::{Align, Script, TextSpan};
use curvexa_core::{Cap, Color, Document, Fill, Geometry, Join, Shape};
use kurbo::{Affine, BezPath, PathEl};
use tracedraw_core as td;

const MM: f64 = 72.0 / 25.4;

/// What the export could not keep as editable CorelDRAW objects.
#[derive(Debug, Default)]
pub struct Report {
    pub approximations: std::collections::BTreeMap<&'static str, usize>,
}

impl Report {
    fn note(&mut self, what: &'static str) {
        *self.approximations.entry(what).or_default() += 1;
    }

    pub fn summary(&self) -> String {
        let mut s = String::from("CDR export");
        for (what, n) in &self.approximations {
            s.push_str(&format!("; {n} {what}"));
        }
        s
    }
}

/// Default for saving: CorelDRAW X4 (v14) and later open it.
pub const DEFAULT_VERSION: u16 = 14;

/// The document as a .cdr of `version` (see [`versions`]; 14 opens in CorelDRAW X4 and later).
pub fn export(doc: &Document, version: u16) -> (Vec<u8>, Report) {
    let mut report = Report::default();
    let td_doc = to_tracedraw(doc, version, &mut report);
    let how = tracedraw_cdr::write::Previews { paragraph_frames: true, ..Default::default() };
    (tracedraw_cdr::write::document_to_cdr_version_with(&td_doc, version, &how), report)
}

/// The versions offered: TraceDraw writes 7 to 27, but CorelDRAW 2018 closed
/// opening its version 7 to 12 files, while 13 to 20 open there (21 and later
/// are newer than that program and untested).
pub fn versions() -> std::ops::RangeInclusive<u16> {
    13..=*tracedraw_cdr::write::versions().end()
}

struct Ctx<'a> {
    ids: &'a mut td::id::IdSource,
    report: &'a mut Report,
    /// The version written: before 17 circles, squares and cones of fountain fills cannot be
    /// stretched, and before 16 letters cannot have an outline.
    version: u16,
    /// From the space the object being written is in to the page (millimetres, Y up).
    world: Affine,
}

impl Ctx<'_> {
    fn new_shape(&mut self, kind: td::ShapeKind) -> td::Shape {
        let mut s = td::Shape::new(self.ids.shape(), kind);
        (s.fill, s.stroke) = (td::Fill::None, None);
        s
    }
}

/// The metafile player TraceDraw's reader calls for pictures it holds as
/// Windows metafiles (OLE objects' cached pictures, barcodes): Curvexa's own
/// EMF/WMF reader, its objects handed back in TraceDraw's millimetres, Y up.
fn play_metafile(bytes: &[u8], ids: &mut td::id::IdSource) -> Option<(Vec<td::Shape>, td::Size)> {
    let (doc, _) = crate::emf::import(bytes).ok()?;
    let page = doc.pages.first()?;
    let to_td = Affine::new([1.0 / MM, 0.0, 0.0, -1.0 / MM, 0.0, page.height / MM]);
    let mut report = Report::default();
    let mut cx = Ctx { ids, report: &mut report, version: u16::MAX, world: Affine::IDENTITY };
    let shapes: Vec<td::Shape> = page.layers.iter().flat_map(|l| &l.shapes).flat_map(|s| convert(s, to_td, &mut cx)).collect();
    // emf::import pads the page by 4 pt past the drawing; the picture's frame is without it.
    (!shapes.is_empty()).then(|| (shapes, td::Size::new((page.width - 4.0).max(1.0) / MM, (page.height - 4.0).max(1.0) / MM)))
}

/// Lets the CorelDRAW reader draw embedded metafiles (once per process).
pub fn register_metafile_player() {
    td::document::metafile::set(play_metafile);
}

pub fn to_tracedraw(doc: &Document, version: u16, report: &mut Report) -> td::Document {
    let first = &doc.pages[0];
    let mut out = td::Document::new("Curvexa", td::Size::new(first.width / MM, first.height / MM));
    let mut ids = out.ids().clone();
    let template = out.pages[0].clone();
    out.pages.clear();
    for page in &doc.pages {
        let mut page = page.clone();
        for _ in 0..crate::lenses_to_groups(&mut page) {
            report.note("lenses written as what they show");
        }
        // Page points, Y down -> millimetres, Y up from the bottom-left.
        let to_td = Affine::new([1.0 / MM, 0.0, 0.0, -1.0 / MM, 0.0, page.height / MM]);
        let mut p = template.clone();
        (p.id, p.name, p.size) = (ids.page(), format!("Page {}", out.pages.len() + 1), td::Size::new(page.width / MM, page.height / MM));
        p.layers = page
            .layers
            .iter()
            .map(|l| {
                let mut layer = td::document::Layer::new(ids.layer(), l.name.clone());
                (layer.visible, layer.locked) = (l.visible, l.locked);
                let mut cx = Ctx { ids: &mut ids, report: &mut *report, version, world: Affine::IDENTITY };
                layer.shapes = l.shapes.iter().flat_map(|s| convert(s, to_td, &mut cx)).collect();
                layer
            })
            .collect();
        out.pages.push(p);
    }
    out.set_ids(ids);
    out.inks = doc.inks.iter().map(|i| td::document::Ink { id: i.id, name: i.name.clone(), cmyk: i.cmyk.map(|v| v as f32) }).collect();
    out
}

fn color(c: Color) -> td::Color {
    match c {
        Color::Rgb { r, g, b } => td::Color::Rgb { r: r as f32, g: g as f32, b: b as f32 },
        Color::Cmyk { c, m, y, k } => td::Color::Cmyk { c: c as f32, m: m as f32, y: y as f32, k: k as f32 },
        Color::Spot { ink, tint, c, m, y, k } => td::Color::Spot { ink, tint: tint as f32, c: c as f32, m: m as f32, y: y as f32, k: k as f32 },
    }
}

/// The fill of an object filling `b`, or None when it can only go out as pieces.
pub(crate) fn fill(f: &Fill, b: kurbo::Rect) -> Option<td::Fill> {
    use curvexa_core::fountain::{Fountain, Kind, Stop};
    Some(match f {
        Fill::None => td::Fill::None,
        Fill::Solid(c) => td::Fill::Solid(color(*c)),
        Fill::Linear { start, end, angle } => return fill(&Fill::Fountain(Box::new(Fountain::two(Kind::Linear, *start, *end, *angle))), b),
        Fill::Fountain(fo) => {
            // The pad goes into the line's ends, or for the others into the colours.
            let pad = fo.edge_pad.clamp(0.0, 0.49);
            let [mut ux, mut uy, vx, vy, mut ox, mut oy] = fo.frame_in(b);
            let mut stops = fo.stops.clone();
            if pad > 0.0 && fo.kind == Kind::Linear {
                (ox, oy) = (ox + pad * ux, oy + pad * uy);
                (ux, uy) = (ux * (1.0 - 2.0 * pad), uy * (1.0 - 2.0 * pad));
            } else if pad > 0.0 && stops.len() > 1 {
                stops = fo.padded_stops();
                stops.insert(0, Stop { pos: 0.0, ..stops[0] });
                stops.push(Stop { pos: 1.0, ..stops[stops.len() - 1] });
            }
            // Y up there: the start, the end and the side.
            let at = |x: f64, y: f64| td::Point::new(x, -y);
            td::Fill::Fountain(td::style::Fountain {
            kind: match fo.kind {
                Kind::Linear => td::FountainKind::Linear,
                Kind::Radial => td::FountainKind::Radial,
                Kind::Conical => td::FountainKind::Conical,
                Kind::Square => td::FountainKind::Square,
            },
            stops: stops.iter().map(|s| td::style::Stop::new(s.pos, color(s.color))).collect(),
            angle: fo.angle,
            offset: td::Point::new(fo.offset[0], -fo.offset[1]),
            handles: Some(td::style::FountainHandles { start: at(ox, oy), end: at(ox + ux, oy + uy), skew: at(ox + vx, oy + vy) }),
            once_round: fo.full_turn && fo.kind == Kind::Conical,
            blend_direction: match fo.hue {
                curvexa_core::blend::Hue::Clockwise => td::style::ColorBlend::Clockwise,
                curvexa_core::blend::Hue::CounterClockwise => td::style::ColorBlend::CounterClockwise,
                _ => td::style::ColorBlend::Direct,
            },
            ..Default::default()
            })
        }
        Fill::Pattern(_) | Fill::Texture(_) | Fill::Mesh(_) => return None,
    })
}

pub(crate) fn merge_mode(b: curvexa_core::Blend) -> td::live::MergeMode {
    use curvexa_core::Blend as B;
    use td::live::MergeMode as M;
    match b {
        B::Multiply => M::Multiply,
        B::Screen => M::Screen,
        B::Overlay => M::Overlay,
        B::Darken => M::IfDarker,
        B::Lighten => M::IfLighter,
        B::ColorDodge => M::ColorDodge,
        B::ColorBurn => M::ColorBurn,
        B::HardLight => M::HardLight,
        B::SoftLight => M::SoftLight,
        B::Difference => M::Difference,
        B::Exclusion => M::Exclusion,
        B::Hue => M::Hue,
        B::Saturation => M::Saturation,
        B::Color => M::Color,
        B::Luminosity => M::Lightness,
        B::Add => M::Add,
        B::Subtract => M::Subtract,
        B::Texturize => M::Texturize,
        _ => M::Normal,
    }
}

/// Opacity, blend mode, outline, shadow and fill rule carried over to `t`.
/// Outline widths are page points, so they don't scale with the object.
fn style(s: &Shape, t: &mut td::Shape, cx: &mut Ctx) {
    // The writer turns opacity into CorelDRAW's uniform transparency (not
    // kept in versions 13 to 15); a blend mode rides on a fully opaque mask.
    t.opacity = s.opacity;
    let bbox = s.bbox();
    let grey = |v: f64| Color::Rgb { r: v, g: v, b: v };
    let mask = match (&s.mask, s.fade) {
        (Some(m), _) => fill(m, bbox).unwrap_or_else(|| {
            cx.report.note("pattern and texture transparency left out");
            td::Fill::None
        }),
        (None, Some(f)) => fill(&Fill::Fountain(Box::new(f.fountain(bbox))), bbox).unwrap_or_default(),
        _ => td::Fill::None,
    };
    if !s.blend.is_normal() || !matches!(mask, td::Fill::None) {
        let mask = if matches!(mask, td::Fill::None) { td::Fill::Solid(color(grey(1.0))) } else { mask };
        t.effects.push(td::live::Effect::Transparency { mask, merge: merge_mode(s.blend), target: 2 });
    }
    t.fill_rule = if s.even_odd { td::shaping::FillRule::EvenOdd } else { td::shaping::FillRule::NonZero };
    t.stroke = s.stroke.as_ref().map(|st| {
        if st.start_arrow.is_some() || st.end_arrow.is_some() {
            cx.report.note("arrowheads written as the standard arrow");
        }
        let head = |a: &Option<curvexa_core::Arrow>| if a.is_some() { td::Arrowhead::Arrow } else { td::Arrowhead::None };
        td::Stroke {
            color: color(st.color),
            width: st.width / MM,
            dash: st.dash.clone(),
            cap: match st.cap {
                Cap::Butt => td::LineCap::Butt,
                Cap::Round => td::LineCap::Round,
                Cap::Square => td::LineCap::Square,
            },
            join: match st.join {
                Join::Miter => td::LineJoin::Miter,
                Join::Round => td::LineJoin::Round,
                Join::Bevel => td::LineJoin::Bevel,
            },
            scale_with_object: st.scale,
            behind_fill: st.behind,
            stretch: st.nib.map_or(1.0, |n| n.0),
            nib_angle: st.nib.map_or(0.0, |n| -n.1),
            start_arrow: head(&st.start_arrow),
            end_arrow: head(&st.end_arrow),
            ..Default::default()
        }
    });
    // CorelDRAW goes by the letters' own outline, which is none unless it is given.
    if let td::ShapeKind::Text { spans, .. } = &mut t.kind {
        spans.iter_mut().for_each(|sp| sp.outline = t.stroke.clone());
    }
    // Offsets are page points, Y down -> millimetres, Y up.
    t.shadow = s.shadow.as_ref().map(|sh| td::Shadow {
        offset: td::Vec2::new(sh.dx / MM, -sh.dy / MM),
        blur: sh.blur / MM,
        color: color(sh.color),
        opacity: sh.opacity,
        merge: merge_mode(sh.blend),
        ..Default::default()
    });
}

fn png_size(png: &[u8]) -> (u32, u32) {
    let be = |i: usize| png.get(i..i + 4).map_or(1, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    (be(16), be(20))
}

/// `to_td` maps this shape's parent space (Curvexa) to its parent space in
/// TraceDraw. Returns one shape, or several when it goes out as pieces.
fn convert(s: &Shape, to_td: Affine, cx: &mut Ctx) -> Vec<td::Shape> {
    // CorelDRAW takes a group's or PowerClip's transparency from the objects in it.
    if matches!(s.geometry, Geometry::Group(_) | Geometry::Clip { .. }) && (s.opacity < 1.0 || !s.blend.is_normal() || s.fade.is_some() || s.mask.is_some()) {
        if s.together {
            cx.report.note("groups with transparency as one object written with it on each piece");
        }
        let mut look = Shape { geometry: Geometry::Group(vec![]), transform: Affine::IDENTITY, clip: vec![], ..s.clone() };
        let mut plain = s.clone();
        (plain.opacity, plain.blend, plain.fade, plain.mask) = (1.0, Default::default(), None, None);
        let mask = look.mask.take();
        let hand = |k: &mut Shape| {
            *k = look.adopt(k);
            k.mask = k.mask.take().or_else(|| mask.clone());
        };
        match &mut plain.geometry {
            Geometry::Group(kids) => kids.iter_mut().for_each(hand),
            Geometry::Clip { frame, contents } => std::iter::once(frame.as_mut()).chain(contents).for_each(hand),
            _ => {}
        }
        return convert(&plain, to_td, cx);
    }
    if s.lens.is_some() {
        cx.report.note("lenses written as plain objects");
    }
    if let (Fill::Fountain(f), true) = (&s.fill, cx.version < 17) {
        use curvexa_core::fountain::Kind;
        if f.kind != Kind::Linear && (!f.even(s.bbox()) || (f.kind == Kind::Conical && f.full_turn)) {
            cx.report.note("stretched fountain fills and cones once round written as bitmaps (versions from X7 keep them)");
            return pieces(s, to_td, cx);
        }
    }
    let Some(f) = fill(&s.fill, s.bbox()) else {
        cx.report.note("pattern, texture and mesh fills written as their pieces");
        return pieces(s, to_td, cx);
    };
    if let Some((kind, k)) = framed_text(s, cx.world * to_td * s.transform, cx.version) {
        let mut t = cx.new_shape(kind);
        t.transform = to_td * s.transform * Affine::FLIP_Y * Affine::scale(1.0 / k);
        t.fill = f;
        style(s, &mut t, cx);
        return vec![t];
    }
    // CorelDRAW has these letter settings for whole paragraphs only, or not at all: the look counts.
    let odd_letters = matches!(&s.geometry, Geometry::Text { spans, .. } if spans.iter().any(|sp| sp.hscale != 0.0 || sp.overline));
    let spread = matches!(&s.geometry, Geometry::Text { spans, .. } if spread(spans));
    // Paragraph text goes out as text with its line breaks (newer CorelDRAWs hang on the frames TraceDraw writes);
    // settings that place letters or lines in other ways need curves.
    let odd_lines = matches!(&s.geometry, Geometry::Text { para, align, wrap, spans, .. } if {
        let simple = curvexa_core::text::Para { line_spacing: para.line_spacing, char_spacing: para.char_spacing, word_spacing: para.word_spacing, space_after: para.space_after, min_space: para.min_space, squeeze_as_needed: para.squeeze_as_needed, frame_height: para.frame_height, no_start: para.no_start.clone(), no_end: para.no_end.clone(), ..Default::default() };
        *para != simple || spans.iter().any(|sp| sp.align.is_some() || sp.apart.is_some_and(|a| (a.indent_left, a.indent_first, a.indent_right) != (0.0, 0.0, 0.0))) || (wrap.is_some() && *align == Align::Justify)
    });
    let odd_look = matches!(s.geometry, Geometry::Text { .. })
        && (!matches!(s.fill, Fill::Solid(_)) || s.fade.is_some() || s.mask.is_some() || s.stroke.as_ref().is_some_and(|st| cx.version < 16 || !st.dash.is_empty()));
    // Such lines are texts of their own there, each with its own room between the words and the letters.
    if let Some(lines) = ((odd_lines || spread) && !odd_letters && !odd_look).then(|| crate::paragraphs::lines(s)).flatten() {
        cx.report.note(if odd_lines { "justified paragraphs, and those with indents, columns or tabs, written as single lines of text" } else { "texts with some letters spread written as pieces of text" });
        let kids: Vec<Shape> = lines.into_iter().map(|l| Shape { shadow: None, ..l }).collect();
        let mut group = Shape::new(Geometry::Group(kids), Affine::IDENTITY);
        group.shadow = s.shadow.clone();
        return convert(&group, to_td, cx);
    }
    let odd_letters = odd_letters || spread;
    if odd_look {
        cx.report.note("texts with other than a plain fill, with a fade, dashes or (before version 16) an outline written as curves");
    } else if odd_letters {
        cx.report.note("texts with letter spacing, stretched or overlined letters written as curves");
    } else if odd_lines {
        cx.report.note("texts on a path, with bullets, drop caps or a few other settings written as curves");
    }
    if odd_letters || odd_lines || odd_look {
        if matches!(&s.geometry, Geometry::Text { spans, .. } if spans.iter().all(|sp| sp.color.is_none())) {
            let curves = Shape { geometry: Geometry::Path(s.geometry.to_local_path()), path_cache: Default::default(), ..s.clone() };
            return convert(&curves, to_td, cx);
        }
        let mut parts = Shape::new(Geometry::Group(s.leaves().into_iter().map(|mut l| {
            l.geometry = Geometry::Path(l.geometry.to_local_path());
            l
        }).collect()), Affine::IDENTITY);
        (parts.opacity, parts.shadow, parts.blend) = (1.0, s.shadow.clone(), s.blend);
        return convert(&parts, to_td, cx);
    }
    // Every object gets a Y-up local space (geometry flipped, transform times
    // FLIP_Y), so no transform mirrors: CorelDRAW applies it to fills too.
    let kind = match &s.geometry {
        Geometry::Rect { w, h, radius } => td::ShapeKind::Rect { rect: td::Rect::new(0.0, -h, *w, 0.0), radius: *radius, corners: None },
        Geometry::Ellipse { rx, ry } => td::ShapeKind::Ellipse { rect: td::Rect::new(-rx, -ry, *rx, *ry), arc: None },
        Geometry::Path(p) => path_kind(&(Affine::FLIP_Y * p.clone())),
        Geometry::Polygon { .. } | Geometry::Pie { .. } => path_kind(&(Affine::FLIP_Y * s.geometry.to_local_path())),
        Geometry::Text { font, size, align, para, .. } => {
            use curvexa_core::text::{LINE_ENDS, end_dash};
            // The runs as laid out, so the lines break where they do here.
            let (mut runs, .., laid_out) = s.geometry.text_runs().unwrap();
            for r in &mut runs {
                r.text = r.text.chars().filter(|c| *c != '\u{AD}').flat_map(|c| if LINE_ENDS.contains(&c) { [end_dash(c), Some('\n')] } else { [Some(c), None] }).flatten().collect();
            }
            // Every line is a paragraph there, a share of its own height and the depth of the one above below that.
            let text = curvexa_core::text::plain(&runs);
            let places = laid_out.places(text.matches('\n').count() + 1, para.line_height(*size), *size);
            let (mut spans, mut leading, mut at, mut above) = (vec![], td::ParagraphStyle::default(), 0, None);
            for (i, line) in text.split_inclusive('\n').enumerate() {
                let n = line.chars().count();
                let words = curvexa_core::text::slice(&runs, at..at + n);
                at += n;
                let (up, down) = tallest(&words, font, *size);
                let step = if i > 0 { places[i].1 - places[i - 1].1 } else { para.line_height(*size) };
                // Letter and word spacing go by the width of a space.
                let first = words.first();
                let space = curvexa_core::text::width(" ", first.and_then(|r| r.font.as_deref()).unwrap_or(font), first.and_then(|r| r.size).unwrap_or(*size)).max(1e-9);
                let own = td::ParagraphStyle {
                    leading_pct: step / (up + above.unwrap_or(down)) * 100.0,
                    char_spacing_pct: para.char_spacing / space * 100.0,
                    word_spacing_pct: (1.0 + (para.word_spacing + 2.0 * para.char_spacing) / space) * 100.0,
                    ..Default::default()
                };
                above = Some(down);
                if i == 0 {
                    leading = own.clone();
                }
                let own = td::paragraphs::ParagraphFormat::of(td_align(*align), &own);
                spans.extend(words.iter().map(|sp| td::TextSpan { paragraph: Some(Box::new(own.clone())), ..td_span(sp, font, *size, 1.0) }));
            }
            let kind = td::ShapeKind::Text {
                spans,
                origin: td::Point::ORIGIN,
                frame: None,
                align: if *align == Align::Justify { td::document::TextAlign::Left } else { td_align(*align) },
                para: leading,
                on_path: None,
            };
            kind
        }
        Geometry::Image { w, h, png } => {
            let (wpx, hpx) = png_size(png);
            td::ShapeKind::Bitmap { rect: td::Rect::new(0.0, -h, *w, 0.0), width_px: wpx, height_px: hpx, png: png.as_ref().into(), fx: None }
        }
        Geometry::Group(kids) => {
            let world = cx.world;
            cx.world = world * to_td * s.transform * Affine::FLIP_Y;
            let children = kids.iter().flat_map(|k| convert(k, Affine::FLIP_Y, cx)).collect();
            cx.world = world;
            td::ShapeKind::Group { children }
        }
        Geometry::Clip { frame, contents } => {
            let world = cx.world;
            cx.world = world * to_td * s.transform * Affine::FLIP_Y;
            let frame = convert(frame, Affine::FLIP_Y, cx);
            let contents = contents.iter().flat_map(|k| convert(k, Affine::FLIP_Y, cx)).collect();
            cx.world = world;
            match frame.into_iter().next() {
                Some(f) if !matches!(f.kind, td::ShapeKind::Group { .. }) => td::ShapeKind::ClipFrame { frame: Box::new(f), contents },
                _ => return pieces(s, to_td, cx),
            }
        }
        _ => {
            cx.report.note("live effects written as their pieces");
            return pieces(s, to_td, cx);
        }
    };
    let mut t = cx.new_shape(kind);
    t.transform = to_td * s.transform * Affine::FLIP_Y;
    t.fill = if matches!(t.kind, td::ShapeKind::Group { .. } | td::ShapeKind::ClipFrame { .. } | td::ShapeKind::Bitmap { .. }) { td::Fill::None } else { f };
    style(s, &mut t, cx);
    if matches!(t.kind, td::ShapeKind::Group { .. } | td::ShapeKind::ClipFrame { .. }) {
        t.stroke = None;
    }
    vec![t]
}

/// A run of text; a unit of its own space is `k` millimetres.
fn td_span(sp: &TextSpan, font: &str, size: f64, k: f64) -> td::TextSpan {
    let mut t = td::TextSpan::new(sp.text.clone(), sp.font.clone().unwrap_or_else(|| font.into()), sp.size.unwrap_or(size) * k * MM);
    (t.bold, t.italic) = (sp.bold, sp.italic);
    t.position = match sp.script {
        Script::Super => td::document::TextPosition::Superscript,
        Script::Sub => td::document::TextPosition::Subscript,
        _ => td::document::TextPosition::Normal,
    };
    t.baseline_shift_pt = sp.shift * k * MM;
    t.angle_deg = sp.angle;
    t.width_pct = (sp.hscale + 1.0) * 100.0;
    t.offset_x_pct = sp.offset_x * 100.0;
    let line = |on: bool| if on { td::document::LineStyle::SingleThin } else { td::document::LineStyle::None };
    (t.underline, t.strikethrough) = (line(sp.underline), line(sp.strike));
    t.fill = sp.color.map(|c| td::Fill::Solid(color(c)));
    t
}

/// Whether letters stand apart (or close) by more than anyone sees, in a part of the text only.
fn spread(spans: &[TextSpan]) -> bool {
    spans.iter().map(|sp| sp.tracking.abs() * sp.text.chars().count() as f64).sum::<f64>() > 0.03
}

/// How far the largest letters reach up and down.
fn tallest(runs: &[TextSpan], font: &str, size: f64) -> (f64, f64) {
    runs.iter().fold((1e-9, 0.0), |m: (f64, f64), sp| {
        let (up, down) = curvexa_core::text::reach(sp.font.as_deref().unwrap_or(font), sp.bold, sp.italic);
        let size = sp.size.unwrap_or(size);
        (m.0.max(up * size), m.1.max(down * size))
    })
}

fn td_align(a: Align) -> td::document::TextAlign {
    match a {
        Align::Left => td::document::TextAlign::Left,
        Align::Center => td::document::TextAlign::Center,
        Align::Right => td::document::TextAlign::Right,
        Align::Justify => td::document::TextAlign::Justify,
    }
}

/// Paragraph text as a frame CorelDRAW flows the words in itself, with each paragraph's own settings, and how many
/// millimetres a unit of the text is on the page (the frame is that large, unscaled: CorelDRAW scales no letters).
/// None where it would look otherwise there. `world`: the text's own space to the page.
fn framed_text(s: &Shape, world: Affine, version: u16) -> Option<(td::ShapeKind, f64)> {
    use curvexa_core::text::{self, LINE_ENDS, SOFT_BREAK};
    let Geometry::Text { text: words, font, size, spans, align, wrap: Some(wrap), para } = &s.geometry else { return None };
    let [a, b, c, d, ..] = world.as_coeffs();
    let k = a.hypot(b);
    // Turned and scaled alike both ways, not mirrored (the page is Y up, the text Y down).
    let even = k > 1e-6 && (a + d).abs() < 1e-6 * k && (b - c).abs() < 1e-6 * k;
    let bare = !para.wrap_around.is_empty() || para.on_path.is_some() || para.max_lines > 0 || para.continued;
    // Tried in CorelDRAW 2018, whose newest version is 20.
    if !(14..=20).contains(&version) || !even || bare || !para.features.is_empty() || !para.no_start.is_empty() || !para.no_end.is_empty() {
        return None;
    }
    let (runs, .., laid_out) = s.geometry.text_runs()?;
    let laid = text::plain(&runs);
    // CorelDRAW 2018 sets the spaces of a squeezed paragraph's last line as narrow as they may be: no more than a
    // letter's width is lost there.
    if para.squeeze_as_needed && *align == Align::Justify {
        let space = text::width(" ", font, *size) * (1.0 - para.min_space) + para.word_spacing;
        if laid.split('\n').filter_map(|p| p.rsplit(LINE_ENDS).next()).any(|l| l.trim_end().matches(' ').count() as f64 * space > *size) {
            return None;
        }
    }
    let odd = |sp: &TextSpan| sp.hscale != 0.0 || sp.overline;
    if words.trim().is_empty() || para.kept.is_some() || laid.contains(|c| c == '\u{AD}' || c != SOFT_BREAK && c != '\n' && LINE_ENDS.contains(&c)) || spans.iter().any(odd) || spread(spans) || !matches!(s.fill, Fill::Solid(_)) || s.fade.is_some() || s.mask.is_some() || s.stroke.as_ref().is_some_and(|st| !st.dash.is_empty()) {
        return None;
    }
    let plain = text::runs(words, spans);
    let space = text::width(" ", font, *size).max(1e-9);
    // Numbers, and bullets that aren't one letter of a symbol font, are typed in front of a tab; CorelDRAW swaps
    // the font of the others. "•" goes out as that of Symbol.
    let symbols = |family: &str| ["Wingdings", "Webdings", "Symbol", "Dingbats"].iter().any(|n| family.contains(n));
    let symbol = "Symbol".to_string();
    let dot = |l: &text::List, family: &str| l.bullet == "\u{2022}" && !symbols(family);
    let typed = para.list.as_ref().filter(|l| l.numbers > 0 || l.bullet.chars().count() != 1 || l.bullet != "\u{2022}" && !symbols(if l.font.is_empty() { font } else { &l.font }) || para.indent_first != 0.0 || spans.iter().any(|sp| sp.apart.is_some_and(|a| a.indent_first != 0.0)));
    if para.drop_cap > 1 && para.cap_gap.is_none() || typed.is_some() && (*align != Align::Left || spans.iter().any(|sp| sp.align.is_some()) || para.drop_cap > 0) {
        return None;
    }
    let mut out: Vec<td::TextSpan> = vec![];
    let (mut at, mut marked, mut whole, mut above) = (0, 0, None, None);
    for line in words.split_inclusive('\n') {
        let n = line.chars().count();
        let runs = text::slice(&plain, at..at + n);
        at += n;
        let first = runs.first()?;
        let own = first.apart.unwrap_or(para.apart());
        // CorelDRAW's lines go by their largest letters: one height for the paragraph, or its lines would part.
        let (up, down) = tallest(&runs, font, *size);
        let tall = up + down;
        if runs.iter().any(|sp| { let r = tallest(std::slice::from_ref(sp), font, *size); !sp.text.trim().is_empty() && (r.0 - up).abs() + (r.1 - down).abs() > 0.01 * tall }) {
            return None;
        }
        let step = text::Para { line_spacing: own.line_spacing, ..Default::default() }.line_height(*size);
        let mut p = td::paragraphs::ParagraphFormat { align: td_align(first.align.unwrap_or(*align)), ..Default::default() };
        p.leading_pct = step / tall * 100.0;
        (p.space_before_pct, p.space_after_pct) = (Some((step + own.space).max(0.0) / (up + above.unwrap_or(down)) * 100.0), Some(0.0));
        above = Some(down);
        // Spaces and the letters beside them stay out of CorelDRAW's letter spacing.
        (p.char_spacing_pct, p.word_spacing_pct) = (para.char_spacing / space * 100.0, (1.0 + (para.word_spacing + 2.0 * para.char_spacing) / space) * 100.0);
        (p.left_indent, p.first_line_indent, p.right_indent) = (own.indent_left * k, own.indent_first * k, own.indent_right * k);
        // Only the first paragraph has one here.
        (p.drop_cap_lines, p.drop_cap_gap) = (if out.is_empty() { para.drop_cap } else { 0 }, para.cap_gap.map(|g| g * k));
        // Spaces that only stretch take all the room; others go as far as CorelDRAW's own do.
        p.word_range_pct = Some(if para.min_space > 0.0 && para.min_space < 1.0 { (para.min_space * 100.0, if para.squeeze_as_needed { 10_000.0 } else { 300.0 }) } else { (100.0, 10_000.0) });
        let stop = |pos: f64| td::TabStop::left(pos * k);
        // Every paragraph has the list's: tabs are the whole text's when it is opened again.
        let at_list = typed.map(|l| own.indent_left + own.indent_first + l.indent);
        p.tabs.extend(at_list.map(stop));
        if line.contains('\t') {
            let mut x = at_list.unwrap_or(0.0);
            while x < *wrap && p.tabs.len() < 60 {
                x = para.next_tab(x);
                p.tabs.push(stop(x));
            }
        }
        let mut lead = None;
        if let Some(l) = para.list.as_ref().filter(|_| !first.no_list && !line.trim_end_matches('\n').is_empty()) {
            let family = if l.font.is_empty() { first.font.as_ref().unwrap_or(font) } else { &l.font };
            let letter = first.size.unwrap_or(*size);
            // Symbol's letters are taller: at 88 % they leave the lines where they are.
            let (family, bullet, scale) = if typed.is_none() && dot(l, family) { (&symbol, "\u{b7}", 0.88 * l.scale) } else { (family, l.bullet.as_str(), l.scale) };
            if typed.is_some() {
                lead = Some(TextSpan { text: format!("{}\t", l.marker(marked)), font: Some(family.clone()), size: Some(letter * l.scale), align: None, apart: None, ..first.clone() });
                (p.left_indent, p.first_line_indent) = ((own.indent_left + l.indent) * k, (own.indent_first - l.indent) * k);
            } else {
                (p.bullets, p.bullet_char) = (true, bullet.into());
                p.bullet = td::document::BulletStyle { font: Some(family.clone()), size_pct: scale * 100.0, offset: own.indent_left * k, ..Default::default() };
                p.bullet_indent = (l.indent - text::width(bullet, family, letter * scale)) * k;
                (p.left_indent, p.first_line_indent) = (0.0, 0.0);
            }
            marked += 1;
        }
        for sp in lead.iter().chain(&runs) {
            let mut t = td_span(sp, font, *size, k);
            t.paragraph = Some(Box::new(p.clone()));
            out.push(t);
        }
        whole.get_or_insert(p);
    }
    let whole = whole?;
    // How far down the text goes: a frame too low would hide its last lines there.
    let (up, down) = tallest(&text::slice(&runs, 0..laid.chars().position(|c| LINE_ENDS.contains(&c)).unwrap_or(usize::MAX)), font, *size);
    let line = para.line_height(*size);
    let lines = laid.matches(LINE_ENDS).count() + 1;
    let places = laid_out.places(lines, line, *size);
    let deepest = places.iter().map(|p| p.1).fold(0.0, f64::max);
    if places.iter().any(|p| p.0 >= para.columns.max(1) as usize) {
        return None;
    }
    let need = up + deepest + down;
    // Columns hold as many lines as here; one column has room to spare.
    let height = if para.columns > 1 { need + 0.3 * line } else { para.frame_height.max(need + 0.5 * line) };
    let mut style = td::ParagraphStyle::default();
    let all = whole.apply_to(&mut style);
    (style.columns, style.gutter) = (para.columns.max(1), para.gutter * k);
    let origin = td::Point::new(-align.origin(*wrap) * k, (up - height) * k);
    Some((td::ShapeKind::Text { spans: out, origin, frame: Some(td::Size::new(wrap * k, height * k)), align: all, para: style, on_path: None }, k))
}

/// A curve: closed if any subpath closes (CorelDRAW fills only closed curves).
fn path_kind(p: &BezPath) -> td::ShapeKind {
    let closed = p.elements().iter().any(|e| matches!(e, PathEl::ClosePath));
    td::ShapeKind::Path { path: p.clone(), closed }
}

/// The shape as the pieces it draws, as a group; pieces drawn inside a
/// clip go inside a PowerClip of that clip path.
fn pieces(s: &Shape, to_td: Affine, cx: &mut Ctx) -> Vec<td::Shape> {
    let mut plain = s.clone();
    plain.shadow = None;
    let mut out = vec![];
    for mut leaf in plain.leaves() {
        let clips = std::mem::take(&mut leaf.clip);
        // A piece is a plain object now: draw it through the native mapping.
        let mut shapes = if fill(&leaf.fill, leaf.bbox()).is_some() && !matches!(leaf.geometry, Geometry::Group(_)) {
            convert(&leaf, to_td, cx)
        } else {
            // A piece's own fill still can't be written: keep its outline shape, grey.
            let mut l = leaf.clone();
            l.fill = Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 0.3));
            l.geometry = Geometry::Path(leaf.geometry.to_local_path());
            convert(&l, to_td, cx)
        };
        for (path, even_odd) in clips.into_iter().rev() {
            let mut frame = cx.new_shape(path_kind(&(Affine::FLIP_Y * path)));
            frame.transform = to_td * Affine::FLIP_Y;
            frame.fill_rule = if even_odd { td::shaping::FillRule::EvenOdd } else { td::shaping::FillRule::NonZero };
            let mut pc = cx.new_shape(td::ShapeKind::ClipFrame { frame: Box::new(frame), contents: shapes });
            pc.transform = Affine::IDENTITY;
            shapes = vec![pc];
        }
        out.extend(shapes);
    }
    let mut g = cx.new_shape(td::ShapeKind::Group { children: out });
    g.transform = Affine::IDENTITY;
    if let Some(mut first) = s.shadow.clone().map(|_| s.clone()) {
        // The shadow goes on the group.
        first.geometry = Geometry::Group(vec![]);
        style(&first, &mut g, cx);
        (g.stroke, g.opacity) = (None, 1.0);
    }
    vec![g]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use curvexa_core::text::TextSpan;

    /// Blend modes survive, with and without transparency.
    #[test]
    fn blend_modes_round_trip() {
        use curvexa_core::Blend;
        let mut doc = Document::new(400.0, 300.0);
        for (i, (blend, opacity)) in [(Blend::Multiply, 0.8), (Blend::Screen, 0.8), (Blend::Difference, 1.0), (Blend::Normal, 0.5)].into_iter().enumerate() {
            let mut s = Shape::new(Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 }, Affine::translate((20.0 + i as f64 * 80.0, 50.0)));
            (s.fill, s.blend, s.opacity, s.id) = (Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), blend, opacity, i as u64 + 1);
            doc.pages[0].layers[0].shapes.push(s);
        }
        doc.next_id = 10;
        for version in [14, 16, 20] {
            let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
            let got: Vec<(Blend, f64)> = back.pages[0].layers[0].shapes.iter().map(|s| (s.blend, (s.opacity * 100.0).round() / 100.0)).collect();
            assert_eq!(got, [(Blend::Multiply, 0.8), (Blend::Screen, 0.8), (Blend::Difference, 1.0), (Blend::Normal, 0.5)], "v{version}");
        }
    }

    /// Paragraphs come back where they were, line for line, and a slanted pen keeps its slant.
    /// Paragraph text stays text that flows in its frame, with its settings.
    #[test]
    fn frames_round_trip() {
        use curvexa_core::text::Para;
        let words = "The quick brown fox jumps over\nthe lazy dog while seven wizards box\nwith jugs of ink.";
        let run = |text: &str, size: f64| curvexa_core::text::TextSpan { text: text.into(), size: Some(size), ..Default::default() };
        let looks = [
            (Align::Left, 110.0, Para { indent_left: 10.0, indent_first: 15.0, indent_right: 5.0, ..Default::default() }, vec![]),
            (Align::Left, 200.0, Para { columns: 2, gutter: 10.0, ..Default::default() }, vec![]),
            (Align::Left, 140.0, Para { drop_cap: 2, cap_gap: Some(3.0), ..Default::default() }, vec![]),
            (Align::Left, 140.0, Para { space_after: 6.0, line_spacing: 1.5, ..Default::default() }, vec![]),
            (Align::Justify, 120.0, Para { min_space: 0.6, ..Default::default() }, vec![]),
            (Align::Justify, 120.0, Para { min_space: 0.6, squeeze_as_needed: true, ..Default::default() }, vec![]),
            (Align::Left, 140.0, Para { char_spacing: 1.0, word_spacing: 2.0, ..Default::default() }, vec![]),
            (Align::Left, 140.0, Para { list: Some(curvexa_core::text::List { bullet: "\u{2022}".into(), indent: 16.0, ..Default::default() }), space_after: 5.0, ..Default::default() }, vec![]),
            (Align::Left, 140.0, Para::default(), vec![run("Heading\n", 18.0), run(words, 10.0)]),
        ];
        for version in versions().filter(|v| (14..=20).contains(v)) {
            for (align, wrap, para, spans) in &looks {
                let mut doc = Document::new(600.0, 400.0);
                let mut s = Shape::new(Geometry::Text { text: if spans.is_empty() { words.into() } else { curvexa_core::text::plain(spans) }, font: "Arial".into(), size: 10.0, spans: spans.clone(), align: *align, wrap: Some(*wrap), para: para.clone() }, Affine::translate((200.0, 150.0)));
                (s.id, s.stroke, s.fill) = (1, None, Fill::Solid(Color::BLACK));
                let want = s.bbox();
                doc.pages[0].layers[0].shapes.push(s);
                let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
                let s = &back.pages[0].layers[0].shapes[0];
                let Geometry::Text { wrap: Some(w), para: p, align: a, .. } = &s.geometry else { panic!("v{version} {para:?}: no frame of text any more: {:?}", s.geometry) };
                assert!((w * s.transform.as_coeffs()[0].abs() - wrap).abs() < 0.5 && a == align, "v{version} {w} {a:?}");
                assert_eq!(p.list.as_ref().map(|l| &l.bullet), para.list.as_ref().map(|l| &l.bullet), "v{version}");
                assert_eq!((p.columns.max(1), p.drop_cap), (para.columns.max(1), para.drop_cap), "v{version}");
                let got = s.bbox();
                let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].into_iter().fold(0.0, |m: f64, d| m.max(d.abs()));
                assert!(off < 0.5, "v{version} {align:?} {para:?}: {want:?} came back as {got:?}");
            }
        }
    }

    #[test]
    fn paragraphs_and_pens_round_trip() {
        use curvexa_core::text::{OnPath, Para};
        let words = "The quick brown fox jumps over the lazy dog while seven wizards box with jugs of ink.";
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.curve_to((60.0, -60.0), (120.0, -60.0), (240.0, 0.0));
        let looks = [
            (Align::Left, Some(110.0), Para::default()),
            (Align::Center, Some(110.0), Para { line_spacing: 1.8, ..Default::default() }),
            (Align::Right, Some(110.0), Para::default()),
            (Align::Justify, Some(110.0), Para::default()),
            (Align::Left, Some(110.0), Para { indent_left: 10.0, indent_first: 15.0, ..Default::default() }),
            (Align::Left, Some(200.0), Para { columns: 2, gutter: 10.0, ..Default::default() }),
            (Align::Left, None, Para { char_spacing: 2.0, word_spacing: 3.0, ..Default::default() }),
            (Align::Left, None, Para { on_path: Some(OnPath { path, offset: 0.0 }), ..Default::default() }),
        ];
        for version in versions() {
            for (align, wrap, para) in &looks {
                let mut doc = Document::new(600.0, 400.0);
                let mut s = Shape::new(Geometry::Text { text: words.into(), font: "Arial".into(), size: 10.0, spans: vec![], align: *align, wrap: *wrap, para: para.clone() }, Affine::translate((200.0, 150.0)));
                (s.id, s.stroke, s.fill) = (1, None, Fill::Solid(Color::BLACK));
                let want = s.bbox();
                doc.pages[0].layers[0].shapes.push(s);
                let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
                let got = back.pages[0].layers[0].shapes[0].bbox();
                let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].into_iter().fold(0.0, |m: f64, d| m.max(d.abs()));
                assert!(off < 0.5, "v{version} {align:?} {para:?}: {want:?} came back as {got:?}");
                let texts = back.pages[0].layers[0].shapes[0].leaves().iter().all(|l| matches!(l.geometry, Geometry::Text { .. }));
                assert!(texts || para.on_path.is_some(), "v{version} {align:?} {para:?}: curves");
            }
            let mut doc = Document::new(400.0, 300.0);
            let mut s = Shape::new(Geometry::Ellipse { rx: 50.0, ry: 30.0 }, Affine::translate((200.0, 150.0)));
            s.id = 1;
            s.stroke.get_or_insert_with(|| curvexa_core::Stroke::solid(Color::BLACK, 1.0)).nib = Some((0.2, 45.0));
            doc.pages[0].layers[0].shapes.push(s);
            let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
            let nib = back.pages[0].layers[0].shapes[0].stroke.as_ref().unwrap().nib.unwrap();
            assert!((nib.0 - 0.2).abs() < 0.01 && (nib.1 - 45.0).abs() < 0.01, "v{version} {nib:?}");
        }
    }

    /// Gradients of every kind, slanted, off centre, padded; and, `free`, stretched and once round.
    pub(crate) fn gradients(free: bool) -> Vec<curvexa_core::fountain::Fountain> {
        use curvexa_core::fountain::{Fountain, Kind, Stop};
        let mut all = vec![];
        for kind in [Kind::Linear, Kind::Radial, Kind::Conical, Kind::Square] {
            let mut f = Fountain::two(kind, Color::Rgb { r: 0.1, g: 0.25, b: 0.75 }, Color::Rgb { r: 1.0, g: 0.75, b: 0.0 }, 0.0);
            f.stops.insert(1, Stop { pos: 0.4, color: Color::Rgb { r: 1.0, g: 1.0, b: 1.0 } });
            all.push(f.clone());
            all.push(Fountain { angle: 30.0, offset: [0.3, -0.2], ..f.clone() });
            if kind != Kind::Conical {
                all.push(Fountain { edge_pad: 0.2, ..f.clone() });
            }
            if free {
                all.push(Fountain { frame: Some([0.6, 0.2, -0.1, 0.5, 0.1, 0.1]), ..f.clone() });
                all.push(Fountain { full_turn: kind == Kind::Conical, ..f });
            }
        }
        all
    }

    /// The most a gradient's colour differs from `f`'s over the middle `part` of a 120 x 60 shape, after `trip`.
    pub(crate) fn gradient_error(f: &curvexa_core::fountain::Fountain, part: f64, trip: impl Fn(&Document) -> Document) -> f64 {
        let mut doc = Document::new(400.0, 300.0);
        let mut s = Shape::new(Geometry::Rect { w: 120.0, h: 60.0, radius: 0.0 }, Affine::translate((100.0, 100.0)));
        (s.id, s.fill, s.stroke) = (1, Fill::Fountain(Box::new(f.clone())), None);
        let b = s.bbox();
        let seen = kurbo::Rect::from_center_size(b.center(), (b.width() * part, b.height() * part));
        doc.pages[0].layers[0].shapes.push(s);
        let back = trip(&doc);
        let Fill::Fountain(got) = &back.pages[0].layers[0].shapes[0].fill else { return f64::INFINITY };
        let mut most = 0.0f64;
        for k in 0..81 {
            let p = kurbo::Point::new(seen.x0 + seen.width() * (k % 9) as f64 / 8.0 + 0.3, seen.y0 + seen.height() * (k / 9) as f64 / 8.0 + 0.2);
            let (x, y) = (f.color_at(b, p).to_rgb(), got.color_at(b, p).to_rgb());
            most = x.iter().zip(y).map(|(x, y)| (x - y).abs()).fold(most, f64::max);
        }
        most
    }

    #[test]
    fn large_pictures_keep_every_pixel() {
        use curvexa_trace::bitmap::Bitmap;
        // More than one strip of the packed contents; opaque, and with holes in it.
        for holes in [false, true] {
            let (w, h) = (901u32, 700);
            let rgba: Vec<u8> = (0..w * h).flat_map(|i| if holes && i % 5 == 0 { [0; 4] } else { [(i * 31 / 7) as u8, (i / 901) as u8, (i % 251) as u8, 255] }).collect();
            let b = Bitmap { w, h, rgba };
            let mut doc = curvexa_core::Document::new(300.0, 300.0);
            let mut s = curvexa_core::Shape::new(curvexa_core::Geometry::Image { w: 90.0, h: 70.0, png: b.png().into() }, kurbo::Affine::IDENTITY);
            s.stroke = None;
            doc.pages[0].layers[0].shapes.push(s);
            for version in [13, 14, 17] {
                let back = crate::cdr::import(&super::export(&doc, version).0).unwrap().0;
                let r = back.shapes().find_map(Bitmap::of).unwrap();
                assert!((r.w, r.h) == (w, h) && r.rgba.chunks(4).zip(b.rgba.chunks(4)).all(|(a, b)| a[3] == b[3] && (a[3] == 0 || a == b)), "{version} {holes}");
            }
        }
    }

    #[test]
    fn gradients_round_trip() {
        for (version, free) in [(14, false), (20, true)] {
            // Squares as wide as the shape go out as pictures before version 17.
            for f in gradients(free).into_iter().filter(|f| free || f.kind != curvexa_core::fountain::Kind::Square) {
                let e = gradient_error(&f, 1.0, |d| crate::cdr::import(&export(d, version).0).unwrap().0);
                assert!(e < 0.06, "v{version} off by {e:.3}: {f:?}");
            }
        }
    }

    /// What a letter in the middle of a text can differ in.
    fn odd_letters() -> Vec<(&'static str, curvexa_core::text::TextSpan)> {
        let m = || curvexa_core::text::TextSpan { text: "m".into(), ..Default::default() };
        vec![
            ("font", TextSpan { font: Some("Times New Roman".into()), ..m() }),
            ("micro", TextSpan { font: Some("Symbol".into()), ..m() }),
            ("size", TextSpan { size: Some(20.0), ..m() }),
            ("bold", TextSpan { bold: true, ..m() }),
            ("super", TextSpan { script: Script::Super, ..m() }),
            ("sub", TextSpan { script: Script::Sub, ..m() }),
            ("shift", TextSpan { shift: 4.0, ..m() }),
            ("tracking", TextSpan { tracking: 0.3, ..m() }),
            ("colour", TextSpan { color: Some(Color::cmyk(0.0, 1.0, 1.0, 0.0)), ..m() }),
            ("angle", TextSpan { angle: 30.0, ..m() }),
            ("width", TextSpan { hscale: 0.5, ..m() }),
            ("offset", TextSpan { offset_x: 0.2, ..m() }),
            ("underline", TextSpan { underline: true, ..m() }),
            ("strike", TextSpan { strike: true, ..m() }),
            ("overline", TextSpan { overline: true, ..m() }),
        ]
    }

    /// Superscripts, a letter in another font (the mu of a scale bar) and the rest survive in
    /// every version; what a file cannot hold goes out as curves, never as plain letters.
    #[test]
    fn letter_settings_round_trip() {
        for version in versions() {
            let mut lost = vec![];
            for (name, odd) in odd_letters() {
                let plain = |t: &str| TextSpan { text: t.into(), ..Default::default() };
                for (place, spans) in [("in", vec![plain("100 "), odd.clone(), plain("m")]), ("all", vec![odd.clone()])] {
                    let mut doc = Document::new(400.0, 300.0);
                    let text: String = spans.iter().map(|s| s.text.as_str()).collect();
                    let mut s = Shape::new(Geometry::Text { text, font: "Arial".into(), size: 12.0, spans, align: Align::Left, wrap: None, para: Default::default() }, Affine::translate((50.0, 50.0)));
                    (s.id, s.fill, s.stroke) = (1, Fill::Solid(Color::BLACK), None);
                    doc.pages[0].layers[0].shapes.push(s);
                    let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
                    let Geometry::Text { spans: got, font, para, .. } = &back.pages[0].layers[0].shapes[0].geometry else {
                        assert!(["tracking", "width", "overline"].contains(&name), "v{version}: {name} as curves");
                        continue;
                    };
                    let g = if place == "in" { got.get(1).cloned() } else { got.first().cloned().or(Some(TextSpan { font: Some(font.clone()), ..Default::default() })) };
                    let same = g.as_ref().is_some_and(|g| {
                        let near = |a: f64, b: f64| (a - b).abs() < 0.07;
                        (odd.font.is_none() || g.font == odd.font || g.font.is_none() && Some(font) == odd.font.as_ref()) && (g.bold, g.script, g.underline, g.strike, g.overline) == (odd.bold, odd.script, odd.underline, odd.strike, odd.overline)
                            && near(g.shift, odd.shift) && near(g.tracking + para.char_spacing / 12.0, odd.tracking) && near(g.angle, odd.angle) && near(g.hscale, odd.hscale) && near(g.offset_x, odd.offset_x)
                    });
                    if !same {
                        lost.push(format!("{name}-{place}"));
                    }
                }
            }
            assert!(lost.is_empty(), "v{version}: {lost:?}");
        }
    }

    /// Letters spread in a part of a text stay text, and stay where they were.
    #[test]
    fn spread_letters_stay_text() {
        for (wrap, align) in [(None, Align::Left), (Some(200.0), Align::Left), (Some(200.0), Align::Justify)] {
            let run = |t: &str, tracking: f64, script: Script| TextSpan { text: t.into(), tracking, script, ..Default::default() };
            let spans = vec![run("The formula ", 0.0, Script::Normal), run("(Mg,Fe)", 0.06, Script::Normal), run("2", 0.04, Script::Sub), run("SiO", -0.03, Script::Normal), run("4", 0.0, Script::Sub), run(" of ringwoodite in the melt veins of these stones", 0.0, Script::Normal)];
            let mut doc = Document::new(400.0, 300.0);
            let mut s = Shape::new(Geometry::Text { text: curvexa_core::text::plain(&spans), font: "Arial".into(), size: 12.0, spans, align, wrap, para: Default::default() }, Affine::translate((50.0, 50.0)));
            (s.id, s.fill, s.stroke) = (1, Fill::Solid(Color::BLACK), None);
            let was = s.bbox();
            doc.pages[0].layers[0].shapes.push(s);
            for version in versions() {
                let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
                let top = &back.pages[0].layers[0].shapes[0];
                let leaves = |s: &Shape| if let Geometry::Group(v) = &s.geometry { v.clone() } else { vec![s.clone()] };
                assert!(leaves(top).iter().flat_map(leaves).all(|l| matches!(l.geometry, Geometry::Text { .. })), "v{version} {wrap:?}");
                let b = top.bbox();
                assert!((b.x0 - was.x0).abs() + (b.y0 - was.y0).abs() + (b.x1 - was.x1).abs() + (b.y1 - was.y1).abs() < 1.0, "v{version} {wrap:?} {align:?}: {was:?} {b:?}");
            }
        }
    }

    /// A drawing written as .cdr and read back keeps positions, colours, text and effects.
    #[test]
    fn round_trip() {
        let mut doc = curvexa_core::sample();
        // Add a blend and a pattern-filled square: both go out as pieces.
        let page = &mut doc.pages[0];
        let mut a = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((50.0, 400.0)));
        a.fill = Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 });
        let mut b = Shape::new(Geometry::Ellipse { rx: 10.0, ry: 10.0 }, Affine::translate((200.0, 410.0)));
        b.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let blend = Shape::new(Geometry::Blend { start: Box::new(a), end: Box::new(b), steps: 4, accel: 0.0, color_accel: 0.0, opts: Default::default() }, Affine::IDENTITY);
        page.layers[0].shapes.push(blend);
        let before: Vec<kurbo::Rect> = page.layers[0].shapes.iter().map(|s| s.bbox()).collect();
        for version in [13, 14, 17, 20, 24] {
            let (bytes, report) = export(&doc, version);
            let (back, _) = crate::cdr::import(&bytes).unwrap_or_else(|e| panic!("v{version}: {e}"));
            assert_eq!(back.pages.len(), doc.pages.len());
            assert!((back.pages[0].width - doc.pages[0].width).abs() < 0.01);
            let after: Vec<kurbo::Rect> = back.pages[0].layers[0].shapes.iter().map(|s| s.bbox()).collect();
            assert_eq!(after.len(), before.len(), "v{version} {report:?}");
            for (x, y) in before.iter().zip(&after) {
                // Text bounds depend on font metrics; everything else lands within half a point.
                assert!((x.x0 - y.x0).abs() < 2.0 && (x.y0 - y.y0).abs() < 4.0 && (x.width() - y.width()).abs() < 4.0, "v{version} {x:?} -> {y:?}");
            }
            // The sample's ellipse is 80% opaque.
            assert!(back.pages[0].layers[0].shapes.iter().any(|s| (s.opacity - 0.8).abs() < 0.01), "v{version} opacity");
            // The blend: six pieces in a group (start, four steps, end).
            let g = back.pages[0].layers[0].shapes.last().unwrap();
            assert_eq!(g.leaves().len(), 6, "v{version}");
            // Fill colours survive, CMYK as CMYK.
            assert!(g.leaves().iter().any(|l| l.fill == Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), "v{version}");
        }
    }

    /// A group's and a PowerClip's transparency, mixing and fade reach what is in them.
    #[test]
    fn group_looks_reach_the_objects() {
        let rect = |id, x| {
            let mut s = Shape::new(Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 }, Affine::translate((x, 50.0)));
            (s.id, s.fill) = (id, Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }));
            s
        };
        for clip in [false, true] {
            let kids = vec![rect(2, 50.0), rect(3, 80.0)];
            let g = if clip { Geometry::Clip { frame: Box::new(rect(4, 60.0)), contents: kids } } else { Geometry::Group(kids) };
            let mut s = Shape::new(g, Affine::IDENTITY);
            (s.id, s.blend) = (1, curvexa_core::Blend::Multiply);
            s.fade = Some(curvexa_core::Fade { radial: false, angle: 0.0, start: 1.0, end: 0.0 });
            let mut doc = Document::new(400.0, 300.0);
            doc.pages[0].layers[0].shapes.push(s);
            for version in versions() {
                let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
                let (Geometry::Group(got) | Geometry::Clip { contents: got, .. }) = &back.pages[0].layers[0].shapes[0].geometry else { panic!("v{version}: not kept together") };
                assert!(got.len() == 2 && got.iter().all(|k| (k.fade.is_some() || k.mask.is_some()) && matches!(k.blend, curvexa_core::Blend::Multiply)), "v{version}, clip {clip}");
            }
        }
    }

    /// Outlined letters stay text where the file can hold it; letters with a gradient, no fill,
    /// dashes or a fade go out as curves, and a fade keeps its mixing.
    #[test]
    fn text_looks_and_fades_survive() {
        let text = |fill: Fill| {
            let mut s = Shape::new(Geometry::Text { text: "A".into(), font: "Arial".into(), size: 40.0, spans: vec![], align: Align::Left, wrap: None, para: Default::default() }, Affine::translate((50.0, 50.0)));
            (s.id, s.fill, s.stroke) = (1, fill, Some(curvexa_core::Stroke::solid(Color::BLACK, 1.0)));
            s
        };
        let ink = || Fill::Solid(Color::Rgb { r: 0.2, g: 0.4, b: 0.8 });
        let mut dashed = text(ink());
        dashed.stroke.as_mut().unwrap().dash = vec![3.0, 2.0];
        let mut faded = text(ink());
        (faded.fade, faded.blend) = (Some(curvexa_core::Fade { radial: false, angle: 0.0, start: 1.0, end: 0.0 }), curvexa_core::Blend::Multiply);
        for version in versions() {
            for (s, stays) in [(text(ink()), version >= 16), (text(Fill::None), false), (dashed.clone(), false), (faded.clone(), false)] {
                let mut doc = Document::new(400.0, 300.0);
                doc.pages[0].layers[0].shapes.push(s.clone());
                let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
                let got = &back.pages[0].layers[0].shapes[0];
                assert_eq!(matches!(got.geometry, Geometry::Text { .. }), stays, "v{version}");
                assert!(got.stroke.is_some(), "v{version}: outline lost");
                if s.fade.is_some() && version >= 13 {
                    assert!(got.fade.is_some() || got.mask.is_some(), "v{version}: fade lost");
                    assert!(matches!(got.blend, curvexa_core::Blend::Multiply), "v{version}: mixing lost");
                }
            }
        }
    }
}
