//! PostScript (Level 3) export, for RIPs and printers that take PostScript.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_trace::pack;
use curvexa_core::{Blend, Color, Document, Fill, Geometry, Shape, separations};
use kurbo::{Affine, BezPath, PathEl, Rect, Shape as _};
use std::cell::Cell;
use std::fmt::Write as _;

fn path(out: &mut String, p: &BezPath) {
    let mut last = kurbo::Point::ORIGIN;
    for el in p.elements() {
        match *el {
            PathEl::MoveTo(q) => writeln!(out, "{:.3} {:.3} m", q.x, q.y),
            PathEl::LineTo(q) => writeln!(out, "{:.3} {:.3} l", q.x, q.y),
            PathEl::QuadTo(a, q) => {
                let (c1, c2) = (last + (a - last) * (2.0 / 3.0), q + (a - q) * (2.0 / 3.0));
                writeln!(out, "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c", c1.x, c1.y, c2.x, c2.y, q.x, q.y)
            }
            PathEl::CurveTo(a, b, q) => writeln!(out, "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c", a.x, a.y, b.x, b.y, q.x, q.y),
            PathEl::ClosePath => writeln!(out, "h"),
        }
        .unwrap();
        if let Some(q) = el.end_point() {
            last = q;
        }
    }
}

fn ps_str(s: &str) -> String {
    let mut o = String::from("(");
    for ch in s.chars() {
        match ch {
            '(' | ')' | '\\' => {
                o.push('\\');
                o.push(ch);
            }
            c if c.is_ascii() && !c.is_ascii_control() => o.push(c),
            _ => o.push('?'),
        }
    }
    o.push(')');
    o
}

/// Sets the current colour (spot inks as Separation spaces).
fn colour(out: &mut String, c: Color, doc: &Document) {
    match c {
        Color::Rgb { r, g, b } => writeln!(out, "{r:.4} {g:.4} {b:.4} setrgbcolor"),
        Color::Cmyk { c, m, y, k } => writeln!(out, "{c:.4} {m:.4} {y:.4} {k:.4} setcmykcolor"),
        Color::Spot { ink, tint, c, m, y, k } => {
            let (name, [c, m, y, k]) = doc.ink(ink).map_or((format!("Spot {ink}"), [c, m, y, k]), |i| (i.name.clone(), i.cmyk));
            // Tint transform: t -> (t*C, t*M, t*Y, t*K).
            writeln!(out, "[/Separation {} /DeviceCMYK {{dup {c:.4} mul 1 index {m:.4} mul 2 index {y:.4} mul 4 3 roll {k:.4} mul}}] setcolorspace {tint:.4} setcolor", ps_str(&name))
        }
    }
    .unwrap();
}

fn function(out: &mut String, stops: &[(f64, Color)], cmyk: bool) {
    let comps = |c: Color| -> String {
        match (c.process(), cmyk) {
            (Color::Cmyk { c, m, y, k }, true) => format!("{c:.4} {m:.4} {y:.4} {k:.4}"),
            _ => c.to_rgb().iter().map(|v| format!("{v:.4}")).collect::<Vec<_>>().join(" "),
        }
    };
    let mut stops = stops.to_vec();
    if stops.first().is_some_and(|s| s.0 > 0.0) {
        stops.insert(0, (0.0, stops[0].1));
    }
    if stops.last().is_some_and(|s| s.0 < 1.0) {
        stops.push((1.0, stops.last().unwrap().1));
    }
    let parts: Vec<String> = stops.windows(2).map(|w| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>", comps(w[0].1), comps(w[1].1))).collect();
    if parts.len() == 1 {
        out.push_str(&parts[0]);
    } else {
        let bounds: Vec<String> = stops[1..stops.len() - 1].iter().map(|s| format!("{:.4}", s.0)).collect();
        let encode = vec!["0 1"; parts.len()].join(" ");
        write!(out, "<< /FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{encode}] >>", parts.join(" "), bounds.join(" ")).unwrap();
    }
}

/// See-through parts of the page are turned into pictures this fine.
const FLAT_DPI: f64 = 300.0;
/// The most pixels in one such picture; larger ones are made coarser.
const FLAT_PIXELS: f64 = 40e6;

/// How a drawn piece goes into PostScript, which has no transparency.
enum Flat {
    /// Opaque: as it is.
    Whole(Shape),
    /// See-through, over one plain colour: opaque, in the colour the two make.
    Mixed(Shape, Color),
    /// See-through: a picture of this part of the page, up to and including this piece.
    Picture(Rect, Vec<(BezPath, bool)>),
    /// Drawn in a later picture, or not at all.
    Gone,
}

fn is_clear(png: &[u8]) -> bool {
    pack::rows(png).is_none_or(|r| r.n % 2 == 0) && tiny_skia::Pixmap::decode_png(png).is_ok_and(|p| p.pixels().iter().any(|p| p.alpha() < 255))
}

/// `top` laid over `under`, `a` opaque.
fn mix(top: Color, under: Color, a: f64) -> Color {
    let m = |t: f64, u: f64| t * a + u * (1.0 - a);
    let paper = under == Color::cmyk(0.0, 0.0, 0.0, 0.0);
    match (top, under.process()) {
        (Color::Spot { ink, tint, c, m, y, k }, _) if paper => Color::Spot { ink, tint: tint * a, c, m, y, k },
        (t, Color::Cmyk { c, m: mm, y, k }) if !matches!(t, Color::Rgb { .. }) => {
            let Color::Cmyk { c: c1, m: m1, y: y1, k: k1 } = t.process() else { unreachable!() };
            Color::cmyk(m(c1, c), m(m1, mm), m(y1, y), m(k1, k))
        }
        (t, u) => {
            let ([r, g, b], [r2, g2, b2]) = (t.to_rgb(), u.to_rgb());
            Color::Rgb { r: m(r, r2), g: m(g, g2), b: m(b, b2) }
        }
    }
}

/// The one colour beneath `area`, if there is just one: bare paper, or a plain box all round it.
fn beneath(area: Rect, below: &[Shape], boxes: &[Rect]) -> Option<Color> {
    let Some(i) = (0..below.len()).rev().find(|&i| boxes[i].overlaps(area)) else { return Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)) };
    let s = &below[i];
    let Fill::Solid(c) = s.fill else { return None };
    if s.opacity < 1.0 || !s.blend.is_normal() || s.fade.is_some() || s.mask_pieces.is_some() || s.shadow.is_some() || !s.clip.is_empty() || matches!(s.geometry, Geometry::Image { .. } | Geometry::Group(_)) {
        return None;
    }
    let p = curvexa_core::outline::closed_only(&s.to_path());
    let b = p.bounding_box();
    let inner = b.inset(-s.stroke.as_ref().map_or(0.0, |st| st.width));
    let is_box = p.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count() == 1 && (p.area().abs() - b.area()).abs() < 1e-6 * b.area();
    (is_box && inner.contains_rect(area)).then_some(c)
}

/// How each of a page's drawn pieces goes out.
fn flatten(drawn: &[Shape], page: Rect) -> Vec<Flat> {
    let boxes: Vec<Rect> = drawn
        .iter()
        .map(|s| s.clip.iter().fold(curvexa_render::marked(s), |r, (c, _)| r.intersect(c.bounding_box())))
        .collect();
    let mut out: Vec<Flat> = vec![];
    // The pictures so far: index, area.
    let mut pictures: Vec<(usize, Rect)> = vec![];
    for (i, s) in drawn.iter().enumerate() {
        let plain = s.blend.is_normal() && s.fade.is_none() && s.mask_pieces.is_none() && s.shadow.is_none() && !matches!(s.geometry, Geometry::Group(_));
        let clear = matches!(&s.geometry, Geometry::Image { png, .. } if is_clear(png));
        if plain && s.opacity >= 1.0 && !clear {
            out.push(Flat::Whole(s.clone()));
            continue;
        }
        let mut area = boxes[i].intersect(page);
        if s.opacity <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
            out.push(Flat::Gone);
            continue;
        }
        let under = beneath(area, &drawn[..i], &boxes);
        // Multiplying with bare paper changes nothing.
        let as_normal = plain || (s.blend == Blend::Multiply && under == Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)) && s.fade.is_none() && s.mask_pieces.is_none() && s.shadow.is_none() && !matches!(s.geometry, Geometry::Group(_)));
        if let Some(under) = under.filter(|_| as_normal) {
            let mut o = curvexa_core::map_shape_colors(s, |c| Some(mix(c, under, s.opacity)));
            if matches!(s.geometry, Geometry::Image { .. }) {
                o.opacity = s.opacity;
            }
            out.push(Flat::Mixed(o, under));
            continue;
        }
        // Cut out along the object's own edge where it has a plain one, so that stays sharp.
        let mut clip = s.clip.clone();
        if s.stroke.is_none() && s.shadow.is_none() && !matches!(s.geometry, Geometry::Image { .. } | Geometry::Group(_)) {
            clip.push((curvexa_core::outline::closed_only(&s.to_path()), s.even_odd));
        }
        // Pictures mostly over each other become one, as do very many large ones.
        loop {
            let crowded = pictures.iter().map(|p| p.1.area()).sum::<f64>() + area.area() > 4.0 * page.area();
            let Some(k) = pictures.iter().position(|(_, r)| crowded || r.intersect(area).area() > 0.5 * r.area().min(area.area()) && r.overlaps(area)) else { break };
            let (at, r) = pictures.remove(k);
            out[at] = Flat::Gone;
            area = area.union(r);
            clip.clear();
        }
        pictures.push((i, area));
        out.push(Flat::Picture(area, clip));
    }
    out
}

/// Whether a piece has process or spot inks in it, and whether it has RGB colours other than greys.
fn inks(s: &Shape) -> (bool, bool) {
    let (ink, rgb) = (Cell::new(false), Cell::new(matches!(s.geometry, Geometry::Image { .. })));
    curvexa_core::map_shape_colors(s, |c| {
        match c {
            Color::Rgb { r, g, b } => rgb.set(rgb.get() || r != g || g != b),
            _ => ink.set(true),
        }
        None
    });
    (ink.get(), rgb.get())
}

/// An image filling the unit square under `place`, from rows of `comps` bytes a pixel, packed as in a PNG.
fn picture(out: &mut String, place: Affine, w: u32, h: u32, comps: usize, bits: u8, data: &[u8]) {
    let c = place.as_coeffs();
    writeln!(out, "[{:.4} {:.4} {:.4} {:.4} {:.4} {:.4}] concat /Device{} setcolorspace", c[0], c[1], c[2], c[3], c[4], c[5], ["Gray", "", "RGB", "CMYK"][comps - 1]).unwrap();
    // One procedure, so that all of it is read before the data that follows.
    writeln!(
        out,
        "/src currentfile /ASCII85Decode filter def\n{{ << /ImageType 1 /Width {w} /Height {h} /BitsPerComponent {bits} /Decode [{}] /ImageMatrix [{w} 0 0 {h} 0 0] /DataSource src << /Predictor 15 /Colors {comps} /BitsPerComponent {bits} /Columns {w} >> /FlateDecode filter >> image src flushfile }} exec",
        vec!["0 1"; comps].join(" ")
    )
    .unwrap();
    ascii85(out, data);
}

fn ascii85(out: &mut String, data: &[u8]) {
    let mut col = 0;
    let mut put = |ch: char| {
        if col == 0 && ch == '%' {
            out.push(' '); // a line starting with "%%" would look like a comment
        }
        out.push(ch);
        col += 1;
        if col == 100 {
            out.push('\n');
            col = 0;
        }
    };
    for four in data.chunks(4) {
        let mut b = [0u8; 4];
        b[..four.len()].copy_from_slice(four);
        let v = u32::from_be_bytes(b);
        if v == 0 && four.len() == 4 {
            put('z');
            continue;
        }
        let digits = [v / 85u32.pow(4), v / 85u32.pow(3), v / 85u32.pow(2), v / 85, v].map(|d| (b'!' + (d % 85) as u8) as char);
        digits[..four.len() + 1].iter().for_each(|&d| put(d));
    }
    out.push_str("~>\n");
}

/// One page as Encapsulated PostScript (to place in other programs): the
/// PostScript of that page with an EPSF header and no page-device request.
pub fn to_eps(doc: &Document, page: usize, title: &str) -> Result<String, String> {
    to_eps_at(doc, page, title, FLAT_DPI)
}

/// As [`to_eps`], see-through parts becoming pictures of `dpi`.
pub fn to_eps_at(doc: &Document, page: usize, title: &str, dpi: f64) -> Result<String, String> {
    let composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let pg = &composed;
    let one = Document { pages: vec![pg.clone()], ..doc.clone() };
    let ps = to_ps_at(&one, title, dpi);
    let ps = ps.replacen("%!PS-Adobe-3.0
", "%!PS-Adobe-3.0 EPSF-3.0
", 1);
    let device = format!("<< /PageSize [{} {}] >> setpagedevice
", pg.width, pg.height);
    // What hangs off the page is not to show where the file is placed.
    Ok(ps.replacen(&device, &format!("0 0 {} {} rectclip\n", pg.width, pg.height), 1))
}

/// The document as PostScript, one PostScript page per page.
/// PostScript has no transparency: what is see-through goes in mixed with what is beneath, as
/// plain colours over plain ones, else as pictures ([`FLAT_DPI`]).
// Limitation: those pictures are CMYK where every colour in them is ink, else RGB; spot inks in
// them, and in fountains, print as process.
pub fn to_ps(doc: &Document, title: &str) -> String {
    to_ps_at(doc, title, FLAT_DPI)
}

/// As [`to_ps`], see-through parts becoming pictures of `dpi`.
pub fn to_ps_at(doc: &Document, title: &str, flat_dpi: f64) -> String {
    let mut out = String::new();
    let (mw, mh) = doc.pages.iter().fold((0.0f64, 0.0f64), |(w, h), p| (w.max(p.width), h.max(p.height)));
    writeln!(out, "%!PS-Adobe-3.0\n%%Creator: Curvexa\n%%Title: {}\n%%Pages: {}\n%%BoundingBox: 0 0 {} {}\n%%HiResBoundingBox: 0 0 {mw:.4} {mh:.4}\n%%LanguageLevel: 3\n%%EndComments", title, doc.pages.len(), mw.ceil(), mh.ceil()).unwrap();
    out.push_str("%%BeginProlog\n/m {moveto} bind def /l {lineto} bind def /c {curveto} bind def /h {closepath} bind def\n%%EndProlog\n");
    for n in 0..doc.pages.len() {
        let page = &curvexa_core::library::composed(doc, n);
        writeln!(out, "%%Page: {0} {0}\n<< /PageSize [{1} {2}] >> setpagedevice\ngsave\n[1 0 0 -1 0 {2}] concat", n + 1, page.width, page.height).unwrap();
        let drawn: Vec<Shape> = page.drawn().into_iter().map(|d| d.1).collect();
        let used: Vec<(bool, bool)> = drawn.iter().map(inks).collect();
        // The pieces on each process plate, made when first needed.
        let mut plates: Option<[Vec<Shape>; 4]> = None;
        for (i, flat) in flatten(&drawn, Rect::new(0.0, 0.0, page.width, page.height)).into_iter().enumerate() {
            let (s, under) = match flat {
                Flat::Gone => continue,
                Flat::Whole(s) => (s, Color::cmyk(0.0, 0.0, 0.0, 0.0)),
                Flat::Mixed(s, under) => (s, under),
                Flat::Picture(area, clip) => {
                    let dpi = flat_dpi.min(72.0 * (FLAT_PIXELS / area.area()).sqrt());
                    let near: Vec<usize> = (0..=i).filter(|&k| curvexa_render::marked(&drawn[k]).overlaps(area)).collect();
                    let (ink, rgb) = near.iter().fold((false, false), |a, &k| (a.0 || used[k].0, a.1 || used[k].1));
                    let layers: Option<Vec<tiny_skia::Pixmap>> = if ink && !rgb {
                        let p = plates.get_or_insert_with(|| [0, 1, 2, 3].map(|k| drawn.iter().map(|s| separations::process_plate(s, k)).collect()));
                        p.iter().map(|p| curvexa_render::render_part(near.iter().map(|&k| &p[k]), area, dpi)).collect()
                    } else {
                        curvexa_render::render_part(near.iter().map(|&k| &drawn[k]), area, dpi).map(|p| vec![p])
                    };
                    let Some(layers) = layers else { continue };
                    let (w, h) = (layers[0].width(), layers[0].height());
                    let data: Vec<u8> = if layers.len() == 4 {
                        (0..layers[0].pixels().len()).flat_map(|i| [0, 1, 2, 3].map(|k| 255 - layers[k].pixels()[i].red())).collect()
                    } else {
                        layers[0].pixels().iter().flat_map(|p| [p.red(), p.green(), p.blue()]).collect()
                    };
                    out.push_str("gsave\n");
                    for (clip, eo) in &clip {
                        path(&mut out, clip);
                        out.push_str(if *eo { "eoclip newpath\n" } else { "clip newpath\n" });
                    }
                    let px = 72.0 / dpi;
                    let n = if layers.len() == 4 { 4 } else { 3 };
                    picture(&mut out, Affine::new([w as f64 * px, 0.0, 0.0, h as f64 * px, area.x0, area.y0]), w, h, n, 8, &pack::packed(w, h, n, &data));
                    out.push_str("grestore\n");
                    continue;
                }
            };
            out.push_str("gsave\n");
            for (clip, eo) in &s.clip {
                path(&mut out, clip);
                out.push_str(if *eo { "eoclip newpath\n" } else { "clip newpath\n" });
            }
            if let Geometry::Image { w, h, png } = &s.geometry {
                let place = s.transform * Affine::new([*w, 0.0, 0.0, *h, 0.0, 0.0]);
                if let Some(r) = pack::rows(png).filter(|r| s.opacity >= 1.0 && r.n % 2 == 1) {
                    picture(&mut out, place, r.w, r.h, r.n, r.bits, &r.data);
                } else if let Ok(pm) = tiny_skia::Pixmap::decode_png(png) {
                    // Laid on the colour beneath (the pixels are premultiplied).
                    let u = under.to_rgb().map(|v| v * 255.0);
                    let data: Vec<u8> = pm
                        .pixels()
                        .iter()
                        .flat_map(|p| {
                            let rest = 1.0 - p.alpha() as f64 / 255.0 * s.opacity;
                            [(p.red(), u[0]), (p.green(), u[1]), (p.blue(), u[2])].map(|(v, u)| (v as f64 * s.opacity + u * rest).round() as u8)
                        })
                        .collect();
                    picture(&mut out, place, pm.width(), pm.height(), 3, 8, &pack::packed(pm.width(), pm.height(), 3, &data));
                }
                out.push_str("grestore\n");
                continue;
            }
            let shape_path = s.to_path();
            let area = curvexa_core::outline::closed_only(&shape_path);
            let fill_op = if s.even_odd { "eofill" } else { "fill" };
            let clip_op = if s.even_odd { "eoclip" } else { "clip" };
            let b = shape_path.bounding_box();
            if s.overprint_fill {
                out.push_str("true setoverprint\n");
            }
            match &s.fill {
                Fill::None => {}
                Fill::Solid(c) => {
                    colour(&mut out, *c, doc);
                    path(&mut out, &area);
                    writeln!(out, "{fill_op}").unwrap();
                }
                Fill::Linear { start, end, angle } => {
                    let (a, e) = curvexa_core::gradient_line(b, *angle);
                    let cmyk = matches!((start.process(), end.process()), (Color::Cmyk { .. }, Color::Cmyk { .. }));
                    out.push_str("gsave\n");
                    path(&mut out, &area);
                    writeln!(out, "{clip_op} newpath\n<< /ShadingType 2 /ColorSpace /Device{} /Coords [{:.3} {:.3} {:.3} {:.3}] /Extend [true true] /Function ", if cmyk { "CMYK" } else { "RGB" }, a.x, a.y, e.x, e.y).unwrap();
                    function(&mut out, &[(0.0, *start), (1.0, *end)], cmyk);
                    out.push_str(" >> shfill\ngrestore\n");
                }
                Fill::Fountain(f) => {
                    let stops: Vec<(f64, Color)> = f.render_stops().iter().map(|st| (st.pos, st.color)).collect();
                    let cmyk = stops.iter().all(|s| matches!(s.1.process(), Color::Cmyk { .. }));
                    out.push_str("gsave\n");
                    path(&mut out, &area);
                    let space = if cmyk { "CMYK" } else { "RGB" };
                    if f.kind == curvexa_core::fountain::Kind::Radial {
                        let c = f.centre(b);
                        writeln!(out, "{clip_op} newpath\n<< /ShadingType 3 /ColorSpace /Device{space} /Coords [{:.3} {:.3} 0 {:.3} {:.3} {:.3}] /Extend [true true] /Function ", c.x, c.y, c.x, c.y, f.radius(b)).unwrap();
                    } else {
                        let (a, e) = f.line(b);
                        writeln!(out, "{clip_op} newpath\n<< /ShadingType 2 /ColorSpace /Device{space} /Coords [{:.3} {:.3} {:.3} {:.3}] /Extend [true true] /Function ", a.x, a.y, e.x, e.y).unwrap();
                    }
                    function(&mut out, &stops, cmyk);
                    out.push_str(" >> shfill\ngrestore\n");
                }
                // Patterns, textures and meshes arrive as images and paths (Shape::leaves).
                other => {
                    let avg = match other {
                        Fill::Pattern(p) => p.average(),
                        Fill::Texture(t) => t.average(),
                        Fill::Mesh(m) => m.average(),
                        _ => Color::BLACK,
                    };
                    colour(&mut out, avg, doc);
                    path(&mut out, &area);
                    writeln!(out, "{fill_op}").unwrap();
                }
            }
            if let Some(st) = &s.stroke {
                writeln!(out, "{} setoverprint", s.overprint_line).unwrap();
                let (line, heads) = curvexa_core::outline::arrows(&shape_path, st);
                colour(&mut out, st.color, doc);
                let cap = match st.cap {
                    curvexa_core::Cap::Butt => 0,
                    curvexa_core::Cap::Round => 1,
                    curvexa_core::Cap::Square => 2,
                };
                let join = match st.join {
                    curvexa_core::Join::Miter => 0,
                    curvexa_core::Join::Round => 1,
                    curvexa_core::Join::Bevel => 2,
                };
                let dash: Vec<String> = st.dash_lengths().iter().map(|d| format!("{d:.3}")).collect();
                writeln!(out, "{:.3} setlinewidth {cap} setlinecap {join} setlinejoin {:.2} setmiterlimit [{}] {:.3} setdash", st.width, st.miter_ratio(), dash.join(" "), st.dash_offset()).unwrap();
                path(&mut out, &line);
                out.push_str("stroke\n");
                for hd in &heads {
                    path(&mut out, hd);
                    out.push_str("fill\n");
                }
            }
            out.push_str("grestore\n");
        }
        out.push_str("grestore\nshowpage\n");
    }
    out.push_str("%%EOF\n");
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn sample_as_postscript() {
        let ps = super::to_ps(&curvexa_core::sample(), "Sample");
        assert!(ps.starts_with("%!PS-Adobe-3.0") && ps.trim_end().ends_with("%%EOF"));
        for need in ["%%Page: 1 1", "setcmykcolor", "shfill", "setlinewidth", "showpage"] {
            assert!(ps.contains(need), "missing {need}");
        }
        // Balanced saves and restores.
        assert_eq!(ps.matches("gsave").count(), ps.matches("grestore").count());
    }

    /// See-through objects: plain colours over plain ones, pictures elsewhere, in CMYK if all is.
    #[test]
    fn transparency_is_worked_out() {
        use curvexa_core::{Color, Document, Fill, Geometry, Shape};
        let page = |shapes: Vec<Shape>| {
            let mut d = Document::new(100.0, 100.0);
            d.pages[0].layers[0].shapes = shapes;
            super::to_ps(&d, "t")
        };
        let square = |x: f64, w: f64, c: Color, opacity: f64| {
            let mut s = Shape::new(Geometry::Rect { w, h: w, radius: 0.0 }, kurbo::Affine::translate((x, x)));
            (s.fill, s.stroke, s.opacity) = (Fill::Solid(c), None, opacity);
            s
        };
        let (red, blue) = (Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 });
        let on_paper = page(vec![square(10.0, 20.0, red, 0.5)]);
        assert!(on_paper.contains("1.0000 0.5000 0.5000 setrgbcolor") && !on_paper.contains("/ImageType"));
        let on_blue = page(vec![square(0.0, 90.0, blue, 1.0), square(10.0, 20.0, red, 0.5)]);
        assert!(on_blue.contains("0.5000 0.0000 0.5000 setrgbcolor") && !on_blue.contains("/ImageType"));
        let over_edge = page(vec![square(0.0, 20.0, blue, 1.0), square(10.0, 20.0, red, 0.5)]);
        assert!(over_edge.contains("/DeviceRGB setcolorspace") && over_edge.contains("/ImageType"));
        let (cyan, yellow) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let inks = page(vec![square(0.0, 20.0, cyan, 1.0), square(10.0, 20.0, yellow, 0.5)]);
        assert!(inks.contains("/DeviceCMYK setcolorspace") && inks.contains("/ImageType"));
        let paper_ink = page(vec![square(10.0, 20.0, yellow, 0.5)]);
        assert!(paper_ink.contains("0.0000 0.0000 0.5000 0.0000 setcmykcolor"));
    }
}
