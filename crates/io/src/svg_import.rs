//! SVG import. usvg reads the file (style sheets, symbols, units, markers and all) and gives
//! a plain tree; here that becomes Curvexa objects: paths, live text, pictures, fountain
//! fills, transparency, blend modes, PowerClips and masks.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::art::{self, Grad, Line, Spread};
use curvexa_core::{Blend, Color, Document, Fill, Geometry, Shape, Stroke, text};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use std::sync::Arc;
use usvg::fontdb;

#[derive(Default, Debug)]
pub struct Report {
    pub objects: usize,
    pub skipped: std::collections::BTreeMap<String, usize>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("SVG: {} objects", self.objects);
        for (k, n) in &self.skipped {
            s.push_str(&format!("; {n} {k}"));
        }
        s
    }
}

fn affine(t: usvg::Transform) -> Affine {
    Affine::new([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from))
}

fn colour(c: usvg::Color) -> Color {
    let v = |c: u8| c as f64 / 255.0;
    Color::Rgb { r: v(c.red), g: v(c.green), b: v(c.blue) }
}

fn outline(p: &usvg::tiny_skia_path::Path) -> BezPath {
    use usvg::tiny_skia_path::PathSegment as S;
    let pt = |p: usvg::tiny_skia_path::Point| Point::new(p.x as f64, p.y as f64);
    let mut out = BezPath::new();
    for s in p.segments() {
        match s {
            S::MoveTo(a) => out.move_to(pt(a)),
            S::LineTo(a) => out.line_to(pt(a)),
            S::QuadTo(a, b) => out.quad_to(pt(a), pt(b)),
            S::CubicTo(a, b, c) => out.curve_to(pt(a), pt(b), pt(c)),
            S::Close => out.close_path(),
        }
    }
    out
}

fn blend(b: usvg::BlendMode) -> Blend {
    use usvg::BlendMode as M;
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
        M::PlusLighter => Blend::Add,
    }
}

/// The family of `f` to use: the first one this computer has, else the first asked for.
fn family(f: &usvg::Font) -> String {
    use usvg::FontFamily as F;
    let db = text::fonts();
    let name = |f: &F| match f {
        F::Serif => db.family_name(&fontdb::Family::Serif).to_string(),
        F::SansSerif => db.family_name(&fontdb::Family::SansSerif).to_string(),
        F::Cursive => db.family_name(&fontdb::Family::Cursive).to_string(),
        F::Fantasy => db.family_name(&fontdb::Family::Fantasy).to_string(),
        F::Monospace => db.family_name(&fontdb::Family::Monospace).to_string(),
        F::Named(n) => n.to_string(),
    };
    let names: Vec<String> = f.families().iter().map(name).collect();
    let have = |n: &String| db.faces().any(|x| x.families.iter().any(|(m, _)| m.eq_ignore_ascii_case(n)));
    names.iter().find(|n| have(n)).or(names.first()).cloned().unwrap_or_else(|| "Arial".into())
}

#[derive(Default)]
struct Reader {
    report: Report,
    /// The last gradient painted and where, for telling a mask that is only a gradient.
    grad: Option<(Rect, Grad)>,
}

/// The shadow a group's filter comes to, when it is only that and is not cut off; `m` puts the
/// group's inside on the page.
fn shadow(g: &usvg::Group, m: Affine) -> Option<curvexa_core::Shadow> {
    use usvg::filtra_types::{Input, Primitive};
    let [f] = g.filters() else { return None };
    let [n] = f.nodes() else { return None };
    let Primitive::DropShadow(d) = &n.primitive else { return None };
    let ([Input::SourceGraphic], [a, b, c, e, ..]) = (n.inputs.as_slice(), m.as_coeffs()) else { return None };
    let k = m.determinant().abs().sqrt();
    let even = (a.hypot(b) - k).abs() < 0.01 * k && (c.hypot(e) - k).abs() < 0.01 * k && (d.std_dev_x - d.std_dev_y).abs() < 0.01 * d.std_dev_x.max(0.1);
    let (own, seen) = (g.stroke_bounding_box()?, f.subregions()[0]);
    let far = 2.5 * d.std_dev_x;
    let whole = own.left() + (d.dx - far).min(0.0) >= seen.x && own.top() + (d.dy - far).min(0.0) >= seen.y && own.right() + (d.dx + far).max(0.0) <= seen.x + seen.width && own.bottom() + (d.dy + far).max(0.0) <= seen.y + seen.height;
    let off = m * Point::new(d.dx as f64, d.dy as f64) - m * Point::ZERO;
    // A shadow's feather spreads 1.7 times as far as the blur is measured.
    (even && whole).then(|| curvexa_core::Shadow { dx: off.x, dy: off.y, blur: 1.7 * d.std_dev_x as f64 * k, color: Color::Rgb { r: d.color.r as f64, g: d.color.g as f64, b: d.color.b as f64 }, opacity: (d.opacity * d.color.a) as f64, blend: Blend::Normal })
}

impl Reader {
    fn note(&mut self, what: &str) {
        *self.report.skipped.entry(what.into()).or_default() += 1;
    }

    /// `path` (on the page) painted with `paint`, whose own space `m` puts on the page.
    fn paint(&mut self, path: &BezPath, even_odd: bool, paint: &usvg::Paint, opacity: f64, m: Affine) -> Vec<Shape> {
        let grad = |g: &usvg::BaseGradient, line: Line| Grad {
            place: m * affine(g.transform()),
            line,
            stops: g.stops().iter().map(|s| (s.offset().get() as f64, [s.color().red as f64 / 255.0, s.color().green as f64 / 255.0, s.color().blue as f64 / 255.0, s.opacity().get() as f64])).collect(),
            spread: match g.spread_method() {
                usvg::SpreadMethod::Pad => Spread::Pad,
                usvg::SpreadMethod::Reflect => Spread::Reflect,
                usvg::SpreadMethod::Repeat => Spread::Repeat,
            },
        };
        let p = |x: f32, y: f32| Point::new(x as f64, y as f64);
        let g = match paint {
            usvg::Paint::Color(c) => return vec![art::solid(path, even_odd, colour(*c), opacity)],
            usvg::Paint::LinearGradient(g) => grad(g, Line::Linear(p(g.x1(), g.y1()), p(g.x2(), g.y2()))),
            // ponytail: the focus of a radial gradient is taken to be its centre.
            usvg::Paint::RadialGradient(g) => grad(g, Line::Radial(p(g.cx(), g.cy()), g.fr().get() as f64, g.r().get() as f64)),
            usvg::Paint::Pattern(t) => {
                let mut tile = vec![];
                self.children(t.root(), Affine::IDENTITY, &mut tile);
                let r = t.rect();
                let cell = Rect::new(r.left() as f64, r.top() as f64, r.right() as f64, r.bottom() as f64);
                let tile = art::clip(&cell.to_path(0.1), false, tile);
                let place = m * affine(t.transform());
                return match art::tiled(path, even_odd, &tile, cell, (cell.width(), cell.height()), place) {
                    Some(mut v) => {
                        v.iter_mut().for_each(|s| s.opacity *= opacity);
                        v
                    }
                    None => {
                        self.note("patterns with too many tiles left out");
                        vec![]
                    }
                };
            }
        };
        self.grad = Some((path.bounding_box(), g.clone()));
        let mut v = g.paint(path, even_odd);
        v.iter_mut().for_each(|s| s.opacity *= opacity);
        v
    }

    fn path(&mut self, p: &usvg::Path, m: Affine, out: &mut Vec<Shape>) {
        if !p.is_visible() {
            return;
        }
        let path = m * outline(p.data());
        if path.elements().len() < 2 {
            return;
        }
        let even_odd = p.fill().is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd);
        let fill = p.fill().map_or(vec![], |f| self.paint(&path, even_odd, f.paint(), f.opacity().get() as f64, m));
        let Some(k) = p.stroke() else {
            out.extend(fill);
            return;
        };
        let width = k.width().get() as f64 * m.determinant().abs().sqrt();
        let c = match k.paint() {
            usvg::Paint::Color(c) => Some(colour(*c)),
            _ => None,
        };
        let mut st = Stroke::solid(c.unwrap_or(Color::BLACK), width);
        st.cap = match k.linecap() {
            usvg::LineCap::Butt => curvexa_core::Cap::Butt,
            usvg::LineCap::Round => curvexa_core::Cap::Round,
            usvg::LineCap::Square => curvexa_core::Cap::Square,
        };
        st.join = match k.linejoin() {
            usvg::LineJoin::Round => curvexa_core::Join::Round,
            usvg::LineJoin::Bevel => curvexa_core::Join::Bevel,
            _ => curvexa_core::Join::Miter,
        };
        st.miter = (2.0 * (1.0 / k.miterlimit().get().max(1.0) as f64).asin()).to_degrees();
        st.dash = k.dasharray().map_or(vec![], |d| d.iter().map(|v| *v as f64 / (k.width().get() as f64)).collect());
        st.dash_start = k.dashoffset() as f64 / k.width().get() as f64;
        if c.is_none() {
            // A line of many colours is the area it covers, painted.
            let area = art::line_area(path, st);
            out.extend(fill);
            out.extend(self.paint(&area, false, k.paint(), k.opacity().get() as f64, m));
        } else if k.opacity().get() < 1.0 || p.paint_order() == usvg::PaintOrder::StrokeAndFill {
            let mut line = art::filled_and_stroked(path, even_odd, vec![], Some(st)).remove(0);
            line.opacity = k.opacity().get() as f64;
            if p.paint_order() == usvg::PaintOrder::StrokeAndFill {
                out.push(line);
                out.extend(fill);
            } else {
                out.extend(fill);
                out.push(line);
            }
        } else {
            out.extend(art::filled_and_stroked(path, even_odd, fill, Some(st)));
        }
    }

    /// Text as live text when it is plain enough, else as its outlines.
    fn text(&mut self, t: &usvg::Text, m: Affine, out: &mut Vec<Shape>) {
        let simple = starts(t).is_some() && t.rotate().iter().all(|a| *a == 0.0) && t.writing_mode() == usvg::WritingMode::LeftToRight && t.chunks().iter().all(|c| {
            matches!(c.text_flow(), usvg::TextFlow::Linear) && c.spans().iter().all(|s| {
                matches!(s.fill().map(|f| f.paint()), Some(usvg::Paint::Color(_))) && s.stroke().is_none() && s.is_visible() && s.baseline_shift().iter().all(|b| matches!(b, usvg::BaselineShift::Baseline)) && s.text_length().is_none() && !s.small_caps()
            }) && c.spans().iter().all(|s| !spaced(c, s) || (s.word_spacing() - word_spacing(c)).abs() < 0.002 * s.font_size().get())
        });
        if !simple {
            self.children(t.flattened(), m, out);
            return;
        }
        // Set by another line than the one letters stand on (the middle, the top ...): moved as far as the outlines are.
        let off = |s: &usvg::TextSpan| s.dominant_baseline() != usvg::DominantBaseline::Auto || s.alignment_baseline() != usvg::AlignmentBaseline::Auto;
        if t.chunks().iter().flat_map(|c| c.spans()).any(off) {
            let (mut live, mut drawn) = (vec![], vec![]);
            live_text(t, m, &mut live, true);
            self.children(t.flattened(), m, &mut drawn);
            let top = |v: &[Shape]| v.iter().map(Shape::bbox).reduce(|a, b| a.union(b));
            // The line of letters may be turned: measured upright.
            let up = Affine::rotate(-m.as_coeffs()[1].atan2(m.as_coeffs()[0]));
            let turned = |v: &[Shape]| top(&v.iter().map(|s| Shape { transform: up * s.transform, ..s.clone() }).collect::<Vec<_>>());
            if let (Some(a), Some(b)) = (turned(&live), turned(&drawn)) {
                let by = up.inverse() * Affine::translate((0.0, b.center().y - a.center().y)) * up;
                live.iter_mut().for_each(|s| s.transform = by * s.transform);
            }
            out.append(&mut live);
            return;
        }
        // Lines that wrap in a frame just as they stand are a paragraph; others stay lines.
        let mut lines = vec![];
        live_text(t, m, &mut lines, false);
        if lines.len() > 1 {
            crate::paragraphs::join(&mut lines);
            if lines.iter().any(|s| matches!(s.geometry, Geometry::Text { wrap: Some(_), .. })) {
                if let Some(s) = crate::paragraphs::one_frame(&lines) {
                    out.push(s);
                    return;
                }
                let mut texts = vec![];
                live_text(t, m, &mut texts, true);
                out.append(if texts.len() < lines.len() { &mut texts } else { &mut lines });
                return;
            }
        }
        live_text(t, m, out, true);
    }

    fn image(&mut self, i: &usvg::Image, m: Affine, out: &mut Vec<Shape>) {
        if !i.is_visible() {
            return;
        }
        let bytes = match i.kind() {
            usvg::ImageKind::SVG(t) => return self.children(t.root(), m, out),
            usvg::ImageKind::JPEG(b) | usvg::ImageKind::PNG(b) | usvg::ImageKind::GIF(b) | usvg::ImageKind::WEBP(b) => b,
        };
        let size = i.size();
        let place = m * Affine::scale_non_uniform(size.width() as f64, size.height() as f64);
        let made = image::load_from_memory(bytes).ok().and_then(|p| {
            let p = p.to_rgba8();
            art::picture(p.width(), p.height(), p.as_raw(), place)
        });
        match made {
            Some(s) => out.push(s),
            None => self.note("pictures in a form this reader can't decode left out"),
        }
    }

    /// Everything a clip path lets through, as one path.
    fn clip_area(c: &usvg::ClipPath, m: Affine) -> (BezPath, bool) {
        fn gather(g: &usvg::Group, m: Affine, area: &mut BezPath, rules: &mut Vec<bool>) {
            for n in g.children() {
                match n {
                    usvg::Node::Group(g) => gather(g, m * affine(g.transform()), area, rules),
                    usvg::Node::Path(p) => {
                        area.extend(art::force_closed(&(m * outline(p.data()))));
                        rules.push(p.fill().is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd));
                    }
                    usvg::Node::Text(t) => gather(t.flattened(), m, area, rules),
                    usvg::Node::Image(_) => {}
                }
            }
        }
        let (mut area, mut rules) = (BezPath::new(), vec![]);
        gather(c.root(), m * affine(c.transform()), &mut area, &mut rules);
        (area, rules == [true])
    }

    fn children(&mut self, g: &usvg::Group, m: Affine, out: &mut Vec<Shape>) {
        for n in g.children() {
            match n {
                usvg::Node::Group(g) if !g.filters().is_empty() && shadow(g, m * affine(g.transform())).is_none() => self.filtered(n, g, m, out),
                usvg::Node::Group(g) => self.group(g, m, out),
                usvg::Node::Path(p) => self.path(p, m, out),
                usvg::Node::Image(i) => self.image(i, m, out),
                usvg::Node::Text(t) => self.text(t, m, out),
            }
        }
    }

    /// A group with a filter that is no plain shadow (a blur, say): a picture of it as drawn.
    fn filtered(&mut self, n: &usvg::Node, g: &usvg::Group, m: Affine, out: &mut Vec<Shape>) {
        self.note("filter effects brought in as pictures");
        let (Some(area), Some(at)) = (g.layer_bounding_box(), n.abs_layer_bounding_box()) else { return };
        let b = (m * affine(g.transform())).transform_rect_bbox(Rect::new(area.left() as f64, area.top() as f64, area.right() as f64, area.bottom() as f64));
        // 200 dots an inch, coarser when very large.
        let k = (2000.0 / b.width().max(b.height())).min(200.0 / 72.0);
        let (w, h) = ((b.width() * k).ceil().max(1.0), (b.height() * k).ceil().max(1.0));
        let Some(mut pm) = resvg::tiny_skia::Pixmap::new(w as u32, h as u32) else { return };
        let place = Affine::scale_non_uniform(w / b.width(), h / b.height()) * Affine::translate(-b.origin().to_vec2()) * m * Affine::translate((at.x() as f64, at.y() as f64));
        let c = place.as_coeffs().map(|v| v as f32);
        if resvg::render_node(n, resvg::tiny_skia::Transform::from_row(c[0], c[1], c[2], c[3], c[4], c[5]), &mut pm.as_mut()).is_none() {
            return;
        }
        let px: Vec<u8> = pm.pixels().iter().flat_map(|p| { let p = p.demultiply(); [p.red(), p.green(), p.blue(), p.alpha()] }).collect();
        if let Some(mut s) = art::picture(w as u32, h as u32, &px, Affine::translate(b.origin().to_vec2()) * Affine::scale_non_uniform(b.width(), b.height())) {
            s.blend = blend(g.blend_mode());
            out.push(s);
        }
    }

    fn group(&mut self, g: &usvg::Group, m: Affine, out: &mut Vec<Shape>) {
        let m = m * affine(g.transform());
        let mut inside = vec![];
        self.children(g, m, &mut inside);
        // What comes after works on the object and its shadow as one.
        if let Some(sh) = shadow(g, m) {
            inside = art::group(inside).into_iter().map(|s| Shape { stroke: None, shadow: Some(sh.clone()), ..Shape::new(Geometry::Group(vec![s]), Affine::IDENTITY) }).collect();
        }
        let mut next = g.clip_path();
        while let Some(c) = next {
            let (area, even_odd) = Self::clip_area(c, m);
            inside = art::clip(&area, even_odd, inside);
            next = c.clip_path();
        }
        let mut next = g.mask();
        while let Some(k) = next {
            let mut r = Reader::default();
            let mut shapes = vec![];
            r.children(k.root(), m, &mut shapes);
            // Outside its box a mask hides everything.
            let b = k.rect();
            let area = m * Rect::new(b.left() as f64, b.top() as f64, b.right() as f64, b.bottom() as f64).to_path(0.1);
            let grad = r.grad.take().filter(|_| shapes.len() == 1);
            let luminance = k.kind() == usvg::MaskType::Luminance;
            inside = art::clip(&area, false, art::mask(inside, &art::Mask { shapes, grad, luminance, backdrop: 0.0, curve: None }));
            next = k.mask();
        }
        let (opacity, mode) = (g.opacity().get() as f64, blend(g.blend_mode()));
        if opacity < 1.0 || !mode.is_normal() {
            inside = art::group(inside).into_iter().collect();
            if inside.iter().any(|s| s.shadow.is_some()) {
                inside = vec![Shape { stroke: None, ..Shape::new(Geometry::Group(inside), Affine::IDENTITY) }];
            }
            for s in &mut inside {
                s.together = true;
                s.opacity *= opacity;
                s.blend = if mode.is_normal() { s.blend } else { mode };
            }
        }
        out.extend(inside);
    }
}

/// Reads an SVG (plain or gzipped) into a one-page document of the drawing's size (px are 1/96 inch).
pub fn import(src: impl AsRef<[u8]>) -> Result<(Document, Report), String> {
    crate::guarded(|| read(src.as_ref()))
}

fn read(src: &[u8]) -> Result<(Document, Report), String> {
    let fonts = usvg::FontdbResolver::new(|| Arc::new(text::fonts().clone()));
    let resolvers = usvg::Resolvers { font: &fonts, ..Default::default() };
    // Old files that are not UTF-8: their stray letters are lost, the drawing is not.
    let text = if src.starts_with(&[0x1f, 0x8b]) { src.into() } else { String::from_utf8_lossy(src).into_owned().into_bytes() };
    let tree = usvg::Tree::from_data(&text, &usvg::Options::default(), &resolvers).map_err(|e| format!("not readable SVG: {e}"))?;
    let (w, h) = (tree.size().width() as f64 * 0.75, tree.size().height() as f64 * 0.75);
    let mut r = Reader::default();
    let mut shapes = vec![];
    r.group(tree.root(), Affine::scale(0.75), &mut shapes);
    r.report.objects = shapes.len();
    let mut doc = Document::new(w.max(1.0), h.max(1.0));
    doc.next_id = 1;
    art::number(&mut shapes, &mut doc.next_id);
    doc.pages[0].layers[0].shapes = shapes;
    Ok((doc, r.report))
}

/// Whether a run has words to space apart (what a space at its end adds, the next run makes up for).
fn spaced(c: &usvg::TextChunk, s: &usvg::TextSpan) -> bool {
    c.text().get(s.start()..s.end()).is_some_and(|t| t.trim_end().contains(' '))
}

/// The word spacing of a chunk: that of its first run with a space in it, or else of its first.
fn word_spacing(c: &usvg::TextChunk) -> f32 {
    c.spans().iter().find(|s| spaced(c, s)).or(c.spans().first()).map_or(0.0, |s| s.word_spacing())
}

/// Where each chunk of `t` starts, with the dx and dy of its first letter, and how far below that line each of
/// its letters is (from dy further on). None where that needs the width of what goes before, or letters are
/// moved along on their own.
fn starts(t: &usvg::Text) -> Option<Vec<(Point, Vec<f64>)>> {
    let (mut from, mut y) = (0, 0.0);
    let chunk = |(i, c): (usize, &usvg::TextChunk)| {
        let n = c.text().chars().count();
        let of = |v: &[f32], j: usize| v.get(from + j).map_or(0.0, |d| *d as f64);
        if (i > 0 && c.x().is_none()) || (1..n).any(|j| of(t.dx(), j) != 0.0) {
            return None;
        }
        let at = Point::new(c.x().unwrap_or(0.0) as f64 + of(t.dx(), 0), c.y().map_or(y, |y| y as f64) + of(t.dy(), 0));
        let mut down = 0.0;
        let downs = (0..n).map(|j| { down += if j > 0 { of(t.dy(), j) } else { 0.0 }; down }).collect();
        (from, y) = (from + n, at.y + down);
        Some((at, downs))
    };
    t.chunks().iter().enumerate().map(chunk).collect()
}

/// `sp` standing `down` below the line of a text of size `z`: a sub- or superscript where it is like one.
fn lowered(mut sp: text::TextSpan, down: f64, z: f64) -> text::TextSpan {
    let near = |v: f64, share: f64| (v - share * z).abs() < 0.02 * z;
    let small = near(sp.size.unwrap_or(z), text::SCRIPT_SCALE);
    if small && near(-down, text::SUPER_RAISE) {
        (sp.size, sp.script) = (None, text::Script::Super);
    } else if small && near(down, text::SUB_DROP) {
        (sp.size, sp.script) = (None, text::Script::Sub);
    } else if down.abs() > 1e-3 * z {
        sp.shift -= down;
    }
    sp
}

/// The chunks of `t` as live text; with `together`, lines one below another make one text.
fn live_text(t: &usvg::Text, m: Affine, out: &mut Vec<Shape>, together: bool) {
    let k = m.determinant().abs().sqrt().max(1e-9);
    // The text the last chunk went to: where its last line starts and ends, and how far its lines are apart.
    let mut above: Option<(usize, Point, f64, f64)> = None;
    for (c, (at, downs)) in t.chunks().iter().zip(starts(t).unwrap_or_default()) {
        let Some(first) = c.spans().first() else { continue };
        // The run with most letters gives the text its font, size and colour: a line may start with a coloured word.
        let main = c.spans().iter().rev().max_by_key(|s| s.end() - s.start()).unwrap_or(first);
        let size = |s: &usvg::TextSpan| s.font_size().get() as f64 * k;
        let fill = |s: &usvg::TextSpan| match s.fill().map(|f| f.paint()) {
            Some(usvg::Paint::Color(c)) => colour(*c),
            _ => Color::BLACK,
        };
        // The chunk's runs in a text of this font, size and colour.
        let runs = |font: &str, font_size: f64, col: Color| -> Vec<text::TextSpan> {
            c.spans()
                .iter()
                .flat_map(|s| {
                    let (f, z, c2) = (family(s.font()), size(s), fill(s));
                    let look = text::TextSpan {
                        font: (f != font).then_some(f),
                        size: ((z - font_size).abs() > 1e-3 * font_size).then_some(z),
                        bold: s.font().weight() >= 600,
                        italic: s.font().style() != usvg::FontStyle::Normal,
                        tracking: s.letter_spacing() as f64 / s.font_size().get() as f64,
                        color: (c2 != col).then_some(c2),
                        underline: s.decoration().underline().is_some(),
                        overline: s.decoration().overline().is_some(),
                        strike: s.decoration().line_through().is_some(),
                        ..Default::default()
                    };
                    // Parted where the letters step up or down.
                    let from = c.text().get(..s.start()).map_or(0, |t| t.chars().count());
                    let mut parts: Vec<(String, f64)> = vec![];
                    for (ch, down) in c.text().get(s.start()..s.end()).unwrap_or("").chars().zip(&downs[from..]) {
                        match parts.last_mut() {
                            Some(p) if p.1 == *down => p.0.push(ch),
                            _ => parts.push((ch.into(), *down)),
                        }
                    }
                    parts.into_iter().map(|(text, down)| lowered(text::TextSpan { text, ..look.clone() }, down * k, font_size)).collect::<Vec<_>>()
                })
                .collect()
        };
        if c.text().trim().is_empty() {
            continue;
        }
        let align = match c.anchor() {
            usvg::TextAnchor::Start => text::Align::Left,
            usvg::TextAnchor::Middle => text::Align::Center,
            usvg::TextAnchor::End => text::Align::Right,
        };
        let para = text::Para { word_spacing: word_spacing(c) as f64 * k, ..Default::default() };
        let opacity = first.fill().map_or(1.0, |f| f.opacity().get() as f64);
        let width = |spans: &[text::TextSpan], font: &str, size: f64| text::carets_para(spans, font, size, size, text::Align::Left, &para).last().map_or(0.0, |c| c.0) / k;
        if let Some((i, line, end, step)) = above {
            let s = &mut out[i];
            let Fill::Solid(col) = s.fill else { continue };
            if let (true, Geometry::Text { text: words, font, size: z, spans, align: a0, para: p, .. }) = (s.opacity == opacity, &mut s.geometry) {
                let mut more = runs(font, *z, col);
                let down = (at.y - line.y) * k;
                let n = if step > 0.0 { (down / step).round() } else { 1.0 };
                let below = together && (at.x - line.x).abs() * k < 0.01 * *z && (size(main) - *z).abs() < 1e-3 * *z && down > 0.5 * *z && down < 4.0 * *z && n >= 1.0 && (step == 0.0 || (down - n * step).abs() < 0.01 * *z);
                // Right where the last letter ends, on its line or a little off it.
                let goes_on = *a0 == text::Align::Left && (at.x - end).abs() * k < 0.05 * *z && down.abs() < 0.5 * *z;
                if *a0 == align && p.word_spacing == para.word_spacing && (below || goes_on) {
                    let mut to = (line, end, step);
                    let mut breaks = String::new();
                    if below {
                        breaks = "\n".repeat(n as usize);
                        to = (at, at.x, down / n);
                        p.line_spacing = to.2 / *z;
                    } else {
                        more = more.into_iter().map(|sp| lowered(sp, down, *z)).collect();
                    }
                    to.1 += width(&more, font, *z);
                    let mut all = text::runs(words, spans);
                    if let Some(sp) = all.last_mut() {
                        sp.text.push_str(&breaks);
                    }
                    for sp in more {
                        match all.last_mut() {
                            Some(l) if (text::TextSpan { text: String::new(), ..l.clone() }) == (text::TextSpan { text: String::new(), ..sp.clone() }) => l.text.push_str(&sp.text),
                            _ => all.push(sp),
                        }
                    }
                    *words = text::plain(&all);
                    *spans = if matches!(all.as_slice(), [s] if text::is_unstyled(s)) { vec![] } else { all };
                    above = Some((i, to.0, to.1, to.2));
                    continue;
                }
            }
        }
        let (font, font_size, col) = (family(main.font()), size(main), fill(main));
        let spans = runs(&font, font_size, col);
        let end = at.x + width(&spans, &font, font_size);
        let plain = matches!(spans.as_slice(), [s] if text::is_unstyled(s));
        let geometry = Geometry::Text { text: text::plain(&spans), font, size: font_size, spans: if plain { vec![] } else { spans }, align, wrap: None, para };
        let mut s = Shape::new(geometry, m * Affine::translate(at.to_vec2()) * Affine::scale(1.0 / k));
        (s.fill, s.stroke, s.opacity) = (Fill::Solid(col), None, opacity);
        out.push(s);
        above = Some((out.len() - 1, at, end, 0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_common_svg() {
        let src = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="100mm" viewBox="0 0 200 100">
            <defs><linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="blue"/></linearGradient></defs>
            <rect x="10" y="10" width="50" height="20" fill="#0f0" stroke="black" stroke-width="2"/>
            <g transform="translate(100,0)" style="fill: rgb(0, 0, 255)">
              <circle cx="20" cy="50" r="10"/>
              <path d="M0 80 L40 80 L20 95 Z" fill="url(#g)" opacity="0.5"/>
            </g>
            <polyline points="0,0 10,10 20,0" fill="none" stroke="red"/>
            <text x="10" y="90" font-size="8" font-family="'Times New Roman', serif">Achondrite</text>
            <rect width="5" height="5" style="display:none"/>
          </svg>"##;
        let (doc, report) = import(src).unwrap();
        assert_eq!(report.objects, 5, "{}", report.summary());
        let mm = 72.0 / 25.4;
        assert!((doc.pages[0].width - 200.0 * mm).abs() < 1e-3);
        let s = &doc.pages[0].layers[0].shapes;
        let r = s[0].bbox();
        assert!((r.x0 - 10.0 * mm).abs() < 1e-3 && (r.width() - 50.0 * mm).abs() < 1e-3, "{r:?}");
        assert_eq!(s[0].fill, Fill::Solid(Color::Rgb { r: 0.0, g: 1.0, b: 0.0 }));
        assert!((s[0].stroke.as_ref().unwrap().width - 2.0 * mm).abs() < 1e-3);
        assert_eq!(s[1].fill, Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }), "inherited from the group's style");
        assert!((s[1].bbox().center().x - 120.0 * mm).abs() < 1e-3, "group transform");
        assert!(matches!(s[2].fill, Fill::Linear { .. }) && (s[2].opacity - 0.5).abs() < 1e-9);
        assert_eq!(s[3].fill, Fill::None);
        let Geometry::Text { text, font, .. } = &s[4].geometry else { panic!() };
        // Without Times New Roman (Linux), the file's second choice: this computer's serif.
        let db = curvexa_core::text::fonts();
        let times = db.faces().any(|f| f.families.iter().any(|(n, _)| n == "Times New Roman"));
        let want = if times { "Times New Roman" } else { db.family_name(&usvg::fontdb::Family::Serif) };
        assert_eq!((text.as_str(), font.as_str()), ("Achondrite", want));
        assert!(import("<html/>").is_err());
    }

    /// A plain shadow stays live, other filters come as a picture where they show, and a line
    /// begins as far into its dashes as the file says.
    #[test]
    fn filters_and_dash_starts() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200">
            <filter id="s" x="-1" y="-1" width="3" height="3"><feDropShadow dx="8" dy="4" stdDeviation="3" flood-color="#00f" flood-opacity="0.5"/></filter>
            <filter id="b" x="-1" y="-1" width="3" height="3"><feGaussianBlur stdDeviation="4"/></filter>
            <g transform="scale(2)"><rect x="10" y="10" width="40" height="40" fill="red" filter="url(#s)" opacity="0.5"/>
            <rect x="110" y="20" width="40" height="40" fill="green" filter="url(#b)"/></g>
            <path d="M10 190H390" fill="none" stroke="black" stroke-width="2" stroke-dasharray="8 4" stroke-dashoffset="6"/></svg>"##;
        let (doc, _) = import(svg).unwrap();
        let s = &doc.pages[0].layers[0].shapes;
        assert_eq!(s.len(), 3);
        let Geometry::Group(kids) = &s[0].geometry else { panic!("{:?}", s[0]) };
        let sh = kids[0].shadow.as_ref().unwrap();
        assert!((sh.dx - 12.0).abs() < 1e-3 && (sh.dy - 6.0).abs() < 1e-3 && (sh.blur - 1.7 * 4.5).abs() < 1e-3 && s[0].opacity == 0.5 && s[0].together, "{sh:?}");
        assert!(matches!(s[1].geometry, Geometry::Image { .. }));
        assert_eq!(s[2].stroke.as_ref().unwrap().dash_offset(), 4.5);
        let pm = curvexa_render::render_page(&doc, 0, 96.0).unwrap();
        let g = |x, y| { let p = pm.pixel(x, y).unwrap(); [p.red(), p.green(), p.blue()] };
        assert_eq!(g(260, 80), [0, 128, 0], "the middle of the blurred square");
        let edge = g(220, 80);
        assert!((120..136).contains(&edge[0]), "half gone at its edge: {edge:?}");
    }

    /// What other programs' files hold: style sheets, symbols, clips, masks, group opacity,
    /// blend modes, dashes, turned text and open paths that are filled.
    #[test]
    fn reads_what_other_programs_write() {
        let src = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 400 400" width="400" height="400">
            <style>.st0{fill:#FF0000;stroke:#0000FF;stroke-width:2;stroke-dasharray:4 2}</style>
            <defs>
              <rect id="box" width="20" height="20" fill="lime"/>
              <clipPath id="c"><circle cx="100" cy="100" r="30"/></clipPath>
              <linearGradient id="fade" x1="0" x2="1"><stop offset="0" stop-color="white"/><stop offset="1" stop-color="white" stop-opacity="0"/></linearGradient>
              <mask id="m" maskContentUnits="objectBoundingBox"><rect width="1" height="1" fill="url(#fade)"/></mask>
            </defs>
            <path class="st0" d="M10 10h40v40h-40z"/>
            <use xlink:href="#box" x="60" y="10"/>
            <rect clip-path="url(#c)" x="60" y="60" width="80" height="80"/>
            <rect mask="url(#m)" x="200" y="0" width="100" height="50"/>
            <g opacity="0.5" style="mix-blend-mode:multiply"><rect x="0" y="200" width="9" height="9"/><rect x="20" y="200" width="9" height="9"/></g>
            <text transform="translate(300 300) rotate(-90)" font-size="20" text-anchor="middle">Up</text>
            <path d="M300 200l20 0l0 20" fill="teal"/>
          </svg>"##;
        let (doc, _) = import(src).unwrap();
        let s = &doc.pages[0].layers[0].shapes;
        assert_eq!(s.len(), 7, "{s:#?}");
        assert_eq!(s[0].fill, Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), "style sheet");
        assert_eq!(s[0].stroke.as_ref().unwrap().dash, [2.0, 1.0]);
        assert!((s[1].bbox().x0 - 45.0).abs() < 1e-3, "a repeated symbol in its place");
        assert!(matches!(&s[2].geometry, Geometry::Clip { frame, .. } if (frame.bbox().width() - 45.0).abs() < 0.1), "clip path");
        let f = s[3].fade.expect("a gradient mask is a fade");
        assert!((f.start - 1.0).abs() < 0.01 && f.end.abs() < 0.01 && f.angle.abs() < 0.01, "{f:?}");
        assert!(matches!(&s[4].geometry, Geometry::Group(v) if v.len() == 2) && s[4].opacity == 0.5 && s[4].blend == Blend::Multiply);
        let Geometry::Text { align, size, .. } = &s[5].geometry else { panic!() };
        assert!(*align == text::Align::Center && (size - 15.0).abs() < 1e-3 && (s[5].transform.as_coeffs()[1] + 1.0).abs() < 1e-3, "turned text");
        assert!(!curvexa_core::outline::closed_only(&s[6].to_path()).elements().is_empty(), "an open path is still filled");
    }

    /// Text placed letter by letter by dy, or by its middle, is text, where its outlines would be.
    #[test]
    fn text_moved_by_dy_stays_text() {
        let svg = |t: &str| format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="200pt" viewBox="0 0 400 200" font-family="Arial" font-size="20">{t}</svg>"##);
        for (t, want) in [
            (r#"<text x="30" y="50">Some words<tspan x="30" dy="24">of two lines</tspan><tspan x="30" dy="1.2em">and a third</tspan></text>"#, "Some words\nof two lines\nand a third"),
            (r#"<text text-anchor="middle"><tspan x="130" y="50">Some words</tspan><tspan x="130" dy="24">of two lines</tspan></text>"#, "Some words\nof two lines"),
            (r#"<text transform="translate(30,90)"><tspan x="0" dy="0.35em">Mg</tspan></text>"#, "Mg"),
            (r#"<text x="30" y="50">CO<tspan dy="5" font-size="12">2</tspan><tspan dy="-5"> at 300 K</tspan></text>"#, "CO2 at 300 K"),
            (r#"<text x="90" y="50" dominant-baseline="middle">Hxg</text>"#, "Hxg"),
            (r#"<text x="90" y="50" dominant-baseline="hanging" text-anchor="end">Hxg</text>"#, "Hxg"),
            (r#"<text transform="translate(90,90) rotate(-90)" dominant-baseline="central">Depth (km)</text>"#, "Depth (km)"),
        ] {
            let (doc, _) = import(&svg(t)).unwrap();
            let all: Vec<Shape> = doc.pages[0].layers[0].shapes.iter().flat_map(|s| match &s.geometry { Geometry::Group(k) => k.iter().map(|c| s.adopt(c)).collect(), _ => vec![s.clone()] }).collect();
            let [one] = &all[..] else { panic!("{} objects: {t}", all.len()) };
            assert!(matches!(&one.geometry, Geometry::Text { text, .. } if text == want), "{t}: {:?}", one.geometry);
            // Turned by a hair it comes as outlines.
            let (doc, _) = import(&svg(&t.replacen("<text", r#"<text rotate="0.001""#, 1))).unwrap();
            let drawn = doc.pages[0].layers[0].shapes.iter().map(Shape::bbox).reduce(|a, b| a.union(b)).unwrap();
            assert!(!doc.shapes().any(|s| matches!(s.geometry, Geometry::Text { .. })), "outlines to compare with");
            let b = one.bbox();
            assert!([b.x0 - drawn.x0, b.y0 - drawn.y0, b.x1 - drawn.x1, b.y1 - drawn.y1].iter().all(|d| d.abs() < 0.3), "{t}: {b:?}, not {drawn:?}");
        }
    }

    /// Text kept as text comes back as text: its lines together, its colours, looks and spacing kept.
    #[test]
    fn live_text_round_trips() {
        let run = |text: &str| text::TextSpan { text: text.into(), ..Default::default() };
        let red = Color::Rgb { r: 200.0 / 255.0, g: 0.0, b: 0.0 };
        let spans = vec![run("Iron "), text::TextSpan { color: Some(red), bold: true, ..run("red") }, run(" & <dull>\nthe second line\nthird")];
        let make = |spans: Vec<text::TextSpan>, align, para| {
            let mut s = Shape::new(Geometry::Text { text: text::plain(&spans), font: "Arial".into(), size: 20.0, spans, align, wrap: None, para }, Affine::translate((150.0, 50.0)));
            (s.id, s.fill, s.stroke) = (7, Fill::Solid(Color::BLACK), None);
            s
        };
        fn texts(v: &[Shape], m: Affine) -> Vec<Shape> {
            v.iter()
                .flat_map(|s| match &s.geometry {
                    Geometry::Group(k) => texts(k, m * s.transform),
                    Geometry::Text { .. } => vec![Shape { transform: m * s.transform, ..s.clone() }],
                    _ => vec![],
                })
                .collect()
        }
        // A formula stays in one piece.
        let sub = |text: &str, script| text::TextSpan { script, ..run(text) };
        let formula = vec![run("CO"), sub("2", text::Script::Sub), run(" at 10"), sub("-3", text::Script::Super), run(" m")];
        let mut doc = Document::new(300.0, 200.0);
        doc.pages[0].layers[0].shapes.push(make(formula.clone(), text::Align::Left, Default::default()));
        let back = texts(&import(&crate::to_svg_with(&doc, 0, true).unwrap()).unwrap().0.pages[0].layers[0].shapes, Affine::IDENTITY);
        assert!(matches!(&back[..], [Shape { geometry: Geometry::Text { spans, .. }, .. }] if *spans == formula), "{back:?}");
        for align in [text::Align::Left, text::Align::Center, text::Align::Right] {
            let para = text::Para { line_spacing: 1.5, word_spacing: if align == text::Align::Left { 4.0 } else { 0.0 }, ..Default::default() };
            let mut doc = Document::new(300.0, 200.0);
            let s = make(spans.clone(), align, para.clone());
            let want = s.bbox();
            doc.pages[0].layers[0].shapes.push(s);
            assert!(!crate::to_svg(&doc, 0).unwrap().contains("<text"), "curves unless asked");
            let svg = crate::to_svg_with(&doc, 0, true).unwrap();
            assert!(!svg.contains("<path"), "{svg}");
            let back = import(&svg).unwrap().0;
            let shapes = texts(&back.pages[0].layers[0].shapes, Affine::IDENTITY);
            let [got] = &shapes[..] else { panic!("{align:?}: {} texts\n{svg}", shapes.len()) };
            let Geometry::Text { text: t, align: a, para: p, spans: s2, .. } = &got.geometry else { panic!() };
            assert_eq!((t.as_str(), *a), ("Iron red & <dull>\nthe second line\nthird", align));
            assert!((p.line_spacing - 1.5).abs() < 0.01 && (p.word_spacing - para.word_spacing).abs() < 0.01, "{p:?}");
            assert!(s2.iter().any(|s| s.text == "red" && s.bold), "{s2:?}");
            let b = got.bbox();
            assert!((b.x0 - want.x0).abs() + (b.y0 - want.y0).abs() + (b.x1 - want.x1).abs() + (b.y1 - want.y1).abs() < 0.5, "{align:?} {want:?} {b:?}");
        }
        // A paragraph wraps again as it did, justified or not, with a bold word in it.
        let words = "Shock metamorphism of ordinary chondrites leaves melt veins in which the minerals of the lower mantle of the Earth are found, and these tell how hard the parent bodies hit each other long ago.";
        let (a, b) = words.split_once("melt veins").unwrap();
        for align in [text::Align::Left, text::Align::Justify] {
            for spans in [vec![run(words)], vec![run(a), text::TextSpan { bold: true, ..run("melt veins") }, run(b)], vec![text::TextSpan { color: Some(red), ..run("Shock ") }, run(&words[6..])]] {
                let mut s = make(spans.clone(), align, text::Para { line_spacing: 1.3, ..Default::default() });
                if let Geometry::Text { wrap, spans, .. } = &mut s.geometry {
                    *wrap = Some(520.0);
                    if spans.len() == 1 {
                        spans.clear();
                    }
                }
                let want = s.bbox();
                let mut doc = Document::new(800.0, 400.0);
                doc.pages[0].layers[0].shapes.push(s);
                let svg = crate::to_svg_with(&doc, 0, true).unwrap();
                let shapes = texts(&import(&svg).unwrap().0.pages[0].layers[0].shapes, Affine::IDENTITY);
                let [got] = &shapes[..] else { panic!("{align:?} {}: {} texts\n{svg}", spans.len(), shapes.len()) };
                assert!(matches!(&got.geometry, Geometry::Text { text: t, align: a, wrap: Some(_), .. } if t == words && *a == align), "{align:?} {}: {:?}\n{svg}", spans.len(), got.geometry);
                let b = got.bbox();
                assert!((b.x0 - want.x0).abs() + (b.y0 - want.y0).abs() + (b.x1 - want.x1).abs() + (b.y1 - want.y1).abs() < 1.0, "{align:?} {want:?} {b:?}");
            }
        }
        // Paragraphs of one frame stay in one: with empty lines, or room after each.
        for (align, gap, space_after) in [(text::Align::Left, "\n", 0.0), (text::Align::Left, "\n\n", 0.0), (text::Align::Justify, "\n", 7.0), (text::Align::Justify, "\n\n", 0.0)] {
            let whole = [words, "A short line", words].join(gap);
            let mut s = make(vec![run(&whole)], align, text::Para { line_spacing: 1.3, space_after, ..Default::default() });
            if let Geometry::Text { wrap, spans, .. } = &mut s.geometry {
                (*wrap, *spans) = (Some(520.0), vec![]);
            }
            let want = s.bbox();
            let mut doc = Document::new(800.0, 600.0);
            doc.pages[0].layers[0].shapes.push(s);
            let shapes = texts(&import(&crate::to_svg_with(&doc, 0, true).unwrap()).unwrap().0.pages[0].layers[0].shapes, Affine::IDENTITY);
            let [got] = &shapes[..] else { panic!("{align:?} {gap:?}: {shapes:#?}") };
            assert!(matches!(&got.geometry, Geometry::Text { text: t, wrap: Some(_), para, .. } if *t == whole && (para.space_after - space_after).abs() < 0.1), "{align:?} {:?}", got.geometry);
            let b = got.bbox();
            assert!((b.x0 - want.x0).abs() + (b.y0 - want.y0).abs() + (b.x1 - want.x1).abs() + (b.y1 - want.y1).abs() < 1.0, "{align:?} {want:?} {b:?}");
        }
        // Letters a viewer would set otherwise stay curves, in their colours.
        let mut doc = Document::new(300.0, 200.0);
        doc.pages[0].layers[0].shapes.push(make(vec![text::TextSpan { angle: 20.0, color: Some(red), ..run("turned") }, run(" on")], text::Align::Left, Default::default()));
        let svg = crate::to_svg_with(&doc, 0, true).unwrap();
        assert!(!svg.contains("<text") && svg.contains("#c80000"), "{svg}");
    }
}
