//! Object menu additions: Simplify, Front/Back Minus, Boundary, stacking
//! order, hide and lock, clones, fillet/scallop/chamfer, Fit Objects to Path;
//! and node editing with the Shape tool.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::canvas::Tool;
use crate::{App, MM};
use curvexa_core::nodes::{self, Corner, NodeKind};
use curvexa_core::shaping;
use curvexa_core::{Color, Command, Fill, Geometry, Shape, ShapeId, Stroke};
use eframe::egui::{self};
use crate::ui_style::DragValue;
use kurbo::{Affine, BezPath, Point};

pub struct ObjectsState {
    /// Selected nodes (object, element index), Shape tool.
    pub nodes: Vec<(ShapeId, usize)>,
    /// Elastic mode: picked nodes farther from the dragged one move less.
    pub elastic: bool,
    /// Shape tool: Stretch percentage and Rotate angle for the picked nodes.
    pub node_scale: f64,
    pub node_turn: f64,
    /// Waiting for a click on the object to go in front of (true) or behind.
    pub order_pick: Option<bool>,
    /// Fillet / Scallop / Chamfer window: radius (mm) and kind.
    pub corners: Option<(f64, Corner)>,
    pub reduce_mm: f64,
}

impl Default for ObjectsState {
    fn default() -> Self {
        ObjectsState { nodes: vec![], elastic: false, order_pick: None, corners: None, reduce_mm: 0.2, node_scale: 150.0, node_turn: 15.0 }
    }
}

impl App {
    fn selected_in_order(&self) -> Vec<Shape> {
        let page = &self.engine.doc.pages[self.page];
        shaping::stacking(page).into_iter().filter(|x| self.sel.contains(&x.2)).filter_map(|x| self.engine.doc.find(x.2).cloned()).collect()
    }

    pub fn shaping_more(&mut self, ui: &mut egui::Ui) {
        for (label, tip, op) in [
            ("Simplify", "Cuts away the parts of each object hidden by those in front", 0),
            ("Front Minus Back", "The front object, less everything behind it", 1),
            ("Back Minus Front", "The back object, less everything in front of it", 2),
            ("Boundary", "A new outline round all the selected objects", 3),
        ] {
            if ui.add_enabled(self.sel.len() >= if op == 3 { 1 } else { 2 }, egui::Button::new(label)).on_hover_text(tip).clicked() {
                self.shape_op(op);
            }
        }
    }

    fn shape_op(&mut self, op: u8) {
        let shapes = self.selected_in_order();
        if op != 3 && shapes.iter().any(crate::holds_content) {
            self.status = crate::OUTLINE_ONLY.into();
            return;
        }
        let with = |s: &Shape, p: BezPath| {
            let mut n = crate::look_of(s);
            (n.geometry, n.transform) = (Geometry::Path(p), Affine::IDENTITY);
            n
        };
        let result: Result<Command, String> = (|| {
            Ok(match op {
                0 => Command::Batch(
                    shapes
                        .iter()
                        .zip(shaping::simplify(&shapes)?)
                        .map(|(s, p)| match p {
                            Some(p) => Command::SetShape { id: s.id, shape: with(s, p) },
                            None => Command::DeleteShape { id: s.id },
                        })
                        .collect(),
                ),
                1 | 2 => {
                    let (keep, others) = if op == 1 { (shapes.last().unwrap(), &shapes[..shapes.len() - 1]) } else { (&shapes[0], &shapes[1..]) };
                    let p = shaping::minus(keep, others)?;
                    let mut c = vec![Command::SetShape { id: keep.id, shape: with(keep, p) }];
                    c.extend(others.iter().map(|o| Command::DeleteShape { id: o.id }));
                    Command::Batch(c)
                }
                _ => {
                    let p = shaping::boundary(&shapes)?;
                    let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
                    (s.fill, s.stroke) = (Fill::None, Some(Stroke::solid(Color::BLACK, 0.5)));
                    Command::AddShape { page: self.page, layer: self.layer, shape: s }
                }
            })
        })();
        match result {
            Ok(c) => {
                let made = self.apply(c);
                if op == 3 && !made.is_empty() {
                    self.sel = made;
                }
            }
            Err(e) => self.status = e,
        }
    }

    pub fn order_menu(&mut self, ui: &mut egui::Ui) {
        let has = !self.sel.is_empty();
        for (label, what) in [("To Front of Page    Ctrl+Home", 0), ("To Back of Page     Ctrl+End", 1), ("Forward One         Ctrl+PgUp", 2), ("Back One            Ctrl+PgDn", 3)] {
            if ui.add_enabled(has, egui::Button::new(crate::ui_style::keys(label))).clicked() {
                self.reorder(what);
            }
        }
        if ui.add_enabled(has, egui::Button::new("In Front Of...")).clicked() {
            self.objects.order_pick = Some(true);
            self.status = "Click the object to go in front of".into();
        }
        if ui.add_enabled(has, egui::Button::new("Behind...")).clicked() {
            self.objects.order_pick = Some(false);
            self.status = "Click the object to go behind".into();
        }
        if ui.add_enabled(self.sel.len() > 1, egui::Button::new("Reverse Order")).clicked() {
            self.reorder(4);
        }
    }

    /// 0 front of page, 1 back of page, 2 forward one, 3 back one, 4 reverse.
    pub fn reorder(&mut self, what: u8) {
        let page = &self.engine.doc.pages[self.page];
        let order = shaping::stacking(page);
        let last_layer = page.layers.len() - 1;
        let mut sel: Vec<(usize, usize, ShapeId)> = order.iter().copied().filter(|x| self.sel.contains(&x.2)).collect();
        let mut cmds = vec![];
        match what {
            0 => cmds.extend(sel.iter().map(|x| Command::Restack { id: x.2, page: self.page, layer: last_layer, index: usize::MAX })),
            1 => cmds.extend(sel.iter().rev().map(|x| Command::Restack { id: x.2, page: self.page, layer: 0, index: 0 })),
            2 | 3 => {
                // Past the next (or previous) object on the same layer that overlaps it, else by one.
                if what == 2 {
                    sel.reverse();
                }
                for &(li, i, id) in &sel {
                    let n = page.layers[li].shapes.len();
                    let to = if what == 2 { (i + 1).min(n - 1) } else { i.saturating_sub(1) };
                    cmds.push(Command::Restack { id, page: self.page, layer: li, index: to });
                }
            }
            _ => {
                // The selected objects swap places among themselves.
                let slots: Vec<(usize, usize)> = sel.iter().map(|x| (x.0, x.1)).collect();
                for (k, &(_, _, id)) in sel.iter().rev().enumerate() {
                    let (li, i) = slots[k];
                    cmds.push(Command::Restack { id, page: self.page, layer: li, index: i });
                }
            }
        }
        self.apply(Command::Batch(cmds));
    }

    /// Clicks for In Front Of / Behind, and node picking with the Shape tool.
    pub fn objects_click(&mut self, p: Point, tol: f64, shift: bool) -> bool {
        if let Some(front) = self.objects.order_pick.take() {
            self.status.clear();
            let page = &self.engine.doc.pages[self.page];
            let Some(target) = page.hit(p, tol) else { return true };
            let Some(&(li, i, _)) = shaping::stacking(page).iter().find(|x| x.2 == target) else { return true };
            let ids: Vec<ShapeId> = self.sel.iter().copied().filter(|&id| id != target).collect();
            // Each goes next to the target; the target's index shifts as they leave from below it.
            let mut cmds = vec![];
            let below = shaping::stacking(page).iter().filter(|x| x.0 == li && x.1 < i && ids.contains(&x.2)).count();
            for (k, id) in ids.iter().enumerate() {
                let at = i - below + if front { 1 + k } else { k };
                cmds.push(Command::Restack { id: *id, page: self.page, layer: li, index: at });
            }
            self.apply(Command::Batch(cmds));
            return true;
        }
        if self.tool == Tool::Shape {
            if let Some((id, elem, 2)) = self.node_at(p, tol * 1.5) {
                if shift {
                    match self.objects.nodes.iter().position(|n| *n == (id, elem)) {
                        Some(k) => drop(self.objects.nodes.remove(k)),
                        None => self.objects.nodes.push((id, elem)),
                    }
                } else {
                    self.objects.nodes = vec![(id, elem)];
                }
                return true;
            }
            self.objects.nodes.clear();
        }
        false
    }

    pub fn hide_lock_menu(&mut self, ui: &mut egui::Ui) {
        let has = !self.sel.is_empty();
        let all = |doc: &curvexa_core::Document, f: fn(&Shape) -> bool| doc.pages.iter().flat_map(|p| &p.layers).flat_map(|l| &l.shapes).filter(|s| f(s)).map(|s| s.id).collect::<Vec<_>>();
        ui.menu_button("Hide", |ui| {
            if ui.add_enabled(has, egui::Button::new("Hide Objects")).clicked() {
                let c = self.each(|id| Command::SetHidden { id, hidden: true });
                self.apply(c);
                self.sel.clear();
            }
            if ui.button("Show All Objects").clicked() {
                let ids = all(&self.engine.doc, |s| s.hidden);
                let n = ids.len();
                self.apply(Command::Batch(ids.into_iter().map(|id| Command::SetHidden { id, hidden: false }).collect()));
                self.status = format!("{n} hidden object(s) shown again");
            }
        });
        ui.menu_button("Lock", |ui| {
            if ui.add_enabled(has, egui::Button::new("Lock Objects")).on_hover_text("They can't be picked on the canvas; unlock them in the Objects docker or here").clicked() {
                let c = self.each(|id| Command::SetLocked { id, locked: true });
                self.apply(c);
                self.sel.clear();
            }
            if ui.button("Unlock All Objects").clicked() {
                let ids = all(&self.engine.doc, |s| s.locked);
                let n = ids.len();
                self.apply(Command::Batch(ids.into_iter().map(|id| Command::SetLocked { id, locked: false }).collect()));
                self.status = format!("{n} locked object(s) unlocked");
            }
        });
        let wraps = has && self.sel.iter().all(|id| self.engine.doc.text_wraps.iter().any(|w| w.0 == *id));
        if ui.add_enabled(has, egui::Button::selectable(wraps, "Wrap Paragraph Text")).on_hover_text("Paragraph text on this page flows round the selected objects (2 mm clear)").clicked() {
            let c = self.each(|id| Command::SetTextWrap { id, gap: (!wraps).then_some(2.0 * crate::MM) });
            self.apply(c);
        }
    }

    pub fn clone_menu(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Clone")).on_hover_text("Linked copies: they take on every change to the original's shape and look").clicked() {
            let by = Affine::translate((self.duplicate_offset, self.duplicate_offset));
            let cmd = self.each(|id| Command::CloneObject { id, by });
            let made = self.apply(cmd);
            if !made.is_empty() {
                self.sel = made;
            }
        }
        let is_clone = self.sel.iter().any(|id| self.engine.doc.clones.iter().any(|l| l.1 == *id));
        if ui.add_enabled(is_clone, egui::Button::new("Break Clone Link")).clicked() {
            let cmd = self.each(|id| Command::BreakClone { id });
            self.apply(cmd);
        }
        // Select Master / Select Clones: the other end of the clone links of the selection.
        let links = &self.engine.doc.clones;
        let master: Vec<_> = links.iter().filter(|l| self.sel.contains(&l.1)).map(|l| l.0).collect();
        let clones: Vec<_> = links.iter().filter(|l| self.sel.contains(&l.0)).map(|l| l.1).collect();
        if ui.add_enabled(!master.is_empty(), egui::Button::new("Select Master")).on_hover_text("The original this clone follows").clicked() {
            self.sel = master;
        }
        if ui.add_enabled(!clones.is_empty(), egui::Button::new("Select Clones")).on_hover_text("Every clone of the selected original").clicked() {
            self.sel = clones;
        }
    }

    pub fn object_menu_more2(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Fillet / Scallop / Chamfer...")).clicked() {
            self.objects.corners = Some((3.0, Corner::Fillet));
        }
        if ui.add_enabled(self.sel.len() >= 2, egui::Button::new("Fit Objects to Path")).on_hover_text("Spreads the selected objects along the path selected last, turned to follow it").clicked() {
            self.fit_to_path();
        }
    }

    fn fit_to_path(&mut self) {
        let doc = &self.engine.doc;
        let Some((&path_id, rest)) = self.sel.split_last() else { return };
        let Some(path) = doc.find(path_id).map(|s| s.to_path()) else { return };
        let objs: Vec<Shape> = rest.iter().filter_map(|&id| doc.find(id).cloned()).collect();
        let places = shaping::fit_to_path(&path, &objs, true);
        let cmds = objs.iter().zip(places).map(|(o, m)| Command::Transform { id: o.id, by: m }).collect();
        self.apply(Command::Batch(cmds));
    }

    pub fn objects_windows(&mut self, ctx: &egui::Context) {
        let Some((mut r, mut kind)) = self.objects.corners.take() else { return };
        let (mut open, mut go) = (true, false);
        crate::ui_style::window("Fillet / Scallop / Chamfer").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut kind, Corner::Fillet, "Fillet");
                ui.selectable_value(&mut kind, Corner::Scallop, "Scallop");
                ui.selectable_value(&mut kind, Corner::Chamfer, "Chamfer");
            });
            ui.horizontal(|ui| {
                ui.label(if kind == Corner::Chamfer { "Distance" } else { "Radius" });
                ui.add(DragValue::new(&mut r).range(0.01..=500.0).speed(0.1).suffix(" mm"));
            });
            ui.weak("Every sharp corner of the selected objects (shapes become curves).");
            go = ui.button("Apply").clicked();
        });
        if go {
            let doc = &self.engine.doc;
            let cmds = self
                .sel
                .iter()
                .filter_map(|&id| doc.find(id))
                .filter(|s| matches!(s.geometry, Geometry::Rect { .. } | Geometry::Polygon { .. } | Geometry::Path(_)))
                .map(|s| Command::SetShape { id: s.id, shape: Shape { geometry: Geometry::Path(nodes::corners(&s.to_path(), r * MM, kind)), transform: Affine::IDENTITY, ..s.clone() } })
                .collect();
            self.apply(Command::Batch(cmds));
        }
        if open {
            self.objects.corners = Some((r, kind));
        }
    }

    /// The curve the selected nodes are on, with them (one object at a time).
    fn node_target(&self) -> Option<(ShapeId, BezPath, Vec<usize>)> {
        let (id, _) = *self.objects.nodes.first()?;
        let Geometry::Path(p) = &self.engine.doc.find(id)?.geometry else { return None };
        let idx: Vec<usize> = self.objects.nodes.iter().filter(|n| n.0 == id).map(|n| n.1).collect();
        Some((id, p.clone(), idx))
    }

    fn set_path(&mut self, id: ShapeId, p: BezPath) {
        self.apply(Command::SetGeometry { id, geometry: Geometry::Path(p) });
    }

    /// Shape tool property bar: what to do with the selected nodes.
    pub fn node_props(&mut self, ui: &mut egui::Ui) {
        if self.tool != Tool::Shape {
            return;
        }
        let Some((id, p, idx)) = self.node_target() else {
            return self.shape_tool_hint(ui);
        };
        let mut new: Option<BezPath> = None;
        let mut extracted: Option<BezPath> = None;
        let last = *idx.last().unwrap();
        if ui.button("+").on_hover_text("Add a node halfway along the segment before each picked node").clicked() {
            new = Some(idx.iter().rev().fold(p.clone(), |acc, &i| nodes::add_node(&acc, i)));
        }
        if ui.button("−").on_hover_text("Delete the picked nodes (Delete)").clicked() {
            new = Some(self.delete_nodes_path(&p, &idx));
        }
        if ui.add_enabled(idx.len() == 2, egui::Button::new("Join")).on_hover_text("Join two end nodes").clicked() {
            new = Some(nodes::join(&p, idx[0], idx[1]));
        }
        if ui.button("Break").on_hover_text("Split the curve at the picked node").clicked() {
            new = Some(nodes::break_at(&p, last));
        }
        ui.separator();
        if ui.button("To Line").clicked() {
            new = Some(idx.iter().fold(p.clone(), |acc, &i| nodes::to_line(&acc, i)));
        }
        if ui.button("To Curve").clicked() {
            new = Some(idx.iter().fold(p.clone(), |acc, &i| nodes::to_curve(&acc, i)));
        }
        for (label, k) in [("Cusp", NodeKind::Cusp), ("Smooth", NodeKind::Smooth), ("Symmetric", NodeKind::Symmetric)] {
            if ui.button(label).clicked() {
                new = Some(idx.iter().fold(p.clone(), |acc, &i| nodes::set_kind(&acc, i, k)));
            }
        }
        ui.separator();
        if ui.button("Reverse").on_hover_text("Reverse the curve's direction").clicked() {
            new = Some(p.reverse_subpaths());
        }
        if ui.button("Close").on_hover_text("Extend the curve to close it").clicked() {
            new = Some(nodes::close(&p, last));
        }
        if ui.button("Extract").on_hover_text("Take the picked node's subpath out as an object of its own").clicked() {
            let (rest, out) = nodes::extract(&p, last);
            new = Some(rest);
            extracted = Some(out);
        }
        let piece = nodes::segment(&p, &idx);
        if ui.add_enabled(piece.is_some(), egui::Button::new("Copy Segment")).on_hover_text("The curve between the first and last picked node, as an object of its own").clicked() {
            (new, extracted) = (Some(p.clone()), piece.clone());
        }
        if ui.add_enabled(piece.is_some(), egui::Button::new("Cut Segment")).on_hover_text("Takes that stretch out of the curve as an object of its own").clicked() {
            match nodes::cut_segment(&p, &idx) {
                Some(rest) if !rest.elements().is_empty() => (new, extracted) = (Some(rest), piece),
                _ => self.status = "That is the whole curve: nothing would be left to cut it from".into(),
            }
        }
        if ui.add_enabled(idx.len() >= 2, egui::Button::new("Align ↔")).on_hover_text("Line the nodes up horizontally").clicked() {
            new = Some(nodes::align(&p, &idx, true));
        }
        if ui.add_enabled(idx.len() >= 2, egui::Button::new("Align ↕")).on_hover_text("Line the nodes up vertically").clicked() {
            new = Some(nodes::align(&p, &idx, false));
        }
        if ui.add_enabled(idx.len() >= 3, egui::Button::new("Distribute ↔")).on_hover_text("Space the picked nodes evenly across").clicked() {
            new = Some(nodes::distribute(&p, &idx, true));
        }
        if ui.add_enabled(idx.len() >= 3, egui::Button::new("Distribute ↕")).on_hover_text("Space the picked nodes evenly down").clicked() {
            new = Some(nodes::distribute(&p, &idx, false));
        }
        // Stretch and rotate the picked nodes about their centre.
        if idx.len() >= 2 {
            if let Some(c) = nodes::nodes_centre(&p, &idx) {
                let about = |a: kurbo::Affine| kurbo::Affine::translate(c.to_vec2()) * a * kurbo::Affine::translate(-c.to_vec2());
                ui.add(DragValue::new(&mut self.objects.node_scale).range(1.0..=1000.0).suffix(" %"));
                if ui.button("Stretch").on_hover_text("Scale the picked nodes about their centre by this percentage").clicked() {
                    new = Some(nodes::transform_nodes(&p, &idx, about(kurbo::Affine::scale(self.objects.node_scale / 100.0))));
                }
                ui.add(DragValue::new(&mut self.objects.node_turn).range(-360.0..=360.0).suffix("°"));
                if ui.button("Rotate").on_hover_text("Turn the picked nodes about their centre (counter-clockwise)").clicked() {
                    new = Some(nodes::transform_nodes(&p, &idx, about(kurbo::Affine::rotate(-self.objects.node_turn.to_radians()))));
                }
                if ui.button("\u{21D4}").on_hover_text("Reflect the picked nodes left to right").clicked() {
                    new = Some(nodes::transform_nodes(&p, &idx, about(kurbo::Affine::scale_non_uniform(-1.0, 1.0))));
                }
                if ui.button("\u{21D5}").on_hover_text("Reflect the picked nodes top to bottom").clicked() {
                    new = Some(nodes::transform_nodes(&p, &idx, about(kurbo::Affine::scale_non_uniform(1.0, -1.0))));
                }
                ui.checkbox(&mut self.objects.elastic, "Elastic").on_hover_text("Elastic mode: dragging one of several picked nodes moves the others less the farther away they are, so the curve stretches like rubber");
            }
        }
        if ui.button("Reduce").on_hover_text("Fewer nodes, the shape kept within the tolerance").clicked() {
            new = Some(nodes::reduce(&p, self.objects.reduce_mm * MM));
        }
        ui.add(DragValue::new(&mut self.objects.reduce_mm).range(0.01..=10.0).speed(0.01).suffix(" mm"));
        ui.separator();
        if let Some(n) = new {
            let mut cmds = vec![Command::SetGeometry { id, geometry: Geometry::Path(n) }];
            if let (Some(out), Some(s)) = (extracted, self.engine.doc.find(id)) {
                if let Some((page, layer)) = self.locate(id) {
                    cmds.push(Command::AddShape { page, layer, shape: Shape { geometry: Geometry::Path(out), ..s.clone() } });
                }
            }
            self.apply(Command::Batch(cmds));
            self.objects.nodes.clear();
        }
    }

    fn delete_nodes_path(&self, p: &BezPath, idx: &[usize]) -> BezPath {
        let mut v = idx.to_vec();
        v.sort_unstable();
        v.iter().rev().fold(p.clone(), |acc, &i| nodes::delete_node(&acc, i))
    }

    /// Delete with the Shape tool and nodes picked: the nodes go. True when it did.
    pub fn delete_nodes(&mut self) -> bool {
        if self.tool != Tool::Shape {
            return false;
        }
        let Some((id, p, idx)) = self.node_target() else { return false };
        let n = self.delete_nodes_path(&p, &idx);
        if n.elements().is_empty() {
            self.apply(Command::DeleteShape { id });
        } else {
            self.set_path(id, n);
        }
        self.objects.nodes.clear();
        true
    }

    /// The picked nodes, filled in.
    pub fn node_overlay(&self, painter: &egui::Painter, view: Affine) {
        if self.tool != Tool::Shape {
            return;
        }
        // Every node of the selected curves, marked by type as CorelDRAW does:
        // cusp a diamond, smooth a square, symmetric a circle.
        let line = egui::Stroke::new(1.2, crate::canvas::ACCENT);
        for &id in &self.sel {
            let Some(s) = self.engine.doc.find(id) else { continue };
            let Geometry::Path(p) = &s.geometry else { continue };
            for i in nodes::nodes(p) {
                let Some(q) = p.elements()[i].end_point() else { continue };
                let c = view * (s.transform * q);
                let c = egui::pos2(c.x as f32, c.y as f32);
                match nodes::kind_of(p, i) {
                    NodeKind::Cusp => {
                        let d = 4.5;
                        let pts = vec![c + egui::vec2(0.0, -d), c + egui::vec2(d, 0.0), c + egui::vec2(0.0, d), c + egui::vec2(-d, 0.0)];
                        painter.add(egui::Shape::convex_polygon(pts, egui::Color32::WHITE, line));
                    }
                    NodeKind::Smooth => {
                        painter.rect(egui::Rect::from_center_size(c, egui::vec2(7.0, 7.0)), 0.0, egui::Color32::WHITE, line, egui::StrokeKind::Middle);
                    }
                    NodeKind::Symmetric => {
                        painter.circle(c, 3.8, egui::Color32::WHITE, line);
                    }
                }
            }
        }
        for &(id, i) in &self.objects.nodes {
            let Some(s) = self.engine.doc.find(id) else { continue };
            let Geometry::Path(p) = &s.geometry else { continue };
            if let Some(q) = p.elements().get(i).and_then(|e| e.end_point()) {
                let c = view * (s.transform * q);
                let r = egui::Rect::from_center_size(egui::pos2(c.x as f32, c.y as f32), egui::vec2(8.0, 8.0));
                painter.rect_filled(r, 0.0, crate::canvas::ACCENT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(app: &mut App, x: f64) -> ShapeId {
        let mut s = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((x, 100.0)));
        s.fill = Fill::Solid(Color::BLACK);
        app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0]
    }

    #[test]
    fn order_commands() {
        let mut app = App::default();
        let (a, b, c) = (rect(&mut app, 0.0), rect(&mut app, 20.0), rect(&mut app, 200.0));
        let order = |app: &App| app.engine.doc.pages[0].layers[0].shapes.iter().map(|s| s.id).collect::<Vec<_>>();
        app.sel = vec![a];
        app.reorder(0);
        assert_eq!(order(&app), [b, c, a]);
        app.reorder(3);
        assert_eq!(order(&app), [b, a, c]);
        app.sel = vec![b, c];
        app.reorder(4);
        assert_eq!(order(&app), [c, a, b]);
        // In front of: c goes just above a.
        app.sel = vec![c];
        app.objects.order_pick = Some(true);
        app.zoom = 1.0;
        app.objects_click(Point::new(10.0, 110.0), 1.0, false);
        assert_eq!(order(&app), [a, c, b]);
    }

    #[test]
    fn nodes_are_picked_and_deleted() {
        let mut app = App::default();
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((50.0, 0.0));
        p.line_to((100.0, 0.0));
        p.line_to((100.0, 50.0));
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Path(p), Affine::IDENTITY) })[0];
        app.sel = vec![id];
        app.tool = Tool::Shape;
        app.zoom = 1.0;
        assert!(app.objects_click(Point::new(50.0, 0.0), 1.0, false));
        assert_eq!(app.objects.nodes, [(id, 1)]);
        assert!(app.delete_nodes());
        let Geometry::Path(q) = &app.engine.doc.find(id).unwrap().geometry else { panic!() };
        assert_eq!(nodes::nodes(q).len(), 3);
    }
}
