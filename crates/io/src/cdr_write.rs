//! CorelDRAW export (.cdr, versions 7 to 27) through TraceDraw's writer
//! (tracedraw-cdr, MIT OR Apache-2.0): the Curvexa model turned into
//! TraceDraw's, the reverse of [`crate::cdr`].
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! Rectangles, ellipses, curves, text, bitmaps, groups and PowerClips stay
//! editable objects with solid or fountain fills. Live effects (blend,
//! contour, envelope, distort, extrude, artistic media) and pattern, texture
//! and mesh fills go out as the pieces they draw.

use curvexa_core::text::{Align, Script};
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
    let td_doc = to_tracedraw(doc, &mut report);
    (tracedraw_cdr::write::document_to_cdr_version(&td_doc, version), report)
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
    let mut cx = Ctx { ids, report: &mut report };
    let shapes: Vec<td::Shape> = page.layers.iter().flat_map(|l| &l.shapes).flat_map(|s| convert(s, to_td, &mut cx)).collect();
    // emf::import pads the page by 4 pt past the drawing; the picture's frame is without it.
    (!shapes.is_empty()).then(|| (shapes, td::Size::new((page.width - 4.0).max(1.0) / MM, (page.height - 4.0).max(1.0) / MM)))
}

/// Lets the CorelDRAW reader draw embedded metafiles (once per process).
pub fn register_metafile_player() {
    td::document::metafile::set(play_metafile);
}

pub fn to_tracedraw(doc: &Document, report: &mut Report) -> td::Document {
    let first = &doc.pages[0];
    let mut out = td::Document::new("Curvexa", td::Size::new(first.width / MM, first.height / MM));
    let mut ids = out.ids().clone();
    let template = out.pages[0].clone();
    out.pages.clear();
    for page in &doc.pages {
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
                let mut cx = Ctx { ids: &mut ids, report: &mut *report };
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

/// The fill, or None when it can only go out as pieces.
fn fill(f: &Fill) -> Option<td::Fill> {
    use curvexa_core::fountain::Kind;
    Some(match f {
        Fill::None => td::Fill::None,
        Fill::Solid(c) => td::Fill::Solid(color(*c)),
        Fill::Linear { start, end, angle } => td::Fill::Fountain(td::style::Fountain {
            kind: td::FountainKind::Linear,
            stops: vec![td::style::Stop::new(0.0, color(*start)), td::style::Stop::new(1.0, color(*end))],
            angle: *angle,
            ..Default::default()
        }),
        Fill::Fountain(fo) => td::Fill::Fountain(td::style::Fountain {
            kind: match fo.kind {
                Kind::Linear => td::FountainKind::Linear,
                Kind::Radial => td::FountainKind::Radial,
                Kind::Conical => td::FountainKind::Conical,
                Kind::Square => td::FountainKind::Square,
            },
            stops: fo.stops.iter().map(|s| td::style::Stop::new(s.pos, color(s.color))).collect(),
            angle: fo.angle,
            offset: td::Point::new(fo.offset[0], -fo.offset[1]),
            edge_pad: fo.edge_pad,
            blend_direction: match fo.hue {
                curvexa_core::blend::Hue::Clockwise => td::style::ColorBlend::Clockwise,
                curvexa_core::blend::Hue::CounterClockwise => td::style::ColorBlend::CounterClockwise,
                _ => td::style::ColorBlend::Direct,
            },
            ..Default::default()
        }),
        Fill::Pattern(_) | Fill::Texture(_) | Fill::Mesh(_) => return None,
    })
}

fn merge_mode(b: curvexa_core::Blend) -> td::live::MergeMode {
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
    if s.together && (s.opacity < 1.0 || !s.blend.is_normal() || s.fade.is_some() || s.mask.is_some()) {
        cx.report.note("groups with transparency as one object written with it on each piece");
    }
    t.opacity = s.opacity;
    // A fade is a fountain of greys, light where the object is opaque.
    let grey = |v: f64| Color::Rgb { r: v, g: v, b: v };
    let mask = match (&s.mask, s.fade) {
        (Some(m), _) => fill(m).unwrap_or_else(|| {
            cx.report.note("pattern and texture transparency left out");
            td::Fill::None
        }),
        (None, Some(f)) => {
            let (a, b) = (grey(f.start), grey(f.end));
            fill(&if f.radial { Fill::Fountain(Box::new(curvexa_core::fountain::Fountain::two(curvexa_core::fountain::Kind::Radial, a, b, 0.0))) } else { Fill::Linear { start: a, end: b, angle: f.angle } }).unwrap_or_default()
        }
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
            nib_angle: st.nib.map_or(0.0, |n| n.1),
            start_arrow: head(&st.start_arrow),
            end_arrow: head(&st.end_arrow),
            ..Default::default()
        }
    });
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
    if s.lens.is_some() {
        cx.report.note("lenses written as plain objects");
    }
    let Some(f) = fill(&s.fill) else {
        cx.report.note("pattern, texture and mesh fills written as their pieces");
        return pieces(s, to_td, cx);
    };
    // CorelDRAW has these letter settings for whole paragraphs only, or not at all: the look counts.
    if let Geometry::Text { spans, .. } = &s.geometry
        && spans.iter().any(|sp| sp.tracking != 0.0 || sp.hscale != 0.0 || sp.overline)
    {
        cx.report.note("texts with letter spacing, stretched or overlined letters written as curves");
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
        // Limitation: tab stops and drop caps are not written to .cdr yet; the text keeps CorelDRAW's defaults.
        Geometry::Text { text, font, size, spans, align, wrap, para: _ } => {
            // Unstyled text has no spans: the whole text is one plain run.
            let plain = [curvexa_core::text::TextSpan { text: text.clone(), ..Default::default() }];
            let spans: Vec<td::TextSpan> = (if spans.is_empty() { &plain[..] } else { &spans[..] })
                .iter()
                .map(|sp| {
                    let mut t = td::TextSpan::new(sp.text.clone(), sp.font.clone().unwrap_or_else(|| font.clone()), sp.size.unwrap_or(*size) * MM);
                    (t.bold, t.italic) = (sp.bold, sp.italic);
                    t.position = match sp.script {
                        Script::Super => td::document::TextPosition::Superscript,
                        Script::Sub => td::document::TextPosition::Subscript,
                        _ => td::document::TextPosition::Normal,
                    };
                    t.baseline_shift_pt = sp.shift * MM;
                    t.tracking_pct = sp.tracking * 100.0;
                    t.angle_deg = sp.angle;
                    t.width_pct = (sp.hscale + 1.0) * 100.0;
                    t.offset_x_pct = sp.offset_x * 100.0;
                    let line = |on: bool| if on { td::document::LineStyle::SingleThin } else { td::document::LineStyle::None };
                    (t.underline, t.strikethrough) = (line(sp.underline), line(sp.strike));
                    t.fill = sp.color.map(|c| td::Fill::Solid(color(c)));
                    t
                })
                .collect();
            let kind = td::ShapeKind::Text {
                spans,
                origin: td::Point::ORIGIN,
                frame: wrap.map(|w| td::Size::new(w, 1e4)),
                align: match align {
                    Align::Center => td::document::TextAlign::Center,
                    Align::Right => td::document::TextAlign::Right,
                    _ => td::document::TextAlign::Left,
                },
                para: Default::default(),
                on_path: None,
            };
            kind
        }
        Geometry::Image { w, h, png } => {
            let (wpx, hpx) = png_size(png);
            td::ShapeKind::Bitmap { rect: td::Rect::new(0.0, -h, *w, 0.0), width_px: wpx, height_px: hpx, png: png.as_ref().into(), fx: None }
        }
        Geometry::Group(kids) => {
            let children = kids.iter().flat_map(|k| convert(k, Affine::FLIP_Y, cx)).collect();
            td::ShapeKind::Group { children }
        }
        Geometry::Clip { frame, contents } => {
            let frame = convert(frame, Affine::FLIP_Y, cx);
            let contents = contents.iter().flat_map(|k| convert(k, Affine::FLIP_Y, cx)).collect();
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
        let mut shapes = if fill(&leaf.fill).is_some() && !matches!(leaf.geometry, Geometry::Group(_)) {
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
mod tests {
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
                    s.id = 1;
                    doc.pages[0].layers[0].shapes.push(s);
                    let (back, _) = crate::cdr::import(&export(&doc, version).0).unwrap();
                    let Geometry::Text { spans: got, font, .. } = &back.pages[0].layers[0].shapes[0].geometry else {
                        assert!(["tracking", "width", "overline"].contains(&name), "v{version}: {name} as curves");
                        continue;
                    };
                    let g = if place == "in" { got.get(1).cloned() } else { got.first().cloned().or(Some(TextSpan { font: Some(font.clone()), ..Default::default() })) };
                    let same = g.as_ref().is_some_and(|g| {
                        let near = |a: f64, b: f64| (a - b).abs() < 0.07;
                        (odd.font.is_none() || g.font == odd.font || g.font.is_none() && Some(font) == odd.font.as_ref()) && (g.bold, g.script, g.underline, g.strike, g.overline) == (odd.bold, odd.script, odd.underline, odd.strike, odd.overline)
                            && near(g.shift, odd.shift) && near(g.tracking, odd.tracking) && near(g.angle, odd.angle) && near(g.hscale, odd.hscale) && near(g.offset_x, odd.offset_x)
                    });
                    if !same {
                        lost.push(format!("{name}-{place}"));
                    }
                }
            }
            assert!(lost.is_empty(), "v{version}: {lost:?}");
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
}
