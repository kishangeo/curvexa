//! Technical drawing in the editor: the Dimension and Connector tools,
//! their property bar, symmetry, and barcode / QR code insertion.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use crate::canvas::Tool;
use curvexa_core::technical::{self, Anchor, Connector, DimKind, Dimension, Route};
use curvexa_core::{Command, Geometry, Shape};
use eframe::egui::{self, ComboBox};
use crate::ui_style::DragValue;
use kurbo::{Affine, Point};

pub struct TechState {
    pub dim_kind: DimKind,
    pub route: Route,
    /// The barcode / QR window: (symbology index, or None for QR; data).
    code: Option<(Option<usize>, String)>,
    /// Dimension tool in segment mode: a click measures the curve segment under it.
    pub segment: bool,
    /// Horizontal or vertical, whichever way the drag mostly runs.
    pub hv: bool,
    /// The Shape tool chosen as the Anchor Editing tool.
    pub anchors: bool,
}

impl Default for TechState {
    fn default() -> Self {
        TechState { dim_kind: DimKind::Parallel, route: Route::RightAngle, code: None, segment: false, hv: false, anchors: false }
    }
}

impl App {
    /// `p` attached to the object under it (not another dimension or connector), else free.
    pub fn anchor_at(&self, p: Point) -> Anchor {
        let page = &self.engine.doc.pages[self.page];
        let tol = 3.0 / self.zoom;
        page.hit(p, tol)
            .and_then(|id| self.engine.doc.find(id))
            .filter(|s| !matches!(s.geometry, Geometry::Dimension(_) | Geometry::Connector(_)))
            .map_or(Anchor::free(p), |s| Anchor::on(s, p))
    }

    /// Segment dimension: a parallel dimension between the end nodes of the
    /// segment of the object under `p` nearest to it (attached to them).
    pub fn segment_dimension(&mut self, p: Point) {
        let page = &self.engine.doc.pages[self.page];
        let Some(shape) = page.hit(p, 4.0 / self.zoom).and_then(|id| self.engine.doc.find(id)).filter(|s| !matches!(s.geometry, Geometry::Dimension(_) | Geometry::Connector(_))) else {
            self.status = "Click on a segment of a curve or shape".into();
            return;
        };
        let path = shape.to_path();
        let seg = path.segments().min_by(|a, b| {
            let d = |s: &kurbo::PathSeg| (kurbo::ParamCurveNearest::nearest(s, p, 0.1).distance_sq).sqrt();
            d(a).total_cmp(&d(b))
        });
        let Some(seg) = seg else { return };
        let (a, b) = (kurbo::ParamCurve::start(&seg), kurbo::ParamCurve::end(&seg));
        if (b - a).hypot() < 1e-6 {
            return;
        }
        let mut d = Dimension::new(DimKind::Parallel, vec![Anchor::on(shape, a), Anchor::on(shape, b)]);
        d.scale = self.engine.doc.drawing_scale;
        let dim = Shape::new(Geometry::Dimension(Box::new(d)), Affine::IDENTITY);
        let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape: dim });
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// The dimension or connector a drag from `s` to `p` makes.
    pub fn tech_creating(&self, s: Point, p: Point) -> Option<Shape> {
        if (p - s).hypot() < 2.0 / self.zoom {
            return None;
        }
        let (a, b) = (self.anchor_at(s), self.anchor_at(p));
        let geometry = match self.tool {
            Tool::Dimension => {
                let kind = match self.tech.hv {
                    true if (p.x - s.x).abs() >= (p.y - s.y).abs() => DimKind::Horizontal,
                    true => DimKind::Vertical,
                    false => self.tech.dim_kind,
                };
                let mut d = Dimension::new(kind, vec![a, b]);
                d.scale = self.engine.doc.drawing_scale;
                if d.kind == DimKind::Callout {
                    d.prefix = "Note".into();
                }
                Geometry::Dimension(Box::new(d))
            }
            Tool::Connector => Geometry::Connector(Box::new(Connector { from: a, to: b, route: self.tech.route, boxes: [None, None] })),
            _ => return None,
        };
        let mut shape = Shape::new(geometry, Affine::IDENTITY);
        if self.tool == Tool::Connector {
            if let Some(st) = &mut shape.stroke {
                st.end_arrow = Some(curvexa_core::outline::Arrow::standard(st.width));
            }
        }
        Some(shape)
    }

    /// Property bar for the technical tools, or a selected dimension or connector.
    pub fn tech_props(&mut self, ui: &mut egui::Ui) {
        let selected = (self.sel.len() == 1).then(|| self.engine.doc.find(self.sel[0]).cloned()).flatten();
        match (&self.tool, selected.as_ref().map(|s| &s.geometry)) {
            (_, Some(Geometry::Dimension(d))) => {
                let mut d = (**d).clone();
                if dimension_fields(ui, &mut d) {
                    self.apply(Command::SetGeometry { id: self.sel[0], geometry: Geometry::Dimension(Box::new(d)) });
                }
                self.scale_field(ui);
                ui.separator();
            }
            (_, Some(Geometry::Revolve(r))) => {
                let mut r = (**r).clone();
                ui.label("Revolve");
                let mut changed = false;
                ui.label("Tilt");
                changed |= ui.add(DragValue::new(&mut r.tilt).range(-90.0..=90.0).suffix("°")).changed();
                ui.label("Turn");
                changed |= ui.add(DragValue::new(&mut r.turn).range(-180.0..=180.0).suffix("°")).changed();
                ui.label("Sweep");
                changed |= ui.add(DragValue::new(&mut r.sweep).range(1.0..=360.0).suffix("°")).changed();
                ui.label("Steps");
                changed |= ui.add(DragValue::new(&mut r.segments).range(3..=180)).changed();
                ui.label("Light");
                changed |= ui.add(DragValue::new(&mut r.light_azimuth).range(0.0..=360.0).suffix("°")).changed();
                if changed {
                    self.apply(Command::SetGeometry { id: self.sel[0], geometry: Geometry::Revolve(Box::new(r)) });
                }
                ui.separator();
            }
            (_, Some(Geometry::Connector(c))) => {
                let mut c = (**c).clone();
                if route_field(ui, &mut c.route) {
                    self.apply(Command::SetGeometry { id: self.sel[0], geometry: Geometry::Connector(Box::new(c)) });
                }
                ui.separator();
            }
            (Tool::Dimension, _) => {
                ui.label("Dimension");
                ComboBox::from_id_salt("dim_kind").selected_text(technical::DIM_KINDS.iter().find(|k| k.0 == self.tech.dim_kind).map_or("", |k| k.1)).show_ui(ui, |ui| {
                    for (k, n) in technical::DIM_KINDS {
                        if ui.selectable_label(!self.tech.segment && self.tech.dim_kind == k, n).clicked() {
                            (self.tech.dim_kind, self.tech.segment, self.tech.hv) = (k, false, false);
                        }
                    }
                    if ui.selectable_label(self.tech.segment, "Segment").on_hover_text("Click a segment of a curve to measure it between its nodes").clicked() {
                        (self.tech.dim_kind, self.tech.segment, self.tech.hv) = (DimKind::Parallel, true, false);
                    }
                });
                if self.tech.segment {
                    ui.weak("Click a curve segment");
                }
                self.scale_field(ui);
                ui.separator();
            }
            (Tool::Connector, _) => {
                ui.label("Connector");
                route_field(ui, &mut self.tech.route);
                ui.separator();
            }
            _ => {}
        }
    }

    fn scale_field(&mut self, ui: &mut egui::Ui) {
        ui.label("Drawing scale 1:");
        let mut n = self.engine.doc.drawing_scale;
        if ui.add(DragValue::new(&mut n).range(0.001..=1e6).speed(0.1)).on_hover_text("One unit on the page is this many real units, for every dimension").changed() {
            self.apply(Command::SetDrawingScale { scale: n });
        }
    }

    /// Effects > Symmetry: the selected object repeated with `mirrors` mirror
    /// lines through the right-hand middle of its bounding box.
    pub fn make_symmetry(&mut self, mirrors: u32) {
        let Some(s) = (self.sel.len() == 1).then(|| self.engine.doc.find(self.sel[0]).cloned()).flatten() else {
            self.status = "Select one object to make symmetrical".into();
            return;
        };
        let b = s.bbox();
        let mut out = Shape::new(Geometry::Symmetry { base: Box::new(s.clone()), mirrors, centre: Point::new(b.x1, b.center().y) }, Affine::IDENTITY);
        (out.id, out.stroke) = (s.id, None);
        self.apply(Command::SetShape { id: s.id, shape: out });
    }

    /// Wraps each selected object in a perspective: its own box (`vps` None,
    /// to be shaped with the Shape tool) or on the plane receding to the nearest of `vps`.
    pub fn add_perspective(&mut self, vps: Option<Vec<Point>>) {
        use curvexa_core::perspective;
        let mut cmds = vec![];
        for s in self.bendable().iter().filter_map(|&id| self.engine.doc.find(id)).cloned() {
            let b = s.bbox();
            let corners = match &vps {
                None => perspective::corners_of(b),
                Some(v) => {
                    let Some(vp) = v.iter().min_by(|a, c| (a.x - b.center().x).abs().total_cmp(&(c.x - b.center().x).abs())) else { continue };
                    perspective::on_plane(b, *vp)
                }
            };
            let mut out = Shape::new(Geometry::Perspective { base: Box::new(s.clone()), corners }, Affine::IDENTITY);
            (out.id, out.stroke) = (s.id, None);
            cmds.push(Command::SetShape { id: s.id, shape: out });
        }
        if cmds.is_empty() {
            if self.sel.is_empty() {
                self.status = "Select objects first".into();
            }
        } else {
            self.apply(Command::Batch(cmds));
            self.status = "Drag the corners with the Shape tool (F10)".into();
        }
    }

    /// The selected outline revolved round a vertical axis at its left edge.
    pub fn make_revolve(&mut self) {
        let Some(s) = (self.sel.len() == 1).then(|| self.engine.doc.find(self.sel[0]).cloned()).flatten() else {
            self.status = "Select one outline to revolve".into();
            return;
        };
        if crate::holds_content(&s) {
            self.status = "Only an outline can be revolved (bitmaps, PowerClips and effects would be lost)".into();
            return;
        }
        // The profile in page space; the shape keeps no extra transform.
        let profile = s.to_path();
        let b = kurbo::Shape::bounding_box(&profile);
        let colour = match &s.fill {
            curvexa_core::Fill::Solid(c) => *c,
            _ => s.stroke.as_ref().map_or(curvexa_core::Color::Rgb { r: 0.6, g: 0.6, b: 0.65 }, |st| st.color),
        };
        let r = curvexa_core::revolve::Revolve::new(profile, b.x0, colour);
        let mut out = Shape::new(Geometry::Revolve(Box::new(r)), Affine::IDENTITY);
        (out.id, out.stroke) = (s.id, None);
        self.apply(Command::SetShape { id: s.id, shape: out });
        self.status = "Revolved: tilt, turn and steps are in the property bar".into();
    }

    pub fn break_symmetry(&mut self) {
        let Some(s) = (self.sel.len() == 1).then(|| self.engine.doc.find(self.sel[0]).cloned()).flatten() else {
            self.status = "Select a symmetry".into();
            return;
        };
        let Geometry::Symmetry { base, mirrors, centre } = &s.geometry else {
            self.status = "Select a symmetry".into();
            return;
        };
        let kids = technical::symmetry_pieces(base, *mirrors, *centre);
        let mut g = Shape::new(Geometry::Group(kids), s.transform);
        (g.id, g.stroke) = (s.id, None);
        self.apply(Command::SetShape { id: s.id, shape: g });
    }

    pub fn open_code_dialog(&mut self, qr: bool) {
        self.tech.code = Some((if qr { None } else { Some(0) }, if qr { "https://".into() } else { curvexa_core::barcode::SYMBOLOGIES[0].2.into() }));
    }

    pub fn code_ui(&mut self, ctx: &egui::Context) {
        use curvexa_core::barcode::{self, SYMBOLOGIES};
        let Some((mut kind, mut data)) = self.tech.code.take() else { return };
        let (mut open, mut insert) = (true, false);
        crate::ui_style::window(if kind.is_some() { "Insert Barcode" } else { "Insert QR Code" }).collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            if let Some(k) = &mut kind {
                ComboBox::from_id_salt("barcode_kind").selected_text(SYMBOLOGIES[*k].1).show_ui(ui, |ui| {
                    for (i, (_, n, sample)) in SYMBOLOGIES.iter().enumerate() {
                        if ui.selectable_label(i == *k, *n).clicked() {
                            *k = i;
                            data = sample.to_string();
                        }
                    }
                });
            }
            ui.text_edit_singleline(&mut data);
            let check = match kind {
                Some(k) => barcode::modules(SYMBOLOGIES[k].0, &data).map(|(_, shown)| shown),
                None => barcode::qr(&data, barcode::Correction::M, 1.0).map(|_| String::new()),
            };
            match &check {
                Ok(shown) if !shown.is_empty() => {
                    ui.weak(format!("Reads: {shown}"));
                }
                Ok(_) => {}
                Err(e) => {
                    ui.colored_label(egui::Color32::from_rgb(200, 30, 30), e);
                }
            }
            insert = ui.add_enabled(check.is_ok(), egui::Button::new("Insert")).clicked();
        });
        if insert {
            // 0.33 mm modules (EAN's standard size) and 22.85 mm bars; QR at 0.5 mm modules.
            let mm = 72.0 / 25.4;
            let made = match kind {
                Some(k) => barcode::barcode(SYMBOLOGIES[k].0, &data, 0.33 * mm, 22.85 * mm, true),
                None => barcode::qr(&data, barcode::Correction::M, 0.5 * mm),
            };
            if let Ok(mut shape) = made {
                let page = &self.engine.doc.pages[self.page];
                let b = shape.bbox();
                shape.transform = Affine::translate(((page.width - b.width()) / 2.0 - b.x0, (page.height - b.height()) / 2.0 - b.y0));
                let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape });
                if let (Some(k), [id]) = (kind, &ids[..]) {
                    // Kept with the object for Tools > Validate Barcode.
                    let value = Some(curvexa_core::extras::barcode_field(SYMBOLOGIES[k].0, &data));
                    let _ = self.engine.amend(Command::SetObjectData { id: *id, key: curvexa_core::extras::BARCODE_FIELD.into(), value });
                }
                if !ids.is_empty() {
                    self.sel = ids;
                }
            }
            return;
        }
        if open {
            self.tech.code = Some((kind, data));
        }
    }
}

fn route_field(ui: &mut egui::Ui, route: &mut Route) -> bool {
    let names = [("Straight", Route::Straight), ("Right angle", Route::RightAngle), ("Rounded", Route::Rounded(8.0))];
    let shown = match route {
        Route::Straight => "Straight",
        Route::RightAngle => "Right angle",
        Route::Rounded(_) => "Rounded",
    };
    let mut changed = false;
    ComboBox::from_id_salt("conn_route").selected_text(shown).show_ui(ui, |ui| {
        for (n, r) in names {
            if ui.selectable_label(std::mem::discriminant(route) == std::mem::discriminant(&r), n).clicked() {
                *route = r;
                changed = true;
            }
        }
    });
    if let Route::Rounded(r) = route {
        ui.label("Radius");
        changed |= ui.add(DragValue::new(r).range(0.0..=200.0).suffix(" pt")).changed();
    }
    changed
}

/// The fields of a selected dimension; true when one changed.
fn dimension_fields(ui: &mut egui::Ui, d: &mut Dimension) -> bool {
    let mut changed = false;
    ui.label(technical::DIM_KINDS.iter().find(|k| k.0 == d.kind).map_or("Dimension", |k| k.1));
    if d.kind == DimKind::Callout {
        changed |= ui.text_edit_singleline(&mut d.prefix).changed();
    } else {
        ui.label("Decimals");
        changed |= ui.add(DragValue::new(&mut d.precision).range(0..=6)).changed();
        if d.kind != DimKind::Angular {
            ComboBox::from_id_salt("dim_unit").selected_text(d.unit.label()).show_ui(ui, |ui| {
                for (u, n) in technical::UNITS {
                    changed |= ui.selectable_value(&mut d.unit, u, n).changed();
                }
            });
            changed |= ui.checkbox(&mut d.show_unit, "Show unit").changed();
        }
        ui.label("Prefix");
        changed |= ui.add(egui::TextEdit::singleline(&mut d.prefix).desired_width(40.0)).changed();
        ui.label("Suffix");
        changed |= ui.add(egui::TextEdit::singleline(&mut d.suffix).desired_width(40.0)).changed();
        ui.label("Offset");
        changed |= ui.add(DragValue::new(&mut d.offset).range(-500.0..=500.0).suffix(" pt")).changed();
    }
    ui.label("Text");
    changed |= ui.add(DragValue::new(&mut d.text_size).range(2.0..=200.0).suffix(" pt")).changed();
    changed
}
