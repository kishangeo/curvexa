//! PostScript (Level 3) export, for RIPs and printers that take PostScript.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Color, Document, Fill, Geometry};
use kurbo::{Affine, BezPath, PathEl, Shape as _};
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

/// One page as Encapsulated PostScript (to place in other programs): the
/// PostScript of that page with an EPSF header and no page-device request.
pub fn to_eps(doc: &Document, page: usize, title: &str) -> Result<String, String> {
    let composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let pg = &composed;
    let one = Document { pages: vec![pg.clone()], ..doc.clone() };
    let ps = to_ps(&one, title);
    let ps = ps.replacen("%!PS-Adobe-3.0
", "%!PS-Adobe-3.0 EPSF-3.0
", 1);
    let device = format!("<< /PageSize [{} {}] >> setpagedevice
", pg.width, pg.height);
    Ok(ps.replacen(&device, "", 1))
}

/// The document as PostScript, one PostScript page per page.
// Limitation: PostScript has no transparency: semi-transparent objects and blend modes print
// opaque, and bitmaps are flattened onto white. Fountains with spot inks print as process.
pub fn to_ps(doc: &Document, title: &str) -> String {
    let mut out = String::new();
    let (mw, mh) = doc.pages.iter().fold((0.0f64, 0.0f64), |(w, h), p| (w.max(p.width), h.max(p.height)));
    writeln!(out, "%!PS-Adobe-3.0\n%%Creator: Curvexa\n%%Title: {}\n%%Pages: {}\n%%BoundingBox: 0 0 {} {}\n%%LanguageLevel: 3\n%%EndComments", title, doc.pages.len(), mw.ceil(), mh.ceil()).unwrap();
    out.push_str("%%BeginProlog\n/m {moveto} bind def /l {lineto} bind def /c {curveto} bind def /h {closepath} bind def\n%%EndProlog\n");
    for (n, page) in doc.pages.iter().enumerate() {
        writeln!(out, "%%Page: {0} {0}\n<< /PageSize [{1} {2}] >> setpagedevice\ngsave\n[1 0 0 -1 0 {2}] concat", n + 1, page.width, page.height).unwrap();
        for (_, s) in crate::export_pieces(page) {
            out.push_str("gsave\n");
            for (clip, eo) in &s.clip {
                path(&mut out, clip);
                out.push_str(if *eo { "eoclip newpath\n" } else { "clip newpath\n" });
            }
            if let Geometry::Image { w, h, png } = &s.geometry {
                if let Ok(pm) = tiny_skia::Pixmap::decode_png(png) {
                    let c = (s.transform * Affine::new([*w, 0.0, 0.0, *h, 0.0, 0.0])).as_coeffs();
                    writeln!(out, "[{:.4} {:.4} {:.4} {:.4} {:.4} {:.4}] concat /DeviceRGB setcolorspace", c[0], c[1], c[2], c[3], c[4], c[5]).unwrap();
                    writeln!(out, "<< /ImageType 1 /Width {0} /Height {1} /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [{0} 0 0 {1} 0 0] /DataSource currentfile /ASCIIHexDecode filter >> image", pm.width(), pm.height()).unwrap();
                    for (i, px) in pm.pixels().iter().enumerate() {
                        let p = px.demultiply();
                        let a = p.alpha() as u32;
                        // Onto white: no alpha in PostScript.
                        let mix = |v: u8| ((v as u32 * a + 255 * (255 - a)) / 255) as u8;
                        write!(out, "{:02x}{:02x}{:02x}", mix(p.red()), mix(p.green()), mix(p.blue())).unwrap();
                        if i % 24 == 23 {
                            out.push('\n');
                        }
                    }
                    out.push_str(">\n");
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
                        let (a, e) = curvexa_core::gradient_line(b, f.angle);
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
}
