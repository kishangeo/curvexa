//! Tools menu: script editor, run script, macro recording, plugins.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use eframe::egui;
use std::path::Path;

#[derive(Default)]
pub struct Scripting {
    /// The script editor's text, while its window is open.
    editor: Option<String>,
    /// What the last run printed (or its error).
    log: Vec<String>,
    /// The selection when recording began.
    rec_selection: Vec<curvexa_core::ShapeId>,
    /// The AI Draw window, while open.
    ai: Option<AiDraw>,
}

/// AI Draw: a description goes to Claude (only when asked), a script comes back for review.
pub struct AiDraw {
    description: String,
    /// The user's own key: from ANTHROPIC_API_KEY or typed here; kept in memory only.
    key: String,
    waiting: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    script: String,
    error: Option<String>,
}

impl App {
    pub fn ai_ui(&mut self, ctx: &egui::Context) {
        let Some(mut a) = self.scripting.ai.take() else { return };
        if let Some(rx) = &a.waiting {
            match rx.try_recv() {
                Ok(r) => {
                    a.waiting = None;
                    match r {
                        Ok(s) => (a.script, a.error) = (s, None),
                        Err(e) => a.error = Some(e),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
                Err(_) => a.waiting = None,
            }
        }
        let (mut open, mut ask, mut run) = (true, false, false);
        crate::ui_style::window("AI Draw (Claude)").default_width(520.0).open(&mut open).show(ctx, |ui| {
            ui.label("Describe what to draw. Claude writes a script; you check it, then run it (one undo step).");
            ui.add(egui::TextEdit::multiline(&mut a.description).desired_rows(3).desired_width(f32::INFINITY).hint_text("e.g. a 5 x 4 grid of circles shading from blue to green"));
            ui.horizontal(|ui| {
                ui.label("Anthropic API key");
                ui.add(egui::TextEdit::singleline(&mut a.key).password(true).desired_width(260.0));
            });
            ui.weak(format!("Sent to Anthropic ({}): your description, the page size and the script reference. Not your drawing. The key stays in memory only.", curvexa_script::ai::MODEL));
            ui.horizontal(|ui| {
                let busy = a.waiting.is_some();
                ask = ui.add_enabled(!busy && !a.description.trim().is_empty() && !a.key.trim().is_empty(), egui::Button::new("Ask Claude")).clicked();
                if busy {
                    ui.spinner();
                    ui.label("Writing...");
                }
            });
            if let Some(e) = &a.error {
                ui.colored_label(egui::Color32::from_rgb(200, 30, 30), e);
            }
            if !a.script.is_empty() {
                ui.separator();
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut a.script).code_editor().desired_width(f32::INFINITY));
                });
                run = ui.button("▶ Run this script").clicked();
            }
        });
        if ask {
            let (tx, rx) = std::sync::mpsc::channel();
            let (d, k) = (a.description.clone(), a.key.trim().to_string());
            let page = &self.engine.doc.pages[self.page];
            let (w, h) = (page.width, page.height);
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(curvexa_script::ai::draft(&d, &k, w, h));
                ctx2.request_repaint();
            });
            (a.waiting, a.error) = (Some(rx), None);
        }
        if run {
            self.run_script(&a.script, "AI Draw");
        }
        if open {
            self.scripting.ai = Some(a);
        }
    }

    pub fn open_ai_draw(&mut self) {
        let key = std::env::var("ANTHROPIC_API_KEY").unwrap_or_default();
        self.scripting.ai.get_or_insert(AiDraw { description: String::new(), key, waiting: None, script: String::new(), error: None });
    }

    /// Runs a script on the document; the whole run is one undo step.
    pub fn run_script(&mut self, source: &str, name: &str) {
        match curvexa_script::run(&self.engine.doc, self.page, self.layer, &self.sel, source) {
            Ok(out) => {
                self.engine.replace(out.doc);
                self.page = out.page;
                self.stay_on_a_page();
                self.sel = out.selection.into_iter().filter(|&id| self.engine.doc.find(id).is_some()).collect();
                self.status = out.log.last().cloned().unwrap_or_else(|| format!("Ran {name}"));
                self.scripting.log = out.log;
            }
            Err(e) => {
                self.status = format!("{name}: {e}");
                self.scripting.log = vec![e];
            }
        }
    }

    fn run_script_file(&mut self, p: &Path) {
        let name = p.file_stem().map_or("script".into(), |s| s.to_string_lossy().into_owned());
        match std::fs::read_to_string(p) {
            Ok(src) => self.run_script(&src, &name),
            Err(e) => self.status = format!("Could not read {}: {e}", p.display()),
        }
    }

    pub fn tools_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Script Editor...").clicked() {
            self.scripting.editor.get_or_insert_with(|| "// Draws a row of stars. Units are points; mm(10) is 10 mm.\nfor i in 0..5 {\n    let s = star(mm(20) + i * 60.0, mm(40), 25.0, 5, 0.4);\n    fill(s, \"#ffcc00\");\n}\n".into());
        }
        if ui.button("AI Draw (Claude)...").on_hover_text("Describe a drawing; Claude writes a script for you to check and run. Uses your own Anthropic API key").clicked() {
            self.open_ai_draw();
        }
        if ui.button("Run Script...").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa script", &["rhai"]).pick_file() {
                self.run_script_file(&p);
            }
        }
        ui.separator();
        if self.engine.recording.is_none() {
            if ui.button("Start Recording Macro").on_hover_text("Everything you do from now on is recorded, until you stop").clicked() {
                self.engine.recording = Some(vec![]);
                self.scripting.rec_selection = self.sel.clone();
                self.status = "Recording a macro...".into();
            }
        } else if ui.button("Stop Recording and Save Macro...").clicked() {
            let rec = self.engine.recording.take().unwrap_or_default();
            let src = curvexa_script::macro_source(&rec, &self.scripting.rec_selection);
            if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa script", &["rhai"]).set_file_name("macro.rhai").save_file() {
                self.status = match std::fs::write(&p, src) {
                    Ok(()) => format!("Saved a macro of {} step(s) to {}", rec.len(), p.display()),
                    Err(e) => format!("Could not save the macro: {e}"),
                };
            }
        }
        ui.separator();
        ui.menu_button("Plugins", |ui| {
            let found = curvexa_script::plugins();
            if found.is_empty() {
                ui.weak("No plugins installed");
            }
            for (name, path) in found {
                if ui.button(name).on_hover_text(path.display().to_string()).clicked() {
                    self.run_script_file(&path);
                }
            }
            ui.separator();
            if ui.button("Open Plugins Folder").on_hover_text("Put .rhai scripts here; they appear in this menu").clicked() {
                if let Some(d) = curvexa_script::plugin_dirs().pop() {
                    let _ = std::fs::create_dir_all(&d);
                    curvexa_core::dirs::reveal(&d);
                }
            }
        });
    }

    pub fn script_ui(&mut self, ctx: &egui::Context) {
        let Some(mut src) = self.scripting.editor.take() else { return };
        let (mut open, mut run) = (true, false);
        crate::ui_style::window("Script Editor").default_size([560.0, 420.0]).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                run = ui.button("▶ Run").on_hover_text(&*crate::ui_style::keys("Ctrl+Enter. The whole run is one undo step")).clicked();
                if ui.button("Open...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa script", &["rhai"]).pick_file() {
                        src = std::fs::read_to_string(&p).unwrap_or_else(|e| format!("// {e}"));
                    }
                }
                if ui.button("Save...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa script", &["rhai"]).set_file_name("script.rhai").save_file() {
                        if let Err(e) = std::fs::write(&p, &src) {
                            self.status = format!("Could not save: {e}");
                        }
                    }
                }
                ui.menu_button("Help", |ui| {
                    ui.label(egui::RichText::new(curvexa_script::HELP).monospace());
                });
            });
            run |= ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut src).code_editor().desired_width(f32::INFINITY).desired_rows(14));
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("script_log").max_height(90.0).show(ui, |ui| {
                for line in &self.scripting.log {
                    ui.monospace(line);
                }
            });
        });
        if run {
            self.run_script(&src, "Script");
        }
        if open {
            self.scripting.editor = Some(src);
        }
    }
}
