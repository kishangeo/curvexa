//! Everyday editing: undo history, Repeat, Find and Replace, Copy Properties,
//! Paste Special, the eyedropper, eraser and three-point tools, Join Curves,
//! Convert Outline to Object, object and colour styles, palettes, page names
//! and numbers, smart guides and the Text menu.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::canvas::Tool;
use crate::{App, MM, color32};
use curvexa_core::edit::{self, Case, ObjectStyle, Query};
use curvexa_core::{Color, Command, Fill, Geometry, Shape, ShapeId};
use eframe::egui::{self, Sense, Vec2};
use crate::ui_style::DragValue;
use kurbo::{Affine, Point, Rect};

/// Which properties Copy Properties / Paste Special / the eyedropper carry.
#[derive(Clone, Copy, PartialEq)]
pub struct Props {
    pub fill: bool,
    pub outline: bool,
    /// Transparency, blend mode and shadow.
    pub effects: bool,
}

impl Props {
    pub const ALL: Props = Props { fill: true, outline: true, effects: true };
    /// The Color Eyedropper: the fill alone.
    pub const COLOUR: Props = Props { fill: true, outline: false, effects: false };

    /// `to` with the chosen properties of `from`.
    pub fn onto(self, from: &Shape, to: &Shape) -> Shape {
        let mut s = to.clone();
        if self.fill {
            s.fill = from.fill.clone();
        }
        if self.outline {
            s.stroke = from.stroke.clone();
        }
        if self.effects {
            (s.opacity, s.blend, s.shadow) = (from.opacity, from.blend, from.shadow.clone());
        }
        s
    }
}

pub struct FindDialog {
    kind: String,
    fill: Option<Color>,
    outline: Option<Color>,
    text: String,
    all_pages: bool,
    with_colour: Color,
    with_text: String,
    found: usize,
}

/// Text > Spell Check: the words flagged, worked through one by one.
pub struct SpellDialog {
    /// (text object, flagged word with indices into its stored text).
    items: Vec<(ShapeId, crate::spell::Miss)>,
    at: usize,
    language: String,
    /// The replacement being typed; reset when the dialog moves to the next word.
    typed: Option<String>,
}

pub struct EditState {
    /// Step and Repeat window: copies, horizontal and vertical offset (mm).
    pub step: Option<(u32, f64, f64)>,
    pub history: bool,
    pub find: Option<FindDialog>,
    pub styles: bool,
    pub style_name: String,
    pub colour_name: String,
    pub paste_special: bool,
    /// A palette in place of the default one: its name and colours.
    pub palette: Option<(String, Vec<(String, Color)>)>,
    pub palette_editor: bool,
    pub rename: Option<(usize, String)>,
    /// Insert Page Number: template, on every page.
    pub page_number: Option<(String, bool)>,
    pub stats: bool,
    pub spell: Option<SpellDialog>,
    /// The eyedropper's sample, and whether it carries only the colour.
    pub dropper: Option<Shape>,
    pub dropper_props: Props,
    /// The next click picks the object to copy properties from.
    pub copy_from: Option<Props>,
    /// A three-point tool's first two points, waiting for the third.
    pub three: Option<(Point, Point)>,
    pub spiral_turns: f64,
    pub spiral_expansion: f64,
    pub graph: (u32, u32),
    pub eraser_mm: f64,
    pub join_mm: f64,
    pub smart_guides: bool,
    /// Align and Distribute: line up with the page edges, not the last selected object.
    pub align_page: bool,
    /// Selection groups: Ctrl+1..9 keeps the selection, Alt+1..9 selects it again.
    pub sel_groups: [Vec<curvexa_core::ShapeId>; 9],
    /// Alignment lines to show while dragging (page space).
    pub smart_lines: Vec<(Point, Point)>,
}

impl Default for EditState {
    fn default() -> Self {
        EditState {
            step: None,
            history: false,
            find: None,
            styles: false,
            style_name: String::new(),
            colour_name: String::new(),
            paste_special: false,
            palette: None,
            palette_editor: false,
            rename: None,
            page_number: None,
            stats: false,
            spell: None,
            dropper: None,
            dropper_props: Props::ALL,
            copy_from: None,
            three: None,
            spiral_turns: 4.0,
            spiral_expansion: 1.0,
            graph: (4, 3),
            eraser_mm: 3.0,
            join_mm: 0.5,
            smart_guides: true,
            align_page: false,
            sel_groups: Default::default(),
            smart_lines: vec![],
        }
    }
}

/// A swatch and four CMYK fields; true when changed.
pub fn cmyk_edit(ui: &mut egui::Ui, c: &mut Color) -> bool {
    let mut v = crate::colour::cmyk_of(*c).map(|x| (x * 100.0).round());
    let mut changed = false;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(18.0, 14.0), Sense::hover());
        ui.painter().rect_filled(rect, 1.0, color32(*c));
        for (name, x) in ["C", "M", "Y", "K"].iter().zip(&mut v) {
            changed |= ui.add(DragValue::new(x).range(0.0..=100.0).prefix(*name).speed(0.5)).changed();
        }
    });
    if changed {
        *c = Color::cmyk(v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, v[3] / 100.0);
    }
    changed
}

fn first_text(doc: &curvexa_core::Document, ids: &[ShapeId]) -> Vec<ShapeId> {
    ids.iter().copied().filter(|&id| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Text { .. }))).collect()
}

impl App {
    /// Edit > Repeat (Ctrl+R).
    pub fn repeat(&mut self) {
        match self.engine.repeat(&self.sel) {
            Ok(ids) if !ids.is_empty() && self.sel.is_empty() => self.sel = ids,
            Ok(_) => {}
            Err(e) => self.status = e,
        }
    }

    pub fn edit_menu_more(&mut self, ui: &mut egui::Ui) {
        if ui.button(&*crate::ui_style::keys("Repeat    Ctrl+R")).on_hover_text("The last change again, on the selected objects").clicked() {
            self.repeat();
        }
        if ui.button("Undo History...").clicked() {
            self.edit.history = true;
        }
        ui.separator();
        if ui.add_enabled(!self.clipboard.is_empty() && !self.sel.is_empty(), egui::Button::new("Paste Special...")).on_hover_text("Paste only the copied object's fill, outline or effects onto the selection").clicked() {
            self.edit.paste_special = true;
        }
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Copy Properties From...")).on_hover_text("Then click the object whose fill, outline and transparency the selection should take").clicked() {
            self.edit.copy_from = Some(Props::ALL);
            self.status = "Click the object to copy properties from (Esc cancels)".into();
        }
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new(&*crate::ui_style::keys("Step and Repeat...  Ctrl+Shift+D"))).on_hover_text("Several copies of the selection, each a set distance from the one before").clicked() {
            self.edit.step.get_or_insert((3, 10.0, 0.0));
        }
        ui.separator();
        ui.menu_button("Select All", |ui| {
            let page = &self.engine.doc.pages[self.page];
            let all = page.inside(Rect::new(-1e9, -1e9, 1e9, 1e9));
            if ui.button("Objects").clicked() {
                self.sel = all.clone();
            }
            if ui.button("Text").clicked() {
                self.sel = first_text(&self.engine.doc, &all);
            }
            if ui.button("Nodes").on_hover_text(&*crate::ui_style::keys("Every node of the selected curves, with the Shape tool (Ctrl+A while it is in use)")).clicked() {
                self.set_tool(Tool::Shape);
                self.select_all_nodes();
            }
            if ui.button("Curves").clicked() {
                self.sel = all.iter().copied().filter(|&id| matches!(self.engine.doc.find(id).map(|s| &s.geometry), Some(Geometry::Path(_)))).collect();
            }
        });
        if ui.button(&*crate::ui_style::keys("Find and Replace...  Ctrl+F")).clicked() {
            self.open_find();
        }
        ui.menu_button("Find Preset", |ui| {
            for (i, name) in curvexa_core::edit::FIND_PRESETS.iter().enumerate() {
                if ui.button(*name).clicked() {
                    self.sel = curvexa_core::edit::find_preset(&self.engine.doc, self.page, i);
                    self.status = format!("{name}: {} found on this page", self.sel.len());
                }
            }
        });
    }

    pub fn open_find(&mut self) {
        let first = self.sel.first().and_then(|&id| self.engine.doc.find(id));
        let fill = first.and_then(|s| match s.fill {
            Fill::Solid(c) => Some(c),
            _ => None,
        });
        self.edit.find = Some(FindDialog { kind: String::new(), fill, outline: None, text: String::new(), all_pages: false, with_colour: Color::BLACK, with_text: String::new(), found: 0 });
    }

    pub fn object_menu_more(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new(&*crate::ui_style::keys("Convert Outline to Object  Ctrl+Shift+Q"))).on_hover_text("Each outline becomes a filled shape of its own, so it scales and cuts as artwork").clicked() {
            self.outline_to_object();
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.sel.is_empty(), egui::Button::new(&*crate::ui_style::keys("Join Curves  Ctrl+Shift+J"))).on_hover_text("Open curves whose ends lie within the gap become one; a chain whose ends meet is closed").clicked() {
                self.join_curves();
            }
            ui.add(DragValue::new(&mut self.edit.join_mm).range(0.0..=50.0).speed(0.1).prefix("gap ").suffix(" mm"));
        });
        if ui.button(&*crate::ui_style::keys("Object Styles and Colour Styles...  Ctrl+F5")).clicked() {
            self.edit.styles = true;
        }
    }

    pub fn outline_to_object(&mut self) {
        let doc = &self.engine.doc;
        let mut cmds = vec![];
        for &id in &self.sel {
            let Some(s) = doc.find(id) else { continue };
            let Some(line) = edit::outline_to_object(s) else { continue };
            // The object keeps its fill without the outline; with no fill it is not needed.
            cmds.push(Command::Replace { ids: vec![id], with: if s.fill == Fill::None { vec![line] } else { vec![Shape { stroke: None, ..s.clone() }, line] } });
        }
        if cmds.is_empty() {
            self.status = "the selection has no outlines".into();
            return;
        }
        // The new objects, not those that only lost their outline.
        let ids: Vec<ShapeId> = self.apply(Command::Batch(cmds)).into_iter().filter(|id| !self.sel.contains(id)).collect();
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    pub fn join_curves(&mut self) {
        let doc = &self.engine.doc;
        let curves: Vec<&Shape> = self.sel.iter().filter_map(|&id| doc.find(id)).filter(|s| matches!(s.geometry, Geometry::Path(_))).collect();
        let Some(first) = curves.first() else {
            self.status = "Join Curves works on curves (Convert to Curves first)".into();
            return;
        };
        let all: kurbo::BezPath = curves.iter().flat_map(|s| s.to_path()).collect();
        let joined = edit::join_curves(&all, self.edit.join_mm * MM);
        let mut cmds = vec![Command::SetShape { id: first.id, shape: Shape { geometry: Geometry::Path(joined), transform: Affine::IDENTITY, ..(*first).clone() } }];
        cmds.extend(curves[1..].iter().map(|s| Command::DeleteShape { id: s.id }));
        let keep = first.id;
        self.apply(Command::Batch(cmds));
        self.sel = vec![keep];
    }

    pub fn layout_menu_more(&mut self, ui: &mut egui::Ui) {
        if ui.button("Rename Page...").clicked() {
            self.edit.rename = Some((self.page, self.engine.doc.pages[self.page].name.clone()));
        }
        if ui.button("Insert Page Number...").clicked() {
            self.edit.page_number = Some(("{page}".into(), false));
        }
    }

    pub fn text_menu(&mut self, ui: &mut egui::Ui) {
        let texts = first_text(&self.engine.doc, &self.sel);
        ui.menu_button("Change Case", |ui| {
            for (label, case) in [("Sentence case.", Case::Sentence), ("lowercase", Case::Lower), ("UPPERCASE", Case::Upper), ("Title Case", Case::Title), ("tOGGLE cASE", Case::Toggle)] {
                if ui.add_enabled(!texts.is_empty(), egui::Button::new(label)).clicked() {
                    self.map_texts(&texts, |s| edit::change_case(s, case));
                }
            }
        });
        if ui.add_enabled(!texts.is_empty(), egui::Button::new("Bullets")).on_hover_text("Puts a bullet in front of every paragraph (or, while typing, of the ones picked), or takes them away (other bullets and numbers: Paragraph Formatting)").clicked() {
            let doc = &self.engine.doc;
            // While typing: the paragraphs picked, or the one the caret is in.
            let picked = self.text_edit.as_ref().map(|e| (e.id, e.range()));
            let cmds = texts.iter().filter_map(|&id| {
                let range = picked.as_ref().filter(|p| p.0 == id).map(|p| p.1.clone());
                Some(Command::SetGeometry { id, geometry: edit::toggle_list(&doc.find(id)?.geometry, range)? })
            }).collect();
            self.apply(Command::Batch(cmds));
        }
        ui.menu_button("Insert Formatting Code", |ui| {
            for (label, code) in [
                ("Em Space", "\u{2003}"),
                ("En Space", "\u{2002}"),
                ("¼ Em Space", "\u{2005}"),
                ("Non-breaking Space", "\u{00A0}"),
                ("Em Dash", "\u{2014}"),
                ("En Dash", "\u{2013}"),
                ("Non-breaking Hyphen", "\u{2011}"),
                ("Optional Hyphen", "\u{00AD}"),
            ] {
                if ui.add_enabled(self.text_edit.is_some(), egui::Button::new(label)).on_hover_text("Typed at the text cursor").clicked() {
                    self.insert_at_caret(code);
                }
            }
            if self.text_edit.is_none() {
                ui.weak("Type into a text object first.");
            }
        });
        ui.separator();
        if ui.add_enabled(!texts.is_empty(), egui::Button::new("Hyphenate")).on_hover_text("Adds optional hyphens where US English words may break; paragraph text then hyphenates at line ends").clicked() {
            self.map_runs(&texts, edit::hyphenate);
        }
        if ui.add_enabled(!texts.is_empty(), egui::Button::new("Remove Optional Hyphens")).clicked() {
            self.map_runs(&texts, |s| s.replace('\u{AD}', ""));
        }
        if ui.button(&*crate::ui_style::keys("Spell Check...  Ctrl+F12")).clicked() {
            self.start_spell_check();
        }
        ui.separator();
        self.text_menu_more(ui);
        if ui.button("Font Playground...").clicked() {
            self.open_fonts(false);
        }
        if ui.button("Text Statistics...").clicked() {
            self.edit.stats = true;
        }
    }

    fn map_runs(&mut self, ids: &[ShapeId], f: impl Fn(&str) -> String) {
        let doc = &self.engine.doc;
        let cmds = ids.iter().filter_map(|&id| edit::map_runs(&doc.find(id)?.geometry, &f).map(|geometry| Command::SetGeometry { id, geometry })).collect();
        self.apply(Command::Batch(cmds));
    }

    fn map_texts(&mut self, ids: &[ShapeId], f: impl Fn(&str) -> String) {
        let doc = &self.engine.doc;
        let cmds = ids.iter().filter_map(|&id| edit::map_text(&doc.find(id)?.geometry, &f).map(|geometry| Command::SetGeometry { id, geometry })).collect();
        self.apply(Command::Batch(cmds));
    }

    pub fn palette_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Open Palette...").on_hover_text("XML palettes (.xml) and GIMP/Inkscape palettes (.gpl)").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("Palettes", &["xml", "gpl"]).pick_file() {
                match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| edit::read_palette(&s)) {
                    Ok(cols) => {
                        let name = p.file_stem().map_or("Palette".into(), |n| n.to_string_lossy().into_owned());
                        self.status = format!("{} colours from {name}", cols.len());
                        self.edit.palette = Some((name, cols));
                    }
                    Err(e) => self.status = e,
                }
            }
        }
        if ui.add_enabled(self.edit.palette.is_some(), egui::Button::new("Save Palette As...")).on_hover_text("As an XML palette").clicked() {
            if let Some((name, cols)) = &self.edit.palette {
                // Palettes saved in Curvexa's own palette folder are listed in the palette menu.
                let mut dialog = rfd::FileDialog::new().add_filter("XML palette", &["xml"]).set_file_name(format!("{name}.xml"));
                if let Some(dir) = crate::colour::user_palettes().filter(|d| std::fs::create_dir_all(d).is_ok()) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(p) = dialog.save_file() {
                    if let Err(e) = std::fs::write(&p, edit::write_palette(name, cols)) {
                        self.status = e.to_string();
                    }
                }
            }
        }
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Create Palette from Selection")).clicked() {
            let cols = edit::colours_of(self.sel.iter().filter_map(|&id| self.engine.doc.find(id)));
            self.status = format!("A palette of the selection's {} colour(s): Palette Editor shows and saves it", cols.len());
            self.edit.palette = Some(("Selection".into(), cols.into_iter().map(|c| (edit::colour_name(c), c)).collect()));
        }
        if ui.button("Create Palette from Document").clicked() {
            let cols = edit::colours_of(self.engine.doc.shapes());
            self.status = format!("A palette of the document's {} colour(s): Palette Editor shows and saves it", cols.len());
            self.edit.palette = Some(("Document".into(), cols.into_iter().map(|c| (edit::colour_name(c), c)).collect()));
        }
        if ui.button("Palette Editor...").clicked() {
            if self.edit.palette.is_none() {
                self.edit.palette = Some(("My palette".into(), crate::colour::default_palette().clone()));
            }
            self.edit.palette_editor = true;
        }
        if ui.add_enabled(self.edit.palette.is_some(), egui::Button::new("Default Palette")).clicked() {
            self.choose_palette(crate::colour::BUILTIN[0]);
        }
    }

    /// The colours the palette strip shows: the open palette, or the default one.
    pub fn palette_colours(&self) -> Vec<(String, Color)> {
        match &self.edit.palette {
            Some((_, cols)) => cols.clone(),
            None => crate::colour::default_palette().clone(),
        }
    }

    /// Click with Copy Properties From pending, or the eyedropper.
    /// Returns true when it used the click.
    pub fn edit_click(&mut self, p: Point, tol: f64, shift: bool) -> bool {
        if std::mem::take(&mut self.extras.copy_clip) {
            // Copy PowerClip From: each selected object becomes a frame holding copies of the clicked
            // PowerClip's contents, placed in it as they sit in theirs (centre on centre).
            let doc = &self.engine.doc;
            let src = doc.pages[self.page].hit(p, tol).and_then(|id| doc.find(id)).cloned();
            let Some((src, Geometry::Clip { contents, .. })) = src.as_ref().map(|s| (s, &s.geometry)) else {
                self.status = "That is not a PowerClip; nothing copied".into();
                return true;
            };
            let Some(from) = doc.bbox_of(&[src.id]).map(|b| b.center()) else { return true };
            let mut first = true;
            for target in self.sel.clone().into_iter().filter(|&t| t != src.id) {
                let (Some(to), Some((page, layer))) = (self.engine.doc.bbox_of(&[target]), self.locate(target)) else { continue };
                let shift = Affine::translate(to.center() - from) * src.transform;
                let copies = contents.iter().map(|k| Command::AddShape { page, layer, shape: Shape { id: 0, transform: shift * k.transform, ..k.clone() } }).collect();
                // One undo step for the whole command.
                let ids = if first { self.apply(Command::Batch(copies)) } else { self.engine.amend(Command::Batch(copies)).unwrap_or_default() };
                first = false;
                if let Err(e) = self.engine.amend(Command::PlaceInside { frame: target, contents: ids }) {
                    self.status = e;
                }
            }
            if !first {
                self.status = "The PowerClip's contents were copied into the selection".into();
            }
            return true;
        }
        if let Some(props) = self.edit.copy_from {
            self.edit.copy_from = None;
            let Some(src) = self.engine.doc.pages[self.page].hit(p, tol).and_then(|id| self.engine.doc.find(id)).cloned() else {
                self.status = "no object there; nothing copied".into();
                return true;
            };
            let doc = &self.engine.doc;
            let cmds = self.sel.iter().filter(|&&id| id != src.id).filter_map(|&id| doc.find(id)).map(|t| Command::SetShape { id: t.id, shape: props.onto(&src, t) }).collect();
            self.apply(Command::Batch(cmds));
            self.status.clear();
            return true;
        }
        match self.tool {
            Tool::Eyedropper => {
                let Some(hit) = self.engine.doc.pages[self.page].hit(p, tol).and_then(|id| self.engine.doc.find(id)).cloned() else { return true };
                match &self.edit.dropper {
                    Some(sample) if !shift => {
                        let shape = self.edit.dropper_props.onto(sample, &hit);
                        self.apply(Command::SetShape { id: hit.id, shape });
                    }
                    _ => {
                        self.status = "Sampled. Click objects to give them these properties; Shift+click samples again".into();
                        self.edit.dropper = Some(hit);
                    }
                }
                true
            }
            Tool::Rect3 | Tool::Ellipse3 | Tool::Curve3 => {
                if let Some((a, b)) = self.edit.three.take() {
                    let shape = self.three_point(a, b, self.snap(p, &[]));
                    self.add_three(shape);
                }
                true
            }
            // The Callout tool: the drag gave the tip and the bend, this click is where the text goes.
            Tool::Dimension if self.edit.three.is_some() => {
                let (a, b) = self.edit.three.take().unwrap();
                let shape = self.three_point(a, b, self.snap(p, &[]));
                self.add_three(shape);
                true
            }
            _ => false,
        }
    }

    pub fn three_point(&self, a: Point, b: Point, c: Point) -> Shape {
        match self.tool {
            Tool::Rect3 => edit::three_point_rect(a, b, c),
            Tool::Ellipse3 => edit::three_point_ellipse(a, b, c),
            Tool::Dimension => {
                use curvexa_core::technical::{Anchor, DimKind, Dimension};
                let d = Dimension::new(DimKind::Callout, vec![self.anchor_at(a), Anchor::free(b), Anchor::free(c)]);
                Shape::new(Geometry::Dimension(Box::new(d)), Affine::IDENTITY)
            }
            _ => edit::three_point_curve(a, b, c),
        }
    }

    fn add_three(&mut self, shape: Shape) {
        let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape });
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// The Spiral and Graph Paper tools' object for a drag over `r`.
    pub fn creating_more(&self, r: Rect) -> Option<Shape> {
        match self.tool {
            Tool::Spiral => {
                let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
                let path = edit::spiral(self.edit.spiral_turns, rx, ry, self.edit.spiral_expansion);
                Some(Shape::new(Geometry::Path(path), Affine::translate(r.center().to_vec2())))
            }
            Tool::GraphPaper => Some(Shape::new(edit::graph_paper(self.edit.graph.0, self.edit.graph.1, r.width(), r.height()), Affine::translate(r.origin().to_vec2()))),
            _ => None,
        }
    }

    /// The objects the Shape Builder works on: the plain shapes and curves of the selection,
    /// or of the active layer. Groups, PowerClips, bitmaps, text and effects are left alone
    /// (convert them to curves, or ungroup, to build with them).
    fn builder_shapes(&self) -> Vec<curvexa_core::Shape> {
        let doc = &self.engine.doc;
        // Plain shapes and curves only (as the Eraser): bitmaps, text, dimensions and live
        // effects would be flattened into a curve and lose what they are.
        let usable = |s: &curvexa_core::Shape| !s.locked && !s.hidden && matches!(s.geometry, Geometry::Rect { .. } | Geometry::Ellipse { .. } | Geometry::Pie { .. } | Geometry::Polygon { .. } | Geometry::Path(_));
        if self.sel.is_empty() {
            doc.pages[self.page].layers[self.layer].shapes.iter().filter(|s| usable(s)).cloned().collect()
        } else {
            self.sel.iter().filter_map(|&id| doc.find(id).cloned()).filter(|s| usable(s)).collect()
        }
    }

    /// Keeps the Shape Builder's highlight current: the area under the pointer when hovering,
    /// every area crossed so far while dragging. Found again only when the pointer reaches a
    /// new area (or the drawing changed), as finding one takes boolean operations.
    pub fn builder_hover(&mut self, p: Point, dragging: bool) {
        use kurbo::Shape as _;
        // Found again when the drawing, page, layer or selection changes.
        let key = (self.engine.rev(), self.page, self.layer, self.sel.clone());
        if self.shaping.builder_hint.0 != key {
            self.shaping.builder_hint = (key, vec![]);
        }
        if self.shaping.builder_hint.1.iter().any(|a| a.bounding_box().contains(p) && a.contains(p)) {
            return;
        }
        let found = curvexa_core::shaping::builder_areas(&self.builder_shapes(), &[p]);
        let hint = &mut self.shaping.builder_hint.1;
        if !dragging {
            hint.clear();
        }
        hint.extend(found);
    }

    /// Shape Builder: merges (or erases) the areas of the selected objects, or of everything
    /// on the active layer, that the drag passed through. The merged object takes the fill
    /// and outline of the topmost object where the drag started.
    pub fn build_shapes(&mut self, track: &[Point]) {
        let erase = self.shaping.builder_erase || std::mem::take(&mut self.shaping.builder_alt);
        self.shaping.builder_hint.1.clear();
        let shapes = self.builder_shapes();
        let doc = &self.engine.doc;
        let Some(built) = curvexa_core::shaping::shape_builder(&shapes, track, erase) else {
            self.status = "Drag across the areas where objects overlap".into();
            return;
        };
        let mut cmds = vec![];
        let mut gone = vec![];
        let changed: Vec<curvexa_core::ShapeId> = built.changed.iter().map(|c| c.0).collect();
        for (id, left) in built.changed {
            match left {
                Some(path) => {
                    let mut s = doc.find(id).unwrap().clone();
                    // The boolean result is a plain non-zero-winding outline.
                    (s.geometry, s.transform, s.even_odd) = (Geometry::Path(path), kurbo::Affine::IDENTITY, false);
                    cmds.push(Command::SetShape { id, shape: s });
                }
                None => {
                    cmds.push(Command::DeleteShape { id });
                    gone.push(id);
                }
            }
        }
        if let Some(path) = built.merged {
            // The topmost object under the first point of the drag that is over one (a drag
            // may start on empty canvas), so the new object keeps a real fill and outline.
            // If a fast drag skipped over every object between its points, the topmost object
            // the merge took area from gives the style instead.
            let top = track
                .iter()
                .find_map(|&p| shapes.iter().rev().find(|s| kurbo::Shape::contains(&s.to_path(), p)))
                .or_else(|| shapes.iter().rev().find(|s| changed.contains(&s.id)));
            let mut s = curvexa_core::Shape::new(Geometry::Path(path), kurbo::Affine::IDENTITY);
            if let Some(t) = top {
                (s.fill, s.stroke) = (t.fill.clone(), t.stroke.clone());
            }
            cmds.push(Command::AddShape { page: self.page, layer: self.layer, shape: s });
        }
        let ids = self.apply(Command::Batch(cmds));
        self.sel.retain(|id| !gone.contains(id));
        if !ids.is_empty() {
            self.sel = ids;
        }
        self.status = if erase { "Shape Builder: areas erased".into() } else { "Shape Builder: areas merged".into() };
    }

    /// The Eraser: cuts its track out of the selected objects (everything under it on
    /// the active layer when nothing is selected).
    pub fn erase_along(&mut self, track: &[Point]) {
        let area = edit::eraser_area(track, self.edit.eraser_mm * MM);
        let doc = &self.engine.doc;
        let targets: Vec<ShapeId> = if self.sel.is_empty() { doc.pages[self.page].layers[self.layer].shapes.iter().map(|s| s.id).collect() } else { self.sel.clone() };
        let cmds: Vec<Command> = targets.iter().filter_map(|&id| edit::erase(doc.find(id)?, &area).map(|shape| Command::SetShape { id, shape })).collect();
        if cmds.is_empty() {
            self.status = "the eraser missed every shape".into();
        }
        self.apply(Command::Batch(cmds));
    }

    /// Property bar fields for the new tools.
    pub fn edit_tool_props(&mut self, ui: &mut egui::Ui) {
        match self.tool {
            Tool::Spiral => {
                ui.label("Turns");
                ui.add(DragValue::new(&mut self.edit.spiral_turns).range(0.5..=50.0).speed(0.1));
                ui.label("Expansion");
                ui.add(DragValue::new(&mut self.edit.spiral_expansion).range(1.0..=3.0).speed(0.01)).on_hover_text("1 = evenly spaced turns; more = turns widening outwards");
            }
            Tool::GraphPaper => {
                ui.label("Columns");
                ui.add(DragValue::new(&mut self.edit.graph.0).range(1..=200));
                ui.label("Rows");
                ui.add(DragValue::new(&mut self.edit.graph.1).range(1..=200));
            }
            Tool::Eraser => {
                ui.label("Eraser width");
                ui.add(DragValue::new(&mut self.edit.eraser_mm).range(0.1..=100.0).speed(0.1).suffix(" mm"));
            }
            Tool::Eyedropper => {
                let p = &mut self.edit.dropper_props;
                ui.checkbox(&mut p.fill, "Fill");
                ui.checkbox(&mut p.outline, "Outline");
                ui.checkbox(&mut p.effects, "Transparency and shadow");
                if self.edit.dropper.is_some() && ui.button("Sample again").clicked() {
                    self.edit.dropper = None;
                }
            }
            Tool::Rect3 | Tool::Ellipse3 | Tool::Curve3 => {
                ui.weak(if self.edit.three.is_some() { "Now click where the shape should reach" } else { "Drag the first side, then click the third point" });
            }
            _ => return,
        }
        ui.separator();
    }

    /// Move with smart guides: the change `d` adjusted so the selection's edges or
    /// centre line up with another object's, and the lines to show.
    pub fn smart_move(&mut self, d: kurbo::Vec2) -> kurbo::Vec2 {
        self.edit.smart_lines.clear();
        if !self.edit.smart_guides {
            return d;
        }
        let base = self.engine.base();
        let Some(b) = base.bbox_of(&self.sel) else { return d };
        let page = &base.pages[self.page];
        let others: Vec<Rect> = page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).filter(|s| !self.sel.contains(&s.id)).map(Shape::bbox).collect();
        let tol = crate::canvas::SNAP / self.zoom;
        let moved = b + d;
        let pick = |mine: [f64; 3], theirs: &dyn Fn(&Rect) -> [f64; 3]| -> Option<(f64, f64)> {
            // (shift to apply, the line's position)
            let mut best: Option<(f64, f64)> = None;
            for o in &others {
                for t in theirs(o) {
                    for m in mine {
                        let off = t - m;
                        if off.abs() < tol && best.is_none_or(|(b, _)| off.abs() < b.abs()) {
                            best = Some((off, t));
                        }
                    }
                }
            }
            best
        };
        let mut out = d;
        if let Some((off, x)) = pick([moved.x0, moved.center().x, moved.x1], &|o| [o.x0, o.center().x, o.x1]) {
            out.x += off;
            let ys: Vec<f64> = others.iter().filter(|o| [o.x0, o.center().x, o.x1].iter().any(|v| (v - x).abs() < 1e-6)).flat_map(|o| [o.y0, o.y1]).chain([moved.y0, moved.y1]).collect();
            let (lo, hi) = ys.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| (a.min(v), b.max(v)));
            self.edit.smart_lines.push((Point::new(x, lo), Point::new(x, hi)));
        }
        if let Some((off, y)) = pick([moved.y0, moved.center().y, moved.y1], &|o| [o.y0, o.center().y, o.y1]) {
            out.y += off;
            let xs: Vec<f64> = others.iter().filter(|o| [o.y0, o.center().y, o.y1].iter().any(|v| (v - y).abs() < 1e-6)).flat_map(|o| [o.x0, o.x1]).chain([moved.x0, moved.x1]).collect();
            let (lo, hi) = xs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| (a.min(v), b.max(v)));
            self.edit.smart_lines.push((Point::new(lo, y), Point::new(hi, y)));
        }
        out
    }

    /// Edit > Step and Repeat: copies of the selection, each offset from the one before.
    fn step_window(&mut self, ctx: &egui::Context) {
        let Some((mut n, mut dx, mut dy)) = self.edit.step.take() else { return };
        let (mut open, mut go) = (true, false);
        crate::ui_style::window("Step and Repeat").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            egui::Grid::new("step").num_columns(2).show(ui, |ui| {
                ui.label("Number of copies");
                ui.add(DragValue::new(&mut n).range(1..=500));
                ui.end_row();
                ui.label("Horizontal offset");
                ui.add(DragValue::new(&mut dx).speed(0.1).suffix(" mm"));
                ui.end_row();
                ui.label("Vertical offset");
                ui.add(DragValue::new(&mut dy).speed(0.1).suffix(" mm")).on_hover_text("Positive is down the page, as Y is measured here");
                ui.end_row();
            });
            go = ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Apply")).clicked();
        });
        if go {
            let mut cmds = vec![];
            for &id in &self.sel {
                let (Some(s), Some((page, layer))) = (self.engine.doc.find(id), self.locate(id)) else { continue };
                for k in 1..=n {
                    let mut shape = s.clone();
                    shape.transform = Affine::translate((dx * MM * k as f64, dy * MM * k as f64)) * shape.transform;
                    cmds.push(Command::AddShape { page, layer, shape });
                }
            }
            self.apply(Command::Batch(cmds));
        }
        if open {
            self.edit.step = Some((n, dx, dy));
        }
    }

    pub fn edit_windows(&mut self, ctx: &egui::Context) {
        self.step_window(ctx);
        self.history_window(ctx);
        self.find_window(ctx);
        self.styles_window(ctx);
        self.paste_special_window(ctx);
        self.palette_editor_window(ctx);
        self.page_dialogs(ctx);
        self.stats_window(ctx);
        self.spell_window(ctx);
    }

    fn history_window(&mut self, ctx: &egui::Context) {
        let mut open = self.edit.history;
        let mut go = None;
        crate::ui_style::window("Undo History").open(&mut open).default_width(220.0).show(ctx, |ui| {
            let (done, undone) = self.engine.history();
            let n = done.len();
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                if ui.selectable_label(n == 0, "(Start)").clicked() {
                    go = Some(0);
                }
                for (i, l) in done.iter().enumerate() {
                    if ui.selectable_label(i + 1 == n, format!("{}. {l}", i + 1)).clicked() {
                        go = Some(i + 1);
                    }
                }
                for (k, l) in undone.iter().enumerate() {
                    if ui.selectable_label(false, egui::RichText::new(format!("{}. {l}", n + k + 1)).weak()).on_hover_text("Undone: click to redo up to here").clicked() {
                        go = Some(n + k + 1);
                    }
                }
            });
            ui.weak("Click a step to go back (or forward) to it.");
        });
        if let Some(n) = go {
            self.engine.go_to(n);
            self.stay_on_a_page();
        }
        self.edit.history = open;
    }

    fn find_window(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.edit.find.take() else { return };
        let mut open = true;
        let (mut select, mut recolour, mut retext) = (false, false, false);
        let sel_fill = self.sel.first().and_then(|&id| self.engine.doc.find(id)).and_then(|s| match s.fill {
            Fill::Solid(c) => Some(c),
            _ => None,
        });
        crate::ui_style::window("Find and Replace").open(&mut open).resizable(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Object type");
                egui::ComboBox::from_id_salt("kind").selected_text(if f.kind.is_empty() { "Any" } else { &f.kind }).show_ui(ui, |ui| {
                    for k in ["", "Rectangle", "Ellipse", "Polygon", "Star", "Curve", "Text", "Group", "Bitmap", "PowerClip", "Blend", "Contour", "Dimension", "Connector"] {
                        ui.selectable_value(&mut f.kind, k.to_string(), if k.is_empty() { "Any" } else { k });
                    }
                });
            });
            for (label, slot) in [("Fill colour", &mut f.fill), ("Outline colour", &mut f.outline)] {
                ui.horizontal(|ui| {
                    let mut on = slot.is_some();
                    if ui.checkbox(&mut on, label).changed() {
                        *slot = on.then(|| sel_fill.unwrap_or(Color::BLACK));
                    }
                    if let Some(c) = slot {
                        cmyk_edit(ui, c);
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("Text containing");
                ui.text_edit_singleline(&mut f.text);
            });
            ui.checkbox(&mut f.all_pages, "Search all pages (for replacing)");
            ui.horizontal(|ui| {
                select = ui.button("Select All Found").on_hover_text("On this page").clicked();
                if f.found > 0 {
                    ui.label(format!("{} found", f.found));
                }
            });
            ui.separator();
            ui.add_enabled_ui(f.fill.is_some(), |ui| {
                ui.horizontal(|ui| {
                    ui.label("Replace the fill colour with");
                    cmyk_edit(ui, &mut f.with_colour);
                });
                recolour = ui.button("Replace Colour").on_hover_text("In the found objects' fills and outlines").clicked();
            });
            ui.add_enabled_ui(!f.text.is_empty(), |ui| {
                ui.horizontal(|ui| {
                    ui.label("Replace the text with");
                    ui.text_edit_singleline(&mut f.with_text);
                });
                retext = ui.button("Replace Text").clicked();
            });
        });
        let q = Query { kind: (!f.kind.is_empty()).then(|| f.kind.clone()), fill: f.fill, outline: f.outline, text: (!f.text.is_empty()).then(|| f.text.clone()) };
        if select {
            self.sel = edit::find(&self.engine.doc, Some(self.page), &q);
            f.found = self.sel.len();
        }
        let scope = if f.all_pages { None } else { Some(self.page) };
        if recolour {
            let ids = edit::find(&self.engine.doc, scope, &q);
            f.found = ids.len();
            if let Some(from) = f.fill {
                // Find matches colours to within half a percent; replacing matches exactly. So the
                // table maps each actual colour of the matched objects that is close to `from`.
                let table = edit::close_colours(&self.engine.doc, &ids, from).into_iter().map(|c| (c, f.with_colour)).collect();
                self.apply(Command::MapColors { ids, table });
                f.fill = Some(f.with_colour);
            }
        }
        if retext {
            let ids = edit::find(&self.engine.doc, scope, &q);
            f.found = ids.len();
            let doc = &self.engine.doc;
            let cmds = ids.iter().filter_map(|&id| edit::replace_text(&doc.find(id)?.geometry, &f.text, &f.with_text).map(|geometry| Command::SetGeometry { id, geometry })).collect();
            self.apply(Command::Batch(cmds));
        }
        self.edit.find = open.then_some(f);
    }

    fn styles_window(&mut self, ctx: &egui::Context) {
        let mut open = self.edit.styles;
        if !open {
            return;
        }
        let mut cmds = vec![];
        let first = self.sel.first().and_then(|&id| self.engine.doc.find(id)).cloned();
        let mut select: Option<Vec<ShapeId>> = None;
        crate::ui_style::window("Styles").open(&mut open).default_width(320.0).show(ctx, |ui| {
            ui.heading("Object styles");
            ui.weak("Objects given a style change with it.");
            for st in &self.engine.doc.styles {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&st.name).strong());
                    ui.weak(format!("{} object{}", st.members.len(), if st.members.len() == 1 { "" } else { "s" }));
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Apply").small()).on_hover_text("The selection takes this style").clicked() {
                        cmds.push(Command::ApplyObjectStyle { name: st.name.clone(), ids: self.sel.clone() });
                    }
                    if ui.add_enabled(first.is_some(), egui::Button::new("Update").small()).on_hover_text("Take the selected object's fill, outline and transparency; every object using it changes").clicked() {
                        let s = ObjectStyle::from_shape(&st.name, first.as_ref().unwrap());
                        cmds.push(Command::SetObjectStyle { style: s });
                    }
                    if ui.small_button("Select").on_hover_text("Select the objects that use this style").clicked() {
                        select = Some(st.members.clone());
                    }
                    if ui.small_button("Delete").on_hover_text("Its objects keep how they look").clicked() {
                        cmds.push(Command::DeleteObjectStyle { name: st.name.clone() });
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.edit.style_name).on_hover_text("Name of a new style");
                if ui.add_enabled(first.is_some() && !self.edit.style_name.trim().is_empty(), egui::Button::new("New from Selection")).clicked() {
                    let s = ObjectStyle::from_shape(&self.edit.style_name, first.as_ref().unwrap());
                    let name = s.name.clone();
                    cmds.push(Command::SetObjectStyle { style: s });
                    cmds.push(Command::ApplyObjectStyle { name, ids: self.sel.clone() });
                    self.edit.style_name.clear();
                }
            });
            ui.separator();
            ui.heading("Colour styles");
            ui.weak("Change a colour here and it changes everywhere it is used.");
            for cs in &self.engine.doc.color_styles {
                ui.horizontal(|ui| {
                    ui.label(&cs.name);
                    let mut c = cs.color;
                    if cmyk_edit(ui, &mut c) {
                        cmds.push(Command::SetColorStyle { name: cs.name.clone(), color: c });
                    }
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Fill").small()).clicked() {
                        cmds.extend(self.sel.iter().map(|&id| Command::SetFill { id, fill: Fill::Solid(cs.color) }));
                    }
                    ui.menu_button("Harmony", |ui| {
                        ui.weak("New colour styles round this one's hue");
                        for (label, turns) in edit::HARMONIES {
                            if ui.button(label).clicked() {
                                for (k, deg) in turns.iter().enumerate() {
                                    cmds.push(Command::SetColorStyle { name: format!("{} {} {}", cs.name, label.split(' ').next().unwrap_or(label).to_lowercase(), k + 1), color: edit::turn_hue(cs.color, *deg) });
                                }
                                ui.close();
                            }
                        }
                    });
                    if ui.small_button("Delete").clicked() {
                        cmds.push(Command::DeleteColorStyle { name: cs.name.clone() });
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.edit.colour_name).on_hover_text("Name of a new colour style");
                let fill = first.as_ref().and_then(|s| match s.fill {
                    Fill::Solid(c) => Some(c),
                    _ => None,
                });
                if ui.add_enabled(fill.is_some() && !self.edit.colour_name.trim().is_empty(), egui::Button::new("From Selected Fill")).clicked() {
                    cmds.push(Command::SetColorStyle { name: std::mem::take(&mut self.edit.colour_name), color: fill.unwrap() });
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let doc = &self.engine.doc;
                if ui.add_enabled(!doc.styles.is_empty() || !doc.color_styles.is_empty(), egui::Button::new("Export Style Sheet...")).on_hover_text("Object and colour styles, to use in other drawings").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa styles", &["cvxstyles"]).set_file_name("styles.cvxstyles").save_file() {
                        let sheet = StyleSheet { object: doc.styles.iter().map(|s| ObjectStyle { members: vec![], ..s.clone() }).collect(), colour: doc.color_styles.clone() };
                        if let Err(e) = std::fs::write(p, serde_json::to_string_pretty(&sheet).unwrap()) {
                            self.status = e.to_string();
                        }
                    }
                }
                if ui.button("Import Style Sheet...").on_hover_text("Adds its styles; ones of the same name are replaced").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa styles", &["cvxstyles"]).pick_file() {
                        match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str::<StyleSheet>(&s).map_err(|e| e.to_string())) {
                            Ok(sheet) => {
                                cmds.extend(sheet.object.into_iter().map(|style| Command::SetObjectStyle { style }));
                                cmds.extend(sheet.colour.into_iter().map(|c| Command::SetColorStyle { name: c.name, color: c.color }));
                            }
                            Err(e) => self.status = format!("Not a style sheet: {e}"),
                        }
                    }
                }
            });
        });
        if let Some(ids) = select {
            self.sel = ids.into_iter().filter(|&id| self.engine.doc.find(id).is_some()).collect();
        }
        // A colour being dragged makes one undo step, like other property edits.
        let live = cmds.iter().all(|c| matches!(c, Command::SetColorStyle { .. })) && cmds.len() == 1 && ctx.input(|i| i.pointer.any_down());
        if live {
            self.preview(cmds.pop().unwrap());
        } else if !cmds.is_empty() {
            self.apply(Command::Batch(cmds));
        }
        self.edit.styles = open;
    }

    fn paste_special_window(&mut self, ctx: &egui::Context) {
        if !self.edit.paste_special {
            return;
        }
        let mut open = true;
        let mut chosen = None;
        crate::ui_style::window("Paste Special").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label("Give the selection the copied object's:");
            for (label, p) in [
                ("Fill", Props { fill: true, outline: false, effects: false }),
                ("Outline", Props { fill: false, outline: true, effects: false }),
                ("Transparency and shadow", Props { fill: false, outline: false, effects: true }),
                ("All of these", Props::ALL),
            ] {
                if ui.button(label).clicked() {
                    chosen = Some(p);
                }
            }
        });
        if let (Some(p), Some(src)) = (chosen, self.clipboard.first().cloned()) {
            let doc = &self.engine.doc;
            let cmds = self.sel.iter().filter_map(|&id| doc.find(id)).map(|t| Command::SetShape { id: t.id, shape: p.onto(&src, t) }).collect();
            self.apply(Command::Batch(cmds));
            open = false;
        }
        self.edit.paste_special = open;
    }

    fn palette_editor_window(&mut self, ctx: &egui::Context) {
        let mut open = self.edit.palette_editor;
        if !open {
            return;
        }
        let sel_cols = edit::colours_of(self.sel.iter().filter_map(|&id| self.engine.doc.find(id)));
        let Some((name, cols)) = &mut self.edit.palette else {
            self.edit.palette_editor = false;
            return;
        };
        crate::ui_style::window("Palette Editor").open(&mut open).default_width(360.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Palette name");
                ui.text_edit_singleline(name);
            });
            let mut remove = None;
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (i, (n, c)) in cols.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(n).desired_width(110.0));
                        cmyk_edit(ui, c);
                        if ui.small_button("×").on_hover_text("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if let Some(i) = remove {
                cols.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("Add Colour").clicked() {
                    cols.push(("New colour".into(), Color::cmyk(0.0, 0.0, 0.0, 0.2)));
                }
                if ui.add_enabled(!sel_cols.is_empty(), egui::Button::new("Add Selection's Colours")).clicked() {
                    for c in &sel_cols {
                        if !cols.iter().any(|(_, o)| edit::same_color(*o, *c)) {
                            cols.push((edit::colour_name(*c), *c));
                        }
                    }
                }
            });
            ui.weak("The palette strip shows this palette; save it from Tools > Colour Palettes.");
        });
        self.edit.palette_editor = open;
    }

    fn page_dialogs(&mut self, ctx: &egui::Context) {
        if let Some((page, mut name)) = self.edit.rename.take() {
            let (mut open, mut ok) = (true, false);
            crate::ui_style::window("Rename Page").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
                let r = ui.text_edit_singleline(&mut name);
                r.request_focus();
                ok = ui.button("OK").clicked() || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            if ok {
                self.apply(Command::RenamePage { page, name });
            } else if open {
                self.edit.rename = Some((page, name));
            }
        }
        if let Some((mut template, mut all)) = self.edit.page_number.take() {
            let (mut open, mut ok) = (true, false);
            crate::ui_style::window("Insert Page Number").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Text");
                    ui.text_edit_singleline(&mut template);
                });
                ui.weak("{page} is the page's number, {pages} how many there are; e.g. Page {page} of {pages}.");
                ui.radio_value(&mut all, false, "On this page");
                ui.radio_value(&mut all, true, "On all pages");
                ok = ui.button("Insert").clicked();
            });
            if ok {
                let doc = &self.engine.doc;
                let pages: Vec<usize> = if all { (0..doc.pages.len()).collect() } else { vec![self.page] };
                let cmds = pages
                    .into_iter()
                    .map(|page| {
                        let p = &doc.pages[page];
                        let layer = if page == self.page { self.layer } else { 0 };
                        // Bottom centre, 10 mm up, as CorelDRAW places it.
                        Command::InsertPageNumber { page, layer, at: Point::new(p.width / 2.0, p.height - 10.0 * MM), template: template.clone(), font: self.font.clone(), size: 10.0 }
                    })
                    .collect();
                self.apply(Command::Batch(cmds));
            } else if open {
                self.edit.page_number = Some((template, all));
            }
        }
    }

    /// Checks the selected text objects (all on the page when none are selected).
    pub fn start_spell_check(&mut self) {
        let doc = &self.engine.doc;
        let ids = if self.sel.is_empty() { first_text(doc, &doc.pages[self.page].inside(Rect::new(-1e9, -1e9, 1e9, 1e9))) } else { first_text(doc, &self.sel) };
        let language = match crate::spell::language() {
            Ok(l) => l,
            Err(e) => return self.status = e,
        };
        let mut items = vec![];
        for id in ids {
            match spell_misses(doc.find(id)) {
                Ok(m) => items.extend(m.into_iter().map(|m| (id, m))),
                Err(e) => return self.status = e,
            }
        }
        if items.is_empty() {
            self.status = format!("Spell check ({language}): no misspellings found");
            return;
        }
        self.edit.spell = Some(SpellDialog { items, at: 0, language, typed: None });
    }

    /// Puts `with` in place of flagged word `i`, shifting the later words of that text.
    fn spell_replace(&mut self, d: &mut SpellDialog, with: &str) {
        let (id, m) = d.items[d.at].clone();
        let Some(Geometry::Text { text, font, size, spans, align, wrap, para }) = self.engine.doc.find(id).map(|s| s.geometry.clone()) else { return };
        let runs = curvexa_core::text::replace(&curvexa_core::text::runs(&text, &spans), m.start..m.start + m.len, with);
        let styled = !spans.is_empty();
        let geometry = Geometry::Text { text: curvexa_core::text::plain(&runs), font, size, spans: if styled { runs } else { vec![] }, align, wrap, para };
        self.apply(Command::SetGeometry { id, geometry });
        let delta = with.chars().count() as isize - m.len as isize;
        for (oid, later) in d.items.iter_mut().skip(d.at + 1) {
            if *oid == id && later.start > m.start {
                later.start = (later.start as isize + delta) as usize;
            }
        }
    }

    fn spell_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.edit.spell.take() else { return };
        let mut open = true;
        let (id, m) = d.items[d.at].clone();
        let context = match self.engine.doc.find(id).map(|s| &s.geometry) {
            Some(Geometry::Text { text, spans, .. }) => {
                let chars: Vec<char> = curvexa_core::text::plain(&curvexa_core::text::runs(text, spans)).chars().collect();
                let a = m.start.saturating_sub(30);
                let b = (m.start + m.len + 30).min(chars.len());
                Some((chars[a..m.start].iter().collect::<String>(), chars[(m.start + m.len).min(chars.len())..b].iter().collect::<String>()))
            }
            _ => None,
        };
        let mut action: Option<Result<String, &str>> = None; // Ok(replacement) or Err(what to do)
        let mut typed = d.typed.take().unwrap_or_else(|| m.suggestions.first().cloned().unwrap_or_else(|| m.word.clone()));
        crate::ui_style::window("Spell Check").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.weak(format!("{} of {} · {}", d.at + 1, d.items.len(), d.language));
            if let Some((before, after)) = &context {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("…{}", before.replace('\n', " ")));
                    ui.label(egui::RichText::new(&m.word).strong().color(egui::Color32::RED));
                    ui.label(format!("{}…", after.replace('\n', " ")));
                });
            }
            if m.delete {
                ui.label("Repeated word.");
                if ui.button("Delete It").clicked() {
                    action = Some(Ok(String::new()));
                }
            }
            if !m.suggestions.is_empty() {
                ui.label("Change to:");
                ui.horizontal_wrapped(|ui| {
                    for s in &m.suggestions {
                        if ui.button(s).clicked() {
                            action = Some(Ok(s.clone()));
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut typed);
                if ui.button("Replace").clicked() {
                    action = Some(Ok(typed.clone()));
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Skip").clicked() {
                    action = Some(Err("skip"));
                }
                if ui.button("Ignore All").on_hover_text("Until Curvexa closes").clicked() {
                    action = Some(Err("ignore"));
                }
                if ui.button("Add to Dictionary").on_hover_text("Adds the word to your own dictionary, used by other programs too").clicked() {
                    action = Some(Err("add"));
                }
            });
        });
        self.sel = vec![id];
        let acted = action.is_some();
        match action {
            Some(Ok(with)) => self.spell_replace(&mut d, &with),
            Some(Err(what)) if what != "skip" => {
                let r = if what == "add" && !curvexa_core::dirs::fenced() { crate::spell::add(&m.word) } else { crate::spell::ignore(&m.word) };
                if let Err(e) = r {
                    self.status = e;
                }
                // The same word further on needs no more attention.
                let w = m.word.clone();
                let keep: Vec<_> = d.items.drain(d.at + 1..).filter(|(_, x)| x.word != w).collect();
                d.items.extend(keep);
            }
            _ => {}
        }
        if acted {
            d.at += 1;
        } else {
            d.typed = Some(typed);
        }
        if d.at >= d.items.len() {
            self.status = "Spell check finished".into();
        } else if open {
            self.edit.spell = Some(d);
        }
    }

    fn stats_window(&mut self, ctx: &egui::Context) {
        let mut open = self.edit.stats;
        crate::ui_style::window("Text Statistics").open(&mut open).resizable(false).show(ctx, |ui| {
            let doc = &self.engine.doc;
            let ids = if self.sel.is_empty() { first_text(doc, &doc.shapes().map(|s| s.id).collect::<Vec<_>>()) } else { first_text(doc, &self.sel) };
            let mut fonts = std::collections::BTreeSet::new();
            let (mut words, mut chars, mut lines) = (0, 0, 0);
            for id in &ids {
                let Some(s) = doc.find(*id) else { continue };
                let Some((runs, font, ..)) = s.geometry.text_runs() else { continue };
                // Count wrapped lines as lines.
                let shown = curvexa_core::text::plain(&runs).replace(curvexa_core::text::LINE_ENDS, "\n").replace(curvexa_core::text::GAP_JUMP, " ");
                let (w, c, l) = edit::text_stats(&shown);
                (words, chars, lines) = (words + w, chars + c, lines + l);
                fonts.insert(font.to_string());
                fonts.extend(runs.iter().filter_map(|r| r.font.clone()));
            }
            ui.label(format!("{} text object{} {}", ids.len(), if ids.len() == 1 { "" } else { "s" }, if self.sel.is_empty() { "in the document" } else { "selected" }));
            egui::Grid::new("stats").show(ui, |ui| {
                for (k, v) in [("Lines", lines), ("Words", words), ("Characters (without spaces)", chars)] {
                    ui.label(k);
                    ui.label(v.to_string());
                    ui.end_row();
                }
            });
            ui.label(format!("Fonts: {}", fonts.into_iter().collect::<Vec<_>>().join(", ")));
        });
        self.edit.stats = open;
    }
}

/// The flagged words of a text object, by character index into its stored text
/// (optional hyphens are left out while checking, so hyphenated words still match).
fn spell_misses(s: Option<&Shape>) -> Result<Vec<crate::spell::Miss>, String> {
    let Some(Geometry::Text { text, spans, .. }) = s.map(|s| &s.geometry) else { return Ok(vec![]) };
    let plain = curvexa_core::text::plain(&curvexa_core::text::runs(text, spans));
    let (mut clean, mut back) = (String::new(), vec![]);
    for (i, c) in plain.chars().enumerate() {
        if c != '\u{AD}' {
            clean.push(match c {
                '\u{2028}' => '\n',
                c => c,
            });
            back.push(i);
        }
    }
    back.push(plain.chars().count());
    let mut found = crate::spell::check(&clean)?;
    // Grammar rules, where the spelling checker has nothing to say about the same words.
    let more: Vec<_> = crate::spell::grammar(&clean).into_iter().filter(|g| !found.iter().any(|m| m.start < g.start + g.len && g.start < m.start + m.len)).collect();
    found.extend(more);
    found.sort_by_key(|m| m.start);
    Ok(found
        .into_iter()
        .map(|mut m| {
            let (a, b) = (back[m.start], back[m.start + m.len]);
            (m.start, m.len) = (a, b - a);
            m
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_builder_highlights_erases_and_skips_groups() {
        let mut app = App::default();
        let sq = |app: &mut App, x: f64| {
            let mut s = curvexa_core::Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, kurbo::Affine::translate((x, 0.0)));
            (s.fill, s.even_odd) = (Fill::Solid(Color::BLACK), true);
            app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0]
        };
        let (a, b) = (sq(&mut app, 0.0), sq(&mut app, 10.0));
        // Hovering over the overlap highlights just that area.
        app.builder_hover(Point::new(15.0, 10.0), false);
        assert_eq!(app.shaping.builder_hint.1.len(), 1);
        // Erasing all of a's own part and the overlap leaves b's remainder, drops a from the selection.
        app.sel = vec![a, b];
        app.shaping.builder_erase = true;
        app.build_shapes(&[Point::new(5.0, 10.0), Point::new(15.0, 10.0)]);
        assert!(app.engine.doc.find(a).is_none());
        assert!(!app.sel.contains(&a));
        assert!(!app.engine.doc.find(b).unwrap().even_odd);
        // Bitmaps and text on the layer are left alone when nothing is selected.
        let img = app.apply(Command::AddShape { page: 0, layer: 0, shape: curvexa_core::Shape::new(Geometry::Image { w: 20.0, h: 20.0, png: std::sync::Arc::from(curvexa_trace::Bitmap { w: 2, h: 2, rgba: vec![255; 16] }.png()) }, kurbo::Affine::translate((200.0, 0.0))) })[0];
        let over = sq(&mut app, 210.0);
        app.sel.clear();
        app.shaping.builder_erase = false;
        app.build_shapes(&[Point::new(215.0, 10.0)]);
        assert!(matches!(app.engine.doc.find(img).unwrap().geometry, Geometry::Image { .. }), "the bitmap stays a bitmap");
        let _ = over;
        // Hovering over empty canvas finds nothing.
        app.builder_hover(Point::new(500.0, 500.0), false);
        assert!(app.shaping.builder_hint.1.is_empty());
        // A group is left alone.
        let c = sq(&mut app, 100.0);
        let d = sq(&mut app, 110.0);
        let g = app.apply(Command::Group { ids: vec![c, d] })[0];
        app.sel = vec![g];
        app.build_shapes(&[Point::new(115.0, 10.0)]);
        assert!(matches!(app.engine.doc.find(g).unwrap().geometry, Geometry::Group(_)));
    }

    fn rect(app: &mut App, x: f64) -> ShapeId {
        let shape = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((x, 100.0)));
        app.apply(Command::AddShape { page: 0, layer: 0, shape })[0]
    }

    #[test]
    fn eyedropper_and_copy_properties() {
        let mut app = App::default();
        let (a, b, c) = (rect(&mut app, 0.0), rect(&mut app, 100.0), rect(&mut app, 200.0));
        let red = Fill::Solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
        app.apply(Command::SetFill { id: a, fill: red.clone() });
        app.tool = Tool::Eyedropper;
        assert!(app.edit_click(Point::new(10.0, 110.0), 1.0, false), "samples");
        app.edit_click(Point::new(100.0, 110.0), 1.0, false); // on its outline (no fill yet)
        assert_eq!(app.engine.doc.find(b).unwrap().fill, red);
        // Copy Properties From: the selection takes the clicked object's look.
        app.tool = Tool::Pick;
        app.sel = vec![c];
        app.edit.copy_from = Some(Props::ALL);
        app.edit_click(Point::new(10.0, 110.0), 1.0, false);
        assert_eq!(app.engine.doc.find(c).unwrap().fill, red);
        assert!(app.edit.copy_from.is_none());
    }

    #[test]
    fn three_point_tools_take_a_drag_and_a_click() {
        let mut app = App::default();
        app.tool = Tool::Ellipse3;
        app.edit.three = Some((Point::new(100.0, 100.0), Point::new(200.0, 100.0)));
        app.snap_objects = false;
        app.snap_guides = false;
        app.edit_click(Point::new(150.0, 130.0), 1.0, false);
        let b = app.engine.doc.bbox_of(&app.sel).unwrap();
        assert!((b.width() - 100.0).abs() < 1e-6 && (b.height() - 60.0).abs() < 1e-6, "{b:?}");
        // The Callout tool: the drag gives the tip and the bend, the click where the text goes.
        app.set_tool(Tool::Callout3);
        app.edit.three = Some((Point::new(100.0, 300.0), Point::new(140.0, 260.0)));
        app.edit_click(Point::new(200.0, 260.0), 1.0, false);
        let Geometry::Dimension(d) = &app.engine.doc.find(app.sel[0]).unwrap().geometry else { panic!() };
        assert_eq!(d.points.iter().map(|a| a.at).collect::<Vec<_>>(), vec![Point::new(100.0, 300.0), Point::new(140.0, 260.0), Point::new(200.0, 260.0)]);
        let b = app.engine.doc.bbox_of(&app.sel).unwrap();
        assert!(b.x0 < 101.0 && b.x1 > 200.0, "the leader and its text reach past the third point: {b:?}");
    }

    #[test]
    fn spell_check_skips_optional_hyphens_and_replaces() {
        if crate::spell::language().is_err() {
            return;
        }
        let mut app = App::default();
        let geometry = Geometry::Text { text: "Hy\u{AD}phen\u{AD}ation of teh ice".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() };
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(geometry, Affine::IDENTITY) })[0];
        app.sel = vec![id];
        app.start_spell_check();
        let d = app.edit.spell.as_mut().expect("one word flagged");
        assert_eq!(d.items.len(), 1, "the hyphenated word passes");
        assert_eq!((d.items[0].1.start, d.items[0].1.len), (17, 3));
        let mut d = app.edit.spell.take().unwrap();
        app.spell_replace(&mut d, "the");
        let Some(Geometry::Text { text, .. }) = app.engine.doc.find(id).map(|s| &s.geometry) else { panic!() };
        assert_eq!(text, "Hy\u{AD}phen\u{AD}ation of the ice");
    }

    #[test]
    fn smart_guides_line_up_edges() {
        let mut app = App::default();
        let a = rect(&mut app, 0.0);
        let _b = rect(&mut app, 100.0);
        app.sel = vec![a];
        app.zoom = 1.0;
        // Moving a down-right by almost the gap: its left edge lands on b's left edge.
        let d = app.smart_move(kurbo::Vec2::new(98.5, 30.0));
        assert_eq!(d.x, 100.0);
        assert!(!app.edit.smart_lines.is_empty());
        app.edit.smart_guides = false;
        assert_eq!(app.smart_move(kurbo::Vec2::new(98.5, 30.0)).x, 98.5);
    }

    #[test]
    fn outline_to_object_and_join() {
        let mut app = App::default();
        let a = rect(&mut app, 0.0);
        app.sel = vec![a];
        app.outline_to_object();
        // No fill: the rectangle is replaced by its outline shape.
        assert_eq!(app.engine.doc.shapes().count(), 1);
        assert!(matches!(app.engine.doc.shapes().next().unwrap().fill, Fill::Solid(_)));
        // Two lines meeting become one curve.
        let mut l = |x0: f64, x1: f64| {
            let mut p = kurbo::BezPath::new();
            p.move_to((x0, 0.0));
            p.line_to((x1, 0.0));
            app.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Path(p), Affine::IDENTITY) })[0]
        };
        let (x, y) = (l(0.0, 10.0), l(10.0, 20.0));
        app.sel = vec![x, y];
        app.join_curves();
        assert_eq!(app.sel, vec![x]);
        assert!(app.engine.doc.find(y).is_none());
        let Geometry::Path(p) = &app.engine.doc.find(x).unwrap().geometry else { panic!() };
        assert_eq!(edit::subpaths(p).len(), 1);
    }
}

/// A style sheet file (.cvxstyles): object styles (without their members) and colour styles.
#[derive(serde::Serialize, serde::Deserialize)]
struct StyleSheet {
    object: Vec<ObjectStyle>,
    colour: Vec<curvexa_core::edit::ColorStyle>,
}
