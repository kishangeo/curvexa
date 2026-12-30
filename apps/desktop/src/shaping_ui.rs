//! The shape-edit brushes, Freehand Pick, Free Transform, LiveSketch and
//! Smart Fill tools, and Effects > Block Shadow / Copy Effect From.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::canvas::Tool;
use crate::{App, MM};
use curvexa_core::brush::{self, BRUSHES, Brush};
use curvexa_core::shaping::{self, FreeMode};
use curvexa_core::{Color, Command, Fill, Geometry, Shape, ShapeId};
use eframe::egui::{self};
use crate::ui_style::DragValue;
use kurbo::{Affine, Point, Vec2};

/// What the Shape Builder's highlight was found for: document revision, page, layer, selection.
pub type BuilderKey = (u64, usize, usize, Vec<curvexa_core::ShapeId>);

pub struct ShapingState {
    /// Shape Builder: erase the areas dragged across (also while Alt is held at the drag's start).
    pub builder_erase: bool,
    pub builder_alt: bool,
    /// The areas highlighted under the pointer or the drag so far, and the document revision
    /// they were found in.
    pub builder_hint: (BuilderKey, Vec<kurbo::BezPath>),
    pub brush: Brush,
    pub brush_mm: f64,
    pub strength: f64,
    pub reverse: bool,
    pub free: FreeMode,
    /// LiveSketch: strokes starting or ending this close to the last one join it.
    pub sketch_mm: f64,
    /// Pressure brush: full width, the pressure of each point so far, the pen's last reported force.
    pub pressure_mm: f64,
    /// Distort tool: 0 push and pull, 1 zipper, 2 twister.
    pub distort_mode: u8,
    pub pressures: Vec<f64>,
    pub force: Option<f32>,
    pub last_sketch: Option<ShapeId>,
    pub smart_colour: Color,
    /// Smart Fill in bitmaps: whether to go by the lines in them, how far colours may differ (%), and the gaps in lines it closes (mm).
    pub smart_pictures: bool,
    pub smart_tolerance: f64,
    pub smart_gap: f64,
    /// Block Shadow window: angle (degrees), depth (mm), colour.
    pub block: Option<(f64, f64, Color)>,
    /// The next click picks the object to copy an effect from.
    pub copy_effect: bool,
    /// Copy Effect From keeps a live link (Clone Effect From).
    pub clone: bool,
    /// The Freehand tool as the Artistic Media tool: strokes become brush strokes.
    pub art: bool,
}

impl Default for ShapingState {
    fn default() -> Self {
        ShapingState {
            builder_erase: false,
            builder_alt: false,
            builder_hint: Default::default(),
            brush: Brush::Smear,
            brush_mm: 8.0,
            strength: 0.6,
            reverse: false,
            free: FreeMode::Rotate,
            sketch_mm: 3.0,
            pressure_mm: 4.0,
            distort_mode: 0,
            pressures: vec![],
            force: None,
            last_sketch: None,
            smart_colour: Color::cmyk(0.0, 0.0, 1.0, 0.0),
            smart_pictures: true,
            smart_tolerance: 25.0,
            smart_gap: 1.0,
            block: None,
            copy_effect: false,
            clone: false,
            art: false,
        }
    }
}

/// Shapes the brushes can work on: plain shapes and curves (made curves as they are brushed).
fn brushable(s: &Shape) -> bool {
    matches!(s.geometry, Geometry::Rect { .. } | Geometry::Ellipse { .. } | Geometry::Pie { .. } | Geometry::Polygon { .. } | Geometry::Path(_))
}

impl App {
    /// The change a brush stroke along `track` makes to the selection (from the
    /// state before the stroke).
    pub fn brush_cmd(&self, track: &[Point]) -> Command {
        let st = &self.shaping;
        let dabs = brush::dabs(track, st.brush_mm * MM / 2.0, st.strength, st.reverse);
        let base = self.engine.base();
        Command::Batch(
            self.sel
                .iter()
                .filter_map(|&id| base.find(id))
                .filter(|s| brushable(s))
                .map(|s| {
                    let path = dabs.iter().fold(s.to_path(), |p, d| brush::apply(&p, st.brush, d));
                    Command::SetShape { id: s.id, shape: Shape { geometry: Geometry::Path(path), transform: Affine::IDENTITY, ..s.clone() } }
                })
                .collect(),
        )
    }

    pub fn free_cmd(&self, anchor: Point, first: Vec2, now: Point) -> Command {
        let by = shaping::free_transform(self.shaping.free, anchor, first, now - anchor);
        Command::Batch(self.sel.iter().map(|&id| Command::Transform { id, by }).collect())
    }

    /// LiveSketch: a freehand stroke smoothed into a curve, joined to the last
    /// stroke when it starts or ends near it.
    pub fn live_sketch(&mut self, pts: &[Point]) {
        if pts.len() < 2 {
            return;
        }
        let mut poly = kurbo::BezPath::new();
        poly.move_to(pts[0]);
        pts[1..].iter().for_each(|&q| poly.line_to(q));
        let path = curvexa_core::fit::curves(poly, 3.0 / self.zoom);
        let near = self.shaping.sketch_mm * MM;
        let doc = &self.engine.doc;
        let last = self.shaping.last_sketch.and_then(|id| doc.find(id)).filter(|s| matches!(s.geometry, Geometry::Path(_))).cloned();
        if let Some(old) = last {
            let op = old.to_path();
            let ends = |p: &kurbo::BezPath| {
                let e = p.elements();
                (e.first().and_then(|e| e.end_point()), e.iter().rev().find_map(|e| e.end_point()))
            };
            let (a, b) = ends(&op);
            let close = |q: Option<Point>| [a, b].iter().flatten().any(|e| q.is_some_and(|q| (q - *e).hypot() <= near));
            let (s, e) = ends(&path);
            if close(s) || close(e) {
                let mut both = op.clone();
                path.iter().for_each(|el| both.push(el));
                let joined = curvexa_core::edit::join_curves(&both, near);
                self.apply(Command::SetShape { id: old.id, shape: Shape { geometry: Geometry::Path(joined), transform: Affine::IDENTITY, ..old.clone() } });
                self.sel = vec![old.id];
                return;
            }
        }
        let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape: Shape::new(Geometry::Path(path), Affine::IDENTITY) });
        if let [id] = ids[..] {
            self.sel = vec![id];
            self.shaping.last_sketch = Some(id);
        }
    }

    /// Adds what Smart Fill made at place `index` of the layer.
    fn smart_add(&mut self, shape: Shape, index: usize) {
        let id = self.engine.doc.next_id;
        let ids = self.apply(Command::Batch(vec![Command::AddShape { page: self.page, layer: self.layer, shape }, Command::Restack { id, page: self.page, layer: self.layer, index }]));
        if !ids.is_empty() {
            self.sel = vec![id];
        }
    }

    /// The area round `p` in the bitmap that shows there, up to the lines in it and on it.
    fn picture_field(&self, p: Point) -> Option<kurbo::BezPath> {
        let (seen, pieces) = shaping::picture_at(&curvexa_core::library::composed(&self.engine.doc, self.page), p)?;
        let px = 1600.0 / seen.width().max(seen.height());
        let pm = curvexa_render::render_part(pieces.iter(), seen, px * 72.0)?;
        let b = curvexa_trace::Bitmap { w: pm.width(), h: pm.height(), rgba: pm.data().to_vec() };
        let at = (p - seen.origin()) * px;
        let area = curvexa_trace::field::field(&b, (at.x, at.y), self.shaping.smart_tolerance / 100.0, self.shaping.smart_gap * MM * px)?;
        Some(Affine::translate(seen.origin().to_vec2()) * Affine::scale(1.0 / px) * area)
    }

    /// Clicks for Smart Fill and Copy Effect From. True when the click was used.
    pub fn shaping_click(&mut self, p: Point, tol: f64) -> bool {
        if self.shaping.copy_effect {
            self.shaping.copy_effect = false;
            let Some(src) = self.engine.doc.pages[self.page].hit(p, tol).and_then(|id| self.engine.doc.find(id)).cloned() else {
                self.status = "no object there".into();
                return true;
            };
            if std::mem::take(&mut self.shaping.clone) {
                self.status.clear();
                let ids = self.sel.clone();
                self.apply(Command::CloneEffect { source: src.id, ids });
                return true;
            }
            let doc = &self.engine.doc;
            let cmds: Vec<Command> = self.sel.iter().filter(|&&id| id != src.id).filter_map(|&id| shaping::copy_effect(&src, doc.find(id)?)).map(|shape| Command::SetShape { id: shape.id, shape }).collect();
            self.status = if cmds.is_empty() { "that object has no effect to copy".into() } else { String::new() };
            self.apply(Command::Batch(cmds));
            return true;
        }
        if self.tool == Tool::VirtualDelete {
            let page = &self.engine.doc.pages[self.page];
            let Some(id) = page.hit(p, tol) else {
                self.status = "Virtual Segment Delete: click right on a line".into();
                return true;
            };
            let Some(s) = self.engine.doc.find(id) else { return true };
            if s.locked {
                return true;
            }
            let others: Vec<kurbo::BezPath> = page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).filter(|o| o.id != id && !o.hidden).map(|o| o.to_path()).collect();
            match curvexa_core::nodes::virtual_delete(&s.to_path(), &others, p, tol) {
                Some(world) => {
                    let local = s.transform.inverse() * world;
                    self.apply(Command::SetGeometry { id, geometry: Geometry::Path(local) });
                }
                None => self.status = "Virtual Segment Delete: click right on a line".into(),
            }
            return true;
        }
        if self.tool == Tool::SmartFill {
            let fill = Fill::Solid(self.shaping.smart_colour);
            let shapes = &self.engine.doc.pages[self.page].layers[self.layer].shapes;
            // A field coloured before gets the new colour.
            if let Some(id) = shapes.iter().rev().find(|s| shaping::is_tint(s) && !s.locked && s.hit(p, 0.0)).map(|s| s.id) {
                self.apply(Command::SetFill { id, fill });
                self.sel = vec![id];
                return true;
            }
            if let Some(area) = self.shaping.smart_pictures.then(|| self.picture_field(p)).flatten() {
                let index = shaping::tint_place(shapes, p, &area);
                let mut s = Shape::new(Geometry::Path(area), Affine::IDENTITY);
                (s.fill, s.stroke, s.blend) = (fill, None, curvexa_core::Blend::Multiply);
                self.smart_add(s, index);
                return true;
            }
            match shaping::smart_fill(&self.engine.doc.pages[self.page], p) {
                Some(area) => {
                    let mut s = Shape::new(Geometry::Path(area), Affine::IDENTITY);
                    (s.fill, s.stroke) = (Fill::Solid(self.shaping.smart_colour), None);
                    let index = shaping::smart_fill_place(&self.engine.doc.pages[self.page].layers[self.layer].shapes, p);
                    self.smart_add(s, index);
                }
                None => self.status = "Smart Fill: click inside an area closed in by objects or lines".into(),
            }
            return true;
        }
        false
    }

    pub fn shaping_tool_props(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.shaping;
        match self.tool {
            Tool::ShapeBrush => {
                egui::ComboBox::from_id_salt("brush").selected_text(BRUSHES.iter().find(|b| b.0 == st.brush).map_or("", |b| b.1)).show_ui(ui, |ui| {
                    for (b, name) in BRUSHES {
                        ui.selectable_value(&mut st.brush, b, name);
                    }
                });
                ui.label("Size");
                ui.add(DragValue::new(&mut st.brush_mm).range(0.5..=200.0).speed(0.2).suffix(" mm"));
                ui.label("Strength");
                ui.add(DragValue::new(&mut st.strength).range(0.05..=1.0).speed(0.01));
                if st.brush == Brush::Twirl {
                    ui.checkbox(&mut st.reverse, "Clockwise");
                }
                ui.weak("Drag over the selected curves");
            }
            Tool::FreeTransform => {
                for (m, name) in [(FreeMode::Rotate, "Rotate"), (FreeMode::Mirror, "Mirror"), (FreeMode::Scale, "Scale"), (FreeMode::Skew, "Skew")] {
                    ui.selectable_value(&mut st.free, m, name);
                }
                ui.weak("Press where the fixed point goes, then drag");
            }
            Tool::DistortTool => {
                for (m, name) in [(0, "Push and Pull"), (1, "Zipper"), (2, "Twister")] {
                    ui.selectable_value(&mut st.distort_mode, m, name);
                }
                ui.weak("Drag on an object: sideways for the amount");
            }
            Tool::DropShadow => {
                ui.weak("Drag from an object to where its shadow falls");
            }
            Tool::BlockShadowTool => {
                ui.weak("Drag from an object: a solid shadow as long as the drag, a separate object behind it");
            }
            Tool::Freehand if st.art => {
                ui.weak("Draw a stroke: it becomes a tapering brush stroke. Other kinds: Effects > Artistic Media");
            }
            Tool::Transparency => {
                ui.weak(&*crate::ui_style::keys("Drag across an object: opaque at the start, clear at the end (Ctrl: radial)"));
            }
            Tool::InteractiveFill => {
                ui.weak(&*crate::ui_style::keys("Drag across an object for a fountain fill from its colour to white (Ctrl: radial)"));
            }
            Tool::ContourTool => {
                ui.weak("Drag outward from an object's edge for outside steps, inward for inside steps");
            }
            Tool::BlendTool => {
                ui.weak("Drag from one object onto another");
            }
            Tool::ExtrudeTool => {
                ui.weak("Drag from an object to where its depth runs (the vanishing point)");
            }
            Tool::EnvelopeTool | Tool::MeshFill => {
                ui.weak("Press an object, then drag its nodes");
            }
            Tool::Pressure => {
                ui.label("Width at full pressure");
                ui.add(DragValue::new(&mut st.pressure_mm).range(0.1..=100.0).speed(0.1).suffix(" mm"));
                ui.weak(if st.force.is_some() { "Pen pressure in use" } else { "No pen pressure seen: faster strokes draw thinner" });
            }
            Tool::LiveSketch => {
                ui.label("Join strokes within");
                ui.add(DragValue::new(&mut st.sketch_mm).range(0.0..=50.0).speed(0.1).suffix(" mm"));
            }
            Tool::SmartFill => {
                ui.label("Fill");
                crate::edit_ui::cmyk_edit(ui, &mut st.smart_colour);
                ui.checkbox(&mut st.smart_pictures, "Lines in bitmaps").on_hover_text("In a scanned or pasted diagram, fill up to the lines drawn in it. Off: the whole bitmap is one area");
                ui.add_enabled_ui(st.smart_pictures, |ui| {
                    ui.label("Tolerance");
                    ui.add(DragValue::new(&mut st.smart_tolerance).range(1.0..=95.0).speed(0.5).max_decimals(0).suffix(" %")).on_hover_text("How far colours in the area may differ from the one clicked");
                    ui.label("Close gaps");
                    ui.add(DragValue::new(&mut st.smart_gap).range(0.0..=20.0).speed(0.05).max_decimals(2).suffix(" mm")).on_hover_text("Openings up to this wide, as in dashed lines, count as closed");
                });
            }
            Tool::ShapeBuilder => {
                ui.selectable_value(&mut st.builder_erase, false, "Merge");
                ui.selectable_value(&mut st.builder_erase, true, "Erase");
                ui.weak("Drag across the areas of the selected objects (or the layer); Alt-drag erases");
            }
            Tool::Lasso => {
                ui.weak("Draw round the objects to select (Shift adds)");
            }
            _ => return,
        }
        ui.separator();
    }

    pub fn shaping_effects_menu(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Block Shadow...")).on_hover_text("A solid shadow as if the object were swept in one direction, behind it").clicked() {
            self.shaping.block = Some((-45.0, 5.0, Color::cmyk(0.0, 0.0, 0.0, 0.7)));
        }
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Copy Effect From...")).on_hover_text("Then click an object with a contour, envelope, distortion, extrusion, perspective, shadow or lens").clicked() {
            (self.shaping.copy_effect, self.shaping.clone) = (true, false);
            self.status = "Click the object to copy the effect from (Esc cancels)".into();
        }
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Clone Effect From...")).on_hover_text("As Copy Effect From, but the copies keep following the source's contour, envelope, distortion, extrusion or perspective").clicked() {
            (self.shaping.copy_effect, self.shaping.clone) = (true, true);
            self.status = "Click the object whose effect to clone (Esc cancels)".into();
        }
    }

    pub fn shaping_windows(&mut self, ctx: &egui::Context) {
        let Some((mut angle, mut depth, mut colour)) = self.shaping.block.take() else { return };
        let (mut open, mut make) = (true, false);
        crate::ui_style::window("Block Shadow").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Direction");
                ui.add(DragValue::new(&mut angle).range(-360.0..=360.0).suffix("°"));
                ui.label("Depth");
                ui.add(DragValue::new(&mut depth).range(0.1..=500.0).speed(0.1).suffix(" mm"));
            });
            ui.horizontal(|ui| {
                ui.label("Colour");
                crate::edit_ui::cmyk_edit(ui, &mut colour);
            });
            ui.weak("Direction in degrees: 0° right, 90° up; -45° is down-right.");
            make = ui.button("Apply").clicked();
        });
        if make {
            let by = Vec2::new(angle.to_radians().cos(), -angle.to_radians().sin()) * depth * MM;
            let mut cmds = vec![];
            for &id in &self.sel {
                let (Some(s), Some((page, layer))) = (self.engine.doc.find(id), self.locate(id)) else { continue };
                let Some(area) = shaping::block_shadow(s, by) else { continue };
                let mut sh = Shape::new(Geometry::Path(area), Affine::IDENTITY);
                (sh.fill, sh.stroke) = (Fill::Solid(colour), None);
                cmds.push(Command::AddShape { page, layer, shape: sh });
            }
            if cmds.is_empty() {
                self.status = "Block Shadow needs closed shapes".into();
            } else {
                // Each shadow goes to the back, behind its object.
                let ids = self.apply(Command::Batch(cmds));
                self.apply(Command::Batch(ids.iter().map(|&id| Command::Arrange { id, to_front: false }).collect()));
            }
        } else if open {
            self.shaping.block = Some((angle, depth, colour));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(app: &mut App) -> ShapeId {
        let mut s = Shape::new(Geometry::Rect { w: 100.0, h: 100.0, radius: 0.0 }, Affine::translate((100.0, 100.0)));
        s.fill = Fill::Solid(Color::BLACK);
        app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0]
    }

    #[test]
    fn brush_stroke_is_one_preview_from_the_start() {
        let mut app = App::default();
        let id = square(&mut app);
        app.sel = vec![id];
        app.shaping.brush = Brush::Smear;
        let track = [Point::new(150.0, 100.0), Point::new(150.0, 90.0), Point::new(150.0, 80.0)];
        let cmd = app.brush_cmd(&track);
        app.preview(cmd);
        app.engine.commit();
        let s = app.engine.doc.find(id).unwrap();
        assert!(matches!(s.geometry, Geometry::Path(_)));
        assert!(s.bbox().y0 < 95.0, "pulled up: {:?}", s.bbox());
        assert_eq!(app.engine.history().0.len(), 2, "add + one stroke");
    }

    #[test]
    fn live_sketch_joins_nearby_strokes() {
        let mut app = App::default();
        app.zoom = 1.0;
        let line = |x0: f64, x1: f64| (0..=10).map(|i| Point::new(x0 + (x1 - x0) * i as f64 / 10.0, 300.0)).collect::<Vec<_>>();
        app.live_sketch(&line(100.0, 200.0));
        let first = app.sel[0];
        app.live_sketch(&line(202.0, 300.0));
        assert_eq!(app.engine.doc.shapes().count(), 1, "joined");
        assert!((app.engine.doc.find(first).unwrap().bbox().x1 - 300.0).abs() < 1e-6);
        app.live_sketch(&line(100.0, 150.0).into_iter().map(|p| p + Vec2::new(0.0, 100.0)).collect::<Vec<_>>());
        assert_eq!(app.engine.doc.shapes().count(), 2, "far away: a new curve");
    }

    #[test]
    fn smart_fill_and_block_shadow() {
        let mut app = App::default();
        let id = square(&mut app);
        app.tool = Tool::SmartFill;
        assert!(app.shaping_click(Point::new(150.0, 150.0), 1.0));
        assert_eq!(app.engine.doc.shapes().count(), 2);
        app.sel = vec![id];
        app.shaping.block = Some((-45.0, 5.0, Color::BLACK));
        // The window's Apply, without the window.
        let by = Vec2::new(1.0, 1.0) * 5.0 * MM;
        let area = shaping::block_shadow(app.engine.doc.find(id).unwrap(), by).unwrap();
        assert!(kurbo::Shape::bounding_box(&area).x1 > 200.0 + 5.0 * MM - 0.01);
    }
}
