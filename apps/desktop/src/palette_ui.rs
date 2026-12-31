//! The command palette (Ctrl+Shift+P): type part of a command's name and
//! press Enter. Lists the shortcut actions (with their keys), every tool and
//! the main windows.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::view_ui::{Action, ACTIONS};
use crate::{App, TOOLS};
use crate::canvas::Tool;
use eframe::egui;

#[derive(Clone, Copy)]
enum Item {
    Action(Action),
    Tool(Tool),
    Window(&'static str),
}

/// Windows the palette can open (name; how they are opened is in `open_window`).
const WINDOWS: [&str; 17] = [
    "Options", "Page Sorter", "Thesaurus", "Calendar Wizard", "Colour Chart Creator", "File Converter", "Project Timer", "Page Number Settings", "Encode Text", "Undo History", "Find and Replace", "Fonts Used", "QuickCorrect", "Paragraph Formatting", "Capture Screen", "Spell Check", "Check for Updates",
];

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    query: String,
    pick: usize,
}

/// How well `name` matches `q`: its letters in order (case ignored); earlier
/// and closer together is better. None if they are not all there.
pub fn score(name: &str, q: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let mut at = 0;
    let (mut gaps, mut first) = (0i32, None);
    for c in q.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let i = (at..name.len()).find(|&i| name[i] == c)?;
        first.get_or_insert(i);
        gaps += (i - at) as i32;
        at = i + 1;
    }
    Some(1000 - gaps * 3 - first.unwrap_or(0) as i32)
}

impl Palette {
    pub fn show(&mut self) {
        *self = Palette { open: true, ..Default::default() };
    }
}

impl App {
    fn palette_items(&self) -> Vec<(String, String, Item)> {
        let mut v: Vec<(String, String, Item)> = ACTIONS.iter().map(|(a, name, _)| (name.to_string(), self.keys_of(*a), Item::Action(*a))).collect();
        // A tool that also has a shortcut action of the same name is listed once (with its keys).
        let tools: Vec<_> = TOOLS.iter().map(|(t, name, _)| (format!("{name} tool"), String::new(), Item::Tool(*t))).filter(|t| !v.iter().any(|a| a.0.eq_ignore_ascii_case(&t.0))).collect();
        v.extend(tools);
        v.extend(WINDOWS.iter().map(|w| (format!("{w}..."), String::new(), Item::Window(w))));
        v
    }

    fn open_window(&mut self, w: &str, ctx: &egui::Context) {
        match w {
            "Options" => self.options_open = true,
            "Page Sorter" => self.sorter.open = true,
            "Thesaurus" => self.open_thesaurus(),
            "Calendar Wizard" => self.open_calendar(),
            "Colour Chart Creator" => self.extras.chart = Some(6),
            "File Converter" => self.extras.converter = Some(crate::wizards_ui::Converter::new()),
            "Project Timer" => self.extras.timer.open = true,
            "Page Number Settings" => self.extras.numbering = Some(self.engine.doc.page_numbering),
            "Encode Text" => self.extras.encode = Some(0),
            "Undo History" => self.edit.history = true,
            "Find and Replace" => self.open_find(),
            "Fonts Used" => self.text_tools.fonts_window = true,
            "QuickCorrect" => self.text_tools.quick_window = true,
            "Paragraph Formatting" => self.text_tools.para_window = true,
            "Capture Screen" => self.start_capture(ctx),
            "Spell Check" => self.start_spell_check(),
            "Check for Updates" => self.check_for_updates(),
            _ => {}
        }
    }

    pub fn palette_window(&mut self, ctx: &egui::Context) {
        // The keymap opens it; the same keys close it again.
        if self.palette.open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::P)) {
            self.palette.open = false;
        }
        // Screenshot mode: CURVEXA_SHOT_PALETTE=<query> shows the palette with that search.
        if ctx.cumulative_frame_nr() == 2 {
            if let Ok(q) = std::env::var("CURVEXA_SHOT_PALETTE") {
                (self.palette.open, self.palette.query) = (true, q);
            }
        }
        if !self.palette.open {
            return;
        }
        let items = self.palette_items();
        let mut hits: Vec<(i32, usize)> = items.iter().enumerate().filter_map(|(i, it)| score(&it.0, &self.palette.query).map(|s| (s, i))).collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        hits.truncate(12);
        let (up, down, enter, esc) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if down {
            self.palette.pick = (self.palette.pick + 1).min(hits.len().saturating_sub(1));
        }
        if up {
            self.palette.pick = self.palette.pick.saturating_sub(1);
        }
        let mut chosen = None;
        egui::Area::new(egui::Id::unique("palette"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 90.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(460.0);
                    let r = ui.add(egui::TextEdit::singleline(&mut self.palette.query).hint_text("Type a command, tool or window...").desired_width(f32::INFINITY));
                    r.request_focus();
                    if r.changed() {
                        self.palette.pick = 0;
                    }
                    ui.add_space(4.0);
                    for (row, &(_, i)) in hits.iter().enumerate() {
                        let (name, keys, item) = &items[i];
                        let (rect, resp) = crate::ui_style::list_row(ui, 24.0, row == self.palette.pick, egui::Sense::click());
                        ui.painter().text(rect.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), crate::ui_style::TEXT);
                        if !keys.is_empty() {
                            ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, keys, egui::FontId::proportional(11.5), crate::ui_style::MUTED);
                        }
                        if resp.clicked() {
                            chosen = Some(*item);
                        }
                    }
                    if hits.is_empty() {
                        ui.weak("Nothing matches.");
                    }
                });
            });
        if enter {
            chosen = hits.get(self.palette.pick).map(|&(_, i)| items[i].2);
        }
        if let Some(item) = chosen {
            self.palette.open = false;
            match item {
                Item::Action(a) => self.run_action(a),
                Item::Tool(t) => self.set_tool(t),
                Item::Window(w) => self.open_window(w, ctx),
            }
        } else if esc {
            self.palette.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn fuzzy_matching() {
        assert!(score("Convert to Curves", "ctc").is_some());
        assert!(score("Convert to Curves", "xyz").is_none());
        assert!(score("Group", "gro") > score("Ungroup", "gro"));
    }
}
