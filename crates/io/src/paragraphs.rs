//! Paragraphs out of single lines of text: lines one below another that wrap in a frame just as
//! they stand become one paragraph text. Where they would not, they stay as they are.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::text::{self, Align, LINE_ENDS, Para, TextSpan};
use curvexa_core::{Geometry, Page, Shape};
use kurbo::{Affine, Point};

/// A line as it stands on the page: its runs, where it ends.
struct Line {
    spans: Vec<TextSpan>,
    words: String,
    end: f64,
    /// How wide its first word is.
    first: f64,
    /// The room between its letters beyond the font's own.
    letters: f64,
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
    Some(Line { spans: runs, words: t.clone(), end: carets.last()?.0, first: carets.get(word)?.0, letters: para.char_spacing })
}

/// Where `b` starts seen from `a`, if both are set alike.
fn below(a: &Shape, b: &Shape) -> Option<Point> {
    let (Geometry::Text { font: f0, size: z0, para: p0, .. }, Geometry::Text { font: f1, size: z1, para: p1, .. }) = (&a.geometry, &b.geometry) else { return None };
    let alike = f0 == f1 && (z0 - z1).abs() < 0.005 * z0 && (p0.char_spacing - p1.char_spacing).abs() < 0.012 * z0 && a.fill == b.fill && a.opacity == b.opacity && a.blend == b.blend && a.clip == b.clip && a.fade.is_none() && b.fade.is_none() && a.mask.is_none() && b.mask.is_none() && a.shadow.is_none() && b.shadow.is_none();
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
pub(crate) fn join(shapes: &mut Vec<Shape>) {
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

/// Paragraphs and single lines from one text, one below another, as one text in one frame, if that sets the same lines.
pub(crate) fn one_frame(parts: &[Shape]) -> Option<Shape> {
    let get = |s: &Shape| match &s.geometry {
        Geometry::Text { text, size, spans, align, wrap, para, .. } => Some((text::runs(text, spans), *size, *align, *wrap, para.clone())),
        _ => None,
    };
    let model = parts.iter().find(|s| matches!(s.geometry, Geometry::Text { wrap: Some(_), .. }))?;
    let (_, size, align, _, look) = get(model)?;
    let step = look.line_height(size);
    // The lines of each part, and the room between the last line of one and the first of the next.
    let (mut set, mut widths, mut gaps, mut down) = (vec![], vec![], vec![], 0.0);
    for (i, s) in parts.iter().enumerate() {
        let (_, _, a, wrap, para) = get(s)?;
        let at = below(&parts[0], s)?;
        let lines = text::plain(&s.geometry.text_runs()?.0);
        // A single line starts where the first line of a paragraph does.
        let left = at.x - if wrap.is_some() { 0.0 } else { look.indent_first };
        let from = below(&parts[0], model)?.x;
        let same = wrap.is_none() || a == align && (para.line_height(size) - step).abs() < 0.01 * size && (para.indent_first - look.indent_first).abs() < 0.03 * size && (para.word_spacing - look.word_spacing).abs() < 0.02 * size;
        if !same || (left - from).abs() > 0.03 * size {
            return None;
        }
        if i > 0 {
            gaps.push(at.y - down);
        }
        down = at.y + step * lines.matches(LINE_ENDS).count() as f64;
        widths.extend(wrap);
        set.push(lines);
    }
    // Empty lines between them, or the same room after each.
    let near = |a: f64, b: f64| (a - b).abs() < 0.02 * size;
    let empty: Vec<usize> = gaps.iter().map(|g| (g / step).round().max(1.0) as usize).collect();
    let (breaks, space_after) = if gaps.iter().zip(&empty).all(|(g, n)| near(*g, *n as f64 * step)) {
        (empty, 0.0)
    } else if gaps.iter().all(|g| *g > step && near(*g, gaps[0])) {
        (vec![1; gaps.len()], gaps[0] - step)
    } else {
        return None;
    };
    let ends: Vec<String> = breaks.iter().map(|n| "\n".repeat(*n)).chain([String::new()]).collect();
    let want: String = set.iter().zip(&ends).flat_map(|(s, e)| [s.as_str(), e]).collect();
    let mut all: Vec<TextSpan> = vec![];
    for (s, e) in parts.iter().zip(&ends) {
        for r in get(s)?.0 {
            push(&mut all, &r);
        }
        all.last_mut()?.text.push_str(e);
    }
    let bounds = parts.iter().map(Shape::bbox).reduce(|a, b| a.union(b))?;
    let far = 0.2 * size * model.transform.determinant().abs().sqrt();
    widths.into_iter().find_map(|w| {
        let mut s = model.clone();
        let Geometry::Text { text: t, spans, wrap, para, .. } = &mut s.geometry else { return None };
        *t = text::plain(&all);
        *spans = if matches!(all.as_slice(), [s] if text::is_unstyled(s)) { vec![] } else { all.clone() };
        (*wrap, para.space_after) = (Some(w), space_after);
        let up = parts[0].transform.inverse() * model.transform * Point::ZERO;
        s.transform = model.transform * Affine::translate((0.0, -up.y));
        let b = s.bbox();
        let close = [b.x0 - bounds.x0, b.y0 - bounds.y0, b.x1 - bounds.x1, b.y1 - bounds.y1].iter().all(|d| d.abs() < far);
        (close && text::plain(&s.geometry.text_runs()?.0) == want).then_some(s)
    })
}

/// A text as single lines (and their parts before and after tabs and objects), each a text of its own that stands
/// where it did; None where that would not look the same.
pub(crate) fn lines(s: &Shape) -> Option<Vec<Shape>> {
    let (runs, font, size, align, para) = s.geometry.text_runs()?;
    if para.on_path.is_some() || para.list.is_some() || para.drop_cap > 1 || para.max_lines > 0 {
        return None;
    }
    let all: Vec<char> = text::plain(&runs).chars().collect();
    let carets = text::carets_para(&runs, font, size, para.line_height(size), align, &para);
    let places = para.places(1 + all.iter().filter(|c| LINE_ENDS.contains(c)).count(), para.line_height(size), size);
    let mut out = vec![];
    let mut from = 0;
    for i in 0..=all.len() {
        let ends = all.get(i).is_none_or(|c| LINE_ENDS.contains(c) || matches!(*c, '\t' | text::GAP_JUMP));
        if !ends {
            continue;
        }
        let mut part: Vec<TextSpan> = text::slice(&runs, from..i);
        part.iter_mut().for_each(|r| (r.align, r.apart) = (None, None));
        let words = text::plain(&part);
        let ((x, line), end) = (carets[from], carets[i].0);
        from = i + 1;
        if words.trim().is_empty() {
            continue;
        }
        if let Some(dash) = all.get(i).and_then(|c| text::end_dash(*c)) {
            part.last_mut()?.text.push(dash);
        }
        let bare = Para { char_spacing: para.char_spacing, features: para.features.clone(), ..Default::default() };
        let own = text::carets_para(&part, font, size, size, Align::Left, &bare).last()?.0;
        let spaces = words.matches(' ').count() as f64;
        let word_spacing = if spaces > 0.0 && (end - x - own).abs() > 1e-6 * size { (end - x - own) / spaces } else { 0.0 };
        // Letters spread too, where the spaces have no room left to.
        if (x + own + word_spacing * spaces - end).abs() > 0.05 * size {
            return None;
        }
        part.iter_mut().for_each(|r| r.text = r.text.replace('\u{AD}', ""));
        let mut l = s.clone();
        let plain = matches!(part.as_slice(), [r] if text::is_unstyled(r));
        l.geometry = Geometry::Text { text: text::plain(&part), font: font.into(), size, spans: if plain { vec![] } else { part }, align: Align::Left, wrap: None, para: Para { word_spacing, ..bare } };
        l.transform = s.transform * Affine::translate((x, places[line].1));
        l.path_cache = Default::default();
        out.push(l);
    }
    (!out.is_empty()).then_some(out)
}

/// Adds a run, to the one before it if they look the same.
fn push(spans: &mut Vec<TextSpan>, s: &TextSpan) {
    match spans.last_mut() {
        Some(p) if (TextSpan { text: String::new(), ..p.clone() }) == (TextSpan { text: String::new(), ..s.clone() }) => p.text.push_str(&s.text),
        _ => spans.push(s.clone()),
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
    // Journals spread letters a little here and there: as most lines have them.
    let mut letters: Vec<f64> = lines.iter().map(|l| l.letters).collect();
    letters.sort_by(f64::total_cmp);
    let para = &Para { char_spacing: letters[n / 2], ..para.clone() };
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
            } else if !last.text.ends_with(['\u{2010}', '\u{2013}', '\u{2014}']) || last.text.chars().rev().nth(1) == Some(' ') {
                last.text.push(' ');
            }
        }
        for s in &l.spans {
            push(&mut spans, s);
        }
    }
    let words = text::plain(&spans);
    let widest = ends[..n - 1].iter().copied().fold(0.0, f64::max);
    let flush = ends[..n - 1].iter().all(|e| widest - e < 0.08 * size);
    // Room for the widest line, but not for the next line's first word in any.
    let room = (0..n - 1).map(|i| ends[i] + 0.2 * size + lines[i + 1].first).fold(f64::INFINITY, f64::min);
    let widest_all = widest.max(ends[n - 1]);
    let ragged = widest_all + (0.5 * (room - widest_all)).clamp(0.0, 0.3 * size);
    let gaps = lines.iter().map(|l| l.words.matches(' ').count() as f64).sum::<f64>().max(1.0);
    let own = spacings(lines, font, size, para);
    let spacing = lines.iter().zip(&own).map(|(l, s)| s * l.words.matches(' ').count() as f64).sum::<f64>() / gaps;
    let spacing = if spacing.abs() < 0.002 * size { 0.0 } else { spacing };
    let step = at[n - 1].y - at[0].y;
    let make = |align: Align, width: f64, word_spacing: f64, min_space: f64, keep: bool| -> Option<Shape> {
        let para = Para { word_spacing, min_space, squeeze_as_needed: min_space > 0.0, char_spacing: para.char_spacing, line_spacing: step / (n - 1) as f64 / size, indent_first: if (at[0].x - left).abs() < 0.03 * size { 0.0 } else { at[0].x - left }, ..Default::default() };
        let para = if keep { text::keep_lines(&spans, font, size, width, &para, align, &breaks(&words, lines)?) } else { para };
        let plain = matches!(spans.as_slice(), [s] if text::is_unstyled(s));
        let g = Geometry::Text { text: words.clone(), font: font.clone(), size, spans: if plain { vec![] } else { spans.clone() }, align, wrap: Some(width), para };
        // The same lines, ending where they did.
        let (runs, _, _, _, laid) = g.text_runs()?;
        let set = text::plain(&runs);
        let carets = text::carets_para(&runs, font, size, laid.line_height(size), align, &laid);
        let mut start = 0;
        let mut i = 0;
        for l in set.split_inclusive(LINE_ENDS) {
            let shown = l.trim_end_matches(|c| c == ' ' || LINE_ENDS.contains(&c));
            // What shows a hyphen or dash at the end.
            let cut = l.chars().last().and_then(text::end_dash);
            let want = lines.get(i)?.words.trim_end();
            if shown != cut.map_or(Some(want), |c| want.strip_suffix(c))? {
                return None;
            }
            // A hyphen comes after the last letter's caret.
            if cut.is_none() && (carets.get(start + shown.chars().count())?.0 - ends[i]).abs() > 0.2 * size {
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
        // Spaces squeezed to get another word in: as far as in the tightest line.
        let bare = Para { char_spacing: para.char_spacing, ..Default::default() };
        let space = text::carets_para(&[TextSpan { text: " ".into(), ..Default::default() }], font, size, size, Align::Left, &bare).last().map_or(0.0, |c| c.0);
        // The last line keeps its own spaces, which the page may have wider than the font.
        let last = if lines[n - 1].words.contains(' ') && own[n - 1].abs() > 0.002 * size { own[n - 1].clamp(-0.5 * space, 0.5 * size) } else { 0.0 };
        let least = (space + own[..n - 1].iter().copied().fold(last, f64::min)) / (space + last).max(0.01 * size);
        let least = if least > 0.995 { 0.0 } else { (least - 0.01).max(0.3) };
        // Or lines chosen over the whole paragraph, which filling them one by one does not give: they are kept.
        if let Some(s) = make(Align::Justify, widest, last, least, false).or_else(|| make(Align::Justify, widest, last, least, true)) {
            return Some(s);
        }
    }
    // Sure to fail: seen without setting it.
    let off = lines.iter().zip(&own).any(|(l, s)| ((s - spacing) * l.words.matches(' ').count() as f64).abs() > 0.22 * size);
    if off || room < widest_all - 0.4 * size {
        return None;
    }
    make(Align::Left, ragged, spacing, 0.0, false)
}

/// The joined `words` with their line ends where `lines` have them.
fn breaks(words: &str, lines: &[&Line]) -> Option<String> {
    let mut out: Vec<char> = words.chars().collect();
    let mut at = 0;
    for l in &lines[..lines.len() - 1] {
        at += l.words.chars().count();
        // Past the line: its space, or its last letter was the hyphen or dash.
        let i = if out.get(at) == Some(&' ') { at } else { at - 1 };
        out[i] = text::break_at(out[i])?;
        at = i + 1;
    }
    Some(out.into_iter().collect())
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

    /// Lines chosen over the whole paragraph are kept, and each stands where it did as a text of its own.
    #[test]
    fn chosen_lines_are_kept() {
        let words = "Shock metamorphism of ordinary chondrites leaves melt veins in which the minerals of the lower mantle of the Earth are found, and these tell how hard the parent bodies hit each other long ago.";
        let run = [TextSpan { text: words.into(), ..Default::default() }];
        let set = |para: &Para| text::plain(&text::wrap_aligned(&run, "Arial", 10.0, 260.0, para, Align::Justify));
        let own = set(&Para::default());
        let Some(end) = own.find(text::SOFT_BREAK) else { return }; // no such font here
        // The first line could hold a word more.
        let sooner = own[..end].rfind(' ').unwrap();
        let mut chosen = own.replacen(text::SOFT_BREAK, " ", 1);
        chosen.replace_range(sooner..sooner + 1, &text::SOFT_BREAK.to_string());
        let para = text::keep_lines(&run, "Arial", 10.0, 260.0, &Para::default(), Align::Justify, &chosen);
        let mut s = Shape::new(Geometry::Text { text: words.into(), font: "Arial".into(), size: 10.0, spans: vec![], align: Align::Justify, wrap: Some(260.0), para }, Affine::translate((40.0, 50.0)));
        (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
        let near = |a: kurbo::Rect, b: kurbo::Rect| (a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1.0;
        let mut single = lines(&s).unwrap();
        assert_eq!(single.len(), chosen.split(text::SOFT_BREAK).count());
        assert!(near(single.iter().map(Shape::bbox).reduce(|a, b| a.union(b)).unwrap(), s.bbox()));
        join(&mut single);
        let [Shape { geometry: g @ Geometry::Text { text: t, .. }, .. }] = single.as_slice() else { panic!("{single:?}") };
        assert_eq!(t, words);
        assert_eq!(text::plain(&g.text_runs().unwrap().0), chosen);
        assert!(near(single[0].bbox(), s.bbox()));
    }

    /// The lines of a paragraph come back from a PDF as one text that wraps as it did; others stay apart.
    #[test]
    fn paragraphs_come_back_from_pdf() {
        let words = "Shock metamorphism of ordinary chondrites leaves melt veins in which the minerals of the lower mantle of the Earth are found, and these tell how hard the parent bodies hit each other long ago.";
        for (align, indent_first, min_space) in [(Align::Left, 0.0, 0.0), (Align::Left, 14.0, 0.0), (Align::Justify, 0.0, 0.0), (Align::Justify, 14.0, 0.0), (Align::Justify, 0.0, 0.6), (Align::Justify, 14.0, 0.6)] {
            let text = |t: &str, y: f64, wrap: Option<f64>, align| {
                let para = Para { indent_first: if wrap.is_some() { indent_first } else { 0.0 }, line_spacing: 1.3, min_space, squeeze_as_needed: min_space > 0.0, ..Default::default() };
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
            assert_eq!(got.len(), 6, "{align:?} {indent_first} {min_space}: {:?}", got.iter().map(|s| &s.geometry).collect::<Vec<_>>());
            let Geometry::Text { text: t, align: a, wrap: Some(_), .. } = &got[1].geometry else { panic!("{:?}", got[1].geometry) };
            assert_eq!((t.as_str(), *a), (words, align));
            let (a, b) = (doc.pages[0].layers[0].shapes[1].bbox(), got[1].bbox());
            assert!((a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1.0, "{a:?} {b:?}");
        }
    }
}
