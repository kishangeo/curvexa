//! Text tools: Paragraph Formatting (spacing, lists, indents, OpenType features),
//! Insert Character (every glyph of a font), QuickCorrect settings, and Fit
//! Text to Path.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use curvexa_core::edit::QUICK_CORRECT;
use curvexa_core::text::{List, Para};
use curvexa_core::{Command, Geometry, ShapeId};
use eframe::egui::{self};
use crate::ui_style::DragValue;
use std::collections::HashMap;

/// OpenType features offered, with their tags.
const FEATURES: [(&str, &str); 10] = [
    ("Standard ligatures", "liga"),
    ("Discretionary ligatures", "dlig"),
    ("Small capitals", "smcp"),
    ("Old-style figures", "onum"),
    ("Lining figures", "lnum"),
    ("Tabular figures", "tnum"),
    ("Fractions", "frac"),
    ("Superscript", "sups"),
    ("Swash", "swsh"),
    ("Stylistic set 1", "ss01"),
];

pub struct TextTools {
    pub quick: bool,
    pub rules: Vec<(String, String)>,
    pub para_window: bool,
    pub quick_window: bool,
    /// Fit Text to Path: how far along the path the text starts (points).
    pub path_offset: f64,
    /// Fonts Used window: open, and the installed families (read once).
    pub fonts_window: bool,
    installed: Option<Vec<String>>,
    /// The replacement picked for each font.
    replace: HashMap<String, String>,
    /// Insert Character: font, filter, page of glyphs, their pictures.
    pub glyphs: Option<(String, String, usize, HashMap<char, Option<egui::TextureHandle>>)>,
}

impl Default for TextTools {
    fn default() -> Self {
        TextTools { quick: true, rules: QUICK_CORRECT.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), para_window: false, quick_window: false, path_offset: 0.0, fonts_window: false, installed: None, replace: HashMap::new(), glyphs: None }
    }
}

/// The bullets and numbers offered: name, numbering (see [`List`]), bullet.
const LISTS: [(&str, u8, &str); 9] = [
    ("Bullets \u{2022}", 0, "\u{2022}"),
    ("Dashes \u{2013}", 0, "\u{2013}"),
    ("Squares \u{25AA}", 0, "\u{25AA}"),
    ("Circles \u{25CB}", 0, "\u{25CB}"),
    ("1. 2. 3.", 1, ""),
    ("a. b. c.", 4, ""),
    ("A. B. C.", 5, ""),
    ("i. ii. iii.", 2, ""),
    ("I. II. III.", 3, ""),
];

/// Bullets and numbers, in rows of the Paragraph Formatting window's grid.
fn list_rows(ui: &mut egui::Ui, p: &mut Para, size: f64, mm: f64) {
    ui.label("List");
    let is = |l: &List, (_, numbers, bullet): (&str, u8, &str)| l.numbers == numbers && (numbers > 0 || (l.bullet == bullet && l.font.is_empty()));
    let now = p.list.as_ref().map_or("None", |l| LISTS.iter().find(|&&k| is(l, k)).map_or("Own bullet", |k| k.0));
    egui::ComboBox::from_id_salt("list").selected_text(now).height(300.0).show_ui(ui, |ui| {
        if ui.selectable_label(p.list.is_none(), "None").clicked() {
            p.list = None;
        }
        for k in LISTS {
            if ui.selectable_label(p.list.as_ref().is_some_and(|l| is(l, k)), k.0).clicked() {
                let old = p.list.take().unwrap_or(List { indent: 1.5 * size, ..Default::default() });
                p.list = Some(List { numbers: k.1, bullet: k.2.into(), font: String::new(), scale: 1.0, ..old });
            }
        }
    });
    ui.end_row();
    let Some(l) = &mut p.list else { return };
    if l.numbers == 0 {
        ui.label("Bullet");
        ui.add(egui::TextEdit::singleline(&mut l.bullet).desired_width(40.0)).on_hover_text("Any character of the text's font");
    } else {
        ui.label("Start at, and after it");
        ui.horizontal(|ui| {
            ui.add(DragValue::new(&mut l.start).range(1..=9999));
            ui.add(egui::TextEdit::singleline(&mut l.suffix).desired_width(30.0)).on_hover_text("Written after the number");
        });
    }
    ui.end_row();
    ui.label("Text stands in by");
    let mut m = l.indent / mm;
    if ui.add(DragValue::new(&mut m).range(0.0..=100.0).speed(0.1).suffix(" mm")).changed() {
        l.indent = m * mm;
    }
    ui.end_row();
}

impl App {
    fn selected_texts(&self) -> Vec<(ShapeId, Para, f64)> {
        let doc = &self.engine.doc;
        self.sel.iter().filter_map(|&id| match &doc.find(id)?.geometry {
            Geometry::Text { para, size, .. } => Some((id, para.clone(), *size)),
            _ => None,
        }).collect()
    }

    /// Changes the geometry of the selected texts where `f` gives a new one.
    fn each_text(&mut self, f: impl Fn(&Geometry) -> Option<Geometry>) {
        let doc = &self.engine.doc;
        let cmds: Vec<_> = self.sel.iter().filter_map(|&id| Some(Command::SetGeometry { id, geometry: f(&doc.find(id)?.geometry)? })).collect();
        if cmds.is_empty() {
            self.status = "Select text objects first".into();
        } else {
            self.apply(Command::Batch(cmds));
        }
    }

    /// Artistic text to paragraph text and back.
    pub fn convert_text(&mut self) {
        self.each_text(curvexa_core::edit::convert_text);
    }

    /// Bullets for the selected texts; off when all have a list.
    pub fn toggle_bullets(&mut self) {
        let on = self.selected_texts().iter().any(|t| t.1.list.is_none());
        self.each_text(|g| {
            let mut g = g.clone();
            let Geometry::Text { para, size, .. } = &mut g else { return None };
            para.list = on.then(|| List { indent: 1.5 * *size, ..Default::default() });
            Some(g)
        });
    }

    pub fn insert_character_window(&mut self) {
        self.text_tools.glyphs = Some((self.font.clone(), String::new(), 0, HashMap::new()));
    }

    pub fn text_menu_more(&mut self, ui: &mut egui::Ui) {
        if ui.button(&*crate::ui_style::keys("Paragraph Formatting...  Ctrl+T")).on_hover_text("Line, paragraph, character and word spacing, bullets and numbers, indents, OpenType features").clicked() {
            self.text_tools.para_window = true;
        }
        if ui.button(&*crate::ui_style::keys("Insert Character...  Ctrl+F11")).on_hover_text("Every character the font has").clicked() {
            self.insert_character_window();
        }
        if ui.button("QuickCorrect...").clicked() {
            self.text_tools.quick_window = true;
        }
        let texts: Vec<(curvexa_core::ShapeId, curvexa_core::Geometry)> = self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).filter(|s| matches!(s.geometry, curvexa_core::Geometry::Text { .. })).map(|s| (s.id, s.geometry.clone())).collect();
        if ui.add_enabled(!texts.is_empty(), egui::Button::new(&*crate::ui_style::keys("Convert Text (artistic ⇄ paragraph)  Ctrl+F8"))).on_hover_text("Artistic text to paragraph text (in a frame as wide as the text), or paragraph text to artistic text").clicked() {
            self.convert_text();
        }
        if ui.add_enabled(!texts.is_empty(), egui::Button::new("Fit Text to Frame")).on_hover_text("Paragraph text sized to fill its frame's height (set the height in Paragraph Formatting)").clicked() {
            let cmds: Vec<curvexa_core::Command> = texts.iter().filter_map(|(id, g)| Some(curvexa_core::Command::SetGeometry { id: *id, geometry: curvexa_core::edit::fit_text_to_frame(g)? })).collect();
            if cmds.is_empty() {
                self.status = "Fit Text to Frame needs paragraph text with a frame height".into();
            }
            self.apply(curvexa_core::Command::Batch(cmds));
        }
        if ui.add_enabled(!texts.is_empty(), egui::Button::new("Insert Placeholder Text")).on_hover_text("Fills the selected paragraph text with lorem ipsum, to judge a layout before the words exist").clicked() {
            let cmds: Vec<curvexa_core::Command> = texts
                .iter()
                .filter_map(|(id, g)| {
                    let mut geometry = g.clone();
                    let curvexa_core::Geometry::Text { text, spans, wrap: Some(_), .. } = &mut geometry else { return None };
                    (*text, *spans) = (PLACEHOLDER.into(), vec![]);
                    Some(curvexa_core::Command::SetGeometry { id: *id, geometry })
                })
                .collect();
            if cmds.is_empty() {
                self.status = "Insert Placeholder Text needs paragraph text (Text > Convert Text makes it)".into();
            }
            self.apply(curvexa_core::Command::Batch(cmds));
        }


        if ui.add_enabled(!texts.is_empty(), egui::Button::new("Align to Baseline Grid")).on_hover_text("First baselines onto the baseline grid, lines a whole number of grid steps apart (the grid's spacing when it is shown, else 14 pt)").clicked() {
            let g = self.view.baseline.unwrap_or(14.0);
            let doc = &self.engine.doc;
            let cmds: Vec<curvexa_core::Command> = texts
                .iter()
                .filter_map(|(id, _)| {
                    let s = doc.find(*id)?;
                    let (geometry, t) = curvexa_core::edit::align_to_baseline_grid(s, g)?;
                    Some([curvexa_core::Command::SetGeometry { id: *id, geometry }, curvexa_core::Command::Transform { id: *id, by: t * s.transform.inverse() }])
                })
                .flatten()
                .collect();
            self.apply(curvexa_core::Command::Batch(cmds));
        }
        if ui.add_enabled(!texts.is_empty(), egui::Button::new("Encode...")).on_hover_text("Text that came in with the wrong characters (Ã© for é ...) read again in the code page it was written in").clicked() {
            self.extras.encode = Some(0);
        }
        if ui.button("Thesaurus...").on_hover_text("Synonyms, similar words, opposites and rhymes (looked up online when you click Look Up)").clicked() {
            self.open_thesaurus();
        }
        if ui.button("Fonts Used...").on_hover_text("The fonts this drawing's text uses, which are missing, and replacing one with another").clicked() {
            self.text_tools.fonts_window = true;
        }
        ui.separator();
        self.link_menu(ui);
        ui.separator();
        let doc = &self.engine.doc;
        let text = self.sel.iter().copied().find(|&id| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Text { .. })));
        let path = self.sel.iter().copied().find(|&id| Some(id) != text && doc.find(id).is_some());
        let fitted = text.filter(|t| doc.text_paths.iter().any(|l| l.0 == *t));
        ui.horizontal(|ui| {
            if ui.add_enabled(text.is_some() && path.is_some() && self.sel.len() == 2, egui::Button::new("Fit Text to Path")).on_hover_text("Select a text and the object whose outline it should follow").clicked() {
                self.apply(Command::FitTextToPath { text: text.unwrap(), path, offset: self.text_tools.path_offset });
            }
            ui.label("from");
            let changed = ui.add(DragValue::new(&mut self.text_tools.path_offset).speed(0.5).suffix(" pt")).on_hover_text("How far along the path the text starts").changed();
            if changed {
                if let (Some(t), Some(l)) = (fitted, fitted.and_then(|t| self.engine.doc.text_paths.iter().find(|l| l.0 == t).copied())) {
                    let cmd = Command::FitTextToPath { text: t, path: Some(l.1), offset: self.text_tools.path_offset };
                    let _ = if self.engine.history().0.last().is_some_and(|l| l == "Fit text to path") { self.engine.amend(cmd) } else { self.engine.apply(cmd) };
                }
            }
        });
        if ui.add_enabled(fitted.is_some(), egui::Button::new("Straighten Text")).clicked() {
            self.apply(Command::FitTextToPath { text: fitted.unwrap(), path: None, offset: 0.0 });
        }
        for (label, tip, across) in [("Mirror Text ↔", "Text on a path runs back from the path's end, mirrored", true), ("Mirror Text ↕", "Text on a path hangs on the other side of the path", false)] {
            if ui.add_enabled(fitted.is_some(), egui::Button::new(label)).on_hover_text(tip).clicked() {
                if let Some(mut geometry) = fitted.and_then(|t| self.engine.doc.find(t)).map(|s| s.geometry.clone()) {
                    if let Geometry::Text { para, .. } = &mut geometry {
                        if across { para.path_mirror_h ^= true } else { para.path_mirror_v ^= true }
                    }
                    self.apply(Command::SetGeometry { id: fitted.unwrap(), geometry });
                }
            }
        }
    }


    /// Linked text frames: link two, flow on into a new frame, or unlink.
    fn link_menu(&mut self, ui: &mut egui::Ui) {
        let doc = &self.engine.doc;
        let frames: Vec<ShapeId> = self.sel.iter().copied().filter(|&id| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Text { wrap: Some(_), .. }))).collect();
        let froms: Vec<ShapeId> = doc.text_links.iter().filter(|l| frames.contains(&l.0) || frames.contains(&l.1)).map(|l| l.0).collect();
        if ui.add_enabled(frames.len() == 2, egui::Button::new("Link Text Frames")).on_hover_text("Text that doesn't fit the first frame you selected flows on into the second (drag a frame's lower handle to set its height)").clicked() {
            self.apply(Command::LinkTextFrames { from: frames[0], to: Some(frames[1]) });
        }
        if ui.add_enabled(frames.len() == 1, egui::Button::new("Flow into New Frame")).on_hover_text("A frame of the same size beside this one (or on the next page) takes the text that doesn't fit").clicked() {
            self.flow_into_new_frame(frames[0]);
        }
        if ui.add_enabled(!froms.is_empty(), egui::Button::new("Unlink Text Frames")).on_hover_text("Each frame keeps the text it shows now").clicked() {
            self.apply(Command::Batch(froms.into_iter().map(|from| Command::LinkTextFrames { from, to: None }).collect()));
        }
    }

    pub fn flow_into_new_frame(&mut self, from: ShapeId) {
        let doc = &self.engine.doc;
        let (Some(s), Some((page, layer))) = (doc.find(from), self.locate(from)) else { return };
        let Geometry::Text { font, size, align, wrap: Some(w), para, .. } = &s.geometry else { return };
        let lh = para.line_height(*size);
        let h = if para.frame_height > 0.0 { para.frame_height } else { 10.0 * lh };
        let mut new_para = Para { frame_height: h, max_lines: 0, wrap_around: vec![], on_path: None, ..para.clone() };
        new_para.frame_width = 0.0;
        let had_height = para.frame_height > 0.0;
        let mut shape = s.clone();
        shape.geometry = Geometry::Text { text: String::new(), font: font.clone(), size: *size, spans: vec![], align: *align, wrap: Some(*w), para: new_para };
        // Beside it if that fits on the page, else at the same place on the next page.
        let gap = 5.0 * MM;
        let pg = &doc.pages[page];
        let b = s.bbox();
        let (page, layer, by) = if b.x1 + gap + w <= pg.width { (page, layer, kurbo::Affine::translate((w + gap, 0.0))) } else if page + 1 < doc.pages.len() { (page + 1, 0, kurbo::Affine::IDENTITY) } else { (page, layer, kurbo::Affine::translate((0.0, (h + gap).max(b.height() + gap)))) };
        shape.transform = by * shape.transform;
        let made = self.apply(Command::AddShape { page, layer, shape });
        if let Some(&to) = made.first() {
            let mut cmds = vec![];
            // The source needs a height to overflow.
            if !had_height {
                if let Some(Geometry::Text { text, font, size, spans, align, wrap, para }) = self.engine.doc.find(from).map(|s| s.geometry.clone()) {
                    cmds.push(Command::SetGeometry { id: from, geometry: Geometry::Text { text, font, size, spans, align, wrap, para: Para { frame_height: h, ..para } } });
                }
            }
            cmds.push(Command::LinkTextFrames { from, to: Some(to) });
            self.apply(Command::Batch(cmds));
            self.sel = vec![to];
        }
    }

    fn fonts_used_window(&mut self, ctx: &egui::Context) {
        if !self.text_tools.fonts_window {
            return;
        }
        let mut open = true;
        let installed = self.text_tools.installed.get_or_insert_with(curvexa_core::text::families).clone();
        let used = curvexa_core::edit::fonts_used(&self.engine.doc);
        let mut swap = None;
        crate::ui_style::window("Fonts Used").open(&mut open).resizable(false).show(ctx, |ui| {
            if used.is_empty() {
                ui.weak("No text in this drawing.");
            }
            egui::Grid::new("fonts_used").striped(true).show(ui, |ui| {
                for (font, n) in &used {
                    let here = installed.iter().any(|f| f.eq_ignore_ascii_case(font));
                    ui.label(font);
                    ui.weak(format!("{n} object{}", if *n == 1 { "" } else { "s" }));
                    if here {
                        ui.label("installed");
                    } else {
                        ui.colored_label(egui::Color32::from_rgb(200, 60, 0), "missing: shown in a substitute");
                    }
                    let pick = self.text_tools.replace.entry(font.clone()).or_insert_with(|| "Arial".into());
                    egui::ComboBox::from_id_salt(("swap", font)).selected_text(pick.as_str()).height(300.0).show_ui(ui, |ui| {
                        for f in &installed {
                            ui.selectable_value(pick, f.clone(), f);
                        }
                    });
                    if ui.button("Replace").on_hover_text("Every text in this font takes the chosen one").clicked() {
                        swap = Some((font.clone(), pick.clone()));
                    }
                    ui.end_row();
                }
            });
        });
        if let Some((from, to)) = swap {
            let cmds = curvexa_core::edit::replace_font(&self.engine.doc, &from, &to);
            self.apply(Command::Batch(cmds));
        }
        self.text_tools.fonts_window = open;
    }

    pub fn text_windows(&mut self, ctx: &egui::Context) {
        self.para_window(ctx);
        self.glyph_window(ctx);
        self.quick_window(ctx);
        self.fonts_used_window(ctx);
    }

    fn para_window(&mut self, ctx: &egui::Context) {
        let mut open = self.text_tools.para_window;
        let texts = self.selected_texts();
        let mut new: Option<Para> = None;
        // While typing: of the paragraphs picked, or the one the caret is in.
        let some = self.some_paragraphs();
        let own = if some { self.paragraph_apart() } else { None };
        crate::ui_style::window("Paragraph Formatting").open(&mut open).resizable(false).show(ctx, |ui| {
            let Some((id, first, size)) = texts.first() else {
                ui.weak("Select text objects.");
                return;
            };
            // A millimetre in the text's own space: scaled text shows its lengths as on the page.
            let unit = MM / self.engine.doc.find(*id).map_or(1.0, |s| s.transform.determinant().abs().sqrt().max(1e-9));
            let mut p = first.clone();
            if let Some(own) = own {
                p.set_apart(own);
            }
            let shown = p.clone();
            let mut ls = if p.line_spacing > 0.0 { p.line_spacing * 100.0 } else { 120.0 };
            egui::Grid::new("para").show(ui, |ui| {
                ui.label("Line spacing");
                if ui.add(DragValue::new(&mut ls).range(50.0..=400.0).suffix(" % of size")).changed() {
                    p.line_spacing = ls / 100.0;
                }
                ui.end_row();
                let mm = |ui: &mut egui::Ui, label: &str, v: &mut f64| {
                    ui.label(label);
                    let mut m = *v / unit;
                    if ui.add(DragValue::new(&mut m).range(-50.0..=500.0).speed(0.1).suffix(" mm")).changed() {
                        *v = m * unit;
                    }
                    ui.end_row();
                };
                mm(ui, if some { "Space above the paragraph" } else { "Space between paragraphs" }, &mut p.space_after);
                mm(ui, "Character spacing", &mut p.char_spacing);
                mm(ui, "Word spacing", &mut p.word_spacing);
                ui.label("Narrowest space, justified");
                let mut least = if p.min_space > 0.0 { p.min_space * 100.0 } else { 100.0 };
                if ui.add(DragValue::new(&mut least).range(30.0..=100.0).suffix(" %")).on_hover_text("Justified lines may squeeze their spaces this far to fit another word; a paragraph's last line does").changed() {
                    p.min_space = if least < 100.0 { least / 100.0 } else { 0.0 };
                }
                ui.end_row();
                mm(ui, "Left indent", &mut p.indent_left);
                mm(ui, "First-line indent", &mut p.indent_first);
                mm(ui, "Right indent", &mut p.indent_right);
                list_rows(ui, &mut p, *size, unit);
                ui.label("Columns");
                let mut cols = p.columns.max(1);
                if ui.add(DragValue::new(&mut cols).range(1..=12)).on_hover_text("Paragraph text (with a wrap width) in columns").changed() {
                    p.columns = if cols > 1 { cols } else { 0 };
                }
                ui.end_row();
                mm(ui, "Gutter between columns", &mut p.gutter);
                mm(ui, "Frame height (0 = even columns)", &mut p.frame_height);
            });
            ui.separator();
            egui::CollapsingHeader::new("OpenType features").show(ui, |ui| {
                for (name, tag) in FEATURES {
                    // Ligatures are on unless turned off; the rest are off unless turned on.
                    let default_on = tag == "liga";
                    let mut on = if default_on { !p.features.iter().any(|f| f == &format!("-{tag}")) } else { p.features.iter().any(|f| f == tag) };
                    if ui.checkbox(&mut on, name).changed() {
                        p.features.retain(|f| f.trim_start_matches(['-', '+']) != tag);
                        if on != default_on {
                            p.features.push(if on { tag.to_string() } else { format!("-{tag}") });
                        }
                    }
                }
            })
            .header_response
            .on_hover_text("They show when the font has them");
            if p != shown {
                new = Some(p);
            }
        });
        if let Some(p) = &mut new && some && let Some((_, whole, _)) = texts.first() {
            let (old, set) = (own.unwrap_or(whole.apart()), p.apart());
            p.set_apart(whole.apart());
            if set != old {
                self.set_picked_apart(old, set, whole.apart());
                new = None;
            }
        }
        if let Some(p) = new {
            let doc = &self.engine.doc;
            let cmds = texts.iter().filter_map(|(id, ..)| match &doc.find(*id)?.geometry {
                Geometry::Text { text, font, size, spans, align, wrap, para } => Some(Command::SetGeometry { id: *id, geometry: Geometry::Text { text: text.clone(), font: font.clone(), size: *size,
                    // Paragraphs set apart follow what changed.
                    spans: spans.iter().map(|s| curvexa_core::text::TextSpan { apart: s.apart.map(|a| a.changed(para.apart(), p.apart())).filter(|a| *a != p.apart()), ..s.clone() }).collect(), align: *align, wrap: *wrap, para: p.clone() } }),
                _ => None,
            }).collect();
            // Dragging a value is one undo step.
            if ctx.input(|i| i.pointer.any_down()) { self.preview(Command::Batch(cmds)) } else { drop(self.apply(Command::Batch(cmds))) }
        }
        self.text_tools.para_window = open;
    }

    fn glyph_window(&mut self, ctx: &egui::Context) {
        let Some((mut font, mut filter, mut page, mut cache)) = self.text_tools.glyphs.take() else { return };
        let mut open = true;
        let mut insert: Option<char> = None;
        crate::ui_style::window("Insert Character").open(&mut open).default_size([460.0, 420.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Font");
                let before = font.clone();
                ui.add(egui::TextEdit::singleline(&mut font).desired_width(140.0));
                if font != before {
                    cache.clear();
                    page = 0;
                }
                ui.label("Code or name");
                ui.add(egui::TextEdit::singleline(&mut filter).desired_width(70.0)).on_hover_text("e.g. 00B0 for the degree sign, or a letter");
            });
            let all = curvexa_core::text::chars_in(&font);
            let f = filter.trim().to_uppercase();
            let shown: Vec<char> = all.into_iter().filter(|c| f.is_empty() || format!("{:04X}", *c as u32).contains(&f) || c.to_uppercase().to_string() == f).collect();
            let per = 120;
            let pages = shown.len().div_ceil(per).max(1);
            page = page.min(pages - 1);
            ui.horizontal(|ui| {
                if ui.add_enabled(page > 0, egui::Button::new("◀")).clicked() {
                    page -= 1;
                }
                ui.label(format!("{} characters, page {} of {pages}", shown.len(), page + 1));
                if ui.add_enabled(page + 1 < pages, egui::Button::new("▶")).clicked() {
                    page += 1;
                }
            });
            egui::Grid::new("glyphs").spacing([2.0, 2.0]).show(ui, |ui| {
                for (k, c) in shown.iter().skip(page * per).take(per).enumerate() {
                    let tex = cache.entry(*c).or_insert_with(|| crate::extras_ui::text_texture(ctx, &font, &c.to_string(), 22.0));
                    let resp = match tex {
                        Some(t) => ui.add(egui::Button::image(egui::Image::new((t.id(), t.size_vec2()))).min_size(egui::vec2(32.0, 34.0))),
                        None => ui.add(egui::Button::new(c.to_string()).min_size(egui::vec2(32.0, 34.0))),
                    };
                    if resp.on_hover_text(format!("U+{:04X}", *c as u32)).clicked() {
                        insert = Some(*c);
                    }
                    if k % 12 == 11 {
                        ui.end_row();
                    }
                }
            });
            ui.weak("Click a character to type it at the text cursor (or copy it if no text is being typed).");
        });
        if let Some(c) = insert {
            if !self.insert_at_caret(&c.to_string()) {
                ctx.copy_text(c.to_string());
                self.status = format!("U+{:04X} copied", c as u32);
            }
        }
        if open {
            self.text_tools.glyphs = Some((font, filter, page, cache));
        }
    }

    fn quick_window(&mut self, ctx: &egui::Context) {
        let mut open = self.text_tools.quick_window;
        crate::ui_style::window("QuickCorrect").open(&mut open).default_height(380.0).show(ctx, |ui| {
            let t = &mut self.text_tools;
            ui.checkbox(&mut t.quick, "Correct as you type (also capitalises sentences and fixes TWo capitals)");
            let mut remove = None;
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for (i, (from, to)) in t.rules.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(from).desired_width(100.0));
                        ui.label("→");
                        ui.add(egui::TextEdit::singleline(to).desired_width(100.0));
                        if ui.small_button("×").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if let Some(i) = remove {
                t.rules.remove(i);
            }
            if ui.button("Add").clicked() {
                t.rules.push((String::new(), String::new()));
            }
        });
        self.text_tools.quick_window = open;
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::Shape;

    #[test]
    fn flow_into_new_frame_links_a_frame_beside() {
        let mut app = App::default();
        let words: String = (0..200).map(|i| format!("w{i} ")).collect();
        let s = Shape::new(Geometry::Text { text: words, font: "Arial".into(), size: 10.0, spans: vec![], align: curvexa_core::text::Align::Left, wrap: Some(150.0), para: Default::default() }, kurbo::Affine::translate((40.0, 60.0)));
        let a = app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0];
        app.flow_into_new_frame(a);
        let b = app.sel[0];
        assert_eq!(app.engine.doc.text_links, vec![(a, b)]);
        assert!(app.engine.doc.find(b).unwrap().bbox().x0 > 190.0, "beside the first");
        let Geometry::Text { text, .. } = &app.engine.doc.find(b).unwrap().geometry else { panic!() };
        assert!(!text.is_empty(), "overflow arrived");
    }
}

/// Text > Insert Placeholder Text.
const PLACEHOLDER: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur. Excepteur sint occaecat cupidatat non proident, sunt in culpa qui officia deserunt mollit anim id est laborum.";
