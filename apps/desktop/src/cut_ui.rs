//! Object > Cutting: CutContour lines, registration marks, nesting, the box
//! generator, and the cutter output window (PLT / G-code).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use curvexa_core::cutting::{self, CREASE, CUT_CONTOUR, DIE_CUT};
use curvexa_core::{Command, Shape};
use curvexa_io::hpgl::{CutOptions, GcodeOptions};
use eframe::egui::{self};
use crate::ui_style::DragValue;
use kurbo::Affine;

#[derive(Default)]
pub struct CutState {
    /// Box generator: inside width, depth, height (mm).
    boxgen: Option<[f64; 3]>,
    /// Cutter output window: cut options, G-code options, router (not laser).
    output: Option<(CutOptions, GcodeOptions, bool)>,
}

impl App {
    pub fn cutting_menu(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Make CutContour Line")).on_hover_text("Outline in the CutContour spot ink, hairline, overprinting: what print-and-cut devices cut").clicked() {
            let cmd = cutting::make_cut_contour(&self.engine.doc, &self.sel);
            self.apply(cmd);
        }
        if ui.button("Add Registration Marks").on_hover_text("Four marks round the selection (or everything on the page) for a cutter's optical eye").clicked() {
            let ids: Vec<_> = if self.sel.is_empty() { self.engine.doc.pages[self.page].layers.iter().flat_map(|l| l.shapes.iter().map(|s| s.id)).collect() } else { self.sel.clone() };
            if let Some(b) = self.engine.doc.bbox_of(&ids) {
                let shape = cutting::registration_marks(b);
                self.apply(Command::AddShape { page: self.page, layer: self.layer, shape });
            }
        }
        if ui.add_enabled(self.sel.len() > 1, egui::Button::new("Nest Selection on Page")).on_hover_text("Packs the selected objects into rows across the page, 3 mm apart").clicked() {
            let cmd = cutting::nest(&self.engine.doc, self.page, &self.sel, 3.0 * MM);
            self.apply(cmd);
        }
        ui.separator();
        if ui.button("Box Generator...").clicked() {
            self.cut.boxgen = Some([60.0, 40.0, 120.0]);
        }
        if ui.button("Cutter Output (PLT / G-code)...").clicked() {
            let has_contour = self.engine.doc.inks.iter().any(|i| i.name.eq_ignore_ascii_case(CUT_CONTOUR));
            let cut = CutOptions { overcut_mm: 1.0, only_ink: has_contour.then(|| CUT_CONTOUR.to_string()), ..Default::default() };
            self.cut.output = Some((cut, GcodeOptions::default(), false));
        }
    }

    /// The box generator's dieline, with its Die Cut and Crease inks added if needed.
    fn add_box(&mut self, dims: [f64; 3]) {
        let mut cmds = vec![];
        let mut doc = self.engine.doc.clone();
        let mut colour = |name: &str| {
            let (add, c) = cutting::role_colour(&doc, name);
            if let Some(Command::AddInk { name, cmyk }) = &add {
                // So the second ink gets the next id.
                let id = doc.inks.iter().map(|i| i.id + 1).max().unwrap_or(1);
                doc.inks.push(curvexa_core::Ink { id, name: name.clone(), cmyk: *cmyk });
            }
            cmds.extend(add);
            c
        };
        let (cut, crease) = (colour(DIE_CUT), colour(CREASE));
        let mut shape: Shape = cutting::tuck_box(dims[0], dims[1], dims[2], cut, crease);
        shape.transform = Affine::translate((20.0 * MM, 20.0 * MM)) * shape.transform;
        cmds.push(Command::AddShape { page: self.page, layer: self.layer, shape });
        let ids = self.apply(Command::Batch(cmds));
        if let Some(&id) = ids.last() {
            self.sel = vec![id];
        }
    }

    pub fn cut_ui(&mut self, ctx: &egui::Context) {
        if let Some(mut dims) = self.cut.boxgen.take() {
            let (mut open, mut make) = (true, false);
            crate::ui_style::window("Box Generator").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.label("Reverse tuck-end carton, inside sizes:");
                for (v, name) in dims.iter_mut().zip(["Width", "Depth", "Height"]) {
                    ui.horizontal(|ui| {
                        ui.label(name);
                        ui.add(DragValue::new(v).range(10.0..=1000.0).suffix(" mm"));
                    });
                }
                ui.weak("Cuts go in the Die Cut spot ink, folds dashed in Crease.");
                make = ui.button("Create").clicked();
            });
            if make {
                self.add_box(dims);
            } else if open {
                self.cut.boxgen = Some(dims);
            }
        }
        if let Some((mut c, mut g, mut router)) = self.cut.output.take() {
            let (mut open, mut export) = (true, None);
            crate::ui_style::window("Cutter Output").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                let mut only = c.only_ink.is_some();
                if ui.checkbox(&mut only, "Only CutContour lines").changed() {
                    c.only_ink = only.then(|| CUT_CONTOUR.to_string());
                }
                ui.horizontal(|ui| {
                    ui.label("Overcut");
                    ui.add(DragValue::new(&mut c.overcut_mm).range(0.0..=10.0).speed(0.1).suffix(" mm"));
                    ui.label("Knife offset");
                    ui.add(DragValue::new(&mut c.knife_offset_mm).range(0.0..=2.0).speed(0.01).suffix(" mm"));
                });
                ui.horizontal(|ui| {
                    let mut weed = c.weed_box_mm.is_some();
                    if ui.checkbox(&mut weed, "Weeding box").changed() {
                        c.weed_box_mm = weed.then_some(5.0);
                    }
                    if let Some(m) = &mut c.weed_box_mm {
                        ui.add(DragValue::new(m).range(0.0..=50.0).suffix(" mm"));
                    }
                });
                if ui.button("Export PLT (HPGL)...").clicked() {
                    export = Some("plt");
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.radio_value(&mut router, false, "Laser");
                    ui.radio_value(&mut router, true, "CNC router");
                });
                ui.horizontal(|ui| {
                    ui.label("Feed");
                    ui.add(DragValue::new(&mut g.feed).range(10.0..=20000.0).suffix(" mm/min"));
                    ui.label("Passes");
                    ui.add(DragValue::new(&mut g.passes).range(1..=50));
                });
                ui.horizontal(|ui| {
                    if router {
                        let mut d = g.depth_mm.unwrap_or(3.0);
                        ui.label("Depth");
                        ui.add(DragValue::new(&mut d).range(0.1..=100.0).speed(0.1).suffix(" mm"));
                        g.depth_mm = Some(d);
                        ui.label("Safe Z");
                        ui.add(DragValue::new(&mut g.safe_z_mm).range(0.5..=100.0).suffix(" mm"));
                    } else {
                        g.depth_mm = None;
                        ui.label("Power (S)");
                        ui.add(DragValue::new(&mut g.power).range(0.0..=1000.0));
                    }
                });
                if ui.button("Export G-code...").clicked() {
                    export = Some("gcode");
                }
            });
            if let Some(ext) = export {
                let other = if ext == "gcode" { "nc" } else { "hpgl" };
                if let Some(p) = rfd::FileDialog::new().add_filter(ext.to_uppercase(), &[ext, other]).set_file_name(format!("cut.{ext}")).save_file() {
                    let doc = &self.engine.doc;
                    let res = if ext == "plt" { curvexa_io::hpgl::to_hpgl_with(doc, self.page, &c) } else { curvexa_io::hpgl::to_gcode(doc, self.page, &c, &g) };
                    self.status = match res.and_then(|s| std::fs::write(&p, s).map_err(|e| e.to_string())) {
                        Ok(()) => format!("Exported {}", p.display()),
                        Err(e) => format!("Export failed: {e}"),
                    };
                }
            }
            if open {
                self.cut.output = Some((c, g, router));
            }
        }
    }
}
