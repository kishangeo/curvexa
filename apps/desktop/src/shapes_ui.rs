//! Perfect shapes and complex stars (tools), ellipse pies and arcs (property
//! bar), and the Transformations docker (position, rotate, scale and mirror,
//! size, skew; on the objects or on copies).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::canvas::Tool;
use crate::{App, MM};
use curvexa_core::perfect::{self, FAMILIES};
use curvexa_core::{Command, Geometry, Shape};
use eframe::egui::{self};
use crate::ui_style::DragValue;
use kurbo::{Affine, Rect};

#[derive(Clone, Copy, PartialEq)]
pub enum TfTab {
    Position,
    Rotate,
    Scale,
    Size,
    Skew,
}

pub struct ShapesState {
    pub family: usize,
    pub shape: usize,
    pub star_points: u32,
    pub star_skip: u32,
    pub pie: (f64, f64),
    pub tf: Option<TfTab>,
    /// Transformations: the two values (meaning by tab), relative, copies, mirror flags.
    pub tf_v: [f64; 2],
    pub tf_relative: bool,
    pub tf_copies: u32,
    pub tf_mirror: (bool, bool),
}

impl Default for ShapesState {
    fn default() -> Self {
        ShapesState { family: 0, shape: 0, star_points: 9, star_skip: 2, pie: (0.0, 270.0), tf: None, tf_v: [0.0, 0.0], tf_relative: true, tf_copies: 0, tf_mirror: (false, false) }
    }
}

impl App {
    /// The Perfect Shape and Complex Star tools' object for a drag over `r`.
    pub fn creating_shapes(&self, r: Rect) -> Option<Shape> {
        let st = &self.shapes;
        match self.tool {
            Tool::PerfectShape => {
                let (fam, names) = FAMILIES[st.family];
                let p = perfect::perfect(fam, names[st.shape.min(names.len() - 1)], r)?;
                Some(Shape::new(Geometry::Path(p), Affine::IDENTITY))
            }
            Tool::ComplexStar => {
                let p = perfect::complex_star(st.star_points, st.star_skip, r.width() / 2.0, r.height() / 2.0);
                let mut s = Shape::new(Geometry::Path(p), Affine::translate(r.center().to_vec2()));
                s.even_odd = true;
                Some(s)
            }
            _ => None,
        }
    }

    pub fn shapes_props(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.shapes;
        match self.tool {
            Tool::PerfectShape => {
                egui::ComboBox::from_id_salt("pf_family").selected_text(FAMILIES[st.family].0).show_ui(ui, |ui| {
                    for (i, (f, _)) in FAMILIES.iter().enumerate() {
                        if ui.selectable_value(&mut st.family, i, *f).clicked() {
                            st.shape = 0;
                        }
                    }
                });
                let names = FAMILIES[st.family].1;
                egui::ComboBox::from_id_salt("pf_shape").selected_text(names[st.shape.min(names.len() - 1)]).show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut st.shape, i, *n);
                    }
                });
                ui.separator();
            }
            Tool::ComplexStar => {
                ui.label("Points");
                ui.add(DragValue::new(&mut st.star_points).range(5..=100));
                ui.label("Sharpness");
                ui.add(DragValue::new(&mut st.star_skip).range(2..=(st.star_points.max(5) - 1) / 2)).on_hover_text("How many points along each line jumps");
                ui.separator();
            }
            _ => {}
        }
        // Ellipses, pies and arcs: the three buttons and the two angles of CorelDRAW's property bar.
        // The object stays an ellipse underneath, so it can be changed back or re-cut at any time.
        let doc = &self.engine.doc;
        let ell: Vec<(curvexa_core::ShapeId, f64, f64, Option<(f64, f64, bool)>)> = self.sel.iter().filter_map(|&id| match doc.find(id)?.geometry {
            Geometry::Ellipse { rx, ry } => Some((id, rx, ry, None)),
            Geometry::Pie { rx, ry, start, end, arc } => Some((id, rx, ry, Some((start, end, arc)))),
            _ => None,
        }).collect();
        if matches!(self.tool, Tool::Pick | Tool::Shape | Tool::Ellipse) && !ell.is_empty() {
            let now = ell[0].3;
            let (mut a, mut b) = now.map_or(self.shapes.pie, |n| (n.0, n.1));
            let mut kind: Option<Option<bool>> = None;
            for (label, k, tip) in [("Ellipse", None, "The whole ellipse"), ("Pie", Some(false), "A wedge between the two angles"), ("Arc", Some(true), "Only the curved edge between the two angles")] {
                if ui.add(egui::Button::selectable(now.map(|n| n.2) == k, label)).on_hover_text(tip).clicked() {
                    kind = Some(k);
                }
            }
            ui.label("From");
            let ca = ui.add(DragValue::new(&mut a).range(-360.0..=360.0).suffix("°")).on_hover_text("Starting angle (0 = right, anticlockwise)").changed();
            ui.label("to");
            let cb = ui.add(DragValue::new(&mut b).range(-360.0..=360.0).suffix("°")).on_hover_text("Ending angle").changed();
            let swap = ui.button("\u{21C4}").on_hover_text("Change direction: the other part of the ellipse").clicked();
            if swap {
                (a, b) = (b, a);
            }
            self.shapes.pie = (a, b);
            let kind = kind.or(((ca || cb || swap) && now.is_some()).then(|| now.map(|n| n.2)));
            if let Some(k) = kind {
                let cmds = ell
                    .iter()
                    .map(|&(id, rx, ry, _)| Command::SetGeometry { id, geometry: k.map_or(Geometry::Ellipse { rx, ry }, |arc| Geometry::Pie { rx, ry, start: a, end: b, arc }) })
                    .collect();
                self.apply(Command::Batch(cmds));
            }
            ui.separator();
        }
    }

    pub fn transformations_window(&mut self, ctx: &egui::Context) {
        let Some(mut tab) = self.shapes.tf else { return };
        let mut open = true;
        let mut apply = false;
        let b = self.engine.doc.bbox_of(&self.sel);
        crate::ui_style::window("Transformations").open(&mut open).resizable(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (t, n) in [(TfTab::Position, "Position"), (TfTab::Rotate, "Rotate"), (TfTab::Scale, "Scale and Mirror"), (TfTab::Size, "Size"), (TfTab::Skew, "Skew")] {
                    if ui.selectable_value(&mut tab, t, n).clicked() {
                        let st = &mut self.shapes;
                        st.tf_v = match t {
                            TfTab::Scale => [100.0, 100.0],
                            TfTab::Size => b.map_or([10.0, 10.0], |b| [b.width() / MM, b.height() / MM]),
                            _ => [0.0, 0.0],
                        };
                    }
                }
            });
            let st = &mut self.shapes;
            let (l0, l1, unit) = match tab {
                TfTab::Position => ("X", "Y", " mm"),
                TfTab::Rotate => ("Angle", "", "°"),
                TfTab::Scale => ("Width", "Height", " %"),
                TfTab::Size => ("Width", "Height", " mm"),
                TfTab::Skew => ("Horizontal", "Vertical", "°"),
            };
            ui.horizontal(|ui| {
                ui.label(l0);
                ui.add(DragValue::new(&mut st.tf_v[0]).speed(0.5).suffix(unit));
                if !l1.is_empty() {
                    ui.label(l1);
                    ui.add(DragValue::new(&mut st.tf_v[1]).speed(0.5).suffix(unit));
                }
            });
            if tab == TfTab::Position {
                ui.checkbox(&mut st.tf_relative, "Relative position (a move by), else to that place");
            }
            if tab == TfTab::Scale {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut st.tf_mirror.0, "Mirror ↔");
                    ui.checkbox(&mut st.tf_mirror.1, "Mirror ↕");
                });
            }
            ui.horizontal(|ui| {
                ui.label("Copies");
                ui.add(DragValue::new(&mut st.tf_copies).range(0..=500)).on_hover_text("0: change the objects themselves; more: that many copies, each a step further");
            });
            apply = ui.add_enabled(b.is_some(), egui::Button::new("Apply")).clicked();
        });
        if apply {
            if let Some(b) = b {
                self.apply_transformation(tab, b);
            }
        }
        self.shapes.tf = open.then_some(tab);
    }

    /// The step the Transformations docker applies (about the selection's centre).
    pub fn transformation_step(&self, tab: TfTab, b: Rect) -> Affine {
        let st = &self.shapes;
        let c = b.center();
        let about = |m: Affine| Affine::translate(c.to_vec2()) * m * Affine::translate(-c.to_vec2());
        let [v0, v1] = st.tf_v;
        match tab {
            TfTab::Position => {
                if st.tf_relative { Affine::translate((v0 * MM, v1 * MM)) } else { Affine::translate((v0 * MM - b.x0, v1 * MM - b.y0)) }
            }
            // Anticlockwise, as CorelDRAW counts.
            TfTab::Rotate => Affine::rotate_about(-v0.to_radians(), c),
            TfTab::Scale => about(Affine::scale_non_uniform(v0 / 100.0 * if st.tf_mirror.0 { -1.0 } else { 1.0 }, v1 / 100.0 * if st.tf_mirror.1 { -1.0 } else { 1.0 })),
            TfTab::Size => about(Affine::scale_non_uniform(v0 * MM / b.width().max(1e-9), v1 * MM / b.height().max(1e-9))),
            TfTab::Skew => about(Affine::new([1.0, -v1.to_radians().tan(), -v0.to_radians().tan(), 1.0, 0.0, 0.0])),
        }
    }

    fn apply_transformation(&mut self, tab: TfTab, b: Rect) {
        let step = self.transformation_step(tab, b);
        let copies = self.shapes.tf_copies;
        if copies == 0 {
            let cmd = self.each(|id| Command::Transform { id, by: step });
            self.apply(cmd);
            return;
        }
        let doc = &self.engine.doc;
        let mut cmds = vec![];
        let mut acc = Affine::IDENTITY;
        for _ in 0..copies {
            acc = step * acc;
            for &id in &self.sel {
                let (Some(s), Some((page, layer))) = (doc.find(id), self.locate(id)) else { continue };
                let mut c = s.clone();
                c.transform = acc * c.transform;
                cmds.push(Command::AddShape { page, layer, shape: c });
            }
        }
        let made = self.apply(Command::Batch(cmds));
        if !made.is_empty() {
            self.sel = made;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;

    #[test]
    fn transformations_make_copies_step_by_step() {
        let mut app = App::default();
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((100.0, 100.0))) })[0];
        app.sel = vec![id];
        app.shapes.tf_v = [10.0, 0.0];
        app.shapes.tf_copies = 3;
        let b = app.engine.doc.bbox_of(&app.sel).unwrap();
        app.apply_transformation(TfTab::Position, b);
        assert_eq!(app.engine.doc.shapes().count(), 4);
        let last = app.engine.doc.bbox_of(&app.sel[2..]).unwrap();
        assert!((last.x0 - (100.0 + 30.0 * MM)).abs() < 0.6, "third copy 30 mm along: {last:?}");
        // Rotation anticlockwise about the centre.
        app.shapes.tf_v = [90.0, 0.0];
        let r = app.transformation_step(TfTab::Rotate, Rect::new(0.0, 0.0, 10.0, 10.0));
        let q = r * Point::new(10.0, 5.0);
        assert!((q - Point::new(5.0, 0.0)).hypot() < 1e-9, "right edge goes to the top: {q:?}");
    }

    #[test]
    fn perfect_shape_and_star_tools() {
        let mut app = App::default();
        app.tool = Tool::PerfectShape;
        app.shapes.family = 1;
        let s = app.creating_shapes(Rect::new(0.0, 0.0, 100.0, 50.0)).unwrap();
        assert_eq!(s.bbox().width(), 100.0);
        app.tool = Tool::ComplexStar;
        let st = app.creating_shapes(Rect::new(0.0, 0.0, 100.0, 100.0)).unwrap();
        assert!(st.even_odd && (st.bbox().center() - Point::new(50.0, 50.0)).hypot() < 6.0);
    }
}
