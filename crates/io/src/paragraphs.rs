//! Paragraphs out of single lines of text: lines one below another that wrap in a frame just as
//! they stand become one paragraph text. Where they would not, they stay as they are.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::text::{self, Align, LINE_ENDS, Para, TextSpan};
use curvexa_core::{Geometry, Page, Shape};
use kurbo::{Affine, Point};

/// A line as it stands on the page: its runs, where it ends.
#[derive(Clone)]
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
    let alike = f0 == f1 && (z0 - z1).abs() < 0.005 * z0 && (p0.char_spacing - p1.char_spacing).abs() < 0.03 * z0 && a.fill == b.fill && a.opacity == b.opacity && a.blend == b.blend && a.clip == b.clip && a.fade.is_none() && b.fade.is_none() && a.mask.is_none() && b.mask.is_none() && a.shadow.is_none() && b.shadow.is_none();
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

/// A text set as [`line`] knows them: its runs, font, size and settings.
fn simple(s: &Shape) -> Option<(Vec<TextSpan>, &str, f64, &Para)> {
    let Geometry::Text { text: t, font, size, spans, align: Align::Left, wrap: None, para } = &s.geometry else { return None };
    let bare = Para { word_spacing: para.word_spacing, char_spacing: para.char_spacing, ..Default::default() };
    (*para == bare && !t.contains(['\n', '\t']) && s.stroke.is_none()).then(|| (text::runs(t, spans), font.as_str(), *size, para))
}

/// `s` without the spaces before its first word.
fn trimmed(mut s: Shape) -> Shape {
    let n = match &s.geometry {
        Geometry::Text { text: t, .. } => t.chars().take_while(|c| *c == ' ').count(),
        _ => 0,
    };
    let Some((runs, font, size, para)) = simple(&s).filter(|r| n > 0 && text::char_count(&r.0) > n) else { return s };
    let by = text::carets_para(&runs[..], font, size, size, Align::Left, para)[n].0;
    let left = text::slice(&runs, n..text::char_count(&runs));
    let Geometry::Text { text: t, spans, .. } = &mut s.geometry else { return s };
    (*t, *spans) = (text::plain(&left), if matches!(left.as_slice(), [r] if text::is_unstyled(r)) { vec![] } else { left });
    s.transform *= Affine::translate((by, 0.0));
    s.path_cache = Default::default();
    s
}

/// Two pieces of one line, the second going on where the first stops, as one text.
fn piece(a: &Shape, b: &Shape) -> Option<Shape> {
    let ((r0, font, size, p0), (r1, .., p1)) = (simple(a)?, simple(b)?);
    // Their letters may be spread a little differently: those of the longer one count.
    let long = if text::char_count(&r0) > text::char_count(&r1) { p0 } else { p1 };
    let mut plain = [a.clone(), b.clone()];
    for s in &mut plain {
        if let Geometry::Text { para, .. } = &mut s.geometry {
            para.char_spacing = 0.0;
        }
    }
    let at = below(&plain[0], &plain[1]).filter(|p| p.y.abs() < 0.02 * size)?;
    let ends = |r: &[TextSpan], p: &Para| text::carets_para(r, font, size, size, Align::Left, p).last().map_or(0.0, |c| c.0);
    let (first, second) = (ends(&r0, p0), ends(&r1, p1));
    let gap = at.x - first;
    let words = text::plain(&r0);
    if gap < -0.15 * size || gap > 0.7 * size || crate::pdf_import::list_marker(words.trim_end()) {
        return None;
    }
    let mut runs = r0;
    if gap > 0.18 * size && !words.ends_with(' ') && !text::plain(&r1).starts_with(' ') {
        runs.last_mut()?.text.push(' ');
    }
    let cut = text::char_count(&runs);
    for r in &r1 {
        push(&mut runs, r);
    }
    let spaces = text::plain(&runs).matches(' ').count() as f64;
    let mut para = Para { char_spacing: long.char_spacing, ..Default::default() };
    if spaces > 0.0 {
        para.word_spacing = (at.x + second - ends(&runs, &para)) / spaces;
    }
    // Each still where it was.
    let carets = text::carets_para(&runs, font, size, size, Align::Left, &para);
    if (carets.get(cut)?.0 - at.x).abs() > 0.05 * size || (carets.last()?.0 - at.x - second).abs() > 0.05 * size {
        return None;
    }
    let mut s = a.clone();
    let bare = matches!(runs.as_slice(), [r] if text::is_unstyled(r));
    s.geometry = Geometry::Text { text: text::plain(&runs), font: font.into(), size, spans: if bare { vec![] } else { runs }, align: Align::Left, wrap: None, para };
    s.path_cache = Default::default();
    Some(s)
}

/// Whether it shows the same with the text `t` drawn after `o` as before it.
fn apart(t: &Shape, o: &Shape) -> bool {
    let solid = |s: &Shape| s.opacity == 1.0 && s.blend.is_normal() && s.fade.is_none() && s.mask.is_none() && s.stroke.is_none() && matches!(s.fill, curvexa_core::Fill::Solid(_));
    let wide = o.stroke.as_ref().map_or(0.0, |k| k.width);
    let (a, b) = (t.bbox(), o.bbox().inflate(wide, wide));
    let shades = t.shadow.is_some() || o.shadow.is_some();
    !shades && (a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0 || solid(t) && solid(o) && t.fill == o.fill)
}

/// Lines and pieces of lines made ready: what is drawn between a line and the next (its shade, an underline)
/// goes behind them where that shows the same, and pieces of a line become one.
fn ready(old: Vec<Shape>) -> Vec<Shape> {
    let is_text = |s: &Shape| matches!(s.geometry, Geometry::Text { .. });
    let mut out: Vec<Shape> = Vec::with_capacity(old.len());
    let mut between: Vec<Shape> = vec![];
    for s in old {
        if !is_text(&s) {
            between.push(s);
            continue;
        }
        let s = trimmed(s);
        let last = out.last().filter(|l| is_text(l) && !between.is_empty() && between.len() < 9);
        let next = last.zip(simple(&s)).is_some_and(|(l, (_, _, size, _))| {
            let p = l.transform.inverse() * s.transform * Point::ZERO;
            p.y > -0.1 * size && p.y < 2.5 * size && (p.y < 0.1 * size || p.x.abs() < 5.0 * size)
        });
        for o in between.drain(..) {
            // Not past more lines than a page has.
            let texts = if next { out.iter().rev().take(200).take_while(|t| is_text(t) && apart(t, &o)).count() } else { 0 };
            out.insert(out.len() - texts, o);
        }
        match out.last().and_then(|l| piece(l, &s)) {
            Some(whole) => *out.last_mut().unwrap() = whole,
            None => out.push(s),
        }
    }
    out.append(&mut between);
    out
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
    let old = ready(std::mem::take(shapes));
    let mut lines: Vec<Option<Line>> = old.iter().map(line).collect();
    if lines.iter().flatten().count() < 2 {
        *shapes = old;
        return;
    }
    // Pieces side by side on one line (in a table, or where a formula comes between) are not whole lines.
    for i in 1..old.len() {
        if let (Geometry::Text { size, text: mark, .. }, Geometry::Text { text: words, .. }) = (&old[i - 1].geometry, &old[i].geometry) {
            let p = old[i - 1].transform.inverse() * old[i].transform * Point::ZERO;
            if p.y.abs() < 0.6 * size {
                lines[i - 1] = None;
                // What follows the number of a list is.
                if !crate::pdf_import::list_marker(mark.trim_end()) || words.len() < 25 {
                    lines[i] = None;
                }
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

/// A text as single lines (and their parts before and after tabs and objects, or with their letters set apart
/// otherwise), each a text of its own that stands where it did; None where that would not look the same.
pub(crate) fn lines(s: &Shape) -> Option<Vec<Shape>> {
    let (runs, font, size, align, para) = s.geometry.text_runs()?;
    if para.on_path.is_some() || para.list.is_some() || para.drop_cap > 1 || para.max_lines > 0 {
        return None;
    }
    let all: Vec<char> = text::plain(&runs).chars().collect();
    let carets = text::carets_para(&runs, font, size, para.line_height(size), align, &para);
    let places = para.places(1 + all.iter().filter(|c| LINE_ENDS.contains(c)).count(), para.line_height(size), size);
    // How far apart each letter's run sets them, and whether it has a line under or through it.
    let (apart, lined): (Vec<f64>, Vec<bool>) = runs
        .iter()
        .flat_map(|r| {
            let (n, scale) = (r.text.chars().count(), if r.script == text::Script::Normal { 1.0 } else { text::SCRIPT_SCALE });
            std::iter::repeat_n((if r.tracking.abs() * (n as f64) < 0.01 { 0.0 } else { r.tracking * r.size.unwrap_or(size) * scale }, r.underline || r.strike), n)
        })
        .unzip();
    let mut out = vec![];
    let mut next = 0;
    for i in 0..=all.len() {
        let ends = all.get(i).is_none_or(|c| LINE_ENDS.contains(c) || matches!(*c, '\t' | text::GAP_JUMP));
        if !ends && (i == next || apart[i] == apart[i - 1]) {
            continue;
        }
        let (mut from, mut to) = (next, i);
        next = if ends { i + 1 } else { i };
        // The spaces round a piece are not part of it.
        while from < to && all[from] == ' ' && !lined[from] {
            from += 1;
        }
        while from < to && all[to - 1] == ' ' && !lined[to - 1] {
            to -= 1;
        }
        if all[from..to].iter().all(|c| *c == ' ') {
            continue;
        }
        let mut part: Vec<TextSpan> = text::slice(&runs, from..to);
        part.iter_mut().for_each(|r| (r.align, r.apart, r.tracking) = (None, None, 0.0));
        let words = text::plain(&part);
        let ((x, line), end) = (carets[from], carets[to].0);
        if let Some(dash) = all.get(i).and_then(|c| text::end_dash(*c)) {
            part.last_mut()?.text.push(dash);
        }
        let bare = Para { char_spacing: para.char_spacing + apart[from], features: para.features.clone(), ..Default::default() };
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
    // A line in several looks can keep its own.
    let mut exact: Vec<Line> = lines.iter().map(|l| Line::clone(l)).collect();
    for l in exact.iter_mut().filter(|l| l.spans.len() > 1 && (l.letters - para.char_spacing).abs() > 0.004 * size) {
        for s in &mut l.spans {
            let high = s.size.unwrap_or(size) * if s.script == text::Script::Normal { 1.0 } else { text::SCRIPT_SCALE };
            s.tracking += (l.letters - para.char_spacing) / high;
        }
    }
    let lines: &[&Line] = &exact.iter().collect::<Vec<_>>();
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
    if off {
        return None;
    }
    let own = if room < widest_all - 0.4 * size { None } else { make(Align::Left, ragged, spacing, 0.0, false) };
    own.or_else(|| make(Align::Left, ragged, spacing, 0.0, true))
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
        let set = |t: &str| text::plain(&text::wrap_para(&[TextSpan { text: t.into(), ..Default::default() }], "Arial", 10.0, 260.0, &Para::default()));
        let own = set(words);
        let Some(end) = own.find(text::SOFT_BREAK) else { return }; // no such font here
        // The first line could hold a word more.
        let sooner = own[..end].rfind(' ').unwrap();
        let chosen = format!("{}{}{}", &own[..sooner], text::SOFT_BREAK, set(&words[sooner + 1..]));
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

    /// The dots before a page number are spread as they like; the words before them stay where they are.
    #[test]
    fn dotted_lines_keep_their_words_in_place() {
        let run = |t: &str, tracking: f64| TextSpan { text: t.into(), tracking, ..Default::default() };
        let spans = vec![run("59. Paragraph construction and more", 0.0), run(&".".repeat(60), 0.03), run("27", 0.0)];
        let mut s = Shape::new(Geometry::Text { text: text::plain(&spans), font: "Arial".into(), size: 10.0, spans, align: Align::Left, wrap: None, para: Para::default() }, Affine::translate((40.0, 50.0)));
        (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
        let mut doc = Document::new(500.0, 300.0);
        doc.pages[0].layers[0].shapes = vec![s.clone()];
        let (back, _) = crate::pdf_import::import(&crate::to_pdf_with(&doc, &crate::press::PressOptions { text_as_fonts: true, ..Default::default() })).unwrap();
        let got: Vec<&Shape> = back.shapes().collect();
        let [one] = got.as_slice() else { panic!("{got:?}") };
        let place = |s: &Shape, i: usize| {
            let (runs, font, size, align, para) = s.geometry.text_runs()?;
            Some((s.transform * Point::new(text::carets_para(&runs, font, size, size, align, &para)[i].0, 0.0)).x)
        };
        let Some(_) = place(one, 0) else { return }; // no such font here
        for i in [0, 14, 35, 95, 97] {
            assert!((place(one, i).unwrap() - place(&s, i).unwrap()).abs() < 0.2, "{i}: {:?} {:?}", place(one, i), place(&s, i));
        }
    }

    /// Word processors shade every line on its own and cut lines in pieces; a list's number stands before its text.
    #[test]
    fn shaded_lines_and_pieces_join() {
        let words = "Shock metamorphism of ordinary chondrites leaves melt veins in which the minerals of the lower mantle of the Earth are found, and these tell how hard the parent bodies hit each other long ago.";
        let text = |t: &str, x: f64, y: f64, wrap: Option<f64>, para: Para| {
            let mut s = Shape::new(Geometry::Text { text: t.into(), font: "Arial".into(), size: 10.0, spans: vec![], align: Align::Left, wrap, para }, Affine::translate((x, y)));
            (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
            s
        };
        let whole = text(words, 40.0, 50.0, Some(260.0), Para { line_spacing: 1.3, indent_first: 14.0, ..Default::default() });
        let single = lines(&whole).unwrap();
        if single.len() < 3 {
            return; // no such font here
        }
        let shade = |i: usize, dark: bool| {
            let mut s = Shape::new(Geometry::Rect { w: 260.0, h: 13.0, radius: 0.0 }, Affine::translate((40.0, 40.0 + 13.0 * i as f64)));
            (s.fill, s.stroke) = (Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, if dark { 0.5 } else { 0.05 })), None);
            s
        };
        let mut v = vec![text("3.", 40.0, 50.0, None, Para::default())];
        for (i, l) in single.iter().enumerate() {
            v.push(shade(i, false));
            // The second line in two pieces, cut in a word.
            let Geometry::Text { text: t, font, size, para, .. } = &l.geometry else { panic!() };
            let cut = 1;
            if i == 1 {
                let x = text::carets_para(&[TextSpan { text: t.clone(), ..Default::default() }], font, *size, *size, Align::Left, para)[cut].0;
                let [.., at_x, y] = l.transform.as_coeffs();
                v.extend([text(&t[..cut], at_x, y, None, para.clone()), text(&t[cut..], at_x + x, y, None, para.clone())]);
            } else {
                v.push(l.clone());
            }
        }
        let n = single.len();
        join(&mut v);
        let kinds: Vec<bool> = v.iter().map(|s| matches!(s.geometry, Geometry::Text { .. })).collect();
        assert_eq!((v.len(), kinds[n + 1]), (n + 2, true), "{:?}", v.iter().map(|s| &s.geometry).collect::<Vec<_>>());
        let Geometry::Text { text: t, wrap: Some(_), .. } = &v[n + 1].geometry else { panic!("{:?}", v[n + 1].geometry) };
        assert_eq!(t, words);
        let (a, b) = (whole.bbox(), v[n + 1].bbox());
        assert!((a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1.0, "{a:?} {b:?}");
        // What covers a line stays above it.
        let mut v = vec![single[0].clone(), shade(0, true), single[1].clone()];
        join(&mut v);
        assert!(matches!(v[1].geometry, Geometry::Rect { .. }));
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
