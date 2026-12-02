//! Text > Thesaurus: look a word up (online, on request) and swap it into the
//! selected text.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_core::{Command, Geometry};
use curvexa_script::thesaurus;
use eframe::egui;
use std::sync::{Arc, Mutex};

type Reply = Arc<Mutex<Option<Result<Vec<String>, String>>>>;

#[derive(Default)]
pub struct Thesaurus {
    pub open: bool,
    word: String,
    rel: usize,
    /// The word the results are for, and the results.
    results: Option<(String, Result<Vec<String>, String>)>,
    pending: Option<(String, Reply)>,
}

impl App {
    pub fn open_thesaurus(&mut self) {
        // Start from the selected text when it is a single word.
        if let Some(Geometry::Text { text, .. }) = self.sel.first().and_then(|&id| self.engine.doc.find(id)).map(|s| &s.geometry) {
            let t = text.trim();
            if !t.is_empty() && !t.contains(char::is_whitespace) {
                self.thesaurus.word = t.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
            }
        }
        self.thesaurus.open = true;
    }

    pub fn thesaurus_window(&mut self, ctx: &egui::Context) {
        if !self.thesaurus.open {
            return;
        }
        if let Some((w, slot)) = &self.thesaurus.pending {
            let done = slot.lock().unwrap().take();
            match done {
                Some(r) => {
                    self.thesaurus.results = Some((w.clone(), r));
                    self.thesaurus.pending = None;
                }
                None => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
            }
        }
        let mut open = true;
        let mut pick = None;
        crate::ui_style::window("Thesaurus").open(&mut open).default_width(300.0).show(ctx, |ui| {
            let t = &mut self.thesaurus;
            let mut go = false;
            ui.horizontal(|ui| {
                go |= ui.text_edit_singleline(&mut t.word).lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                go |= ui.add_enabled(t.pending.is_none(), egui::Button::new("Look Up")).clicked();
            });
            ui.horizontal(|ui| {
                for (i, (name, _)) in thesaurus::RELATIONS.iter().enumerate() {
                    ui.selectable_value(&mut t.rel, i, *name);
                }
            });
            ui.weak("Looks the word up at api.datamuse.com; only the word is sent.");
            if go && t.pending.is_none() && !t.word.trim().is_empty() {
                let (word, rel) = (t.word.trim().to_string(), thesaurus::RELATIONS[t.rel].1);
                let slot: Reply = Default::default();
                let out = slot.clone();
                let w = word.clone();
                std::thread::spawn(move || *out.lock().unwrap() = Some(thesaurus::lookup(&w, rel)));
                t.pending = Some((word, slot));
            }
            if t.pending.is_some() {
                ui.spinner();
            }
            ui.separator();
            match &t.results {
                Some((w, Ok(words))) if words.is_empty() => {
                    ui.label(format!("Nothing found for \u{201c}{w}\u{201d}."));
                }
                Some((w, Ok(words))) => {
                    ui.label(format!("Click one to put it in place of \u{201c}{w}\u{201d} in the selected text:"));
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for word in words {
                                if ui.button(word).clicked() {
                                    pick = Some((w.clone(), word.clone()));
                                }
                            }
                        });
                    });
                }
                Some((_, Err(e))) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                None => {}
            }
        });
        if let Some((from, to)) = pick {
            let doc = &self.engine.doc;
            let cmds: Vec<Command> = self.sel.iter().filter_map(|&id| Some(Command::SetGeometry { id, geometry: curvexa_core::edit::replace_text(&doc.find(id)?.geometry, &from, &to)? })).collect();
            if cmds.is_empty() {
                self.status = format!("Select the text holding \u{201c}{from}\u{201d} to replace it; \u{201c}{to}\u{201d} is shown for reference");
            } else {
                self.apply(Command::Batch(cmds));
                self.status = format!("\u{201c}{from}\u{201d} replaced with \u{201c}{to}\u{201d}");
            }
            self.thesaurus.word = to;
        }
        self.thesaurus.open = open;
    }
}
