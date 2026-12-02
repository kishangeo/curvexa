//! Effect presets (Effects > Presets): ready-made drop shadows, contours,
//! blends, extrusions and transparencies, plus the user's own (fills too), kept in
//! %APPDATA%\Curvexa\presets.json.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use curvexa_core::contour::Direction;
use curvexa_core::extrude::Kind;
use curvexa_core::{Color, Command, Geometry, Shadow, Shape};
use eframe::egui;
use serde::{Deserialize, Serialize};

/// The settings a preset carries, by effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Preset {
    Shadow(Shadow),
    Contour { dir: Direction, steps: u32, gap: f64 },
    Blend { steps: u32, accel: f64 },
    Extrude { kind: Kind, depth: f64 },
    /// A saved fill (uniform, fountain, pattern, texture ...).
    Fill(curvexa_core::Fill),
    /// Uniform transparency and an optional fade.
    Transparency { opacity: f64, fade: Option<curvexa_core::Fade> },
}

impl Preset {
    fn kind(&self) -> &'static str {
        match self {
            Preset::Shadow(_) => "Drop shadow",
            Preset::Contour { .. } => "Contour",
            Preset::Blend { .. } => "Blend",
            Preset::Extrude { .. } => "Extrude",
            Preset::Fill(_) => "Fill",
            Preset::Transparency { .. } => "Transparency",
        }
    }

    /// The preset an object's own effect makes, if it has one.
    pub fn of(s: &Shape) -> Option<Preset> {
        Some(match &s.geometry {
            Geometry::Contour { dir, steps, gap, .. } => Preset::Contour { dir: *dir, steps: *steps, gap: *gap },
            Geometry::Blend { steps, accel, .. } => Preset::Blend { steps: *steps, accel: *accel },
            Geometry::Extrude { kind, depth, .. } => Preset::Extrude { kind: *kind, depth: *depth },
            _ => Preset::Shadow(s.shadow.clone()?),
        })
    }
}

pub fn builtin() -> Vec<(String, Preset)> {
    let shadow = |dx: f64, dy: f64, blur: f64, opacity: f64| Preset::Shadow(Shadow { dx: dx * MM, dy: dy * MM, blur: blur * MM, opacity, color: Color::BLACK, ..Default::default() });
    [
        ("Small", shadow(1.0, 1.0, 0.7, 0.5)),
        ("Medium", shadow(2.0, 2.0, 1.5, 0.5)),
        ("Large soft", shadow(3.0, 3.0, 4.0, 0.4)),
        ("Lifted", shadow(0.0, 3.0, 3.5, 0.35)),
        ("Glow", shadow(0.0, 0.0, 3.0, 0.7)),
        ("Hard", shadow(1.5, 1.5, 0.0, 0.6)),
        ("Outline, 3 × 2 mm", Preset::Contour { dir: Direction::Outside, steps: 3, gap: 2.0 * MM }),
        ("Inside, 5 × 1 mm", Preset::Contour { dir: Direction::Inside, steps: 5, gap: 1.0 * MM }),
        ("Rings to centre, 1 mm", Preset::Contour { dir: Direction::Center, steps: 1, gap: 1.0 * MM }),
        ("Single outline, 1 mm", Preset::Contour { dir: Direction::Outside, steps: 1, gap: 1.0 * MM }),
        ("5 steps", Preset::Blend { steps: 5, accel: 0.0 }),
        ("20 steps", Preset::Blend { steps: 20, accel: 0.0 }),
        ("Smooth (100 steps)", Preset::Blend { steps: 100, accel: 0.0 }),
        ("20 steps, bunched at the end", Preset::Blend { steps: 20, accel: 0.6 }),
        ("Shallow", Preset::Extrude { kind: Kind::Perspective, depth: 0.1 }),
        ("Deep", Preset::Extrude { kind: Kind::Perspective, depth: 0.5 }),
        ("Parallel block", Preset::Extrude { kind: Kind::Parallel, depth: 0.2 }),
        ("Towards the viewer", Preset::Extrude { kind: Kind::FrontPerspective, depth: 0.25 }),
        ("Half see-through", Preset::Transparency { opacity: 0.5, fade: None }),
        ("Fade out to the right", Preset::Transparency { opacity: 1.0, fade: Some(curvexa_core::Fade { radial: false, angle: 0.0, start: 1.0, end: 0.0 }) }),
        ("Fade out at the edges", Preset::Transparency { opacity: 1.0, fade: Some(curvexa_core::Fade { radial: true, angle: 0.0, start: 1.0, end: 0.0 }) }),
    ]
    .into_iter()
    .map(|(n, p)| (n.to_string(), p))
    .collect()
}

fn store() -> Option<std::path::PathBuf> {
    Some(curvexa_core::dirs::config()?.join("presets.json"))
}

pub fn load_user() -> Vec<(String, Preset)> {
    store().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_user(list: &[(String, Preset)]) -> Result<(), String> {
    let p = store().ok_or("no settings folder")?;
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(p, serde_json::to_string_pretty(list).unwrap()).map_err(|e| e.to_string())
}

#[derive(Default)]
pub struct PresetState {
    /// The user's presets, read once.
    user: Option<Vec<(String, Preset)>>,
    /// The Save Preset window: the name being typed and what it saves.
    saving: Option<(String, Preset)>,
}

impl App {
    /// Puts `p` on the selection: a shadow, a contour or extrusion (made if
    /// missing), or new steps for blends. One undo step.
    pub fn apply_preset(&mut self, p: &Preset) {
        let doc = &self.engine.doc;
        let mut first = vec![];
        let mut then = vec![];
        for s in self.sel.iter().filter_map(|&id| doc.find(id)) {
            let id = s.id;
            match (p, &s.geometry) {
                (Preset::Shadow(sh), _) => first.push(Command::SetShadow { id, shadow: Some(sh.clone()) }),
                (Preset::Contour { dir, steps, gap }, Geometry::Contour { base, fill, line, opts, .. }) => {
                    then.push(Command::SetGeometry { id, geometry: Geometry::Contour { base: base.clone(), dir: *dir, steps: *steps, gap: *gap, fill: *fill, line: *line, opts: *opts } })
                }
                (Preset::Contour { dir, steps, gap }, _) => first.push(Command::MakeContour { id, dir: *dir, steps: *steps, gap: *gap, fill: None, line: None }),
                (Preset::Blend { steps, accel }, Geometry::Blend { start, end, color_accel, opts, .. }) => {
                    then.push(Command::SetGeometry { id, geometry: Geometry::Blend { start: start.clone(), end: end.clone(), steps: *steps, accel: *accel, color_accel: *color_accel, opts: opts.clone() } })
                }
                (Preset::Extrude { .. }, Geometry::Extrude { .. }) => then.push(Command::Batch(vec![])),
                (Preset::Extrude { .. }, _) => first.push(Command::MakeExtrude { id }),
                (Preset::Fill(fill), _) => first.push(Command::SetFill { id, fill: fill.clone() }),
                (Preset::Transparency { opacity, fade }, _) => {
                    first.push(Command::SetOpacity { id, opacity: *opacity });
                    first.push(Command::SetFade { id, fade: *fade });
                }
                _ => {}
            }
        }
        if first.is_empty() && then.is_empty() {
            self.status = format!("{} presets need {}", p.kind(), if matches!(p, Preset::Blend { .. }) { "a selected blend" } else { "a selection" });
            return;
        }
        let ids = self.sel.clone();
        let made = !first.is_empty();
        if made {
            self.apply(Command::Batch(first));
        }
        // Extrusions take the preset's kind and depth once they exist.
        if let Preset::Extrude { kind, depth } = p {
            let doc = &self.engine.doc;
            then = ids
                .iter()
                .filter_map(|&id| match &doc.find(id)?.geometry {
                    Geometry::Extrude { base, vp, faces, rotation, light, bevel, .. } => Some(Command::SetGeometry { id, geometry: Geometry::Extrude { base: base.clone(), kind: *kind, vp: *vp, depth: *depth, faces: faces.clone(), rotation: *rotation, light: light.clone(), bevel: *bevel } }),
                    _ => None,
                })
                .collect();
        }
        if !then.is_empty() {
            let cmd = Command::Batch(then);
            // Made just now: the settings join that undo step.
            let r = if made {
                self.engine.amend(cmd)
            } else {
                self.engine.apply(cmd)
            };
            if let Err(e) = r {
                self.status = e;
            }
        }
    }

    pub fn presets_menu(&mut self, ui: &mut egui::Ui) {
        let user = self.presets.user.get_or_insert_with(load_user).clone();
        let all: Vec<(String, Preset, bool)> = builtin().into_iter().map(|(n, p)| (n, p, false)).chain(user.into_iter().map(|(n, p)| (n, p, true))).collect();
        for kind in ["Drop shadow", "Contour", "Blend", "Extrude", "Fill", "Transparency"] {
            ui.menu_button(kind, |ui| {
                for (name, p, mine) in all.iter().filter(|e| e.1.kind() == kind) {
                    let label = if *mine { format!("★ {name}") } else { name.clone() };
                    let r = ui.add_enabled(!self.sel.is_empty(), egui::Button::new(label));
                    if r.clicked() {
                        self.apply_preset(p);
                    }
                    if *mine {
                        r.context_menu(|ui| {
                            if ui.button("Delete Preset").clicked() {
                                let list: Vec<_> = self.presets.user.take().unwrap_or_default().into_iter().filter(|(n, q)| !(n == name && q == p)).collect();
                                if let Err(e) = save_user(&list) {
                                    self.status = e;
                                }
                                self.presets.user = Some(list);
                            }
                        });
                    }
                }
            });
        }
        ui.separator();
        let first = self.sel.first().and_then(|&id| self.engine.doc.find(id)).cloned();
        let effect = first.as_ref().and_then(Preset::of);
        if ui.add_enabled(effect.is_some(), egui::Button::new("Save Selection's Effect as Preset...")).on_hover_text("Its shadow, contour, blend or extrusion settings; right-click your presets to delete them").clicked() {
            self.presets.saving = Some((String::new(), effect.unwrap()));
        }
        let fill = first.as_ref().map(|s| s.fill.clone()).filter(|f| *f != curvexa_core::Fill::None);
        if ui.add_enabled(fill.is_some(), egui::Button::new("Save Selection's Fill as Preset...")).clicked() {
            self.presets.saving = Some((String::new(), Preset::Fill(fill.unwrap())));
        }
        if ui.add_enabled(first.is_some(), egui::Button::new("Save Selection's Transparency as Preset...")).clicked() {
            let s = first.unwrap();
            self.presets.saving = Some((String::new(), Preset::Transparency { opacity: s.opacity, fade: s.fade }));
        }
    }

    pub fn presets_window(&mut self, ctx: &egui::Context) {
        let Some((mut name, preset)) = self.presets.saving.take() else { return };
        let (mut open, mut ok) = (true, false);
        crate::ui_style::window("Save Preset").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut name).request_focus();
            });
            ok = ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Save")).clicked();
        });
        if ok {
            let mut list = self.presets.user.take().unwrap_or_else(load_user);
            list.push((name.trim().to_string(), preset));
            if let Err(e) = save_user(&list) {
                self.status = e;
            }
            self.presets.user = Some(list);
        } else if open {
            self.presets.saving = Some((name, preset));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Fill, ShapeId};
    use kurbo::Affine;

    fn square(app: &mut App) -> ShapeId {
        let mut s = Shape::new(Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 }, Affine::translate((100.0, 100.0)));
        s.fill = Fill::Solid(Color::BLACK);
        app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0]
    }

    #[test]
    fn presets_apply_and_read_back() {
        let mut app = App::default();
        let id = square(&mut app);
        app.sel = vec![id];
        let all = builtin();
        let get = |n: &str| all.iter().find(|e| e.0 == n).unwrap().1.clone();
        app.apply_preset(&get("Glow"));
        assert_eq!(app.engine.doc.find(id).unwrap().shadow.as_ref().unwrap().dx, 0.0);
        let deep = get("Deep");
        app.apply_preset(&deep);
        let s = app.engine.doc.find(id).unwrap();
        assert_eq!(Preset::of(s), Some(deep), "made and set in one go");
        let n = app.engine.history().0.len();
        app.apply_preset(&get("Parallel block"));
        assert_eq!(app.engine.history().0.len(), n + 1);
        assert!(matches!(app.engine.doc.find(id).unwrap().geometry, Geometry::Extrude { kind: Kind::Parallel, .. }));
        // A preset survives the trip through the presets file format.
        let json = serde_json::to_string(&builtin()).unwrap();
        assert_eq!(serde_json::from_str::<Vec<(String, Preset)>>(&json).unwrap(), builtin());
        // Fill and transparency presets.
        let red = Fill::Solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
        app.apply_preset(&Preset::Fill(red.clone()));
        app.apply_preset(&get("Fade out to the right"));
        let s = app.engine.doc.find(id).unwrap();
        assert_eq!(s.fill, red);
        assert!(s.fade.is_some_and(|f| f.end == 0.0));
    }
}
