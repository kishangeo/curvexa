//! CorelDRAW import (.cdr, .cmx) through TraceDraw's clean-room reader
//! (tracedraw-cdr, MIT OR Apache-2.0), converted to the Curvexa model.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! TraceDraw stores millimetres with Y up and the origin at the page's
//! bottom-left; Curvexa uses points with Y down. Top-level shapes get that
//! flip in their transform; group children stay in their parent's space.

use kurbo::{Affine, BezPath, PathEl};
use curvexa_core::text::{Align, Script, TextSpan};
use curvexa_core::{Arrow, Cap, Color, Document, Fill, Geometry, Join, Layer, Page, Shape, Stroke};
use std::collections::BTreeMap;
use tracedraw_core as td;

const MM: f64 = 72.0 / 25.4;

thread_local! {
    /// The file's symbol definitions, for drawing its instances.
    static SYMBOLS: std::cell::RefCell<Vec<td::document::Symbol>> = Default::default();
}

/// What the import did not carry over exactly.
#[derive(Debug, Default)]
pub struct Report {
    pub version: String,
    pub objects: usize,
    /// Feature -> number of objects where it was dropped or simplified.
    pub approximations: BTreeMap<&'static str, usize>,
    /// Warnings from the CorelDRAW reader itself.
    pub warnings: Vec<String>,
}

impl Report {
    fn note(&mut self, what: &'static str) {
        *self.approximations.entry(what).or_default() += 1;
    }

    /// One line per approximation, for the status bar or CLI.
    pub fn summary(&self) -> String {
        let mut s = format!("CDR {}: {} objects", self.version, self.objects);
        for (what, n) in &self.approximations {
            s.push_str(&format!("; {n} {what}"));
        }
        s
    }
}

/// Reads a .cdr or .cmx file (any CorelDRAW version the reader supports).
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<(Document, Report), String> {
    crate::cdr_write::register_metafile_player();
    let (src, parsed) = tracedraw_cdr::open_bytes(bytes, "import").map_err(|e| e.to_string())?;
    let mut report = Report {
        version: parsed.version.map_or("(unknown version)".into(), |v| format!("{v:?}")),
        warnings: parsed.warnings,
        ..Default::default()
    };
    if parsed.skipped_objects > 0 {
        *report.approximations.entry("objects the reader skipped").or_default() += parsed.skipped_objects;
    }
    SYMBOLS.with(|sy| *sy.borrow_mut() = src.symbols.clone());
    let mut next_id = 1;
    let mut pages = vec![];
    for page in &src.pages {
        let (w, h) = (page.size.width * MM, page.size.height * MM);
        let flip = Affine::new([MM, 0.0, 0.0, -MM, 0.0, h]);
        // Master layers repeat on every page: those behind the page's own layers, then those in front.
        // Limitation: ignores master scope (odd/even pages only) and page ranges.
        let behind = src.master.iter().filter(|l| !l.in_front).map(|l| (l, true));
        let front = src.master.iter().filter(|l| l.in_front).map(|l| (l, true));
        let layers = behind
            .chain(page.layers.iter().map(|l| (l, false)))
            .chain(front)
            .map(|(l, master)| Layer {
                name: if master { format!("{} (master)", l.name) } else { l.name.clone() },
                visible: l.visible,
                locked: l.locked,
                shapes: l.shapes.iter().filter_map(|s| convert(s, flip, Affine::IDENTITY, &mut next_id, &mut report)).collect(),
            })
            .collect();
        pages.push(Page { width: w, height: h, layers, guides: vec![], name: String::new() });
    }
    if pages.is_empty() {
        return Err("the file has no pages".into());
    }
    let inks = src.inks.iter().map(|i| curvexa_core::Ink { id: i.id, name: i.name.clone(), cmyk: i.cmyk.map(|v| v as f64) }).collect();
    let doc = Document { pages, next_id, inks, ..Document::default() };
    report.objects = doc.shapes().map(|s| s.leaves().len()).sum();
    Ok((doc, report))
}

pub(crate) fn color(c: td::Color) -> Color {
    match c {
        td::Color::Rgb { r, g, b } => Color::Rgb { r: r as f64, g: g as f64, b: b as f64 },
        td::Color::Cmyk { c, m, y, k } => Color::cmyk(c as f64, m as f64, y as f64, k as f64),
        // A grey is a share of black ink there, and shows as one.
        td::Color::Gray { v } => Color::cmyk(0.0, 0.0, 0.0, 1.0 - v as f64),
        td::Color::Spot { ink, tint, c, m, y, k } => Color::Spot { ink, tint: tint as f64, c: c as f64, m: m as f64, y: y as f64, k: k as f64 },
        other => {
            let [r, g, b] = other.to_rgb_f32();
            Color::Rgb { r: r as f64, g: g as f64, b: b as f64 }
        }
    }
}

fn fill(f: &td::Fill, report: &mut Report) -> Fill {
    match f {
        td::Fill::None => Fill::None,
        td::Fill::Solid(c) => Fill::Solid(color(*c)),
        td::Fill::Fountain(fo) if fo.stops.len() >= 2 => {
            use curvexa_core::blend::Hue;
            use curvexa_core::fountain::{Fountain, Kind, Stop};
            let kind = match fo.kind {
                td::FountainKind::Linear => Kind::Linear,
                td::FountainKind::Radial => Kind::Radial,
                td::FountainKind::Conical => Kind::Conical,
                td::FountainKind::Square => Kind::Square,
                _ => {
                    report.note("shaped and colour-point fountains drawn as radial");
                    Kind::Radial
                }
            };
            let mut stops: Vec<Stop> = fo.stops.iter().map(|s| Stop { pos: s.pos, color: color(s.color) }).collect();
            if fo.invert {
                stops = stops.iter().rev().map(|s| Stop { pos: 1.0 - s.pos, ..*s }).collect();
            }
            if fo.bilinear {
                // There and back: the stops squeezed into the first half, then mirrored.
                let half: Vec<Stop> = stops.iter().map(|s| Stop { pos: s.pos / 2.0, ..*s }).collect();
                stops = half.iter().copied().chain(half.iter().rev().map(|s| Stop { pos: 1.0 - s.pos, ..*s })).collect();
            }
            // The nodes, Y up there: the start, the end and the side.
            let frame = fo.handles.map(|h| {
                let (u, v) = (h.end - h.start, h.skew - h.start);
                [u.x, -u.y, v.x, -v.y, h.start.x, -h.start.y]
            });
            // Repeats, acceleration, smoothing, steps and stop midpoints: the colours sampled
            // densely with every setting worked in (invert, bilinear and edge pad too).
            let plain = matches!(fo.repeat, td::style::FountainRepeat::None) && fo.acceleration == 0 && !fo.smooth && fo.stops.iter().all(|s| (s.mid - 0.5).abs() < 1e-6) && !fo.stepped();
            if !plain {
                let n = (48 * fo.cycles().max(1) as usize).clamp(48, 1024);
                stops = (0..=n).map(|i| {
                    let t = i as f64 / n as f64;
                    Stop { pos: t, color: color(fo.color_at(t)) }
                }).collect();
                let hue = Hue::Direct;
                return Fill::Fountain(Box::new(Fountain { kind, stops, angle: fo.angle, offset: [fo.offset.x, -fo.offset.y], edge_pad: 0.0, hue, frame, full_turn: fo.once_round }));
            }
            let hue = match fo.blend_direction {
                td::style::ColorBlend::Clockwise => Hue::Clockwise,
                td::style::ColorBlend::CounterClockwise => Hue::CounterClockwise,
                _ => Hue::Direct,
            };
            // TraceDraw's offsets are Y up; Curvexa's page is Y down.
            Fill::Fountain(Box::new(Fountain { kind, stops, angle: fo.angle, offset: [fo.offset.x, -fo.offset.y], edge_pad: fo.edge_pad, hue, frame, full_turn: fo.once_round }))
        }
        td::Fill::Fountain(fo) => fo.stops.first().map_or(Fill::None, |s| Fill::Solid(color(s.color))),
        td::Fill::Pattern(td::style::Pattern::TwoColor { tile, front, back, size_mm, placement }) => {
            // TraceDraw gives the tile as a shape to sample; it is Y up, so rows run bottom to top.
            let rows = (0..16)
                .rev()
                .map(|y| (0..16).map(|x| if tile.front((x as f64 + 0.5) / 16.0, (y as f64 + 0.5) / 16.0) { '#' } else { '.' }).collect())
                .collect();
            let tile = curvexa_core::pattern::Tile::TwoColor { rows, fore: color(*front), back: Some(color(*back)) };
            Fill::Pattern(Box::new(curvexa_core::pattern::Pattern { angle: placement.rotation, ..curvexa_core::pattern::Pattern::new(tile, *size_mm, *size_mm) }))
        }
        td::Fill::Mesh(m) if !m.nodes.is_empty() => {
            use curvexa_core::mesh::{Mesh, Node};
            let pt = |p: td::Point| kurbo::Point::new(p.x, p.y);
            let nodes = m.nodes.iter().map(|n| Node { pos: pt(n.pos), color: color(n.color), alpha: n.alpha as f64, handles: n.handles.map(|h| h.map(pt)) }).collect();
            Fill::Mesh(Box::new(Mesh { rows: m.rows, cols: m.cols, nodes }))
        }
        td::Fill::Texture(t) => {
            use curvexa_core::texture::{Kind, Texture};
            let kind = match t.kind {
                td::style::TextureKind::Marble => Kind::Marble,
                td::style::TextureKind::Wood => Kind::Wood,
                td::style::TextureKind::Noise => Kind::Noise,
                td::style::TextureKind::Clouds => Kind::Clouds,
                _ => {
                    report.note("holographic textures drawn as clouds");
                    Kind::Clouds
                }
            };
            Fill::Texture(Texture { kind, a: color(t.color_a), b: color(t.color_b), scale: t.scale, seed: t.seed, angle: 0.0, softness: 0.0, detail: 5 })
        }
        td::Fill::Pattern(td::style::Pattern::Bitmap { png, width_px, height_px, size_mm, placement }) => {
            let (w, h) = placement.size.map_or((*size_mm, size_mm * *height_px as f64 / (*width_px).max(1) as f64), |s| (s.width, s.height));
            let tile = curvexa_core::pattern::Tile::Bitmap { png: png.arc().clone() };
            Fill::Pattern(Box::new(curvexa_core::pattern::Pattern { angle: placement.rotation, ..curvexa_core::pattern::Pattern::new(tile, w, h) }))
        }
        td::Fill::Pattern(td::style::Pattern::Vector { shapes, tile, placement }) => {
            // Tile shapes are in millimetres with Y up from the tile's bottom-left corner.
            let flip = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, tile.height]);
            let mut ids = 1;
            let shapes: Vec<Shape> = shapes.iter().filter_map(|s| convert(s, flip, Affine::IDENTITY, &mut ids, report)).collect();
            let (w, h) = (tile.width.max(0.01), tile.height.max(0.01));
            let tile = curvexa_core::pattern::Tile::Vector { shapes, cell: [w, h] };
            Fill::Pattern(Box::new(curvexa_core::pattern::Pattern { angle: placement.rotation, ..curvexa_core::pattern::Pattern::new(tile, w, h) }))
        }
        _ => {
            report.note("procedural (PostScript) fills replaced by grey");
            Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 0.3))
        }
    }
}

/// A TraceDraw text span as an Curvexa span. Font and size are only kept
/// where they differ from the text's first span, which sets the object's own.
/// Paragraph settings, in the text's own space (millimetres); `size` is the type size there.
fn paragraph(p: &td::ParagraphStyle, on_path: Option<&td::document::TextOnPath>, frame: Option<td::Size>, first: &td::TextSpan, size: f64, align: Align, report: &mut Report) -> curvexa_core::text::Para {
    use curvexa_core::text;
    use td::document::LeadingUnit;
    let (up, down) = text::reach(&first.font_family, first.bold, first.italic);
    let space = text::width(" ", &first.font_family, size);
    let mut out = text::Para {
        line_spacing: match p.leading_unit {
            LeadingUnit::PercentCharHeight => p.leading_pct / 100.0 * (up + down),
            LeadingUnit::Points => p.leading_pct / MM / size.max(1e-9),
            LeadingUnit::PercentPointSize => p.leading_pct / 100.0,
        }
        .max(0.01),
        char_spacing: p.char_spacing_pct / 100.0 * space,
        // Letter spacing stays out of CorelDRAW's spaces, and of the letters beside them.
        word_spacing: (p.word_spacing_pct / 100.0 - 1.0 - if p.char_spacing_pct != 0.0 { 2.0 * p.char_spacing_pct / 100.0 } else { 0.0 }) * space,
        ..Default::default()
    };
    if let Some(f) = frame {
        (out.indent_left, out.indent_first, out.indent_right) = (p.left_indent, p.first_line_indent, p.right_indent);
        (out.columns, out.gutter, out.frame_height) = (if p.columns > 1 { p.columns } else { 0 }, p.gutter, f.height);
        out.drop_cap = if p.drop_cap_lines > 1 { p.drop_cap_lines } else { 0 };
        out.cap_gap = p.drop_cap_gap.filter(|_| out.drop_cap > 0);
        out.tabs = p.tabs.iter().map(|t| t.pos).filter(|t| *t > 0.0).collect();
        if out.columns == 0 {
            out.gutter = 0.0;
        }
        out.space_after = space_between(p, p, (up + down) * size, out.line_height(size));
        // What CorelDRAW starts from, unless the file says otherwise.
        out.min_space = p.word_range_pct.map_or(0.6, |r| r.0 / 100.0).clamp(0.0, 1.0);
        // Spaces without a limit go with it (CorelDRAW's own stop at 300 %).
        out.squeeze_as_needed = out.min_space > 0.0 && out.min_space < 1.0 && p.word_range_pct.is_some_and(|r| r.1 >= 5_000.0);
        if p.bullets {
            let (l, offset) = list(&p.bullet_char, &p.bullet, p.bullet_indent, &first.font_family, size);
            out.list = Some(l);
            out.indent_left += offset;
        }
    }
    if let Some(f) = on_path {
        // Centred text here shares the room after the offset out on both sides: the offset counts half.
        let centred = align == Align::Center;
        if f.distance.abs() > 1e-6 {
            report.note("texts on a path set back onto the path itself");
        }
        out.on_path = Some(text::OnPath { path: Affine::FLIP_Y * f.path.clone(), offset: if centred { 2.0 * f.offset } else { f.offset } });
        (out.path_mirror_h, out.path_mirror_v) = (f.mirror != f.mirror_h, f.mirror != f.mirror_v);
    }
    out
}

/// Room between two paragraphs besides the line spacing `leading`. In the character height `line`, the larger
/// of the space after the one and before the other is the whole step from line to line (measured in CorelDRAW 2018).
fn space_between(above: &td::ParagraphStyle, below: &td::ParagraphStyle, line: f64, leading: f64) -> f64 {
    match (below.space_before_pct, above.space_after_pct) {
        (None, None) => below.space_before + above.space_after,
        (before, after) => before.unwrap_or(100.0).max(after.unwrap_or(0.0)) / 100.0 * line - leading,
    }
}

/// A bullet's setting, and how far it stands from the frame's edge.
fn list(ch: &str, look: &td::document::BulletStyle, gap: f64, font: &str, size: f64) -> (curvexa_core::text::List, f64) {
    let font = look.font.clone().unwrap_or_else(|| font.into());
    let scale = look.size_pct / 100.0;
    // The room counts from the bullet's right edge.
    let indent = curvexa_core::text::width(ch, &font, size * scale) + gap;
    // As text goes out from here: a plain bullet.
    let (ch, font, scale) = if ch == "\u{b7}" && font == "Symbol" { ("\u{2022}", String::new(), scale / 0.88) } else { (ch, font, scale) };
    (curvexa_core::text::List { bullet: ch.into(), indent, scale, font, ..Default::default() }, look.offset)
}

fn text_span(sp: &td::TextSpan, first: &td::TextSpan, report: &mut Report) -> TextSpan {
    use td::document::{LineStyle, TextPosition};
    let color = match &sp.fill {
        Some(td::Fill::Solid(c)) => Some(color(*c)),
        Some(_) => {
            report.note("character fountain/pattern fills drawn in the object's fill");
            None
        }
        None => None,
    };
    let text = sp.text.replace("\r\n", "\n").replace('\r', "\n");
    TextSpan {
        text: if sp.all_caps { text.to_uppercase() } else { text },
        font: (sp.font_family != first.font_family).then(|| sp.font_family.clone()),
        size: (sp.size_pt != first.size_pt).then_some(sp.size_pt / MM),
        bold: sp.bold,
        italic: sp.italic,
        script: match sp.position {
            TextPosition::Normal => Script::Normal,
            TextPosition::Superscript => Script::Super,
            TextPosition::Subscript => Script::Sub,
        },
        shift: sp.baseline_shift_pt / MM,
        tracking: sp.tracking_pct / 100.0,
        color,
        angle: sp.angle_deg,
        hscale: sp.width_pct / 100.0 - 1.0,
        offset_x: sp.offset_x_pct / 100.0,
        underline: sp.underline != LineStyle::None,
        strike: sp.strikethrough != LineStyle::None,
        overline: false,
        no_list: false,
        align: None,
        apart: None,
    }
}

/// One end's arrowhead, measured by drawing it with TraceDraw on a straight
/// test line ending at the origin, then turned into Curvexa's frame (tip at
/// the origin, line from -x, Y down, points). `k` converts millimetres to points.
fn arrow(st: &td::Stroke, start: bool, k: f64) -> Option<Arrow> {
    let mut only = st.clone();
    if start {
        (only.end_arrow, only.share_arrowheads) = (td::Arrowhead::None, false);
    } else {
        only.start_arrow = td::Arrowhead::None;
    }
    let mut line = BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((if start { 1000.0 } else { -1000.0 }, 0.0));
    if !start {
        line = line.reverse_subpaths();
    }
    let head = td::arrowhead_paths(&line, &only).into_iter().next()?;
    // The cut: where TraceDraw ends the line short of the tip.
    let cut = td::arrowhead_stroke_path(&line, &only).map_or(0.0, |cut| {
        let ends: Vec<_> = cut.elements().iter().filter_map(|e| e.end_point()).collect();
        let tip_side = if start { ends.first() } else { ends.last() };
        tip_side.map_or(0.0, |p| p.x.abs())
    });
    // Start heads point along -x: turn half round; both then flip Y (mm Y up -> points Y down).
    let to_ours = if start { Affine::scale_non_uniform(-k, k) } else { Affine::scale_non_uniform(k, -k) };
    Some(Arrow { head: to_ours * head, cut: cut * k })
}

/// CorelDRAW merge modes Curvexa has; the rest become the nearest one.
fn merge_mode(m: td::live::MergeMode, report: &mut Report) -> curvexa_core::Blend {
    use curvexa_core::Blend as B;
    use td::live::MergeMode as M;
    match m {
        M::Normal | M::Behind => B::Normal,
        M::Multiply => B::Multiply,
        M::Screen => B::Screen,
        M::Overlay => B::Overlay,
        M::IfDarker => B::Darken,
        M::IfLighter => B::Lighten,
        M::ColorDodge => B::ColorDodge,
        M::ColorBurn => B::ColorBurn,
        M::HardLight => B::HardLight,
        M::SoftLight => B::SoftLight,
        M::Difference => B::Difference,
        M::Exclusion => B::Exclusion,
        M::Hue => B::Hue,
        M::Saturation => B::Saturation,
        M::Color => B::Color,
        M::Lightness => B::Luminosity,
        M::Subtract => B::Subtract,
        M::Texturize => B::Texturize,
        M::Add => B::Add,
        _ => {
            report.note("transparency merge modes drawn as Normal");
            B::Normal
        }
    }
}

/// Every subpath ends with ClosePath.
pub(crate) fn force_closed(p: &BezPath) -> BezPath {
    let mut out = BezPath::with_capacity(p.elements().len() + 1);
    let mut open = false;
    for el in p.iter() {
        match el {
            PathEl::MoveTo(_) if open => out.close_path(),
            PathEl::ClosePath if !open => continue,
            _ => {}
        }
        open = !matches!(el, PathEl::ClosePath);
        out.push(el);
    }
    if open {
        out.close_path();
    }
    curvexa_core::close_subpaths(&out)
}

/// `outer` maps the shape's parent space to Curvexa space (the page flip for
/// top-level shapes); `acc` is the parent's accumulated TraceDraw transform.
fn convert(s: &td::Shape, outer: Affine, acc: Affine, next_id: &mut u64, report: &mut Report) -> Option<Shape> {
    let mut out = convert_kind(s, outer, acc, next_id, report)?;
    out.shadow = s.shadow.as_ref().map(|sh| shadow(sh, report));
    Some(out)
}

/// A flat drop shadow. TraceDraw offsets are page millimetres with Y up.
fn shadow(sh: &td::Shadow, report: &mut Report) -> curvexa_core::Shadow {
    if sh.perspective.is_some() {
        report.note("perspective shadows drawn flat");
    }
    if sh.feather_direction != td::shadow::FeatherDirection::Middle || sh.feather_edges != td::shadow::FeatherEdges::Linear {
        report.note("shadow feather direction/edges drawn as standard");
    }
    curvexa_core::Shadow {
        dx: sh.offset.x * MM,
        dy: -sh.offset.y * MM,
        blur: sh.blur * MM,
        color: color(sh.color),
        opacity: sh.opacity,
        blend: merge_mode(sh.merge, report),
    }
}

fn convert_kind(s: &td::Shape, outer: Affine, acc: Affine, next_id: &mut u64, report: &mut Report) -> Option<Shape> {
    if !s.visible {
        report.note("hidden objects left out");
        return None;
    }
    let world = acc * s.transform;
    let mut fill = fill(&s.fill, report);
    let mut even_odd = matches!(s.fill_rule, td::shaping::FillRule::EvenOdd);
    let (geometry, local) = match &s.kind {
        td::ShapeKind::Rect { rect, radius, corners: None } => {
            (Geometry::Rect { w: rect.width(), h: rect.height(), radius: *radius }, Affine::translate(rect.origin().to_vec2()))
        }
        td::ShapeKind::Ellipse { rect, arc: None } => {
            (Geometry::Ellipse { rx: rect.width() / 2.0, ry: rect.height() / 2.0 }, Affine::translate(rect.center().to_vec2()))
        }
        td::ShapeKind::Ellipse { arc: Some(a), .. } if !a.pie => {
            fill = Fill::None; // An arc is an open curve too; only a pie is a closed shape.
            (Geometry::Path(s.local_path()), Affine::IDENTITY)
        }
        td::ShapeKind::Path { path, closed } => {
            if !closed {
                fill = Fill::None; // CorelDRAW never fills open curves.
            }
            // A curve with any ClosePath closes subpath by subpath; one without closes all of them.
            let per_subpath = path.elements().iter().any(|e| matches!(e, PathEl::ClosePath));
            let geometry = match (closed, per_subpath) {
                (true, false) => force_closed(path),
                _ => curvexa_core::close_subpaths(path),
            };
            (Geometry::Path(geometry), Affine::IDENTITY)
        }
        td::ShapeKind::Text { spans, origin, frame, align, para, on_path } => {
            let first = spans.first()?;
            let whole = td::paragraphs::ParagraphFormat::of(*align, para);
            let mut out: Vec<TextSpan> = spans.iter().map(|sp| text_span(sp, first, report)).collect();
            even_odd = false;
            // Text outlines are Y down; this local space is Y up, so flip them back.
            // Sizes are in this local space's units: millimetres.
            let aligned = |a: td::document::TextAlign| match a {
                td::document::TextAlign::Center => Align::Center,
                td::document::TextAlign::Right => Align::Right,
                td::document::TextAlign::Justify | td::document::TextAlign::ForceJustify if frame.is_some() => Align::Justify,
                _ => Align::Left,
            };
            let align = aligned(*align);
            for (sp, o) in spans.iter().zip(&mut out) {
                o.align = sp.paragraph.as_ref().map(|f| aligned(f.align)).filter(|a| *a != align);
            }
            let (font, size) = (first.font_family.clone(), first.size_pt / MM);
            let wrap = frame.map(|f| f.width);
            let style = para;
            let mut para = paragraph(style, on_path.as_ref(), *frame, first, size, align, report);
            if spans.iter().any(|sp| sp.paragraph.is_some()) {
                let look = |sp: &td::TextSpan| td::paragraphs::ParagraphFormat { align: whole.align, leading_pct: 0.0, leading_unit: Default::default(), space_before: 0.0, space_after: 0.0, space_before_pct: None, space_after_pct: None, first_line_indent: 0.0, left_indent: 0.0, right_indent: 0.0, bullets: false, bullet_char: String::new(), bullet_indent: 0.0, bullet: Default::default(), ..sp.paragraph.as_deref().unwrap_or(&whole).clone() };
                if spans.windows(2).any(|w| look(&w[0]) != look(&w[1])) {
                    report.note("texts whose paragraphs have their own tabs, drop caps or letter spacing, all in the first one's settings");
                }
                // Paragraphs without a bullet stay out of the list.
                let all = para.list.is_some();
                let any = all || spans.iter().any(|sp| sp.paragraph.as_ref().is_some_and(|f| f.bullets));
                for (sp, o) in spans.iter().zip(&mut out).filter(|_| any) {
                    let own = sp.paragraph.as_ref();
                    o.no_list = !own.map_or(all, |f| f.bullets);
                    if let (None, Some(f)) = (&para.list, own.filter(|f| f.bullets)) {
                        para.list = Some(list(&f.bullet_char, &f.bullet, f.bullet_indent, &font, size).0);
                    }
                }
            }
            // Paragraphs with their own spacing and indents.
            let sizes = spans.windows(2).any(|w| (w[0].size_pt, &w[0].font_family, w[0].bold, w[0].italic) != (w[1].size_pt, &w[1].font_family, w[1].bold, w[1].italic));
            if on_path.is_none() && (sizes || spans.iter().any(|sp| sp.paragraph.is_some())) {
                let style_at = |at: usize| {
                    let mut left = at;
                    let sp = spans.iter().zip(&out).find(|(_, o)| { let n = o.text.chars().count(); let here = left < n; left = left.saturating_sub(n); here });
                    let mut p = style.clone();
                    sp.and_then(|s| s.0.paragraph.as_ref()).unwrap_or(&Box::new(whole.clone())).apply_to(&mut p);
                    p
                };
                let (mut own, mut at, mut above) = (vec![], 0, None);
                let chars: String = out.iter().map(|sp| sp.text.as_str()).collect();
                for words in chars.split_inclusive('\n') {
                    let p = style_at(at);
                    let n = words.chars().count();
                    // Lines are as high as most of the paragraph's letters; the first one also goes by the depth of the line above.
                    let runs = curvexa_core::text::slice(&out, at..at + n);
                    let look = runs.iter().rev().max_by_key(|r| r.text.trim().chars().count()).unwrap_or(&out[0]);
                    let (up, down) = curvexa_core::text::reach(look.font.as_deref().unwrap_or(&font), look.bold, look.italic);
                    let (up, down) = (up * look.size.unwrap_or(size), down * look.size.unwrap_or(size));
                    let set = paragraph(&p, None, *frame, first, size, align, report);
                    let mut a = set.apart();
                    let lines = |down: f64| if p.leading_unit == td::document::LeadingUnit::PercentCharHeight { p.leading_pct / 100.0 * (up + down) } else { set.line_height(size) };
                    let (depth, before) = above.unwrap_or((down, p.clone()));
                    // Lines of artistic text are paragraphs parted by the line spacing alone.
                    a.line_spacing = lines(if frame.is_some() { down } else { depth }) / size.max(1e-9);
                    a.space = if frame.is_some() { space_between(&before, &p, up + depth, lines(down)) } else { 0.0 };
                    own.push((at..at + n, a));
                    (at, above) = (at + n, Some((down, p)));
                }
                if let (Some(o), None) = (own.first(), &para.list) {
                    para.set_apart(o.1);
                }
                let text = para.apart();
                let same = |a: &curvexa_core::text::Apart| [a.line_spacing - text.line_spacing, a.space - text.space, a.indent_left - text.indent_left, a.indent_first - text.indent_first, a.indent_right - text.indent_right].iter().all(|d| d.abs() < 1e-4 * size);
                for (range, a) in own.into_iter().filter(|o| !same(&o.1)) {
                    out = curvexa_core::text::restyle(&out, range, |s| s.apart = Some(a));
                }
            }
            let text: String = out.iter().map(|sp| sp.text.as_str()).collect();
            // A frame hangs from its top left corner, its first baseline one letter height down.
            let at = match frame {
                Some(f) => {
                    let line = out.iter().scan(false, |over, sp| (!std::mem::replace(over, *over || sp.text.contains('\n'))).then_some(sp));
                    let up = line.map(|sp| sp.size.unwrap_or(size) * curvexa_core::text::reach(sp.font.as_deref().unwrap_or(&font), sp.bold, sp.italic).0).fold(0.0, f64::max);
                    kurbo::Vec2::new(origin.x + align.origin(f.width), origin.y + f.height - up)
                }
                None if on_path.is_some() => kurbo::Vec2::ZERO,
                None => origin.to_vec2(),
            };
            (Geometry::Text { text, font, size, spans: out, align, wrap, para }, Affine::translate(at) * Affine::FLIP_Y)
        }
        td::ShapeKind::Group { children } => {
            let kids: Vec<Shape> = children.iter().filter_map(|c| convert(c, Affine::IDENTITY, world, next_id, report)).collect();
            if kids.is_empty() {
                return None;
            }
            let mut g = Shape::new(Geometry::Group(kids), outer * s.transform);
            (g.id, g.stroke, g.opacity) = (take_id(next_id), None, s.opacity);
            return Some(g);
        }
        td::ShapeKind::ClipFrame { frame, contents } => {
            // A hidden frame still clips; it just draws nothing itself.
            let mut f = (**frame).clone();
            if !f.visible {
                (f.visible, f.fill, f.stroke) = (true, td::Fill::None, None);
            }
            let frame = Box::new(convert(&f, Affine::IDENTITY, world, next_id, report)?);
            let contents: Vec<Shape> = contents.iter().filter_map(|c| convert(c, Affine::IDENTITY, world, next_id, report)).collect();
            let mut pc = Shape::new(Geometry::Clip { frame, contents }, outer * s.transform);
            (pc.id, pc.stroke, pc.opacity) = (take_id(next_id), None, s.opacity);
            return Some(pc);
        }
        td::ShapeKind::Bitmap { rect, png, fx, .. } => {
            if fx.is_some() {
                report.note("bitmap effects left out");
            }
            // Top row at the rectangle's top; this local space is Y up.
            let geometry = Geometry::Image { w: rect.width(), h: rect.height(), png: png.arc().clone() };
            (geometry, Affine::translate((rect.x0, rect.y1)) * Affine::FLIP_Y)
        }
        td::ShapeKind::SymbolInstance { .. } => {
            // Drawn as a group of the definition (stretch zones applied); the link to it is not kept.
            report.note("symbol instances imported as groups");
            let children = SYMBOLS.with(|sy| s.expand(&sy.borrow()));
            let kids: Vec<Shape> = children.iter().filter_map(|c| convert(c, Affine::IDENTITY, world, next_id, report)).collect();
            if kids.is_empty() {
                return None;
            }
            let mut g = Shape::new(Geometry::Group(kids), outer * s.transform);
            (g.id, g.stroke, g.opacity) = (take_id(next_id), None, s.opacity);
            return Some(g);
        }
        td::ShapeKind::Table(_) => {
            report.note("tables imported as outlines only");
            (Geometry::Path(s.local_path()), Affine::IDENTITY)
        }
        // Rectangles with mixed corners, arcs/pies, polygons and stars: keep the exact outline.
        _ => (Geometry::Path(force_closed(&s.local_path())), Affine::IDENTITY),
    };
    // Transparency effects: blend mode and the mask's overall opacity.
    let (mut opacity, mut blend, mut tmask) = (s.opacity, curvexa_core::Blend::Normal, None);
    for e in &s.effects {
        match e {
            td::live::Effect::Transparency { mask, merge, .. } => {
                blend = merge_mode(*merge, report);
                let level = match mask {
                    td::Fill::Solid(c) => Some(c.to_rgb_f32()[1] as f64),
                    _ => None,
                };
                match (level, mask) {
                    (Some(v), _) => opacity *= v,
                    // Fountain, pattern, texture and bitmap masks: their lightness is the transparency.
                    (None, m) => match self::fill(m, report) {
                        Fill::None => report.note("transparency of an unknown kind left out"),
                        f => tmask = Some(Box::new(f)),
                    },
                }
            }
            _ => report.note("live effects left out"),
        }
    }
    // Pattern tiles start at the object's lower left corner and stand upright on the page. The
    // space of drawn shapes is Y up, that of the tiles Y down: such a shape is turned over.
    let (mut geometry, mut local) = (geometry, local);
    let mut tiled: Vec<&mut Fill> = [Some(&mut fill), tmask.as_deref_mut()].into_iter().flatten().filter(|f| matches!(f, Fill::Pattern(_))).collect();
    if !tiled.is_empty() {
        match &mut geometry {
            Geometry::Path(p) => {
                *p = Affine::FLIP_Y * std::mem::take(p);
                local *= Affine::FLIP_Y;
            }
            Geometry::Rect { h, .. } => local *= Affine::translate((0.0, *h)) * Affine::FLIP_Y,
            Geometry::Ellipse { .. } => local *= Affine::FLIP_Y,
            _ => {}
        }
        let b = kurbo::Shape::bounding_box(&geometry.to_local_path());
        for f in &mut tiled {
            if let Fill::Pattern(p) = f {
                p.origin = [b.x0, b.y1];
            }
        }
    }
    let stroke = s.stroke.as_ref().map(|st| {
        let scale = if st.scale_with_object {
            let c = world.as_coeffs();
            (c[0] * c[3] - c[1] * c[2]).abs().sqrt().max(1e-6)
        } else {
            1.0
        };
        let k = MM * scale;
        Stroke {
            color: color(st.color),
            width: st.width * k,
            dash: st.dash.clone(),
            dash_start: 0.0,
            cap: match st.cap {
                td::LineCap::Butt => Cap::Butt,
                td::LineCap::Round => Cap::Round,
                td::LineCap::Square => Cap::Square,
            },
            join: match st.join {
                td::LineJoin::Miter => Join::Miter,
                td::LineJoin::Round => Join::Round,
                td::LineJoin::Bevel => Join::Bevel,
            },
            start_arrow: arrow(st, true, k),
            end_arrow: arrow(st, false, k),
            behind: st.behind_fill,
            scale: st.scale_with_object,
            miter: 0.0,
            nib: (st.stretch < 0.995).then_some((st.stretch, -st.nib_angle)),
        }
    });
    let mut out = Shape { hidden: false, locked: false, path_cache: Default::default(), id: take_id(next_id), geometry, transform: outer * s.transform * local, fill, stroke, opacity, even_odd, blend, shadow: None, lens: None, lens_opts: Default::default(), overprint_fill: false, overprint_line: false, clip: vec![], fade: None, mask: tmask, mask_pieces: None, together: false, micron: None };
    if matches!(out.fill, Fill::Fountain(_)) || out.mask.is_some() {
        let b = out.bbox();
        if let Fill::Fountain(f) = &mut out.fill {
            f.settle(b);
        }
        // Two greys along a line or out from the middle are a plain fade; others stay a mask.
        if let Some(Fill::Fountain(f)) = out.mask.as_deref_mut() {
            use curvexa_core::fountain::Kind;
            f.settle(b);
            if let ([first, last], Kind::Linear | Kind::Radial) = (&f.stops[..], f.kind) {
                let share = |c| curvexa_core::cms::share(c).to_rgb()[1];
                let fade = curvexa_core::Fade { radial: f.kind == Kind::Radial, angle: f.angle, start: share(first.color), end: share(last.color) };
                if f.edge_pad == 0.0 && f.runs_like(&fade.fountain(b), b) {
                    (out.fade, out.mask) = (Some(fade), None);
                }
            }
        }
    }
    Some(out)
}

fn take_id(next: &mut u64) -> u64 {
    *next += 1;
    *next - 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    /// Bullets hang by their own width and the room after them; paragraphs without one keep to the edge.
    #[test]
    fn bullets_and_paragraph_spacing() {
        use td::paragraphs::ParagraphFormat;
        let bulleted = td::ParagraphStyle { bullets: true, bullet_char: "\u{2022}".into(), bullet_indent: 3.5, space_before_pct: Some(150.0), space_after_pct: Some(50.0), ..Default::default() };
        let read = |head: bool| {
            let mut spans = vec![td::TextSpan::new("one\n", "Arial", 12.0), td::TextSpan::new("two", "Arial", 12.0)];
            if head {
                spans[0].paragraph = Some(Box::new(ParagraphFormat { bullets: false, ..ParagraphFormat::of(td::document::TextAlign::Left, &bulleted) }));
            }
            let kind = td::ShapeKind::Text { spans, origin: td::Point::new(10.0, 10.0), frame: Some(td::Size::new(80.0, 40.0)), align: Default::default(), para: bulleted.clone(), on_path: None };
            let mut report = Report::default();
            let s = convert(&td::Shape::new(td::ShapeId(1), kind), Affine::IDENTITY, Affine::IDENTITY, &mut 1, &mut report).unwrap();
            assert!(report.approximations.is_empty(), "{report:?}");
            let (runs, font, size, align, para) = s.geometry.text_runs().unwrap();
            let c = curvexa_core::text::carets_para(&runs, font, size, para.line_height(size), align, &para);
            (curvexa_core::text::listed(&runs, &para), c[0].0, c[4].0, para.space_after / para.line_height(size))
        };
        let stop = curvexa_core::text::width("\u{2022}", "Arial", 12.0 / MM) + 3.5;
        let (n, a, b, gap) = read(false);
        assert!(n == 2 && (a - stop).abs() < 1e-9 && a == b && (gap - 0.5).abs() < 1e-9, "{n} {a} {b} {gap}");
        let (n, a, b, _) = read(true);
        assert!(n == 1 && a == 0.0 && (b - stop).abs() < 1e-9, "{n} {a} {b}");
    }

    /// Builds a drawing in TraceDraw's model, writes it as a real .cdr of
    /// several CorelDRAW versions with TraceDraw's writer, and imports it back.
    #[test]
    fn written_cdr_imports_with_positions_colours_and_holes() {
        let mut src = td::Document::new("t", td::Size::new(100.0, 50.0));
        // Rectangle 10..30 mm across, 10..20 mm up from the bottom.
        let mut rect = td::Shape::new(td::ShapeId(1), td::ShapeKind::Rect { rect: td::Rect::new(10.0, 10.0, 30.0, 20.0), radius: 0.0, corners: None });
        rect.fill = td::Fill::Solid(td::Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 });
        rect.stroke = Some(td::Stroke { width: 0.5, ..Default::default() });
        // Square with a square hole (even-odd), 60..90 mm across, 10..40 mm up.
        let mut ring = BezPath::new();
        for (a, b) in [(60.0, 90.0), (70.0, 80.0)] {
            ring.move_to((a, 10.0 + a - 60.0));
            ring.line_to((b, 10.0 + a - 60.0));
            ring.line_to((b, 40.0 - (a - 60.0)));
            ring.line_to((a, 40.0 - (a - 60.0)));
            ring.close_path();
        }
        let mut path = td::Shape::new(td::ShapeId(2), td::ShapeKind::Path { path: ring, closed: true });
        path.fill = td::Fill::Solid(td::Color::Rgb { r: 1.0, g: 0.0, b: 0.0 });
        path.stroke = None;
        // A label: "Fe" plain, "3+" raised and smaller (how CorelDRAW files carry
        // superscripts through this reader), " rich" italic and red.
        let mut sup = td::TextSpan::new("3+", "Arial", 8.0);
        sup.baseline_shift_pt = 4.0;
        let mut red = td::TextSpan::new(" rich", "Arial", 12.0);
        (red.italic, red.fill) = (true, Some(td::Fill::Solid(td::Color::Rgb { r: 1.0, g: 0.0, b: 0.0 })));
        let kind = td::ShapeKind::Text {
            spans: vec![td::TextSpan::new("Fe", "Arial", 12.0), sup, red],
            origin: td::Point::new(10.0, 45.0),
            frame: None,
            align: Default::default(),
            para: Default::default(),
            on_path: None,
        };
        let mut label = td::Shape::new(td::ShapeId(3), kind);
        (label.fill, label.stroke) = (td::Fill::Solid(td::Color::BLACK), None);
        // A dashed line with an arrow at its end, 10..40 mm across at 5 mm up.
        let mut l = BezPath::new();
        l.move_to((10.0, 5.0));
        l.line_to((40.0, 5.0));
        let mut line = td::Shape::new(td::ShapeId(4), td::ShapeKind::Path { path: l, closed: false });
        line.stroke = Some(td::Stroke { width: 0.5, dash: vec![4.0, 2.0], end_arrow: td::Arrowhead::Arrow, ..Default::default() });
        src.pages[0].layers[0].shapes = vec![rect, path, label, line];

        for version in [7, 14, 17, 20, 24] {
            let bytes = tracedraw_cdr::write::document_to_cdr_version(&src, version);
            let (doc, report) = import(&bytes).unwrap_or_else(|e| panic!("v{version}: {e}"));
            let page = &doc.pages[0];
            assert!((page.width - 100.0 * MM).abs() < 0.01 && (page.height - 50.0 * MM).abs() < 0.01, "v{version} page");
            let shapes = &page.layers[0].shapes;
            // Version 7 has no arrowhead attribute: TraceDraw writes the head as a separate curve.
            assert_eq!(shapes.len(), if version == 7 { 5 } else { 4 }, "v{version}: {report:?}");

            // Y flips: 10..20 mm up from the bottom is 30..40 mm down from the top.
            let b = shapes[0].bbox();
            let want = kurbo::Rect::new(10.0, 30.0, 30.0, 40.0);
            assert!((b.x0 - want.x0 * MM).abs() < 0.1 && (b.y0 - want.y0 * MM).abs() < 0.1 && (b.y1 - want.y1 * MM).abs() < 0.1, "v{version} rect {b:?}");
            assert_eq!(shapes[0].fill, Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), "v{version} CMYK kept");
            assert!((shapes[0].stroke.as_ref().unwrap().width - 0.5 * MM).abs() < 0.05, "v{version} outline width");

            // The hole stays empty, the frame is filled.
            let ring = &shapes[1];
            let probe = |x: f64, y_up: f64| ring.hit(kurbo::Point::new(x * MM, (50.0 - y_up) * MM), 0.01);
            assert!(probe(62.0, 25.0), "v{version} frame filled");
            assert!(!probe(75.0, 25.0), "v{version} hole empty");
            assert!(ring.to_path().area().abs() > 0.0);

            // The label keeps its three styled runs.
            let Geometry::Text { text, spans, .. } = &shapes[2].geometry else { panic!("v{version}: not text") };
            assert_eq!(text, "Fe3+ rich", "v{version}");
            assert_eq!(spans.len(), 3, "v{version}");
            // TraceDraw's writer does not write baseline shift, so only the size can round-trip here;
            // shifts are read from real CorelDRAW files.
            assert!(spans[1].size.is_some_and(|s| (s - 8.0 / MM).abs() < 1e-3), "v{version} smaller {:?}", spans[1]);
            assert!(spans[2].italic && spans[2].color == Some(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), "v{version} {:?}", spans[2]);
            assert_eq!(shapes[2].leaves().len(), 2, "v{version}: black and red pieces");

            // The line keeps its dashes and its arrowhead, which points right at x = 40 mm.
            let st = shapes[3].stroke.as_ref().unwrap();
            assert_eq!(st.dash, vec![4.0, 2.0], "v{version} dashes");
            if version == 7 {
                continue;
            }
            assert!(st.start_arrow.is_none() && st.end_arrow.is_some(), "v{version} arrows");
            let (_, heads) = curvexa_core::outline::arrows(&shapes[3].to_path(), st);
            let h = heads[0].bounding_box();
            assert!((h.x1 - 40.0 * MM).abs() < 0.2 && h.x0 < 40.0 * MM - 2.0, "v{version} head {h:?}");
            assert!(h.center().y > 44.0 * MM && h.center().y < 46.0 * MM, "v{version} head on the line {h:?}");
            // Open: no fill area.
            assert!(curvexa_core::outline::closed_only(&shapes[3].to_path()).elements().is_empty());
        }
    }

    /// A pattern's first tile stands upright in the object's lower left corner, as CorelDRAW draws it.
    #[test]
    fn pattern_tiles_start_at_the_lower_left() {
        let mut tri = kurbo::BezPath::new();
        tri.move_to((13.0, 21.0));
        tri.line_to((60.0, 21.0));
        tri.line_to((30.0, 70.0));
        tri.close_path();
        let r = td::Rect::new(13.0, 21.0, 60.0, 70.0);
        for kind in [td::ShapeKind::Rect { rect: r, radius: 0.0, corners: None }, td::ShapeKind::Ellipse { rect: r, arc: None }, td::ShapeKind::Path { path: tri, closed: true }] {
            let mut s = td::Shape::new(td::ShapeId(1), kind);
            let png = crate::psd::png(1, 1, &[9, 9, 9, 255]).unwrap();
            s.fill = td::Fill::Pattern(td::style::Pattern::Bitmap { png: png.into(), width_px: 1, height_px: 1, size_mm: 20.0, placement: Default::default() });
            let out = convert(&s, Affine::FLIP_Y, Affine::IDENTITY, &mut 1, &mut Report::default()).unwrap();
            assert_eq!(out.bbox(), kurbo::Rect::new(13.0, -70.0, 60.0, -21.0));
            let tiles: Vec<Affine> = out.leaves().iter().filter(|l| matches!(l.geometry, Geometry::Image { .. })).map(|l| l.transform).collect();
            assert!(tiles.iter().all(|t| t.as_coeffs()[3] > 0.0), "upright");
            assert!(tiles.iter().any(|t| (t.translation() - kurbo::Vec2::new(13.0, -41.0)).hypot() < 1e-9), "{tiles:?}");
        }
    }

    /// An ellipse's arc stays open and empty, its pie is closed and filled.
    #[test]
    fn arcs_are_open_and_pies_are_closed() {
        for pie in [false, true] {
            let arc = Some(td::document::EllipseArc { start_deg: 40.0, end_deg: 320.0, pie, inner: 0.0 });
            let mut s = td::Shape::new(td::ShapeId(1), td::ShapeKind::Ellipse { rect: td::Rect::new(0.0, 0.0, 40.0, 30.0), arc });
            s.fill = td::Fill::Solid(td::Color::rgb8(200, 0, 0));
            let out = convert(&s, Affine::IDENTITY, Affine::IDENTITY, &mut 1, &mut Report::default()).unwrap();
            assert_eq!(out.fill == Fill::None, !pie);
            assert_eq!(curvexa_core::outline::closed_only(&out.to_path()).elements().is_empty(), !pie);
        }
    }

    /// Shadows survive a .cdr written in versions with a shadow attribute.
    #[test]
    fn pantone_spots_from_coreldraw_2018() {
        // Two rectangles in PANTONE 286 C at 100% and 40%, saved by CorelDRAW 2018.
        let (doc, _) = import(include_bytes!("../tests/data/pantone286.cdr")).unwrap();
        assert_eq!(doc.inks.len(), 1);
        assert_eq!(doc.inks[0].name, "PANTONE 286 C");
        let tints: Vec<f64> = doc
            .shapes()
            .filter_map(|s| match s.fill {
                Fill::Solid(Color::Spot { ink, tint, .. }) if ink == doc.inks[0].id => Some((tint * 100.0).round()),
                _ => None,
            })
            .collect();
        assert_eq!(tints, [100.0, 40.0]);
    }

    #[test]
    fn written_cdr_keeps_drop_shadows() {
        let mut src = td::Document::new("t", td::Size::new(100.0, 50.0));
        let mut rect = td::Shape::new(td::ShapeId(1), td::ShapeKind::Rect { rect: td::Rect::new(10.0, 10.0, 30.0, 20.0), radius: 0.0, corners: None });
        rect.fill = td::Fill::Solid(td::Color::BLACK);
        // 2 mm right and 2 mm down (TraceDraw's Y is up), 1 mm feather, 60% opaque.
        rect.shadow = Some(td::Shadow { offset: td::Vec2::new(2.0, -2.0), blur: 1.0, opacity: 0.6, ..Default::default() });
        src.pages[0].layers[0].shapes = vec![rect];
        for version in [14, 17, 20, 24] {
            let (doc, report) = import(&tracedraw_cdr::write::document_to_cdr_version(&src, version)).unwrap();
            let shapes = &doc.pages[0].layers[0].shapes;
            assert_eq!(shapes.len(), 1, "v{version}: {report:?}");
            let sh = shapes[0].shadow.as_ref().unwrap_or_else(|| panic!("v{version}: shadow lost"));
            assert!((sh.dx - 2.0 * MM).abs() < 0.1 && (sh.dy - 2.0 * MM).abs() < 0.1, "v{version} offset {sh:?}");
            assert!((sh.opacity - 0.6).abs() < 0.02 && (sh.blur - 1.0 * MM).abs() < 0.2, "v{version} {sh:?}");
        }
    }
}
