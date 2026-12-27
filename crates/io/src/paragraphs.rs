//! Paragraphs out of single lines of text: lines one below another that wrap in a frame just as
//! they stand become one paragraph text. Where they would not, they stay as they are.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::text::{self, Align, HYPHEN_BREAK, Para, SOFT_BREAK, TextSpan};
use curvexa_core::{Geometry, Page, Shape};
use kurbo::{Affine, Point};

/// A line as it stands on the page: its runs, where it ends.
struct Line {
    spans: Vec<TextSpan>,
    words: String,
    end: f64,
    /// How wide its first word is.
    first: f64,
}

fn line(s: &Shape) -> Option<Line> {
    let Geometry::Text { text: t, font, size, spans, align: Align::Left, wrap: None, para } = &s.geometry else { return None };
    let simple = Para { word_spacing: para.word_spacing, char_spacing: para.char_spacing, ..Default::default() };
    if *para != simple || t.contains(['\n', '\t', '\u{AD}']) || t.contains("....") || t.trim().is_empty() || s.stroke.is_some() {
        return None;
    }
    let runs = text::runs(t, spans);
    let carets = text::carets_para(&runs, font, *size, *size, Align::Left, para);
    let word = t.find(' ').map_or(t.chars().count(), |i| t[..i].chars().count());
    Some(Line { spans: runs, words: t.clone(), end: carets.last()?.0, first: carets.get(word)?.0 })
}

/// Where `b` starts seen from `a`, if both are set alike.
fn below(a: &Shape, b: &Shape) -> Option<Point> {
    let (Geometry::Text { font: f0, size: z0, para: p0, .. }, Geometry::Text { font: f1, size: z1, para: p1, .. }) = (&a.geometry, &b.geometry) else { return None };
    let alike = f0 == f1 && (z0 - z1).abs() < 0.005 * z0 && (p0.char_spacing - p1.char_spacing).abs() < 0.005 * z0 && a.fill == b.fill && a.opacity == b.opacity && a.blend == b.blend && a.clip == b.clip && a.fade.is_none() && b.fade.is_none() && a.mask.is_none() && b.mask.is_none() && a.shadow.is_none() && b.shadow.is_none();
    let [m, n, o, p, x, y] = (a.transform.inverse() * b.transform).as_coeffs();
    (alike && a.transform.determinant().abs() > 1e-12 && (m - 1.0).abs() < 0.005 && n.abs() < 0.002 && o.abs() < 0.002 && (p - 1.0).abs() < 0.005).then_some(Point::new(x, y))
}

/// Joins the lines of paragraphs on all pages, several pages at a time.
pub fn on_pages(pages: &mut [Page]) {
    let layers = std::sync::Mutex::new(pages.iter_mut().flat_map(|p| &mut p.layers));
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get().min(8)) {
            s.spawn(|| {
                loop {
                    let next = layers.lock().unwrap().next();
                    let Some(l) = next else { break };
                    join(&mut l.shapes);
                }
            });
        }
    });
}

/// Joins the lines of paragraphs in `shapes` (in drawing order).
fn join(shapes: &mut Vec<Shape>) {
    for s in shapes.iter_mut() {
        match &mut s.geometry {
            Geometry::Group(v) => join(v),
            Geometry::Clip { contents, .. } => join(contents),
            _ => {}
        }
    }
    let old = std::mem::take(shapes);
    let mut lines: Vec<Option<Line>> = old.iter().map(line).collect();
    if lines.iter().flatten().count() < 2 {
        *shapes = old;
        return;
    }
    // Pieces side by side on one line (in a table, or where a formula comes between) are not whole lines.
    for i in 1..old.len() {
        if let (Geometry::Text { size, .. }, Geometry::Text { .. }) = (&old[i - 1].geometry, &old[i].geometry) {
            let p = old[i - 1].transform.inverse() * old[i].transform * Point::ZERO;
            if p.y.abs() < 0.6 * size {
                (lines[i - 1], lines[i]) = (None, None);
            }
        }
    }
    let mut from = 0;
    while from < old.len() {
        // As many lines as follow each other evenly: where each starts, seen from the first.
        let mut at = vec![Point::ZERO];
        let size = if let Geometry::Text { size, .. } = &old[from].geometry { *size } else { 1.0 };
        while let Some(p) = old.get(from + at.len()).filter(|_| lines[from].is_some() && lines[from + at.len()].is_some()).and_then(|b| below(&old[from], b)) {
            let step = at.get(1).map_or(p.y, |q| q.y);
            let even = step > 0.9 * size && step < 2.5 * size && (p.y - step * at.len() as f64).abs() < 0.05 * size;
            if !even || (p.x - at[at.len() - 1].x).abs() > 5.0 * size {
                break;
            }
            at.push(p);
        }
        let run: Vec<&Line> = lines[from..from + at.len()].iter().flatten().collect();
        if run.len() < 2 {
            shapes.push(old[from].clone());
            from += 1;
            continue;
        }
        let right = run.iter().zip(&at).map(|(l, p)| p.x + l.end).fold(0.0, f64::max);
        let mut a = 0;
        while a < run.len() {
            // On to a line that another first word would have fitted in, or that starts elsewhere.
            let mut b = a + 1;
            while b < run.len() {
                let fits = at[b - 1].x + run[b - 1].end + 0.25 * size + run[b].first < right - 0.1 * size;
                let marker = run[b].words.split(' ').next().is_some_and(|w| crate::pdf_import::list_marker(w) || w.len() < 6 && w.starts_with(['[', '(']) && w.ends_with([']', ')']));
                if fits || marker || b > a + 1 && (at[b].x - at[b - 1].x).abs() > 0.03 * size {
                    break;
                }
                b += 1;
            }
            // The last line may be the first of what comes below, at another distance.
            if a > 0 && b - a == 1 && b == run.len() {
                break;
            }
            match paragraph(&old[from + a], &run[a..b], &at[a..b], size) {
                Some(s) => shapes.push(s),
                None => {
                    // The first may be a heading: again without it.
                    if a == 0 || b - a == 2 {
                        b = a + 1;
                    }
                    shapes.extend_from_slice(&old[from + a..from + b]);
                }
            }
            a = b;
        }
        from += a;
    }
}

fn paragraph(first: &Shape, lines: &[&Line], at: &[Point], size: f64) -> Option<Shape> {
    let Geometry::Text { font, para, .. } = &first.geometry else { return None };
    let n = lines.len();
    // Labels and the like are not paragraphs.
    if n < 2 || lines[..n - 1].iter().any(|l| l.words.chars().count() < 25) {
        return None;
    }
    // Nor are titles or names one below another: a sentence mostly goes on with a small letter.
    if 2 * lines[1..].iter().filter(|l| l.words.starts_with(|c: char| c.is_uppercase() || c.is_numeric())).count() > n - 1 {
        return None;
    }
    // Left edge and ends of the lines, from the left edge of all but the first.
    let left = at[1].x;
    let ends: Vec<f64> = lines.iter().zip(at).map(|(l, p)| p.x + l.end - left).collect();
    // The words of all lines, with what ends a line where the page has it.
    let mut spans: Vec<TextSpan> = vec![];
    for (i, l) in lines.iter().enumerate() {
        if let (Some(last), true) = (spans.last_mut(), i > 0) {
            let mut before = last.text.chars().rev();
            // A word cut in two gets a hyphen that only shows there.
            if before.next() == Some('-') && before.next().is_some_and(char::is_alphabetic) && l.words.starts_with(char::is_lowercase) {
                last.text.pop();
                last.text.push('\u{AD}');
            } else if !last.text.ends_with(['\u{2010}', '\u{2013}', '\u{2014}']) {
                last.text.push(' ');
            }
        }
        for s in &l.spans {
            match spans.last_mut() {
                Some(p) if (TextSpan { text: String::new(), ..p.clone() }) == (TextSpan { text: String::new(), ..s.clone() }) => p.text.push_str(&s.text),
                _ => spans.push(s.clone()),
            }
        }
    }
    let words = text::plain(&spans);
    let widest = ends[..n - 1].iter().copied().fold(0.0, f64::max);
    let flush = ends[..n - 1].iter().all(|e| widest - e < 0.05 * size);
    // Room for the widest line, but not for the next line's first word in any.
    let room = (0..n - 1).map(|i| ends[i] + 0.2 * size + lines[i + 1].first).fold(f64::INFINITY, f64::min);
    let widest_all = widest.max(ends[n - 1]);
    let ragged = widest_all + (0.5 * (room - widest_all)).clamp(0.0, 0.3 * size);
    let gaps = lines.iter().map(|l| l.words.matches(' ').count() as f64).sum::<f64>().max(1.0);
    let own = spacings(lines, font, size, para);
    let spacing = lines.iter().zip(&own).map(|(l, s)| s * l.words.matches(' ').count() as f64).sum::<f64>() / gaps;
    let spacing = if spacing.abs() < 0.002 * size { 0.0 } else { spacing };
    let step = at[n - 1].y - at[0].y;
    let make = |align: Align, width: f64, word_spacing: f64| -> Option<Shape> {
        let para = Para { word_spacing, char_spacing: para.char_spacing, line_spacing: step / (n - 1) as f64 / size, indent_first: if (at[0].x - left).abs() < 0.03 * size { 0.0 } else { at[0].x - left }, ..Default::default() };
        let plain = matches!(spans.as_slice(), [s] if text::is_unstyled(s));
        let g = Geometry::Text { text: words.clone(), font: font.clone(), size, spans: if plain { vec![] } else { spans.clone() }, align, wrap: Some(width), para };
        // The same lines, ending where they did.
        let (runs, _, _, _, laid) = g.text_runs()?;
        let set = text::plain(&runs);
        let carets = text::carets_para(&runs, font, size, laid.line_height(size), align, &laid);
        let mut start = 0;
        let mut i = 0;
        for l in set.split_inclusive([SOFT_BREAK, HYPHEN_BREAK, '\n']) {
            let shown = l.trim_end_matches([SOFT_BREAK, HYPHEN_BREAK, '\n', ' ']);
            let cut = l.ends_with(HYPHEN_BREAK);
            let want = lines.get(i)?.words.trim_end();
            if shown != if cut { want.strip_suffix('-')? } else { want } {
                return None;
            }
            // A hyphen comes after the last letter's caret.
            if !cut && (carets.get(start + shown.chars().count())?.0 - ends[i]).abs() > 0.2 * size {
                return None;
            }
            start += l.chars().count();
            i += 1;
        }
        (i == n).then_some(())?;
        let mut s = first.clone();
        s.geometry = g;
        s.transform = first.transform * Affine::translate((left - at[0].x, 0.0));
        Some(s)
    };
    if flush && (n > 2 || spacing > 0.02 * size) {
        if let Some(s) = make(Align::Justify, widest, 0.0) {
            return Some(s);
        }
    }
    // Sure to fail: seen without setting it.
    let off = lines.iter().zip(&own).any(|(l, s)| ((s - spacing) * l.words.matches(' ').count() as f64).abs() > 0.22 * size);
    if off || room < widest_all - 0.4 * size {
        return None;
    }
    make(Align::Left, ragged, spacing)
}

/// The room between words each line has beyond its font's own.
fn spacings(lines: &[&Line], font: &str, size: f64, para: &Para) -> Vec<f64> {
    let bare = Para { char_spacing: para.char_spacing, ..Default::default() };
    lines
        .iter()
        .map(|l| {
            let own = text::carets_para(&l.spans, font, size, size, Align::Left, &bare).last().map_or(0.0, |c| c.0);
            (l.end - own) / l.words.matches(' ').count().max(1) as f64
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Color, Document, Fill};

    /// The lines of a paragraph come back from a PDF as one text that wraps as it did; others stay apart.
    #[test]
    fn paragraphs_come_back_from_pdf() {
        let words = "Shock metamorphism of ordinary chondrites leaves melt veins in which the minerals of the lower mantle of the Earth are found, and these tell how hard the parent bodies hit each other long ago.";
        for (align, indent_first) in [(Align::Left, 0.0), (Align::Left, 14.0), (Align::Justify, 0.0), (Align::Justify, 14.0)] {
            let text = |t: &str, y: f64, wrap: Option<f64>, align| {
                let para = Para { indent_first: if wrap.is_some() { indent_first } else { 0.0 }, line_spacing: 1.3, ..Default::default() };
                let mut s = Shape::new(Geometry::Text { text: t.into(), font: "Arial".into(), size: 10.0, spans: vec![], align, wrap, para }, Affine::translate((40.0, y)));
                (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
                s
            };
            let mut doc = Document::new(400.0, 300.0);
            doc.pages[0].layers[0].shapes = vec![text("A heading", 30.0, None, Align::Left), text(words, 50.0, Some(260.0), align), text("[1] A first paper with a long title, 2020", 200.0, None, Align::Left), text("[2] Another", 213.0, None, Align::Left), text("Infrared spectroscopy of minerals", 250.0, None, Align::Left), text("Interpretation of spectra", 263.0, None, Align::Left)];
            let (back, _) = crate::pdf_import::import(&crate::to_pdf_with(&doc, &crate::press::PressOptions { text_as_fonts: true, ..Default::default() })).unwrap();
            if !back.shapes().any(|s| matches!(s.geometry, Geometry::Text { .. })) {
                return; // no such font here
            }
            let got: Vec<&Shape> = back.shapes().collect();
            assert_eq!(got.len(), 6, "{align:?} {indent_first}: {:?}", got.iter().map(|s| &s.geometry).collect::<Vec<_>>());
            let Geometry::Text { text: t, align: a, wrap: Some(_), .. } = &got[1].geometry else { panic!("{:?}", got[1].geometry) };
            assert_eq!((t.as_str(), *a), (words, align));
            let (a, b) = (doc.pages[0].layers[0].shapes[1].bbox(), got[1].bbox());
            assert!((a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1.0, "{a:?} {b:?}");
        }
    }
}
