//! Live text for SVG: each line of a text object as `<tspan>`s in its own fonts, set where
//! Curvexa sets it, so the words can be changed, found and copied in other programs.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::hex;
use curvexa_core::text::{self, Align, PlacedGlyph, fontdb, ttf_parser};
use curvexa_core::{Fill, Shape};
use std::fmt::Write as _;

/// A run of letters in one look.
struct Run {
    words: String,
    attrs: String,
    /// Where it starts, when that is not where the run before it ends.
    at: Option<(f64, f64)>,
    end: f64,
    spread: bool,
    align: Align,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// The width of a glyph (in ems), if its font shows `words` by its own letters.
fn advance(g: &PlacedGlyph) -> Option<f64> {
    text::fonts().with_face_data(g.face, |data, index| {
        let f = ttf_parser::Face::parse(data, index).ok()?;
        // Symbol fonts whose letters go by another code would show others elsewhere.
        g.text.chars().all(|c| f.glyph_index(c).is_some()).then_some(())?;
        Some(f64::from(f.glyph_hor_advance(ttf_parser::GlyphId(g.glyph))?) / f64::from(g.units_per_em))
    })?
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied()
}

/// The text of `s` as a `<text>` element, or `None` where a viewer would show it otherwise than here:
/// along a path, turned, moved or stretched letters, OpenType features, scripts that join letters,
/// outlines and other than plain fills.
pub fn element(s: &Shape, id_attr: &str) -> Option<String> {
    let Fill::Solid(fill) = s.fill else { return None };
    let (runs, font, size, align, para) = s.geometry.text_runs()?;
    let odd = |r: &text::TextSpan| r.hscale != 0.0 || r.offset_x != 0.0 || r.angle != 0.0;
    let joined = |c: char| matches!(c as u32, 0x590..=0x109F | 0x1780..=0x17FF | 0xFB1D..=0xFEFF);
    if s.stroke.is_some() || para.on_path.is_some() || !para.features.is_empty() || runs.iter().any(|r| odd(r) || r.text.chars().any(joined)) {
        return None;
    }
    let glyphs = text::glyphs_para(&runs, font, size, para.line_height(size), align, &para);
    // Each glyph's place, size and width.
    let set: Vec<(f64, f64, f64, f64)> = glyphs
        .iter()
        .map(|g| {
            let [_, b, _, d, x, y] = g.transform.as_coeffs();
            let em = -d * f64::from(g.units_per_em);
            (!g.text.is_empty() && b.abs() < 1e-9 && em > 0.0).then_some(())?;
            Some((x, y, em, advance(g)? * em))
        })
        .collect::<Option<_>>()?;
    let blank = |i: usize| glyphs[i].text == " ";
    // The room after a glyph besides its own width.
    let room = |i: usize| set[i + 1].0 - set[i].0 - set[i].3;
    let mut out: Vec<Run> = vec![];
    let mut i = 0;
    while i < glyphs.len() {
        let (span, em) = (&runs[glyphs[i].span], set[i].2);
        let same = |j: usize| glyphs[j].span == glyphs[i].span && glyphs[j].face == glyphs[i].face && (set[j].1 - set[i].1).abs() < 1e-3 * em && (set[j].2 - em).abs() < 1e-3 * em && set[j].0 >= set[j - 1].0;
        let mut end = i + 1;
        while end < glyphs.len() && same(end) {
            end += 1;
        }
        // Justified lines spread their words, and their letters where that is not enough.
        let align = span.align.unwrap_or(align);
        // A space at the run's end is stretched too, up to what follows on the line.
        let at_space = blank(end - 1) && end < glyphs.len() && (set[end].1 - set[i].1).abs() < 1e-3 * em && (0.0..em).contains(&room(end - 1));
        let measured = |spaces: bool| median((i..end - 1 + usize::from(spaces && at_space)).filter(|&j| blank(j) == spaces).map(room).collect()).filter(|_| align == Align::Justify);
        let known = span.tracking * em + para.char_spacing;
        let letters = measured(false).filter(|m| (m - known).abs() > 0.003 * em && *m < 0.4 * em).unwrap_or(known);
        // Spread letters get nothing beside a space here, but in SVG they do: the space makes up for it.
        let extra = letters - known;
        let words = measured(true).map_or(para.word_spacing, |m| m - known) - 2.0 * extra;
        let after = |j: usize| known + if blank(j) { words + 2.0 * extra } else if j + 1 < glyphs.len() && blank(j + 1) { 0.0 } else { extra };
        // Tabs and objects in the way: go on past them.
        if let Some(j) = (i..end - 1).find(|&j| (room(j) - after(j)).abs() > 0.2 * em) {
            end = j + 1;
        }
        let last = end - 1;
        let face = text::fonts().face(glyphs[i].face)?;
        let mut a = format!(" font-family=\"'{}'\" font-size=\"{em:.4}\"", esc(&face.families.first()?.0.replace('\'', "")));
        if face.weight.0 != 400 {
            write!(a, " font-weight=\"{}\"", face.weight.0).unwrap();
        }
        if span.italic || face.style != fontdb::Style::Normal {
            a.push_str(" font-style=\"italic\"");
        }
        for (name, v) in [("letter", letters), ("word", words)] {
            if v.abs() > 1e-4 * em {
                write!(a, " {name}-spacing=\"{v:.4}\"").unwrap();
            }
        }
        if let Some(c) = span.color {
            write!(a, " fill=\"{}\"", hex(c)).unwrap();
        }
        let lines: Vec<&str> = [(span.underline, "underline"), (span.strike, "line-through"), (span.overline, "overline")].into_iter().filter(|l| l.0).map(|l| l.1).collect();
        if !lines.is_empty() {
            write!(a, " text-decoration=\"{}\"", lines.join(" ")).unwrap();
        }
        let goes_on = i > 0 && (set[i].1 - set[i - 1].1).abs() < 1e-3 * em && out.last().is_some_and(|r| (r.end - set[i].0).abs() < 0.1 * em);
        out.push(Run {
            words: glyphs[i..end].iter().map(|g| g.text.as_str()).collect(),
            attrs: a,
            at: (!goes_on).then_some((set[i].0, set[i].1)),
            end: set[last].0 + set[last].3 + after(last),
            spread: letters != 0.0 || words != 0.0,
            align,
        });
        i = end;
    }
    let mut body = String::new();
    let mut from = 0;
    while from < out.len() {
        let to = (from + 1..out.len()).find(|&j| out[j].at.is_some()).unwrap_or(out.len());
        let part = &out[from..to];
        let (x, y) = part[0].at?;
        // A line alone on its height hangs by its middle or end, so it stays there in another font.
        let next_y = |j: usize| out.get(j).and_then(|r| r.at).map(|p| p.1);
        let alone = !part.iter().any(|r| r.spread) && next_y(to) != Some(y) && out[..from].iter().rev().find_map(|r| r.at).map(|p| p.1) != Some(y);
        let tail = part.last()?;
        let spaces = tail.words.len() - tail.words.trim_end_matches(' ').len();
        let (x, anchor) = match part[0].align {
            Align::Center if alone && spaces == 0 => ((x + tail.end) / 2.0, " text-anchor=\"middle\""),
            Align::Right if alone && spaces == 0 => (tail.end, " text-anchor=\"end\""),
            _ => (x, ""),
        };
        for (k, r) in part.iter().enumerate() {
            let place = if k == 0 { format!(" x=\"{x:.4}\" y=\"{y:.4}\"{anchor}") } else { String::new() };
            write!(body, "<tspan{place}{}>{}</tspan>", r.attrs, esc(&r.words)).unwrap();
        }
        from = to;
    }
    (!body.is_empty()).then(|| format!("<text{id_attr} transform=\"{}\" fill=\"{}\" xml:space=\"preserve\">{body}</text>", crate::svg_matrix(s.transform), hex(fill)))
}
