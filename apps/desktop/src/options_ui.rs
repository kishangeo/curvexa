//! Tools > Options: the everyday settings in one window, and Save Settings
//! as Default (kept in %APPDATA%\Curvexa\options.json, read at start-up).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use eframe::egui::{self};
use crate::ui_style::DragValue;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Arrow-key nudge (Shift: ten times, Ctrl: a tenth), mm.
    pub nudge_mm: f64,
    /// How far Duplicate places the copy, mm.
    pub duplicate_mm: f64,
    /// Autosave of unsaved work for crash recovery, seconds.
    pub autosave_secs: u64,
    pub grid_mm: f64,
    pub snap_grid: bool,
    pub snap_guides: bool,
    pub snap_objects: bool,
    pub smart_guides: bool,
    pub quick_correct: bool,
    /// Object data shown as hints under the pointer.
    pub hints: bool,
    /// The mouse wheel zooms instead of scrolling (Ctrl+wheel then scrolls).
    pub wheel_zooms: bool,
    pub font: String,
}

impl Default for Options {
    fn default() -> Self {
        Options { nudge_mm: 2.54, duplicate_mm: 2.54, autosave_secs: 60, grid_mm: 5.0, snap_grid: false, snap_guides: true, snap_objects: true, smart_guides: true, quick_correct: true, hints: true, wheel_zooms: false, font: "Arial".into() }
    }
}

fn file() -> Option<std::path::PathBuf> {
    Some(curvexa_core::dirs::config()?.join("options.json"))
}

/// The settings saved as default, if any.
pub fn load() -> Option<Options> {
    serde_json::from_slice(&std::fs::read(file()?).ok()?).ok()
}

impl App {
    pub fn options(&self) -> Options {
        Options {
            nudge_mm: self.nudge / MM,
            duplicate_mm: self.duplicate_offset / MM,
            autosave_secs: self.autosave_secs,
            grid_mm: self.grid_mm,
            snap_grid: self.snap_grid,
            snap_guides: self.snap_guides,
            snap_objects: self.snap_objects,
            smart_guides: self.edit.smart_guides,
            quick_correct: self.text_tools.quick,
            hints: self.extras.hints,
            wheel_zooms: self.wheel_zooms,
            font: self.font.clone(),
        }
    }

    pub fn set_options(&mut self, o: &Options) {
        self.nudge = o.nudge_mm.max(0.001) * MM;
        self.duplicate_offset = o.duplicate_mm * MM;
        self.autosave_secs = o.autosave_secs.max(10);
        self.grid_mm = o.grid_mm.max(0.01);
        (self.snap_grid, self.snap_guides, self.snap_objects) = (o.snap_grid, o.snap_guides, o.snap_objects);
        self.edit.smart_guides = o.smart_guides;
        self.text_tools.quick = o.quick_correct;
        self.extras.hints = o.hints;
        self.wheel_zooms = o.wheel_zooms;
        if !o.font.trim().is_empty() {
            self.font = o.font.clone();
        }
    }

    pub fn options_window(&mut self, ctx: &egui::Context) {
        if !self.options_open {
            return;
        }
        let mut o = self.options();
        let before = o.clone();
        let mut open = true;
        let mut save = false;
        crate::ui_style::window("Options").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            let mm = |ui: &mut egui::Ui, v: &mut f64, lo: f64, hi: f64| ui.add(DragValue::new(v).range(lo..=hi).speed(0.05).suffix(" mm"));
            ui.label(egui::RichText::new("Edit").strong());
            egui::Grid::new("opt_edit").num_columns(2).show(ui, |ui| {
                ui.label("Nudge distance");
                mm(ui, &mut o.nudge_mm, 0.01, 100.0).on_hover_text(&*crate::ui_style::keys("Arrow keys; Shift moves ten times as far, Ctrl a tenth"));
                ui.end_row();
                ui.label("Duplicate offset");
                mm(ui, &mut o.duplicate_mm, 0.0, 100.0);
                ui.end_row();
                ui.label("Default font");
                ui.text_edit_singleline(&mut o.font);
                ui.end_row();
            });
            ui.separator();
            ui.label(egui::RichText::new("Snapping and guides").strong());
            egui::Grid::new("opt_snap").num_columns(2).show(ui, |ui| {
                ui.label("Grid spacing");
                mm(ui, &mut o.grid_mm, 0.1, 1000.0);
                ui.end_row();
            });
            ui.checkbox(&mut o.snap_grid, "Snap to grid (and show it)");
            ui.checkbox(&mut o.snap_guides, "Snap to guidelines and the page");
            ui.checkbox(&mut o.snap_objects, "Snap to objects (corners, centres, nodes)");
            ui.checkbox(&mut o.smart_guides, "Smart (dynamic) guides while moving");
            ui.separator();
            ui.label(egui::RichText::new("Text and workspace").strong());
            ui.checkbox(&mut o.quick_correct, "QuickCorrect as you type");
            ui.checkbox(&mut o.hints, "Object data as hints under the pointer");
            ui.checkbox(&mut o.wheel_zooms, "Mouse wheel zooms").on_hover_text(&*crate::ui_style::keys("Off: the wheel and touchpad scroll the page, Shift+wheel scrolls sideways, Ctrl+wheel or a pinch zooms. On: the wheel zooms about the pointer"));
            ui.horizontal(|ui| {
                ui.label("Save unsaved work for recovery every");
                ui.add(DragValue::new(&mut o.autosave_secs).range(10..=3600).suffix(" s"));
            });
            ui.separator();
            ui.horizontal(|ui| {
                save = ui.button("Save Settings as Default").on_hover_text("Used every time Curvexa starts").clicked();
                if ui.button("Reset").on_hover_text("Curvexa's own defaults").clicked() {
                    o = Options::default();
                }
            });
        });
        if o != before {
            self.set_options(&o);
        }
        if save {
            let r = file().ok_or_else(|| "no settings folder".to_string()).and_then(|p| {
                std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
                std::fs::write(&p, serde_json::to_vec_pretty(&o).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
            });
            self.status = match r {
                Ok(()) => "Settings saved as default".into(),
                Err(e) => format!("Could not save settings: {e}"),
            };
        }
        self.options_open = open;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn options_round_trip_through_the_app() {
        let mut app = crate::App::default();
        let mut o = app.options();
        o.nudge_mm = 1.0;
        o.snap_grid = true;
        app.set_options(&o);
        assert_eq!(app.options(), o);
        assert!((app.nudge - crate::MM).abs() < 1e-9);
    }
}
