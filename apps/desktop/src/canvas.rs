//! Drawing canvas: view (pan/zoom), rendering, tools, snapping, rulers, guides and overlays.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use eframe::egui::{self, Color32, PointerButton, Pos2, Rect as ERect, Sense, Stroke as EStroke, StrokeKind, TextureOptions};
use kurbo::{Affine, BezPath, PathEl, Point, Rect};
use curvexa_core::{Color, Command, Fill, Geometry, Guide, Shape, ShapeId, envelope, move_path_point};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Pick,
    // Tools CorelDRAW has in its toolbox that are one tool with a setting here: `set_tool`
    // turns each into the tool `base` gives, so `App.tool` never holds one of these.
    Smooth,
    Smear,
    Twirl,
    Attract,
    Repel,
    Smudge,
    Roughen,
    ArtMedia,
    BasicShapes,
    ArrowShapes,
    FlowchartShapes,
    BannerShapes,
    CalloutShapes,
    DimParallel,
    DimHV,
    DimAngular,
    DimSegment,
    Callout3,
    ConnStraight,
    ConnRight,
    ConnRounded,
    AnchorEdit,
    ColorEyedropper,
    /// Drag from an object for a solid shadow running that way.
    BlockShadowTool,
    Shape,
    Freehand,
    Bezier,
    Rect,
    Ellipse,
    Polygon,
    Star,
    Text,
    Dimension,
    Connector,
    Eyedropper,
    Eraser,
    Spiral,
    GraphPaper,
    /// 3-point rectangle, ellipse and curve: drag one side, click the third point.
    Rect3,
    Ellipse3,
    Curve3,
    /// Smooth, Smear, Twirl, Attract, Repel, Smudge, Roughen (see `App.shaping.brush`).
    ShapeBrush,
    /// Freehand Pick: draw round objects to select them.
    Lasso,
    FreeTransform,
    LiveSketch,
    SmartFill,
    ShapeBuilder,
    /// Click a stretch of line between crossings to delete it.
    VirtualDelete,
    /// Comic-style radial or parallel lines filling a dragged box.
    Impact,
    /// Smart Drawing: a rough stroke becomes a line, triangle, rectangle or ellipse.
    SmartDraw,
    /// Pressure brush: a stroke whose width follows pen pressure (or, with a mouse, slowness).
    Pressure,
    /// Click to zoom in (Shift: out), drag a box to zoom to it.
    Zoom,
    /// Drag to move the view.
    Pan,
    /// Drag a box: the selection (or everything on the layer) is cut to it.
    Crop,
    /// Drag a line across shapes to cut them in two along it.
    Knife,
    /// Drag a straight line (Ctrl: in 15° steps).
    Line2,
    /// Pen: as the Bézier tool, click for corners and drag for curves.
    Pen,
    /// Click points; straight segments only (Enter or double-click finishes).
    Polyline,
    /// Click control points of a smooth curve (Enter or double-click finishes; click the first to close).
    BSpline,
    /// Interactive effect tools: drag on an object to give it the effect, shown live.
    DropShadow,
    ContourTool,
    BlendTool,
    DistortTool,
    EnvelopeTool,
    ExtrudeTool,
    Transparency,
    InteractiveFill,
    MeshFill,
    PerfectShape,
    ComplexStar,
    Table,
}

impl Tool {
    pub const BRUSHES: [(Tool, curvexa_core::brush::Brush); 7] = {
        use curvexa_core::brush::Brush as B;
        [(Tool::Smooth, B::Smooth), (Tool::Smear, B::Smear), (Tool::Twirl, B::Twirl), (Tool::Attract, B::Attract), (Tool::Repel, B::Repel), (Tool::Smudge, B::Smudge), (Tool::Roughen, B::Roughen)]
    };
    /// In the order of `perfect::FAMILIES`.
    pub const FAMILIES: [Tool; 5] = [Tool::BasicShapes, Tool::ArrowShapes, Tool::FlowchartShapes, Tool::BannerShapes, Tool::CalloutShapes];

    /// The tool that does the work of this toolbox entry.
    pub fn base(self) -> Tool {
        match self {
            Tool::Smooth | Tool::Smear | Tool::Twirl | Tool::Attract | Tool::Repel | Tool::Smudge | Tool::Roughen => Tool::ShapeBrush,
            Tool::ArtMedia => Tool::Freehand,
            Tool::BasicShapes | Tool::ArrowShapes | Tool::FlowchartShapes | Tool::BannerShapes | Tool::CalloutShapes => Tool::PerfectShape,
            Tool::DimParallel | Tool::DimHV | Tool::DimAngular | Tool::DimSegment | Tool::Callout3 => Tool::Dimension,
            Tool::ConnStraight | Tool::ConnRight | Tool::ConnRounded => Tool::Connector,
            Tool::AnchorEdit => Tool::Shape,
            Tool::ColorEyedropper => Tool::Eyedropper,
            t => t,
        }
    }
}

/// The gesture in progress on the canvas.
pub enum Drag {
    None,
    Marquee(Point),
    Move(Point),
    /// Scale about `anchor`; `handle` is where the grabbed handle started.
    Scale { anchor: Point, handle: Point, axes: (bool, bool) },
    Create(Point),
    /// Pan tool: the page point held under the pointer.
    Pan(Point),
    /// An interactive effect tool's drag from `start` on object `id`.
    Effect { id: ShapeId, start: Point },
    /// A fountain fill's colour stop `index` slid along the Interactive Fill arrow.
    Stop { id: ShapeId, index: usize },
    Freehand(Vec<Point>),
    /// A shape-edit brush stroke so far.
    Brush(Vec<Point>),
    /// The Freehand Pick tool's outline so far.
    Lasso(Vec<Point>),
    /// Free Transform from `anchor`; `first` is the direction of the first move.
    Free { anchor: Point, first: Option<kurbo::Vec2> },
    /// Dragging the caret through text being typed into.
    TextSelect,
    /// Dragging handle `handle` of an envelope (see `envelope::handles`).
    Envelope { id: ShapeId, handle: usize, start: Point },
    /// Moving a distortion's centre.
    DistortCentre(ShapeId),
    /// Moving point `idx` of a dimension, an end of a connector, or a symmetry's centre.
    TechPoint { id: ShapeId, idx: usize },
    /// Moving vanishing point `idx` of the perspective grid.
    GridVanish(usize),
    /// Dragging a distortion's amount handle.
    DistortAmount(ShapeId),
    /// Moving an extrusion's vanishing point.
    Vanish(ShapeId),
    /// Moving node `idx` of a mesh fill.
    MeshNode { id: ShapeId, idx: usize, start: Point },
    /// Moving handle `which` of mesh node `idx` (it curves the grid lines through the node).
    MeshHandle { id: ShapeId, idx: usize, which: usize, start: Point },
    Node { id: ShapeId, elem: usize, which: usize, start: Point },
    /// Shape tool on a rectangle, ellipse, pie or polygon: one of its nodes.
    ShapeHandle { id: ShapeId, idx: usize },
    /// Shape tool on a curve between two nodes: the segment ending at `elem`, grabbed at `t`.
    Segment { id: ShapeId, elem: usize, t: f64, start: Point },
    PenHandle,
    /// Dragging a guide; `idx` is None for a new one pulled from a ruler.
    Guide { vertical: bool, idx: Option<usize> },
    /// Rotate mode: turning about `pivot`, grabbed at `start`.
    Rotate { pivot: Point, start: Point },
    /// Rotate mode: skewing from a side handle, the opposite side staying put.
    Skew { anchor: Point, handle: Point, horizontal: bool },
    /// Rotate mode: moving the centre of rotation.
    Pivot,
}

impl Drag {
    /// Whether it moves, sizes or turns the selected objects.
    pub fn moves(&self) -> bool {
        matches!(self, Drag::Move(_) | Drag::Scale { .. } | Drag::Rotate { .. } | Drag::Skew { .. })
    }
}

/// Rotation about `pivot` taking `start` round to the direction of `now`;
/// with `snap`, to whole steps of 15° as CorelDRAW's Ctrl does.
pub fn rotation(pivot: Point, start: Point, now: Point, snap: bool) -> Affine {
    let mut a = (now - pivot).atan2() - (start - pivot).atan2();
    if snap {
        let step = 15f64.to_radians();
        a = (a / step).round() * step;
    }
    Affine::rotate_about(a, pivot)
}

/// Skew dragging `handle` to `now`, keeping the line through `anchor` fixed:
/// horizontally for top/bottom handles, vertically for left/right ones.
pub fn skew(anchor: Point, handle: Point, now: Point, horizontal: bool) -> Affine {
    let (k, m) = if horizontal {
        let h = handle.y - anchor.y;
        if h.abs() < 1e-9 { return Affine::IDENTITY }
        let k = (now.x - handle.x) / h;
        (k, Affine::new([1.0, 0.0, k, 1.0, 0.0, 0.0]))
    } else {
        let w = handle.x - anchor.x;
        if w.abs() < 1e-9 { return Affine::IDENTITY }
        let k = (now.y - handle.y) / w;
        (k, Affine::new([1.0, k, 0.0, 1.0, 0.0, 0.0]))
    };
    if !k.is_finite() {
        return Affine::IDENTITY;
    }
    Affine::translate(anchor.to_vec2()) * m * Affine::translate(-anchor.to_vec2())
}

/// Selection handles as fractions of the bounding box.
const HANDLES: [(f64, f64); 8] = [(0., 0.), (0.5, 0.), (1., 0.), (1., 0.5), (1., 1.), (0.5, 1.), (0., 1.), (0., 0.5)];
pub(crate) const ACCENT: Color32 = Color32::from_rgb(0, 120, 215);
const GUIDE: Color32 = Color32::from_rgb(40, 40, 255);
/// Ruler thickness in screen points.
const RULER: f32 = 18.0;

/// The zoom at which the page shows at its real size (points to screen pixels, 96 per inch).
pub const ACTUAL_ZOOM: f64 = 96.0 / 72.0;
/// Snap distance in screen points.
pub const SNAP: f64 = 8.0;

/// Bézier path through pen nodes (anchor, outgoing handle); incoming handles mirror outgoing ones.
fn pen_path(pts: &[(Point, Point)], close: bool) -> BezPath {
    let seg = |path: &mut BezPath, a: (Point, Point), b: (Point, Point)| {
        if a.1 == a.0 && b.1 == b.0 {
            path.line_to(b.0)
        } else {
            path.curve_to(a.1, b.0 - (b.1 - b.0), b.0)
        }
    };
    let mut path = BezPath::new();
    path.move_to(pts[0].0);
    for w in pts.windows(2) {
        seg(&mut path, w[0], w[1]);
    }
    if close {
        seg(&mut path, *pts.last().unwrap(), pts[0]);
        path.close_path();
    }
    path
}

/// Where a distortion's amount handle sits: right of the centre by the push/pull
/// amount, above it by the zipper amplitude, round it at the twist angle.
fn amount_handle(base: &Shape, d: &curvexa_core::distort::Distortion, centre: Point) -> Point {
    use curvexa_core::distort::Distortion;
    let b = base.bbox();
    let reach = (b.width() / 2.0).max(b.height() / 2.0).max(1e-6);
    match *d {
        Distortion::PushPull { amplitude } => centre + kurbo::Vec2::new(amplitude / 100.0 * reach, 0.0),
        Distortion::Zipper { amplitude, .. } => centre + kurbo::Vec2::new(0.0, -amplitude / 100.0 * reach),
        Distortion::Twister { angle } => centre + kurbo::Vec2::from_angle(angle.to_radians()) * reach * 0.6,
    }
}

pub(crate) fn pos(p: Point) -> Pos2 {
    Pos2::new(p.x as f32, p.y as f32)
}

/// Strokes a path given in screen coordinates.
fn draw_path(painter: &egui::Painter, path: &BezPath, stroke: EStroke) {
    let mut pts: Vec<Pos2> = vec![];
    let flush = |pts: &mut Vec<Pos2>| {
        if pts.len() > 1 {
            painter.add(egui::Shape::line(std::mem::take(pts), stroke));
        }
        pts.clear();
    };
    kurbo::flatten(path.iter(), 0.25, |el| match el {
        PathEl::MoveTo(p) => {
            flush(&mut pts);
            pts.push(pos(p));
        }
        PathEl::LineTo(p) => pts.push(pos(p)),
        PathEl::ClosePath => {
            if let Some(&f) = pts.first() {
                pts.push(f);
            }
        }
        _ => {}
    });
    flush(&mut pts);
}

impl App {
    /// Page points -> screen points.
    fn view(&self, rect: ERect) -> Affine {
        Affine::translate(((rect.min.x + self.pan.x) as f64, (rect.min.y + self.pan.y) as f64)) * Affine::scale(self.zoom)
    }

    pub fn to_page(&self, rect: ERect, p: Pos2) -> Point {
        self.view(rect).inverse() * Point::new(p.x as f64, p.y as f64)
    }

    /// Facing pages: the spread's other page and its x offset from this page (points).
    fn facing_offset(&self) -> Option<(usize, f64)> {
        if !self.view.facing || self.view.pixel {
            return None;
        }
        let pages = &self.engine.doc.pages;
        let (other, right) = crate::view_ui::facing_partner(self.page, pages.len())?;
        Some((other, if right { pages[self.page].width } else { -pages[other].width }))
    }

    pub fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        if resp.hovered() {
            use egui::CursorIcon as C;
            let icon = match self.tool {
                Tool::Pan if resp.dragged() => C::Grabbing,
                Tool::Pan => C::Grab,
                Tool::Zoom => C::ZoomIn,
                Tool::Text => C::Text,
                Tool::Pick | Tool::Shape => C::Default,
                Tool::Eyedropper => C::Cell,
                _ => C::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        let rect = resp.rect;
        // A resized window (maximised, say) fits the page again, as long as the view is still the
        // fitted one: once the user zooms or scrolls, their view is kept.
        if rect.size() != self.canvas_size && self.fitted == Some((self.zoom, self.pan)) {
            self.fit = true;
        }
        self.canvas_size = rect.size();
        let page = &self.engine.doc.pages[self.page];
        if self.fit && rect.width() > 50.0 {
            let (w, h) = (rect.width() as f64, rect.height() as f64);
            self.zoom = ((w - 60.0) / page.width).min((h - 60.0) / page.height).max(0.01);
            self.pan = egui::vec2(((w - page.width * self.zoom) / 2.0) as f32, ((h - page.height * self.zoom) / 2.0) as f32);
            self.fit = false;
            self.fitted = Some((self.zoom, self.pan));
        }

        // Pen pressure, when the system reports it (pens arrive as touches with a force).
        if let Some(f) = ui.input(|i| i.events.iter().rev().find_map(|e| match e {
            egui::Event::Touch { force: Some(f), .. } => Some(*f),
            _ => None,
        })) {
            self.shaping.force = Some(f);
        }
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        self.cursor = pointer.map(|p| self.to_page(rect, p));
        if let Some(hp) = resp.hover_pos() {
            // Ctrl+wheel and touchpad pinches arrive as a zoom factor; plain wheel and two-finger
            // touchpad movement as a scroll (Shift+wheel sideways).
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
            let zoom_by = |app: &mut Self, factor: f64| {
                // Zoom about the pointer.
                let new = (app.zoom * factor).clamp(0.01, 256.0);
                let rel = hp - rect.min;
                app.pan = rel - (rel - app.pan) * (new / app.zoom) as f32;
                app.zoom = new;
            };
            if pinch != 1.0 {
                zoom_by(self, pinch as f64);
            }
            if scroll != egui::Vec2::ZERO {
                if self.wheel_zooms {
                    zoom_by(self, (scroll.y as f64 * 0.0025).exp());
                } else {
                    self.pan += scroll;
                }
            }
        }
        if resp.dragged_by(PointerButton::Middle) {
            self.pan += resp.drag_delta();
        }
        // A click on the facing page makes it the page being worked on, without moving the view.
        if let (true, Some(p), Some((other, dx))) = (resp.clicked(), self.cursor, self.facing_offset()) {
            let o = &self.engine.doc.pages[other];
            if Rect::new(dx, 0.0, dx + o.width, o.height).contains(p) {
                self.page = other;
                self.layer = 0;
                self.sel.clear();
                self.pan.x += (dx * self.zoom) as f32;
                return;
            }
        }
        // The Shape Builder's highlight goes when the pointer leaves the canvas (for menus and
        // dockers), unless a drag is under way.
        if self.tool == Tool::ShapeBuilder && !resp.hovered() && !matches!(self.drag, Drag::Freehand(_)) {
            self.shaping.builder_hint.1.clear();
        }
        // Right-click menu, for the tools that do not use the right button themselves (the pen
        // tools finish a curve with it; Interactive Fill removes a colour stop).
        let pen = matches!(self.tool, Tool::Bezier | Tool::Pen | Tool::Polyline | Tool::BSpline | Tool::InteractiveFill);
        if !pen {
            if resp.secondary_clicked() {
                // The object under the pointer is what the menu acts on (unless it is already selected).
                if let Some(p) = self.cursor {
                    if let Some(id) = self.engine.doc.pages[self.page].hit(p, 4.0 / self.zoom) {
                        if !self.sel.contains(&id) {
                            self.sel = vec![id];
                        }
                    }
                }
            }
            resp.context_menu(|ui| self.canvas_menu(ui));
        }
        if let Some(p) = self.cursor {
            self.handle_tool(ui, &resp, rect, p);
            // Object hints: the data of the object under a resting pointer.
            if matches!(self.drag, Drag::None) && self.tool == Tool::Pick {
                if let Some(h) = self.hint_at(p) {
                    resp.clone().on_hover_text(h);
                }
            }
        }

        // Limitation: whole-page render on change; tile when large documents get slow.
        let ppp = ui.ctx().pixels_per_point();
        let (w, h) = ((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32);
        let view_px = Affine::scale(ppp as f64) * Affine::translate((self.pan.x as f64, self.pan.y as f64)) * Affine::scale(self.zoom);
        // Pixel view: the page drawn one pixel per point, shown enlarged with hard pixels.
        let pixel = self.view.pixel.then(|| {
            let page = &self.engine.doc.pages[self.page];
            (page.width.ceil().max(1.0) as u32, page.height.ceil().max(1.0) as u32)
        });
        // Everything the picture depends on: hovering, tooltips and timers leave it as it is.
        let key = Some(CanvasKey {
            rev: self.engine.rev(),
            page: self.page,
            view: view_px.as_coeffs().map(f64::to_bits),
            size: (w, h),
            pixel,
            mode: self.colour.mode,
            alarm: self.colour.gamut_alarm,
            display: self.view.display,
            facing: self.facing_offset().map(|(p, dx)| (p, dx.to_bits())),
            cms: self.colour.cms.as_ref().map_or(0, |c| std::sync::Arc::as_ptr(c) as usize),
            // Preview Selected Only shows the selection, so a new selection is a new picture.
            sel: if self.view.preview_selected { self.sel.clone() } else { vec![] },
        });
        let pm = if key == self.texture_key && self.texture.is_some() {
            None
        } else if let Some((pw, ph)) = pixel {
            curvexa_render::render_canvas(&self.shown_page(), Affine::IDENTITY, pw, ph)
        } else if self.colour.mode == crate::prepress_ui::ViewMode::Overprint {
            let cms = self.cms();
            curvexa_render::render_overprint(&self.engine.doc, self.page, view_px, w, h, cms.as_deref(), [0x30, 0x33, 0x39, 0xFF])
        } else {
            let mut pm = curvexa_render::render_canvas(&self.shown_page(), view_px, w, h);
            // Facing pages: the spread's other page beside this one.
            if let (Some(pm), Some((other, dx))) = (pm.as_mut(), self.facing_offset()) {
                let partner = curvexa_core::library::composed(&self.engine.doc, other);
                curvexa_render::draw_sheet(pm, &partner, view_px * Affine::translate((dx, 0.0)));
            }
            pm
        };
        if let Some(pm) = pm {
            self.texture_key = key;
            let img = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
            match &mut self.texture {
                Some(t) => t.set(img, TextureOptions::NEAREST),
                None => self.texture = Some(ui.ctx().load_texture("canvas", img, TextureOptions::NEAREST)),
            }
        }
        if let Some(t) = &self.texture {
            let at = match pixel {
                Some((pw, ph)) => {
                    painter.rect_filled(rect, 0.0, Color32::from_gray(200));
                    let v = self.view(rect);
                    let r = v.transform_rect_bbox(Rect::new(0.0, 0.0, pw as f64, ph as f64));
                    ERect::from_min_max(egui::pos2(r.x0 as f32, r.y0 as f32), egui::pos2(r.x1 as f32, r.y1 as f32))
                }
                None => rect,
            };
            painter.image(t.id(), at, ERect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        self.view_grids(&painter, rect);
        self.overlays(ui, &painter, rect);
        self.draw_text_edit(&painter, self.view(rect));
        self.node_overlay(&painter, self.view(rect));
        self.shape_handle_overlay(&painter, self.view(rect));
        self.table_overlay(&painter, self.view(rect));
        self.rulers(&painter, rect);
        self.scrollbars(ui, rect);
    }

    /// Scroll bars along the bottom and right of the canvas. The scrollable extent is the page
    /// with half a window of room round it (and whatever is in view); the thumb shows the window.
    fn scrollbars(&mut self, ui: &egui::Ui, rect: ERect) {
        const BAR: f32 = 10.0;
        let page = &self.engine.doc.pages[self.page];
        let origin = rect.min + self.pan;
        let sheet = ERect::from_min_size(origin, egui::vec2((page.width * self.zoom) as f32, (page.height * self.zoom) as f32));
        let view = ERect::from_min_max(rect.min + egui::vec2(RULER, RULER), rect.max - egui::vec2(BAR, BAR));
        let total = sheet.expand2(view.size() * 0.5).union(view);
        let tracks = [
            (ERect::from_min_max(egui::pos2(view.min.x, rect.max.y - BAR), egui::pos2(view.max.x, rect.max.y)), 0usize),
            (ERect::from_min_max(egui::pos2(rect.max.x - BAR, view.min.y), egui::pos2(rect.max.x, view.max.y)), 1usize),
        ];
        let bg = crate::ui_style::LINE.gamma_multiply(0.35);
        for (track, axis) in tracks {
            let (t0, t1, v0, v1, len) = if axis == 0 {
                (total.min.x, total.max.x, view.min.x, view.max.x, track.width())
            } else {
                (total.min.y, total.max.y, view.min.y, view.max.y, track.height())
            };
            let span = (t1 - t0).max(1.0);
            let (a, b) = ((v0 - t0) / span * len, (v1 - t0) / span * len);
            let thumb = if axis == 0 {
                ERect::from_min_max(egui::pos2(track.min.x + a, track.min.y + 2.0), egui::pos2(track.min.x + b, track.max.y - 2.0))
            } else {
                ERect::from_min_max(egui::pos2(track.min.x + 2.0, track.min.y + a), egui::pos2(track.max.x - 2.0, track.min.y + b))
            };
            let id = ui.scope_id().with(("canvas_scroll", axis));
            let resp = ui.interact(track, id, Sense::click_and_drag());
            ui.painter().rect_filled(track, 0.0, bg);
            let hot = resp.hovered() || resp.dragged();
            ui.painter().rect_filled(thumb, 4.0, if hot { crate::ui_style::MUTED } else { crate::ui_style::MUTED.gamma_multiply(0.6) });
            // Dragging the thumb moves the view by the same share of the extent.
            let scale = span / len;
            if resp.dragged() {
                let d = resp.drag_delta();
                if axis == 0 { self.pan.x -= d.x * scale } else { self.pan.y -= d.y * scale }
            } else if resp.clicked() {
                // A click on the track jumps a window's width towards it.
                if let Some(p) = resp.interact_pointer_pos() {
                    let (at, lo, hi, page_len) = if axis == 0 { (p.x, thumb.min.x, thumb.max.x, view.width()) } else { (p.y, thumb.min.y, thumb.max.y, view.height()) };
                    let step = if at < lo { page_len } else if at > hi { -page_len } else { 0.0 };
                    if axis == 0 { self.pan.x += step } else { self.pan.y += step }
                }
            }
        }
    }

    fn handle_tool(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: ERect, p: Point) {
        let tol = 4.0 / self.zoom; // 4 screen points
        let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(rect.center());
        let on_ruler = |q: Pos2| q.x < rect.min.x + RULER || q.y < rect.min.y + RULER;
        // Edit Fill's eyedropper takes the next click; a fill dialog otherwise holds the drawing still.
        if self.fill_dialog_open() {
            if resp.clicked() {
                self.fill_sample(p, tol);
            }
            return;
        }
        if self.text_mouse(ui, resp, p, shift) {
            return;
        }
        if self.tool == Tool::ShapeBuilder {
            // Only the left button builds (the middle button pans).
            let building = resp.dragged_by(PointerButton::Primary);
            if resp.drag_started_by(PointerButton::Primary) {
                self.shaping.builder_alt = ui.input(|i| i.modifiers.alt);
                self.shaping.builder_hint.1.clear();
                // From where the drag began, not where it passed the drag threshold.
                let start = self.to_page(rect, origin);
                self.builder_hover(start, true);
            }
            if building || (resp.hovered() && !resp.dragged()) {
                self.builder_hover(p, building);
            }
        }
        if self.tool == Tool::InteractiveFill && (resp.double_clicked() || resp.secondary_clicked()) {
            if let Some(cmd) = self.stop_edit(p, tol, resp.double_clicked()) {
                self.apply(cmd);
                return;
            }
        }
        if resp.double_clicked() && self.tool == Tool::Shape && !on_ruler(origin) && self.shape_double_click(p, tol) {
            return;
        }
        if resp.double_clicked() && self.tool == Tool::Pick && !on_ruler(origin) {
            // Double-click a text object to type into it.
            if let Some(id) = self.text_at(p, tol) {
                return self.begin_text_edit(id, Some(p), false);
            }
        }

        if resp.drag_started_by(PointerButton::Primary) && on_ruler(origin) {
            // Pull a new guide out of a ruler (the left ruler gives a vertical guide).
            let vertical = origin.x < rect.min.x + RULER && origin.y >= rect.min.y + RULER;
            self.drag = Drag::Guide { vertical, idx: None };
        } else if matches!(self.tool, Tool::Bezier | Tool::Pen | Tool::Polyline | Tool::BSpline) && !matches!(self.drag, Drag::Guide { .. }) {
            return self.pen_input(ui, resp, p, tol);
        } else if resp.drag_started_by(PointerButton::Primary) {
            self.drag = self.begin_drag(self.to_page(rect, origin), tol, shift);
        }
        if resp.dragged_by(PointerButton::Primary) {
            self.update_drag(p, ctrl);
        }
        if resp.drag_stopped_by(PointerButton::Primary) {
            let over_ruler = resp.interact_pointer_pos().is_some_and(on_ruler);
            self.end_drag(p, ctrl, shift, over_ruler);
        }
        if resp.clicked() && !on_ruler(origin) {
            self.click(p, tol, shift);
        }
    }

    fn click(&mut self, p: Point, tol: f64, shift: bool) {
        if self.edit_click(p, tol, shift) || self.shaping_click(p, tol) || self.objects_click(p, tol, shift) {
            return;
        }
        if self.tool == Tool::InteractiveFill {
            if !self.pick_stop(p, tol) {
                self.fill_stop = None;
                match self.engine.doc.pages[self.page].hit(p, tol) {
                    Some(id) => self.sel = vec![id],
                    None => self.sel.clear(),
                }
            }
            return;
        }
        match self.tool {
            Tool::Zoom => self.zoom_at(p, if shift { 0.5 } else { 2.0 }),
            Tool::Dimension if self.tech.segment => self.segment_dimension(p),
            Tool::Table => self.table_click(p, shift),
            Tool::Text => self.text_click(p),
            Tool::Pick | Tool::Shape => match (self.engine.doc.pages[self.page].hit(p, tol), shift) {
                (Some(id), true) => match self.sel.iter().position(|&x| x == id) {
                    Some(i) => drop(self.sel.remove(i)),
                    None => self.sel.push(id),
                },
                // Clicking a selected object again switches between scale and rotate handles.
                (Some(id), false) if self.tool == Tool::Pick && self.sel.contains(&id) => self.rotate_mode = !self.rotate_mode,
                (Some(id), false) => {
                    self.sel = vec![id];
                    self.rotate_mode = false;
                }
                (None, false) => self.sel.clear(),
                (None, true) => {}
            },
            _ => {}
        }
    }

    /// The top-level text object under `p`, if any.
    /// The text object under `p`: a top-level one, or one inside the group there.
    pub fn text_at(&self, p: Point, tol: f64) -> Option<ShapeId> {
        let doc = &self.engine.doc;
        let top = doc.pages[self.page].hit(p, tol)?;
        let is_text = |id: ShapeId| matches!(doc.find_deep(id).map(|f| &f.0.geometry), Some(Geometry::Text { .. }));
        if is_text(top) {
            return Some(top);
        }
        // Inside a group: the topmost text piece whose box is under the point.
        let shape = doc.find(top)?;
        if !matches!(shape.geometry, Geometry::Group(_)) {
            return None;
        }
        shape.leaves().into_iter().rev().filter(|l| is_text(l.id)).find(|l| l.bbox().inflate(tol, tol).contains(p)).map(|l| l.id)
    }

    /// Text tool click: type into the text there, or start new text at `p`.
    pub fn text_click(&mut self, p: Point) {
        if let Some(id) = self.text_at(p, 4.0 / self.zoom) {
            return self.begin_text_edit(id, Some(p), false);
        }
        let geometry = Geometry::Text { text: String::new(), font: self.font.clone(), size: 24.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() };
        let mut shape = Shape::new(geometry, Affine::translate(self.snap(p, &[]).to_vec2()));
        (shape.fill, shape.stroke) = (Fill::Solid(Color::BLACK), None);
        if let [id] = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape })[..] {
            self.begin_text_edit(id, None, true);
        }
    }

    /// The frame of the one paragraph text selected, and whether its text runs past it.
    fn text_frame(&self) -> Option<(Rect, bool)> {
        let [id] = self.sel[..] else { return None };
        curvexa_core::edit::text_frame(self.engine.doc.find(id)?)
    }

    /// What the size handles stand round: a paragraph's frame, or the selection.
    fn handle_box(&self) -> Option<Rect> {
        self.text_frame().map(|f| f.0).or_else(|| self.engine.doc.bbox_of(&self.sel))
    }

    fn begin_drag(&mut self, start: Point, tol: f64, shift: bool) -> Drag {
        let hit = self.engine.doc.pages[self.page].hit(start, tol);
        match self.tool {
            Tool::Pick if self.rotate_mode && !self.sel.is_empty() => {
                let b = self.engine.doc.bbox_of(&self.sel).unwrap_or_default();
                let pivot = self.pivot.unwrap_or(b.center());
                if (pivot - start).hypot() <= tol * 1.8 {
                    return Drag::Pivot;
                }
                for (hx, hy) in HANDLES {
                    let handle = Point::new(b.x0 + hx * b.width(), b.y0 + hy * b.height());
                    if (handle - start).hypot() <= tol * 1.8 {
                        if hx != 0.5 && hy != 0.5 {
                            return Drag::Rotate { pivot, start };
                        }
                        let anchor = Point::new(b.x0 + (1.0 - hx) * b.width(), b.y0 + (1.0 - hy) * b.height());
                        return Drag::Skew { anchor, handle, horizontal: hx == 0.5 };
                    }
                }
                match hit {
                    Some(id) => {
                        if !self.sel.contains(&id) {
                            (self.sel, self.rotate_mode) = (vec![id], false);
                        }
                        Drag::Move(start)
                    }
                    None => Drag::Marquee(start),
                }
            }
            Tool::Pick => {
                if let Some(i) = self.persp.as_ref().and_then(|v| v.iter().position(|q| (*q - start).hypot() <= tol * 2.0)) {
                    return Drag::GridVanish(i);
                }
                if let Some(b) = self.handle_box() {
                    for (hx, hy) in HANDLES {
                        let handle = Point::new(b.x0 + hx * b.width(), b.y0 + hy * b.height());
                        if (handle - start).hypot() <= tol * 1.5 {
                            let anchor = Point::new(b.x0 + (1.0 - hx) * b.width(), b.y0 + (1.0 - hy) * b.height());
                            return Drag::Scale { anchor, handle, axes: (hx != 0.5, hy != 0.5) };
                        }
                    }
                }
                let guides = &self.engine.doc.pages[self.page].guides;
                let near_guide = guides.iter().position(|g| !g.locked && g.distance(start) <= tol);
                match (hit, near_guide) {
                    (Some(id), _) => {
                        if !self.sel.contains(&id) {
                            if shift { self.sel.push(id) } else { self.sel = vec![id] }
                        }
                        Drag::Move(start)
                    }
                    (None, Some(i)) => Drag::Guide { vertical: guides[i].vertical, idx: Some(i) },
                    (None, None) => Drag::Marquee(start),
                }
            }
            Tool::Shape => {
                let doc = &self.engine.doc;
                let near = |s: &Shape, q: Point| (s.transform * q - start).hypot() <= tol * 1.5;
                let point = self.sel.iter().filter_map(|&id| doc.find(id)).find_map(|s| match &s.geometry {
                    Geometry::Distort { centre, .. } if near(s, *centre) => Some(Drag::DistortCentre(s.id)),
                    Geometry::Distort { base, distortion, centre } if near(s, amount_handle(base, distortion, *centre)) => Some(Drag::DistortAmount(s.id)),
                    Geometry::Extrude { vp, .. } if near(s, *vp) => Some(Drag::Vanish(s.id)),
                    _ => tech_points(&s.geometry).iter().position(|q| near(s, *q)).map(|idx| Drag::TechPoint { id: s.id, idx }),
                });
                if let Some(drag) = point {
                    return drag;
                }
                // The picked node's handles come first (they sit near the node).
                if let Some((id, idx)) = self.mesh_node {
                    if let Some(s) = doc.find(id).filter(|_| self.sel.contains(&id)) {
                        if let Fill::Mesh(m) = &s.fill {
                            if let Some(which) = m.nodes.get(idx).and_then(|_| m.handles_of(idx).iter().position(|h| near(s, *h) && (*h - m.nodes[idx].pos).hypot() > 1e-9)) {
                                return Drag::MeshHandle { id, idx, which, start };
                            }
                        }
                    }
                }
                let node = self.sel.iter().filter_map(|&id| doc.find(id)).find_map(|s| match &s.fill {
                    Fill::Mesh(m) => m.nodes.iter().position(|n| near(s, n.pos)).map(|idx| (s.id, idx)),
                    _ => None,
                });
                if let Some((id, idx)) = node {
                    self.mesh_node = Some((id, idx));
                    return Drag::MeshNode { id, idx, start };
                }
                if let Some((id, handle)) = self.envelope_handle_at(start, tol * 1.5) {
                    return Drag::Envelope { id, handle, start };
                }
                if let Some((id, elem, which)) = self.node_at(start, tol * 1.5) {
                    // Dragging a node that is not among the picked ones picks it alone.
                    if which == 2 && !self.objects.nodes.contains(&(id, elem)) {
                        self.objects.nodes = vec![(id, elem)];
                    }
                    return Drag::Node { id, elem, which, start };
                }
                if let Some((id, idx)) = self.shape_handle_at(start, tol * 1.5) {
                    return Drag::ShapeHandle { id, idx };
                }
                if let Some((id, elem, t)) = self.segment_at(start, tol) {
                    return Drag::Segment { id, elem, t, start };
                }
                match hit {
                    Some(id) => {
                        if !self.sel.contains(&id) {
                            self.sel = vec![id];
                            self.objects.nodes.clear();
                        }
                        Drag::None
                    }
                    // On empty space: a box that picks the nodes inside it.
                    None => Drag::Marquee(start),
                }
            }
            Tool::Freehand | Tool::Eraser | Tool::LiveSketch | Tool::SmartDraw | Tool::ShapeBuilder => Drag::Freehand(vec![start]),
            Tool::Pressure => {
                self.shaping.pressures = vec![self.shaping.force.map_or(0.6, |f| f as f64)];
                Drag::Freehand(vec![start])
            }
            Tool::ShapeBrush => {
                if self.sel.is_empty() {
                    self.sel.extend(hit);
                }
                Drag::Brush(vec![start])
            }
            Tool::Lasso => Drag::Lasso(vec![start]),
            Tool::FreeTransform => {
                if let Some(id) = hit.filter(|id| !self.sel.contains(id)) {
                    self.sel = vec![id];
                }
                if self.sel.is_empty() { Drag::None } else { Drag::Free { anchor: self.snap(start, &[]), first: None } }
            }
            Tool::SmartFill | Tool::VirtualDelete => Drag::None,
            Tool::Impact | Tool::PerfectShape | Tool::ComplexStar | Tool::Table => Drag::Create(self.snap(start, &[])),
            Tool::Spiral | Tool::GraphPaper | Tool::Rect3 | Tool::Ellipse3 | Tool::Curve3 => Drag::Create(self.snap(start, &[])),
            Tool::Eyedropper => Drag::None,
            Tool::Rect | Tool::Ellipse | Tool::Polygon | Tool::Star | Tool::Dimension | Tool::Connector => Drag::Create(self.snap(start, &[])),
            // Dragging with the Text tool draws a paragraph frame.
            Tool::Text => Drag::Create(self.snap(start, &[])),
            Tool::Bezier | Tool::Pen | Tool::Polyline | Tool::BSpline => Drag::None,
            Tool::Zoom | Tool::Crop => Drag::Marquee(start),
            Tool::Pan => Drag::Pan(start),
            Tool::Line2 | Tool::Knife => Drag::Create(self.snap(start, &[])),
            Tool::InteractiveFill if self.stop_at(start, tol).is_some() => {
                let (id, index) = self.stop_at(start, tol).unwrap();
                self.fill_stop = Some((id, index));
                Drag::Stop { id, index }
            }
            Tool::Transparency | Tool::InteractiveFill if self.grab_vector(start, tol).is_some() => {
                let (id, anchor) = self.grab_vector(start, tol).unwrap();
                self.pick_stop(start, tol);
                Drag::Effect { id, start: anchor }
            }
            Tool::DropShadow | Tool::BlockShadowTool | Tool::ContourTool | Tool::BlendTool | Tool::Transparency | Tool::InteractiveFill => match hit {
                Some(id) => {
                    self.sel = vec![id];
                    Drag::Effect { id, start }
                }
                None => Drag::None,
            },
            // Extrude and Distort: the effect is made on the press, then the drag moves its handle.
            Tool::ExtrudeTool | Tool::DistortTool => {
                let Some(id) = hit.filter(|&id| self.tool == Tool::ExtrudeTool || self.bends(id)) else { return Drag::None };
                self.sel = vec![id];
                let geometry = self.engine.doc.find(id).map(|s| s.geometry.clone());
                if self.tool == Tool::ExtrudeTool {
                    if !matches!(geometry, Some(Geometry::Extrude { .. })) {
                        self.apply(Command::MakeExtrude { id });
                    }
                    Drag::Vanish(id)
                } else {
                    use curvexa_core::distort::Distortion;
                    if !matches!(geometry, Some(Geometry::Distort { .. })) {
                        let distortion = match self.shaping.distort_mode {
                            1 => Distortion::Zipper { amplitude: 0.0, frequency: 6, smooth: false, random: false, local: false },
                            2 => Distortion::Twister { angle: 0.0 },
                            _ => Distortion::PushPull { amplitude: 0.0 },
                        };
                        self.apply(Command::MakeDistort { id, distortion });
                    }
                    Drag::DistortAmount(id)
                }
            }
            // Envelope and Mesh Fill: made on the press, then their nodes drag as with the Shape tool.
            Tool::EnvelopeTool | Tool::MeshFill => {
                if let Some(id) = hit.filter(|&id| self.bends(id)) {
                    let s = self.engine.doc.find(id).cloned();
                    if self.tool == Tool::EnvelopeTool && !matches!(s.as_ref().map(|s| &s.geometry), Some(Geometry::Envelope { .. })) {
                        self.apply(Command::MakeEnvelope { id });
                    }
                    if let (Tool::MeshFill, Some(s)) = (self.tool, &s) {
                        if !matches!(s.fill, Fill::Mesh(_)) {
                            let colour = match &s.fill {
                                Fill::Solid(c) => *c,
                                _ => Color::cmyk(0.0, 0.0, 0.0, 0.2),
                            };
                            let area = kurbo::Shape::bounding_box(&s.geometry.to_local_path());
                            let mesh = curvexa_core::mesh::Mesh::grid(area, 2, 2, colour);
                            self.apply(Command::SetFill { id, fill: Fill::Mesh(Box::new(mesh)) });
                        }
                    }
                    if !self.sel.contains(&id) {
                        self.sel = vec![id];
                    }
                }
                let keep = self.tool;
                self.tool = Tool::Shape;
                let d = self.begin_drag(start, tol, shift);
                self.tool = keep;
                d
            }
            // Toolbox entries that `set_tool` turns into another tool: never the tool in use.
            _ => Drag::None,
        }
    }

    fn update_drag(&mut self, p: Point, ctrl: bool) {
        // Pan tool: keep the grabbed page point under the pointer.
        if let Drag::Pan(s) = self.drag {
            self.pan += egui::vec2(((p.x - s.x) * self.zoom) as f32, ((p.y - s.y) * self.zoom) as f32);
            return;
        }
        if let Drag::Stop { id, index } = self.drag {
            if let (Some(t), Some(f)) = (self.vector_t(id, p), self.engine.base().find(id).and_then(|s| s.fill.as_fountain())) {
                let mut f = Box::new(f.into_owned());
                // Between its neighbours, so the stops stay in order.
                let lo = f.stops[index - 1].pos + 1e-3;
                let hi = f.stops[index + 1].pos - 1e-3;
                f.stops[index].pos = t.clamp(lo, hi.max(lo));
                self.preview(Command::SetFill { id, fill: Fill::Fountain(f) });
            }
            return;
        }
        // Interactive effect tools: the effect for this drag, shown live.
        if let Drag::Effect { id, start } = self.drag {
            if let Some(cmd) = self.effect_command(id, start, p, ctrl) {
                self.preview(cmd);
            }
            return;
        }
        if let (Tool::Pressure, Drag::Freehand(pts)) = (self.tool, &self.drag) {
            // The pen's force, or with a mouse the slowness of the stroke (screen points per event).
            let moved = pts.last().map_or(0.0, |q| (p - *q).hypot() * self.zoom);
            let pr = self.shaping.force.map_or((1.15 - moved / 30.0).clamp(0.2, 1.0), |f| f as f64);
            self.shaping.pressures.push(pr);
        }
        let p = match self.drag {
            Drag::Move(_) | Drag::Scale { .. } | Drag::Pivot => self.snap(p, &self.sel),
            Drag::Node { id, .. } | Drag::Envelope { id, .. } | Drag::DistortCentre(id) | Drag::TechPoint { id, .. } | Drag::DistortAmount(id) | Drag::Vanish(id) | Drag::MeshNode { id, .. } | Drag::MeshHandle { id, .. } => self.snap(p, &[id]),
            Drag::Guide { .. } => self.snap(p, &[]),
            _ => p,
        };
        if let Drag::GridVanish(i) = self.drag {
            if let Some(v) = self.persp.as_mut().and_then(|v| v.get_mut(i)) {
                *v = p;
            }
            return;
        }
        let cmd = match &mut self.drag {
            Drag::Pivot => {
                self.pivot = Some(p);
                return;
            }
            Drag::Rotate { pivot, start } => {
                let by = rotation(*pivot, *start, p, ctrl);
                self.each_cmd(|id| Command::Transform { id, by })
            }
            Drag::Skew { anchor, handle, horizontal } => {
                let by = skew(*anchor, *handle, p, *horizontal);
                self.each_cmd(|id| Command::Transform { id, by })
            }
            Drag::Guide { vertical, idx } => {
                let mut guides = self.engine.base().pages[self.page].guides.clone();
                // A moved guideline keeps its angle, lock and colour; an angled one turns about the pointer.
                let old = idx.map(|i| guides[i]).unwrap_or_default();
                let (pos, at) = if *vertical { (p.x, p.y) } else { (p.y, p.x) };
                let g = Guide { vertical: *vertical, pos, at: if old.angle == 0.0 { old.at } else { at }, ..old };
                match *idx {
                    Some(i) => guides[i] = g,
                    None => guides.push(g),
                }
                Command::SetGuides { page: self.page, guides }
            }
            Drag::Move(s) => {
                let mut d = p - *s;
                if ctrl {
                    // Constrain to the dominant axis.
                    if d.x.abs() > d.y.abs() { d.y = 0.0 } else { d.x = 0.0 }
                }
                let d = self.smart_move(d);
                let by = Affine::translate(d);
                self.each_cmd(|id| Command::Transform { id, by })
            }
            Drag::Scale { anchor, handle, axes } => {
                let (a, h, (ax, ay)) = (*anchor, *handle, *axes);
                // The handles of a paragraph text set its frame; Ctrl stretches the letters.
                if let ([id], false) = (&self.sel[..], ctrl) {
                    let cmd = self.engine.base().find(*id).and_then(|s| {
                        let old = curvexa_core::edit::text_frame(s)?.0;
                        let (x0, x1) = if ax { (a.x, p.x) } else { (old.x0, old.x1) };
                        let (y0, y1) = if ay { (a.y, p.y) } else { (old.y0, old.y1) };
                        curvexa_core::edit::set_text_frame(s, Rect::from_points((x0, y0), (x1, y1)))
                    });
                    if let Some(cmd) = cmd {
                        self.preview(cmd);
                        return;
                    }
                }
                let ratio = |p: f64, a: f64, h: f64| if (h - a).abs() > 1e-9 { (p - a) / (h - a) } else { 1.0 };
                let mut sx = if ax { ratio(p.x, a.x, h.x) } else { 1.0 };
                let mut sy = if ay { ratio(p.y, a.y, h.y) } else { 1.0 };
                if ax && ay && !ctrl {
                    // Corner handles keep proportions; Ctrl frees them.
                    let s = sx.abs().max(sy.abs());
                    (sx, sy) = (s.copysign(sx), s.copysign(sy));
                }
                let (sx, sy) = (sx.abs().max(1e-3).copysign(sx), sy.abs().max(1e-3).copysign(sy));
                let by = Affine::translate(a.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-a.to_vec2());
                self.each_cmd(|id| Command::Transform { id, by })
            }
            Drag::Freehand(pts) | Drag::Lasso(pts) => {
                pts.push(p);
                return;
            }
            Drag::Brush(pts) => {
                pts.push(p);
                let track = pts.clone();
                self.brush_cmd(&track)
            }
            Drag::Free { anchor, first } => {
                let v = p - *anchor;
                if first.is_none() && v.hypot() > 3.0 / self.zoom {
                    *first = Some(v);
                }
                let (a, Some(f)) = (*anchor, *first) else { return };
                self.free_cmd(a, f, p)
            }
            Drag::MeshNode { id, idx, start } => {
                let (id, idx, start) = (*id, *idx, *start);
                let Some(shape) = self.engine.base().find(id) else { return };
                let Fill::Mesh(mut m) = shape.fill.clone() else { return };
                let inv = shape.transform.inverse();
                let Some(n) = m.nodes.get_mut(idx) else { return };
                let d = inv * p - inv * start;
                n.pos += d;
                // Its handles go with it.
                if let Some(h) = &mut n.handles {
                    h.iter_mut().for_each(|q| *q += d);
                }
                Command::SetFill { id, fill: Fill::Mesh(m) }
            }
            Drag::MeshHandle { id, idx, which, start } => {
                let (id, idx, which, start) = (*id, *idx, *which, *start);
                let Some(shape) = self.engine.base().find(id) else { return };
                let Fill::Mesh(mut m) = shape.fill.clone() else { return };
                let inv = shape.transform.inverse();
                let mut h = m.handles_of(idx);
                h[which] += inv * p - inv * start;
                let Some(n) = m.nodes.get_mut(idx) else { return };
                n.handles = Some(h);
                Command::SetFill { id, fill: Fill::Mesh(m) }
            }
            Drag::Vanish(id) => {
                let Some(shape) = self.engine.base().find(*id) else { return };
                let Geometry::Extrude { base, kind, depth, faces, rotation, light, bevel, .. } = shape.geometry.clone() else { return };
                let vp = shape.transform.inverse() * p;
                Command::SetGeometry { id: *id, geometry: Geometry::Extrude { base, kind, vp, depth, faces, rotation, light, bevel } }
            }
            Drag::DistortAmount(id) => {
                use curvexa_core::distort::Distortion;
                let Some(shape) = self.engine.base().find(*id) else { return };
                let Geometry::Distort { base, mut distortion, centre } = shape.geometry.clone() else { return };
                let q = shape.transform.inverse() * p - centre;
                let half = |b: kurbo::Rect| (b.width() / 2.0).max(b.height() / 2.0).max(1e-6);
                let reach = half(base.bbox());
                match &mut distortion {
                    Distortion::PushPull { amplitude } => *amplitude = (q.x / reach * 100.0).clamp(-200.0, 200.0).round(),
                    Distortion::Zipper { amplitude, .. } => *amplitude = (-q.y / reach * 100.0).clamp(0.0, 100.0).round(),
                    Distortion::Twister { angle } => *angle = (q.y.atan2(q.x).to_degrees()).round(),
                }
                Command::SetGeometry { id: *id, geometry: Geometry::Distort { base, distortion, centre } }
            }
            Drag::TechPoint { id, idx } => {
                let (id, idx) = (*id, *idx);
                let Some(shape) = self.engine.base().find(id) else { return };
                let q = shape.transform.inverse() * p;
                let mut geometry = shape.geometry.clone();
                // Dropped on an object, a dimension point or connector end attaches to it.
                let anchor = || {
                    let a = self.anchor_at(p);
                    if a.link.is_some_and(|l| l.0 == id) { curvexa_core::technical::Anchor::free(q) } else { curvexa_core::technical::Anchor { at: q, link: a.link } }
                };
                match &mut geometry {
                    Geometry::Dimension(d) => {
                        if let Some(a) = d.points.get_mut(idx) {
                            *a = anchor();
                        }
                    }
                    Geometry::Connector(c) => {
                        if idx == 0 { c.from = anchor() } else { c.to = anchor() }
                    }
                    Geometry::Symmetry { centre, .. } => *centre = q,
                    Geometry::Perspective { corners, .. } => {
                        if let Some(c) = corners.get_mut(idx) {
                            *c = q;
                        }
                    }
                    _ => return,
                }
                Command::SetGeometry { id, geometry }
            }
            Drag::DistortCentre(id) => {
                let Some(shape) = self.engine.base().find(*id) else { return };
                let Geometry::Distort { base, distortion, .. } = shape.geometry.clone() else { return };
                let centre = shape.transform.inverse() * p;
                Command::SetGeometry { id: *id, geometry: Geometry::Distort { base, distortion, centre } }
            }
            Drag::Envelope { id, handle, start } => {
                let (id, handle, start) = (*id, *handle, *start);
                let Some(shape) = self.engine.base().find(id) else { return };
                let Geometry::Envelope { base, sides, mapping } = shape.geometry.clone() else { return };
                let inv = shape.transform.inverse();
                let sides = envelope::drag(&sides, handle, inv * p - inv * start, self.env_mode);
                Command::SetGeometry { id, geometry: Geometry::Envelope { base, sides, mapping } }
            }
            Drag::Node { id, elem, which, start } => {
                let (id, elem, which, start) = (*id, *elem, *which, *start);
                let Some(shape) = self.engine.base().find(id) else { return };
                let Geometry::Path(mut path) = shape.geometry.clone() else { return };
                let inv = shape.transform.inverse();
                let d = inv * p - inv * start;
                // Several picked nodes move together when one of them is dragged.
                let picked: Vec<usize> = self.objects.nodes.iter().filter(|n| n.0 == id).map(|n| n.1).collect();
                if which == 2 && picked.len() > 1 && picked.contains(&elem) && self.objects.elastic {
                    // Elastic mode: the dragged node moves all the way, the farthest picked one a fifth of it.
                    let at = |i: usize| path.elements().get(i).and_then(|e| e.end_point()).unwrap_or_default();
                    let away: Vec<(usize, f64)> = picked.iter().map(|&i| (i, (at(i) - at(elem)).hypot())).collect();
                    let far = away.iter().map(|a| a.1).fold(1e-9, f64::max);
                    for (i, dist) in away {
                        path = curvexa_core::nodes::transform_nodes(&path, &[i], Affine::translate(d * (1.0 - 0.8 * dist / far)));
                    }
                } else if which == 2 && picked.len() > 1 && picked.contains(&elem) {
                    path = curvexa_core::nodes::transform_nodes(&path, &picked, Affine::translate(d));
                } else {
                    move_path_point(&mut path, elem, which, d);
                }
                Command::SetGeometry { id, geometry: Geometry::Path(path) }
            }
            Drag::ShapeHandle { id, idx } => {
                let (id, idx) = (*id, *idx);
                let Some(shape) = self.engine.base().find(id) else { return };
                let Some(geometry) = crate::shape_tool::dragged(&shape.geometry, idx, shape.transform.inverse() * p, ctrl) else { return };
                Command::SetGeometry { id, geometry }
            }
            Drag::Segment { id, elem, t, start } => {
                let (id, elem, t, start) = (*id, *elem, *t, *start);
                let Some(shape) = self.engine.base().find(id) else { return };
                let Geometry::Path(path) = &shape.geometry else { return };
                let inv = shape.transform.inverse();
                Command::SetGeometry { id, geometry: Geometry::Path(curvexa_core::nodes::drag_segment(path, elem, t, inv * p - inv * start)) }
            }
            _ => return,
        };
        self.preview(cmd);
    }

    fn each_cmd(&self, f: impl Fn(ShapeId) -> Command) -> Command {
        Command::Batch(self.sel.iter().map(|&id| f(id)).collect())
    }

    pub fn end_drag(&mut self, p: Point, ctrl: bool, shift: bool, over_ruler: bool) {
        self.edit.smart_lines.clear();
        if std::mem::take(&mut self.leave_original) {
            self.status.clear();
            if self.drag.moves() && self.engine.previewing() {
                self.drag = Drag::None;
                return self.end_as_copy();
            }
        }
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Create(s) if matches!(self.tool, Tool::Rect3 | Tool::Ellipse3 | Tool::Curve3) || self.shown_tool() == Tool::Callout3 => {
                let e = self.snap(p, &[]);
                if (e - s).hypot() > 1e-6 {
                    self.edit.three = Some((s, e));
                }
            }
            Drag::Freehand(pts) if self.tool == Tool::Eraser => self.erase_along(&pts),
            Drag::Freehand(pts) if self.tool == Tool::ShapeBuilder => self.build_shapes(&pts),
            Drag::Create(s) if self.tool == Tool::Table => self.add_table(Rect::from_points(s, self.snap(p, &[]))),
            Drag::Freehand(pts) if self.tool == Tool::LiveSketch => self.live_sketch(&pts),
            Drag::Brush(_) | Drag::Free { .. } => self.engine.commit(),
            Drag::Lasso(pts) => {
                let ids = curvexa_core::shaping::lasso(&self.engine.doc.pages[self.page], &pts);
                if shift {
                    let new: Vec<_> = ids.into_iter().filter(|id| !self.sel.contains(id)).collect();
                    self.sel.extend(new);
                } else {
                    self.sel = ids;
                }
            }
            Drag::Move(_) | Drag::Scale { .. } | Drag::Node { .. } | Drag::ShapeHandle { .. } | Drag::Segment { .. } | Drag::Envelope { .. } | Drag::DistortCentre(_) | Drag::TechPoint { .. } | Drag::DistortAmount(_) | Drag::Vanish(_) | Drag::MeshNode { .. } | Drag::MeshHandle { .. } | Drag::Rotate { .. } | Drag::Skew { .. } => self.engine.commit(),
            Drag::Guide { idx, .. } => {
                if over_ruler {
                    // Dropped back on a ruler: no new guide, or the moved one is deleted.
                    let mut guides = self.engine.base().pages[self.page].guides.clone();
                    if let Some(i) = idx {
                        guides.remove(i);
                    }
                    self.preview(Command::SetGuides { page: self.page, guides });
                }
                self.engine.commit();
            }
            Drag::Marquee(s) if self.tool == Tool::Zoom => self.zoom_box(s, p, shift),
            Drag::Marquee(s) if self.tool == Tool::Crop => self.crop_to(Rect::from_points(s, p)),
            Drag::Create(s) if self.tool == Tool::Knife => {
                if let Some(l) = self.creating(s, p, ctrl) {
                    let seg: Vec<Point> = l.to_path().elements().iter().filter_map(|e| e.end_point()).collect();
                    self.knife_cut(seg[0], seg[1]);
                }
            }
            Drag::Pan(_) => {}
            Drag::Effect { id, .. } if self.tool == Tool::BlendTool => {
                // Released over another object: blend the two.
                self.engine.cancel();
                match self.engine.doc.pages[self.page].hit(p, 4.0 / self.zoom).filter(|&b| b != id) {
                    Some(b) => {
                        self.sel = vec![id, b];
                        self.make_blend();
                    }
                    None => self.status = "Drag from one object onto another to blend them".into(),
                }
            }
            Drag::Effect { .. } | Drag::Stop { .. } => self.engine.commit(),
            // The Shape tool's box picks the nodes of the selected curves; without one it selects objects.
            Drag::Marquee(s) if self.tool == Tool::Shape && self.marquee_nodes(Rect::from_points(s, p), shift) => {}
            Drag::Marquee(s) => {
                let ids = self.engine.doc.pages[self.page].inside(Rect::from_points(s, p));
                if shift {
                    let new: Vec<_> = ids.into_iter().filter(|id| !self.sel.contains(id)).collect();
                    self.sel.extend(new);
                } else {
                    self.sel = ids;
                }
            }
            Drag::Create(s) => {
                if let Some(shape) = self.creating(s, self.snap(p, &[]), ctrl) {
                    self.add_shape(shape);
                    if self.tool == Tool::Text && self.sel.len() == 1 {
                        self.begin_text_edit(self.sel[0], None, true);
                    }
                }
            }
            Drag::Freehand(pts) if self.tool == Tool::Pressure && pts.len() >= 2 => {
                use curvexa_core::media::{Media, pressures_by_length, smooth_pressures};
                let raw = std::mem::take(&mut self.shaping.pressures);
                let pressures = smooth_pressures(&pressures_by_length(&pts, &raw, 200), 3, 200);
                let mut poly = BezPath::new();
                poly.move_to(pts[0]);
                pts[1..].iter().for_each(|&q| poly.line_to(q));
                let path = curvexa_core::fit::curves(poly, 1.0 / self.zoom);
                let mut s = Shape::new(Geometry::Media { path, media: Media::Pressure { width: self.shaping.pressure_mm * MM, pressures } }, Affine::IDENTITY);
                (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
                self.add_shape(s);
            }
            Drag::Freehand(pts) if self.tool == Tool::SmartDraw && pts.len() >= 3 => {
                // Recognised: the clean shape. Otherwise the stroke stays as a smoothed curve.
                match curvexa_core::shaping::recognize(&pts, 3.0 / self.zoom) {
                    Some(shape) => self.add_shape(shape),
                    None => {
                        let mut poly = BezPath::new();
                        poly.move_to(pts[0]);
                        pts[1..].iter().for_each(|&q| poly.line_to(q));
                        let path = curvexa_core::fit::curves(poly, 2.0 / self.zoom);
                        self.add_shape(Shape::new(Geometry::Path(path), Affine::IDENTITY));
                    }
                }
            }
            Drag::Freehand(pts) if pts.len() >= 2 => {
                let mut poly = BezPath::new();
                poly.move_to(pts[0]);
                pts[1..].iter().for_each(|&q| poly.line_to(q));
                let tol = 1.0 / self.zoom; // 1 screen point
                let mut path = curvexa_core::fit::curves(poly, tol);
                if (pts[0] - *pts.last().unwrap()).hypot() < 4.0 * tol {
                    path.close_path();
                }
                if self.shaping.art {
                    // Artistic Media: the stroke as a tapering brush stroke.
                    use curvexa_core::media::{Media, Profile};
                    let mut s = Shape::new(Geometry::Media { path, media: Media::Preset { width: 4.0 * MM, profile: Profile::Taper } }, Affine::IDENTITY);
                    (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
                    self.add_shape(s);
                } else {
                    self.add_shape(Shape::new(Geometry::Path(path), Affine::IDENTITY));
                }
            }
            _ => {}
        }
    }

    fn add_shape(&mut self, shape: Shape) {
        let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape });
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// The shape the current create tool would make for a drag from `s` to `p`.
    fn creating(&self, s: Point, p: Point, ctrl: bool) -> Option<Shape> {
        if matches!(self.tool, Tool::Dimension | Tool::Connector) {
            return self.tech_creating(s, p);
        }
        if self.tool == Tool::Text {
            let r = Rect::from_points(s, p);
            if r.width() < 2.0 {
                return None;
            }
            // As tall as drawn, if a line fits.
            let mut para = curvexa_core::text::Para::default();
            if r.height() > para.line_height(24.0) {
                para.frame_height = r.height();
            }
            let up = curvexa_core::text::reach(&self.font, false, false).0;
            let geometry = Geometry::Text { text: String::new(), font: self.font.clone(), size: 24.0, spans: vec![], align: Default::default(), wrap: Some(r.width()), para };
            let mut t = Shape::new(geometry, Affine::translate((r.x0, r.y0 + 24.0 * up)));
            (t.fill, t.stroke) = (Fill::Solid(Color::BLACK), None);
            return Some(t);
        }
        if matches!(self.tool, Tool::Line2 | Tool::Knife) {
            // A straight line; Ctrl turns it in 15° steps.
            let mut e = p;
            if ctrl {
                let d = p - s;
                let a = (d.y.atan2(d.x) / 15f64.to_radians()).round() * 15f64.to_radians();
                e = s + kurbo::Vec2::new(a.cos(), a.sin()) * d.hypot();
            }
            let mut l = BezPath::new();
            l.move_to(s);
            l.line_to(e);
            let mut sh = Shape::new(Geometry::Path(l), Affine::IDENTITY);
            if self.tool == Tool::Knife {
                sh.stroke = Some(curvexa_core::Stroke::solid(Color::Rgb { r: 0.9, g: 0.2, b: 0.2 }, 0.0));
            }
            return ((e - s).hypot() > 1e-6).then_some(sh);
        }
        if matches!(self.tool, Tool::Rect3 | Tool::Ellipse3 | Tool::Curve3) {
            // The first side, drawn as a line until the third point is given.
            let mut l = BezPath::new();
            l.move_to(s);
            l.line_to(p);
            return Some(Shape::new(Geometry::Path(l), Affine::IDENTITY));
        }
        let mut r = Rect::from_points(s, p);
        if ctrl {
            let side = r.width().max(r.height());
            r = Rect::from_points(s, s + kurbo::Vec2::new(side.copysign(p.x - s.x), side.copysign(p.y - s.y)));
        }
        if r.width() < 0.1 && r.height() < 0.1 {
            return None;
        }
        let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
        let centre = Affine::translate(r.center().to_vec2());
        if self.tool == Tool::Impact {
            return self.impact_shape(r);
        }
        if matches!(self.tool, Tool::PerfectShape | Tool::ComplexStar) {
            return self.creating_shapes(r);
        }
        if self.tool == Tool::Table {
            // Preview: the frame.
            return Some(Shape::new(Geometry::Rect { w: r.width(), h: r.height(), radius: 0.0 }, Affine::translate(r.origin().to_vec2())));
        }
        if let Some(shape) = self.creating_more(r) {
            return Some(shape);
        }
        let (geometry, transform) = match self.tool {
            Tool::Rect => (Geometry::Rect { w: r.width(), h: r.height(), radius: 0.0 }, Affine::translate(r.origin().to_vec2())),
            Tool::Ellipse => (Geometry::Ellipse { rx, ry }, centre),
            Tool::Polygon => (Geometry::Polygon { sides: self.sides, rx, ry, star: None }, centre),
            Tool::Star => (Geometry::Polygon { sides: self.sides, rx, ry, star: Some(self.star) }, centre),
            _ => return None,
        };
        Some(Shape::new(geometry, transform))
    }

    /// Nearest editable point of a selected curve: (shape, element index, which point).
    /// The nearest envelope handle of a selected envelope within `tol` of `p`.
    fn envelope_handle_at(&self, p: Point, tol: f64) -> Option<(ShapeId, usize)> {
        let mut best = (None, tol);
        for s in self.sel.iter().filter_map(|&id| self.engine.doc.find(id)) {
            let Geometry::Envelope { sides, .. } = &s.geometry else { continue };
            for (i, q) in envelope::handles(sides, self.env_mode) {
                let d = (s.transform * q - p).hypot();
                if d <= best.1 {
                    best = (Some((s.id, i)), d);
                }
            }
        }
        best.0
    }

    pub(crate) fn node_at(&self, p: Point, tol: f64) -> Option<(ShapeId, usize, usize)> {
        let mut best = None;
        let mut best_d = tol;
        for s in self.sel.iter().filter_map(|&id| self.engine.doc.find(id)) {
            let Geometry::Path(path) = &s.geometry else { continue };
            for (i, el) in path.elements().iter().enumerate() {
                let pts: &[(usize, Point)] = &match *el {
                    PathEl::MoveTo(q) | PathEl::LineTo(q) => vec![(2, q)],
                    PathEl::QuadTo(a, q) => vec![(0, a), (2, q)],
                    PathEl::CurveTo(a, b, q) => vec![(0, a), (1, b), (2, q)],
                    PathEl::ClosePath => vec![],
                };
                for &(which, q) in pts {
                    let d = (s.transform * q - p).hypot();
                    if d <= best_d {
                        (best, best_d) = (Some((s.id, i, which)), d);
                    }
                }
            }
        }
        best
    }

    fn pen_input(&mut self, ui: &egui::Ui, resp: &egui::Response, p: Point, tol: f64) {
        if resp.contains_pointer() && ui.input(|i| i.pointer.primary_pressed()) {
            if self.pen.len() >= 2 && (p - self.pen[0].0).hypot() <= tol * 1.5 {
                return self.finish_pen(true);
            }
            let p = self.snap(p, &[]);
            self.pen.push((p, p));
            self.drag = Drag::PenHandle;
        }
        if matches!(self.drag, Drag::PenHandle) {
            // Polyline and B-spline points have no handles.
            if ui.input(|i| i.pointer.primary_down()) && matches!(self.tool, Tool::Bezier | Tool::Pen) {
                if let Some(last) = self.pen.last_mut() {
                    last.1 = p;
                }
            } else {
                self.drag = Drag::None;
            }
        }
        if resp.double_clicked() || resp.secondary_clicked() {
            self.finish_pen(false);
        }
    }

    /// The selected object's fountain fill and its arrow (start, end), with the Interactive Fill tool.
    fn fill_vector(&self) -> Option<(ShapeId, std::borrow::Cow<'_, curvexa_core::fountain::Fountain>, Point, Point)> {
        let ([id], Tool::InteractiveFill) = (self.sel.as_slice(), self.tool) else { return None };
        let shape = self.engine.doc.find(*id)?;
        let f = shape.fill.as_fountain()?;
        let (a, z) = fill_ends(&f, shape.bbox());
        Some((*id, f, a, z))
    }

    /// Picks the Interactive Fill colour stop (middle or end) under `p`, if any.
    fn pick_stop(&mut self, p: Point, tol: f64) -> bool {
        if let Some(s) = self.stop_at(p, tol) {
            self.fill_stop = Some(s);
            return true;
        }
        // The end squares, tested directly: a radial fill's centre square picks its first stop
        // although it cannot be dragged.
        let Some((id, f, a, z)) = self.fill_vector() else { return false };
        let r = tol.max(5.0 / self.zoom);
        let index = if (p - z).hypot() <= r {
            f.stops.len() - 1
        } else if (p - a).hypot() <= r {
            0
        } else {
            return false;
        };
        self.fill_stop = Some((id, index));
        true
    }

    /// The picked colour stop's index, if it belongs to the selected object's fountain fill.
    pub fn picked_stop(&self) -> Option<usize> {
        let (id, f, _, _) = self.fill_vector()?;
        self.fill_stop.filter(|s| s.0 == id && s.1 < f.stops.len()).map(|s| s.1)
    }

    /// Palette click with a stop picked on the Interactive Fill arrow: that stop takes `col`.
    pub fn color_fill_stop(&mut self, col: Color) -> bool {
        let (Some(i), Some((id, f, _, _))) = (self.picked_stop(), self.fill_vector()) else { return false };
        let mut f = f.into_owned();
        f.stops[i].color = col;
        self.apply(Command::SetFill { id, fill: Fill::Fountain(Box::new(f)) });
        true
    }

    /// Where `p` falls along object `id`'s fill arrow (0 start, 1 end).
    fn vector_t(&self, id: ShapeId, p: Point) -> Option<f64> {
        let shape = self.engine.base().find(id)?;
        let f = shape.fill.as_fountain()?;
        let (a, z) = fill_ends(&f, shape.bbox());
        let d = z - a;
        Some(from_line(&f, (p - a).dot(d) / d.hypot2().max(1e-12)))
    }

    /// The middle colour stop under `p` (the end stops are the arrow's ends).
    fn stop_at(&self, p: Point, tol: f64) -> Option<(ShapeId, usize)> {
        let (id, f, a, z) = self.fill_vector()?;
        let r = tol.max(5.0 / self.zoom);
        (1..f.stops.len().saturating_sub(1)).find(|&i| (a + (z - a) * to_line(&f, f.stops[i].pos) - p).hypot() <= r).map(|i| (id, i))
    }

    /// Adds a stop on the arrow at `p` (`add`), or removes the middle stop there. The picked
    /// stop follows: a new stop is picked; after a removal the pick keeps pointing at the
    /// same colour (or is dropped if that was the one removed).
    fn stop_edit(&mut self, p: Point, tol: f64, add: bool) -> Option<Command> {
        let (id, f, a, z) = self.fill_vector()?;
        let mut f = f.into_owned();
        let picked = self.picked_stop();
        if add {
            let d = z - a;
            let along = ((p - a).dot(d) / d.hypot2().max(1e-12)).clamp(0.0, 1.0);
            let t = from_line(&f, along);
            if (a + d * along - p).hypot() > tol.max(5.0 / self.zoom) || t <= 0.0 || t >= 1.0 {
                return None;
            }
            let at = f.stops.iter().position(|s| s.pos > t).unwrap_or(f.stops.len());
            f.stops.insert(at, curvexa_core::fountain::Stop { pos: t, color: f.color(t) });
            self.fill_stop = Some((id, at));
        } else {
            let (_, i) = self.stop_at(p, tol)?;
            f.stops.remove(i);
            self.fill_stop = match picked {
                Some(k) if k == i => None,
                Some(k) if k > i => Some((id, k - 1)),
                other => other.map(|k| (id, k)),
            };
        }
        Some(Command::SetFill { id, fill: Fill::Fountain(Box::new(f)) })
    }

    /// The selected object's fill or fade vector end under `p`: the object and the
    /// other end, which stays put while this one is dragged.
    fn grab_vector(&self, p: Point, tol: f64) -> Option<(ShapeId, Point)> {
        let [id] = self.sel.as_slice() else { return None };
        let shape = self.engine.doc.find(*id)?;
        let ((a, z), radial) = match (self.tool, &shape.fill, &shape.fade) {
            (Tool::Transparency, _, Some(f)) => (fade_ends(f, shape.bbox()), f.radial),
            (Tool::InteractiveFill, fill, _) if fill.as_fountain().is_some() => {
                let f = fill.as_fountain().unwrap();
                (fill_ends(&f, shape.bbox()), f.kind != curvexa_core::fountain::Kind::Linear)
            }
            _ => return None,
        };
        let r = tol.max(5.0 / self.zoom);
        if (p - z).hypot() <= r {
            Some((*id, a))
        } else if !radial && (p - a).hypot() <= r {
            // Dragging the start end turns the vector round the far end.
            Some((*id, z))
        } else {
            None
        }
    }

    /// What an interactive effect tool does for a drag from `s` to `p` on object `id`.
    fn effect_command(&self, id: ShapeId, s: Point, p: Point, ctrl: bool) -> Option<Command> {
        let shape = self.engine.base().find(id)?;
        let d = p - s;
        // CorelDRAW angles: counter-clockwise from pointing right, y up.
        let angle = (-d.y).atan2(d.x).to_degrees();
        match self.tool {
            // A solid shadow, an object of its own just behind this one.
            Tool::BlockShadowTool => {
                let (page, layer) = self.locate(id)?;
                let base = self.engine.base();
                let index = base.pages[page].layers[layer].shapes.iter().position(|x| x.id == id)?;
                let mut sh = Shape::new(Geometry::Path(curvexa_core::shaping::block_shadow(shape, d)?), Affine::IDENTITY);
                (sh.fill, sh.stroke) = (Fill::Solid(Color::BLACK), None);
                Some(Command::Batch(vec![Command::AddShape { page, layer, shape: sh }, Command::Restack { id: base.next_id, page, layer, index }]))
            }
            Tool::DropShadow => Some(Command::SetShadow {
                id,
                shadow: Some(curvexa_core::Shadow { dx: d.x, dy: d.y, blur: 2.0 * MM, color: Color::BLACK, opacity: 0.6, blend: curvexa_core::Blend::Multiply }),
            }),
            // Opaque where the drag starts, clear where it ends (Ctrl: radial).
            Tool::Transparency => {
                let mut fade = shape.fade.clone().unwrap_or(curvexa_core::Fade { radial: false, angle, start: 1.0, end: 0.0 });
                (fade.angle, fade.radial) = (angle, fade.radial || ctrl);
                Some(Command::SetFade { id, fade: Some(fade) })
            }
            // An existing fountain (or Linear) fill keeps its colours; only the direction changes.
            Tool::InteractiveFill if shape.fill.as_fountain().is_some() => {
                let mut f = Box::new(shape.fill.as_fountain().unwrap().into_owned());
                (f.angle, f.frame) = (angle, None);
                if ctrl {
                    f.kind = curvexa_core::fountain::Kind::Radial;
                }
                Some(Command::SetFill { id, fill: Fill::Fountain(f) })
            }
            Tool::InteractiveFill => {
                use curvexa_core::fountain::{Fountain, Kind};
                let from = match &shape.fill {
                    Fill::Solid(c) => *c,
                    Fill::Fountain(f) => f.stops.first().map_or(Color::BLACK, |s| s.color),
                    _ => Color::BLACK,
                };
                let kind = if ctrl { Kind::Radial } else { Kind::Linear };
                Some(Command::SetFill { id, fill: Fill::Fountain(Box::new(Fountain::two(kind, from, Color::cmyk(0.0, 0.0, 0.0, 0.0), angle))) })
            }
            Tool::ContourTool => {
                // Outward when the drag leaves the object's centre, inward when it heads for it.
                let c = shape.bbox().center();
                let out = (p - c).hypot() >= (s - c).hypot();
                let gap = (d.hypot() / 4.0).max(0.5);
                let dir = if out { curvexa_core::contour::Direction::Outside } else { curvexa_core::contour::Direction::Inside };
                if matches!(shape.geometry, Geometry::Contour { .. }) {
                    return None;
                }
                Some(Command::MakeContour { id, dir, steps: 4, gap, fill: Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)), line: None })
            }
            // Blend: the line to the other object; the blend is made on release.
            _ => None,
        }
    }

    /// Zooms by `k` keeping page point `p` where it is on screen.
    /// The canvas's right-click menu: the everyday commands for the selection (or for the page).
    fn canvas_menu(&mut self, ui: &mut egui::Ui) {
        let has = !self.sel.is_empty();
        let item = |ui: &mut egui::Ui, on: bool, label: &str| ui.add_enabled(on, egui::Button::new(label)).clicked();
        if item(ui, has, &*crate::ui_style::keys("Cut            Ctrl+X")) {
            self.copy();
            self.delete_selection();
        }
        if item(ui, has, &*crate::ui_style::keys("Copy           Ctrl+C")) {
            self.copy();
        }
        if item(ui, true, &*crate::ui_style::keys("Paste          Ctrl+V")) {
            self.paste_from_menu(ui.ctx());
        }
        if item(ui, has, &*crate::ui_style::keys("Duplicate      Ctrl+D")) {
            self.duplicate();
        }
        if item(ui, has, "Delete         Del") {
            self.delete_selection();
        }
        ui.separator();
        if item(ui, self.sel.len() > 1, &*crate::ui_style::keys("Group          Ctrl+G")) {
            self.group();
        }
        let grouped = self.sel.iter().any(|&id| matches!(self.engine.doc.find(id).map(|s| &s.geometry), Some(Geometry::Group(_))));
        if item(ui, grouped, &*crate::ui_style::keys("Ungroup        Ctrl+U")) {
            self.ungroup();
        }
        if item(ui, has, "Edit Fill...   F11") {
            self.open_fill_dialog();
        }
        if item(ui, has, "Outline Pen... F12") {
            self.open_pen_dialog();
        }
        if item(ui, has, &*crate::ui_style::keys("Convert to Curves  Ctrl+Q")) {
            self.to_curves();
        }
        ui.add_enabled_ui(has, |ui| {
            ui.menu_button("Order", |ui| {
                for (label, what) in [("To Front of Page   Ctrl+Home", 0u8), ("To Back of Page    Ctrl+End", 1), ("Forward One        Ctrl+PgUp", 2), ("Back One           Ctrl+PgDn", 3)] {
                    if ui.button(crate::ui_style::keys(label)).clicked() {
                        self.reorder(what);
                    }
                }
            });
        });
        let locked = has && self.sel.iter().all(|&id| self.engine.doc.find(id).is_some_and(|s| s.locked));
        if item(ui, has, if locked { "Unlock" } else { "Lock" }) {
            let cmd = self.each(|id| Command::SetLocked { id, locked: !locked });
            self.apply(cmd);
        }
        ui.separator();
        if has {
            if item(ui, true, "Zoom to Selection   Shift+F2") {
                self.zoom_to_selection();
            }
        } else {
            if item(ui, true, &*crate::ui_style::keys("Select All          Ctrl+A")) {
                self.sel = self.engine.doc.pages[self.page].inside(Rect::new(-1e9, -1e9, 1e9, 1e9));
            }
            if item(ui, true, "Zoom to Page        Shift+F4") {
                self.fit = true;
            }
        }
    }

    /// Zooms by `k` about the middle of the window (menu and keyboard zoom).
    pub fn zoom_centre(&mut self, k: f64) {
        let c = self.canvas_size / 2.0;
        let mid = Point::new(((c.x - self.pan.x) as f64) / self.zoom, ((c.y - self.pan.y) as f64) / self.zoom);
        self.zoom_at(mid, k);
    }

    /// View > Zoom to Selection: the selected objects fill the window.
    pub fn zoom_to_selection(&mut self) {
        match self.engine.doc.bbox_of(&self.sel) {
            Some(b) => self.zoom_box(Point::new(b.x0, b.y0), Point::new(b.x1, b.y1), false),
            None => self.status = "Select something to zoom to".into(),
        }
    }

    /// View > Zoom to All Objects (F4): everything on the page fills the window.
    pub fn zoom_to_all(&mut self) {
        let ids: Vec<_> = self.engine.doc.pages[self.page].layers.iter().flat_map(|l| l.shapes.iter().map(|s| s.id)).collect();
        match self.engine.doc.bbox_of(&ids) {
            Some(b) => self.zoom_box(Point::new(b.x0, b.y0), Point::new(b.x1, b.y1), false),
            None => self.fit = true,
        }
    }

    fn zoom_at(&mut self, p: Point, k: f64) {
        let new = (self.zoom * k).clamp(0.01, 256.0);
        self.pan += egui::vec2((p.x * (self.zoom - new)) as f32, (p.y * (self.zoom - new)) as f32);
        self.zoom = new;
    }

    /// Zoom tool drag: a box to fill the window, or (a click) a step in or out.
    fn zoom_box(&mut self, s: Point, p: Point, shift: bool) {
        let r = Rect::from_points(s, p);
        if r.width() * self.zoom < 6.0 && r.height() * self.zoom < 6.0 {
            return;
        }
        let size = self.canvas_size;
        let new = ((size.x as f64 - 40.0) / r.width().max(1e-6)).min((size.y as f64 - 40.0) / r.height().max(1e-6)).clamp(0.01, 256.0);
        let new = if shift { (self.zoom * self.zoom / new).max(0.01) } else { new };
        self.zoom = new;
        self.pan = egui::vec2((size.x as f64 / 2.0 - r.center().x * new) as f32, (size.y as f64 / 2.0 - r.center().y * new) as f32);
    }

    /// The objects the Crop and Knife tools work on: the selection, or everything on the active layer.
    fn cut_targets(&self) -> Vec<ShapeId> {
        if !self.sel.is_empty() {
            return self.sel.clone();
        }
        let layer = &self.engine.doc.pages[self.page].layers[self.layer];
        if layer.locked { vec![] } else { layer.shapes.iter().filter(|s| !s.locked && !s.hidden).map(|s| s.id).collect() }
    }

    /// Crop tool: each target becomes what of it lies in `r`; what lies wholly outside goes.
    /// Bitmaps and groups stay whole, each seen through a frame of the box.
    pub(crate) fn crop_to(&mut self, r: Rect) {
        if r.width() < 1e-3 || r.height() < 1e-3 {
            return;
        }
        let doc = &self.engine.doc;
        let mut cmds = vec![];
        let mut frame = Shape::new(Geometry::Rect { w: r.width(), h: r.height(), radius: 0.0 }, Affine::translate(r.origin().to_vec2()));
        (frame.fill, frame.stroke) = (Fill::None, None);
        let mut framed = 0;
        for id in self.cut_targets() {
            let Some(s) = doc.find(id) else { continue };
            if !s.bbox().overlaps(r) {
                cmds.push(Command::DeleteShape { id });
                continue;
            }
            if r.contains_rect(s.bbox()) {
                continue;
            }
            if matches!(s.geometry, Geometry::Image { .. } | Geometry::Group(_) | Geometry::Clip { .. }) {
                // The object keeps its id in the frame, so its name and link stay with it.
                cmds.push(Command::Replace { ids: vec![id], with: vec![frame.clone(), s.clone()] });
                cmds.push(Command::PlaceInside { frame: doc.next_id + framed, contents: vec![id] });
                framed += 1;
                continue;
            }
            // Even-odd holes untangled first, so cropping keeps them as holes.
            match curvexa_core::shaping::crop(&curvexa_core::shaping::untangled(s), r) {
                Some(path) => {
                    let mut new = s.clone();
                    (new.geometry, new.transform, new.even_odd) = (Geometry::Path(path), Affine::IDENTITY, false);
                    cmds.push(Command::SetShape { id, shape: new });
                }
                None => cmds.push(Command::DeleteShape { id }),
            }
        }
        let n = cmds.len() - framed as usize;
        self.apply(Command::Batch(cmds));
        self.sel.clear();
        self.status = format!("Cropped {n} object(s) to the box");
    }

    /// Knife tool: closed targets the line crosses are cut in two along it.
    fn knife_cut(&mut self, a: Point, b: Point) {
        let doc = &self.engine.doc;
        let mut cmds = vec![];
        let mut cut = 0;
        for id in self.cut_targets() {
            let Some(s) = doc.find(id) else { continue };
            if matches!(s.geometry, Geometry::Image { .. } | Geometry::Group(_) | Geometry::Clip { .. }) {
                continue;
            }
            let path = curvexa_core::shaping::untangled(s);
            // Open curves are split where the line crosses them; closed shapes are cut in two.
            let open = !path.elements().iter().any(|e| matches!(e, kurbo::PathEl::ClosePath));
            let halves: Vec<BezPath> = if open {
                let Some(p) = curvexa_core::shaping::knife_open(&path, a, b) else { continue };
                p
            } else {
                let Some((l, r)) = curvexa_core::shaping::knife(&path, a, b) else { continue };
                vec![l, r]
            };
            let piece = |half| Shape { id: 0, geometry: Geometry::Path(half), transform: Affine::IDENTITY, even_odd: false, ..s.clone() };
            cmds.push(Command::Replace { ids: vec![id], with: halves.into_iter().map(piece).collect() });
            cut += 1;
        }
        let ids = self.apply(Command::Batch(cmds));
        self.sel = ids;
        self.status = if cut == 0 { "The knife line crosses no shape or curve".into() } else { format!("Cut {cut} object(s)") };
    }

    /// Turns the Bézier tool's nodes into a curve.
    pub fn finish_pen(&mut self, close: bool) {
        let mut pts = std::mem::take(&mut self.pen);
        if matches!(self.drag, Drag::PenHandle) {
            self.drag = Drag::None;
        }
        pts.dedup_by(|b, a| (b.0 - a.0).hypot() < 1e-6);
        if pts.len() >= 2 {
            let path = if self.tool == Tool::BSpline {
                curvexa_core::shaping::bspline(&pts.iter().map(|p| p.0).collect::<Vec<_>>(), close)
            } else {
                pen_path(&pts, close)
            };
            self.add_shape(Shape::new(Geometry::Path(path), Affine::IDENTITY));
        }
    }

    /// Snaps `p` to the grid, guides and page edges (per axis), or to corners,
    /// centres and nodes of other objects (not in `skip`), as enabled in the View menu.
    pub fn snap(&self, p: Point, skip: &[ShapeId]) -> Point {
        let tol = SNAP / self.zoom;
        let page = &self.engine.base().pages[self.page];
        let (mut xs, mut ys) = (vec![], vec![]);
        let mut iso_pt = None;
        if self.snap_grid && self.iso_grid {
            let q = iso_nearest(p, self.grid_mm * MM);
            if (q - p).hypot() < tol {
                iso_pt = Some(q);
            }
        } else if self.snap_grid {
            let g = self.grid_mm * MM;
            xs.push((p.x / g).round() * g);
            ys.push((p.y / g).round() * g);
        }
        if let Some(g) = self.view.baseline {
            ys.push((p.y / g).round() * g);
        }
        if self.snap_guides {
            for g in page.guides.iter().filter(|g| g.angle == 0.0) {
                if g.vertical { xs.push(g.pos) } else { ys.push(g.pos) }
            }
            // Page edges and centre lines behave like guides.
            xs.extend([0.0, page.width / 2.0, page.width]);
            ys.extend([0.0, page.height / 2.0, page.height]);
        }
        let nearest = |v: f64, cands: Vec<f64>| cands.into_iter().filter(|c| (c - v).abs() < tol).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs())).unwrap_or(v);
        let mut out = iso_pt.unwrap_or_else(|| Point::new(nearest(p.x, xs), nearest(p.y, ys)));
        if self.snap_guides && out == p {
            // Angled guidelines: the nearest point on the closest one within reach.
            if let Some(g) = page.guides.iter().filter(|g| g.angle != 0.0 && g.distance(p) < tol).min_by(|a, b| a.distance(p).total_cmp(&b.distance(p))) {
                out = g.nearest(p);
            }
        }
        if self.snap_objects {
            // Object points snap both axes at once and win over the grid and guides.
            let mut best = tol;
            for s in page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).filter(|s| !skip.contains(&s.id)) {
                let b = s.bbox();
                let mut pts = vec![Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x0, b.y1), Point::new(b.x1, b.y1), b.center()];
                if !matches!(s.geometry, Geometry::Text { .. } | Geometry::Group(_)) {
                    pts.extend(s.to_path().elements().iter().filter_map(|e| e.end_point()));
                }
                for q in pts {
                    let d = (q - p).hypot();
                    if d < best {
                        (best, out) = (d, q);
                    }
                }
            }
        }
        out
    }

    /// The baseline grid, and the pixel grid when zoomed in far enough.
    fn view_grids(&self, painter: &egui::Painter, rect: ERect) {
        let view = self.view(rect);
        let page = &self.engine.doc.pages[self.page];
        if let Some(g) = self.view.baseline.filter(|g| g * self.zoom >= 3.0) {
            let line = EStroke::new(1.0, Color32::from_rgba_unmultiplied(0, 120, 255, 45));
            for j in 1..=(page.height / g) as usize {
                let y = j as f64 * g;
                painter.line_segment([pos(view * Point::new(0.0, y)), pos(view * Point::new(page.width, y))], line);
            }
        }
        let b = self.engine.doc.bleed;
        if self.view.bleed && b > 0.0 {
            let c = [(-b, -b), (page.width + b, -b), (page.width + b, page.height + b), (-b, page.height + b), (-b, -b)].map(|(x, y)| pos(view * Point::new(x, y)));
            painter.extend(egui::Shape::dashed_line(&c, EStroke::new(1.0, Color32::from_rgb(0xE5, 0x48, 0x4D)), 5.0, 3.0));
        }
        if let Some([pw, ph, ox, oy, w, h]) = self.view.printable {
            // The printer's paper, turned the way the page is and centred on it, and what it can print on.
            let turn = (pw > ph) != (page.width > page.height);
            let [pw, ph, ox, oy, w, h] = if turn { [ph, pw, oy, ox, h, w] } else { [pw, ph, ox, oy, w, h] };
            let (x0, y0) = ((page.width - pw) / 2.0, (page.height - ph) / 2.0);
            let frames = [(Rect::new(x0, y0, x0 + pw, y0 + ph), Color32::GRAY), (Rect::new(x0 + ox, y0 + oy, x0 + ox + w, y0 + oy + h), Color32::from_rgb(0x3D, 0x7F, 0xE0))];
            for (r, colour) in frames {
                let c = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1), (r.x0, r.y0)].map(|(x, y)| pos(view * Point::new(x, y)));
                painter.extend(egui::Shape::dashed_line(&c, EStroke::new(1.0, colour), 3.0, 3.0));
            }
        }
        if self.view.pixel_grid && self.zoom >= 6.0 {
            let inv = view.inverse();
            let (a, b) = (inv * Point::new(rect.min.x as f64, rect.min.y as f64), inv * Point::new(rect.max.x as f64, rect.max.y as f64));
            let line = EStroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 30));
            for x in a.x.floor().max(0.0) as i64..=b.x.ceil().min(page.width) as i64 {
                painter.line_segment([pos(view * Point::new(x as f64, a.y.max(0.0))), pos(view * Point::new(x as f64, b.y.min(page.height)))], line);
            }
            for y in a.y.floor().max(0.0) as i64..=b.y.ceil().min(page.height) as i64 {
                painter.line_segment([pos(view * Point::new(a.x.max(0.0), y as f64)), pos(view * Point::new(b.x.min(page.width), y as f64))], line);
            }
        }
    }

    fn rulers(&self, painter: &egui::Painter, rect: ERect) {
        let view = self.view(rect);
        let bg = crate::ui_style::PANEL;
        let top = ERect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + RULER));
        let left = ERect::from_min_max(rect.min, egui::pos2(rect.min.x + RULER, rect.max.y));
        painter.rect_filled(top, 0.0, bg);
        painter.rect_filled(left, 0.0, bg);
        // Labelled step in mm: the smallest "nice" step at least 50 screen points wide.
        let px_per_mm = MM * self.zoom;
        let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0].into_iter().find(|s| s * px_per_mm >= 50.0).unwrap_or(1000.0);
        let ink = EStroke::new(1.0, Color32::from_gray(105));
        let font = egui::FontId::proportional(9.5);
        // The drawing scale (1:n): rulers read in real millimetres.
        let scale = self.engine.doc.drawing_scale;
        let scaled = |v: f64, k: f64| {
            let r = v * k;
            if r.abs() >= 10000.0 { format!("{:.0}m", r / 1000.0) } else { format!("{}", (r * 100.0).round() / 100.0) }
        };
        let inv = view.inverse();
        let (a, b) = (inv * Point::new(rect.min.x as f64, rect.min.y as f64), inv * Point::new(rect.max.x as f64, rect.max.y as f64));
        // Ten minor ticks per labelled step.
        let ticks = |lo: f64, hi: f64| {
            let (lo, hi) = ((lo / MM / step * 10.0).floor() as i64, (hi / MM / step * 10.0).ceil() as i64);
            (lo..=hi).map(move |i| (i, i as f64 * step / 10.0))
        };
        let tick_len = |i: i64| if i % 10 == 0 { RULER } else if i % 5 == 0 { RULER * 0.45 } else { RULER * 0.25 };
        for (i, v) in ticks(a.x, b.x) {
            let x = (view * Point::new(v * MM, 0.0)).x as f32;
            if x >= rect.min.x + RULER {
                painter.line_segment([egui::pos2(x, top.max.y - tick_len(i)), egui::pos2(x, top.max.y)], ink);
                if i % 10 == 0 {
                    painter.text(egui::pos2(x + 2.0, top.min.y), egui::Align2::LEFT_TOP, scaled(v, scale), font.clone(), crate::ui_style::MUTED);
                }
            }
        }
        for (i, v) in ticks(a.y, b.y) {
            let y = (view * Point::new(0.0, v * MM)).y as f32;
            if y >= rect.min.y + RULER {
                painter.line_segment([egui::pos2(left.max.x - tick_len(i), y), egui::pos2(left.max.x, y)], ink);
                if i % 10 == 0 {
                    painter.text(egui::pos2(left.min.x + 1.0, y + 2.0), egui::Align2::LEFT_TOP, scaled(v, scale), font.clone(), crate::ui_style::MUTED);
                }
            }
        }
        painter.rect_filled(ERect::from_min_size(rect.min, egui::vec2(RULER, RULER)), 0.0, bg);
        let corner = if (scale - 1.0).abs() < 1e-9 { "mm".to_string() } else { format!("1:{}", (scale * 100.0).round() / 100.0) };
        painter.text(rect.min + egui::vec2(2.0, 3.0), egui::Align2::LEFT_TOP, corner, font, crate::ui_style::MUTED);
    }

    fn overlays(&self, ui: &egui::Ui, painter: &egui::Painter, rect: ERect) {
        let view = self.view(rect);
        let page = &self.engine.doc.pages[self.page];
        // Fountain and transparency vectors: with the Interactive Fill or Transparency
        // tool, the selected object's direction shows as CorelDRAW's arrow with end squares.
        if let ([id], Tool::InteractiveFill | Tool::Transparency) = (self.sel.as_slice(), self.tool) {
            if let Some(shape) = self.engine.doc.find(*id) {
                let ends = match (&shape.fill, &shape.fade) {
                    (_, Some(f)) if self.tool == Tool::Transparency => Some((fade_ends(f, shape.bbox()), Color32::WHITE, Color32::BLACK)),
                    (fill, _) if self.tool == Tool::InteractiveFill && fill.as_fountain().is_some() => {
                        let f = fill.as_fountain().unwrap();
                        let c = |i: usize| f.stops.get(i).map_or(Color32::GRAY, |s| crate::color32(s.color));
                        Some((fill_ends(&f, shape.bbox()), c(0), c(f.stops.len() - 1)))
                    }
                    _ => None,
                };
                if let Some(((a, z), c0, c1)) = ends {
                    let (a, z) = (pos(view * a), pos(view * z));
                    let blue = Color32::from_rgb(0x3D, 0x7F, 0xE0);
                    painter.line_segment([a, z], EStroke::new(1.5, blue));
                    if let (Tool::InteractiveFill, Some(f)) = (self.tool, shape.fill.as_fountain()) {
                        for st in &f.stops[1..f.stops.len().saturating_sub(1)] {
                            let q = a + (z - a) * to_line(&f, st.pos) as f32;
                            let r = ERect::from_center_size(q, egui::vec2(7.0, 7.0));
                            painter.rect_filled(r, 1.0, crate::color32(st.color));
                            painter.rect_stroke(r, 1.0, EStroke::new(1.0, blue), egui::StrokeKind::Outside);
                        }
                    }
                    if let (Tool::InteractiveFill, Some(f), Some(i)) = (self.tool, shape.fill.as_fountain(), self.picked_stop()) {
                        // The end stops are the end squares; the middle ones sit along the arrow.
                        let q = if i == 0 { a } else if i + 1 == f.stops.len() { z } else { a + (z - a) * to_line(&f, f.stops[i].pos) as f32 };
                        painter.circle_stroke(q, 8.0, EStroke::new(2.0, Color32::from_rgb(0xFF, 0xB0, 0x20)));
                    }
                    for (p, c) in [(a, c0), (z, c1)] {
                        let r = ERect::from_center_size(p, egui::vec2(9.0, 9.0));
                        painter.rect_filled(r, 1.0, c);
                        painter.rect_stroke(r, 1.0, EStroke::new(1.5, blue), egui::StrokeKind::Outside);
                    }
                }
            }
        }
        if self.tool == Tool::ShapeBuilder {
            // Red to erase: the Erase mode, Alt held at the start of a drag, or Alt held now (hover).
            let alt = if matches!(self.drag, Drag::Freehand(_)) { self.shaping.builder_alt } else { ui.input(|i| i.modifiers.alt) };
            let erase = self.shaping.builder_erase || alt;
            let c = if erase { Color32::from_rgb(230, 70, 70) } else { Color32::from_rgb(0x3D, 0x7F, 0xE0) };
            for a in &self.shaping.builder_hint.1 {
                let on = view * a.clone();
                draw_path(painter, &on, EStroke::new(5.0, c.gamma_multiply(0.25)));
                draw_path(painter, &on, EStroke::new(1.5, c));
            }
        }
        if let Some(vps) = &self.persp {
            // Horizon through the vanishing points, rays to evenly spaced points on the far page edges.
            let line = EStroke::new(1.0, Color32::from_rgba_unmultiplied(200, 60, 0, 60));
            let y = vps.iter().map(|v| v.y).sum::<f64>() / vps.len() as f64;
            painter.line_segment([pos(view * Point::new(-page.width, y)), pos(view * Point::new(page.width * 2.0, y))], EStroke::new(1.0, Color32::from_rgba_unmultiplied(200, 60, 0, 140)));
            for vp in vps {
                let far_x = if vp.x < page.width / 2.0 { page.width } else { 0.0 };
                for k in 0..=16 {
                    let t = page.height * k as f64 / 16.0;
                    painter.line_segment([pos(view * *vp), pos(view * Point::new(far_x, t))], line);
                }
                let c = pos(view * *vp);
                painter.circle(c, 5.0, Color32::WHITE, EStroke::new(1.5, Color32::from_rgb(200, 60, 0)));
            }
        }
        if self.snap_grid && self.iso_grid {
            let g = self.grid_mm * MM;
            if g * self.zoom >= 6.0 {
                let line = EStroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 28));
                let r = Rect::new(0.0, 0.0, page.width, page.height);
                for (a, b) in iso_lines(r, g) {
                    painter.line_segment([pos(view * a), pos(view * b)], line);
                }
            }
        } else if self.snap_grid {
            let g = self.grid_mm * MM;
            let dots = (page.width / g + 1.0) * (page.height / g + 1.0);
            if self.view.dot_grid && g * self.zoom >= 6.0 && dots < 60_000.0 {
                let c = Color32::from_rgba_unmultiplied(0, 0, 0, 90);
                for i in 0..=(page.width / g) as usize {
                    for j in 0..=(page.height / g) as usize {
                        painter.circle_filled(pos(view * Point::new(i as f64 * g, j as f64 * g)), 1.0, c);
                    }
                }
            } else if g * self.zoom >= 6.0 {
                let line = EStroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 28));
                for i in 0..=(page.width / g) as usize {
                    let x = i as f64 * g;
                    painter.line_segment([pos(view * Point::new(x, 0.0)), pos(view * Point::new(x, page.height))], line);
                }
                for j in 0..=(page.height / g) as usize {
                    let y = j as f64 * g;
                    painter.line_segment([pos(view * Point::new(0.0, y)), pos(view * Point::new(page.width, y))], line);
                }
            }
        }
        if self.view.nonprinting {
            for (p, m, size) in self.nonprinting_marks() {
                let px = (size * 0.6 * self.zoom) as f32;
                if px >= 4.0 {
                    painter.text(pos(view * p), egui::Align2::CENTER_BOTTOM, m, egui::FontId::proportional(px), Color32::from_rgb(40, 90, 200));
                }
            }
        }
        for g in &page.guides {
            let ends = if g.angle != 0.0 {
                // An angled guideline: far enough both ways to cross the window.
                let (q, d) = g.line();
                let far = d * (2.0 * (rect.width() + rect.height()) as f64 / self.zoom + (q - Point::new(page.width / 2.0, page.height / 2.0)).hypot());
                [pos(view * (q - far)), pos(view * (q + far))]
            } else if g.vertical {
                let x = (view * Point::new(g.pos, 0.0)).x as f32;
                [egui::pos2(x, rect.min.y), egui::pos2(x, rect.max.y)]
            } else {
                let y = (view * Point::new(0.0, g.pos)).y as f32;
                [egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y)]
            };
            let colour = g.color.map_or(GUIDE, |c| Color32::from_rgb(c[0], c[1], c[2]));
            painter.extend(egui::Shape::dashed_line(&ends, EStroke::new(1.0, colour), 6.0, if g.locked { 1.0 } else { 3.0 }));
        }

        let thin = EStroke::new(1.0, ACCENT);
        let handle = |c: Pos2, round: bool| {
            if round {
                painter.circle(c, 3.0, Color32::WHITE, thin);
            } else {
                let r = ERect::from_center_size(c, egui::vec2(7.0, 7.0));
                painter.rect_filled(r, 0.0, Color32::WHITE);
                painter.rect_stroke(r, 0.0, EStroke::new(1.0, Color32::BLACK), StrokeKind::Inside);
            }
        };
        let shapes = self.sel.iter().filter_map(|&id| self.engine.doc.find(id));
        if self.tool == Tool::Shape {
            for s in shapes {
                draw_path(painter, &(view * s.to_path()), thin);
                if let Fill::Mesh(m) = &s.fill {
                    // Mesh grid lines and nodes; the picked node is filled in.
                    let to = |q: Point| pos(view * (s.transform * q));
                    let (r, c) = (m.rows, m.cols);
                    let mut grid = BezPath::new();
                    for j in 0..=r {
                        for i in 0..=c {
                            let here = m.node(j, i).pos;
                            if i < c {
                                grid.move_to(here);
                                grid.curve_to(m.handle(j, i, curvexa_core::mesh::RIGHT), m.handle(j, i + 1, curvexa_core::mesh::LEFT), m.node(j, i + 1).pos);
                            }
                            if j < r {
                                grid.move_to(here);
                                grid.curve_to(m.handle(j, i, curvexa_core::mesh::DOWN), m.handle(j + 1, i, curvexa_core::mesh::UP), m.node(j + 1, i).pos);
                            }
                        }
                    }
                    draw_path(painter, &(view * (s.transform * grid)), EStroke::new(1.0, GUIDE));
                    // The picked node's handles.
                    if let Some((_, idx)) = self.mesh_node.filter(|n| n.0 == s.id) {
                        if let Some(n) = m.nodes.get(idx) {
                            for h in m.handles_of(idx) {
                                if (h - n.pos).hypot() > 1e-9 {
                                    painter.line_segment([to(n.pos), to(h)], thin);
                                    handle(to(h), true);
                                }
                            }
                        }
                    }
                    for (i, n) in m.nodes.iter().enumerate() {
                        let picked = self.mesh_node == Some((s.id, i));
                        painter.circle(to(n.pos), 4.0, if picked { ACCENT } else { Color32::WHITE }, EStroke::new(1.0, Color32::BLACK));
                    }
                }
                if let Geometry::Extrude { base, vp, .. } = &s.geometry {
                    // Vanishing point: a cross joined to the object's centre by a dashed line.
                    let (c, v) = (pos(view * (s.transform * base.bbox().center())), pos(view * (s.transform * *vp)));
                    painter.extend(egui::Shape::dashed_line(&[c, v], EStroke::new(1.0, GUIDE), 5.0, 3.0));
                    let d = 5.0;
                    let x = EStroke::new(2.0, Color32::BLACK);
                    painter.line_segment([v + egui::vec2(-d, -d), v + egui::vec2(d, d)], x);
                    painter.line_segment([v + egui::vec2(-d, d), v + egui::vec2(d, -d)], x);
                    continue;
                }
                let tech = tech_points(&s.geometry);
                if !tech.is_empty() {
                    // Dimension points, connector ends, symmetry centre: diamonds to drag.
                    for q in tech {
                        let c = pos(view * (s.transform * q));
                        let d = 5.0;
                        let diamond = vec![c + egui::vec2(0.0, -d), c + egui::vec2(d, 0.0), c + egui::vec2(0.0, d), c + egui::vec2(-d, 0.0)];
                        painter.add(egui::Shape::convex_polygon(diamond, Color32::WHITE, EStroke::new(1.0, Color32::BLACK)));
                    }
                    continue;
                }
                if let Geometry::Distort { centre, base, distortion } = &s.geometry {
                    // The amount handle, joined to the centre.
                    let a = pos(view * (s.transform * amount_handle(base, distortion, *centre)));
                    let c0 = pos(view * (s.transform * *centre));
                    painter.line_segment([c0, a], thin);
                    handle(a, true);
                    // Distortion centre: a diamond to drag.
                    let c = pos(view * (s.transform * *centre));
                    let d = 5.0;
                    let diamond = vec![c + egui::vec2(0.0, -d), c + egui::vec2(d, 0.0), c + egui::vec2(0.0, d), c + egui::vec2(-d, 0.0)];
                    painter.add(egui::Shape::convex_polygon(diamond, Color32::WHITE, EStroke::new(1.0, Color32::BLACK)));
                    continue;
                }
                if let Geometry::Envelope { sides, .. } = &s.geometry {
                    // Envelope: its outline, control arms, and handles
                    // (corners square, control points and side middles round).
                    let to = |q: Point| pos(view * (s.transform * q));
                    draw_path(painter, &(view * (s.transform * envelope::boundary(sides))), EStroke::new(1.0, GUIDE));
                    if self.env_mode == envelope::Mode::Free {
                        for side in sides {
                            painter.line_segment([to(side[0]), to(side[1])], thin);
                            painter.line_segment([to(side[2]), to(side[3])], thin);
                        }
                    }
                    for (i, q) in envelope::handles(sides, self.env_mode) {
                        handle(to(q), i >= 4);
                    }
                    continue;
                }
                let Geometry::Path(path) = &s.geometry else { continue };
                let to = |q: Point| pos(view * (s.transform * q));
                let mut last = None;
                for el in path.elements() {
                    match *el {
                        PathEl::CurveTo(a, b, q) => {
                            if let Some(l) = last {
                                painter.line_segment([to(l), to(a)], thin);
                            }
                            painter.line_segment([to(b), to(q)], thin);
                            handle(to(a), true);
                            handle(to(b), true);
                        }
                        PathEl::QuadTo(a, _) => handle(to(a), true),
                        _ => {}
                    }
                    if let Some(q) = el.end_point() {
                        handle(to(q), false);
                        last = Some(q);
                    }
                }
            }
        } else if let Some(b) = if self.rotate_mode { self.engine.doc.bbox_of(&self.sel) } else { self.handle_box() } {
            let r = view.transform_rect_bbox(b);
            match self.text_frame() {
                // A paragraph's frame, red where the text runs past it.
                Some((_, past)) if !self.rotate_mode => {
                    let c = [r.origin(), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1), r.origin()].map(pos);
                    painter.extend(egui::Shape::dashed_line(&c, if past { EStroke::new(1.0, Color32::from_rgb(0xE5, 0x48, 0x4D)) } else { thin }, 4.0, 3.0));
                }
                _ => {
                    painter.rect_stroke(ERect::from_min_max(pos(r.origin()), pos(Point::new(r.x1, r.y1))), 0.0, thin, StrokeKind::Outside);
                }
            }
            if self.tool == Tool::Pick && self.rotate_mode {
                // Corners turn (round handles), sides skew (diamonds), the target is the pivot.
                for (hx, hy) in HANDLES {
                    let c = pos(Point::new(r.x0 + hx * r.width(), r.y0 + hy * r.height()));
                    if hx != 0.5 && hy != 0.5 {
                        painter.circle(c, 4.5, Color32::WHITE, EStroke::new(1.5, Color32::BLACK));
                    } else {
                        let d = 5.0;
                        let pts = vec![c + egui::vec2(0.0, -d), c + egui::vec2(d, 0.0), c + egui::vec2(0.0, d), c + egui::vec2(-d, 0.0)];
                        painter.add(egui::Shape::convex_polygon(pts, Color32::WHITE, EStroke::new(1.0, Color32::BLACK)));
                    }
                }
                let pv = pos(view * self.pivot.unwrap_or(b.center()));
                painter.circle_stroke(pv, 5.0, EStroke::new(1.5, Color32::BLACK));
                painter.line_segment([pv - egui::vec2(8.0, 0.0), pv + egui::vec2(8.0, 0.0)], EStroke::new(1.0, Color32::BLACK));
                painter.line_segment([pv - egui::vec2(0.0, 8.0), pv + egui::vec2(0.0, 8.0)], EStroke::new(1.0, Color32::BLACK));
            } else if self.tool == Tool::Pick {
                for (hx, hy) in HANDLES {
                    handle(pos(Point::new(r.x0 + hx * r.width(), r.y0 + hy * r.height())), false);
                }
            }
        }

        let ctrl = ui.input(|i| i.modifiers.command);
        let Some(cur) = self.cursor else { return };
        match &self.drag {
            Drag::Marquee(s) => {
                let r = view.transform_rect_bbox(Rect::from_points(*s, cur));
                let c = [r.origin(), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1), r.origin()].map(pos);
                painter.extend(egui::Shape::dashed_line(&c, thin, 4.0, 3.0));
            }
            Drag::Create(s) if self.tool == Tool::Text => {
                // The paragraph frame being drawn.
                let r = Rect::from_points(*s, self.snap(cur, &[]));
                painter.extend(egui::Shape::dashed_line(&[pos(view * r.origin()), pos(view * Point::new(r.x1, r.y0)), pos(view * Point::new(r.x1, r.y1)), pos(view * Point::new(r.x0, r.y1)), pos(view * r.origin())], thin, 4.0, 3.0));
            }
            Drag::Create(s) => {
                if let Some(shape) = self.creating(*s, self.snap(cur, &[]), ctrl) {
                    draw_path(painter, &(view * shape.to_path()), thin);
                }
            }
            Drag::Freehand(pts) if self.tool == Tool::ShapeBuilder => {
                let c = if self.shaping.builder_erase || self.shaping.builder_alt { Color32::from_rgb(230, 70, 70) } else { Color32::from_rgb(0x3D, 0x7F, 0xE0) };
                painter.add(egui::Shape::line(pts.iter().map(|&q| pos(view * q)).collect(), EStroke::new(2.5, c)));
            }
            Drag::Freehand(pts) if self.tool == Tool::Eraser => {
                let w = (self.edit.eraser_mm * MM * self.zoom) as f32;
                painter.add(egui::Shape::line(pts.iter().map(|&q| pos(view * q)).collect(), EStroke::new(w, Color32::from_rgba_unmultiplied(255, 80, 80, 90))));
            }
            Drag::Freehand(pts) => {
                painter.add(egui::Shape::line(pts.iter().map(|&q| pos(view * q)).collect(), thin));
            }
            _ => {}
        }
        // Smart guides while moving; a three-point shape waiting for its third point.
        for (a, b) in &self.edit.smart_lines {
            painter.line_segment([pos(view * *a), pos(view * *b)], EStroke::new(1.0, Color32::from_rgb(230, 0, 160)));
        }
        if let Some((a, b)) = self.edit.three {
            draw_path(painter, &(view * self.three_point(a, b, self.snap(cur, &[])).to_path()), thin);
        }
        match &self.drag {
            Drag::Lasso(pts) => painter.extend(egui::Shape::dashed_line(&pts.iter().chain(pts.first()).map(|&q| pos(view * q)).collect::<Vec<_>>(), thin, 4.0, 3.0)),
            Drag::Free { anchor, .. } => {
                painter.line_segment([pos(view * *anchor), pos(view * cur)], thin);
                painter.circle_stroke(pos(view * *anchor), 4.0, thin);
            }
            _ => {}
        }
        if self.tool == Tool::ShapeBrush {
            painter.circle_stroke(pos(view * cur), (self.shaping.brush_mm * MM * self.zoom / 2.0) as f32, thin);
        }
        if self.tool == Tool::Eraser && matches!(self.drag, Drag::None) {
            painter.circle_stroke(pos(view * cur), (self.edit.eraser_mm * MM * self.zoom / 2.0) as f32, thin);
        }
        if matches!(self.tool, Tool::Bezier | Tool::Pen | Tool::Polyline | Tool::BSpline) && !self.pen.is_empty() {
            let preview = if self.tool == Tool::BSpline {
                // The control polygon, dashed, and the smooth curve it gives.
                let ctrl: Vec<Point> = self.pen.iter().map(|p| p.0).chain([cur]).collect();
                let poly: Vec<egui::Pos2> = ctrl.iter().map(|&q| pos(view * q)).collect();
                painter.extend(egui::Shape::dashed_line(&poly, thin, 3.0, 3.0));
                curvexa_core::shaping::bspline(&ctrl, false)
            } else {
                pen_path(&self.pen, false)
            };
            draw_path(painter, &(view * preview), EStroke::new(1.0, Color32::BLACK));
            let &(a, h) = self.pen.last().unwrap();
            if !matches!(self.drag, Drag::PenHandle) {
                painter.line_segment([pos(view * a), pos(view * cur)], thin);
            }
            if h != a {
                let mirror = a - (h - a);
                painter.line_segment([pos(view * mirror), pos(view * h)], thin);
                handle(pos(view * h), true);
                handle(pos(view * mirror), true);
            }
            for &(a, _) in &self.pen {
                handle(pos(view * a), false);
            }
        }
    }
}


/// The draggable points of a dimension, connector or symmetry (parent space).
fn tech_points(g: &Geometry) -> Vec<Point> {
    match g {
        Geometry::Dimension(d) => d.points.iter().map(|a| a.at).collect(),
        Geometry::Connector(c) => vec![c.from.at, c.to.at],
        Geometry::Symmetry { centre, .. } => vec![*centre],
        Geometry::Perspective { corners, .. } => corners.to_vec(),
        _ => vec![],
    }
}

/// The isometric lattice: steps `u` (along a 30° line) and `v` (vertical), spacing `g`.
fn iso_basis(g: f64) -> (kurbo::Vec2, kurbo::Vec2) {
    let c = 30f64.to_radians().cos();
    (kurbo::Vec2::new(g * c, g * 0.5), kurbo::Vec2::new(0.0, g))
}

/// The isometric lattice point nearest `p`.
pub fn iso_nearest(p: Point, g: f64) -> Point {
    let (u, v) = iso_basis(g);
    let a = (p.x / u.x).round();
    // Of the points in this column and its neighbours, the closest.
    let mut best = (f64::MAX, p);
    for da in [-1.0, 0.0, 1.0] {
        let aa = a + da;
        let b = ((p.y - aa * u.y) / v.y).round();
        let q = Point::ZERO + u * aa + v * b;
        let d = (q - p).hypot();
        if d < best.0 {
            best = (d, q);
        }
    }
    best.1
}

/// The isometric grid's line segments inside `r`: verticals and both 30° families.
pub fn iso_lines(r: Rect, g: f64) -> Vec<(Point, Point)> {
    let (u, v) = iso_basis(g);
    let mut out = vec![];
    // Verticals through every lattice column.
    let mut x = 0.0;
    while x <= r.x1 {
        out.push((Point::new(x, r.y0), Point::new(x, r.y1)));
        x += u.x;
    }
    // Lines y = slope * x + c, for slope +-tan 30°, spaced g apart vertically.
    let t = 30f64.to_radians().tan();
    for slope in [t, -t] {
        let (c0, c1) = if slope > 0.0 { (r.y0 - slope * r.x1, r.y1) } else { (r.y0, r.y1 - slope * r.x1) };
        let mut c = (c0 / g).floor() * g;
        while c <= c1 {
            // Clip the line to r: x range where y stays inside.
            let xa = ((r.y0 - c) / slope).min((r.y1 - c) / slope).max(r.x0);
            let xb = ((r.y0 - c) / slope).max((r.y1 - c) / slope).min(r.x1);
            if xb > xa {
                out.push((Point::new(xa, slope * xa + c), Point::new(xb, slope * xb + c)));
            }
            c += g;
        }
    }
    let _ = v;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Document, Engine};

    fn close(a: Point, b: Point) -> bool {
        (a - b).hypot() < 1e-9
    }

    #[test]
    fn rotation_turns_about_the_pivot_and_snaps() {
        let pivot = Point::new(10.0, 10.0);
        // A quarter turn: (20, 10) goes to (10, 20).
        let r = rotation(pivot, Point::new(20.0, 10.0), Point::new(10.0, 30.0), false);
        assert!(close(r * Point::new(20.0, 10.0), Point::new(10.0, 20.0)));
        assert!(close(r * pivot, pivot));
        // 40° snaps to 45°.
        let a = 40f64.to_radians();
        let r = rotation(pivot, Point::new(20.0, 10.0), pivot + kurbo::Vec2::new(a.cos(), a.sin()) * 5.0, true);
        let q = r * Point::new(20.0, 10.0) - pivot;
        assert!((q.atan2().to_degrees() - 45.0).abs() < 1e-9);
    }

    #[test]
    fn skew_keeps_the_anchor_side_and_follows_the_handle() {
        // Box 0..10 x 0..20: drag the top handle (5, 0) right by 4; the bottom edge y = 20 stays.
        let s = skew(Point::new(5.0, 20.0), Point::new(5.0, 0.0), Point::new(9.0, 0.0), true);
        assert!(close(s * Point::new(5.0, 0.0), Point::new(9.0, 0.0)));
        assert!(close(s * Point::new(0.0, 20.0), Point::new(0.0, 20.0)));
        assert!(close(s * Point::new(0.0, 10.0), Point::new(2.0, 10.0)));
        // Right handle (10, 10) dragged down by 3, the left edge x = 0 stays.
        let s = skew(Point::new(0.0, 10.0), Point::new(10.0, 10.0), Point::new(10.0, 13.0), false);
        assert!(close(s * Point::new(10.0, 0.0), Point::new(10.0, 3.0)));
        assert!(close(s * Point::new(0.0, 5.0), Point::new(0.0, 5.0)));
    }

    #[test]
    fn shape_tool_moves_dimension_points() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(400.0, 400.0));
        let d = curvexa_core::technical::Dimension::new(curvexa_core::technical::DimKind::Horizontal, vec![curvexa_core::technical::Anchor::free(Point::new(10.0, 10.0)), curvexa_core::technical::Anchor::free(Point::new(110.0, 10.0))]);
        app.add_shape(Shape::new(Geometry::Dimension(Box::new(d)), Affine::IDENTITY));
        app.set_tool(Tool::Shape);
        let drag = app.begin_drag(Point::new(110.0, 10.0), 1.0, false);
        assert!(matches!(drag, Drag::TechPoint { idx: 1, .. }));
        app.drag = drag;
        app.update_drag(Point::new(210.0, 10.0), false);
        app.end_drag(Point::new(210.0, 10.0), false, false, false);
        let Geometry::Dimension(d) = &app.engine.doc.pages[0].layers[0].shapes[0].geometry else { panic!() };
        assert!((d.value() - 200.0 / MM).abs() < 1e-6);
        assert!(app.engine.undo());
    }

    #[test]
    fn isometric_lattice() {
        let g = 10.0;
        let q = iso_nearest(Point::new(9.0, 4.0), g);
        // One step along the 30° line: (10 cos 30, 5).
        assert!((q - Point::new(10.0 * 30f64.to_radians().cos(), 5.0)).hypot() < 1e-9, "{q:?}");
        let lines = iso_lines(Rect::new(0.0, 0.0, 100.0, 100.0), g);
        for (a, b) in &lines {
            for p in [a, b] {
                assert!(p.x >= -1e-9 && p.x <= 100.0 + 1e-9 && p.y >= -1e-9 && p.y <= 100.0 + 1e-9, "{p:?}");
            }
        }
        // Every non-vertical line runs at 30° either way.
        assert!(lines.iter().filter(|(a, b)| (a.x - b.x).abs() > 1e-9).all(|(a, b)| (((b.y - a.y) / (b.x - a.x)).abs() - 30f64.to_radians().tan()).abs() < 1e-9));
    }

    #[test]
    fn connector_and_dimension_tools_attach_to_objects() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(400.0, 400.0));
        for x in [50.0, 250.0] {
            let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((x, 50.0)));
            sq.fill = Fill::Solid(Color::BLACK);
            app.add_shape(sq);
        }
        let (a, b) = (app.engine.doc.pages[0].layers[0].shapes[0].id, app.engine.doc.pages[0].layers[0].shapes[1].id);
        app.set_tool(Tool::Connector);
        app.drag = app.begin_drag(Point::new(70.0, 70.0), 1.0, false);
        app.end_drag(Point::new(270.0, 70.0), false, false, false);
        app.set_tool(Tool::Dimension);
        app.drag = app.begin_drag(Point::new(50.0, 50.0), 1.0, false);
        app.end_drag(Point::new(290.0, 50.0), false, false, false);
        let shapes = &app.engine.doc.pages[0].layers[0].shapes;
        assert_eq!(shapes.len(), 4);
        let Geometry::Connector(c) = &shapes[2].geometry else { panic!("no connector") };
        assert_eq!((c.from.link.map(|l| l.0), c.to.link.map(|l| l.0)), (Some(a), Some(b)));
        let Geometry::Dimension(d) = &shapes[3].geometry else { panic!("no dimension") };
        assert!((d.value() - 240.0 / MM).abs() < 1e-6, "{}", d.value());
        // Drag B 60 points right with the Pick tool: both follow, in one undo step.
        app.set_tool(Tool::Pick);
        app.sel = vec![b];
        app.drag = Drag::Move(Point::new(270.0, 70.0));
        app.update_drag(Point::new(330.0, 70.0), false);
        app.end_drag(Point::new(330.0, 70.0), false, false, false);
        let shapes = &app.engine.doc.pages[0].layers[0].shapes;
        let Geometry::Connector(c) = &shapes[2].geometry else { panic!() };
        assert!(close(c.to.at, Point::new(330.0, 70.0)), "{:?}", c.to.at);
        let Geometry::Dimension(d) = &shapes[3].geometry else { panic!() };
        assert!((d.value() - 300.0 / MM).abs() < 1e-6);
        assert!(app.engine.undo());
        let Geometry::Connector(c) = &app.engine.doc.pages[0].layers[0].shapes[2].geometry else { panic!() };
        assert!(close(c.to.at, Point::new(270.0, 70.0)));
    }

    #[test]
    fn clicking_a_selected_object_switches_to_rotate_handles() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(200.0, 200.0));
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((50.0, 50.0)));
        sq.fill = Fill::Solid(Color::BLACK);
        app.add_shape(sq);
        app.sel.clear(); // a new object comes selected; start from nothing selected
        let inside = Point::new(70.0, 70.0);
        app.click(inside, 1.0, false);
        assert!(!app.rotate_mode, "first click only selects");
        app.click(inside, 1.0, false);
        assert!(app.rotate_mode, "second click: rotate handles");
        // In rotate mode a corner handle starts a rotation about the centre...
        let drag = app.begin_drag(Point::new(50.0, 50.0), 1.0, false);
        assert!(matches!(drag, Drag::Rotate { pivot, .. } if close(pivot, Point::new(70.0, 70.0))));
        // ...and a side handle a skew; the centre marker moves the pivot.
        assert!(matches!(app.begin_drag(Point::new(70.0, 50.0), 1.0, false), Drag::Skew { horizontal: true, .. }));
        assert!(matches!(app.begin_drag(Point::new(70.0, 70.0), 1.0, false), Drag::Pivot));
        // A full rotate gesture is one undo step.
        app.drag = Drag::Rotate { pivot: Point::new(70.0, 70.0), start: Point::new(90.0, 70.0) };
        app.update_drag(Point::new(70.0, 90.0), false);
        app.end_drag(Point::new(70.0, 90.0), false, false, false);
        let c = app.engine.doc.find(app.sel[0]).unwrap().transform.as_coeffs();
        assert!((c[1].atan2(c[0]).to_degrees() - 90.0).abs() < 1e-6);
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.find(app.sel[0]).unwrap().transform, Affine::translate((50.0, 50.0)));
        // Clicking empty canvas clears the selection.
        app.click(Point::new(5.0, 5.0), 1.0, false);
        assert!(app.sel.is_empty());
    }

    #[test]
    fn shape_tool_moves_a_distortion_centre() {
        use curvexa_core::distort::Distortion;
        let mut app = App::default();
        app.engine = Engine::new(Document::new(200.0, 200.0));
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((50.0, 50.0)));
        sq.fill = Fill::Solid(Color::BLACK);
        app.add_shape(sq);
        app.distort(Some(Distortion::Twister { angle: 90.0 }));
        app.tool = Tool::Shape;
        let drag = app.begin_drag(Point::new(70.0, 70.0), 1.0, false);
        assert!(matches!(drag, Drag::DistortCentre(_)));
        app.drag = drag;
        app.update_drag(Point::new(50.0, 50.0), false);
        app.end_drag(Point::new(50.0, 50.0), false, false, false);
        let s = app.engine.doc.find(app.sel[0]).unwrap();
        assert!(matches!(s.geometry, Geometry::Distort { centre, .. } if close(centre, Point::new(50.0, 50.0))));
        // Turning about the top-left corner now: that corner stays put.
        assert!(s.hit(Point::new(50.5, 50.5), 0.5));
        app.distort(None);
        assert!(matches!(app.engine.doc.find(app.sel[0]).unwrap().geometry, Geometry::Rect { .. }));
    }

    #[test]
    fn shape_tool_moves_a_vanishing_point() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(400.0, 400.0));
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((50.0, 150.0)));
        sq.fill = Fill::Solid(Color::BLACK);
        app.add_shape(sq);
        app.extrude(true);
        let Geometry::Extrude { vp, .. } = app.engine.doc.find(app.sel[0]).unwrap().geometry else { panic!() };
        app.tool = Tool::Shape;
        let drag = app.begin_drag(vp, 1.0, false);
        assert!(matches!(drag, Drag::Vanish(_)));
        app.drag = drag;
        // Vanishing point straight below: the extrusion now hangs downward.
        app.update_drag(Point::new(70.0, 390.0), false);
        app.end_drag(Point::new(70.0, 390.0), false, false, false);
        let b = app.engine.doc.find(app.sel[0]).unwrap().bbox();
        assert!(b.y1 > 200.0 && b.y0 >= 150.0 - 1e-6, "{b:?}");
        app.extrude(false);
        assert!(matches!(app.engine.doc.find(app.sel[0]).unwrap().geometry, Geometry::Rect { .. }));
    }

    #[test]
    fn mesh_nodes_move_and_take_palette_colours() {
        use curvexa_core::mesh::Mesh;
        let mut app = App::default();
        app.engine = Engine::new(Document::new(200.0, 200.0));
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((50.0, 50.0)));
        sq.fill = Fill::Mesh(Box::new(Mesh::grid(Rect::new(0.0, 0.0, 40.0, 40.0), 2, 2, Color::BLACK)));
        app.add_shape(sq);
        app.tool = Tool::Shape;
        // The centre node is at (70, 70) on the page.
        let drag = app.begin_drag(Point::new(70.0, 70.0), 1.0, false);
        assert!(matches!(drag, Drag::MeshNode { idx: 4, .. }));
        app.drag = drag;
        app.update_drag(Point::new(60.0, 75.0), false);
        app.end_drag(Point::new(60.0, 75.0), false, false, false);
        let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        assert!(app.color_mesh_node(red));
        let Fill::Mesh(m) = &app.engine.doc.find(app.sel[0]).unwrap().fill else { panic!() };
        assert!(close(m.nodes[4].pos, Point::new(10.0, 25.0)));
        assert_eq!(m.nodes[4].color, red);
    }

    #[test]
    fn dragging_the_amount_handle_sets_the_twist() {
        use curvexa_core::distort::Distortion;
        let mut app = App::default();
        app.engine = Engine::new(Document::new(200.0, 200.0));
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((50.0, 50.0)));
        sq.fill = Fill::Solid(Color::BLACK);
        app.add_shape(sq);
        app.distort(Some(Distortion::Twister { angle: 0.0 }));
        app.tool = Tool::Shape;
        // The handle starts right of the centre (70, 70), 0.6 x 20 out.
        let drag = app.begin_drag(Point::new(82.0, 70.0), 1.0, false);
        assert!(matches!(drag, Drag::DistortAmount(_)));
        app.drag = drag;
        app.update_drag(Point::new(70.0, 82.0), false);
        app.end_drag(Point::new(70.0, 82.0), false, false, false);
        let s = app.engine.doc.find(app.sel[0]).unwrap();
        assert!(matches!(s.geometry, Geometry::Distort { distortion: Distortion::Twister { angle }, .. } if (angle - 90.0).abs() < 1e-9));
    }

    #[test]
    fn interactive_effect_tools() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(400.0, 400.0));
        app.zoom = 1.0;
        let add = |app: &mut App, x: f64| {
            let mut r = Shape::new(Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 }, Affine::translate((x, 50.0)));
            r.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
            app.add_shape(r);
            app.sel[0]
        };
        let a = add(&mut app, 50.0);
        let b = add(&mut app, 250.0);
        let drag = |app: &mut App, tool: Tool, from: (f64, f64), to: (f64, f64), ctrl: bool| {
            app.tool = tool;
            app.drag = app.begin_drag(Point::new(from.0, from.1), 1.0, false);
            app.update_drag(Point::new(to.0, to.1), ctrl);
            app.end_drag(Point::new(to.0, to.1), ctrl, false, false);
        };
        drag(&mut app, Tool::DropShadow, (75.0, 75.0), (85.0, 90.0), false);
        let s = app.engine.doc.find(a).unwrap().shadow.clone().unwrap();
        assert!((s.dx - 10.0).abs() < 1e-9 && (s.dy - 15.0).abs() < 1e-9);
        drag(&mut app, Tool::Transparency, (55.0, 75.0), (95.0, 75.0), false);
        assert!(app.engine.doc.find(a).unwrap().fade.is_some_and(|f| f.angle.abs() < 1e-9 && f.start == 1.0));
        // Block shadow: one new object, just behind the one dragged from.
        drag(&mut app, Tool::BlockShadowTool, (275.0, 75.0), (290.0, 95.0), false);
        let ids: Vec<ShapeId> = app.engine.doc.pages[0].layers[0].shapes.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids.iter().position(|&i| i == b), Some(2), "{ids:?}");
        assert!(ids[1] != a && app.engine.doc.find(ids[1]).unwrap().bbox().x1 > 300.0);
        // Every toolbox entry is listed with a name, and CorelDRAW's separate tools pick
        // their tool and its setting.
        for &t in crate::ui_style::GROUPS.iter().flat_map(|g| g.iter()) {
            assert!(crate::TOOLS.iter().any(|x| x.0 == t), "{t:?}");
            app.set_tool(t);
            assert_eq!((app.tool, app.shown_tool()), (t.base(), t), "{t:?}");
        }
        app.engine.undo();
        // Fill arrow stops: add one in the middle, slide it, remove it.
        app.tool = Tool::InteractiveFill;
        app.sel = vec![a];
        app.apply(Command::SetFill { id: a, fill: Fill::Fountain(Box::new(curvexa_core::fountain::Fountain::two(curvexa_core::fountain::Kind::Linear, Color::BLACK, Color::cmyk(0.0, 0.0, 0.0, 0.0), 0.0))) });
        let cmd = app.stop_edit(Point::new(75.0, 75.0), 1.0, true).unwrap();
        app.apply(cmd);
        let stops = |app: &App| match &app.engine.doc.find(a).unwrap().fill { Fill::Fountain(f) => f.stops.iter().map(|s| s.pos).collect::<Vec<_>>(), _ => vec![] };
        assert_eq!(stops(&app).len(), 3);
        assert_eq!(app.picked_stop(), Some(1), "a new stop is picked");
        assert!((stops(&app)[1] - 0.5).abs() < 1e-9);
        drag(&mut app, Tool::InteractiveFill, (75.0, 75.0), (90.0, 75.0), false);
        assert!((stops(&app)[1] - 0.8).abs() < 1e-9, "{:?}", stops(&app));
        app.fill_stop = None;
        // The start square picks the first stop, the end square the last.
        app.click(Point::new(50.0, 75.0), 1.0, false);
        assert_eq!(app.picked_stop(), Some(0));
        app.click(Point::new(100.0, 75.0), 1.0, false);
        assert_eq!(app.picked_stop(), Some(2));
        app.click(Point::new(90.0, 75.0), 1.0, false);
        assert_eq!(app.picked_stop(), Some(1));
        app.click(Point::new(75.0, 60.0), 1.0, false);
        assert_eq!(app.picked_stop(), None);
        app.click(Point::new(90.0, 75.0), 1.0, false);
        let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        assert!(app.color_fill_stop(red));
        assert!(matches!(&app.engine.doc.find(a).unwrap().fill, Fill::Fountain(f) if f.stops[1].color == red));
        app.fill_stop = Some((a, 2));
        let cmd = app.stop_edit(Point::new(90.0, 75.0), 1.0, false).unwrap();
        app.apply(cmd);
        assert_eq!(stops(&app).len(), 2);
        assert_eq!(app.picked_stop(), Some(1), "the picked end stop keeps its colour after a removal");
        // A Linear fill (as in older drawings) gets the arrow, and editing it keeps its colours.
        let blue = Color::cmyk(1.0, 1.0, 0.0, 0.0);
        app.apply(Command::SetFill { id: a, fill: Fill::Linear { start: blue, end: Color::BLACK, angle: 0.0 } });
        assert!(app.fill_vector().is_some());
        app.click(Point::new(50.0, 75.0), 1.0, false);
        assert_eq!(app.picked_stop(), Some(0));
        let cmd = app.stop_edit(Point::new(75.0, 75.0), 1.0, true).unwrap();
        app.apply(cmd);
        assert!(matches!(&app.engine.doc.find(a).unwrap().fill, Fill::Fountain(f) if f.stops.len() == 3 && f.stops[0].color == blue));
        // Dragging the fade's end square (right edge of the box, at x 100) turns it round the other end.
        app.sel = vec![a];
        drag(&mut app, Tool::Transparency, (100.0, 75.0), (50.0, 25.0), false);
        let f = app.engine.doc.find(a).unwrap().fade.clone().unwrap();
        assert!((f.angle - 90.0).abs() < 1e-6 && f.start == 1.0, "{f:?}");
        drag(&mut app, Tool::InteractiveFill, (75.0, 55.0), (75.0, 95.0), true);
        assert!(matches!(&app.engine.doc.find(a).unwrap().fill, Fill::Fountain(f) if matches!(f.kind, curvexa_core::fountain::Kind::Radial)));
        drag(&mut app, Tool::ContourTool, (99.0, 75.0), (120.0, 75.0), false);
        assert!(matches!(app.engine.doc.find(a).unwrap().geometry, Geometry::Contour { .. }));
        drag(&mut app, Tool::ExtrudeTool, (275.0, 75.0), (330.0, 20.0), false);
        assert!(matches!(app.engine.doc.find(b).unwrap().geometry, Geometry::Extrude { vp, .. } if (vp - Point::new(330.0, 20.0)).hypot() < 1.0));
        // Blend: from a new object onto another.
        let c = add(&mut app, 50.0);
        let d = add(&mut app, 50.0 + 0.0);
        let _ = (c, d);
        let e = {
            let mut r = Shape::new(Geometry::Ellipse { rx: 20.0, ry: 20.0 }, Affine::translate((100.0, 300.0)));
            r.fill = Fill::Solid(Color::BLACK);
            app.add_shape(r);
            app.sel[0]
        };
        let f = {
            let mut r = Shape::new(Geometry::Ellipse { rx: 20.0, ry: 20.0 }, Affine::translate((300.0, 300.0)));
            r.fill = Fill::Solid(Color::BLACK);
            app.add_shape(r);
            app.sel[0]
        };
        let _ = f;
        drag(&mut app, Tool::BlendTool, (100.0, 300.0), (300.0, 300.0), false);
        assert!(app.engine.doc.pages[0].layers[0].shapes.iter().any(|s| matches!(s.geometry, Geometry::Blend { .. })), "blend made from {e}");
        // Distort (push and pull): sideways drag sets the amount.
        let g = add(&mut app, 150.0);
        drag(&mut app, Tool::DistortTool, (175.0, 75.0), (190.0, 75.0), false);
        assert!(matches!(app.engine.doc.find(g).unwrap().geometry, Geometry::Distort { .. }));
        // Envelope and Mesh Fill are made on a press.
        let h = add(&mut app, 150.0);
        drag(&mut app, Tool::EnvelopeTool, (175.0, 75.0), (175.0, 75.0), false);
        assert!(matches!(app.engine.doc.find(h).unwrap().geometry, Geometry::Envelope { .. }));
        let i = add(&mut app, 300.0);
        drag(&mut app, Tool::MeshFill, (325.0, 75.0), (325.0, 75.0), false);
        assert!(matches!(app.engine.doc.find(i).unwrap().fill, Fill::Mesh(_)));
    }

    #[test]
    fn knife_crop_zoom_pan_line_and_bspline_tools() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(300.0, 300.0));
        app.zoom = 1.0;
        let mut sq = Shape::new(Geometry::Rect { w: 100.0, h: 100.0, radius: 0.0 }, Affine::translate((50.0, 50.0)));
        sq.fill = Fill::Solid(Color::BLACK);
        app.add_shape(sq);
        app.sel.clear();
        // Knife down the middle: two halves.
        app.tool = Tool::Knife;
        app.drag = app.begin_drag(Point::new(100.0, 20.0), 1.0, false);
        app.update_drag(Point::new(100.0, 180.0), false);
        app.end_drag(Point::new(100.0, 180.0), false, false, false);
        let shapes = &app.engine.doc.pages[0].layers[0].shapes;
        assert_eq!(shapes.len(), 2);
        assert!(shapes.iter().all(|s| (s.bbox().width() - 50.0).abs() < 0.5));
        // Crop to the top half: both pieces shrink to 50 tall.
        app.sel.clear();
        app.tool = Tool::Crop;
        app.drag = app.begin_drag(Point::new(0.0, 0.0), 1.0, false);
        app.end_drag(Point::new(300.0, 100.0), false, false, false);
        assert!(app.engine.doc.pages[0].layers[0].shapes.iter().all(|s| (s.bbox().height() - 50.0).abs() < 0.5));
        // Zoom: a click doubles, keeping the clicked point still.
        app.tool = Tool::Zoom;
        let (z, pan) = (app.zoom, app.pan);
        app.click(Point::new(100.0, 100.0), 1.0, false);
        assert!((app.zoom - z * 2.0).abs() < 1e-9);
        assert!((pan.x + 100.0 * z as f32 - (app.pan.x + 100.0 * app.zoom as f32)).abs() < 1e-3);
        // Pan: dragging moves the view by the drag.
        app.tool = Tool::Pan;
        let before = app.pan;
        app.drag = app.begin_drag(Point::new(10.0, 10.0), 1.0, false);
        app.update_drag(Point::new(20.0, 10.0), false);
        assert!((app.pan.x - before.x - 10.0 * app.zoom as f32).abs() < 1e-3);
        app.end_drag(Point::new(20.0, 10.0), false, false, false);
        // 2-Point Line.
        app.tool = Tool::Line2;
        app.drag = app.begin_drag(Point::new(10.0, 250.0), 1.0, false);
        app.end_drag(Point::new(110.0, 250.0), false, false, false);
        assert!(matches!(&app.engine.doc.find(app.sel[0]).unwrap().geometry, Geometry::Path(p) if p.elements().len() == 2));
        // B-Spline from three clicked points: a smooth curve.
        app.tool = Tool::BSpline;
        app.pen = vec![(Point::new(0.0, 0.0), Point::new(0.0, 0.0)), (Point::new(50.0, 80.0), Point::new(50.0, 80.0)), (Point::new(100.0, 0.0), Point::new(100.0, 0.0))];
        app.finish_pen(false);
        assert!(matches!(&app.engine.doc.find(app.sel[0]).unwrap().geometry, Geometry::Path(p) if p.elements().iter().any(|e| matches!(e, kurbo::PathEl::CurveTo(..)))));
    }

    #[test]
    fn pressure_brush_records_widths_and_smart_drawing_cleans_up() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(300.0, 300.0));
        app.zoom = 1.0;
        app.tool = Tool::Pressure;
        app.shaping.force = None;
        // Slow at first (wide), then fast (thin).
        app.drag = app.begin_drag(Point::new(10.0, 50.0), 1.0, false);
        for x in [12.0, 14.0, 16.0, 18.0, 20.0, 60.0, 100.0, 140.0] {
            app.update_drag(Point::new(x, 50.0), false);
        }
        app.end_drag(Point::new(140.0, 50.0), false, false, false);
        let s = app.engine.doc.find(app.sel[0]).unwrap();
        let Geometry::Media { media: curvexa_core::media::Media::Pressure { pressures, .. }, .. } = &s.geometry else { panic!("{:?}", s.geometry.kind_name()) };
        assert!(pressures.first().unwrap() > pressures.last().unwrap(), "{pressures:?}");
        // Smart Drawing: a rough square becomes a rectangle.
        app.tool = Tool::SmartDraw;
        app.drag = app.begin_drag(Point::new(100.0, 100.0), 1.0, false);
        for (x, y) in [(150.0, 101.0), (200.0, 100.0), (201.0, 150.0), (200.0, 200.0), (150.0, 199.0), (100.0, 200.0), (99.0, 150.0), (100.0, 101.0)] {
            app.update_drag(Point::new(x, y), false);
        }
        app.end_drag(Point::new(100.0, 101.0), false, false, false);
        assert!(matches!(app.engine.doc.find(app.sel[0]).unwrap().geometry, Geometry::Rect { .. }));
    }

    #[test]
    fn shape_tool_bends_an_envelope() {
        let mut app = App::default();
        app.engine = Engine::new(Document::new(200.0, 200.0));
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((50.0, 50.0)));
        sq.fill = Fill::Solid(Color::BLACK);
        app.add_shape(sq);
        app.envelope(true);
        assert_eq!(app.tool, Tool::Shape);
        // Grab the middle of the top side and pull it up 10.
        let drag = app.begin_drag(Point::new(70.0, 50.0), 1.0, false);
        assert!(matches!(drag, Drag::Envelope { handle: 12, .. }));
        app.drag = drag;
        app.update_drag(Point::new(70.0, 40.0), false);
        app.end_drag(Point::new(70.0, 40.0), false, false, false);
        let b = app.engine.doc.find(app.sel[0]).unwrap().bbox();
        assert!((b.y0 - 40.0).abs() < 0.5 && (b.y1 - 90.0).abs() < 1e-6, "{b:?}");
        assert!(app.engine.undo());
        assert!((app.engine.doc.find(app.sel[0]).unwrap().bbox().y0 - 50.0).abs() < 1e-6, "one undo step");
    }
}

/// Direction of `angle` (degrees CCW from right) on the page, y down.
fn direction(angle: f64) -> kurbo::Vec2 {
    kurbo::Vec2::new(angle.to_radians().cos(), -angle.to_radians().sin())
}

/// A fountain fill's arrow over box `b`, where the renderer puts its ends: across the
/// gradient line for linear fills, from the centre to the end colour's radius otherwise.
fn fill_ends(f: &curvexa_core::fountain::Fountain, b: Rect) -> (Point, Point) {
    if f.kind == curvexa_core::fountain::Kind::Linear {
        f.line(b)
    } else {
        let c = f.centre(b);
        let [ux, uy, ..] = f.frame_on(b).as_coeffs();
        (c, c + if f.frame.is_some() { kurbo::Vec2::new(ux, uy) } else { direction(f.angle) * f.radius(b) })
    }
}

/// A transparency fade's arrow: its line, or the centre to the rim in the fade's direction.
fn fade_ends(f: &curvexa_core::Fade, b: Rect) -> (Point, Point) {
    if f.radial {
        let c = b.center();
        (c, c + direction(f.angle) * (b.width().hypot(b.height()) / 2.0))
    } else {
        curvexa_core::gradient_line(b, f.angle)
    }
}

/// Where stop position `pos` sits along the arrow (0..1), allowing for the fill's edge pad.
fn to_line(f: &curvexa_core::fountain::Fountain, pos: f64) -> f64 {
    let pad = f.edge_pad.clamp(0.0, 0.49);
    pad + pos * (1.0 - 2.0 * pad)
}

/// The stop position at `t` along the arrow (the inverse of `to_line`).
fn from_line(f: &curvexa_core::fountain::Fountain, t: f64) -> f64 {
    let pad = f.edge_pad.clamp(0.0, 0.49);
    ((t - pad) / (1.0 - 2.0 * pad)).clamp(0.0, 1.0)
}

/// Everything the canvas picture depends on: an equal key means the texture is current
/// (hovering, tooltips and timers change none of it).
#[derive(PartialEq)]
pub struct CanvasKey {
    rev: u64,
    page: usize,
    view: [u64; 6],
    size: (u32, u32),
    pixel: Option<(u32, u32)>,
    mode: crate::prepress_ui::ViewMode,
    alarm: bool,
    display: crate::view_ui::Display,
    facing: Option<(usize, u64)>,
    cms: usize,
    sel: Vec<ShapeId>,
}
