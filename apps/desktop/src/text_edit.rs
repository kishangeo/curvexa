//! On-canvas text editing: caret, selection, typing and per-character styling.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use crate::canvas::{ACCENT, Drag, pos};
use eframe::egui::{self, Color32, Event, Key};
use kurbo::{Affine, Point};
use curvexa_core::text::{self, TextSpan};
use curvexa_core::{Command, Geometry, ShapeId};
use std::ops::Range;

/// A text object being typed into. Indices count characters.
pub struct TextEdit {
    pub id: ShapeId,
    /// The top-level object holding the text (itself, or the group it is in).
    pub top: ShapeId,
    pub caret: usize,
    /// The other end of the selection (== caret when nothing is selected).
    pub anchor: usize,
    /// True once this session has made an undo step; later edits join it.
    typed: bool,
    /// The style picked (Ctrl+B, Ctrl+I, Ctrl+U) for what is typed next.
    next: Option<TextSpan>,
}

impl TextEdit {
    pub fn range(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
}

/// Where the edited text's characters are, in its local coordinates.
struct Layout {
    runs: Vec<TextSpan>,
    carets: Vec<(f64, usize)>,
    size: f64,
    /// Distance between baselines.
    line_h: f64,
    /// Paragraph settings (for columns) and each line's baseline.
    para: text::Para,
    baselines: Vec<f64>,
    /// How far right of the frame's left edge the text's origin is.
    left: f64,
    transform: Affine,
}

impl Layout {
    fn line_y(&self, line: usize) -> f64 {
        self.baselines[line]
    }

    /// Top and bottom of the caret before character `i`.
    fn caret_line(&self, i: usize) -> (Point, Point) {
        let (x, line) = self.carets[i];
        let y = self.line_y(line);
        (Point::new(x, y - 0.85 * self.size), Point::new(x, y + 0.25 * self.size))
    }

    /// The character boundary nearest `q` on line `line` (nearest line if out of range).
    fn index_on_line(&self, line: usize, x: f64) -> usize {
        let last = self.carets.last().map_or(0, |c| c.1);
        let line = line.min(last);
        let near = self.carets.iter().enumerate().filter(|(_, c)| c.1 == line);
        near.min_by(|a, b| (a.1.0 - x).abs().total_cmp(&(b.1.0 - x).abs())).map_or(0, |(i, _)| i)
    }

    fn index_at(&self, q: Point) -> usize {
        let line = self.para.line_at(q.x + self.left, q.y + 0.85 * self.size, self.baselines.len(), self.line_h, self.size);
        self.index_on_line(line, q.x)
    }

    /// Whether local point `q` is over the text (with a margin, so empty text can be hit).
    fn contains(&self, q: Point) -> bool {
        let (x0, x1) = self.carets.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), c| (a.min(c.0), b.max(c.0)));
        let bottom = self.baselines.iter().copied().fold(0.0, f64::max);
        let m = 0.3 * self.size;
        q.x >= x0 - m && q.x <= x1 + m && q.y >= -0.95 * self.size && q.y <= bottom + 0.35 * self.size
    }
}

impl App {
    /// Marks for spaces, tabs and paragraph ends of the text objects on the current page:
    /// (page point at the baseline, mark, type size in points).
    pub fn nonprinting_marks(&self) -> Vec<(Point, char, f64)> {
        let mut out = vec![];
        let Some(page) = self.engine.doc.pages.get(self.page) else { return out };
        for s in page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).filter(|s| !s.hidden) {
            let Some(l) = self.text_layout(s.id) else { continue };
            let chars: Vec<char> = text::plain(&l.runs).chars().collect();
            let shown = |line: usize| l.para.max_lines == 0 || line < l.para.max_lines;
            for (i, ch) in chars.iter().enumerate() {
                let (x, line) = l.carets[i];
                if !shown(line) {
                    continue;
                }
                let y = l.line_y(line);
                let next = l.carets.get(i + 1).filter(|c| c.1 == line).map_or(x, |c| c.0);
                let (q, m) = match ch {
                    ' ' => (Point::new((x + next) / 2.0, y - 0.25 * l.size), '·'),
                    '\t' => (Point::new((x + next) / 2.0, y - 0.25 * l.size), '→'),
                    '\n' => (Point::new(x + 0.3 * l.size, y), '¶'),
                    _ => continue,
                };
                out.push((l.transform * q, m, l.size));
            }
            if let Some(&(x, line)) = l.carets.last().filter(|c| shown(c.1)) {
                out.push((l.transform * Point::new(x + 0.3 * l.size, l.line_y(line)), '¶', l.size));
            }
        }
        out
    }

    fn text_layout(&self, id: ShapeId) -> Option<Layout> {
        let (s, outer, _) = self.engine.doc.find_deep(id)?;
        let Geometry::Text { text, spans, .. } = &s.geometry else { return None };
        // Carets come from the laid-out (wrapped) runs; editing works on the stored ones,
        // which have the same characters.
        let (shown, font, size, align, para) = s.geometry.text_runs()?;
        let line_h = para.line_height(size);
        let carets = text::carets_para(&shown, font, size, line_h, align, &para);
        let lines = carets.last().map_or(1, |c| c.1 + 1);
        let (baselines, left) = (para.baselines(lines, line_h, size), align.origin(para.frame_width));
        Some(Layout { runs: text::runs(text, spans), carets, size, line_h, para, baselines, left, transform: outer * s.transform })
    }

    /// Starts typing into text `id`, with the caret nearest page point `at`
    /// (None: everything selected). `fresh` = the text was just created, so
    /// typing joins its undo step.
    pub fn begin_text_edit(&mut self, id: ShapeId, at: Option<Point>, fresh: bool) {
        // A linked frame after the first shows a copy of the overflow: type into the chain's first frame instead.
        let links = &self.engine.doc.text_links;
        let mut head = id;
        while let Some(prev) = links.iter().find(|l| l.1 == head).map(|l| l.0).filter(|p| *p != id) {
            head = prev;
        }
        if head != id {
            self.begin_text_edit(head, None, false);
            if let Some(e) = self.text_edit.as_mut() {
                e.anchor = e.caret;
            }
            self.status = "This frame continues another: typing goes into the first frame of the chain".into();
            return;
        }
        if self.text_edit.as_ref().is_some_and(|e| e.id != id) {
            self.end_text_edit();
        }
        let Some(l) = self.text_layout(id) else { return };
        let n = l.carets.len() - 1;
        let (caret, anchor) = match at {
            Some(p) => {
                let i = l.index_at(l.transform.inverse() * p);
                (i, i)
            }
            None => (n, 0),
        };
        let top = self.engine.doc.find_deep(id).map_or(id, |f| f.2);
        (self.sel, self.rotate_mode) = (vec![top], false);
        self.text_edit = Some(TextEdit { id, top, caret, anchor, typed: fresh, next: None });
        self.status = "Typing into text. Esc or a click outside finishes; select characters to style them".into();
    }

    /// Stops typing; text left empty is deleted.
    pub fn end_text_edit(&mut self) {
        let Some(ed) = self.text_edit.take() else { return };
        // The typing hint goes with the typing.
        if self.status.starts_with("Typing into text") {
            self.status.clear();
        }
        if self.drag_is_text() {
            self.drag = Drag::None;
        }
        // Empty text is removed (only at the top level; inside a group it stays, empty).
        if ed.top == ed.id && self.text_layout(ed.id).is_some_and(|l| text::plain(&l.runs).trim().is_empty()) {
            let cmd = Command::DeleteShape { id: ed.id };
            let r = if ed.typed { self.engine.amend(cmd) } else { self.engine.apply(cmd) };
            if let Err(e) = r {
                self.status = e;
            }
            self.sel.retain(|&s| s != ed.id);
        }
    }

    fn drag_is_text(&self) -> bool {
        matches!(self.drag, Drag::TextSelect)
    }

    /// Keeps the edit valid after undo, selection changes and so on.
    pub fn check_text_edit(&mut self) {
        let Some(ed) = &self.text_edit else { return };
        match self.text_layout(ed.id) {
            None => self.text_edit = None,
            Some(_) if self.sel != [ed.top] => self.end_text_edit(),
            Some(l) => {
                let n = l.carets.len() - 1;
                let ed = self.text_edit.as_mut().unwrap();
                (ed.caret, ed.anchor) = (ed.caret.min(n), ed.anchor.min(n));
            }
        }
    }

    /// Writes new runs into the edited text; one edit session is one undo step.
    fn set_runs(&mut self, runs: Vec<TextSpan>) {
        let Some(ed) = &self.text_edit else { return };
        let (id, typed) = (ed.id, ed.typed);
        let Some(Geometry::Text { font, size, align, wrap, para, .. }) = self.engine.doc.find_deep(id).map(|s| &s.0.geometry) else { return };
        let spans = if runs.iter().all(text::is_unstyled) { vec![] } else { runs.clone() };
        let geometry = Geometry::Text { text: text::plain(&runs), font: font.clone(), size: *size, spans, align: *align, wrap: *wrap, para: para.clone() };
        let cmd = Command::SetGeometry { id, geometry };
        match if typed { self.engine.amend(cmd) } else { self.engine.apply(cmd) } {
            Ok(_) => self.text_edit.as_mut().unwrap().typed = true,
            Err(e) => self.status = e,
        }
    }

    /// Replaces characters `r` with `s` and puts the caret after it.
    fn replace_chars(&mut self, r: Range<usize>, s: &str) {
        let Some(l) = self.text_edit.as_ref().and_then(|ed| self.text_layout(ed.id)) else { return };
        self.replace_runs(r.clone(), &[TextSpan { text: s.into(), ..text::style_at(&l.runs, r.start) }]);
    }

    fn replace_runs(&mut self, r: Range<usize>, new: &[TextSpan]) {
        let Some(l) = self.text_edit.as_ref().and_then(|ed| self.text_layout(ed.id)) else { return };
        let runs = text::replace_runs(&l.runs, r.clone(), new);
        let at = r.start + text::char_count(new);
        let ed = self.text_edit.as_mut().unwrap();
        (ed.caret, ed.anchor) = (at, at);
        self.set_runs(runs);
    }

    /// QuickCorrect: after a space or punctuation is typed, the word before it may be corrected.
    fn quick_correct_after(&mut self, typed: &str) {
        let mut cs = typed.chars();
        let (Some(c), None) = (cs.next(), cs.next()) else { return };
        if !self.text_tools.quick || !(c.is_whitespace() || ".,;:!?)".contains(c)) {
            return;
        }
        let Some(ed) = &self.text_edit else { return };
        let Some(l) = self.text_layout(ed.id) else { return };
        let caret = ed.caret;
        if caret == 0 {
            return;
        }
        let before: String = text::plain(&l.runs).chars().take(caret - 1).collect();
        if let Some((n, with)) = curvexa_core::edit::quick_correct(&before, &self.text_tools.rules) {
            let at = caret - 1 - n;
            self.replace_chars(at..caret - 1, &with);
            let ed = self.text_edit.as_mut().unwrap();
            let after = at + with.chars().count() + 1;
            (ed.caret, ed.anchor) = (after, after);
        }
    }

    /// Types `s` at the caret of the text being edited (over any selection); false when not typing.
    pub fn insert_at_caret(&mut self, s: &str) -> bool {
        let Some(r) = self.text_edit.as_ref().map(TextEdit::range) else { return false };
        self.replace_chars(r, s);
        true
    }

    /// The selected characters' runs, if any are selected.
    pub fn selected_runs(&self) -> Option<Vec<TextSpan>> {
        let ed = self.text_edit.as_ref()?;
        let r = ed.range();
        let l = self.text_layout(ed.id).filter(|_| !r.is_empty())?;
        Some(text::slice(&l.runs, r))
    }

    /// Restyles the selected characters; false when none are selected.
    pub fn restyle_selection(&mut self, f: impl Fn(&mut TextSpan)) -> bool {
        let Some(ed) = &self.text_edit else { return false };
        let r = ed.range();
        let Some(l) = self.text_layout(ed.id).filter(|_| !r.is_empty()) else { return false };
        self.set_runs(text::restyle(&l.runs, r, f));
        true
    }

    /// Bold (Ctrl+B), italic (I) or underline (U) on or off: for the characters picked, or with
    /// none picked for what is typed next.
    fn toggle_style(&mut self, key: Key) {
        fn mark(s: &mut TextSpan, key: Key) -> &mut bool {
            match key {
                Key::B => &mut s.bold,
                Key::I => &mut s.italic,
                _ => &mut s.underline,
            }
        }
        if let Some(mut runs) = self.selected_runs() {
            let on = !runs.iter_mut().all(|s| *mark(s, key));
            self.restyle_selection(|s| *mark(s, key) = on);
        } else if let Some(l) = self.text_edit.as_ref().and_then(|ed| self.text_layout(ed.id)) {
            let ed = self.text_edit.as_mut().unwrap();
            let caret = ed.caret;
            let on = mark(ed.next.get_or_insert_with(|| text::style_at(&l.runs, caret)), key);
            *on = !*on;
        }
    }

    /// Aligns the paragraphs picked, or the whole text.
    fn align_text(&mut self, to: text::Align) {
        if self.align_picked(to) {
            return;
        }
        let Some(ed) = &self.text_edit else { return };
        let id = ed.id;
        let Some(s) = self.engine.doc.find_deep(id).map(|f| f.0.clone()) else { return };
        let mut geometry = s.geometry;
        let Geometry::Text { align, wrap, spans, .. } = &mut geometry else { return };
        if to == text::Align::Justify && wrap.is_none() {
            self.status = "Only paragraph text can be justified (Text > Convert Text makes it)".into();
            return;
        }
        // Text hangs from its alignment's edge: the frame stays where it is.
        let by = wrap.map_or(0.0, |w| to.origin(w) - align.origin(w));
        *align = to;
        spans.iter_mut().for_each(|s| s.align = None);
        let by = s.transform * Affine::translate((by, 0.0)) * s.transform.inverse();
        self.apply(Command::Batch(vec![Command::Transform { id, by }, Command::SetGeometry { id, geometry }]));
    }

    /// The alignment of the paragraph the caret is in, if it has its own.
    pub fn paragraph_align(&self) -> Option<text::Align> {
        let ed = self.text_edit.as_ref()?;
        text::align_at(&self.text_layout(ed.id)?.runs, ed.caret)
    }

    /// Aligns the paragraphs picked; false when that is all of them (the text's own alignment then).
    pub fn align_picked(&mut self, to: text::Align) -> bool {
        let Some(ed) = &self.text_edit else { return false };
        let (r, Some(l)) = (ed.range(), self.text_layout(ed.id)) else { return false };
        let Some(Geometry::Text { align, .. }) = self.engine.doc.find_deep(ed.id).map(|s| &s.0.geometry) else { return false };
        if text::paragraphs(&l.runs, r.clone()) == (0..text::char_count(&l.runs)) {
            return false;
        }
        self.set_runs(text::align_paragraphs(&l.runs, r, to, *align));
        true
    }

    /// The spacing and indents of the paragraph the caret is in, if it has its own.
    pub fn paragraph_apart(&self) -> Option<text::Apart> {
        let ed = self.text_edit.as_ref()?;
        text::apart_at(&self.text_layout(ed.id)?.runs, ed.caret)
    }

    /// Whether some paragraphs of the text being typed are picked, but not all.
    pub fn some_paragraphs(&self) -> bool {
        self.text_edit.as_ref().is_some_and(|ed| self.text_layout(ed.id).is_some_and(|l| text::paragraphs(&l.runs, ed.range()) != (0..text::char_count(&l.runs))))
    }

    /// Changes the spacing and indents of the paragraphs picked, in a text set as `whole`.
    pub fn set_picked_apart(&mut self, old: text::Apart, new: text::Apart, whole: text::Apart) {
        let Some(ed) = &self.text_edit else { return };
        let (r, Some(l)) = (ed.range(), self.text_layout(ed.id)) else { return };
        self.set_runs(text::set_paragraphs_apart(&l.runs, r, old, new, whole));
    }

    /// Typing, caret keys, clipboard. Takes the keyboard events it uses so the
    /// single-key shortcuts (Delete, tool keys, align keys) don't fire.
    pub fn text_keys(&mut self, ctx: &egui::Context) {
        if self.text_edit.is_none() || self.in_field || ctx.egui_wants_keyboard_input() {
            return;
        }
        let mac = cfg!(target_os = "macos");
        let mine = |e: &Event| match e {
            Event::Text(_) | Event::Paste(_) | Event::Copy | Event::Cut => true,
            Event::Key { key, modifiers: m, .. } => match key {
                Key::Minus if m.alt => !mac,
                // Undoing, moving the view, windows and tools. (On a Mac the Option key types signs.)
                _ if m.alt && !mac => false,
                Key::A | Key::C | Key::X | Key::V | Key::B | Key::I | Key::U | Key::L | Key::E | Key::R | Key::J => !(m.command && m.shift),
                Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Backspace | Key::Delete | Key::Home | Key::End | Key::PageUp | Key::PageDown => true,
                Key::Space | Key::M | Key::N if m.command => m.shift,
                _ => !m.command && !(key.name().len() > 1 && key.name().starts_with('F')),
            },
            _ => false,
        };
        let events: Vec<Event> = ctx.input_mut(|i| {
            let (mine, rest) = std::mem::take(&mut i.events).into_iter().partition(mine);
            i.events = rest;
            mine
        });
        // Undo/redo act on the whole edit, so finish it first.
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key { key, pressed: true, modifiers: m, .. } if matches!(key, Key::Z | Key::Y) && m.command || *key == Key::Backspace && m.alt))) {
            return self.end_text_edit();
        }
        // The sign that came as text with a key already dealt with.
        let mut came = "";
        for e in events {
            let Some(ed) = &self.text_edit else { return };
            let Some(l) = self.text_layout(ed.id) else { return };
            let (r, caret, n) = (ed.range(), ed.caret, l.carets.len() - 1);
            match e {
                Event::Text(s) if s.is_empty() || s == came => came = "",
                Event::Text(s) => {
                    match self.text_edit.as_mut().and_then(|ed| ed.next.take()) {
                        Some(style) => self.replace_runs(r, &[TextSpan { text: s.clone(), ..style }]),
                        None => self.replace_chars(r, &s),
                    }
                    self.quick_correct_after(&s);
                }
                Event::Paste(s) if !s.is_empty() => {
                    let mut runs = self.clip.styled(&s.replace("\r\n", "\n"));
                    let k = l.transform.determinant().abs().sqrt().max(1e-9);
                    runs.iter_mut().for_each(|s| (s.size, s.shift) = (s.size.map(|v| v / k), s.shift / k));
                    self.replace_runs(r, &runs);
                }
                Event::Copy | Event::Cut => {
                    if let Some(mut sel) = self.selected_runs() {
                        let k = l.transform.determinant().abs().sqrt().max(1e-9);
                        sel.iter_mut().for_each(|s| (s.size, s.shift) = (s.size.map(|v| v * k), s.shift * k));
                        let Some(Geometry::Text { font, size, .. }) = self.engine.doc.find_deep(ed.id).map(|f| &f.0.geometry) else { return };
                        let (font, size) = (font.clone(), size * k);
                        self.clip.copy_words(ctx, sel, &font, size);
                        if matches!(e, Event::Cut) {
                            self.replace_chars(r, "");
                        }
                    }
                }
                Event::Key { key, pressed: true, modifiers, .. } => {
                    let chars: Vec<char> = text::plain(&l.runs).chars().collect();
                    let word = modifiers.command || mac && modifiers.alt;
                    let sign = match key {
                        Key::Minus if modifiers.alt && modifiers.shift => ("\u{2014}", "_"),
                        Key::Minus if modifiers.alt => ("\u{2013}", "-"),
                        Key::Space if word => ("\u{A0}", ""),
                        Key::M if word => ("\u{2003}", ""),
                        Key::N if word => ("\u{2002}", ""),
                        _ => ("", ""),
                    };
                    if !sign.0.is_empty() {
                        came = sign.1;
                        self.replace_chars(r, sign.0);
                        continue;
                    }
                    let to = match key {
                        Key::Escape => return self.end_text_edit(),
                        Key::Backspace => {
                            let from = if word { word_left(&chars, caret) } else { caret.saturating_sub(1) };
                            self.replace_chars(if r.is_empty() { from..caret } else { r }, "");
                            continue;
                        }
                        Key::Delete => {
                            let to = if word { word_right(&chars, caret) } else { (caret + 1).min(n) };
                            self.replace_chars(if r.is_empty() { caret..to } else { r }, "");
                            continue;
                        }
                        Key::Enter => {
                            self.replace_chars(r, "\n");
                            continue;
                        }
                        Key::Tab => {
                            self.replace_chars(r, "\t");
                            continue;
                        }
                        Key::A if modifiers.command => {
                            let ed = self.text_edit.as_mut().unwrap();
                            (ed.anchor, ed.caret) = (0, n);
                            continue;
                        }
                        Key::B | Key::I | Key::U if modifiers.command => {
                            self.toggle_style(key);
                            continue;
                        }
                        Key::L | Key::E | Key::R | Key::J if modifiers.command => {
                            self.align_text(match key {
                                Key::L => text::Align::Left,
                                Key::E => text::Align::Center,
                                Key::R => text::Align::Right,
                                _ => text::Align::Justify,
                            });
                            continue;
                        }
                        Key::PageUp => 0,
                        Key::PageDown => n,
                        Key::Home if word => 0,
                        Key::End if word => n,
                        // To the start of the paragraph, or of the one before; of the next one.
                        Key::ArrowUp if word => chars[..caret.saturating_sub(1)].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1),
                        Key::ArrowDown if word => chars[caret..].iter().position(|c| *c == '\n').map_or(n, |i| caret + i + 1),
                        Key::ArrowLeft if word => word_left(&chars, caret),
                        Key::ArrowRight if word => word_right(&chars, caret),
                        Key::ArrowLeft if !modifiers.shift && !r.is_empty() => r.start,
                        Key::ArrowRight if !modifiers.shift && !r.is_empty() => r.end,
                        Key::ArrowLeft => caret.saturating_sub(1),
                        Key::ArrowRight => (caret + 1).min(n),
                        Key::Home | Key::End => {
                            let line = l.carets[caret].1;
                            let mut on = (0..=n).filter(|&i| l.carets[i].1 == line);
                            if key == Key::Home { on.next() } else { on.last() }.unwrap_or(caret)
                        }
                        Key::ArrowUp | Key::ArrowDown => {
                            let (x, line) = l.carets[caret];
                            match (key, line) {
                                (Key::ArrowUp, 0) => 0,
                                (Key::ArrowUp, _) => l.index_on_line(line - 1, x),
                                _ if line == l.carets[n].1 => n,
                                _ => l.index_on_line(line + 1, x),
                            }
                        }
                        _ => continue,
                    };
                    let ed = self.text_edit.as_mut().unwrap();
                    (ed.caret, ed.next) = (to, None);
                    if !modifiers.shift {
                        ed.anchor = to;
                    }
                }
                _ => {}
            }
        }
    }

    /// Mouse on the canvas while typing: click or drag inside the text moves
    /// the caret or selects; a press outside finishes the edit. True = handled.
    pub fn text_mouse(&mut self, ui: &egui::Ui, resp: &egui::Response, p: Point, shift: bool) -> bool {
        let Some(ed) = &self.text_edit else { return false };
        let Some(l) = self.text_layout(ed.id) else { return false };
        let q = l.transform.inverse() * p;
        let (pressed, down, double) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.button_double_clicked(egui::PointerButton::Primary)));
        if double && resp.hovered() && l.contains(q) {
            // Double-click selects the word.
            let chars: Vec<char> = text::plain(&l.runs).chars().collect();
            let at = l.index_at(q);
            let ed = self.text_edit.as_mut().unwrap();
            (ed.anchor, ed.caret) = word_around(&chars, at);
            self.drag = Drag::None;
            return true;
        }
        if pressed && resp.hovered() {
            if !l.contains(q) {
                self.end_text_edit();
                return false;
            }
            let ed = self.text_edit.as_mut().unwrap();
            (ed.caret, ed.next) = (l.index_at(q), None);
            if !shift {
                ed.anchor = ed.caret;
            }
            self.drag = Drag::TextSelect;
            return true;
        }
        if self.drag_is_text() {
            if down {
                self.text_edit.as_mut().unwrap().caret = l.index_at(q);
            } else {
                self.drag = Drag::None;
            }
            return true;
        }
        false
    }

    /// Selection highlight and caret.
    pub fn draw_text_edit(&self, painter: &egui::Painter, view: Affine) {
        let Some(ed) = &self.text_edit else { return };
        let Some(l) = self.text_layout(ed.id) else { return };
        let to = |q: Point| pos(view * (l.transform * q));
        let r = ed.range();
        for i in r.clone() {
            let (a, b) = (l.caret_line(i), l.caret_line(i + 1));
            if l.carets[i].1 == l.carets[i + 1].1 {
                let quad = vec![to(a.0), to(b.0), to(b.1), to(a.1)];
                painter.add(egui::Shape::convex_polygon(quad, Color32::from_rgba_unmultiplied(0, 120, 215, 80), egui::Stroke::NONE));
            }
        }
        // The caret blinks (on half a second, off half a second) while nothing is selected.
        let ctx = painter.ctx();
        let on = !r.is_empty() || (ctx.input(|i| i.time) * 2.0).floor() as i64 % 2 == 0;
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        if on {
            let (top, bottom) = l.caret_line(ed.caret);
            painter.line_segment([to(top), to(bottom)], egui::Stroke::new(1.5, if r.is_empty() { Color32::BLACK } else { ACCENT }));
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The start of the word before `i` (skipping spaces first).
fn word_left(chars: &[char], i: usize) -> usize {
    let mut k = i.min(chars.len());
    while k > 0 && !is_word(chars[k - 1]) {
        k -= 1;
    }
    while k > 0 && is_word(chars[k - 1]) {
        k -= 1;
    }
    k
}

/// The end of the word after `i` (skipping spaces first).
fn word_right(chars: &[char], i: usize) -> usize {
    let mut k = i.min(chars.len());
    while k < chars.len() && !is_word(chars[k]) {
        k += 1;
    }
    while k < chars.len() && is_word(chars[k]) {
        k += 1;
    }
    k
}

/// (start, end) of the word at `i`, or of the single character there.
fn word_around(chars: &[char], i: usize) -> (usize, usize) {
    let i = i.min(chars.len());
    let inside = |k: usize| k < chars.len() && is_word(chars[k]);
    if !inside(i) && !(i > 0 && inside(i - 1)) {
        return (i, (i + 1).min(chars.len()));
    }
    let (mut a, mut b) = (i, i);
    while a > 0 && is_word(chars[a - 1]) {
        a -= 1;
    }
    while b < chars.len() && is_word(chars[b]) {
        b += 1;
    }
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_keys(app: &mut App, events: Vec<Event>) {
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput { events, ..Default::default() });
        app.text_keys(&ctx);
        ctx.end_pass().textures_delta.clear();
    }

    fn key(key: Key, modifiers: egui::Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn the_text(app: &App) -> (String, Vec<TextSpan>) {
        match &app.engine.doc.find(app.sel[0]).unwrap().geometry {
            Geometry::Text { text, spans, .. } => (text.clone(), spans.clone()),
            _ => unreachable!(),
        }
    }

    #[test]
    fn typing_on_the_canvas_edits_text_as_one_undo_step() {
        let mut app = App::default();
        app.tool = crate::canvas::Tool::Text;
        app.text_click(Point::new(100.0, 100.0));
        assert!(app.text_edit.is_some());
        let none = egui::Modifiers::NONE;
        type_keys(&mut app, vec![Event::Text("CO2".into()), key(Key::Enter, none), Event::Text("x".into()), key(Key::Backspace, none)]);
        assert_eq!(the_text(&app).0, "CO2\n");
        type_keys(&mut app, vec![key(Key::Backspace, none), key(Key::ArrowLeft, egui::Modifiers::SHIFT)]);
        // "2" is selected; subscript it.
        assert_eq!(app.text_edit.as_ref().unwrap().range(), 2..3);
        assert!(app.restyle_selection(|s| s.script = text::Script::Sub));
        let (t, spans) = the_text(&app);
        assert_eq!(t, "CO2");
        assert_eq!(spans.iter().map(|s| (s.text.as_str(), s.script)).collect::<Vec<_>>(), [("CO", text::Script::Normal), ("2", text::Script::Sub)]);
        // Shortcut keys type instead of acting: Delete removes a character, not the object.
        type_keys(&mut app, vec![key(Key::Home, none), key(Key::Delete, none), Event::Text("Y".into())]);
        assert_eq!(the_text(&app).0, "YO2");
        // Adding the text and all the typing is a single undo step.
        app.end_text_edit();
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.shapes().count(), 0);
    }

    #[test]
    fn word_moves_and_deletes() {
        let chars: Vec<char> = "Fe-Ni metal, kamacite".chars().collect();
        assert_eq!(word_left(&chars, 12), 6);
        assert_eq!(word_right(&chars, 6), 11);
        assert_eq!(word_around(&chars, 8), (6, 11));
        let mut app = App::default();
        app.tool = crate::canvas::Tool::Text;
        app.text_click(Point::new(100.0, 100.0));
        let ctrl = egui::Modifiers::COMMAND;
        type_keys(&mut app, vec![Event::Text("taenite and kamacite".into()), key(Key::Backspace, ctrl)]);
        assert_eq!(the_text(&app).0, "taenite and ");
        type_keys(&mut app, vec![key(Key::ArrowLeft, ctrl), key(Key::ArrowLeft, ctrl | egui::Modifiers::SHIFT)]);
        assert_eq!(app.text_edit.as_ref().unwrap().range(), 0..8);
    }

    #[test]
    fn styles_places_and_signs_by_key() {
        let (none, ctrl, shift, alt) = (egui::Modifiers::NONE, egui::Modifiers::COMMAND, egui::Modifiers::SHIFT, egui::Modifiers::ALT);
        let mut app = App::default();
        app.tool = crate::canvas::Tool::Text;
        app.text_click(Point::new(100.0, 100.0));
        let words = |t: &str| Event::Text(t.into());
        // Italics for what is typed next, then off again.
        type_keys(&mut app, vec![key(Key::I, ctrl), words("fO2"), key(Key::I, ctrl), words(" of melt"), key(Key::Enter, none), words("two")]);
        let (t, spans) = the_text(&app);
        assert_eq!((t.as_str(), spans[0].text.as_str(), spans[0].italic, spans[1].italic), ("fO2 of melt\ntwo", "fO2", true, false));
        // The start and the end of the whole text, and of paragraphs.
        let caret = |app: &App| app.text_edit.as_ref().unwrap().caret;
        for (k, want) in [(Key::Home, 0), (Key::ArrowDown, 12), (Key::End, 15), (Key::ArrowUp, 12), (Key::ArrowUp, 0)] {
            type_keys(&mut app, vec![key(k, ctrl)]);
            assert_eq!(caret(&app), want, "{k:?}");
        }
        // Bold for what is picked; its paragraph centred, then the whole text.
        type_keys(&mut app, vec![key(Key::ArrowRight, shift), key(Key::B, ctrl), key(Key::E, ctrl)]);
        let s = &the_text(&app).1[0];
        assert_eq!((s.text.as_str(), s.bold, s.italic, s.align), ("f", true, true, Some(text::Align::Center)));
        assert!(!the_text(&app).1[1].bold);
        type_keys(&mut app, vec![key(Key::A, ctrl), key(Key::R, ctrl)]);
        assert!(matches!(&app.engine.doc.find(app.sel[0]).unwrap().geometry, Geometry::Text { spans, align: text::Align::Right, .. } if spans.iter().all(|s| s.align.is_none())));
        // Alt+- is an en dash (and not a hyphen as well), Ctrl+Shift+Space a space that does not break.
        if cfg!(not(target_os = "macos")) {
            type_keys(&mut app, vec![key(Key::End, ctrl), key(Key::Minus, alt), words("-"), words("-"), key(Key::Space, ctrl | shift), words("x")]);
            assert!(the_text(&app).0.ends_with("two\u{2013}-\u{A0}x"), "{:?}", the_text(&app).0);
        }
    }

    #[test]
    fn copied_words_keep_their_style() {
        let ctrl = egui::Modifiers::COMMAND;
        let mut app = App::default();
        app.tool = crate::canvas::Tool::Text;
        app.text_click(Point::new(100.0, 100.0));
        type_keys(&mut app, vec![Event::Text("SiO2".into()), key(Key::ArrowLeft, egui::Modifiers::SHIFT)]);
        app.restyle_selection(|s| (s.script, s.size) = (text::Script::Sub, Some(30.0)));
        type_keys(&mut app, vec![key(Key::A, ctrl), Event::Copy]);
        app.end_text_edit();
        app.text_click(Point::new(300.0, 300.0));
        type_keys(&mut app, vec![Event::Text("pure ".into()), Event::Paste("SiO2".into())]);
        let (t, spans) = the_text(&app);
        assert_eq!((t.as_str(), spans.last().map(|s| (s.text.as_str(), s.script, s.size))), ("pure SiO2", Some(("2", text::Script::Sub, Some(30.0)))));
        // Other words that came to the clipboard since are plain.
        type_keys(&mut app, vec![Event::Paste(" glass".into())]);
        assert_eq!(the_text(&app).0, "pure SiO2 glass");
    }

    #[test]
    fn typing_into_text_inside_a_group() {
        let mut app = App::default();
        let mut t = curvexa_core::Shape::new(Geometry::Text { text: "Olivine".into(), font: "Arial".into(), size: 20.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() }, Affine::translate((10.0, 30.0)));
        t.fill = curvexa_core::Fill::Solid(curvexa_core::Color::BLACK);
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: t })[0];
        let mut dot = curvexa_core::Shape::new(Geometry::Ellipse { rx: 5.0, ry: 5.0 }, Affine::translate((100.0, 100.0)));
        dot.fill = curvexa_core::Fill::Solid(curvexa_core::Color::BLACK);
        let other = app.apply(Command::AddShape { page: 0, layer: 0, shape: dot })[0];
        let group = app.apply(Command::Group { ids: vec![id, other] })[0];
        app.apply(Command::Transform { id: group, by: Affine::translate((50.0, 0.0)) });
        // Double-click lands on the text inside the moved group.
        app.tool = crate::canvas::Tool::Pick;
        let hit = app.text_at(Point::new(70.0, 25.0), 1.0).expect("text in the group");
        assert_eq!(hit, id);
        app.begin_text_edit(hit, None, false);
        assert_eq!(app.sel, vec![group], "the group stays selected");
        type_keys(&mut app, vec![Event::Text("Wadsleyite".into())]);
        app.check_text_edit();
        assert!(app.text_edit.is_some());
        let (s, _, _) = app.engine.doc.find_deep(id).unwrap();
        assert!(matches!(&s.geometry, Geometry::Text { text, .. } if text == "Wadsleyite"));
    }

    #[test]
    fn text_left_empty_is_removed() {
        let mut app = App::default();
        app.tool = crate::canvas::Tool::Text;
        app.text_click(Point::new(50.0, 50.0));
        type_keys(&mut app, vec![key(Key::Escape, egui::Modifiers::NONE)]);
        assert!(app.text_edit.is_none());
        assert_eq!(app.engine.doc.shapes().count(), 0);
    }

    #[test]
    fn quick_correct_while_typing() {
        let mut app = App::default();
        app.tool = crate::canvas::Tool::Text;
        app.text_click(Point::new(100.0, 100.0));
        type_keys(&mut app, vec![Event::Text("I saw teh".into()), Event::Text(" ".into()), Event::Text("moon.".into()), Event::Text(" ".into()), Event::Text("it".into()), Event::Text(" ".into())]);
        assert_eq!(the_text(&app).0, "I saw the moon. It ");
        assert_eq!(app.text_edit.as_ref().unwrap().caret, 19, "the caret stays at the end");
        app.text_tools.quick = false;
        type_keys(&mut app, vec![Event::Text("teh".into()), Event::Text(" ".into())]);
        assert!(the_text(&app).0.ends_with("teh "));
    }

    #[test]
    fn nonprinting_marks_for_spaces_tabs_and_paragraphs() {
        let mut app = App::default();
        let s = curvexa_core::Shape::new(Geometry::Text { text: "a b\tc\nd".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() }, Affine::translate((50.0, 50.0)));
        app.apply(curvexa_core::Command::AddShape { page: 0, layer: 0, shape: s });
        let marks: String = app.nonprinting_marks().iter().map(|m| m.1).collect();
        assert_eq!(marks, "·→¶¶");
    }
}
