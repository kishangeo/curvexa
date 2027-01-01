//! Curvexa export: SVG (one page) and PDF (all pages, CMYK kept as DeviceCMYK).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

pub mod cdr;
pub mod cdr_write;
pub mod cmx_write;
pub mod dxf;
pub mod emf;
pub mod emf_write;
pub mod psd;
pub mod vsdx;
pub mod cgm;
pub mod web;
pub(crate) mod art;
pub mod svg_import;
mod svg_text;
pub mod text_import;
pub mod pdf_import;
mod paragraphs;
pub mod pdf_secure;
pub mod hpgl;
pub mod press;
pub mod pdf_fonts;
pub mod ps;
pub mod ps_import;
pub mod collect;

use kurbo::{BezPath, PathEl, Shape as _};
use curvexa_core::{Color, Document, Fill, gradient_line};
use pdf_writer::types::FunctionShadingType;
use pdf_writer::{Content, Finish, Name, Pdf, Ref};
use std::fmt::Write as _;

/// SVG `matrix(...)` for an affine transform.
fn svg_matrix(a: kurbo::Affine) -> String {
    let c = a.as_coeffs();
    format!("matrix({} {} {} {} {} {})", c[0], c[1], c[2], c[3], c[4], c[5])
}

/// A picture as PDF takes it: width, height, data, samples to a pixel and bits to a sample (None: a JPEG), and the
/// packed rows of its opacity, if it is not opaque. Resampled to `fit` pixels and/or stored as
/// JPEG (`jpeg` quality, 0 = no). Greys stay one sample to a pixel if `greys`.
type Streams = (u32, u32, Vec<u8>, Option<(usize, u8)>, Option<Vec<u8>>);
fn image_streams(png: &[u8], fit: Option<(u32, u32)>, jpeg: u8, greys: bool) -> Option<Streams> {
    use curvexa_trace::pack;
    // Nothing to change: its rows go in as they are. (Black and white is no matter for JPEG.)
    if fit.is_none()
        && let Some(r) = pack::rows(png).filter(|r| (jpeg == 0 || r.bits == 1) && (r.n == 3 || r.n == 1 && greys))
    {
        return Some((r.w, r.h, r.data, Some((r.n, r.bits)), None));
    }
    let pm = tiny_skia::Pixmap::decode_png(png).ok()?;
    let mut img = image::RgbaImage::new(pm.width(), pm.height());
    for (px, out) in pm.pixels().iter().zip(img.pixels_mut()) {
        let c = px.demultiply();
        *out = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    if let Some((w, h)) = fit {
        img = image::imageops::resize(&img, w.max(1), h.max(1), image::imageops::FilterType::Triangle);
    }
    let (w, h) = img.dimensions();
    let rgb: Vec<u8> = img.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let alpha: Vec<u8> = img.pixels().map(|p| p[3]).collect();
    let alpha = alpha.iter().any(|&a| a != 255).then(|| pack::packed(w, h, 1, &alpha));
    let data = pack::packed(w, h, 3, &rgb);
    if jpeg > 0 {
        let mut out = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, jpeg.min(100)).encode(&rgb, w, h, image::ExtendedColorType::Rgb8).ok()?;
        // (Flat drawings are smaller without loss.)
        if out.len() < data.len() {
            return Some((w, h, out, None, alpha));
        }
    }
    Some((w, h, data, Some((3, 8)), alpha))
}

/// Says that an image's data are the packed rows of a PNG, `n` samples of `bits` to a pixel.
fn png_rows(img: &mut pdf_writer::writers::ImageXObject<'_>, w: u32, n: usize, bits: u8) {
    img.filter(pdf_writer::Filter::FlateDecode);
    img.decode_parms().predictor(pdf_writer::types::Predictor::PngOptimum).colors(n as i32).bits_per_component(bits as i32).columns(w as i32);
}

/// A PNG's pixel size, from its header.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    let w = u32::from_be_bytes(png.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(png.get(20..24)?.try_into().ok()?);
    Some((w, h))
}

fn hex(c: Color) -> String {
    let [r, g, b] = c.to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn css_blend(b: curvexa_core::Blend) -> &'static str {
    use curvexa_core::Blend as B;
    match b {
        B::Normal => "normal",
        B::Multiply => "multiply",
        B::Screen => "screen",
        B::Overlay => "overlay",
        B::Darken => "darken",
        B::Lighten => "lighten",
        B::ColorDodge => "color-dodge",
        B::ColorBurn => "color-burn",
        B::HardLight => "hard-light",
        B::SoftLight => "soft-light",
        B::Difference => "difference",
        B::Exclusion => "exclusion",
        B::Hue => "hue",
        B::Saturation => "saturation",
        B::Color => "color",
        B::Luminosity => "luminosity",
        // No CSS equivalents for CorelDRAW's own modes: the nearest.
        B::Add => "plus-lighter",
        B::Subtract | B::Texturize => "multiply",
    }
}

fn pdf_blend(b: curvexa_core::Blend) -> pdf_writer::types::BlendMode {
    use curvexa_core::Blend as B;
    use pdf_writer::types::BlendMode as P;
    match b {
        B::Normal => P::Normal,
        B::Multiply => P::Multiply,
        B::Screen => P::Screen,
        B::Overlay => P::Overlay,
        B::Darken => P::Darken,
        B::Lighten => P::Lighten,
        B::ColorDodge => P::ColorDodge,
        B::ColorBurn => P::ColorBurn,
        B::HardLight => P::HardLight,
        B::SoftLight => P::SoftLight,
        B::Difference => P::Difference,
        B::Exclusion => P::Exclusion,
        B::Hue => P::Hue,
        B::Saturation => P::Saturation,
        B::Color => P::Color,
        B::Luminosity => P::Luminosity,
        // PDF has none of CorelDRAW's own modes: the nearest.
        B::Add => P::Screen,
        B::Subtract | B::Texturize => P::Multiply,
    }
}

/// Shadow resolution in exports.
const SHADOW_DPI: f64 = 300.0;

/// A drawn piece ready to export: shadow pieces, inside groups too, turned into images.
fn no_shadows(mut s: curvexa_core::Shape) -> Option<curvexa_core::Shape> {
    if s.shadow.is_some() {
        return curvexa_render::shadow_as_image(&s, SHADOW_DPI);
    }
    if let curvexa_core::Geometry::Group(kids) = &mut s.geometry {
        *kids = std::mem::take(kids).into_iter().filter_map(no_shadows).collect();
    }
    Some(s)
}

/// As [`export_pieces`], with groups that mix as one object whole (see [`curvexa_core::Page::drawn`]).
/// Where a merge mode needs the white of the paper beneath it, a sheet of it comes first: viewers
/// mix with nothing there, and so leave an object that lightens white, say, in its full colour.
fn export_groups(page: &curvexa_core::Page, bleed: f64) -> Vec<(usize, curvexa_core::Shape)> {
    use curvexa_core::{Blend, Geometry, Shape};
    let mut out: Vec<_> = page.drawn().into_iter().filter_map(|(i, l)| Some((i, no_shadows(l)?))).collect();
    // These look the same on white as on nothing.
    if let Some(&(layer, _)) = out.first().filter(|_| out.iter().any(|(_, s)| !matches!(s.blend, Blend::Normal | Blend::Multiply | Blend::Darken))) {
        let mut paper = Shape::new(Geometry::Rect { w: page.width + 2.0 * bleed, h: page.height + 2.0 * bleed, radius: 0.0 }, kurbo::Affine::translate((-bleed, -bleed)));
        (paper.fill, paper.stroke) = (Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), None);
        out.insert(0, (layer, paper));
    }
    out
}

/// The pieces to export from a page, as (layer index, piece): lenses worked
/// out and shadow pieces turned into images.
// Limitation: shadows export as 300-dpi images; an SVG feDropShadow would stay vector and scale freely.
pub(crate) fn export_pieces(page: &curvexa_core::Page) -> Vec<(usize, curvexa_core::Shape)> {
    page.drawn_flat().into_iter().filter_map(|(i, l)| Some((i, no_shadows(l)?))).collect()
}

/// For formats without lenses: each object with a lens in it becomes a group of what is drawn
/// there, the view through the lens clipped to it. Returns how many there were.
pub(crate) fn lenses_to_groups(page: &mut curvexa_core::Page) -> usize {
    use curvexa_core::{Fill, Geometry, Shape};
    // Clips as objects, the last one outermost: a lens cuts its whole view.
    fn nest(pieces: &[Shape]) -> Vec<Shape> {
        let (mut out, mut i) = (vec![], 0);
        while let Some(p) = pieces.get(i) {
            let Some(clip) = p.clip.last().cloned() else {
                out.push(p.clone());
                i += 1;
                continue;
            };
            let mut inside: Vec<Shape> = pieces[i..].iter().take_while(|k| k.clip.last() == Some(&clip)).cloned().collect();
            i += inside.len();
            inside.iter_mut().for_each(|k| drop(k.clip.pop()));
            let mut frame = Shape::new(Geometry::Path(clip.0), kurbo::Affine::IDENTITY);
            (frame.fill, frame.stroke, frame.even_odd) = (Fill::None, None, clip.1);
            let mut s = Shape::new(Geometry::Clip { frame: Box::new(frame), contents: nest(&inside) }, kurbo::Affine::IDENTITY);
            s.stroke = None;
            out.push(s);
        }
        out
    }
    let mut n = 0;
    let whole = page.clone();
    for (li, layer) in whole.layers.iter().enumerate().filter(|(_, l)| l.visible) {
        for (si, shape) in layer.shapes.iter().enumerate().filter(|(_, s)| !s.hidden && s.has_lens()) {
            // What the page draws up to this object, and with it: the rest is what it adds.
            let mut upto = whole.clone();
            upto.layers.truncate(li + 1);
            upto.layers[li].shapes.truncate(si + 1);
            let all = upto.drawn_flat();
            upto.layers[li].shapes.pop();
            let added: Vec<Shape> = all.into_iter().skip(upto.drawn_flat().len()).filter_map(|(_, p)| no_shadows(Shape { lens: None, ..p })).collect();
            let mut group = Shape::new(Geometry::Group(nest(&added)), kurbo::Affine::IDENTITY);
            (group.id, group.stroke) = (shape.id, None);
            page.layers[li].shapes[si] = group;
            n += 1;
        }
    }
    n
}

/// What formats of outlines alone hold of a page, as (layer index, piece, its path): no pictures
/// and shadows. Fills drawn as pictures become plain, so their shapes stay; arrowheads are paths too.
pub(crate) fn outline_pieces(page: &curvexa_core::Page) -> Vec<(usize, curvexa_core::Shape, BezPath)> {
    use curvexa_core::{Fill, Geometry, Shape};
    fn plain(s: &mut Shape) {
        s.fill = match &s.fill {
            Fill::Fountain(f) => Fill::Solid(f.average()),
            Fill::Mesh(m) => Fill::Solid(m.average()),
            Fill::Texture(t) => Fill::Solid(t.average()),
            Fill::Pattern(p) => Fill::Solid(p.average()),
            _ => return,
        }
    }
    fn walk(s: &mut Shape) {
        plain(s);
        match &mut s.geometry {
            Geometry::Group(kids) => kids.iter_mut().for_each(walk),
            Geometry::Clip { frame, contents } => {
                walk(frame);
                contents.iter_mut().for_each(walk);
            }
            _ => {}
        }
    }
    let mut page = page.clone();
    page.layers.iter_mut().flat_map(|l| &mut l.shapes).for_each(walk);
    let mut out = vec![];
    for (i, piece) in export_pieces(&page) {
        if matches!(piece.geometry, Geometry::Image { .. }) || piece.shadow.is_some() {
            continue;
        }
        let path = piece.to_path();
        let (line, heads) = match &piece.stroke {
            Some(st) => curvexa_core::outline::arrows(&path, st),
            None => (path, vec![]),
        };
        out.extend(std::iter::once(line).chain(heads).map(|p| (i, piece.clone(), p)));
    }
    out
}

/// SVG presentation attributes for an outline.
fn svg_stroke(st: &curvexa_core::Stroke) -> String {
    use curvexa_core::{Cap, Join};
    // Hairline (0) becomes the thinnest line the viewer draws.
    let width = if st.width > 0.0 { st.width.to_string() } else { "1\" vector-effect=\"non-scaling-stroke".into() };
    let mut a = format!(" stroke=\"{}\" stroke-width=\"{width}\"", hex(st.color));
    let dash = st.dash_lengths();
    if !dash.is_empty() {
        let list: Vec<String> = dash.iter().map(|d| d.to_string()).collect();
        a.push_str(&format!(" stroke-dasharray=\"{}\"", list.join(" ")));
        if st.dash_offset() > 0.0 {
            a.push_str(&format!(" stroke-dashoffset=\"{}\"", st.dash_offset()));
        }
    }
    match st.cap {
        Cap::Butt => {}
        Cap::Round => a.push_str(" stroke-linecap=\"round\""),
        Cap::Square => a.push_str(" stroke-linecap=\"square\""),
    }
    match st.join {
        Join::Miter => a.push_str(&format!(" stroke-miterlimit=\"{:.2}\"", st.miter_ratio())),
        Join::Round => a.push_str(" stroke-linejoin=\"round\""),
        Join::Bevel => a.push_str(" stroke-linejoin=\"bevel\""),
    }
    a
}

/// Where a mask works. Left out, viewers take a little more than the page, and objects hanging far off it are cut.
fn mask_area(b: kurbo::Rect) -> String {
    format!("maskUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", b.x0, b.y0, b.width(), b.height())
}

/// One drawn piece as SVG. `n` numbers the definitions; `id_attr` is its id attribute, if any.
/// `live`: text stays text, in the colours its letters have (taken off the drawing, see [`text_colours`]).
fn svg_piece(s: &mut String, shape: &curvexa_core::Shape, n: &mut usize, id_attr: &str, live: Option<&TextColours>) {
    if let Some(whole) = live.and_then(|all| recoloured(shape, all)) {
        if svg_text::element(&whole, "").is_some() {
            svg_piece(s, &whole, n, id_attr, live);
        } else {
            whole.leaves().iter().enumerate().for_each(|(i, p)| svg_piece(s, p, n, if i == 0 { id_attr } else { "" }, None));
        }
        return;
    }
    let seen = curvexa_render::marked(shape).inflate(1.0, 1.0);
    // PowerClip contents: one nested clip group per frame they sit inside.
    let mut close = String::new();
    // Outside everything else: inside a clip or mask it would only mix with its own group.
    if !shape.blend.is_normal() {
        writeln!(s, "<g style=\"mix-blend-mode:{}\">", css_blend(shape.blend)).unwrap();
        close.push_str("</g>");
    }
    for (path, even_odd) in &shape.clip {
        *n += 1;
        let rule = if *even_odd { " clip-rule=\"evenodd\"" } else { "" };
        writeln!(s, "<clipPath id=\"c{n}\"><path d=\"{}\"{rule}/></clipPath><g clip-path=\"url(#c{n})\">", path.to_svg()).unwrap();
        close.push_str("</g>");
    }
    // Pattern or texture transparency: a mask of the pieces' colours (their lightness).
    if let Some(mp) = &shape.mask_pieces {
        let mut body = String::new();
        mp.iter().for_each(|p| svg_piece(&mut body, p, n, "", None));
        *n += 1;
        writeln!(s, "<defs><mask id=\"pm{n}\" {}>{body}</mask></defs><g mask=\"url(#pm{n})\">", mask_area(seen)).unwrap();
        close.insert_str(0, "</g>");
    }
    let mut extra = if shape.opacity < 1.0 { format!(" opacity=\"{}\"", shape.opacity) } else { String::new() };
    if let Some(f) = &shape.fade {
        // Fountain transparency: a mask painted with a white-to-clear gradient.
        let (a, b) = f.ends(shape.bbox());
        *n += 1;
        let grad = if f.radial {
            format!("<radialGradient id=\"fg{n}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\">", a.x, a.y, (b - a).hypot())
        } else {
            format!("<linearGradient id=\"fg{n}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">", a.x, a.y, b.x, b.y)
        };
        let end = if f.radial { "</radialGradient>" } else { "</linearGradient>" };
        let bb = seen;
        writeln!(s, "<defs>{grad}<stop offset=\"0\" stop-color=\"#fff\" stop-opacity=\"{}\"/><stop offset=\"1\" stop-color=\"#fff\" stop-opacity=\"{}\"/>{end}<mask id=\"fm{n}\" {}><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"url(#fg{n})\"/></mask></defs>", f.start, f.end, mask_area(bb), bb.x0, bb.y0, bb.width(), bb.height()).unwrap();
        extra.push_str(&format!(" mask=\"url(#fm{n})\""));
    }
    if let curvexa_core::Geometry::Group(kids) = &shape.geometry {
        // A group that mixes as one object.
        writeln!(s, "<g{id_attr}{extra}>").unwrap();
        kids.iter().for_each(|k| svg_piece(s, k, n, "", live));
        writeln!(s, "</g>{close}").unwrap();
        return;
    }
    if let curvexa_core::Geometry::Image { w, h, png } = &shape.geometry {
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        writeln!(
            s,
            "<g{extra}><image{id_attr} width=\"{w}\" height=\"{h}\" preserveAspectRatio=\"none\" transform=\"{}\" href=\"data:image/png;base64,{data}\"/></g>",
            svg_matrix(shape.transform)
        )
        .unwrap();
        s.push_str(&close);
        return;
    }
    if let Some(t) = live.and_then(|_| svg_text::element(shape, id_attr)) {
        writeln!(s, "<g{extra}>{t}</g>{close}").unwrap();
        return;
    }
    let path = shape.to_path();
    let fill = match &shape.fill {
        Fill::None => "none".to_string(),
        Fill::Solid(c) => hex(*c),
        Fill::Pattern(p) => hex(p.average()),
        Fill::Texture(t) => hex(t.average()),
        Fill::Mesh(m) => hex(m.average()),
        Fill::Fountain(f) => {
            *n += 1;
            let b = path.bounding_box();
            let stops: String = f.render_stops().iter().map(|st| format!("<stop offset=\"{}\" stop-color=\"{}\"/>", st.pos, hex(st.color))).collect();
            if f.kind == curvexa_core::fountain::Kind::Radial {
                let c = f.centre(b);
                writeln!(s, "<radialGradient id=\"f{n}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\">{stops}</radialGradient>", c.x, c.y, f.radius(b)).unwrap();
            } else {
                let (a, e) = f.line(b);
                writeln!(s, "<linearGradient id=\"f{n}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{stops}</linearGradient>", a.x, a.y, e.x, e.y).unwrap();
            }
            format!("url(#f{n})")
        }
        Fill::Linear { start, end, angle } => {
            *n += 1;
            let (a, b) = gradient_line(path.bounding_box(), *angle);
            writeln!(
                s,
                "<linearGradient id=\"g{n}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"><stop offset=\"0\" stop-color=\"{}\"/><stop offset=\"1\" stop-color=\"{}\"/></linearGradient>",
                a.x, a.y, b.x, b.y, hex(*start), hex(*end)
            )
            .unwrap();
            format!("url(#g{n})")
        }
    };
    if shape.even_odd {
        extra.push_str(" fill-rule=\"evenodd\"");
    }
    let area = curvexa_core::outline::closed_only(&path);
    match &shape.stroke {
        None => {
            writeln!(s, "<path{id_attr} d=\"{}\" fill=\"{fill}\"{extra}/>", area.to_svg()).unwrap();
        }
        Some(st) => {
            let (line, heads) = curvexa_core::outline::arrows(&path, st);
            let attrs = svg_stroke(st);
            if area == path && heads.is_empty() {
                writeln!(s, "<path{id_attr} d=\"{}\" fill=\"{fill}\"{attrs}{extra}/>", path.to_svg()).unwrap();
            } else {
                // Open parts or arrowheads: the fill, the line and the heads separately.
                writeln!(s, "<g{id_attr}{extra}>").unwrap();
                if fill != "none" && !area.elements().is_empty() {
                    writeln!(s, "<path d=\"{}\" fill=\"{fill}\"/>", area.to_svg()).unwrap();
                }
                writeln!(s, "<path d=\"{}\" fill=\"none\"{attrs}/>", line.to_svg()).unwrap();
                for h in heads {
                    writeln!(s, "<path d=\"{}\" fill=\"{}\"/>", h.to_svg(), hex(st.color)).unwrap();
                }
                s.push_str("</g>\n");
            }
        }
    }
    s.push_str(&close);
}

/// The spans of texts whose letters have colours of their own, by the text's id and words.
type TextColours = std::collections::HashMap<(curvexa_core::ShapeId, String), Vec<curvexa_core::text::TextSpan>>;

/// Takes the colours of single letters off the texts in `shapes`, which would come out in pieces with them.
fn text_colours(shapes: &mut [curvexa_core::Shape], out: &mut TextColours) {
    use curvexa_core::Geometry;
    for s in shapes {
        let id = s.id;
        match &mut s.geometry {
            Geometry::Group(v) => text_colours(v, out),
            Geometry::Clip { contents, .. } => text_colours(contents, out),
            Geometry::Text { text, spans, .. } if spans.iter().any(|s| s.color.is_some()) => {
                // Another of the same name in other colours comes in pieces.
                if out.entry((id, text.clone())).or_insert_with(|| spans.clone()) == spans {
                    spans.iter_mut().for_each(|s| s.color = None);
                }
            }
            _ => {}
        }
    }
}

/// [`text_colours`] of a page; none where a lens may change them.
fn take_colours(page: &mut curvexa_core::Page) -> TextColours {
    let mut out = TextColours::new();
    if !page.layers.iter().flat_map(|l| &l.shapes).any(curvexa_core::Shape::has_lens) {
        page.layers.iter_mut().for_each(|l| text_colours(&mut l.shapes, &mut out));
    }
    out
}

/// The text `shape` with its letters' own colours back, if it had any.
fn recoloured(shape: &curvexa_core::Shape, colours: &TextColours) -> Option<curvexa_core::Shape> {
    let curvexa_core::Geometry::Text { text, .. } = &shape.geometry else { return None };
    let own = colours.get(&(shape.id, text.clone()))?;
    let mut whole = shape.clone();
    if let curvexa_core::Geometry::Text { spans, .. } = &mut whole.geometry {
        if spans.iter().any(|s| s.color.is_some()) {
            return None;
        }
        spans.clone_from(own);
    }
    Some(whole)
}

/// SVG for one page. Colours are written as sRGB (SVG has no CMYK).
pub fn to_svg(doc: &Document, page: usize) -> Result<String, String> {
    to_svg_with(doc, page, false)
}

/// As [`to_svg`]; `live_text`: text a viewer sets the same way stays text, which shows in the same
/// letters where its fonts are.
pub fn to_svg_with(doc: &Document, page: usize, live_text: bool) -> Result<String, String> {
    let mut composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let colours = if live_text { take_colours(&mut composed) } else { Default::default() };
    let live = live_text.then_some(&colours);
    let pg = &composed;
    let (w, h) = (pg.width, pg.height);
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}pt\" height=\"{h}pt\" viewBox=\"0 0 {w} {h}\">\n"
    );
    let mut n = 0;
    // Pieces of one object share its id; only the first carries id="s<id>" (ids must be unique).
    let mut named = std::collections::HashSet::new();
    let pieces = export_groups(pg, 0.0);
    for (li, layer) in pg.layers.iter().enumerate().filter(|(_, l)| l.visible) {
        let name = layer.name.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
        writeln!(s, "<g id=\"{name}\">").unwrap();
        for shape in pieces.iter().filter(|p| p.0 == li).map(|p| &p.1) {
            let id = if named.insert(shape.id) { format!(" id=\"s{}\"", shape.id) } else { String::new() };
            svg_piece(&mut s, shape, &mut n, &id, live);
        }
        s.push_str("</g>\n");
    }
    // Hyperlinks: a clickable area over each linked object; alternative text as its title.
    let esc = |u: &str| u.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    for h in hotspots(doc, page) {
        let r = h.rect;
        let title = h.alt.as_deref().map_or(String::new(), |a| format!("<title>{}</title>", esc(a)));
        let area = format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#fff\" fill-opacity=\"0\"/>", r.x0, r.y0, r.width(), r.height());
        match &h.url {
            Some(url) => writeln!(s, "<a href=\"{}\"{}>{title}{area}</a>", esc(url), h.alt.as_deref().map_or(String::new(), |a| format!(" aria-label=\"{}\"", esc(a)))).unwrap(),
            None => writeln!(s, "<g role=\"img\">{title}{area}</g>").unwrap(),
        }
    }
    s.push_str("</svg>\n");
    Ok(s)
}

/// Colour bookkeeping for a page: spot inks used (id -> process stand-in at
/// full strength), and whether RGB is written through the sRGB profile
/// (`CsRGB`, for PDF/X) instead of DeviceRGB.
#[derive(Default)]
struct Spots {
    map: std::collections::BTreeMap<u32, [f64; 4]>,
    icc_rgb: bool,
}

impl Spots {
    fn insert(&mut self, ink: u32, cmyk: [f64; 4]) {
        self.map.insert(ink, cmyk);
    }
}

fn spot_space(ink: u32) -> String {
    format!("Ink{ink}")
}

fn set_color(c: &mut Content, col: Color, fill: bool, spots: &mut Spots) {
    if let Color::Spot { ink, tint, c: cc, m, y, k } = col {
        // A Separation: the ink prints on its own plate, at the tint.
        spots.insert(ink, [cc, m, y, k]);
        let name = spot_space(ink);
        let space = pdf_writer::types::ColorSpaceOperand::Named(Name(name.as_bytes()));
        if fill {
            c.set_fill_color_space(space).set_fill_color([tint as f32]);
        } else {
            c.set_stroke_color_space(space).set_stroke_color([tint as f32]);
        }
        return;
    }
    if let (Color::Rgb { r, g, b }, true) = (col, spots.icc_rgb) {
        let space = pdf_writer::types::ColorSpaceOperand::Named(Name(b"CsRGB"));
        let v = [r as f32, g as f32, b as f32];
        if fill {
            c.set_fill_color_space(space).set_fill_color(v);
        } else {
            c.set_stroke_color_space(space).set_stroke_color(v);
        }
        return;
    }
    match (col, fill) {
        (Color::Rgb { r, g, b }, true) => c.set_fill_rgb(r as f32, g as f32, b as f32),
        (Color::Rgb { r, g, b }, false) => c.set_stroke_rgb(r as f32, g as f32, b as f32),
        (Color::Cmyk { c: cc, m, y, k }, true) => c.set_fill_cmyk(cc as f32, m as f32, y as f32, k as f32),
        (Color::Cmyk { c: cc, m, y, k }, false) => c.set_stroke_cmyk(cc as f32, m as f32, y as f32, k as f32),
        (Color::Spot { .. }, _) => unreachable!("handled above"),
    };
}

fn write_path(c: &mut Content, path: &BezPath) {
    let mut last = kurbo::Point::ORIGIN;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => c.move_to(p.x as f32, p.y as f32),
            PathEl::LineTo(p) => c.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(q, p) => {
                // Quadratic -> cubic.
                let a = last + (q - last) * (2.0 / 3.0);
                let b = p + (q - p) * (2.0 / 3.0);
                c.cubic_to(a.x as f32, a.y as f32, b.x as f32, b.y as f32, p.x as f32, p.y as f32)
            }
            PathEl::CurveTo(a, b, p) => c.cubic_to(a.x as f32, a.y as f32, b.x as f32, b.y as f32, p.x as f32, p.y as f32),
            PathEl::ClosePath => c.close_path(),
        };
        if let Some(p) = el.end_point() {
            last = p;
        }
    }
}

/// The drawing with its bitmaps no finer than `max_dpi` where they are placed, for smaller files.
// Limitation: bitmaps inside live effects (blends, envelopes, extrusions) keep their pixels.
pub fn lighter(doc: &Document, max_dpi: f64) -> Document {
    use curvexa_core::{Geometry, Shape};
    use kurbo::Affine;
    type Done = std::collections::HashMap<(*const u8, u32), std::sync::Arc<[u8]>>;
    fn walk(s: &mut Shape, outer: Affine, max_dpi: f64, done: &mut Done) {
        let at = outer * s.transform;
        match &mut s.geometry {
            Geometry::Group(v) => v.iter_mut().for_each(|k| walk(k, at, max_dpi, done)),
            Geometry::Clip { contents, .. } => contents.iter_mut().for_each(|k| walk(k, at, max_dpi, done)),
            Geometry::Image { w, png, .. } => {
                let c = at.as_coeffs();
                let want = (*w * c[0].hypot(c[1]) / 72.0 * max_dpi).round().max(1.0) as u32;
                let Some((pw, ph)) = png_size(png).filter(|p| want < p.0) else { return };
                if let Some(small) = done.get(&(png.as_ptr(), want)) {
                    *png = small.clone();
                    return;
                }
                let Ok(img) = image::load_from_memory(png) else { return };
                let h = (ph as f64 * want as f64 / pw as f64).round().max(1.0) as u32;
                let small = image::DynamicImage::ImageRgba8(image::imageops::resize(&img.to_rgba8(), want, h, image::imageops::FilterType::Triangle));
                let small = if img.color().has_alpha() { small } else { small.to_rgb8().into() };
                let mut out = std::io::Cursor::new(vec![]);
                if small.write_to(&mut out, image::ImageFormat::Png).is_ok() && out.get_ref().len() < png.len() {
                    let new: std::sync::Arc<[u8]> = out.into_inner().into();
                    done.insert((png.as_ptr(), want), new.clone());
                    *png = new;
                }
            }
            _ => {}
        }
    }
    let (mut out, mut done) = (doc.clone(), Done::new());
    for s in out.pages.iter_mut().flat_map(|p| &mut p.layers).chain(&mut out.master).flat_map(|l| &mut l.shapes) {
        walk(s, Affine::IDENTITY, max_dpi, &mut done);
    }
    out
}

#[test]
fn lighter_cuts_only_fine_bitmaps() {
    use curvexa_core::{Geometry, Shape};
    use kurbo::Affine;
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_fn(200, 100, |x, y| image::Rgb([(x * 7 + y * 13) as u8, (x * y) as u8, y as u8])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let img = |k: f64| Shape::new(Geometry::Image { w: 72.0, h: 36.0, png: png.get_ref().clone().into() }, Affine::scale(k));
    let mut doc = Document::default();
    // 200 dpi as placed, and 50 dpi in a group scaled up.
    doc.pages[0].layers[0].shapes = vec![img(1.0), Shape::new(Geometry::Group(vec![img(1.0)]), Affine::scale(4.0))];
    let l = lighter(&doc, 100.0);
    let size = |s: &Shape| match &s.geometry {
        Geometry::Image { png, .. } => png_size(png).unwrap(),
        _ => panic!(),
    };
    let s = &l.pages[0].layers[0].shapes;
    assert_eq!(size(&s[0]), (100, 50));
    let Geometry::Group(v) = &s[1].geometry else { panic!() };
    assert_eq!(size(&v[0]), (200, 100));
}

#[test]
fn pictures_keep_every_pixel_in_pdf_and_eps() {
    use curvexa_core::{Geometry, Shape};
    use curvexa_trace::bitmap::Bitmap;
    // Greys, colours, and colours with opacity.
    for (kind, dot) in [(0, (|v| [v, v, v, 255]) as fn(u8) -> [u8; 4]), (2, |v| [v, 255 - v, v / 2, 255]), (6, |v| [v, 90, 200, if v % 2 == 0 { 255 } else { 0 }])] {
        let b = Bitmap { w: 90, h: 70, rgba: (0..6300u32).flat_map(|i| dot((i * i / 11 % 253) as u8)).collect() };
        let png = b.png();
        assert_eq!(png[25], kind);
        let mut doc = Document::new(90.0, 70.0);
        let mut s = Shape::new(Geometry::Image { w: 90.0, h: 70.0, png: png.into() }, kurbo::Affine::IDENTITY);
        s.stroke = None;
        doc.pages[0].layers[0].shapes.push(s);
        let mut back = vec![pdf_import::import(&to_pdf(&doc)).unwrap().0];
        // (EPS has no opacity: the picture is laid on the paper.)
        if kind != 6 {
            back.push(ps_import::import(ps::to_eps(&doc, 0, "x").unwrap().as_bytes()).unwrap().0);
        }
        for d in back {
            let r = d.shapes().find_map(Bitmap::of).unwrap();
            assert_eq!((r.w, r.h), (90, 70));
            let seen = |b: &Bitmap| b.rgba.chunks(4).map(|p| if p[3] == 0 { [0; 4] } else { [p[0], p[1], p[2], p[3]] }).collect::<Vec<_>>();
            assert!(seen(&r) == seen(&b), "{kind}");
        }
    }
}

/// The bitmap `png` as a PDF image (with its alpha), written once however often it is used.
/// `placed` is its width on the page in points, for the resolution limit.
fn embed_image(pdf: &mut Pdf, alloc: &mut impl FnMut() -> Ref, embedded: &mut std::collections::HashMap<*const u8, Ref>, png: &[u8], placed: f64, opts: &press::PressOptions, srgb_icc: Option<Ref>) -> Option<Ref> {
    if let Some(&id) = embedded.get(&png.as_ptr()) {
        return Some(id);
    }
    // Finer than the limit as placed: fewer pixels.
    let fit = png_size(png).filter(|_| opts.max_dpi > 0.0).and_then(|(pw, ph)| {
        let want = (placed / 72.0 * opts.max_dpi).round() as u32;
        (want > 0 && want < pw).then(|| (want, ((ph as f64) * want as f64 / pw as f64).round().max(1.0) as u32))
    });
    let (pw, ph, data, parts, alpha) = image_streams(png, fit, opts.jpeg_quality, srgb_icc.is_none())?;
    let id = alloc();
    let mask = alpha.map(|a| {
        let mid = alloc();
        let mut m = pdf.image_xobject(mid, &a);
        png_rows(&mut m, pw, 1, 8);
        m.width(pw as i32).height(ph as i32).bits_per_component(8);
        m.color_space().device_gray();
        mid
    });
    let mut img = pdf.image_xobject(id, &data);
    match parts {
        None => {
            img.filter(pdf_writer::Filter::DctDecode);
        }
        Some((n, bits)) => png_rows(&mut img, pw, n, bits),
    }
    img.width(pw as i32).height(ph as i32).bits_per_component(parts.map_or(8, |p| p.1 as i32));
    match srgb_icc {
        Some(icc) => img.color_space().icc_based(icc),
        None if parts.is_some_and(|p| p.0 == 1) => img.color_space().device_gray(),
        None => img.color_space().device_rgb(),
    }
    if let Some(m) = mask {
        img.s_mask(m);
    }
    img.finish();
    embedded.insert(png.as_ptr(), id);
    Some(id)
}

/// The places an image's own unit square maps to: it fills it with its top row at y = 1, and page space here is Y down.
fn image_matrix(shape: &curvexa_core::Shape, w: f64, h: f64) -> [f32; 6] {
    (shape.transform * kurbo::Affine::new([w, 0.0, 0.0, -h, 0.0, h])).as_coeffs().map(|v| v as f32)
}

/// Greys running from `a` to `b`, or from `a` out to `radius`: positions (0..1) and how light.
fn grey_shading(pdf: &mut Pdf, alloc: &mut impl FnMut() -> Ref, radius: Option<f64>, a: kurbo::Point, b: kurbo::Point, stops: &[(f64, f64)]) -> Ref {
    let mut stops = stops.to_vec();
    // The function must cover 0..1.
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    stops.insert(0, (0.0, first.1));
    stops.push((1.0, last.1));
    stops.dedup_by(|b, a| b.0 <= a.0 && b.1 == a.1);
    if stops.len() < 2 {
        stops.push((1.0, last.1));
    }
    let parts: Vec<Ref> = stops
        .windows(2)
        .map(|w| {
            let id = alloc();
            pdf.exponential_function(id).domain([0.0, 1.0]).c0([w[0].1 as f32]).c1([w[1].1 as f32]).n(1.0);
            id
        })
        .collect();
    let (func, sh) = (alloc(), alloc());
    let mut st = pdf.stitching_function(func);
    st.domain([0.0, 1.0]).functions(parts.iter().copied());
    st.bounds(stops[1..stops.len() - 1].iter().map(|s| s.0 as f32));
    st.encode(parts.iter().flat_map(|_| [0.0f32, 1.0]));
    st.finish();
    let mut shading = pdf.function_shading(sh);
    if let Some(r) = radius {
        shading.shading_type(FunctionShadingType::Radial);
        shading.coords([a.x, a.y, 0.0, a.x, a.y, r].map(|v| v as f32));
    } else {
        shading.shading_type(FunctionShadingType::Axial);
        shading.coords([a.x, a.y, b.x, b.y].map(|v| v as f32));
    }
    shading.color_space().device_gray();
    shading.function(func).extend([true, true]);
    shading.finish();
    sh
}

/// A shape's fountain, pattern or texture transparency as a soft mask: a picture in greys
/// (white opaque, black clear), in page space. Returns the group it is drawn in.
fn soft_mask(pdf: &mut Pdf, alloc: &mut impl FnMut() -> Ref, embedded: &mut std::collections::HashMap<*const u8, Ref>, shape: &curvexa_core::Shape, opts: &press::PressOptions, srgb_icc: Option<Ref>) -> Option<Ref> {
    let bb = curvexa_render::marked(shape).inflate(1.0, 1.0);
    let bbox = pdf_writer::Rect::new(bb.x0 as f32, bb.y0 as f32, bb.x1 as f32, bb.y1 as f32);
    let fade = shape.fade.map(|f| {
        let form = alloc();
        let (a, b) = f.ends(shape.bbox());
        let sh = grey_shading(pdf, alloc, f.radial.then(|| (b - a).hypot()), a, b, &[(0.0, f.start), (1.0, f.end)]);
        let mut c = Content::new();
        c.shading(Name(b"Sh"));
        let data = c.finish();
        let mut x = pdf.form_xobject(form, &data);
        x.bbox(bbox);
        x.group().transparency().isolated(true).color_space().device_gray();
        x.resources().shadings().pair(Name(b"Sh"), sh);
        form
    });
    let Some(pieces) = &shape.mask_pieces else { return fade };
    let mut c = Content::new();
    let mut images: Vec<(String, Ref)> = vec![];
    let mut shades: Vec<(String, Ref)> = vec![];
    // The fade, if there is one too, on top of the pattern.
    let state = fade.map(|f| {
        let gs = alloc();
        pdf.ext_graphics(gs).soft_mask().subtype(pdf_writer::types::MaskType::Luminosity).group(f);
        c.set_parameters(Name(b"GS"));
        gs
    });
    let clipped_path = |c: &mut Content, path: &BezPath, even_odd: bool| {
        write_path(c, path);
        if even_odd { c.clip_even_odd() } else { c.clip_nonzero() };
        c.end_path();
    };
    for p in pieces.iter() {
        c.save_state();
        for (clip, even_odd) in &p.clip {
            clipped_path(&mut c, clip, *even_odd);
        }
        if let curvexa_core::Geometry::Image { w, h, png } = &p.geometry {
            if let Some(id) = embed_image(pdf, alloc, embedded, png, *w * p.transform.determinant().abs().sqrt(), opts, srgb_icc) {
                c.transform(image_matrix(p, *w, *h));
                let name = format!("Im{}", images.len());
                c.x_object(Name(name.as_bytes()));
                images.push((name, id));
            }
        } else {
            let grey = |col: Color| {
                let [r, g, b] = col.to_rgb();
                (0.2126 * r + 0.7152 * g + 0.0722 * b) as f32 * p.opacity as f32
            };
            let path = p.to_path();
            // Its line (or centre and radius) and greys, for a fountain.
            let run = match &p.fill {
                Fill::Linear { start, end, angle } => {
                    let (a, b) = gradient_line(path.bounding_box(), *angle);
                    Some((None, a, b, vec![(0.0, grey(*start) as f64), (1.0, grey(*end) as f64)]))
                }
                Fill::Fountain(f) => {
                    let b = path.bounding_box();
                    let (r, (a, e)) = if f.kind == curvexa_core::fountain::Kind::Radial { (Some(f.radius(b)), (f.centre(b), f.centre(b))) } else { (None, f.line(b)) };
                    Some((r, a, e, f.render_stops().iter().map(|s| (s.pos, grey(s.color) as f64)).collect()))
                }
                _ => None,
            };
            if let Some((r, a, b, stops)) = run {
                let name = format!("Sh{}", shades.len());
                shades.push((name.clone(), grey_shading(pdf, alloc, r, a, b, &stops)));
                c.save_state();
                clipped_path(&mut c, &curvexa_core::outline::closed_only(&path), p.even_odd);
                c.shading(Name(name.as_bytes()));
                c.restore_state();
            }
            let fill = match &p.fill {
                Fill::None | Fill::Linear { .. } | Fill::Fountain(_) => None,
                Fill::Solid(col) => Some(grey(*col)),
                Fill::Pattern(p) => Some(grey(p.average())),
                Fill::Texture(t) => Some(grey(t.average())),
                Fill::Mesh(m) => Some(grey(m.average())),
            };
            if let Some(g) = fill {
                c.set_fill_gray(g);
                write_path(&mut c, &curvexa_core::outline::closed_only(&path));
                if p.even_odd { c.fill_even_odd() } else { c.fill_nonzero() };
            }
            if let Some(st) = &p.stroke {
                c.set_stroke_gray(grey(st.color)).set_line_width(st.width as f32);
                write_path(&mut c, &path);
                c.stroke();
            }
        }
        c.restore_state();
    }
    let form = alloc();
    let data = c.finish();
    let mut x = pdf.form_xobject(form, &data);
    x.bbox(bbox);
    x.group().transparency().isolated(true).color_space().device_gray();
    let mut res = x.resources();
    if let Some(gs) = state {
        res.ext_g_states().pair(Name(b"GS"), gs);
    }
    let mut dict = res.shadings();
    for (name, id) in &shades {
        dict.pair(Name(name.as_bytes()), *id);
    }
    dict.finish();
    let mut dict = res.x_objects();
    for (name, id) in &images {
        dict.pair(Name(name.as_bytes()), *id);
    }
    Some(form)
}

/// Multi-page PDF. CMYK colours stay CMYK, so the file is usable for print.
pub fn to_pdf(doc: &Document) -> Vec<u8> {
    to_pdf_with(doc, &press::PressOptions::default())
}

/// PDF for print: `opts` adds bleed, printer marks, overprint of black and PDF/X-4.
/// The object data field that makes an object a hyperlink.
pub const URL_FIELD: &str = "URL";

/// The object data field holding an object's alternative text (for web exports).
pub const ALT_FIELD: &str = "Alt text";

/// An object with a link or alternative text: where it is and what it says.
pub struct Hotspot {
    pub rect: kurbo::Rect,
    /// The object's outline (page coordinates).
    pub outline: kurbo::BezPath,
    pub url: Option<String>,
    pub alt: Option<String>,
}

/// Objects on `page` with a link (`URL`) or alternative text (`Alt text`).
pub fn hotspots(doc: &Document, page: usize) -> Vec<Hotspot> {
    let Some(pg) = doc.pages.get(page) else { return vec![] };
    let field = |id, k: &str| doc.object_data.get(&id).and_then(|f| f.get(k)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    pg.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).filter(|s| !s.hidden).filter_map(|s| {
        let (url, alt) = (field(s.id, URL_FIELD), field(s.id, ALT_FIELD));
        (url.is_some() || alt.is_some()).then(|| Hotspot { rect: s.bbox(), outline: s.to_path(), url, alt })
    }).collect()
}

/// Linked objects on `page`: their box and address (an object data field `URL`).
pub fn links(doc: &Document, page: usize) -> Vec<(kurbo::Rect, String)> {
    let Some(pg) = doc.pages.get(page) else { return vec![] };
    pg.layers
        .iter()
        .filter(|l| l.visible)
        .flat_map(|l| &l.shapes)
        .filter(|s| !s.hidden)
        .filter_map(|s| Some((s.bbox(), doc.object_data.get(&s.id)?.get(URL_FIELD)?.trim().to_string())))
        .filter(|(_, u)| !u.is_empty())
        .collect()
}

pub fn to_pdf_with(doc: &Document, opts: &press::PressOptions) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let mut next = 1;
    let mut alloc = || {
        next += 1;
        Ref::new(next)
    };
    // PDF/X-4: version 1.6, the output profile and, for RGB colours, the sRGB profile.
    let (cmyk_icc, srgb_icc) = match &opts.pdfx {
        Some(x) => {
            pdf.set_version(1, 6);
            let a = alloc();
            pdf.icc_profile(a, &x.icc).n(4).alternate().device_cmyk();
            let b = x.srgb.as_ref().map(|bytes| {
                let id = alloc();
                pdf.icc_profile(id, bytes).n(3).alternate().device_rgb();
                id
            });
            (Some(a), b)
        }
        None => (None, None),
    };
    let reg = alloc(); // the Registration colour space object
    {
        let cs = pdf.indirect(reg).start::<pdf_writer::writers::ColorSpace>();
        let mut sep = cs.separation(Name(b"All"));
        sep.alternate_color_space().device_cmyk();
        let mut f = sep.tint_exponential();
        f.domain([0.0, 1.0]).range([0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);
        f.c0([0.0; 4]).c1([1.0; 4]).n(1.0);
        f.finish();
        sep.finish();
    }
    let page_count = doc.pages.len();
    let (catalog, tree) = (Ref::new(1), alloc());
    let page_ids: Vec<Ref> = doc.pages.iter().map(|_| alloc()).collect();
    if opts.pdfx.is_none() {
        pdf.catalog(catalog).pages(tree);
    }
    pdf.pages(tree).kids(page_ids.iter().copied()).count(doc.pages.len() as i32);
    // Link annotations, written once the pages are: (id, rect in PDF space, address).
    let mut annots: Vec<(Ref, pdf_writer::Rect, String)> = vec![];
    // Each distinct bitmap (by its shared bytes) is written once, however many tiles use it.
    let mut embedded: std::collections::HashMap<*const u8, Ref> = std::collections::HashMap::new();
    // Fonts of the text, embedded as subsets once every page is written.
    let mut fonts = pdf_fonts::PdfFonts::default();

    // Pages as drawn: with the master layers.
    // Texts with letters in other colours stay whole, so their words are found.
    let composed: Vec<_> = (0..doc.pages.len())
        .map(|i| {
            let mut pg = curvexa_core::library::composed(doc, i);
            let colours = take_colours(&mut pg);
            (pg, colours)
        })
        .collect();
    for (page_no, ((pg, colours), &page_id)) in composed.iter().zip(&page_ids).enumerate() {
        let (content_id, resources) = (alloc(), alloc());
        let mut c = Content::new();
        let (mut shadings, mut states, mut images) = (vec![], vec![], vec![]);
        let mut spots = Spots { icc_rgb: srgb_icc.is_some(), ..Default::default() };
        let boxes = press::Boxes::new(pg.width, pg.height, opts);
        c.save_state();
        // Page space is Y down; PDF is Y up. The page sits inside the slug margin.
        c.transform([1.0, 0.0, 0.0, -1.0, boxes.slug as f32, (pg.height + boxes.slug) as f32]);
        // Nothing prints past the bleed.
        c.rect((-boxes.bleed) as f32, (-boxes.bleed) as f32, (pg.width + 2.0 * boxes.bleed) as f32, (pg.height + 2.0 * boxes.bleed) as f32);
        c.clip_nonzero();
        c.end_path();
        // Overprint states, by (fill, outline).
        let mut op_states: std::collections::BTreeMap<(bool, bool), String> = Default::default();
        // Top-level text objects, and which of them go in as visible real text.
        let mut pieces = export_groups(pg, opts.bleed.max(0.0));
        // Every text object as drawn, at any depth (inside groups and PowerClips too, already
        // placed on the page and carrying their PowerClip's clip path).
        let mut texts: Vec<curvexa_core::Shape> = vec![];
        if opts.trap > 0.0 {
            // Every colour traps on its own.
            let mut apart = vec![];
            for (l, s) in pieces {
                match recoloured(&s, colours) {
                    Some(whole) => {
                        apart.extend(whole.leaves().into_iter().map(|p| (l, p)));
                        texts.push(whole);
                    }
                    None => apart.push((l, s)),
                }
            }
            pieces = apart;
            press::trap(&mut pieces, opts.trap);
        }
        let mut page_fonts: Vec<(String, Ref)> = vec![];
        // Groups being drawn: the content each stands in, its own drawing and its area.
        let mut open: Vec<(Content, Ref, pdf_writer::Rect)> = vec![];
        // What is left to draw, last first; None ends a group.
        let mut todo: Vec<Option<curvexa_core::Shape>> = pieces.into_iter().rev().map(|p| Some(p.1)).collect();
        while let Some(next) = todo.pop() {
            let Some(shape) = next else {
                let Some((outer, form, area)) = open.pop() else { continue };
                let data = std::mem::replace(&mut c, outer).finish();
                let mut x = pdf.form_xobject(form, &data);
                x.bbox(area);
                x.group().transparency().isolated(true);
                x.pair(Name(b"Resources"), resources);
                x.finish();
                let name = format!("Im{}", images.len());
                c.x_object(Name(name.as_bytes()));
                c.restore_state();
                images.push((name, form));
                continue;
            };
            let shape = recoloured(&shape, colours).unwrap_or(shape);
            // Plain text, with "text as fonts", is drawn as real text, in its place in the stacking
            // order and inside its clip; other text is drawn as outlines and gets an invisible copy
            // over it at the end.
            let as_text = opts.text_as_fonts && pdf_fonts::plain_text(&shape);
            if let (false, curvexa_core::Geometry::Text { spans, .. }) = (as_text, &shape.geometry) {
                texts.push(shape.clone());
                if spans.iter().any(|s| s.color.is_some()) {
                    todo.extend(shape.leaves().into_iter().rev().map(Some));
                    continue;
                }
            }
            let path = shape.to_path();
            let area = curvexa_core::outline::closed_only(&path);
            // Limitation: alpha is applied to fill and outline separately; a transparency group would composite them together.
            c.save_state();
            for (clip, even_odd) in &shape.clip {
                write_path(&mut c, clip);
                if *even_odd { c.clip_even_odd() } else { c.clip_nonzero() };
                c.end_path();
            }
            let alpha = shape.opacity;
            let mask = soft_mask(&mut pdf, &mut alloc, &mut embedded, &shape, opts, srgb_icc);
            let masked = mask.is_some();
            if alpha < 1.0 || masked || !shape.blend.is_normal() {
                let gs = alloc();
                let mut state = pdf.ext_graphics(gs);
                state.non_stroking_alpha(alpha as f32).stroking_alpha(alpha as f32).blend_mode(pdf_blend(shape.blend));
                if let Some(m) = mask {
                    state.soft_mask().subtype(pdf_writer::types::MaskType::Luminosity).group(m);
                }
                state.finish();
                let name = format!("GS{}", states.len());
                c.set_parameters(Name(name.as_bytes()));
                states.push((name, gs));
            }
            if let curvexa_core::Geometry::Group(kids) = shape.geometry {
                // A group that mixes as one object: a drawing of its own.
                let b = kids.iter().map(curvexa_render::marked).reduce(|a, b| a.union(b)).unwrap_or_default().inflate(1.0, 1.0);
                open.push((std::mem::replace(&mut c, Content::new()), alloc(), pdf_writer::Rect::new(b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32)));
                todo.push(None);
                todo.extend(kids.into_iter().rev().map(Some));
                continue;
            }
            // Overprint: set on the object, or solid black when the press options ask for it.
            let solid_black = |col: &Color| matches!(col.process(), Color::Cmyk { c, m, y, k } if c < 0.005 && m < 0.005 && y < 0.005 && k > 0.995);
            let op_fill = shape.overprint_fill || (opts.overprint_black && matches!(&shape.fill, Fill::Solid(col) if solid_black(col)));
            let op_line = shape.overprint_line || (opts.overprint_black && shape.stroke.as_ref().is_some_and(|st| solid_black(&st.color)));
            if op_fill || op_line {
                let n = op_states.len();
                let name = op_states.entry((op_fill, op_line)).or_insert_with(|| format!("OP{n}")).clone();
                if !states.iter().any(|(s, _): &(String, Ref)| *s == name) {
                    let gs = alloc();
                    pdf.ext_graphics(gs).overprint_fill(op_fill).overprint(op_line).overprint_mode(pdf_writer::types::OverprintMode::IgnoreZeroChannel);
                    states.push((name.clone(), gs));
                }
                c.set_parameters(Name(name.as_bytes()));
            }
            if as_text {
                let mut colour = |c: &mut Content, own: Option<Color>| {
                    if let (Some(col), _) | (None, Fill::Solid(col)) = (&own, &shape.fill) {
                        set_color(c, *col, true, &mut spots);
                    }
                };
                for u in fonts.write_text(&mut c, &shape, Some(&mut colour), &mut alloc) {
                    if !page_fonts.contains(&u) {
                        page_fonts.push(u);
                    }
                }
                c.restore_state();
                continue;
            }
            if let curvexa_core::Geometry::Image { w, h, png } = &shape.geometry {
                let made = embed_image(&mut pdf, &mut alloc, &mut embedded, png, *w * shape.transform.determinant().abs().sqrt(), opts, srgb_icc);
                if let Some(mut id) = made {
                    if masked {
                        // A picture's own transparency takes the place of the fade around it,
                        // unless the picture is in a group of its own.
                        let form = alloc();
                        let mut inner = Content::new();
                        inner.x_object(Name(b"Im"));
                        let data = inner.finish();
                        let mut x = pdf.form_xobject(form, &data);
                        x.bbox(pdf_writer::Rect::new(0.0, 0.0, 1.0, 1.0));
                        x.group().transparency().isolated(true);
                        x.resources().x_objects().pair(Name(b"Im"), id);
                        x.finish();
                        id = form;
                    }
                    c.transform(image_matrix(&shape, *w, *h));
                    let name = format!("Im{}", images.len());
                    c.x_object(Name(name.as_bytes()));
                    images.push((name, id));
                }
                c.restore_state();
                continue;
            }
            match &shape.fill {
                Fill::None => {}
                Fill::Fountain(f) => {
                    use curvexa_core::fountain::Kind;
                    let b = path.bounding_box();
                    let mut stops = f.render_stops();
                    // The stitched function must cover 0..1: hold the end colours out to the ends.
                    if stops.first().is_some_and(|st| st.pos > 0.0) {
                        stops.insert(0, curvexa_core::fountain::Stop { pos: 0.0, ..stops[0] });
                    }
                    if stops.last().is_some_and(|st| st.pos < 1.0) {
                        stops.push(curvexa_core::fountain::Stop { pos: 1.0, ..*stops.last().unwrap() });
                    }
                    // One spot ink throughout shades on its plate; all process colours in CMYK; else RGB.
                    let one_ink = match stops.first().map(|s| s.color) {
                        Some(Color::Spot { ink, .. }) if stops.iter().all(|s| matches!(s.color, Color::Spot { ink: i, .. } if i == ink)) => Some(ink),
                        _ => None,
                    };
                    let cmyk = stops.iter().all(|st| matches!(st.color.process(), Color::Cmyk { .. }));
                    let comps = |col: Color| -> Vec<f32> {
                        match (one_ink, col.process()) {
                            (Some(_), _) => vec![if let Color::Spot { tint, .. } = col { tint as f32 } else { 1.0 }],
                            (None, Color::Cmyk { c, m, y, k }) if cmyk => vec![c as f32, m as f32, y as f32, k as f32],
                            _ => col.to_rgb().map(|v| v as f32).to_vec(),
                        }
                    };
                    let parts: Vec<Ref> = stops.windows(2).map(|_| alloc()).collect();
                    for (w, &id) in stops.windows(2).zip(&parts) {
                        pdf.exponential_function(id).domain([0.0, 1.0]).c0(comps(w[0].color)).c1(comps(w[1].color)).n(1.0);
                    }
                    let (sh, func) = (alloc(), alloc());
                    {
                        let mut st = pdf.stitching_function(func);
                        st.domain([0.0, 1.0]).functions(parts.iter().copied());
                        st.bounds(stops[1..stops.len() - 1].iter().map(|s| s.pos as f32));
                        st.encode(parts.iter().flat_map(|_| [0.0f32, 1.0]));
                    }
                    let mut shading = pdf.function_shading(sh);
                    if f.kind == Kind::Radial {
                        let c = f.centre(b);
                        shading.shading_type(FunctionShadingType::Radial);
                        shading.coords([c.x, c.y, 0.0, c.x, c.y, f.radius(b)].map(|v| v as f32));
                    } else {
                        let (a, e) = f.line(b);
                        shading.shading_type(FunctionShadingType::Axial);
                        shading.coords([a.x, a.y, e.x, e.y].map(|v| v as f32));
                    }
                    match one_ink {
                        Some(ink) => {
                            let ink_cmyk = doc.ink(ink).map_or([0.0, 0.0, 0.0, 1.0], |i| i.cmyk);
                            let ink_name = doc.ink(ink).map_or(format!("Spot {ink}"), |i| i.name.clone());
                            let mut sep = shading.color_space().separation(Name(ink_name.as_bytes()));
                            sep.alternate_color_space().device_cmyk();
                            let mut tf = sep.tint_exponential();
                            tf.domain([0.0, 1.0]).range([0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);
                            tf.c0([0.0; 4]).c1(ink_cmyk.map(|v| v as f32)).n(1.0);
                            tf.finish();
                            sep.finish();
                        }
                        None if cmyk => shading.color_space().device_cmyk(),
                        None => match srgb_icc {
                            Some(icc) => shading.color_space().icc_based(icc),
                            None => shading.color_space().device_rgb(),
                        },
                    }
                    shading.function(func).extend([true, true]);
                    shading.finish();
                    let name = format!("Sh{}", shadings.len());
                    c.save_state();
                    write_path(&mut c, &area);
                    if shape.even_odd { c.clip_even_odd() } else { c.clip_nonzero() };
                    c.end_path();
                    c.shading(Name(name.as_bytes()));
                    c.restore_state();
                    shadings.push((name, sh));
                }
                Fill::Solid(_) | Fill::Pattern(_) | Fill::Texture(_) | Fill::Mesh(_) => {
                    let col = match &shape.fill {
                        Fill::Mesh(m) => m.average(),
                        Fill::Pattern(p) => p.average(),
                        Fill::Texture(t) => t.average(),
                        Fill::Solid(c) => *c,
                        _ => unreachable!(),
                    };
                    let col = &col;
                    set_color(&mut c, *col, true, &mut spots);
                    write_path(&mut c, &area);
                    if shape.even_odd { c.fill_even_odd() } else { c.fill_nonzero() };
                }
                Fill::Linear { start, end, angle } => {
                    let (a, b) = gradient_line(path.bounding_box(), *angle);
                    let (sh, func) = (alloc(), alloc());
                    // Two tints of one spot ink shade on that ink's plate; otherwise both ends
                    // must share one colour space, and mixed pairs fall back to RGB.
                    // Limitation: a fountain between two different inks (or an ink and a process colour)
                    // prints as process colour.
                    let one_ink = match (start, end) {
                        (Color::Spot { ink: i, tint: t0, c, m, y, k }, Color::Spot { ink: j, tint: t1, .. }) if i == j => Some((*i, *t0, *t1, [*c, *m, *y, *k])),
                        _ => None,
                    };
                    if let Some((ink, t0, t1, stand_in)) = one_ink {
                        pdf.exponential_function(func).domain([0.0, 1.0]).c0([t0 as f32]).c1([t1 as f32]).n(1.0);
                        let cmyk = doc.ink(ink).map_or(stand_in, |i| i.cmyk);
                        let ink_name = doc.ink(ink).map_or(format!("Spot {ink}"), |i| i.name.clone());
                        let mut s = pdf.function_shading(sh);
                        s.shading_type(FunctionShadingType::Axial);
                        {
                            let mut sep = s.color_space().separation(Name(ink_name.as_bytes()));
                            sep.alternate_color_space().device_cmyk();
                            let mut f = sep.tint_exponential();
                            f.domain([0.0, 1.0]).range([0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);
                            f.c0([0.0; 4]).c1(cmyk.map(|v| v as f32)).n(1.0);
                            f.finish();
                            sep.finish();
                        }
                        s.coords([a.x, a.y, b.x, b.y].map(|v| v as f32)).function(func).extend([true, true]);
                        s.finish();
                    } else {
                        let (cs_cmyk, c0, c1) = match (&start.process(), &end.process()) {
                            (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => {
                                (true, vec![*c, *m, *y, *k], vec![*c2, *m2, *y2, *k2])
                            }
                            _ => (false, start.to_rgb().to_vec(), end.to_rgb().to_vec()),
                        };
                        pdf.exponential_function(func)
                            .domain([0.0, 1.0])
                            .c0(c0.iter().map(|&v| v as f32))
                            .c1(c1.iter().map(|&v| v as f32))
                            .n(1.0);
                        let mut s = pdf.function_shading(sh);
                        s.shading_type(FunctionShadingType::Axial);
                        match (cs_cmyk, srgb_icc) {
                            (true, _) => s.color_space().device_cmyk(),
                            (false, Some(icc)) => s.color_space().icc_based(icc),
                            (false, None) => s.color_space().device_rgb(),
                        }
                        s.coords([a.x, a.y, b.x, b.y].map(|v| v as f32)).function(func).extend([true, true]);
                        s.finish();
                    }
                    let name = format!("Sh{}", shadings.len());
                    c.save_state();
                    write_path(&mut c, &area);
                    if shape.even_odd { c.clip_even_odd() } else { c.clip_nonzero() };
                    c.end_path();
                    c.shading(Name(name.as_bytes()));
                    c.restore_state();
                    shadings.push((name, sh));
                }
            }
            if let Some(st) = &shape.stroke {
                use pdf_writer::types::{LineCapStyle, LineJoinStyle};
                let (line, heads) = curvexa_core::outline::arrows(&path, st);
                set_color(&mut c, st.color, false, &mut spots);
                c.set_line_width(st.width as f32);
                c.set_line_cap(match st.cap {
                    curvexa_core::Cap::Butt => LineCapStyle::ButtCap,
                    curvexa_core::Cap::Round => LineCapStyle::RoundCap,
                    curvexa_core::Cap::Square => LineCapStyle::ProjectingSquareCap,
                });
                c.set_line_join(match st.join {
                    curvexa_core::Join::Miter => LineJoinStyle::MiterJoin,
                    curvexa_core::Join::Round => LineJoinStyle::RoundJoin,
                    curvexa_core::Join::Bevel => LineJoinStyle::BevelJoin,
                });
                c.set_miter_limit(st.miter_ratio() as f32);
                c.set_dash_pattern(st.dash_lengths().iter().map(|&d| d as f32), st.dash_offset() as f32);
                write_path(&mut c, &line);
                c.stroke();
                if !heads.is_empty() {
                    set_color(&mut c, st.color, true, &mut spots);
                    for h in &heads {
                        write_path(&mut c, h);
                    }
                    c.fill_nonzero();
                }
            }
            c.restore_state();
        }
        // Text drawn as outlines gets an invisible copy in its own (embedded, subset) font over
        // it, so the PDF can be searched and copied from.
        for s in &texts {
            c.save_state();
            let used = fonts.write_text(&mut c, s, None, &mut alloc);
            c.restore_state();
            for u in used {
                if !page_fonts.contains(&u) {
                    page_fonts.push(u);
                }
            }
        }
        c.restore_state();
        if opts.marks {
            press::marks(&mut c, &boxes, pg, doc, opts, page_no, page_count);
        }
        pdf.stream(content_id, &c.finish());
        let mut page = pdf.page(page_id);
        page.media_box(boxes.media());
        page.trim_box(boxes.trim());
        page.bleed_box(boxes.bleed_box());
        page.parent(tree);
        page.contents(content_id);
        let mine: Vec<Ref> = links(doc, page_no)
            .into_iter()
            .map(|(r, url)| {
                let id = alloc();
                let (s, h) = (boxes.slug as f32, (pg.height + boxes.slug) as f32);
                annots.push((id, pdf_writer::Rect::new(s + r.x0 as f32, h - r.y1 as f32, s + r.x1 as f32, h - r.y0 as f32), url));
                id
            })
            .collect();
        if !mine.is_empty() {
            page.annotations(mine);
        }
        page.pair(Name(b"Resources"), resources);
        page.finish();
        let mut res = pdf.indirect(resources).start::<pdf_writer::writers::Resources>();
        if !page_fonts.is_empty() {
            let mut dict = res.fonts();
            for (name, id) in &page_fonts {
                dict.pair(Name(name.as_bytes()), *id);
            }
        }
        let mut dict = res.shadings();
        for (name, id) in &shadings {
            dict.pair(Name(name.as_bytes()), *id);
        }
        dict.finish();
        let mut gs = res.ext_g_states();
        for (name, id) in &states {
            gs.pair(Name(name.as_bytes()), *id);
        }
        gs.finish();
        let mut xo = res.x_objects();
        for (name, id) in &images {
            xo.pair(Name(name.as_bytes()), *id);
        }
        xo.finish();
        let mut spaces = res.color_spaces();
        spaces.pair(Name(b"CsAll"), reg);
        if let Some(icc) = srgb_icc {
            spaces.insert(Name(b"CsRGB")).start::<pdf_writer::writers::ColorSpace>().icc_based(icc);
        }
        for (&ink, &stand_in) in &spots.map {
            let cmyk = doc.ink(ink).map_or(stand_in, |i| i.cmyk);
            let ink_name = doc.ink(ink).map_or(format!("Spot {ink}"), |i| i.name.clone());
            let key = spot_space(ink);
            let mut sep = spaces.insert(Name(key.as_bytes())).start::<pdf_writer::writers::ColorSpace>().separation(Name(ink_name.as_bytes()));
            sep.alternate_color_space().device_cmyk();
            let mut f = sep.tint_exponential();
            f.domain([0.0, 1.0]).range([0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);
            f.c0([0.0; 4]).c1(cmyk.map(|v| v as f32)).n(1.0);
            f.finish();
            sep.finish();
        }
    }
    if let (Some(x), Some(icc)) = (&opts.pdfx, cmyk_icc) {
        press::pdfx_catalog(&mut pdf, catalog, tree, x, icc, &opts.title, &mut alloc);
    }
    fonts.finish(&mut pdf);
    for (id, rect, url) in annots {
        let mut a = pdf.annotation(id);
        a.subtype(pdf_writer::types::AnnotationType::Link).rect(rect).border(0.0, 0.0, 0.0, None);
        a.action().action_type(pdf_writer::types::ActionType::Uri).uri(pdf_writer::Str(url.as_bytes()));
    }
    // Document properties.
    if !doc.info.is_empty() {
        let id = alloc();
        let mut info = pdf.document_info(id);
        for (k, v) in &doc.info {
            let t = pdf_writer::TextStr(v);
            match k.as_str() {
                "Title" => drop(info.title(t)),
                "Author" => drop(info.author(t)),
                "Subject" => drop(info.subject(t)),
                "Keywords" => drop(info.keywords(t)),
                _ => {}
            }
        }
        info.creator(pdf_writer::TextStr("Curvexa"));
    }
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files of outlines keep shapes whose fill is drawn as a picture, and arrowheads.
    #[test]
    fn outline_files_keep_every_shape() {
        use curvexa_core::{fountain, Geometry, Shape, Stroke};
        let kinds = [fountain::Kind::Linear, fountain::Kind::Radial, fountain::Kind::Conical, fountain::Kind::Square];
        let mut doc = Document::new(400.0, 300.0);
        for (i, k) in kinds.into_iter().enumerate() {
            let mut s = Shape::new(Geometry::Ellipse { rx: 30.0, ry: 20.0 }, kurbo::Affine::translate((50.0 + 80.0 * i as f64, 50.0)));
            (s.id, s.fill, s.stroke) = (i as u64 + 1, Fill::Fountain(Box::new(fountain::Fountain::two(k, Color::BLACK, Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }, 20.0))), None);
            doc.pages[0].layers[0].shapes.push(s);
        }
        assert_eq!(hpgl::cut_paths(&doc, 0, &Default::default()).unwrap().len(), 4);
        assert_eq!(dxf::import(&dxf::to_dxf(&doc, 0, dxf::DEFAULT_VERSION).unwrap()).unwrap().1.objects, 4);
        let mut line = Shape::new(Geometry::Path(BezPath::from_svg("M50,200 L150,200").unwrap()), kurbo::Affine::IDENTITY);
        line.stroke = Some(Stroke { end_arrow: Some(curvexa_core::Arrow::standard(0.5)), ..Stroke::solid(Color::BLACK, 2.0) });
        doc.pages[0].layers[0].shapes = vec![line];
        assert_eq!(outline_pieces(&doc.pages[0]).len(), 2, "the line and its arrowhead");
    }

    #[test]
    fn transparency_fades_reach_pdf() {
        let mut doc = Document::new(300.0, 300.0);
        let square = |x: f64, y: f64, w: f64| {
            let mut s = curvexa_core::Shape::new(curvexa_core::Geometry::Rect { w, h: 80.0, radius: 0.0 }, kurbo::Affine::translate((x, y)));
            (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
            s
        };
        let fade = |radial, start, end| Some(curvexa_core::Fade { radial, angle: 0.0, start, end });
        let checks = |w: Color, b: Color| {
            let mut t = curvexa_core::Shape::new(curvexa_core::Geometry::Rect { w: 10.0, h: 20.0, radius: 0.0 }, kurbo::Affine::IDENTITY);
            (t.fill, t.stroke) = (Fill::Solid(w), None);
            let mut u = t.clone();
            (u.fill, u.transform) = (Fill::Solid(b), kurbo::Affine::translate((10.0, 0.0)));
            Some(Box::new(Fill::Pattern(Box::new(curvexa_core::pattern::Pattern::new(curvexa_core::pattern::Tile::Vector { shapes: vec![t, u], cell: [20.0, 20.0] }, 20.0, 20.0)))))
        };
        let white = Color::Rgb { r: 1.0, g: 1.0, b: 1.0 };
        let (mut a, mut b, mut c, mut d) = (square(10.0, 10.0, 200.0), square(10.0, 100.0, 80.0), square(10.0, 200.0, 100.0), square(150.0, 200.0, 100.0));
        a.fade = fade(false, 1.0, 0.0);
        b.fade = fade(true, 0.0, 1.0);
        c.mask = checks(white, Color::BLACK);
        (d.mask, d.fade) = (checks(white, Color::BLACK), fade(false, 1.0, 0.0));
        let mut e = square(150.0, 100.0, 100.0);
        use curvexa_core::texture::{Kind, Texture};
        e.mask = Some(Box::new(Fill::Texture(Texture { kind: Kind::Wood, a: white, b: Color::BLACK, scale: 40.0, seed: 2, angle: 15.0, softness: 0.0, detail: 5 })));
        doc.pages[0].layers[0].shapes.extend([a, b, c, d, e]);
        let pdf = to_pdf(&doc);
        if let Ok(p) = std::env::var("CURVEXA_TEST_PDF") {
            std::fs::write(p, &pdf).unwrap();
        }
        let has = |s: &[u8]| pdf.windows(s.len()).filter(|w| *w == s).count();
        // One mask each, and the pattern mask with a fade nests one more.
        assert_eq!(has(b"/Luminosity"), 6);
    }

    #[test]
    fn texture_tiles_embed_one_image() {
        use curvexa_core::texture::{Kind, Texture};
        let mut doc = Document::new(300.0, 300.0);
        let mut big = curvexa_core::Shape::new(curvexa_core::Geometry::Rect { w: 280.0, h: 280.0, radius: 0.0 }, kurbo::Affine::IDENTITY);
        big.fill = Fill::Texture(Texture { kind: Kind::Wood, a: Color::BLACK, b: Color::cmyk(0.0, 0.0, 0.0, 0.0), scale: 5.0, seed: 2, angle: 15.0, softness: 0.0, detail: 5 });
        doc.pages[0].layers[0].shapes.push(big);
        let pdf = String::from_utf8_lossy(&to_pdf(&doc)).into_owned();
        assert!(pdf.matches(" Do
").count() > 20, "many tiles drawn");
        assert_eq!(pdf.matches("/Subtype /Image").count(), 1, "one image embedded");
    }

    #[test]
    fn links_and_properties_reach_pdf_and_svg() {
        let mut e = curvexa_core::Engine::new(curvexa_core::sample());
        e.apply(curvexa_core::Command::SetObjectData { id: 1, key: URL_FIELD.into(), value: Some("https://example.org/a?b=1&c=2".into()) }).unwrap();
        e.apply(curvexa_core::Command::SetDocInfo { key: "Title".into(), value: "Chondrite map".into() }).unwrap();
        let pdf = String::from_utf8_lossy(&to_pdf(&e.doc)).into_owned();
        assert!(pdf.contains("/Subtype /Link") && pdf.contains("/URI (https://example.org/a?b=1&c=2)"), "link annotation");
        assert!(pdf.contains("/Title (Chondrite map)"));
        let svg = to_svg(&e.doc, 0).unwrap();
        assert!(svg.contains("<a href=\"https://example.org/a?b=1&amp;c=2\">"));
        // Hidden objects do not export.
        e.apply(curvexa_core::Command::SetHidden { id: 2, hidden: true }).unwrap();
        assert!(!to_svg(&e.doc, 0).unwrap().contains("id=\"s2\""));
        // Every id in the SVG is used once only.
        let svg = to_svg(&e.doc, 0).unwrap();
        let ids: Vec<&str> = svg.split(" id=\"").skip(1).map(|t| t.split('"').next().unwrap()).collect();
        let mut uniq = ids.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), ids.len(), "{ids:?}");
    }

    #[test]
    fn exports_sample() {
        let doc = curvexa_core::sample();
        let svg = to_svg(&doc, 0).unwrap();
        assert_eq!(svg.matches("<path ").count(), 4);
        assert!(svg.contains("linearGradient") && svg.contains("fill=\"#00aeef\""));

        let pdf = to_pdf(&doc);
        let text = String::from_utf8_lossy(&pdf);
        assert!(pdf.starts_with(b"%PDF-") && text.contains("/ShadingType 2") && text.contains("/Count 1"));
        // PowerClip: the star inside the rectangle is clipped in both formats.
        let mut e = curvexa_core::Engine::new(doc.clone());
        e.apply(curvexa_core::Command::PlaceInside { frame: 1, contents: vec![3] }).unwrap();
        let clipped_svg = to_svg(&e.doc, 0).unwrap();
        assert!(clipped_svg.contains("<clipPath id=\"c") && clipped_svg.contains("clip-path=\"url(#c"));
        let clipped_pdf = String::from_utf8_lossy(&to_pdf(&e.doc)).into_owned();
        assert!(clipped_pdf.contains("W\nn") || clipped_pdf.contains("W*\nn"), "no clip operator in PDF");
        // Outline features reach both formats: a dashed, round-capped open line with an end arrow.
        let mut line = kurbo::BezPath::new();
        line.move_to((10.0, 10.0));
        line.line_to((90.0, 10.0));
        let mut shape = curvexa_core::Shape::new(curvexa_core::Geometry::Path(line), kurbo::Affine::IDENTITY);
        let st = shape.stroke.as_mut().unwrap();
        (st.dash, st.cap, st.end_arrow) = (vec![4.0, 2.0], curvexa_core::Cap::Round, Some(curvexa_core::Arrow::standard(0.5)));
        let mut e = curvexa_core::Engine::new(curvexa_core::Document::new(100.0, 20.0));
        e.apply(curvexa_core::Command::AddShape { page: 0, layer: 0, shape }).unwrap();
        let out_svg = to_svg(&e.doc, 0).unwrap();
        assert!(out_svg.contains("stroke-dasharray=\"2 1\"") && out_svg.contains("stroke-linecap=\"round\""), "{out_svg}");
        assert_eq!(out_svg.matches("<path ").count(), 2, "line and arrowhead: {out_svg}");
        let out_pdf = String::from_utf8_lossy(&to_pdf(&e.doc)).into_owned();
        assert!(out_pdf.contains("[2 1] 0 d") && out_pdf.contains("1 J"), "dash and round cap in PDF");
        // Spot colours become Separation inks with their names and CMYK stand-ins.
        let mut e = curvexa_core::Engine::new(doc.clone());
        let ink = e.apply(curvexa_core::Command::AddInk { name: "PANTONE 286 C".into(), cmyk: [1.0, 0.75, 0.0, 0.0] }).unwrap()[0] as u32;
        let blue = e.doc.ink(ink).unwrap().at(0.4);
        e.apply(curvexa_core::Command::SetFill { id: 2, fill: Fill::Solid(blue) }).unwrap();
        let spot_pdf = String::from_utf8_lossy(&to_pdf(&e.doc)).into_owned();
        assert!(spot_pdf.contains("/Separation /PANTONE#20286#20C /DeviceCMYK"), "separation named after the ink");
        assert!(spot_pdf.contains("/Ink1 cs") && spot_pdf.contains("0.4 scn"), "filled with the ink at 40%");
        // A fountain between two tints of the ink shades on its plate.
        let fountain = Fill::Linear { start: e.doc.ink(ink).unwrap().at(1.0), end: e.doc.ink(ink).unwrap().at(0.1), angle: 0.0 };
        let mut e2 = curvexa_core::Engine::new(e.doc.clone());
        e2.apply(curvexa_core::Command::SetFill { id: 1, fill: fountain }).unwrap();
        let fountain_pdf = String::from_utf8_lossy(&to_pdf(&e2.doc)).into_owned();
        assert!(fountain_pdf.contains("/ShadingType 2") && fountain_pdf.matches("/Separation /PANTONE#20286#20C").count() >= 2, "inline separation in the shading");
        // Screen and SVG show the CMYK stand-in at the tint.
        assert!(to_svg(&e.doc, 0).unwrap().contains(&hex(blue.process())));
        // The ellipse is 80% opaque.
        assert!(svg.contains("opacity=\"0.8\"") && text.contains("/ca 0.8"));
    }
}

/// Drawing files `load` reads, by extension.
pub const LOADABLE: [&str; 16] = ["cvx", "odraw", "cdr", "cmx", "emf", "wmf", "cgm", "pdf", "ai", "eps", "ps", "vsdx", "psd", "dxf", "svg", "svgz"];

/// Pictures `load` and `picture` read, by extension.
pub use curvexa_trace::read::PICTURES;

/// A picture file as an image object at its own size, and what to say about it.
pub fn picture(bytes: Vec<u8>) -> Result<(curvexa_core::Shape, String), String> {
    guarded(|| curvexa_trace::read::shape(bytes, None))
}

/// The text file of the same name beside a picture, if a microscope wrote it.
fn beside(picture: &std::path::Path) -> Option<String> {
    use std::io::Read as _;
    let mut b = vec![];
    std::fs::File::open(picture.with_extension("txt")).ok()?.take(1 << 16).read_to_end(&mut b).ok()?;
    let s = String::from_utf8_lossy(&b);
    s.contains("$CM_FORMAT").then(|| s.into_owned())
}

/// Runs a file reader; one that crashes on a damaged file gives an error, so the drawing
/// already open is not lost with it.
pub(crate) fn guarded<T>(read: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).unwrap_or_else(|_| Err("the file is damaged, or of a kind Curvexa cannot read".into()))
}

/// Opens any drawing Curvexa reads as a document, with notes on what was
/// approximated (the reader's summary and first warnings).
pub fn load(path: &std::path::Path) -> Result<(Document, Vec<String>), String> {
    load_as(path, &Default::default())
}

/// The same; of a PDF, what is `wanted` of it.
pub fn load_as(path: &std::path::Path, wanted: &pdf_import::Wanted) -> Result<(Document, Vec<String>), String> {
    let lower = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_ascii_lowercase());
    let bytes = || std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    Ok(match lower.as_str() {
        "cdr" | "cmx" => {
            let (doc, report) = cdr::import(&bytes()?)?;
            let mut notes = vec![report.summary()];
            notes.extend(report.warnings.iter().take(10).map(|w| format!("  reader: {w}")));
            (doc, notes)
        }
        "emf" | "wmf" => emf::import(&bytes()?).map(|(d, r)| (d, vec![r.summary()]))?,
        "cgm" => cgm::import(&bytes()?).map(|(d, r)| (d, vec![r.summary()]))?,
        "pdf" | "ai" | "eps" | "ps" => {
            // (Illustrator files are PDF since version 9 and PostScript before it.)
            let b = bytes()?;
            let read = if pdf_import::is(&b) { pdf_import::import_as } else { ps_import::import_as };
            read(&b, wanted).map(|(d, r)| (d, vec![r.summary().replacen("PDF", &lower.to_uppercase(), 1)]))?
        }
        "vsdx" => vsdx::import(&bytes()?).map(|(d, r)| (d, vec![r.summary()]))?,
        "psd" => (psd::import(&bytes()?)?, vec![]),
        "dxf" => dxf::import(&bytes()?).map(|(d, r)| (d, vec![r.summary()]))?,
        "svg" | "svgz" => svg_import::import(bytes()?).map(|(d, r)| (d, vec![r.summary()]))?,
        e if PICTURES.contains(&e) => {
            let (doc, note) = picture_page(bytes()?, beside(path).as_deref())?;
            (doc, vec![note])
        }
        _ => (read_cvx(&bytes()?)?, vec![]),
    })
}

/// A picture file's bytes on a page of its own size, and a note on it. `text`: what a microscope wrote beside it.
pub fn picture_page(bytes: Vec<u8>, text: Option<&str>) -> Result<(Document, String), String> {
    let (mut s, note) = guarded(|| curvexa_trace::read::shape(bytes, text))?;
    let curvexa_core::Geometry::Image { w, h, .. } = s.geometry else { return Err("not a readable image".into()) };
    let mut doc = Document::new(w, h);
    s.id = doc.next_id;
    doc.next_id += 1;
    doc.pages[0].layers[0].shapes.push(s);
    Ok((doc, note))
}

/// A Curvexa drawing file: a ZIP holding the document as compact JSON
/// (`document.json`), deflated; much smaller than the JSON alone, where
/// embedded bitmaps are base64.
pub fn save_cvx(doc: &Document) -> Vec<u8> {
    use std::io::Write as _;
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut out);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("document.json", opts).expect("zip in memory");
        z.write_all(doc.to_json().as_bytes()).expect("zip in memory");
        z.finish().expect("zip in memory");
    }
    out.into_inner()
}

/// Reads a .cvx file: the ZIP container, or the plain JSON earlier versions wrote.
pub fn read_cvx(bytes: &[u8]) -> Result<Document, String> {
    guarded(|| cvx(bytes))
}

fn cvx(bytes: &[u8]) -> Result<Document, String> {
    if bytes.starts_with(b"PK\x03\x04") {
        use std::io::Read as _;
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("the file is damaged or incomplete ({e})"))?;
        let mut s = String::new();
        z.by_name("document.json").map_err(|e| format!("the file is damaged or incomplete ({e})"))?.read_to_string(&mut s).map_err(|e| e.to_string())?;
        return Document::from_json(&s);
    }
    Document::from_json(&String::from_utf8_lossy(bytes))
}

#[cfg(test)]
mod font_tests {
    use curvexa_core::{Color, Command, Document, Engine, Fill, Geometry, Shape};

    /// Words with letters in other colours or lines under them are found, once, in every kind of PDF.
    #[test]
    fn coloured_and_lined_text_stays_text() {
        use curvexa_core::text::{Align, TextSpan};
        let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
        let run = |t: &str| TextSpan { text: t.into(), ..Default::default() };
        let spans = vec![run("Iron "), TextSpan { color: Some(red), underline: true, ..run("red") }, run(" dust")];
        let mut s = Shape::new(Geometry::Text { text: "Iron red dust".into(), font: "Arial".into(), size: 24.0, spans, align: Align::Left, wrap: None, para: Default::default() }, kurbo::Affine::translate((20.0, 60.0)));
        (s.fill, s.stroke, s.opacity) = (Fill::Solid(Color::BLACK), None, 0.5);
        if s.to_path().elements().is_empty() {
            return; // no fonts on this machine
        }
        let mut doc = Document::new(300.0, 200.0);
        doc.pages[0].layers[0].shapes = vec![s];
        for (text_as_fonts, trap) in [(false, 0.0), (true, 0.0), (false, 0.5)] {
            let pdf = super::to_pdf_with(&doc, &super::press::PressOptions { text_as_fonts, trap, ..Default::default() });
            let read = lopdf::Document::load_mem(&pdf).unwrap();
            let words = read.extract_text(&[1]).unwrap().replace('\n', "");
            assert_eq!(words.matches("Iron red dust").count(), 1, "{text_as_fonts} {trap}: {words:?}");
            let page = String::from_utf8_lossy(&read.get_page_content(read.get_pages()[&1])).into_owned();
            assert!(page.contains("1 0 0 rg"), "the red is there: {page}");
            // Only the line is drawn when the letters are text.
            assert_eq!(page.contains(" c\n"), !text_as_fonts, "{page}");
        }
    }

    #[test]
    fn text_goes_in_as_an_embedded_subset_font() {
        let mut e = Engine::new(Document::new(300.0, 200.0));
        let mut s = Shape::new(
            Geometry::Text { text: "Meteorites and shock".into(), font: "Arial".into(), size: 24.0, spans: vec![], align: curvexa_core::text::Align::Left, wrap: None, para: Default::default() },
            kurbo::Affine::translate((20.0, 60.0)),
        );
        (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
        e.apply(Command::AddShape { page: 0, layer: 0, shape: s }).unwrap();
        if curvexa_core::text::glyphs_para(&[curvexa_core::text::TextSpan { text: "M".into(), ..Default::default() }], "Arial", 24.0, 28.0, curvexa_core::text::Align::Left, &Default::default()).is_empty() {
            return; // no fonts on this machine
        }
        let outlines = super::to_pdf(&e.doc);
        let o = super::press::PressOptions { text_as_fonts: true, ..Default::default() };
        let fonts = super::to_pdf_with(&e.doc, &o);
        for pdf in [&outlines, &fonts] {
            let t = String::from_utf8_lossy(pdf);
            for need in ["/Type0", "/Identity-H", "/ToUnicode", "/CIDFontType2", "/FontFile2"] {
                assert!(t.contains(need), "missing {need}");
            }
        }
        // Real text replaces the outlines: no glyph curves left in the page.
        assert!(fonts.len() < outlines.len(), "{} vs {}", fonts.len(), outlines.len());
        let doc = lopdf::Document::load_mem(&fonts).unwrap();
        let text = doc.extract_text(&[1]).unwrap();
        assert!(text.contains("Meteorites and shock"), "{text:?}");

        // Text inside a group is found too, in both modes.
        let mut label = Shape::new(
            Geometry::Text { text: "Grouped label".into(), font: "Arial".into(), size: 14.0, spans: vec![], align: curvexa_core::text::Align::Left, wrap: None, para: Default::default() },
            kurbo::Affine::translate((30.0, 150.0)),
        );
        (label.fill, label.stroke) = (Fill::Solid(Color::BLACK), None);
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: label }).unwrap()[0];
        let dot = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Ellipse { rx: 3.0, ry: 3.0 }, kurbo::Affine::translate((20.0, 150.0))) }).unwrap()[0];
        e.apply(Command::Group { ids: vec![id, dot] }).unwrap();
        for pdf in [super::to_pdf(&e.doc), super::to_pdf_with(&e.doc, &o)] {
            let doc = lopdf::Document::load_mem(&pdf).unwrap();
            let text = doc.extract_text(&[1]).unwrap();
            assert!(text.contains("Grouped label"), "{text:?}");
        }
    }
}

#[cfg(test)]
mod cvx_tests {
    #[test]
    fn compressed_files_round_trip_and_old_files_still_open() {
        let doc = curvexa_core::sample();
        let packed = super::save_cvx(&doc);
        assert!(packed.starts_with(b"PK"));
        assert!(packed.len() < doc.to_json().len() / 2, "{} vs {}", packed.len(), doc.to_json().len());
        assert_eq!(super::read_cvx(&packed).unwrap(), doc);
        assert_eq!(super::read_cvx(doc.to_json().as_bytes()).unwrap(), doc);
    }
}


#[cfg(test)]
mod damaged_tests {
    use super::*;

    /// A damaged copy of `b`: cut short, or with a few bytes or whole numbers changed.
    fn damage(b: &[u8], next: &mut impl FnMut() -> usize) -> Vec<u8> {
        let mut b = b.to_vec();
        for _ in 0..1 + next() % 4 {
            if b.is_empty() {
                break;
            }
            let at = next() % b.len();
            match next() % 8 {
                0 => b.truncate(at),
                1 | 2 => b[at] = next() as u8,
                3 => b[at] ^= 1 << (next() % 8),
                4 | 5 => {
                    let v = [[0xff; 4], [0; 4], [0xff, 0xff, 0xff, 0x7f], [0, 0, 0, 0x80]][next() % 4];
                    b.iter_mut().skip(at).zip(v).for_each(|(b, v)| *b = v);
                }
                // A digit of a text format; and a piece repeated.
                6 => b.iter_mut().skip(at).find(|c| c.is_ascii_digit()).into_iter().for_each(|c| *c = b"0-9.e"[next() % 5]),
                _ => {
                    let piece = b[at..(at + 1 + next() % 60).min(b.len())].to_vec();
                    b.splice(at..at, piece);
                }
            }
        }
        b
    }

    /// `b`, a ZIP, with one of its files damaged.
    fn damage_zip(b: &[u8], next: &mut impl FnMut() -> usize) -> Vec<u8> {
        use std::io::{Read as _, Write as _};
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(b)).unwrap();
        let (hit, mut out) = (next() % z.len(), zip::ZipWriter::new(std::io::Cursor::new(vec![])));
        for i in 0..z.len() {
            let (mut f, mut data) = (z.by_index(i).unwrap(), vec![]);
            f.read_to_end(&mut data).unwrap();
            out.start_file(f.name().unwrap().to_string(), zip::write::SimpleFileOptions::default()).unwrap();
            out.write_all(&if i == hit { damage(&data, next) } else { data }).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    /// No damaged file may crash or hang a reader. CURVEXA_DAMAGE=n tries n of each kind.
    /// A group whose transparency works on it as one object: the page, SVG and PDF agree, and
    /// so do both files read back; other formats still get its pieces.
    #[test]
    fn groups_fade_as_one() {
        use curvexa_core::{Blend, Document, Fade, Geometry, Shape};
        use kurbo::Affine;
        let rect = |x: f64, y: f64, c: Color| {
            let mut s = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((x, y)));
            (s.fill, s.stroke) = (Fill::Solid(c), None);
            s
        };
        let (red, blue) = (Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 });
        let pair = |x: f64, y: f64| {
            let mut g = Shape::new(Geometry::Group(vec![rect(x, y, red), rect(x + 20.0, y + 20.0, blue)]), Affine::IDENTITY);
            (g.stroke, g.together) = (None, true);
            g
        };
        let mut doc = Document::new(300.0, 100.0);
        let mut plain = pair(10.0, 10.0);
        plain.opacity = 0.5;
        let mut fade = pair(100.0, 10.0);
        fade.fade = Some(Fade { radial: false, angle: 0.0, start: 0.75, end: 0.75 });
        // Inside a PowerClip, with a group in the group and a merge mode.
        let mut inner = pair(190.0, 10.0);
        inner.opacity = 0.5;
        let mut nested = Shape::new(Geometry::Group(vec![rect(190.0, 10.0, blue), inner]), Affine::IDENTITY);
        (nested.stroke, nested.together, nested.blend, nested.opacity) = (None, true, Blend::Multiply, 0.8);
        let mut frame = rect(190.0, 10.0, red);
        (frame.fill, frame.geometry) = (Fill::None, Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 });
        let mut clip = Shape::new(Geometry::Clip { frame: Box::new(frame), contents: vec![nested] }, Affine::IDENTITY);
        clip.stroke = None;
        doc.pages[0].layers[0].shapes = vec![plain, fade, clip];
        let shot = |d: &Document| curvexa_render::render_page(d, 0, 72.0).unwrap();
        let at = |pm: &tiny_skia::Pixmap, x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); [c.red(), c.green(), c.blue()] };
        let page = shot(&doc);
        assert_eq!(at(&page, 40, 40), at(&page, 60, 60), "the red beneath does not show in the overlap");
        assert_eq!(at(&page, 130, 40), at(&page, 150, 60));
        let svg = to_svg(&doc, 0).unwrap();
        for (what, back) in [("SVG", svg_import::import(&svg).unwrap().0), ("PDF", pdf_import::import(&to_pdf(&doc)).unwrap().0)] {
            let got = shot(&back);
            for (x, y) in [(20, 20), (40, 40), (60, 60), (110, 20), (130, 40), (150, 60), (200, 20), (220, 40), (235, 55), (245, 65), (290, 90)] {
                let (a, b) = (at(&page, x, y), at(&got, x, y));
                assert!((0..3).all(|i| a[i].abs_diff(b[i]) <= 3), "{what} at {x},{y}: {a:?} {b:?}");
            }
        }
        // Lightening bare paper leaves it white, in the files too.
        let mut light = rect(10.0, 10.0, red);
        light.blend = Blend::Lighten;
        doc.pages[0].layers[0].shapes = vec![light];
        for back in [svg_import::import(&to_svg(&doc, 0).unwrap()).unwrap().0, pdf_import::import(&to_pdf(&doc)).unwrap().0] {
            assert_eq!(at(&shot(&back), 30, 30), [255; 3]);
        }
        doc.pages[0].layers[0].shapes = vec![pair(10.0, 10.0)];
        doc.pages[0].layers[0].shapes[0].opacity = 0.5;
        assert!(export_pieces(&doc.pages[0]).iter().all(|(_, s)| !matches!(s.geometry, Geometry::Group(_))));
    }

    #[test]
    fn damaged_files_are_refused_not_crashed_on() {
        let doc = read_cvx(include_bytes!("../../../packaging/store/demo/poster.cvx")).unwrap();
        type Read = fn(&[u8]) -> Result<Document, String>;
        let seeds: Vec<(&str, Vec<u8>, Read)> = vec![
            ("cvx", save_cvx(&doc), |b| read_cvx(b)),
            ("cdr", cdr_write::export(&doc, cdr_write::DEFAULT_VERSION).0, |b| cdr::import(b).map(|d| d.0)),
            ("old cdr", include_bytes!("../tests/data/pantone286.cdr").to_vec(), |b| cdr::import(b).map(|d| d.0)),
            ("cmx", cmx_write::export(&doc).0, |b| cdr::import(b).map(|d| d.0)),
            ("pdf", to_pdf(&doc), |b| pdf_import::import(b).map(|d| d.0)),
            ("svg", to_svg(&doc, 0).unwrap().into_bytes(), |b| svg_import::import(b).map(|d| d.0)),
            ("dxf", dxf::to_dxf(&doc, 0, dxf::DEFAULT_VERSION).unwrap(), |b| dxf::import(b).map(|d| d.0)),
            ("emf", include_bytes!("../tests/data/picture.emf").to_vec(), |b| emf::import(b).map(|d| d.0)),
            ("emf shapes", include_bytes!("../tests/data/shapes.emf").to_vec(), |b| emf::import(b).map(|d| d.0)),
            ("wmf", emf::tests::wmf(), |b| emf::import(b).map(|d| d.0)),
            ("vsdx", vsdx::tests::vsdx(), |b| vsdx::import(b).map(|d| d.0)),
            ("cgm", cgm::tests::cgm(), |b| cgm::import(b).map(|d| d.0)),
            ("psd", psd::tests::tiny_psd(), |b| psd::import(b)),
        ];
        let tries = std::env::var("CURVEXA_DAMAGE").ok().and_then(|n| n.parse().ok()).unwrap_or(20);
        let only = std::env::var("CURVEXA_DAMAGE_ONLY").unwrap_or_default();
        let mut bad = vec![];
        let mut caught = 0;
        for (kind, seed, read) in seeds.iter().filter(|s| s.0.contains(&only)) {
            read(seed).unwrap_or_else(|e| panic!("{kind}, undamaged: {e}"));
            let mut x = 0x2545_f491_4f6c_dd1du64;
            let mut next = || {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 16) as usize
            };
            for n in 0..tries {
                let b = if seed.starts_with(b"PK") && n % 4 > 0 { damage_zip(seed, &mut next) } else { damage(seed, &mut next) };
                let t = std::time::Instant::now();
                let doc = read(&b);
                if doc.as_ref().is_err_and(|e| e.contains("is damaged, or")) {
                    caught += 1;
                }
                // What was read is drawn too, unless its page is far larger than any paper.
                let small = |d: &Document| d.pages[0].width.max(d.pages[0].height) < 1e5;
                if doc.is_ok_and(|d| small(&d) && std::panic::catch_unwind(|| curvexa_render::render_page(&d, 0, 5.0)).is_err()) {
                    bad.push(format!("{kind} {n}: crashed when drawn"));
                } else if t.elapsed().as_secs() > 15 {
                    bad.push(format!("{kind} {n}: took {:?}", t.elapsed()));
                }
            }
        }
        println!("{caught} crashes caught in the readers");
        assert!(bad.is_empty(), "{bad:#?}");
    }
}
