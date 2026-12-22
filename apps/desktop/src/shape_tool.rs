//! The Shape tool beyond the nodes of curves: the nodes of rectangles (rounding the corners),
//! ellipses (pies and arcs) and polygons (stars); adding and deleting nodes by double-click,
//! bending a curve by dragging it between two nodes, and picking nodes with a marquee.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use crate::canvas::Tool;
use curvexa_core::{Command, Geometry, ShapeId, nodes, text};
use eframe::egui;
use kurbo::{Affine, Point, Rect};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// The point of an ellipse at `deg` degrees (anticlockwise, 0 = right; y runs down).
fn on_ellipse(rx: f64, ry: f64, deg: f64) -> Point {
    let a = deg.to_radians();
    Point::new(rx * a.cos(), -ry * a.sin())
}

/// The Shape tool's nodes on an object that is not a curve, in the object's own space.
pub fn handles(g: &Geometry) -> Vec<Point> {
    match *g {
        // The two ends of each corner's arc; with square corners each pair sits on its corner.
        Geometry::Rect { w, h, radius } => {
            let r = radius.clamp(0.0, w.abs().min(h.abs()) / 2.0);
            [(r, 0.0), (w - r, 0.0), (w, r), (w, h - r), (w - r, h), (r, h), (0.0, h - r), (0.0, r)].map(Point::from).to_vec()
        }
        Geometry::Ellipse { ry, .. } => vec![Point::new(0.0, -ry)],
        Geometry::Pie { rx, ry, start, end, .. } => vec![on_ellipse(rx, ry, start), on_ellipse(rx, ry, end)],
        // Corners at even numbers; between them the star's inner points (or the middles of the sides).
        Geometry::Polygon { sides, rx, ry, star } => {
            let n = sides.max(3) * 2;
            let inner = star.unwrap_or((PI / sides.max(3) as f64).cos());
            (0..n)
                .map(|i| {
                    let (r, a) = (if i % 2 == 1 { inner } else { 1.0 }, TAU * i as f64 / n as f64 - FRAC_PI_2);
                    Point::new(rx * r * a.cos(), ry * r * a.sin())
                })
                .collect()
        }
        Geometry::Text { .. } => text_nodes(g),
        _ => vec![],
    }
}

/// A text's character nodes, as CorelDRAW's Shape tool shows them: one at the left end of each
/// character's baseline, where the character stands now.
fn text_nodes(g: &Geometry) -> Vec<Point> {
    let Some((runs, font, size, align, para)) = g.text_runs() else { return vec![] };
    let line_h = para.line_height(size);
    let carets = text::carets_para(&runs, font, size, line_h, align, &para);
    let lines = carets.last().map_or(1, |c| c.1 + 1);
    let y = para.baselines(lines, line_h, size);
    // How far each character has been moved already.
    let moved = runs.iter().flat_map(|s| s.text.chars().map(move |_| (s.offset_x * s.size.unwrap_or(size), -s.shift)));
    carets.iter().zip(moved).map(|(&(x, line), (dx, dy))| Point::new(x + dx, y[line] + dy)).collect()
}

/// The object after its node `idx` is dragged to `q` (its own space). `step` keeps angles to
/// 15 degree steps. A rectangle's corners round; an ellipse becomes a pie when the node is
/// dragged inside it and an arc outside; a polygon's side nodes make it a star and its corner
/// nodes resize it.
pub fn dragged(g: &Geometry, idx: usize, q: Point, step: bool) -> Option<Geometry> {
    let angle = |rx: f64, ry: f64| {
        let a = (-q.y / ry).atan2(q.x / rx).to_degrees().rem_euclid(360.0);
        if step { (a / 15.0).round() * 15.0 } else { (a * 10.0).round() / 10.0 }
    };
    let outside = |rx: f64, ry: f64| (q.x / rx).powi(2) + (q.y / ry).powi(2) > 1.0;
    Some(match *g {
        Geometry::Rect { w, h, .. } => {
            let (dx, dy) = (q.x.min(w - q.x).max(0.0), q.y.min(h - q.y).max(0.0));
            Geometry::Rect { w, h, radius: dx.max(dy).min(w.abs().min(h.abs()) / 2.0) }
        }
        Geometry::Ellipse { rx, ry } if rx.abs() > 1e-9 && ry.abs() > 1e-9 => Geometry::Pie { rx, ry, start: 90.0, end: angle(rx, ry), arc: outside(rx, ry) },
        Geometry::Pie { rx, ry, start, end, .. } if rx.abs() > 1e-9 && ry.abs() > 1e-9 => {
            let a = angle(rx, ry);
            let (start, end) = if idx == 0 { (a, end) } else { (start, a) };
            Geometry::Pie { rx, ry, start, end, arc: outside(rx, ry) }
        }
        Geometry::Polygon { sides, rx, ry, star } if rx.abs() > 1e-9 && ry.abs() > 1e-9 => {
            let k = (q.x / rx).hypot(q.y / ry);
            if idx % 2 == 1 {
                // Back on the straight side (within 1%) it is a plain polygon again.
                let flat = (PI / sides.max(3) as f64).cos();
                let r = k.clamp(0.02, 1.0);
                Geometry::Polygon { sides, rx, ry, star: ((r - flat).abs() > 0.01).then_some(r) }
            } else {
                let k = k.max(0.01);
                Geometry::Polygon { sides, rx: rx * k, ry: ry * k, star: star.map(|s| (s / k).min(1.0)) }
            }
        }
        // A character's node: that character moves, the others stay (Ctrl: along the line only).
        Geometry::Text { text: ref plain, ref font, size, ref spans, align, wrap, ref para } => {
            let d = q - *handles(g).get(idx)?;
            let runs = text::restyle(&text::runs(plain, spans), idx..idx + 1, |s| {
                s.offset_x += d.x / s.size.unwrap_or(size);
                s.shift -= if step { 0.0 } else { d.y };
            });
            Geometry::Text { text: plain.clone(), font: font.clone(), size, spans: runs, align, wrap, para: para.clone() }
        }
        _ => return None,
    })
}

impl App {
    /// The node of a selected rectangle, ellipse, pie or polygon at the page point `p`.
    pub fn shape_handle_at(&self, p: Point, tol: f64) -> Option<(ShapeId, usize)> {
        let mut best = None;
        let mut best_d = tol;
        for s in self.sel.iter().filter_map(|&id| self.engine.doc.find(id)) {
            for (i, q) in handles(&s.geometry).into_iter().enumerate() {
                let d = (s.transform * q - p).hypot();
                if d <= best_d {
                    (best, best_d) = (Some((s.id, i)), d);
                }
            }
        }
        best
    }

    /// The segment of a selected curve under the page point `p`: the object, the element the
    /// segment ends at, and where along it.
    pub fn segment_at(&self, p: Point, tol: f64) -> Option<(ShapeId, usize, f64)> {
        self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).find_map(|s| {
            let Geometry::Path(path) = &s.geometry else { return None };
            let scale = s.transform.determinant().abs().sqrt().max(1e-9);
            let (i, t, d) = nodes::nearest_segment(path, s.transform.inverse() * p)?;
            (d * scale <= tol).then_some((s.id, i, t))
        })
    }

    /// Picks every node of the selected curves (Select All > Nodes; Ctrl+A with the Shape tool).
    pub fn select_all_nodes(&mut self) {
        let doc = &self.engine.doc;
        self.objects.nodes = self
            .sel
            .iter()
            .filter_map(|&id| match &doc.find(id)?.geometry {
                Geometry::Path(p) => Some(nodes::nodes(p).into_iter().map(move |i| (id, i))),
                _ => None,
            })
            .flatten()
            .collect();
    }

    /// Shape tool double-click: on a node deletes it, on a curve adds a node there.
    /// True when it did either.
    pub fn shape_double_click(&mut self, p: Point, tol: f64) -> bool {
        if let Some((id, elem, 2)) = self.node_at(p, tol * 1.5) {
            let Some(Geometry::Path(path)) = self.engine.doc.find(id).map(|s| s.geometry.clone()) else { return false };
            self.objects.nodes.clear();
            self.apply(Command::SetGeometry { id, geometry: Geometry::Path(nodes::delete_node(&path, elem)) });
            return true;
        }
        if let Some((id, elem, t)) = self.segment_at(p, tol * 1.5) {
            let Some(Geometry::Path(path)) = self.engine.doc.find(id).map(|s| s.geometry.clone()) else { return false };
            self.apply(Command::SetGeometry { id, geometry: Geometry::Path(nodes::split_at(&path, elem, t)) });
            // The new node ends the first half, at the place the old segment ended.
            self.objects.nodes = vec![(id, elem)];
            return true;
        }
        false
    }

    /// Shape tool marquee: picks the nodes of the selected curves inside `r` (Shift adds).
    /// False when no curve is selected, so that the marquee selects objects instead.
    pub fn marquee_nodes(&mut self, r: Rect, shift: bool) -> bool {
        let doc = &self.engine.doc;
        let mut found = vec![];
        let mut curves = false;
        for s in self.sel.iter().filter_map(|&id| doc.find(id)) {
            let Geometry::Path(path) = &s.geometry else { continue };
            curves = true;
            for i in nodes::nodes(path) {
                if path.elements()[i].end_point().is_some_and(|q| r.contains(s.transform * q)) {
                    found.push((s.id, i));
                }
            }
        }
        if !curves {
            return false;
        }
        if shift {
            found.retain(|n| !self.objects.nodes.contains(n));
            self.objects.nodes.extend(found);
        } else {
            self.objects.nodes = found;
        }
        true
    }

    /// The nodes of the selected rectangles, ellipses, pies and polygons, drawn hollow as
    /// CorelDRAW draws them.
    pub fn shape_handle_overlay(&self, painter: &egui::Painter, view: Affine) {
        if self.tool != Tool::Shape {
            return;
        }
        let line = egui::Stroke::new(1.2, crate::canvas::ACCENT);
        for s in self.sel.iter().filter_map(|&id| self.engine.doc.find(id)) {
            for q in handles(&s.geometry) {
                let c = view * (s.transform * q);
                painter.rect(egui::Rect::from_center_size(egui::pos2(c.x as f32, c.y as f32), egui::vec2(7.0, 7.0)), 0.0, egui::Color32::WHITE, line, egui::StrokeKind::Middle);
            }
        }
    }

    /// What the Shape tool does on the selected object, for the property bar; with a button to
    /// convert objects it cannot shape (text, groups, effects) to curves.
    pub fn shape_tool_hint(&mut self, ui: &mut egui::Ui) {
        let Some(g) = self.sel.first().and_then(|&id| self.engine.doc.find(id)).map(|s| &s.geometry) else {
            ui.weak("Click an object to shape it");
            ui.separator();
            return;
        };
        let hint = match g {
            Geometry::Path(_) => "Click a node to pick it (Shift adds, or drag a box round several) \u{00B7} drag a node, a handle or the curve \u{00B7} double-click adds or deletes a node",
            Geometry::Rect { .. } => "Drag a corner node along a side to round the corners",
            Geometry::Ellipse { .. } | Geometry::Pie { .. } => "Drag the node round: inside the ellipse makes a pie, outside an arc (Ctrl: 15\u{00B0} steps)",
            Geometry::Polygon { .. } => "Drag a node on a side in or out to make a star \u{00B7} drag a corner node to resize",
            Geometry::Text { .. } => "Drag a character's node to move that character (Ctrl: along the line only)",
            Geometry::Connector(_) | Geometry::Dimension(_) => "Drag an end onto an object to attach it there, or anywhere else to free it",
            _ => "",
        };
        if hint.is_empty() {
            ui.weak("The Shape tool edits the nodes of curves:");
            if ui.button("Convert to Curves").on_hover_text(&*crate::ui_style::keys("Ctrl+Q: the object becomes a curve whose nodes can be edited")).clicked() {
                self.to_curves();
            }
        } else {
            ui.weak(crate::ui_style::keys(hint));
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::PathEl;

    #[test]
    fn shape_tool_nodes_of_plain_shapes() {
        // A rectangle's corner node dragged 12 along the top edge rounds the corners by 12.
        let rect = Geometry::Rect { w: 100.0, h: 60.0, radius: 0.0 };
        assert_eq!(handles(&rect).len(), 8);
        assert_eq!(dragged(&rect, 0, Point::new(12.0, 0.0), false), Some(Geometry::Rect { w: 100.0, h: 60.0, radius: 12.0 }));
        // Never more than half the shorter side.
        assert_eq!(dragged(&rect, 0, Point::new(50.0, 30.0), false), Some(Geometry::Rect { w: 100.0, h: 60.0, radius: 30.0 }));
        // An ellipse's node starts at the top; dragged inside to the right it leaves a pie, outside an arc.
        let ell = Geometry::Ellipse { rx: 50.0, ry: 30.0 };
        assert_eq!(handles(&ell), [Point::new(0.0, -30.0)]);
        assert_eq!(dragged(&ell, 0, Point::new(20.0, 0.0), false), Some(Geometry::Pie { rx: 50.0, ry: 30.0, start: 90.0, end: 0.0, arc: false }));
        let arc = dragged(&ell, 0, Point::new(0.0, 80.0), false).unwrap();
        assert_eq!(arc, Geometry::Pie { rx: 50.0, ry: 30.0, start: 90.0, end: 270.0, arc: true });
        // Its two nodes sit on the ellipse at their angles, and each drags its own angle.
        let h = handles(&arc);
        assert!((h[0] - Point::new(0.0, -30.0)).hypot() < 1e-9 && (h[1] - Point::new(0.0, 30.0)).hypot() < 1e-9);
        assert_eq!(dragged(&arc, 0, Point::new(-10.0, 0.0), true), Some(Geometry::Pie { rx: 50.0, ry: 30.0, start: 180.0, end: 270.0, arc: false }));
        // A pentagon: ten nodes; a side node pulled half-way in makes a star, a corner node resizes.
        let poly = Geometry::Polygon { sides: 5, rx: 40.0, ry: 40.0, star: None };
        let h = handles(&poly);
        assert_eq!(h.len(), 10);
        let star = dragged(&poly, 1, (h[1].to_vec2() * 0.5).to_point(), false).unwrap();
        assert!(matches!(star, Geometry::Polygon { star: Some(r), .. } if (r - 0.5 * (PI / 5.0).cos()).abs() < 1e-9), "{star:?}");
        assert_eq!(dragged(&poly, 1, h[1], false), Some(poly.clone()));
        assert!(matches!(dragged(&poly, 0, Point::new(0.0, -80.0), false), Some(Geometry::Polygon { rx, ry, .. }) if (rx - 80.0).abs() < 1e-9 && (ry - 80.0).abs() < 1e-9));
        // The star's inner nodes are where its path has them.
        let star_path = star.to_local_path();
        let on_path: Vec<Point> = star_path.elements().iter().filter(|e| !matches!(e, PathEl::ClosePath)).filter_map(|e| e.end_point()).collect();
        assert!(handles(&star).iter().zip(&on_path).all(|(a, b)| (*a - *b).hypot() < 1e-9));
    }

    #[test]
    fn text_character_nodes_move_one_character() {
        let g = Geometry::Text { text: "ABC".into(), font: "Arial".into(), size: 20.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() };
        let h = handles(&g);
        assert_eq!(h.len(), 3);
        let by = kurbo::Vec2::new(4.0, -6.0);
        let n = handles(&dragged(&g, 1, h[1] + by, false).unwrap());
        assert!((n[1] - h[1] - by).hypot() < 1e-6 && (n[0] - h[0]).hypot() < 1e-6 && (n[2] - h[2]).hypot() < 1e-6, "{h:?} {n:?}");
        // Ctrl keeps it on the line.
        let n = handles(&dragged(&g, 1, h[1] + by, true).unwrap());
        assert!((n[1] - h[1] - kurbo::Vec2::new(4.0, 0.0)).hypot() < 1e-6, "{n:?}");
    }

    #[test]
    fn curves_gain_nodes_and_bend() {
        let mut p = kurbo::BezPath::new();
        p.move_to((0.0, 0.0));
        p.curve_to((30.0, 0.0), (70.0, 0.0), (100.0, 0.0));
        p.line_to((100.0, 50.0));
        // The nearest segment to a point just off the first curve, a quarter along.
        let (i, t, d) = nodes::nearest_segment(&p, Point::new(25.0, 2.0)).unwrap();
        assert!(i == 1 && d < 2.01 && t > 0.1 && t < 0.4, "{i} {t} {d}");
        // A node added there keeps the shape and adds one element.
        let split = nodes::split_at(&p, i, t);
        assert_eq!(split.elements().len(), p.elements().len() + 1);
        assert!(nodes::nearest_segment(&split, Point::new(60.0, 0.0)).unwrap().2 < 0.01);
        // Dragging the curve at its middle by (0, 10) moves that point by (0, 10); the ends stay.
        use kurbo::ParamCurve;
        let bent = nodes::drag_segment(&p, 1, 0.5, kurbo::Vec2::new(0.0, 10.0));
        let seg = bent.segments().next().unwrap();
        assert!((seg.eval(0.5) - Point::new(50.0, 10.0)).hypot() < 1e-9 && seg.eval(0.0) == Point::ZERO && seg.eval(1.0) == Point::new(100.0, 0.0));
        // A straight line stays as it is.
        assert_eq!(nodes::drag_segment(&p, 2, 0.5, kurbo::Vec2::new(5.0, 5.0)), p);
    }
}
