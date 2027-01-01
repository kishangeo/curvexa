//! Curvexa desktop editor: window, menus, toolbox, property bar, palette, dockers.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

// A Windows app, not a console program: no console window opens beside it (release builds;
// debug builds keep the console for their messages).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Tests must never wait for a person: their file dialogs and questions answer themselves.
#[cfg(test)]
extern crate self as rfd;
#[cfg(test)]
pub use monkey::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};
#[cfg(test)]
mod monkey;
mod canvas;
mod clip;
mod text_edit;
mod press_ui;
mod prepress_ui;
mod bitmaps_ui;
mod script_ui;
mod tech_ui;
mod cut_ui;
mod edit_ui;
mod spell;
mod shaping_ui;
mod presets_ui;
mod view_ui;
mod extras_ui;
mod wizards_ui;
mod pages_ui;
mod thesaurus_ui;
mod update_ui;
mod ui_style;
mod options_ui;
mod encode_ui;
mod palette_ui;
mod capture;
#[cfg(target_os = "macos")]
mod mac;
mod objects_ui;
mod shapes_ui;
mod text_ui;
mod files_ui;
mod export_ui;
mod import_ui;
mod pdf_ui;
mod welcome_ui;
mod library_ui;
mod colour;
mod fill_ui;
mod shape_tool;

use canvas::{Drag, Tool};
use eframe::egui::{self, Color32, ComboBox, Key, Modifiers, Sense, Vec2};
use crate::ui_style::{DragValue, Slider};
use kurbo::Affine;
use curvexa_core::{Arrow, Cap, Color, Command, Document, Engine, Fill, Geometry, Join, ShapeId, Stroke};
use curvexa_io::pdf_import::Wanted;
use std::path::PathBuf;

pub const MM: f64 = 72.0 / 25.4;
/// CorelDRAW's default nudge: 0.1 inch.
const NUDGE: f64 = 7.2;

/// CURVEXA_SHOT=<file.png>: saves a screenshot of the window after a few frames and quits
/// (for checking the look without someone at the screen).
fn screenshot_tick(ctx: &egui::Context) {
    let Some(path) = std::env::var_os("CURVEXA_SHOT") else { return };
    if ctx.cumulative_frame_nr() == 12 + 6 * shot_script().len() as u64 {
        ctx.request_screenshot(move |image| {
            let [w, h] = image.size;
            let rgba: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
            let _ = std::fs::write(&path, curvexa_trace::Bitmap { w: w as u32, h: h as u32, rgba }.png());
            std::process::exit(0);
        });
    }
    ctx.request_repaint();
}

/// A menu longer than the window is high scrolls instead of running off the screen.
fn tall(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    let room = ui.ctx().content_rect().height() - 48.0;
    egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, body);
}

/// Screenshot mode: CURVEXA_SHOT_CLICKS="x,y;x,y,d;x,y,r;x,y,c;x,y>x2,y2" plays a click, a double-click,
/// a right-click, a Ctrl+click and a drag (six frames each, from frame 4; "key:ctrl+1" presses a key) before the screenshot, so what the
/// mouse does can be checked without someone at the screen.
fn shot_script() -> Vec<String> {
    if std::env::var_os("CURVEXA_SHOT").is_none() {
        return vec![];
    }
    std::env::var("CURVEXA_SHOT_CLICKS").map_or(vec![], |s| s.split(';').map(str::to_string).collect())
}

pub use curvexa_io::PICTURES;

/// Reads any drawing Curvexa opens: the document, the path Save should use
/// (None for other formats, so Save never overwrites them) and a status note.
/// `wanted`: what of a PDF.
fn load_any(p: &std::path::Path, wanted: &Wanted) -> Result<(Document, Option<PathBuf>, String), String> {
    let fail = |e: String| format!("Could not open {}: {e}", p.display());
    let ext = p.extension().map_or(String::new(), |e| e.to_string_lossy().to_ascii_lowercase());
    if !matches!(ext.as_str(), "cvx" | "odraw") && (curvexa_io::LOADABLE.contains(&ext.as_str()) || PICTURES.contains(&ext.as_str())) {
        let (doc, notes) = curvexa_io::load_as(p, wanted).map_err(fail)?;
        let note = notes.into_iter().next().unwrap_or_else(|| format!("Opened {}", p.display()));
        return Ok((doc, None, note));
    }
    let doc = std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| curvexa_io::read_cvx(&b)).map_err(fail)?;
    Ok((doc, Some(p.to_path_buf()), String::new()))
}

/// `p` ending in one of `endings`, else with `.add` put after its name: Windows' save dialog adds
/// the ending itself, Linux' does not. An error if that would replace a file nobody was asked about.
fn with_ending(p: PathBuf, endings: &[&str], add: &str) -> Result<PathBuf, String> {
    if p.extension().is_some_and(|e| endings.iter().any(|x| e.eq_ignore_ascii_case(x))) {
        return Ok(p);
    }
    let mut name = p.into_os_string();
    name.push(format!(".{add}"));
    let p = PathBuf::from(name);
    if p.exists() { Err(format!("{} is already there: type the whole name to replace it", p.display())) } else { Ok(p) }
}

/// Linux: whether `zenity` is installed, which shows the questions and, without a desktop
/// portal, the file dialogs.
fn has_zenity() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("zenity").exists()))
}

/// Linux: whether the desktop offers file dialogs of its own (a portal service is installed).
fn has_portal() -> bool {
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or("/usr/local/share:/usr/share".into());
    std::env::split_paths(&dirs).any(|d| d.join("dbus-1/services/org.freedesktop.portal.Desktop.service").exists())
}

fn main() -> eframe::Result {
    // Hundreds of font files take a while to look through: start now, so the first text or
    // font list waits less for them.
    std::thread::spawn(curvexa_core::text::fonts);
    let opts = eframe::NativeOptions {
        viewport: {
            // CURVEXA_SHOT_SIZE=WxH sets the window size (Store screenshots are at least 1366 x 768).
            let size = std::env::var("CURVEXA_SHOT_SIZE").ok().and_then(|v| v.split_once('x').and_then(|(w, h)| Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?]))).unwrap_or([1280.0, 800.0]);
            // Opens maximized (a drawing app wants the room), except for screenshots of a set size.
            let v = egui::ViewportBuilder::default().with_inner_size(size).with_title("Curvexa").with_maximized(std::env::var_os("CURVEXA_SHOT").is_none());
            // The Curvexa logo (assets/curvexa-logo.cvx, drawn in Curvexa) as the window icon.
            match eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/curvexa-256.png")) {
                Ok(icon) => v.with_icon(icon),
                Err(_) => v,
            }
        },
        clipboard_shortcuts: cfg!(not(windows)),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    use mac::run;
    #[cfg(not(target_os = "macos"))]
    use eframe::run_native as run;
    run(
        "Curvexa",
        opts,
        Box::new(|cc| {
            ui_style::apply_theme(&cc.egui_ctx);
            // Ctrl+Plus is for the drawing; while a field was in use it enlarged the whole window.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            let mut app = App::default();
            // (CURVEXA_SHOT_CLIP: the clipboard tried out too.)
            app.clip.on = std::env::var_os("CURVEXA_SHOT").is_none() || std::env::var_os("CURVEXA_SHOT_CLIP").is_some();
            if let Some(o) = options_ui::load() {
                app.set_options(&o);
            }
            // Only when the user turned it on (never in screenshot runs).
            if update_ui::check_at_start() && std::env::var_os("CURVEXA_SHOT").is_none() {
                app.check_for_updates_quietly();
            }
            if let Some(p) = std::env::args().nth(1) {
                // (Screenshots are of the drawing, however long it takes.)
                let wait = if std::env::var_os("CURVEXA_SHOT").is_some() { 60_000 } else { 400 };
                app.open_path(PathBuf::from(p), std::time::Duration::from_millis(wait));
            } else {
                // Screenshots show it only when asked for (CURVEXA_SHOT_OPEN=welcome).
                let shot = std::env::var_os("CURVEXA_SHOT").is_some();
                app.files.welcome = if shot { std::env::var("CURVEXA_SHOT_OPEN").is_ok_and(|v| v == "welcome") } else { welcome_ui::at_start() };
            }
            if cfg!(target_os = "linux") && !has_zenity() && !has_portal() {
                app.status = "This system has no file dialogs for Open and Save: install zenity".into();
            }
            Ok(Box::new(app))
        }),
    )
}

/// The toolbox: tool, label, tooltip.
pub const TOOLS: [(Tool, &str, &str); 72] = [
    (Tool::Pick, "Pick", "Pick tool: select, move, scale (Space)"),
    (Tool::Shape, "Shape", "Shape tool: edit the nodes of curves, round rectangle corners, cut pies and arcs from ellipses, turn polygons into stars (F10)"),
    (Tool::Freehand, "Freehand", "Freehand tool (F5)"),
    (Tool::Zoom, "Zoom", "Zoom tool: click to zoom in, Shift+click to zoom out, drag a box to zoom to it (Z)"),
    (Tool::Pan, "Pan", "Pan tool: drag to move the view (H)"),
    (Tool::Crop, "Crop", "Crop tool: drag a box; the selection (or everything on the layer) is cut to it"),
    (Tool::Knife, "Knife", "Knife tool: drag a line across shapes to cut them in two (Ctrl: 15° steps)"),
    (Tool::Line2, "2-Point Line", "2-Point Line: drag a straight line (Ctrl: 15° steps)"),
    (Tool::Pen, "Pen", "Pen tool: click for corners, drag for curves; Enter or double-click finishes, click the first node to close"),
    (Tool::Polyline, "Polyline", "Polyline tool: click points for straight segments; Enter or double-click finishes"),
    (Tool::BSpline, "B-Spline", "B-Spline tool: click control points of a smooth curve; Enter or double-click finishes, click the first to close"),
    (Tool::DropShadow, "Drop Shadow", "Drop Shadow tool: drag from an object to where its shadow falls"),
    (Tool::ContourTool, "Contour", "Contour tool (Ctrl+F9): drag outward or inward from an object for contour steps"),
    (Tool::BlendTool, "Blend", "Blend tool: drag from one object onto another"),
    (Tool::DistortTool, "Distort", "Distort tool: push and pull, zipper or twister (property bar); drag sideways for the amount"),
    (Tool::EnvelopeTool, "Envelope", "Envelope tool (Ctrl+F7): press an object, then drag its envelope nodes"),
    (Tool::ExtrudeTool, "Extrude", "Extrude tool: drag from an object to where its depth runs"),
    (Tool::Transparency, "Transparency", "Transparency tool: drag across an object, opaque to clear (Ctrl: radial)"),
    (Tool::InteractiveFill, "Interactive Fill", "Interactive Fill tool (G): drag across an object for a fountain fill (Ctrl: radial)"),
    (Tool::MeshFill, "Mesh Fill", "Mesh Fill tool (M): press an object for a mesh fill, then drag its nodes; click a palette colour to colour a picked node"),
    (Tool::Pressure, "Pressure", "Pressure brush: the stroke's width follows pen pressure (with a mouse, slower is wider)"),
    (Tool::SmartDraw, "Smart Drawing", "Smart Drawing (Shift+S): sketch roughly; lines, triangles, rectangles and ellipses come out clean"),
    (Tool::Bezier, "Bézier", "Bézier tool: click for corners, drag for curves; Enter to finish, click first node to close"),
    (Tool::Rect, "Rectangle", "Rectangle tool (F6); Ctrl for square"),
    (Tool::Ellipse, "Ellipse", "Ellipse tool (F7); Ctrl for circle"),
    (Tool::Polygon, "Polygon", "Polygon tool (Y)"),
    (Tool::Star, "Star", "Star tool"),
    (Tool::Text, "Text", "Text tool (F8): click to place artistic text"),
    (Tool::Dimension, "Dimension", "Dimension tool: drag between two points; start or end on an object to attach to it"),
    (Tool::Connector, "Connector", "Connector tool: drag from one object to another; the line follows them"),
    (Tool::Rect3, "3-pt Rect", "3-Point Rectangle: drag one side, then click to set the height"),
    (Tool::Ellipse3, "3-pt Ellipse", "3-Point Ellipse: drag one axis, then click to set the width"),
    (Tool::Curve3, "3-pt Curve", "3-Point Curve: drag from start to end, then click where it should bend through"),
    (Tool::Spiral, "Spiral", "Spiral tool (A): drag a box; turns and expansion on the property bar"),
    (Tool::GraphPaper, "Graph Paper", "Graph Paper tool (D): drag a box filled with a grid of rectangles"),
    (Tool::VirtualDelete, "Virtual Delete", "Virtual Segment Delete: click a stretch of line between where it crosses others to remove it"),
    (Tool::Eraser, "Eraser", "Eraser (X): drag across the selected objects (or anything on the layer) to cut them away"),
    (Tool::ShapeBrush, "Brushes", "Shape-edit brushes: Smooth, Smear, Twirl, Attract, Repel, Smudge, Roughen; pick one on the property bar"),
    (Tool::Lasso, "Lasso Pick", "Freehand Pick: draw round objects to select them"),
    (Tool::FreeTransform, "Free Transform", "Free rotate, mirror, scale or skew about the point you press"),
    (Tool::LiveSketch, "LiveSketch", "LiveSketch tool (S): strokes are smoothed and join the last one when they start or end near it"),
    (Tool::PerfectShape, "Shapes", "Perfect shapes: basic shapes, arrows, flowchart, banners and callouts (pick on the property bar)"),
    (Tool::Table, "Table", "Table tool: drag a box for a 3 × 3 table; edit rows, columns and cells in the Table window"),
    (Tool::ComplexStar, "Complex Star", "Complex star: points joined across, like a pentagram"),
    (Tool::Impact, "Impact", "Impact tool: drag a box for comic-style radial or parallel lines"),
    (Tool::SmartFill, "Smart Fill", "Click inside an area closed in by objects or lines to make it a filled object"),
    (Tool::ShapeBuilder, "Shape Builder", "Shape Builder: drag across the areas overlapping objects make to merge them into one (Alt-drag erases them)"),
    (Tool::Eyedropper, "Eyedropper", "Eyedropper: click to sample an object's fill, outline and transparency, then click others to give them the same"),
    (Tool::Smooth, "Smooth", "Smooth tool: drag along a curve to even out bumps and corners"),
    (Tool::Smear, "Smear", "Smear tool: drag from an outline to pull it out or push it in"),
    (Tool::Twirl, "Twirl", "Twirl tool: drag over an outline to wind it round the brush"),
    (Tool::Attract, "Attract", "Attract tool: pulls the nodes under the brush towards its centre"),
    (Tool::Repel, "Repel", "Repel tool: pushes the nodes under the brush away from its centre"),
    (Tool::Smudge, "Smudge", "Smudge tool: drag across an outline to draw it out with a firm edge"),
    (Tool::Roughen, "Roughen", "Roughen tool: drag along an outline to make it jagged"),
    (Tool::ArtMedia, "Artistic Media", "Artistic Media tool (I): draw a stroke that becomes a tapering brush stroke (brushes, sprayer and calligraphy: Effects > Artistic Media)"),
    (Tool::BasicShapes, "Basic Shapes", "Basic Shapes tool: triangles, hearts, crosses and more; pick one on the property bar and drag a box"),
    (Tool::ArrowShapes, "Arrow Shapes", "Arrow Shapes tool: pick an arrow on the property bar and drag a box"),
    (Tool::FlowchartShapes, "Flowchart Shapes", "Flowchart Shapes tool: pick a flowchart symbol on the property bar and drag a box"),
    (Tool::BannerShapes, "Banner Shapes", "Banner Shapes tool: ribbons and banners; pick one on the property bar and drag a box"),
    (Tool::CalloutShapes, "Callout Shapes", "Callout Shapes tool: speech and label shapes; pick one on the property bar and drag a box"),
    (Tool::DimParallel, "Parallel Dimension", "Parallel Dimension tool: drag between two points for a slanted dimension line"),
    (Tool::DimHV, "Horizontal or Vertical Dimension", "Horizontal or Vertical Dimension tool: drag between two points; the dimension runs the way the drag mostly goes"),
    (Tool::DimAngular, "Angular Dimension", "Angular Dimension tool: drag from the corner of the angle along one of its sides"),
    (Tool::DimSegment, "Segment Dimension", "Segment Dimension tool: click a segment of a curve to measure it between its nodes"),
    (Tool::Callout3, "Callout", "Callout tool: drag from what the note points at to where the line bends, then click where the text goes"),
    (Tool::ConnStraight, "Straight-Line Connector", "Straight-Line Connector tool: drag from one object to another; the line follows them"),
    (Tool::ConnRight, "Right-Angle Connector", "Right-Angle Connector tool: a connector of horizontal and vertical runs"),
    (Tool::ConnRounded, "Rounded Right-Angle Connector", "Rounded Right-Angle Connector tool: a right-angle connector with rounded corners"),
    (Tool::AnchorEdit, "Anchor Editing", "Anchor Editing tool: click a connector line, then drag one of its ends to another object or to another point on the same one"),
    (Tool::ColorEyedropper, "Color Eyedropper", "Color Eyedropper: click an object to sample its fill, then click others to fill them with it (Shift+click samples again)"),
    (Tool::BlockShadowTool, "Block Shadow", "Block Shadow tool: drag from an object for a solid shadow running that way"),
];

pub struct App {
    pub engine: Engine,
    pub path: Option<PathBuf>,
    /// The engine revision last saved (or opened); anything else is unsaved.
    saved: u64,
    pub page: usize,
    pub layer: usize,
    pub sel: Vec<ShapeId>,
    pub tool: Tool,
    pub status: String,
    pub sides: u32,
    pub star: f64,
    // Canvas view state, used by canvas.rs.
    pub zoom: f64,
    pub pan: Vec2,
    pub fit: bool,
    pub texture: Option<egui::TextureHandle>,
    /// What the canvas texture shows; equal keys skip rendering.
    pub texture_key: Option<canvas::CanvasKey>,
    /// The Interactive Fill colour stop last picked on the arrow (object, stop index):
    /// palette clicks recolour it instead of replacing the fill.
    pub fill_stop: Option<(curvexa_core::ShapeId, usize)>,
    pub drag: Drag,
    /// The right button was pressed during this drag: the original stays and a copy is made.
    pub leave_original: bool,
    /// That press was kept from the toolkit, and so must be its release.
    right_kept: bool,
    /// A field had the keys when this frame began: Esc left it, and is not for the selection too.
    in_field: bool,
    pub pen: Vec<(kurbo::Point, kurbo::Point)>,
    pub cursor: Option<kurbo::Point>,
    /// Rotate/skew handles instead of scale handles (click a selected object to switch).
    pub rotate_mode: bool,
    /// Centre of rotation, page coordinates; None = the selection's centre.
    pub pivot: Option<kurbo::Point>,
    pivot_for: Vec<ShapeId>,
    /// The open "New spot colour" dialog: name and CMYK stand-in being typed.
    ink_dialog: Option<(Option<u32>, String, [f64; 4])>,
    /// Edit Fill, Outline Pen and the palette strip.
    pub fills: fill_ui::FillState,
    /// File > Export for Print, when open.
    press: Option<press_ui::PressDialog>,
    /// Live print check: when it last ran (seconds) and what it found.
    preflight_n: (f64, Vec<curvexa_io::press::Issue>),
    /// Quick Trace results from a worker thread: the traces and a status note.
    /// (traces, status note, keep the original bitmaps).
    tracing: Option<std::sync::mpsc::Receiver<(Vec<(curvexa_core::ShapeId, curvexa_core::Shape)>, String, bool)>>,
    /// A drawing being read on a worker thread, and this one's revision when that began.
    opening: Option<(std::sync::mpsc::Receiver<Result<(Document, Option<PathBuf>, String), String>>, u64)>,
    /// Press profile, proofing and view mode (kept across documents).
    pub colour: prepress_ui::Colour,
    /// Open prepress dialogs.
    dialogs: prepress_ui::Dialogs,
    bitmap_dialogs: bitmaps_ui::BitmapDialogs,
    scripting: script_ui::Scripting,
    pub tech: tech_ui::TechState,
    cut: cut_ui::CutState,
    pub edit: edit_ui::EditState,
    pub shaping: shaping_ui::ShapingState,
    presets: presets_ui::PresetState,
    pub view: view_ui::ViewState,
    pub extras: extras_ui::ExtrasState,
    pub objects: objects_ui::ObjectsState,
    pub shapes: shapes_ui::ShapesState,
    pub text_tools: text_ui::TextTools,
    pub files: files_ui::FilesState,
    pub export: export_ui::ExportState,
    pub welcome: welcome_ui::WelcomeState,
    pub sorter: pages_ui::Sorter,
    /// The canvas's size on screen (for the Zoom tool's box).
    pub canvas_size: egui::Vec2,
    /// The tool Space switches back to after it switched to the Pick tool.
    pub prev_tool: Option<Tool>,
    /// The status message last shown and when (seconds), so old messages fade.
    status_seen: (String, f64),
    /// The view right after the last Zoom to Page, to fit again when the window is resized.
    pub fitted: Option<(f64, egui::Vec2)>,
    /// Arrow-key nudge and Duplicate's offset (points), autosave interval (s), the Options window.
    pub nudge: f64,
    /// The mouse wheel zooms (CorelDRAW's habit) instead of scrolling the page.
    pub wheel_zooms: bool,
    pub duplicate_offset: f64,
    pub autosave_secs: u64,
    pub options_open: bool,
    pub palette: palette_ui::Palette,
    pub thesaurus: thesaurus_ui::Thesaurus,
    pub updates: update_ui::Updates,
    pub library: library_ui::LibraryState,
    /// Help > About is open; its logo texture once loaded.
    about: bool,
    logo: Option<egui::TextureHandle>,
    /// Text being typed into on the canvas.
    pub text_edit: Option<text_edit::TextEdit>,
    /// How envelope handles move with the Shape tool.
    pub env_mode: curvexa_core::envelope::Mode,
    /// The mesh-fill node picked with the Shape tool (object, node index).
    pub mesh_node: Option<(ShapeId, usize)>,
    title: String,
    // Settings kept across documents.
    pub font: String,
    fonts: Vec<String>,
    /// When "Discard unsaved changes?" was last asked in the status bar.
    discard_asked: Option<std::time::Instant>,
    /// Closed while minimised with unsaved work: asks once the window is back.
    close_when_back: Option<std::time::Instant>,
    clipboard: Vec<curvexa_core::Shape>,
    /// The inks of the document the clipboard came from.
    clipboard_inks: Vec<curvexa_core::Ink>,
    /// What is shared with other programs.
    clip: clip::Clip,
    /// Files being read to be placed on the page.
    importing: Vec<import_ui::Importing>,
    pdf: Option<pdf_ui::Ask>,
    pub snap_grid: bool,
    pub snap_guides: bool,
    pub snap_objects: bool,
    pub grid_mm: f64,
    /// The grid is isometric (vertical and 30° lines) rather than square.
    pub iso_grid: bool,
    /// The perspective grid's vanishing points (one or two), when shown.
    pub persp: Option<Vec<kurbo::Point>>,
}

impl Default for App {
    fn default() -> Self {
        let engine = Engine::new(Document::default());
        App {
            saved: engine.rev(),
            engine,
            path: None,
            page: 0,
            layer: 0,
            sel: vec![],
            tool: Tool::Pick,
            status: String::new(),
            sides: 5,
            star: 0.5,
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit: true,
            texture: None,
            texture_key: None,
            fill_stop: None,
            drag: Drag::None,
            leave_original: false,
            right_kept: false,
            in_field: false,
            pen: vec![],
            cursor: None,
            rotate_mode: false,
            pivot: None,
            pivot_for: vec![],
            ink_dialog: None,
            fills: Default::default(),
            press: None,
            preflight_n: (-10.0, vec![]),
            opening: None,
            tracing: None,
            colour: Default::default(),
            dialogs: Default::default(),
            bitmap_dialogs: Default::default(),
            scripting: Default::default(),
            tech: Default::default(),
            cut: Default::default(),
            edit: Default::default(),
            shaping: Default::default(),
            presets: Default::default(),
            view: Default::default(),
            extras: Default::default(),
            objects: Default::default(),
            shapes: Default::default(),
            text_tools: Default::default(),
            files: Default::default(),
            export: Default::default(),
            welcome: Default::default(),
            sorter: Default::default(),
            canvas_size: egui::Vec2::new(800.0, 600.0),
            prev_tool: None,
            status_seen: (String::new(), 0.0),
            fitted: None,
            nudge: NUDGE,
            wheel_zooms: false,
            duplicate_offset: NUDGE,
            autosave_secs: 60,
            options_open: false,
            palette: Default::default(),
            thesaurus: Default::default(),
            updates: Default::default(),
            library: Default::default(),
            about: false,
            logo: None,
            text_edit: None,
            env_mode: Default::default(),
            mesh_node: None,
            title: String::new(),
            font: "Arial".into(),
            fonts: vec![],
            discard_asked: None,
            close_when_back: None,
            clipboard: vec![],
            clipboard_inks: vec![],
            clip: Default::default(),
            importing: vec![],
            pdf: None,
            snap_grid: false,
            snap_guides: true,
            snap_objects: true,
            grid_mm: 5.0,
            iso_grid: false,
            persp: None,
        }
    }
}

/// Alignment of selected objects (CorelDRAW keys in brackets).
#[derive(Clone, Copy)]
enum Align {
    Left,    // L
    Right,   // R
    Top,     // T
    Bottom,  // B
    CentreX, // E: same horizontal centre
    CentreY, // C: same vertical centre
    Page,    // P: centre on page
}

/// Paper sizes (mm, portrait): ISO A, B and C, JIS B, US, envelopes, cards, photos.
static PAGE_SIZES: std::sync::LazyLock<Vec<(&'static str, f64, f64)>> = std::sync::LazyLock::new(|| {
    let mut v: Vec<(&'static str, f64, f64)> = vec![];
    // ISO 216/269: each size halves the one before (rounded down to whole mm).
    for (series, w0, h0) in [("A", 841.0, 1189.0), ("B", 1000.0, 1414.0), ("C", 917.0, 1297.0), ("JIS B", 1030.0, 1456.0)] {
        let (mut w, mut h): (f64, f64) = (w0, h0);
        for n in 0..=10 {
            v.push((Box::leak(format!("{series}{n}").into_boxed_str()), w, h));
            (w, h) = ((h / 2.0).floor(), w);
        }
    }
    v.extend([
        ("Letter", 215.9, 279.4),
        ("Legal", 215.9, 355.6),
        ("Tabloid / Ledger", 279.4, 431.8),
        ("Executive", 184.15, 266.7),
        ("Statement", 139.7, 215.9),
        ("Government Letter", 203.2, 266.7),
        ("Junior Legal", 127.0, 203.2),
        ("Envelope DL", 110.0, 220.0),
        ("Envelope #10", 104.775, 241.3),
        ("Envelope Monarch", 98.425, 190.5),
        ("Postcard (Japan, Hagaki)", 100.0, 148.0),
        ("Business card (EU)", 55.0, 85.0),
        ("Business card (US)", 50.8, 88.9),
        ("Photo 4 x 6 in", 101.6, 152.4),
        ("Photo 5 x 7 in", 127.0, 177.8),
        ("Photo 8 x 10 in", 203.2, 254.0),
    ]);
    v
});

/// Dash presets: on/off lengths in outline widths, as CorelDRAW measures them.
const DASHES: &[(&str, &[f64])] = &[
    ("Solid", &[]),
    ("Dash", &[4.0, 2.0]),
    ("Long dash", &[8.0, 3.0]),
    ("Dot", &[1.0, 2.0]),
    ("Dash-dot", &[4.0, 2.0, 1.0, 2.0]),
    ("Dense dots", &[1.0, 1.0]),
    ("Sparse dots", &[1.0, 4.0]),
    ("Short dash", &[2.0, 2.0]),
    ("Even dash", &[4.0, 4.0]),
    ("Wide-gap dash", &[4.0, 6.0]),
    ("Very long dash", &[12.0, 4.0]),
    ("Dash-dot-dot", &[4.0, 2.0, 1.0, 2.0, 1.0, 2.0]),
    ("Long dash-dot", &[8.0, 2.0, 1.0, 2.0]),
    ("Long dash-dot-dot", &[8.0, 2.0, 1.0, 2.0, 1.0, 2.0]),
    ("Long-short dash", &[8.0, 2.0, 3.0, 2.0]),
    ("Double dash", &[6.0, 1.0, 6.0, 4.0]),
    ("Centre line", &[12.0, 2.0, 2.0, 2.0]),
    ("Phantom line", &[12.0, 2.0, 2.0, 2.0, 2.0, 2.0]),
];

/// One change to an outline, applied to each selected object's own outline.
#[derive(Clone, Debug, PartialEq)]
enum OutlineEdit {
    On(bool),
    Width(f64),
    Color(Color),
    Dash(Vec<f64>),
    Cap(Cap),
    Join(Join),
    Arrow { start: bool, on: bool },
    /// A drawn arrowhead (Tools > Create > Arrowhead), sized to the line.
    Custom { start: bool, head: Arrow },
}

impl OutlineEdit {
    fn apply(&self, stroke: Option<Stroke>) -> Option<Stroke> {
        let mut st = match (self, stroke) {
            (OutlineEdit::On(false), _) => return None,
            (OutlineEdit::On(true), None) => return Some(Stroke::solid(Color::BLACK, 0.5)),
            (_, None) => return None,
            (_, Some(st)) => st,
        };
        match self {
            OutlineEdit::On(_) => {}
            OutlineEdit::Width(w) => {
                // Arrowheads keep their size relative to the line.
                let k = w.max(0.25) / st.width.max(0.25);
                for a in [&mut st.start_arrow, &mut st.end_arrow].into_iter().flatten() {
                    a.head = Affine::scale(k) * a.head.clone();
                    a.cut *= k;
                }
                st.width = *w;
            }
            OutlineEdit::Color(c) => st.color = *c,
            OutlineEdit::Dash(d) => (st.dash, st.dash_start) = (d.clone(), 0.0),
            OutlineEdit::Cap(c) => st.cap = *c,
            OutlineEdit::Join(j) => st.join = *j,
            OutlineEdit::Arrow { start, on } => {
                let arrow = on.then(|| Arrow::standard(st.width));
                if *start { st.start_arrow = arrow } else { st.end_arrow = arrow }
            }
            OutlineEdit::Custom { start, head } => {
                // Made for a 1 pt line: scaled to this one, as Width edits keep it.
                let k = st.width.max(0.25) / 1.0;
                let mut a = head.clone();
                a.head = Affine::scale(k) * a.head;
                a.cut *= k;
                if *start { st.start_arrow = Some(a) } else { st.end_arrow = Some(a) }
            }
        }
        Some(st)
    }
}

/// One change to a drop shadow, applied to each selected object's own shadow.
#[derive(Clone, Debug, PartialEq)]
enum ShadowEdit {
    On(bool),
    Offset(f64, f64),
    Blur(f64),
    Opacity(f64),
    Color(Color),
}

impl ShadowEdit {
    fn apply(&self, shadow: Option<curvexa_core::Shadow>) -> Option<curvexa_core::Shadow> {
        let mut sh = match (self, shadow) {
            (ShadowEdit::On(false), _) => return None,
            (ShadowEdit::On(true), None) => return Some(curvexa_core::Shadow::default()),
            (_, None) => return None,
            (_, Some(sh)) => sh,
        };
        match self {
            ShadowEdit::On(_) => {}
            ShadowEdit::Offset(dx, dy) => (sh.dx, sh.dy) = (*dx, *dy),
            ShadowEdit::Blur(b) => sh.blur = b.max(0.0),
            ShadowEdit::Opacity(o) => sh.opacity = o.clamp(0.0, 1.0),
            ShadowEdit::Color(c) => sh.color = *c,
        }
        Some(sh)
    }
}

/// Bitmaps and PowerClips (also inside groups) hold more than their outline,
/// so commands that rebuild an object from its outline must not touch them.
fn holds_content(s: &curvexa_core::Shape) -> bool {
    match &s.geometry {
        Geometry::Image { .. } | Geometry::Clip { .. } | Geometry::Blend { .. } | Geometry::Contour { .. } | Geometry::Envelope { .. } | Geometry::Distort { .. } | Geometry::Perspective { .. } | Geometry::Revolve(_) | Geometry::Extrude { .. } | Geometry::Media { .. } => true,
        Geometry::Group(children) => children.iter().any(holds_content),
        _ => false,
    }
}

const OUTLINE_ONLY: &str = "Bitmaps and PowerClips cannot be shaped or combined (their contents would be lost)";

/// The object whose look the result of several takes: of a group, its topmost piece (a group has none of its own).
pub fn look_of(s: &curvexa_core::Shape) -> curvexa_core::Shape {
    let top = match s.geometry {
        Geometry::Group(_) => s.leaves().into_iter().rfind(|l| l.shadow.is_none()),
        _ => None,
    };
    curvexa_core::Shape { id: s.id, ..top.unwrap_or_else(|| s.clone()) }
}

/// Opens a drawing as [`load_any`] does, adding it to the recent drawings when it opens.
fn load_opened(p: &std::path::Path, wanted: &Wanted) -> Result<(Document, Option<PathBuf>, String), String> {
    let r = load_any(p, wanted);
    if r.is_ok() {
        files_ui::remember(p);
    }
    r
}

/// A picture file as a pattern's tile, at its own size.
fn picture_tile(bytes: Vec<u8>) -> Result<curvexa_core::pattern::Pattern, String> {
    match curvexa_io::picture(bytes)?.0.geometry {
        Geometry::Image { w, h, png } => Ok(curvexa_core::pattern::Pattern::new(curvexa_core::pattern::Tile::Bitmap { png }, w, h)),
        _ => Err("not a readable image".into()),
    }
}

/// A picture file as an image object at its own size, centred on the page, and what to say about it.
fn image_shape(bytes: Vec<u8>, page: &curvexa_core::Page) -> Result<(curvexa_core::Shape, String), String> {
    let (mut s, note) = curvexa_io::picture(bytes)?;
    s.transform = Affine::translate(kurbo::Point::new(page.width / 2.0, page.height / 2.0) - s.bbox().center());
    Ok((s, note))
}

pub fn color32(c: Color) -> Color32 {
    let [r, g, b] = c.to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// Ink name and tint of a spot colour; changes the tint in place.
fn tint_edit(ui: &mut egui::Ui, c: &mut Color, doc: &Document) {
    if let Color::Spot { ink, tint, .. } = c {
        let name = doc.ink(*ink).map_or("spot ink".to_string(), |i| i.name.clone());
        let mut pct = (*tint * 100.0).round();
        ui.label(name);
        if ui.add(DragValue::new(&mut pct).range(0.0..=100.0).suffix("%")).on_hover_text("Tint").changed() {
            *tint = pct / 100.0;
        }
    }
}

/// Fountain fill controls: kind, angle, centre, edge padding, colour direction and stops.
fn fountain_props(ui: &mut egui::Ui, f: &mut curvexa_core::fountain::Fountain) {
    use curvexa_core::blend::Hue;
    use curvexa_core::fountain::{KINDS, Kind, Stop};
    let place = |f: &curvexa_core::fountain::Fountain| (f.kind, f.angle, f.offset, f.edge_pad);
    let was = place(f);
    ComboBox::from_id_salt("fountain_kind").selected_text(KINDS.iter().find(|k| k.0 == f.kind).map_or("", |k| k.1)).width(70.0).show_ui(ui, |ui| {
        for (k, name) in KINDS {
            ui.selectable_value(&mut f.kind, k, name);
        }
    });
    if f.kind != Kind::Square {
        ui.add(DragValue::new(&mut f.angle).speed(1.0).range(-360.0..=360.0).suffix("°")).on_hover_text("Angle");
    }
    if f.kind != Kind::Linear {
        for (i, tip) in [(0, "Centre across (-100..100%)"), (1, "Centre down (-100..100%)")] {
            let mut pct = (f.offset[i] * 100.0).round();
            if ui.add(DragValue::new(&mut pct).range(-100.0..=100.0).suffix("%")).on_hover_text(tip).changed() {
                f.offset[i] = pct / 100.0;
            }
        }
    }
    let mut pad = (f.edge_pad * 100.0).round();
    if ui.add(DragValue::new(&mut pad).range(0.0..=49.0).suffix("%")).on_hover_text("Edge pad: share held at the end colours").changed() {
        f.edge_pad = pad / 100.0;
    }
    if f.kind == Kind::Conical {
        ui.toggle_value(&mut f.full_turn, "360°").on_hover_text("The colours go round once, rather than there and back");
    }
    // A fill placed freely (by the file it came from) goes by its angle and centre once they are set here.
    if place(f) != was {
        f.frame = None;
    }
    for (h, label, tip) in [(Hue::Direct, "→", "Direct colour blend"), (Hue::Clockwise, "↻", "Clockwise round the colour wheel"), (Hue::CounterClockwise, "↺", "Counter-clockwise round the colour wheel")] {
        if ui.add(egui::Button::selectable(f.hue == h, label)).on_hover_text(tip).clicked() {
            f.hue = h;
        }
    }
    // The stops: colour and position each; the ends stay at 0% and 100%.
    let n = f.stops.len();
    let mut remove = None;
    for (i, st) in f.stops.iter_mut().enumerate() {
        if let Some(c) = rgb_edit(ui, st.color) {
            st.color = c;
        }
        if i > 0 && i + 1 < n {
            let mut pct = (st.pos * 100.0).round();
            if ui.add(DragValue::new(&mut pct).range(1.0..=99.0).suffix("%")).on_hover_text("Stop position").changed() {
                st.pos = pct / 100.0;
            }
            if ui.small_button("×").on_hover_text("Remove this colour").clicked() {
                remove = Some(i);
            }
        }
    }
    if let Some(i) = remove {
        f.stops.remove(i);
    }
    if ui.small_button("+").on_hover_text("Add a colour in the middle of the widest gap").clicked() {
        let (k, gap) = f.stops.windows(2).enumerate().map(|(k, w)| (k, w[1].pos - w[0].pos)).fold((0, -1.0), |a, b| if b.1 > a.1 { b } else { a });
        if gap > 0.0 {
            let pos = f.stops[k].pos + gap / 2.0;
            f.stops.insert(k + 1, Stop { pos, color: f.color(pos) });
        }
    }
    f.stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
}

/// A colour box opening the colour picker (every colour model); the new colour when it changed.
fn rgb_edit(ui: &mut egui::Ui, c: Color) -> Option<Color> {
    let mut n = c;
    fill_ui::color_button(ui, &mut n).then_some(n)
}

/// Texture fill controls: kind, the two colours, number, feature size, angle, softness, detail.
fn texture_props(ui: &mut egui::Ui, t: &mut curvexa_core::texture::Texture) {
    ComboBox::from_id_salt("texture_kind").selected_text(t.kind.name()).width(70.0).show_ui(ui, |ui| {
        for k in curvexa_core::texture::KINDS {
            ui.selectable_value(&mut t.kind, k, k.name());
        }
    });
    for c in [&mut t.a, &mut t.b] {
        if let Some(n) = rgb_edit(ui, *c) {
            *c = n;
        }
    }
    ui.add(DragValue::new(&mut t.seed).range(0..=32767)).on_hover_text("Texture number: each gives a different texture");
    let mut mm = t.scale / MM;
    if ui.add(DragValue::new(&mut mm).range(0.1..=500.0).speed(0.1).suffix(" mm")).on_hover_text("Feature size").changed() {
        t.scale = mm * MM;
    }
    ui.add(DragValue::new(&mut t.angle).range(-360.0..=360.0).suffix("°")).on_hover_text("Angle");
    let mut soft = (t.softness * 100.0).round();
    if ui.add(DragValue::new(&mut soft).range(0.0..=100.0).suffix("%")).on_hover_text("Softness: lowers the contrast").changed() {
        t.softness = soft / 100.0;
    }
    ui.add(DragValue::new(&mut t.detail).range(1..=8)).on_hover_text("Detail: layers of finer texture");
}

impl App {
    pub fn dirty(&self) -> bool {
        self.engine.rev() != self.saved
    }

    /// Apply a command, reporting errors in the status bar.
    pub fn apply(&mut self, cmd: Command) -> Vec<ShapeId> {
        // Nothing to do: say so, rather than seem dead.
        if matches!(&cmd, Command::Batch(c) if c.is_empty()) {
            self.status = if self.sel.is_empty() { "Select objects first" } else { "There is nothing here for this command to change" }.into();
            return vec![];
        }
        let ids = self.engine.apply(cmd).unwrap_or_else(|e| {
            self.status = e;
            vec![]
        });
        self.stay_on_a_page();
        ids
    }

    /// The page and layer worked on may be gone (deleted, or undone): the last there is, then.
    pub fn stay_on_a_page(&mut self) {
        self.page = self.page.min(self.engine.doc.pages.len() - 1);
        self.layer = self.layer.min(self.engine.doc.pages[self.page].layers.len() - 1);
    }

    pub fn undo(&mut self) {
        self.engine.undo();
        self.stay_on_a_page();
    }

    pub fn redo(&mut self) {
        self.engine.redo();
        self.stay_on_a_page();
    }

    pub fn preview(&mut self, cmd: Command) {
        if let Err(e) = self.engine.preview(cmd) {
            self.status = e;
        }
    }

    /// Commands for each selected shape, as one batch.
    fn each(&self, f: impl Fn(ShapeId) -> Command) -> Command {
        Command::Batch(self.sel.iter().map(|&id| f(id)).collect())
    }

    fn locate(&self, id: ShapeId) -> Option<(usize, usize)> {
        self.engine.doc.pages.iter().enumerate().find_map(|(p, page)| {
            page.layers.iter().position(|l| l.shapes.iter().any(|s| s.id == id)).map(|l| (p, l))
        })
    }

    /// Whether the drawing may be replaced or closed: asks to save it first if it has changes.
    fn confirm_discard(&mut self) -> bool {
        // Without zenity Linux shows no question, which reads as "no": the window could never
        // close. The status bar asks instead, and the same command again within 10 s is a yes.
        if cfg!(target_os = "linux") && self.dirty() && !has_zenity() {
            if self.discard_asked.is_some_and(|t| t.elapsed().as_secs() < 10) {
                return true;
            }
            self.discard_asked = Some(std::time::Instant::now());
            self.status = "Unsaved changes: do it again to discard them (install zenity to be asked in a window)".into();
            return false;
        }
        if !self.dirty() {
            return true;
        }
        // Windows shows its own Yes, No and Cancel instead of these names.
        let (save, drop_it) = ("Save", "Don't Save");
        let answer = rfd::MessageDialog::new()
            .set_title("Curvexa")
            .set_description(format!("Save changes to \"{}\" first?", self.export_name()))
            .set_buttons(rfd::MessageButtons::YesNoCancelCustom(save.into(), drop_it.into(), "Cancel".into()))
            .show();
        use rfd::MessageDialogResult as R;
        match answer {
            R::No => true,
            R::Custom(c) if c == drop_it => true,
            R::Yes => self.saved_now(),
            R::Custom(c) if c == save => self.saved_now(),
            _ => false,
        }
    }

    /// Saves; false if that failed or no name was chosen, so the drawing must stay open.
    fn saved_now(&mut self) -> bool {
        self.save(false);
        !self.dirty()
    }

    fn reset(&mut self, doc: Document, path: Option<PathBuf>) {
        // The last drawing was saved or given up: its backup must not be offered back.
        files_ui::clear_backup();
        let options = self.options();
        let old = std::mem::take(self);
        let engine = Engine::new(doc);
        *self = App {
            saved: engine.rev(),
            engine,
            path,
            fonts: old.fonts,
            clipboard: old.clipboard,
            clipboard_inks: old.clipboard_inks,
            clip: old.clip,
            updates: old.updates,
            scripting: old.scripting,
            files: old.files.kept(),
            export: old.export.kept(),
            iso_grid: old.iso_grid,
            persp: old.persp.clone(),
            colour: old.colour,
            edit: edit_ui::EditState { palette: old.edit.palette, ..Default::default() },
            view: view_ui::ViewState { views: vec![], ..old.view },
            ..App::default()
        };
        (self.text_tools.rules, self.extras.timer) = (old.text_tools.rules, old.extras.timer);
        self.set_options(&options);
    }

    fn group(&mut self) {
        let ids = self.apply(Command::Group { ids: self.sel.clone() });
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    fn ungroup(&mut self) {
        let cmds = self
            .sel
            .iter()
            .filter(|&&id| matches!(self.engine.doc.find(id).map(|s| &s.geometry), Some(Geometry::Group(_))))
            .map(|&id| Command::Ungroup { id })
            .collect();
        let ids = self.apply(Command::Batch(cmds));
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// Ungroups the selection and every group in it, as one undo step.
    fn ungroup_all(&mut self) {
        // From the outside in: each group's id is known beforehand.
        fn groups(s: &curvexa_core::Shape, out: &mut Vec<Command>) {
            if let Geometry::Group(kids) = &s.geometry {
                out.push(Command::Ungroup { id: s.id });
                kids.iter().filter(|k| k.id != 0).for_each(|k| groups(k, out));
            }
        }
        let mut cmds = vec![];
        self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).for_each(|s| groups(s, &mut cmds));
        let ids: Vec<ShapeId> = self.apply(Command::Batch(cmds)).into_iter().filter(|&id| self.locate(id).is_some()).collect();
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// Aligns to the last selected object, or to the page when one object is selected.
    fn align(&mut self, how: Align) {
        let doc = &self.engine.doc;
        let p = &doc.pages[self.page];
        let page = kurbo::Rect::new(0.0, 0.0, p.width, p.height);
        let (target, movers) = match (how, self.sel.as_slice()) {
            (_, []) => {
                self.status = "Select objects first".into();
                return;
            }
            (_, all) if self.edit.align_page => (page, all),
            (Align::Page, all) | (_, all @ [_]) => (page, all),
            (_, [rest @ .., last]) => (doc.find(*last).map(|s| s.bbox()).unwrap_or(page), rest),
        };
        let cmds = movers
            .iter()
            .filter_map(|&id| doc.find(id))
            .map(|s| {
                let b = s.bbox();
                let d = match how {
                    Align::Left => (target.x0 - b.x0, 0.0),
                    Align::Right => (target.x1 - b.x1, 0.0),
                    Align::Top => (0.0, target.y0 - b.y0),
                    Align::Bottom => (0.0, target.y1 - b.y1),
                    Align::CentreX => (target.center().x - b.center().x, 0.0),
                    Align::CentreY => (0.0, target.center().y - b.center().y),
                    Align::Page => (target.center() - b.center()).into(),
                };
                Command::Transform { id: s.id, by: Affine::translate(d) }
            })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// Spaces the selected objects evenly between the outermost two: their left or top edges
    /// (`at` 0), centres (0.5) or right or bottom edges (1), or the gaps between them (None).
    fn distribute(&mut self, horizontal: bool, at: Option<f64>) {
        let doc = &self.engine.doc;
        let mut items: Vec<(ShapeId, f64, f64)> = self
            .sel
            .iter()
            .filter_map(|&id| doc.find(id))
            .map(|s| (s.id, s.bbox()))
            .map(|(id, b)| if horizontal { (id, b.x0, b.x1) } else { (id, b.y0, b.y1) })
            .collect();
        let n = items.len();
        if n < 3 {
            self.status = "Select at least three objects to distribute".into();
            return;
        }
        let mark = |i: &(ShapeId, f64, f64)| i.1 + (i.2 - i.1) * at.unwrap_or(0.5);
        items.sort_by(|a, b| mark(a).total_cmp(&mark(b)));
        let (first, last) = (items[0], items[n - 1]);
        let step = (mark(&last) - mark(&first)) / (n - 1) as f64;
        let gap = (last.1 - first.2 - items[1..n - 1].iter().map(|i| i.2 - i.1).sum::<f64>()) / (n - 1) as f64;
        let mut next = first.2 + gap;
        let cmds = items[1..n - 1]
            .iter()
            .enumerate()
            .map(|(k, i)| {
                let d = if at.is_some() { mark(&first) + step * (k + 1) as f64 - mark(i) } else { next - i.1 };
                next += i.2 - i.1 + gap;
                Command::Transform { id: i.0, by: Affine::translate(if horizontal { (d, 0.0) } else { (0.0, d) }) }
            })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// Weld, Trim or Intersect, CorelDRAW-style: the last selected object is the target.
    fn shaping(&mut self, op: &str) {
        let doc = &self.engine.doc;
        let shapes: Vec<_> = self.sel.iter().filter_map(|&id| doc.find(id)).cloned().collect();
        let [sources @ .., target] = shapes.as_slice() else {
            self.status = "Select at least two objects (the last one selected is the target)".into();
            return;
        };
        if sources.is_empty() {
            self.status = "Select at least two objects (the last one selected is the target)".into();
            return;
        }
        if shapes.iter().any(holds_content) {
            self.status = OUTLINE_ONLY.into();
            return;
        }
        let union_of = |shapes: &[curvexa_core::Shape]| -> Result<kurbo::BezPath, String> {
            let mut acc = shapes[0].to_path();
            for s in &shapes[1..] {
                acc = curvexa_core::boolean(&acc, &s.to_path(), curvexa_core::BoolOp::Union)?;
            }
            Ok(acc)
        };
        let result = (|| -> Result<Command, String> {
            let others = union_of(sources)?;
            let tp = target.to_path();
            let with = |path| {
                let mut s = look_of(target);
                (s.geometry, s.transform) = (Geometry::Path(path), Affine::IDENTITY);
                s
            };
            use curvexa_core::BoolOp::*;
            Ok(match op {
                "weld" => {
                    let mut cmds = vec![Command::SetShape { id: target.id, shape: with(curvexa_core::boolean(&tp, &others, Union)?) }];
                    cmds.extend(sources.iter().map(|s| Command::DeleteShape { id: s.id }));
                    Command::Batch(cmds)
                }
                "trim" => Command::SetShape { id: target.id, shape: with(curvexa_core::boolean(&tp, &others, Difference)?) },
                _ => {
                    let (page, layer) = self.locate(target.id).ok_or("target vanished")?;
                    let mut inter = tp;
                    for s in sources {
                        inter = curvexa_core::boolean(&inter, &s.to_path(), Intersect)?;
                    }
                    if inter.elements().is_empty() {
                        return Err("the objects do not overlap".into());
                    }
                    Command::AddShape { page, layer, shape: with(inter) }
                }
            })
        })();
        match result {
            Ok(cmd) => {
                let new = self.apply(cmd);
                self.sel = if new.is_empty() { vec![target.id] } else { new };
            }
            Err(e) => self.status = e,
        }
    }

    /// PowerClip: everything selected goes inside the last selected object.
    fn place_inside(&mut self) {
        let [contents @ .., frame] = self.sel.as_slice() else {
            self.status = "Select the contents, then the frame last".into();
            return;
        };
        if contents.is_empty() {
            self.status = "Select the contents, then the frame last".into();
            return;
        }
        let frame = *frame;
        self.apply(Command::PlaceInside { frame, contents: contents.to_vec() });
        self.sel = vec![frame];
    }

    /// Blends the two selected objects (20 steps, as CorelDRAW starts with).
    fn make_blend(&mut self) {
        let [a, b] = self.sel[..] else {
            self.status = "Select two objects to blend".into();
            return;
        };
        let ids = self.apply(Command::MakeBlend { a, b, steps: 20 });
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// Puts the selected blend on the last selected curve (the curve stays as it is).
    pub fn blend_along_path(&mut self) {
        let doc = &self.engine.doc;
        let (Some(b), Some(p)) = (self.sel.first().and_then(|&id| doc.find(id)), self.sel.last().and_then(|&id| doc.find(id))) else { return };
        let Geometry::Blend { start, end, steps, accel, color_accel, opts } = &b.geometry else {
            self.status = "Select the blend, then the path last".into();
            return;
        };
        if self.sel.len() != 2 {
            self.status = "Select the blend, then the path last".into();
            return;
        }
        let opts = curvexa_core::blend::Options { path: Some(b.transform.inverse() * p.to_path()), ..opts.clone() };
        let geometry = Geometry::Blend { start: start.clone(), end: end.clone(), steps: *steps, accel: *accel, color_accel: *color_accel, opts };
        let id = b.id;
        self.apply(Command::SetGeometry { id, geometry });
        self.sel = vec![id];
    }

    fn break_blend(&mut self) {
        let doc = &self.engine.doc;
        let cmds: Vec<Command> = self
            .sel
            .iter()
            .filter(|&&id| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Blend { .. })))
            .map(|&id| Command::BreakBlend { id })
            .collect();
        if cmds.is_empty() {
            self.status = "Select a blend".into();
            return;
        }
        let ids = self.apply(Command::Batch(cmds));
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// Puts the selected objects in envelopes (and switches to the Shape tool
    /// to shape them), or takes their envelopes off.
    pub fn envelope(&mut self, add: bool) {
        let ids = self.bendable();
        let doc = &self.engine.doc;
        let cmds: Vec<Command> = ids
            .iter()
            .filter(|&&id| add != matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Envelope { .. })))
            .map(|&id| if add { Command::MakeEnvelope { id } } else { Command::ClearEffect { id } })
            .collect();
        if cmds.is_empty() {
            if !add || ids.len() == self.sel.len() {
                self.status = if add { "Select objects without an envelope" } else { "Select an envelope" }.into();
            }
            return;
        }
        self.apply(Command::Batch(cmds));
        if add {
            self.set_tool(Tool::Shape);
            self.status = "Drag the envelope's corners, the middles of its sides, or its control points".into();
        }
    }

    /// Applies artistic media. Strokes go on every selected curve; a brush or
    /// sprayer takes the other selected objects as its source and goes on the last one.
    pub fn make_media(&mut self, mut media: curvexa_core::media::Media) {
        use curvexa_core::media::Media;
        // The curves that become strokes, of which nothing but the outline is kept.
        let brushes = matches!(media, Media::Brush { .. } | Media::Sprayer { .. });
        let onto = if brushes { self.sel.last().map_or(&[][..], std::slice::from_ref) } else { &self.sel[..] };
        if onto.iter().filter_map(|&id| self.engine.doc.find(id)).any(|s| holds_content(s) && !matches!(s.geometry, Geometry::Media { .. })) {
            self.status = "Artistic media follows curves: bitmaps, PowerClips and effects would be lost".into();
            return;
        }
        let cmds = match &mut media {
            Media::Brush { shapes, .. } | Media::Sprayer { shapes, .. } => {
                let [source @ .., curve] = self.sel.as_slice() else {
                    self.status = "Select the source objects, then the curve last".into();
                    return;
                };
                *shapes = source.iter().filter_map(|&id| self.engine.doc.find(id)).cloned().collect();
                if shapes.is_empty() {
                    self.status = "Select the source objects, then the curve last".into();
                    return;
                }
                let id = *curve;
                self.sel = vec![id];
                vec![Command::MakeMedia { id, media }]
            }
            _ => self.sel.iter().map(|&id| Command::MakeMedia { id, media: media.clone() }).collect(),
        };
        if cmds.is_empty() {
            self.status = "Select a curve".into();
            return;
        }
        self.apply(Command::Batch(cmds));
    }

    /// Settings of a selected artistic media object.
    fn media_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        use curvexa_core::media::{Media, PROFILES};
        let Geometry::Media { path, media } = &shape.geometry else { return };
        let mut m = media.clone();
        ui.label(m.name());
        let mm = |ui: &mut egui::Ui, v: &mut f64, tip: &str| {
            let mut x = *v / MM;
            if ui.add(DragValue::new(&mut x).range(0.05..=500.0).speed(0.1).suffix(" mm")).on_hover_text(tip).changed() {
                *v = x * MM;
            }
        };
        match &mut m {
            Media::Preset { width, profile } => {
                mm(ui, width, "Width");
                ComboBox::from_id_salt("media_profile").selected_text(profile.name()).width(80.0).show_ui(ui, |ui| {
                    for p in PROFILES {
                        ui.selectable_value(profile, p, p.name());
                    }
                });
            }
            Media::Calligraphic { width, angle } => {
                mm(ui, width, "Nib width");
                ui.add(DragValue::new(angle).range(-180.0..=180.0).suffix("°")).on_hover_text("Nib angle");
            }
            Media::Brush { width, .. } | Media::Pressure { width, .. } => mm(ui, width, "Width"),
            Media::Sprayer { spacing, size, rotate, scatter, .. } => {
                mm(ui, spacing, "Spacing");
                let mut pct = (*size * 100.0).round();
                if ui.add(DragValue::new(&mut pct).range(1.0..=1000.0).suffix("%")).on_hover_text("Size").changed() {
                    *size = pct / 100.0;
                }
                ui.checkbox(rotate, "Rotate");
                let mut sc = (*scatter * 100.0).round();
                if ui.add(DragValue::new(&mut sc).range(0.0..=300.0).suffix("%")).on_hover_text("Scatter").changed() {
                    *scatter = sc / 100.0;
                }
            }
        }
        if m != *media {
            self.preview(Command::SetGeometry { id: shape.id, geometry: Geometry::Media { path: path.clone(), media: m } });
        }
        ui.separator();
    }

    pub fn set_lens(&mut self, lens: Option<curvexa_core::lens::Lens>) {
        if self.sel.is_empty() {
            self.status = "Select the objects to use as lenses".into();
            return;
        }
        let area = |s: &curvexa_core::Shape| !matches!(s.geometry, Geometry::Image { .. }) && !curvexa_core::outline::closed_only(&s.to_path()).elements().is_empty();
        let cmds: Vec<Command> = self.sel.iter().filter(|&&id| lens.is_none() || self.engine.doc.find(id).is_some_and(area)).map(|&id| Command::SetLens { id, lens }).collect();
        if cmds.is_empty() {
            self.status = "A lens needs an object with an area to look through, not a picture or an open curve".into();
            return;
        }
        self.apply(Command::Batch(cmds));
    }

    /// Whether `id` can be bent: pictures keep their shape (and that is said).
    pub fn bends(&mut self, id: ShapeId) -> bool {
        let picture = matches!(self.engine.doc.find(id).map(|s| &s.geometry), Some(Geometry::Image { .. }));
        if picture {
            self.status = "Pictures cannot be bent".into();
        }
        !picture
    }

    /// The selected objects that can be bent.
    pub fn bendable(&mut self) -> Vec<ShapeId> {
        self.sel.clone().into_iter().filter(|&id| self.bends(id)).collect()
    }

    /// Settings of a selected lens.
    fn lens_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        use curvexa_core::lens::Lens;
        let Some(old) = shape.lens else { return };
        let mut lens = old;
        ui.label(format!("{} lens", lens.name()));
        let colour = |ui: &mut egui::Ui, c: &mut Color| {
            if let Some(n) = rgb_edit(ui, *c) {
                *c = n;
            }
        };
        match &mut lens {
            Lens::Transparency { rate } | Lens::Brighten { rate } => {
                let mut pct = (*rate * 100.0).round();
                let range = if matches!(old, Lens::Brighten { .. }) { -100.0..=100.0 } else { 0.0..=100.0 };
                if ui.add(DragValue::new(&mut pct).range(range).suffix("%")).on_hover_text("Rate").changed() {
                    *rate = pct / 100.0;
                }
            }
            Lens::Magnify { amount } => {
                ui.add(DragValue::new(amount).range(1.0..=100.0).speed(0.05).suffix("×")).on_hover_text("Amount");
            }
            Lens::FishEye { rate } => {
                let mut pct = (*rate * 100.0).round();
                if ui.add(DragValue::new(&mut pct).range(-1000.0..=1000.0).suffix("%")).on_hover_text("Rate: positive bulges, negative pinches").changed() {
                    *rate = pct / 100.0;
                }
            }
            Lens::Invert => {}
            Lens::TintedGrayscale { color } | Lens::ColorAdd { color } => colour(ui, color),
            Lens::Wireframe { outline, fill } => {
                for (label, c) in [("Outline", outline), ("Fill", fill)] {
                    let mut on = c.is_some();
                    if ui.checkbox(&mut on, label).changed() {
                        *c = on.then_some(Color::Rgb { r: 0.0, g: 0.0, b: 0.0 });
                    }
                    if let Some(c) = c {
                        colour(ui, c);
                    }
                }
            }
        }
        if lens != old {
            let id = shape.id;
            self.preview(Command::SetLens { id, lens: Some(lens) });
        }
        let id = shape.id;
        let o = &shape.lens_opts;
        let (mut face, mut look, mut frozen) = (!o.remove_face, o.viewpoint, o.frozen.is_some());
        ui.checkbox(&mut face, "Paper").on_hover_text("Colour lenses change the blank paper too (off: the paper is left as it is)");
        let mut on = look.is_some();
        if ui.checkbox(&mut on, "Viewpoint").on_hover_text("Show what lies at another point").changed() {
            look = on.then(|| shape.bbox().center());
        }
        if let Some(v) = &mut look {
            let (mut x, mut y) = (v.x / MM, v.y / MM);
            ui.add(DragValue::new(&mut x).speed(0.5).suffix(" mm")).on_hover_text("Viewpoint X");
            ui.add(DragValue::new(&mut y).speed(0.5).suffix(" mm")).on_hover_text("Viewpoint Y");
            *v = kurbo::Point::new(x * MM, y * MM);
        }
        if (!face, look) != (o.remove_face, o.viewpoint) {
            self.preview(Command::SetLensOptions { id, remove_face: !face, viewpoint: look });
        }
        if ui.checkbox(&mut frozen, "Frozen").on_hover_text("Keep the current view wherever the lens goes").changed() {
            self.apply(Command::FreezeLens { id, frozen });
        }
        ui.separator();
    }

    /// Extrudes the selected objects, or takes their extrusions off.
    pub fn extrude(&mut self, add: bool) {
        let doc = &self.engine.doc;
        let cmds: Vec<Command> = self
            .sel
            .iter()
            .filter(|&&id| add != matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Extrude { .. })))
            .map(|&id| if add { Command::MakeExtrude { id } } else { Command::ClearEffect { id } })
            .collect();
        if cmds.is_empty() {
            self.status = if add { "Select objects that are not extruded" } else { "Select an extrusion" }.into();
            return;
        }
        self.apply(Command::Batch(cmds));
        if add {
            self.status = "Drag the vanishing point (×) with the Shape tool (F10); depth and colours are in the property bar".into();
        }
    }

    /// Type, depth and face colours of a selected extrusion.
    fn extrude_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        use curvexa_core::extrude::{Faces, Kind, default_faces};
        let Geometry::Extrude { base, kind, vp, depth, faces, rotation, light, bevel } = &shape.geometry else { return };
        let mut bevel = *bevel;
        let (mut kind, mut pct, mut faces, mut rotation, mut light) = (*kind, (depth * 100.0).round(), *faces, *rotation, *light);
        ComboBox::from_id_salt("extrude_kind").selected_text(curvexa_core::extrude::KINDS.iter().find(|k| k.0 == kind).map_or("", |k| k.1)).width(95.0).show_ui(ui, |ui| {
            for (k, name) in curvexa_core::extrude::KINDS {
                ui.selectable_value(&mut kind, k, name);
            }
        });
        let _ = Kind::Perspective;
        for (axis, v) in ["X", "Y", "Z"].iter().zip(&mut rotation) {
            ui.add(DragValue::new(v).range(-360.0..=360.0).suffix("°").prefix(*axis)).on_hover_text("3D rotation about this axis");
        }
        ui.add(DragValue::new(&mut pct).range(1.0..=99.0).suffix("%")).on_hover_text("Depth: how far toward the vanishing point");
        let mode = match faces {
            Faces::Object => "Object fill",
            Faces::Solid(_) => "Solid",
            Faces::Shade { .. } => "Shade",
        };
        ComboBox::from_id_salt("extrude_faces").selected_text(mode).width(80.0).show_ui(ui, |ui| {
            if ui.selectable_label(mode == "Object fill", "Object fill").clicked() {
                faces = Faces::Object;
            }
            if ui.selectable_label(mode == "Solid", "Solid").clicked() {
                faces = Faces::Solid(Color::cmyk(0.0, 0.0, 0.0, 0.5));
            }
            if ui.selectable_label(mode == "Shade", "Shade").clicked() {
                faces = default_faces(base);
            }
        });
        match &mut faces {
            Faces::Object => {}
            Faces::Solid(c) => {
                if let Some(n) = rgb_edit(ui, *c) {
                    *c = n;
                }
            }
            Faces::Shade { from, to } => {
                for c in [from, to] {
                    if let Some(n) = rgb_edit(ui, *c) {
                        *c = n;
                    }
                }
            }
        }
        if matches!(faces, Faces::Shade { .. }) {
            ui.add(DragValue::new(&mut light.azimuth).range(-360.0..=360.0).suffix("°")).on_hover_text("Light direction (135° = top left)");
            ui.add(DragValue::new(&mut light.elevation).range(0.0..=90.0).suffix("°")).on_hover_text("Light height in front of the page");
            let mut pct = (light.intensity * 100.0).round();
            if ui.add(DragValue::new(&mut pct).range(0.0..=200.0).suffix("%")).on_hover_text("Light intensity").changed() {
                light.intensity = pct / 100.0;
            }
        }
        let mut bmm = bevel / MM;
        if ui.add(DragValue::new(&mut bmm).range(0.0..=100.0).speed(0.1).suffix(" mm")).on_hover_text("Bevel width round the front (0 = none)").changed() {
            bevel = bmm * MM;
        }
        let geometry = Geometry::Extrude { base: base.clone(), kind, vp: *vp, depth: pct / 100.0, faces, rotation, light, bevel };
        if geometry != shape.geometry {
            self.preview(Command::SetGeometry { id: shape.id, geometry });
        }
        ui.separator();
    }

    /// Distorts the selected objects, or (None) takes their distortions off.
    pub fn distort(&mut self, d: Option<curvexa_core::distort::Distortion>) {
        let ids = self.bendable();
        let doc = &self.engine.doc;
        let cmds: Vec<Command> = ids
            .iter()
            // A new distortion stacks on any object; clearing needs a distorted one.
            .filter(|&&id| d.is_some() || matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Distort { .. })))
            .map(|&id| match d {
                Some(distortion) => Command::MakeDistort { id, distortion },
                None => Command::ClearEffect { id },
            })
            .collect();
        if cmds.is_empty() {
            if d.is_none() || self.sel.is_empty() {
                self.status = if d.is_some() { "Select the objects to distort" } else { "Select a distorted object" }.into();
            }
            return;
        }
        self.apply(Command::Batch(cmds));
        if d.is_some() {
            self.status = "Change the distortion in the property bar; move its centre with the Shape tool (F10)".into();
        }
    }

    /// Settings of a selected distortion.
    fn distort_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        use curvexa_core::distort::Distortion;
        let Geometry::Distort { base, distortion, centre } = &shape.geometry else { return };
        let mut d = *distortion;
        ui.label(d.name());
        match &mut d {
            Distortion::PushPull { amplitude } => {
                ui.add(DragValue::new(amplitude).range(-200.0..=200.0).suffix("%")).on_hover_text("Amplitude: negative pushes (spikes), positive pulls (petals)");
            }
            Distortion::Zipper { amplitude, frequency, smooth, random, local } => {
                ui.checkbox(local, "Local").on_hover_text("Teeth shrink away from the centre");
                ui.add(DragValue::new(amplitude).range(0.0..=100.0).suffix("%")).on_hover_text("Amplitude");
                ui.add(DragValue::new(frequency).range(1..=100)).on_hover_text("Frequency: zigzags per segment");
                ui.checkbox(smooth, "Smooth");
                ui.checkbox(random, "Random");
            }
            Distortion::Twister { angle } => {
                ui.add(DragValue::new(angle).range(-3600.0..=3600.0).suffix("°")).on_hover_text("Twist: positive is clockwise");
            }
        }
        if d != *distortion {
            self.preview(Command::SetGeometry { id: shape.id, geometry: Geometry::Distort { base: base.clone(), distortion: d, centre: *centre } });
        }
        ui.separator();
    }

    /// Envelope editing mode and preset shapes.
    fn envelope_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        use curvexa_core::envelope::{self, Mode};
        let Geometry::Envelope { base, sides, mapping } = &shape.geometry else { return };
        let mut new_mapping = *mapping;
        ComboBox::from_id_salt("env_mapping").selected_text(envelope::MAPPINGS.iter().find(|m| m.0 == *mapping).map_or("", |m| m.1)).width(80.0).show_ui(ui, |ui| {
            for (m, name) in envelope::MAPPINGS {
                ui.selectable_value(&mut new_mapping, m, name);
            }
        }).response.on_hover_text("Mapping: how the object follows the envelope");
        if new_mapping != *mapping {
            self.apply(Command::SetGeometry { id: shape.id, geometry: Geometry::Envelope { base: base.clone(), sides: *sides, mapping: new_mapping } });
        }
        for (mode, label, tip) in [
            (Mode::Straight, "╱", "Straight line mode: drag corners; the sides stay straight"),
            (Mode::SingleArc, "◠", "Single arc mode: drag a side's middle to bend it"),
            (Mode::DoubleArc, "∿", "Double arc mode: drag a side's quarter point to make an S"),
            (Mode::Free, "✥", "Unconstrained mode: drag any control point"),
        ] {
            if ui.add(egui::Button::selectable(self.env_mode == mode, label)).on_hover_text(tip).clicked() {
                self.env_mode = mode;
                self.set_tool(Tool::Shape);
            }
        }
        let mut chosen = None;
        ComboBox::from_id_salt("env_preset").selected_text("Presets").width(90.0).show_ui(ui, |ui| {
            for name in envelope::PRESETS {
                if ui.selectable_label(false, name).clicked() {
                    chosen = Some(name);
                }
            }
        });
        if let Some(name) = chosen {
            let sides = envelope::preset(name, kurbo::Shape::bounding_box(&base.to_path()));
            self.apply(Command::SetGeometry { id: shape.id, geometry: Geometry::Envelope { base: base.clone(), sides, mapping: *mapping } });
        }
        ui.separator();
    }

    /// Contours each selected object: 5 steps 2 mm apart, going to white.
    fn make_contour(&mut self, dir: curvexa_core::contour::Direction) {
        let white = Some(Color::cmyk(0.0, 0.0, 0.0, 0.0));
        let doc = &self.engine.doc;
        let cmds: Vec<Command> = self
            .sel
            .iter()
            .filter(|&&id| !matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Contour { .. })))
            .map(|&id| Command::MakeContour { id, dir, steps: 5, gap: 2.0 * MM, fill: white, line: None })
            .collect();
        if cmds.is_empty() {
            self.status = "Select objects without a contour".into();
            return;
        }
        self.apply(Command::Batch(cmds));
    }

    fn break_contour(&mut self) {
        let doc = &self.engine.doc;
        let cmds: Vec<Command> = self
            .sel
            .iter()
            .filter(|&&id| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Contour { .. })))
            .map(|&id| Command::BreakContour { id })
            .collect();
        if cmds.is_empty() {
            self.status = "Select a contour".into();
            return;
        }
        let ids = self.apply(Command::Batch(cmds));
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// Direction, steps, offset and end colours of a selected contour.
    fn contour_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        use curvexa_core::contour::Direction;
        use curvexa_core::contour::Corners;
        let Geometry::Contour { base, dir, steps, gap, fill, line, opts } = &shape.geometry else { return };
        let (mut dir, mut steps, mut mm, mut fill, mut line, mut opts) = (*dir, *steps, gap / MM, *fill, *line, *opts);
        for (d, label, tip) in [(Direction::Outside, "Out", "Contour outside"), (Direction::Inside, "In", "Contour inside"), (Direction::Center, "Centre", "Contour to centre")] {
            if ui.add(egui::Button::selectable(dir == d, label)).on_hover_text(tip).clicked() {
                dir = d;
            }
        }
        ui.add_enabled(dir != Direction::Center, DragValue::new(&mut steps).range(1..=500)).on_hover_text("Steps");
        ui.add(DragValue::new(&mut mm).range(0.01..=500.0).speed(0.1).suffix(" mm")).on_hover_text("Offset between steps");
        for (label, col) in [("Fill to", &mut fill), ("Outline to", &mut line)] {
            let mut on = col.is_some();
            if ui.checkbox(&mut on, label).changed() {
                *col = on.then_some(Color::cmyk(0.0, 0.0, 0.0, 0.0));
            }
            if let Some(c) = col {
                if let Some(n) = rgb_edit(ui, *c) {
                    *c = n;
                }
            }
        }
        for (c, label, tip) in [(Corners::Round, "◜", "Round corners"), (Corners::Miter, "◸", "Sharp (mitred) corners"), (Corners::Bevel, "⬠", "Bevelled corners")] {
            if ui.add(egui::Button::selectable(opts.corners == c, label)).on_hover_text(tip).clicked() {
                opts.corners = c;
            }
        }
        for (v, tip) in [(&mut opts.accel, "Step acceleration: positive bunches the steps toward the object"), (&mut opts.color_accel, "Colour acceleration")] {
            let mut pct = (*v * 100.0).round();
            if ui.add(DragValue::new(&mut pct).range(-100.0..=100.0).suffix("%")).on_hover_text(tip).changed() {
                *v = pct / 100.0;
            }
        }
        let geometry = Geometry::Contour { base: base.clone(), dir, steps, gap: mm * MM, fill, line, opts };
        if geometry != shape.geometry {
            self.preview(Command::SetGeometry { id: shape.id, geometry });
        }
        ui.separator();
    }

    /// Steps and acceleration of a selected blend.
    fn blend_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        use curvexa_core::blend::Hue;
        let Geometry::Blend { start, end, steps, accel, color_accel, opts } = &shape.geometry else { return };
        let (mut n, mut a, mut c, mut opts) = (*steps, (accel * 100.0).round(), (color_accel * 100.0).round(), opts.clone());
        ui.label("Steps");
        ui.add(DragValue::new(&mut n).range(1..=999));
        ui.add(DragValue::new(&mut a).range(-100.0..=100.0).suffix("%")).on_hover_text("Object acceleration: positive bunches the steps toward the start object");
        ui.add(DragValue::new(&mut c).range(-100.0..=100.0).suffix("%")).on_hover_text("Colour acceleration");
        ui.add(DragValue::new(&mut opts.rotate).range(-3600.0..=3600.0).suffix("°")).on_hover_text("Rotate: the steps turn this much in all");
        for (h, label, tip) in [(Hue::Direct, "→", "Direct colour blend"), (Hue::Clockwise, "↻", "Clockwise round the colour wheel"), (Hue::CounterClockwise, "↺", "Counter-clockwise round the colour wheel")] {
            if ui.add(egui::Button::selectable(opts.hue == h, label)).on_hover_text(tip).clicked() {
                opts.hue = h;
            }
        }
        let mut map = opts.map_nodes.is_some();
        if ui.checkbox(&mut map, "Map nodes").on_hover_text("Pair the two outlines' nodes by hand").changed() {
            opts.map_nodes = map.then_some((0, false));
        }
        if let Some((shift, rev)) = &mut opts.map_nodes {
            ui.add(DragValue::new(shift).range(0..=999)).on_hover_text("Start node of the end object");
            ui.checkbox(rev, "Reverse").on_hover_text("Run the end object's nodes the other way");
        }
        if opts.path.is_some() && ui.button("Detach from path").clicked() {
            opts.path = None;
        }
        let geometry = Geometry::Blend { start: start.clone(), end: end.clone(), steps: n, accel: a / 100.0, color_accel: c / 100.0, opts };
        if geometry != shape.geometry {
            self.preview(Command::SetGeometry { id: shape.id, geometry });
        }
        ui.separator();
    }

    fn extract_contents(&mut self) {
        let doc = &self.engine.doc;
        let cmds = self
            .sel
            .iter()
            .filter(|&&id| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Clip { .. })))
            .map(|&id| Command::ExtractContents { id })
            .collect();
        let ids = self.apply(Command::Batch(cmds));
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// Combine (Ctrl+L): all selected outlines become one curve with the last object's style.
    fn combine(&mut self) {
        let doc = &self.engine.doc;
        let shapes: Vec<_> = self.sel.iter().filter_map(|&id| doc.find(id)).cloned().collect();
        let (sources, target) = match shapes.as_slice() {
            // One group: its objects.
            [s] if matches!(s.geometry, Geometry::Group(_)) => (&[][..], s),
            [sources @ .., target] if !sources.is_empty() => (sources, target),
            _ => {
                self.status = "Select at least two objects, or a group, to combine".into();
                return;
            }
        };
        if shapes.iter().any(holds_content) {
            self.status = OUTLINE_ONLY.into();
            return;
        }
        let path: kurbo::BezPath = shapes.iter().flat_map(|s| s.to_path().into_iter()).collect();
        let mut shape = look_of(target);
        (shape.geometry, shape.transform) = (Geometry::Path(path), Affine::IDENTITY);
        let mut cmds = vec![Command::SetShape { id: target.id, shape }];
        cmds.extend(sources.iter().map(|s| Command::DeleteShape { id: s.id }));
        self.apply(Command::Batch(cmds));
        self.sel = vec![target.id];
    }

    /// Break Apart (Ctrl+K): each subpath of a curve becomes its own object; text comes apart
    /// into lines, then words, then letters.
    fn break_apart(&mut self) {
        let mut cmds = vec![];
        let (mut texts, mut linked) = (false, false);
        for &id in &self.sel {
            let Some(s) = self.engine.doc.find(id) else { continue };
            if matches!(s.geometry, Geometry::Text { .. }) {
                if self.engine.doc.text_links.iter().any(|l| l.0 == id || l.1 == id) {
                    linked = true;
                    continue;
                }
                let with = curvexa_core::text::taken_apart(s);
                if !with.is_empty() {
                    texts = true;
                    cmds.push(Command::Replace { ids: vec![id], with });
                }
                continue;
            }
            let path = s.to_path();
            let mut parts: Vec<kurbo::BezPath> = vec![];
            for el in path.iter() {
                if matches!(el, kurbo::PathEl::MoveTo(_)) || parts.is_empty() {
                    parts.push(kurbo::BezPath::new());
                }
                parts.last_mut().unwrap().push(el);
            }
            if parts.len() < 2 || !matches!(s.geometry, Geometry::Path(_)) {
                continue;
            }
            let piece = |part| curvexa_core::Shape { id: 0, geometry: Geometry::Path(part), transform: Affine::IDENTITY, ..s.clone() };
            cmds.push(Command::Replace { ids: vec![id], with: parts.into_iter().map(piece).collect() });
        }
        let ids = self.apply(Command::Batch(cmds));
        if texts {
            self.status = "Text comes apart into lines, then words, then letters: Break Apart again for the next step".into();
        } else if linked {
            self.status = "Unlink the text frames first (Text > Unlink Text Frames)".into();
        }
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// The same, but small drawings are there at once: it waits this long for them.
    fn open_path(&mut self, p: PathBuf, wait: std::time::Duration) {
        self.open_path_bg(p);
        if let Some(r) = self.opening.as_ref().and_then(|(rx, _)| rx.recv_timeout(wait).ok()) {
            self.opening = None;
            self.opened(r);
        }
    }

    /// Opens `p`, a PDF after asking what of it.
    fn open_path_bg(&mut self, p: PathBuf) {
        if pdf_ui::asks(&p) {
            self.ask_pdf(p, pdf_ui::Then::Open);
        } else {
            self.open_as(p, Wanted::default());
        }
    }

    /// Opens `p` on a worker thread, so a large drawing does not freeze the window;
    /// `poll_open` takes the result.
    fn open_as(&mut self, p: PathBuf, wanted: Wanted) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.status = format!("Opening {}...", p.display());
        std::thread::spawn(move || {
            let r = load_opened(&p, &wanted);
            // Its pictures are ready to draw when it appears.
            if let Some(page) = r.as_ref().ok().and_then(|r| r.0.pages.first()) {
                curvexa_render::unpack(page);
            }
            let _ = tx.send(r);
        });
        self.opening = Some((rx, self.engine.rev()));
    }

    fn poll_open(&mut self, ctx: &egui::Context) {
        let Some((rx, rev)) = &self.opening else { return };
        let changed = self.engine.rev() != *rev;
        match rx.try_recv() {
            Ok(r) => {
                self.opening = None;
                // Drawn on while the other drawing was being read: that work is asked about too.
                if r.is_ok() && changed && !self.confirm_discard() {
                    self.status = "Not opened: this drawing was kept".into();
                } else {
                    self.opened(r);
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
            Err(_) => {
                self.opening = None;
                self.status = "Could not open the drawing: the file is damaged".into();
            }
        }
    }

    fn opened(&mut self, r: Result<(Document, Option<PathBuf>, String), String>) {
        match r {
            Ok((doc, path, note)) => {
                self.reset(doc, path);
                if !note.is_empty() {
                    self.status = note;
                }
            }
            Err(e) => self.status = e,
        }
    }

    fn open_dialog(&mut self) {
        if self.confirm_discard() {
            let all = [&curvexa_io::LOADABLE[..], &PICTURES].concat();
            let pick = rfd::FileDialog::new().add_filter("Drawings and pictures", &all).add_filter("Curvexa", &["cvx", "odraw"]).add_filter("Drawings", &curvexa_io::LOADABLE).add_filter("Pictures", &PICTURES).pick_file();
            if let Some(p) = pick {
                self.open_path_bg(p);
            }
        }
    }

    /// File > Import: CorelDRAW objects or a PNG image, placed on the active layer of this page.
    /// Makes the selection a vector pattern tile (its bounding box is the cell).
    pub fn create_pattern(&mut self) {
        let Some(b) = self.engine.doc.bbox_of(&self.sel) else {
            self.status = "Select the objects to make a pattern from".into();
            return;
        };
        let to_cell = Affine::translate(-b.origin().to_vec2());
        let shapes = self
            .sel
            .iter()
            .filter_map(|&id| self.engine.doc.find(id))
            .map(|s| curvexa_core::Shape { transform: to_cell * s.transform, ..s.clone() })
            .collect();
        let tile = curvexa_core::pattern::Tile::Vector { shapes, cell: [b.width().max(0.01), b.height().max(0.01)] };
        let pattern = curvexa_core::pattern::Pattern::new(tile, b.width().max(0.01), b.height().max(0.01));
        self.apply(Command::AddPattern { pattern });
        self.status = format!("Vector pattern {} made and kept in the document: pick it under Fill > Pattern", self.engine.doc.patterns.len());
    }

    /// Mesh fill controls: grid size, and the picked node's colour and transparency.
    fn mesh_props(&mut self, ui: &mut egui::Ui, m: &mut curvexa_core::mesh::Mesh, id: ShapeId) {
        let (mut rows, mut cols) = (m.rows, m.cols);
        ui.add(DragValue::new(&mut rows).range(1..=20)).on_hover_text("Rows");
        ui.add(DragValue::new(&mut cols).range(1..=20)).on_hover_text("Columns");
        if (rows, cols) != (m.rows, m.cols) {
            *m = m.regrid(rows, cols);
            self.mesh_node = None;
        }
        if let Some(node) = self.mesh_node.filter(|n| n.0 == id).and_then(|n| m.nodes.get_mut(n.1)) {
            ui.label("Node");
            if let Some(n) = rgb_edit(ui, node.color) {
                node.color = n;
            }
            let mut t = ((1.0 - node.alpha) * 100.0).round();
            if ui.add(DragValue::new(&mut t).range(0.0..=100.0).suffix("%")).on_hover_text("Node transparency").changed() {
                node.alpha = 1.0 - t / 100.0;
            }
        }
    }

    /// Colours the picked mesh node (palette click); false if none is picked.
    fn color_mesh_node(&mut self, col: Color) -> bool {
        let Some((id, i)) = self.mesh_node.filter(|_| self.tool == Tool::Shape) else { return false };
        let Some(Fill::Mesh(m)) = self.engine.doc.find(id).map(|s| &s.fill) else { return false };
        let mut m = m.clone();
        let Some(node) = m.nodes.get_mut(i) else { return false };
        node.color = col;
        self.apply(Command::SetFill { id, fill: Fill::Mesh(m) });
        true
    }

    /// Pattern fill controls: the tile (built-in two-colour patterns, vector
    /// patterns made here, or a PNG), its colours, size and angle.
    fn pattern_props(&mut self, ui: &mut egui::Ui, p: &mut curvexa_core::pattern::Pattern) {
        use curvexa_core::pattern::{PRESETS, Tile, preset};
        let shown = match &p.tile {
            Tile::TwoColor { rows, .. } => PRESETS.iter().find(|n| preset(n) == *rows).map_or("Two-colour".to_string(), |n| n.to_string()),
            Tile::Vector { .. } => curvexa_core::postscript::name_of(&p.tile).map_or("Vector pattern".to_string(), |n| format!("{n} (PostScript)")),
            Tile::Bitmap { .. } => "Bitmap pattern".into(),
        };
        ComboBox::from_id_salt("pattern_tile").selected_text(shown).width(110.0).show_ui(ui, |ui| {
            for name in PRESETS {
                if ui.selectable_label(false, name).clicked() {
                    let (fore, back) = match &p.tile {
                        Tile::TwoColor { fore, back, .. } => (*fore, *back),
                        _ => (Color::BLACK, Some(Color::cmyk(0.0, 0.0, 0.0, 0.0))),
                    };
                    p.tile = Tile::TwoColor { rows: preset(name), fore, back };
                }
            }
            ui.separator();
            ui.weak("PostScript fills");
            for name in curvexa_core::postscript::NAMES {
                if ui.selectable_label(false, name).clicked() {
                    let (ink, paper) = match &p.tile {
                        Tile::TwoColor { fore, back, .. } => (*fore, *back),
                        _ => (Color::BLACK, Some(Color::cmyk(0.0, 0.0, 0.0, 0.0))),
                    };
                    p.tile = curvexa_core::postscript::tile(name, ink, paper, 3.0);
                    p.h = p.w * curvexa_core::postscript::cell_height(name) / 100.0;
                }
            }
            ui.separator();
            for (i, made) in self.engine.doc.patterns.iter().enumerate() {
                if ui.selectable_label(false, format!("Vector pattern {}", i + 1)).clicked() {
                    *p = made.clone();
                }
            }
            // A bitmap tile from any image file, or one of CorelDRAW's own textures when it is installed.
            let mut pick: Option<PathBuf> = None;
            if ui.selectable_label(false, "Bitmap from file...").clicked() {
                pick = rfd::FileDialog::new().add_filter("Images", &PICTURES).pick_file();
            }
            let textures = crate::bitmaps_ui::corel_files("Textures", &["tif", "tiff", "bmp", "jpg"]);
            if !textures.is_empty() {
                ui.menu_button("Installed textures", |ui| {
                    for t in textures {
                        if ui.button(t.file_stem().unwrap_or_default().to_string_lossy()).clicked() {
                            pick = Some(t);
                        }
                    }
                });
            }
            if let Some(f) = pick {
                match std::fs::read(&f).map_err(|e| e.to_string()).and_then(picture_tile) {
                    Ok(made) => (p.w, p.h, p.tile) = (made.w, made.h, made.tile),
                    Err(e) => self.status = format!("Could not read {}: {e}", f.display()),
                }
            }
        });
        if let Tile::TwoColor { fore, back, .. } = &mut p.tile {
            if let Some(n) = rgb_edit(ui, *fore) {
                *fore = n;
            }
            let mut on = back.is_some();
            if ui.checkbox(&mut on, "Back").on_hover_text("Background colour; off leaves it clear").changed() {
                *back = on.then_some(Color::cmyk(0.0, 0.0, 0.0, 0.0));
            }
            if let Some(b) = back {
                if let Some(n) = rgb_edit(ui, *b) {
                    *b = n;
                }
            }
        }
        let (mut w, mut h) = (p.w / MM, p.h / MM);
        ui.add(DragValue::new(&mut w).range(0.1..=1000.0).speed(0.1).suffix(" mm")).on_hover_text("Tile width");
        ui.add(DragValue::new(&mut h).range(0.1..=1000.0).speed(0.1).suffix(" mm")).on_hover_text("Tile height");
        (p.w, p.h) = (w * MM, h * MM);
        ui.add(DragValue::new(&mut p.angle).range(-360.0..=360.0).suffix("°")).on_hover_text("Tile angle");
        let mut pct = (p.offset * 100.0).round();
        if ui.add(DragValue::new(&mut pct).range(0.0..=100.0).suffix("%")).on_hover_text("Row or column offset, share of a tile").changed() {
            p.offset = pct / 100.0;
        }
        ui.checkbox(&mut p.shift_columns, "Columns").on_hover_text("Offset the columns instead of the rows");
        ui.checkbox(&mut p.mirror_x, "Mirror ↔").on_hover_text("Flip every second column");
        ui.checkbox(&mut p.mirror_y, "Mirror ↕").on_hover_text("Flip every second row");
    }

    /// File > Revert: the saved file again, after asking.
    fn revert(&mut self) {
        let Some(p) = self.path.clone() else { return };
        if self.confirm_discard() {
            self.open_path_bg(p);
        }
    }

    fn save(&mut self, save_as: bool) {
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => match rfd::FileDialog::new().add_filter("Curvexa", &["cvx"]).set_file_name(format!("{}.cvx", self.export_name())).save_file() {
                Some(p) => match with_ending(p, &["cvx", "odraw"], "cvx") {
                    Ok(p) => p,
                    Err(e) => return self.status = e,
                },
                None => return,
            },
        };
        match files_ui::replace_file(&path, &curvexa_io::save_cvx(&self.engine.doc)) {
            Ok(()) => {
                self.saved = self.engine.rev();
                files_ui::clear_backup();
                self.status = format!("Saved {}", path.display());
                files_ui::remember(&path);
                self.path = Some(path);
            }
            Err(e) => self.status = format!("Save failed: {e}"),
        }
    }

    /// The drawing's name for exported files ("Untitled" before it is saved).
    fn export_name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".into(), |s| s.to_string_lossy().into_owned())
    }

    fn delete_selection(&mut self) {
        if !self.sel.is_empty() {
            let cmd = self.each(|id| Command::DeleteShape { id });
            self.apply(cmd);
            self.sel.clear();
        }
    }

    /// The selected objects again, moved by `by`. During a drag: as they have been dragged.
    fn copies(&self, by: Affine) -> Command {
        let one = |&id: &ShapeId| {
            let (page, layer) = self.locate(id)?;
            let mut shape = self.engine.doc.find(id)?.clone();
            shape.transform = by * shape.transform;
            Some(Command::AddShape { page, layer, shape })
        };
        Command::Batch(self.sel.iter().filter_map(one).collect())
    }

    fn duplicate(&mut self) {
        self.sel = self.apply(self.copies(Affine::translate((self.duplicate_offset, self.duplicate_offset))));
    }

    /// Leaves a copy of the selection where it is; a drag goes on from there.
    fn drop_copy(&mut self) {
        let (copies, dragging) = (self.copies(Affine::IDENTITY), self.engine.previewing());
        self.engine.cancel();
        let ids = self.apply(copies);
        if !dragging && !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// The end of a drag with the right button pressed in it: the original back, a copy here.
    pub fn end_as_copy(&mut self) {
        let copies = self.copies(Affine::IDENTITY);
        self.engine.cancel();
        let ids = self.apply(copies);
        if !ids.is_empty() {
            self.sel = ids;
        }
    }

    /// Whether an open list, menu or dialog, or a field, has the keys.
    pub fn keys_taken(&self, ctx: &egui::Context) -> bool {
        self.in_field || ctx.egui_wants_keyboard_input() || self.fill_dialog_open() || self.export.open || self.welcome.asking() || egui::Popup::is_any_open(ctx)
    }

    /// What the toolkit would take before the canvas sees it: Tab, which would go to some button
    /// and leave every shortcut dead, and the right button during a drag, which would end it.
    fn canvas_events(&mut self, ctx: &egui::Context, events: &mut Vec<egui::Event>) {
        self.in_field = ctx.egui_wants_keyboard_input();
        let dragging = !matches!(self.drag, Drag::None) && ctx.input(|i| i.pointer.primary_down());
        let free = !dragging && !self.keys_taken(ctx);
        events.retain_mut(|e| match e {
            egui::Event::PointerButton { button: egui::PointerButton::Secondary, pressed: true, .. } if dragging => {
                self.right_kept = true;
                if self.drag.moves() {
                    self.leave_original = !self.leave_original;
                    self.status = if self.leave_original { "The original stays: let go to make a copy here".into() } else { String::new() };
                }
                false
            }
            egui::Event::PointerButton { button: egui::PointerButton::Secondary, pressed: false, .. } => !std::mem::take(&mut self.right_kept),
            egui::Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if free && !modifiers.command && !modifiers.alt => {
                if self.text_edit.is_none() {
                    // (With nothing to select it goes through the menus and fields.)
                    return !self.select_next(modifiers.shift);
                }
                *e = egui::Event::Text(if modifiers.shift { "" } else { "\t" }.into());
                true
            }
            egui::Event::Key { key: key @ Key::Enter, pressed: true, modifiers, .. } if free && modifiers.command && self.text_edit.is_none() => {
                (*key, *modifiers) = (Key::Tab, Modifiers::NONE);
                true
            }
            _ => true,
        });
    }

    /// Tab: the object under the one selected (`up`: over it), round and round; false if there is none.
    fn select_next(&mut self, up: bool) -> bool {
        let all = self.engine.doc.pages[self.page].inside(kurbo::Rect::new(-1e9, -1e9, 1e9, 1e9));
        let Some(last) = all.len().checked_sub(1) else { return false };
        let now = self.sel.first().and_then(|id| all.iter().position(|a| a == id));
        let to = match (now, up) {
            (None, true) => 0,
            (None, false) => last,
            (Some(i), true) => if i == last { 0 } else { i + 1 },
            (Some(i), false) => i.checked_sub(1).unwrap_or(last),
        };
        (self.sel, self.rotate_mode) = (vec![all[to]], false);
        true
    }

    fn to_curves(&mut self) {
        let cmd = Command::Batch(
            self.sel
                .iter()
                .filter_map(|&id| self.engine.doc.find(id))
                .filter(|s| matches!(s.geometry, Geometry::Rect { .. } | Geometry::Ellipse { .. } | Geometry::Pie { .. } | Geometry::Polygon { .. } | Geometry::Text { .. }))
                .map(|s| Command::SetGeometry { id: s.id, geometry: Geometry::Path(s.geometry.to_local_path()) })
                .collect(),
        );
        self.apply(cmd);
    }

    fn arrange(&mut self, to_front: bool) {
        let cmd = self.each(|id| Command::Arrange { id, to_front });
        self.apply(cmd);
    }

    /// Transform the selection about its centre.
    fn transform_sel(&mut self, f: impl Fn(kurbo::Point) -> Affine) {
        if let Some(b) = self.engine.doc.bbox_of(&self.sel) {
            let by = f(b.center());
            let cmd = self.each(|id| Command::Transform { id, by });
            self.apply(cmd);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // An open list, menu or dialog has the keys: Escape shuts it and leaves the selection alone.
        if self.keys_taken(ctx) {
            return;
        }
        self.clip_keys(ctx);
        let cmd = Modifiers::COMMAND;
        let pressed = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        self.run_keymap(ctx);
        // CorelDRAW's single-key align shortcuts, and with Shift to distribute, only with a selection.
        if !self.sel.is_empty() {
            for (key, across, at) in [
                (Key::L, true, Some(0.0)),
                (Key::E, true, Some(0.5)),
                (Key::R, true, Some(1.0)),
                (Key::P, true, None),
                (Key::T, false, Some(0.0)),
                (Key::C, false, Some(0.5)),
                (Key::B, false, Some(1.0)),
                (Key::A, false, None),
            ] {
                if pressed(Modifiers::SHIFT, key) {
                    self.distribute(across, at);
                }
            }
            for (key, how) in [
                (Key::L, Align::Left),
                (Key::R, Align::Right),
                (Key::T, Align::Top),
                (Key::B, Align::Bottom),
                (Key::E, Align::CentreX),
                (Key::C, Align::CentreY),
                (Key::P, Align::Page),
            ] {
                if pressed(Modifiers::NONE, key) {
                    self.align(how);
                }
            }
        }
        if pressed(cmd, Key::J) {
            self.options_open = true;
        }
        if pressed(cmd, Key::A) {
            // With the Shape tool on selected curves: all their nodes, as in CorelDRAW.
            if self.tool == Tool::Shape && !self.sel.is_empty() {
                self.select_all_nodes();
            } else {
                self.sel = self.engine.doc.pages[self.page].inside(kurbo::Rect::new(-1e9, -1e9, 1e9, 1e9));
            }
        }
        // The number pad's plus leaves a copy in place (held down: one only).
        let plus = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Plus, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none());
        if self.text_edit.is_none() && !self.sel.is_empty() && ctx.input(|i| i.events.iter().any(plus)) && (self.drag.moves() || matches!(self.drag, Drag::None)) {
            self.drop_copy();
        }
        // Space: to the Pick tool, and back to the tool before (CorelDRAW's habit); in a drag, a copy.
        // With Ctrl also while typing.
        if pressed(cmd, Key::Space) || self.text_edit.is_none() && pressed(Modifiers::NONE, Key::Space) {
            if self.drag.moves() {
                self.drop_copy();
            } else if self.tool == Tool::Pick {
                if let Some(t) = self.prev_tool.take() {
                    self.set_tool(t);
                }
            } else {
                self.prev_tool = Some(self.tool);
                self.set_tool(Tool::Pick);
            }
        }
        // Delete, or Backspace (the delete key on Mac keyboards).
        if (pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace)) && !self.delete_nodes() {
            self.delete_selection();
        }
        for (key, what) in [(Key::Home, 0u8), (Key::End, 1), (Key::PageUp, 2), (Key::PageDown, 3)] {
            if !self.sel.is_empty() && pressed(cmd, key) {
                self.reorder(what);
            }
        }
        if pressed(Modifiers::SHIFT, Key::PageUp) {
            self.arrange(true);
        }
        if pressed(Modifiers::SHIFT, Key::PageDown) {
            self.arrange(false);
        }
        // Selection groups: Ctrl+1..9 keeps the selection, Alt+1..9 brings it back.
        for (n, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9].into_iter().enumerate() {
            if pressed(cmd, key) && !self.sel.is_empty() {
                self.edit.sel_groups[n] = self.sel.clone();
                self.status = format!("Selection group {} saved: Alt+{} selects it", n + 1, n + 1);
            }
            if pressed(Modifiers::ALT, key) {
                let found: Vec<_> = self.edit.sel_groups[n].iter().copied().filter(|&id| self.engine.doc.find(id).is_some()).collect();
                if !found.is_empty() {
                    self.sel = found;
                }
            }
        }
        for (key, dx, dy) in [(Key::ArrowLeft, -1.0, 0.0), (Key::ArrowRight, 1.0, 0.0), (Key::ArrowUp, 0.0, -1.0), (Key::ArrowDown, 0.0, 1.0)] {
            if pressed(Modifiers::ALT, key) {
                self.pan -= egui::vec2(dx as f32, dy as f32) * 60.0;
            }
            let nudge = self.nudge;
            for (m, step) in [(cmd, nudge / 10.0), (Modifiers::SHIFT, nudge * 10.0), (Modifiers::NONE, nudge)] {
                if pressed(m, key) && !self.sel.is_empty() {
                    let by = Affine::translate((dx * step, dy * step));
                    let c = self.each(|id| Command::Transform { id, by });
                    self.apply(c);
                }
            }
        }
        if pressed(Modifiers::NONE, Key::Enter) {
            self.finish_pen(false);
        }
        if !self.files.welcome && pressed(Modifiers::NONE, Key::Escape) {
            if self.edit.copy_from.is_some() || self.edit.three.is_some() || self.shaping.copy_effect {
                (self.edit.copy_from, self.edit.three, self.shaping.copy_effect) = (None, None, false);
                self.status.clear();
            } else if self.engine.previewing() {
                self.engine.cancel();
                self.drag = Drag::None;
            } else if !self.pen.is_empty() {
                self.finish_pen(false);
            } else {
                self.sel.clear();
            }
        }
    }

    pub fn set_tool(&mut self, tool: Tool) {
        use curvexa_core::technical::{DimKind, Route};
        use edit_ui::Props;
        self.finish_pen(false);
        self.end_text_edit();
        // CorelDRAW's separate toolbox tools that are one tool with a setting here.
        if let Some(b) = Tool::BRUSHES.iter().find(|b| b.0 == tool) {
            self.shaping.brush = b.1;
        }
        if let Some(i) = Tool::FAMILIES.iter().position(|&f| f == tool) {
            (self.shapes.family, self.shapes.shape) = (i, 0);
        }
        let dim = |k, segment, hv| (k, segment, hv);
        match tool {
            Tool::ArtMedia | Tool::Freehand => self.shaping.art = tool == Tool::ArtMedia,
            Tool::DimParallel => (self.tech.dim_kind, self.tech.segment, self.tech.hv) = dim(DimKind::Parallel, false, false),
            Tool::DimHV => (self.tech.dim_kind, self.tech.segment, self.tech.hv) = dim(DimKind::Horizontal, false, true),
            Tool::DimAngular => (self.tech.dim_kind, self.tech.segment, self.tech.hv) = dim(DimKind::Angular, false, false),
            Tool::DimSegment => (self.tech.dim_kind, self.tech.segment, self.tech.hv) = dim(DimKind::Parallel, true, false),
            Tool::Callout3 => (self.tech.dim_kind, self.tech.segment, self.tech.hv) = dim(DimKind::Callout, false, false),
            Tool::ConnStraight => self.tech.route = Route::Straight,
            Tool::ConnRight => self.tech.route = Route::RightAngle,
            Tool::ConnRounded => self.tech.route = Route::Rounded(8.0),
            Tool::ColorEyedropper => self.edit.dropper_props = Props::COLOUR,
            Tool::Eyedropper if self.edit.dropper_props == Props::COLOUR => self.edit.dropper_props = Props::ALL,
            _ => {}
        }
        self.tech.anchors = tool == Tool::AnchorEdit;
        self.tool = tool.base();
    }

    /// The toolbox entry that stands for the tool in use with its present setting.
    pub fn shown_tool(&self) -> Tool {
        use curvexa_core::technical::{DimKind, Route};
        match self.tool {
            Tool::Shape if self.tech.anchors => Tool::AnchorEdit,
            Tool::ShapeBrush => Tool::BRUSHES.iter().find(|b| b.1 == self.shaping.brush).map_or(self.tool, |b| b.0),
            Tool::PerfectShape => Tool::FAMILIES.get(self.shapes.family).copied().unwrap_or(self.tool),
            Tool::Freehand if self.shaping.art => Tool::ArtMedia,
            Tool::Dimension if self.tech.segment => Tool::DimSegment,
            Tool::Dimension if self.tech.hv => Tool::DimHV,
            Tool::Dimension => match self.tech.dim_kind {
                DimKind::Parallel => Tool::DimParallel,
                DimKind::Angular => Tool::DimAngular,
                DimKind::Callout => Tool::Callout3,
                _ => Tool::Dimension,
            },
            Tool::Connector => match self.tech.route {
                Route::Straight => Tool::ConnStraight,
                Route::RightAngle => Tool::ConnRight,
                Route::Rounded(_) => Tool::ConnRounded,
            },
            Tool::Eyedropper if self.edit.dropper_props == edit_ui::Props::COLOUR => Tool::ColorEyedropper,
            t => t,
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| tall(ui, |ui| {
                if ui.button(&*crate::ui_style::keys("New...     Ctrl+N")).clicked() {
                    self.new_document();
                }
                if ui.button(&*crate::ui_style::keys("Open...    Ctrl+O")).clicked() {
                    self.open_dialog();
                }
                self.recent_menu(ui);
                if ui.button(&*crate::ui_style::keys("Save       Ctrl+S")).clicked() {
                    self.save(false);
                }
                if ui.button(ui_style::keys("Save As... Ctrl+Shift+S")).clicked() {
                    self.save(true);
                }
                if ui.add_enabled(self.path.is_some() && self.dirty(), egui::Button::new("Revert")).on_hover_text("Back to the drawing as last saved (unsaved changes are lost)").clicked() {
                    self.revert();
                }
                ui.separator();
                if ui.button(&*crate::ui_style::keys("Import...  Ctrl+I")).clicked() {
                    self.import_dialog();
                }
                if ui.button(&*crate::ui_style::keys("Export...  Ctrl+E")).on_hover_text("PDF, JPEG, PNG, TIFF, SVG, EPS, CDR and more: the selected objects, this page or all pages, with quality settings and a preview").clicked() {
                    self.export_any();
                }
                ui.menu_button("Export As", |ui| {
                    self.export_as_menu(ui);
                    ui.separator();
                    if ui.button("For Office (transparent PNG)...").on_hover_text("A 300 dpi PNG with a clear background (the selection, or the page), as Word and PowerPoint place it best").clicked() {
                        self.export_for_office();
                    }
                    if ui.button("Web Rollover...").on_hover_text("Select the button's normal, pointer-over and pressed looks first").clicked() {
                        self.export_rollover();
                    }
                });
                ui.menu_button("Send To", |ui| {
                    for (label, folder) in [("Desktop (as PDF)", "Desktop"), ("Documents (as PDF)", "Documents")] {
                        if ui.button(label).clicked() {
                            self.send_to(folder);
                        }
                    }
                });
                ui.separator();
                if ui.button("Export for Print (PDF/X-4)...").on_hover_text("Bleed, printer marks, overprint and a press profile, after a preflight check").clicked() {
                    self.press = Some(press_ui::PressDialog::new());
                }
                ui.menu_button("Print and Prepress", |ui| self.file_menu_prepress(ui));
                ui.separator();
                self.files_menu(ui);
                ui.separator();
                if ui.button("Exit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }));
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(self.engine.can_undo(), egui::Button::new(&*crate::ui_style::keys("Undo      Ctrl+Z"))).clicked() {
                    self.undo();
                }
                if ui.add_enabled(self.engine.can_redo(), egui::Button::new(&*crate::ui_style::keys("Redo      Ctrl+Y"))).clicked() {
                    self.redo();
                }
                ui.separator();
                if ui.button(&*crate::ui_style::keys("Cut       Ctrl+X")).clicked() {
                    self.copy();
                    self.delete_selection();
                }
                if ui.button(&*crate::ui_style::keys("Copy      Ctrl+C")).clicked() {
                    self.copy();
                }
                if ui.button(&*crate::ui_style::keys("Paste     Ctrl+V")).clicked() {
                    self.paste_from_menu(ui.ctx());
                }
                if ui.button(&*crate::ui_style::keys("Duplicate Ctrl+D")).clicked() {
                    self.duplicate();
                }
                if ui.button("Delete    Del").clicked() {
                    self.delete_selection();
                }
                self.clone_menu(ui);
                ui.separator();
                self.edit_menu_more(ui);
            });
            ui.menu_button("View", |ui| tall(ui, |ui| {
                if ui.button("Page Sorter").on_hover_text("All pages as thumbnails: go to, reorder or delete pages").clicked() {
                    self.sorter.open = true;
                    ui.close();
                }
                if ui.button(&*crate::ui_style::keys("Zoom In          Ctrl++")).clicked() {
                    self.zoom_centre(1.25);
                }
                if ui.button(&*crate::ui_style::keys("Zoom Out         Ctrl+-")).clicked() {
                    self.zoom_centre(0.8);
                }
                if ui.button(&*crate::ui_style::keys("Actual Size       Ctrl+0")).clicked() {
                    self.zoom_centre(crate::canvas::ACTUAL_ZOOM / self.zoom);
                }
                if ui.button("Zoom to Page      Shift+F4").clicked() {
                    self.fit = true;
                }
                if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Zoom to Selection  Shift+F2")).clicked() {
                    self.zoom_to_selection();
                }
                if ui.button("Zoom to All Objects  F4").clicked() {
                    self.zoom_to_all();
                }
                self.view_menu_prepress(ui);
                ui.separator();
                ui.checkbox(&mut self.snap_grid, "Show and snap to grid");
                ui.horizontal(|ui| {
                    ui.label("    Grid spacing");
                    ui.add(DragValue::new(&mut self.grid_mm).range(0.5..=100.0).suffix(" mm"));
                });
                ui.checkbox(&mut self.iso_grid, "    Isometric grid").on_hover_text("Vertical lines and lines at 30°, for isometric drawings; snapping follows it");
                ui.menu_button("Perspective Grid", |ui| {
                    let page = &self.engine.doc.pages[self.page];
                    let (w, h) = (page.width, page.height);
                    if ui.selectable_label(self.persp.is_none(), "Off").clicked() {
                        self.persp = None;
                    }
                    if ui.selectable_label(self.persp.as_ref().is_some_and(|v| v.len() == 1), "1-point").clicked() {
                        self.persp = Some(vec![kurbo::Point::new(w / 2.0, h * 0.4)]);
                    }
                    if ui.selectable_label(self.persp.as_ref().is_some_and(|v| v.len() == 2), "2-point").clicked() {
                        self.persp = Some(vec![kurbo::Point::new(-w * 0.25, h * 0.4), kurbo::Point::new(w * 1.25, h * 0.4)]);
                    }
                    ui.weak("Drag a vanishing point with the Pick tool.");
                });
                ui.checkbox(&mut self.snap_guides, "Snap to guides and page");
                ui.checkbox(&mut self.snap_objects, "Snap to objects    Alt+Z");
                ui.separator();
                self.view_menu_more(ui);
                ui.separator();
                ui.checkbox(&mut self.edit.smart_guides, "Smart guides").on_hover_text("While moving, edges and centres line up with other objects', shown by magenta lines");
                ui.menu_button("Guidelines", |ui| {
                    let p = &self.engine.doc.pages[self.page];
                    let (w, h, old) = (p.width, p.height, p.guides.clone());
                    let v = |pos: f64| curvexa_core::Guide { vertical: true, pos, ..Default::default() };
                    let hz = |pos: f64| curvexa_core::Guide { vertical: false, pos, ..Default::default() };
                    if ui.button("Guidelines Setup...").on_hover_text("Each guideline's position, angle, lock and colour").clicked() {
                        self.view.guides_window = true;
                    }
                    ui.separator();
                    let presets: [(&str, Vec<curvexa_core::Guide>); 5] = [
                        ("One Inch Margins", vec![v(72.0), v(w - 72.0), hz(72.0), hz(h - 72.0)]),
                        ("Page Borders", vec![v(0.0), v(w), hz(0.0), hz(h)]),
                        ("Bleed Area", { let b = self.engine.doc.bleed; vec![v(-b), v(w + b), hz(-b), hz(h + b)] }),
                        ("Three Columns", vec![v(w / 3.0), v(w * 2.0 / 3.0)]),
                        ("Basic Grid (one inch)", (1..).map(|i| i as f64 * 72.0).take_while(|x| *x < w).map(v).chain((1..).map(|i| i as f64 * 72.0).take_while(|y| *y < h).map(hz)).collect()),
                    ];
                    for (name, add) in presets {
                        if ui.button(name).clicked() {
                            let guides = old.iter().copied().chain(add.into_iter().filter(|g| !old.contains(g))).collect();
                            self.apply(Command::SetGuides { page: self.page, guides });
                        }
                    }
                    ui.separator();
                    if ui.add_enabled(!old.is_empty(), egui::Button::new("Clear All Guidelines")).clicked() {
                        self.apply(Command::SetGuides { page: self.page, guides: vec![] });
                    }
                });
                ui.label("Drag from a ruler to add a guide; drag it back to remove it.");
            }));
            ui.menu_button("Object", |ui| tall(ui, |ui| {
                if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Edit Fill...        F11")).on_hover_text("Every fill type, colour model and palette (also a double-click on the fill box of the status bar)").clicked() {
                    self.open_fill_dialog();
                }
                if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Outline Pen...      F12")).on_hover_text("Colour, width, style, corners, caps and arrowheads of the outline").clicked() {
                    self.open_pen_dialog();
                }
                ui.separator();
                if ui.button(&*crate::ui_style::keys("Group               Ctrl+G")).clicked() {
                    self.group();
                }
                if ui.button(&*crate::ui_style::keys("Ungroup             Ctrl+U")).clicked() {
                    self.ungroup();
                }
                if ui.button("Ungroup All").on_hover_text("Ungroups the selection and every group inside it").clicked() {
                    self.ungroup_all();
                }
                if ui.button(&*crate::ui_style::keys("Combine             Ctrl+L")).clicked() {
                    self.combine();
                }
                if ui.button(&*crate::ui_style::keys("Break Apart         Ctrl+K")).clicked() {
                    self.break_apart();
                }
                ui.menu_button("Cutting", |ui| self.cutting_menu(ui));
                ui.menu_button("PowerClip", |ui| {
                    if ui.button("Place Inside Frame").on_hover_text("Select the contents, then the frame last").clicked() {
                        self.place_inside();
                    }
                    if ui.button("Extract Contents").clicked() {
                        self.extract_contents();
                    }
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Create Empty PowerClip Frame")).on_hover_text("The selected objects become frames with nothing inside yet; Place Inside Frame fills them").clicked() {
                        let doc = &self.engine.doc;
                        let cmds = self.sel.iter().filter(|&&id| !matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Clip { .. }) | None)).map(|&frame| Command::PlaceInside { frame, contents: vec![] }).collect();
                        self.apply(Command::Batch(cmds));
                    }
                    let clips: Vec<ShapeId> = self.sel.iter().copied().filter(|&id| matches!(self.engine.doc.find(id).map(|s| &s.geometry), Some(Geometry::Clip { .. }))).collect();
                    let mut locked = !clips.iter().any(|id| self.engine.doc.loose_clips.contains(id));
                    if ui.add_enabled(!clips.is_empty(), egui::Checkbox::new(&mut locked, "Lock Contents to PowerClip")).on_hover_text("On: the contents move, turn and scale with the frame. Off: the frame moves and the contents stay where they are").changed() {
                        self.apply(Command::Batch(clips.iter().map(|&id| Command::SetClipLock { id, locked }).collect()));
                    }
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Copy PowerClip From...")).on_hover_text("Then click a PowerClip: the selected objects become frames holding copies of its contents").clicked() {
                        self.extras.copy_clip = true;
                        self.status = "Click the PowerClip whose contents the selection should get".into();
                    }
                    match self.extras.clip_edit.clone() {
                        None => {
                            let one_clip = matches!(self.sel[..], [id] if matches!(self.engine.doc.find(id).map(|s| &s.geometry), Some(Geometry::Clip { .. })));
                            if ui.add_enabled(one_clip, egui::Button::new("Edit PowerClip")).on_hover_text("The contents come out to be edited; Finish Editing puts them back in the frame").clicked() {
                                let frame = self.sel[0];
                                let contents = self.apply(Command::ExtractContents { id: frame });
                                if !contents.is_empty() {
                                    self.sel = contents.clone();
                                    self.extras.clip_edit = Some((frame, contents));
                                    self.status = "Editing PowerClip contents: Object > PowerClip > Finish Editing PowerClip puts them back".into();
                                }
                            }
                        }
                        Some((frame, contents)) => {
                            if ui.button("Finish Editing PowerClip").clicked() {
                                let doc = &self.engine.doc;
                                let still: Vec<ShapeId> = contents.into_iter().filter(|&id| doc.find(id).is_some()).collect();
                                self.extras.clip_edit = None;
                                if doc.find(frame).is_none() {
                                    self.status = "The PowerClip frame was deleted; its contents stay as they are".into();
                                } else if still.is_empty() {
                                    self.status = "All the contents were deleted; the frame stays empty".into();
                                } else {
                                    self.apply(Command::PlaceInside { frame, contents: still });
                                    self.sel = vec![frame];
                                }
                            }
                        }
                    }
                    ui.separator();
                    for (label, how) in [("Centre Contents", curvexa_core::shaping::ClipFit::Center), ("Fit Contents Proportionally", curvexa_core::shaping::ClipFit::Fit), ("Fill Frame Proportionally", curvexa_core::shaping::ClipFit::Fill), ("Stretch Contents to Fill Frame", curvexa_core::shaping::ClipFit::Stretch)] {
                        if ui.button(label).clicked() {
                            let doc = &self.engine.doc;
                            let cmds: Vec<Command> = self.sel.iter().filter_map(|&id| Some(Command::SetGeometry { id, geometry: curvexa_core::shaping::fit_clip(&doc.find(id)?.geometry, how)? })).collect();
                            if cmds.is_empty() {
                                self.status = "Select a PowerClip".into();
                            }
                            self.apply(Command::Batch(cmds));
                        }
                    }
                });
                if ui.button("Create Pattern from Selection").on_hover_text("The selected objects become a vector pattern tile for pattern fills").clicked() {
                    self.create_pattern();
                }
                ui.menu_button("Shaping", |ui| {
                    ui.label("The last selected object is the target.");
                    for (label, op) in [("Weld", "weld"), ("Trim", "trim"), ("Intersect", "intersect")] {
                        if ui.button(label).clicked() {
                            self.shaping(op);
                        }
                    }
                    ui.separator();
                    self.shaping_more(ui);
                });
                ui.menu_button("Align and Distribute", |ui| {
                    for (label, how) in [
                        ("Align Left         L", Align::Left),
                        ("Align Right        R", Align::Right),
                        ("Align Top          T", Align::Top),
                        ("Align Bottom       B", Align::Bottom),
                        ("Centres Horizontal E", Align::CentreX),
                        ("Centres Vertical   C", Align::CentreY),
                        ("Centre to Page     P", Align::Page),
                    ] {
                        if ui.button(label).clicked() {
                            self.align(how);
                        }
                    }
                    ui.checkbox(&mut self.edit.align_page, "Align to Page Edges").on_hover_text("Left, right, top, bottom and centres line up with the page, not the last selected object");
                    ui.separator();
                    for (i, (label, tip)) in [
                        ("Distribute Left     Shift+L", "Left edges the same distance apart, between the outermost two objects"),
                        ("Distribute Centres Across     Shift+E", "Centres the same distance apart from left to right"),
                        ("Distribute Right     Shift+R", "Right edges the same distance apart"),
                        ("Distribute Gaps Across     Shift+P", "The gaps between the objects made equal from left to right"),
                        ("Distribute Top     Shift+T", "Top edges the same distance apart"),
                        ("Distribute Centres Down     Shift+C", "Centres the same distance apart from top to bottom"),
                        ("Distribute Bottom     Shift+B", "Bottom edges the same distance apart"),
                        ("Distribute Gaps Down     Shift+A", "The gaps between the objects made equal from top to bottom"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if ui.button(label).on_hover_text(tip).clicked() {
                            self.distribute(i < 4, [Some(0.0), Some(0.5), Some(1.0), None][i % 4]);
                        }
                    }
                });
                ui.separator();
                if ui.button("Convert Colours to CMYK").on_hover_text("RGB colours of the selection (or the whole document) to the press profile's CMYK").clicked() {
                    self.convert_to_cmyk();
                }
                if ui.button("Convert Spot Colours to Process").on_hover_text("Spot inks of the selection (or the whole document) become their CMYK stand-ins").clicked() {
                    self.spot_to_process();
                }
                // Overprint Bitmap: the selected bitmaps print over what is beneath (PDF and separations).
                let images: Vec<(ShapeId, bool)> = self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).filter(|s| matches!(s.geometry, Geometry::Image { .. })).map(|s| (s.id, s.overprint_fill)).collect();
                let mut on = !images.is_empty() && images.iter().all(|i| i.1);
                if ui.add_enabled(!images.is_empty(), egui::Checkbox::new(&mut on, "Overprint Bitmap")).on_hover_text("The selected bitmaps print over what is beneath instead of knocking it out").changed() {
                    let cmds = images.iter().map(|&(id, _)| Command::SetOverprint { id, fill: on, line: false }).collect();
                    self.apply(Command::Batch(cmds));
                }
                if ui.button(&*crate::ui_style::keys("Convert to Curves   Ctrl+Q")).clicked() {
                    self.to_curves();
                }
                if ui.button("Convert All to Curves").on_hover_text("Every rectangle, ellipse, polygon and text in the document, inside groups and PowerClips too").clicked() {
                    let cmds: Vec<Command> = self.engine.doc.pages.iter().flat_map(|p| &p.layers).flat_map(|l| &l.shapes).filter_map(|s| Some(Command::SetGeometry { id: s.id, geometry: curvexa_core::edit::curves_deep(&s.geometry)? })).collect();
                    let n = cmds.len();
                    self.apply(Command::Batch(cmds));
                    self.status = format!("{n} objects converted to curves");
                }
                self.object_menu_more(ui);
                if ui.button("Transformations...    Alt+F7").on_hover_text("Move, rotate, scale, size or skew by numbers, on the objects or on copies").clicked() {
                    self.shapes.tf = Some(shapes_ui::TfTab::Position);
                }
                if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Clear Transformations")).on_hover_text("Undo every rotation, scaling, mirroring and skew of the object; it stays where it is").clicked() {
                    let doc = &self.engine.doc;
                    let turned = |s: &&curvexa_core::Shape| s.transform.as_coeffs()[..4] != [1.0, 0.0, 0.0, 1.0];
                    let cmds = self.sel.iter().filter_map(|&id| doc.find(id)).filter(turned).map(|s| Command::Transform { id: s.id, by: Affine::translate(s.transform.translation()) * s.transform.inverse() }).collect();
                    self.apply(Command::Batch(cmds));
                }
                ui.menu_button("Order", |ui| self.order_menu(ui));
                self.hide_lock_menu(ui);
                self.object_menu_more2(ui);
                self.object_link_menu(ui);
                self.library_menu(ui);
                if ui.button("To Front of Layer   Shift+PgUp").clicked() {
                    self.arrange(true);
                }
                if ui.button("To Back of Layer    Shift+PgDn").clicked() {
                    self.arrange(false);
                }
            }));
            ui.menu_button("Effects", |ui| {
                if ui.button("Blend").on_hover_text("Select two objects; the one behind is the start").clicked() {
                    self.make_blend();
                }
                if ui.button("Blend Along Path").on_hover_text("Select the blend, then the path last").clicked() {
                    self.blend_along_path();
                }
                if ui.button("Revolve (3D)").on_hover_text("Spins the selected outline round a vertical axis at its left edge into a shaded 3D object").clicked() {
                    self.make_revolve();
                }
                if ui.button("Add Perspective").on_hover_text("Drag the four corners with the Shape tool (F10)").clicked() {
                    self.add_perspective(None);
                }
                if ui.add_enabled(self.persp.is_some(), egui::Button::new("Put on Perspective Plane")).on_hover_text("The selection recedes towards the nearest vanishing point of the perspective grid").clicked() {
                    let vps = self.persp.clone().unwrap_or_default();
                    self.add_perspective(Some(vps));
                }
                ui.menu_button("Symmetry", |ui| {
                    for n in 1..=6u32 {
                        if ui.button(format!("{n} mirror line{}", if n > 1 { "s" } else { "" })).clicked() {
                            self.make_symmetry(n);
                        }
                    }
                    if ui.button("Break Symmetry Apart").clicked() {
                        self.break_symmetry();
                    }
                });
                self.shaping_effects_menu(ui);
                self.bevel_menu(ui);
                ui.menu_button("Presets", |ui| self.presets_menu(ui));
                if ui.button("Break Blend Apart").clicked() {
                    self.break_blend();
                }
                if ui.button("Split Blend").on_hover_text("Two blends that meet at the middle step").clicked() {
                    let doc = &self.engine.doc;
                    let cmds: Vec<Command> = self.sel.iter().filter_map(|&id| match doc.find(id).map(|s| &s.geometry) {
                        Some(Geometry::Blend { steps, .. }) => Some(Command::SplitBlend { id, at: steps.div_ceil(2) }),
                        _ => None,
                    }).collect();
                    if cmds.is_empty() {
                        self.status = "Select a blend".into();
                    } else {
                        let ids = self.apply(Command::Batch(cmds));
                        if !ids.is_empty() {
                            self.sel = ids;
                        }
                    }
                }
                ui.separator();
                use curvexa_core::contour::Direction;
                for (label, dir) in [("Contour Outside", Direction::Outside), ("Contour Inside", Direction::Inside), ("Contour to Centre", Direction::Center)] {
                    if ui.button(label).clicked() {
                        self.make_contour(dir);
                    }
                }
                if ui.button("Break Contour Apart").clicked() {
                    self.break_contour();
                }
                ui.separator();
                if ui.button("Add Envelope").on_hover_text("Then shape it with the Shape tool (F10)").clicked() {
                    self.envelope(true);
                }
                if ui.button("Clear Envelope").clicked() {
                    self.envelope(false);
                }
                ui.separator();
                use curvexa_core::distort::Distortion;
                for d in [
                    Distortion::PushPull { amplitude: 40.0 },
                    Distortion::Zipper { amplitude: 20.0, frequency: 6, smooth: false, random: false, local: false },
                    Distortion::Twister { angle: 180.0 },
                ] {
                    if ui.button(d.name()).clicked() {
                        self.distort(Some(d));
                    }
                }
                if ui.button("Clear Distortion").clicked() {
                    self.distort(None);
                }
                ui.separator();
                if ui.button("Extrude").on_hover_text("Drag the vanishing point (×) with the Shape tool (F10)").clicked() {
                    self.extrude(true);
                }
                if ui.button("Clear Extrude").clicked() {
                    self.extrude(false);
                }
                ui.separator();
                ui.menu_button("Artistic Media", |ui| {
                    use curvexa_core::media::{Media, Profile};
                    if ui.button("Preset Stroke").on_hover_text("Selected curves become tapered brush strokes").clicked() {
                        self.make_media(Media::Preset { width: 4.0 * MM, profile: Profile::Taper });
                    }
                    if ui.button("Calligraphic").on_hover_text("Selected curves drawn with a flat pen nib").clicked() {
                        self.make_media(Media::Calligraphic { width: 4.0 * MM, angle: 45.0 });
                    }
                    if ui.button("Brush").on_hover_text("Select the brush objects, then the curve last").clicked() {
                        self.make_media(Media::Brush { shapes: vec![], width: 8.0 * MM });
                    }
                    if ui.button("Sprayer").on_hover_text("Select the objects to spray, then the curve last").clicked() {
                        self.make_media(Media::Sprayer { shapes: vec![], spacing: 8.0 * MM, size: 1.0, rotate: true, scatter: 0.0 });
                    }
                    ui.separator();
                    if ui.button("Clear Artistic Media").clicked() {
                        let doc = &self.engine.doc;
                        let ids: Vec<ShapeId> = self.sel.iter().copied().filter(|&id| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Media { .. }))).collect();
                        self.apply(Command::Batch(ids.into_iter().map(|id| Command::ClearEffect { id }).collect()));
                    }
                });
                ui.menu_button("Lens", |ui| {
                    ui.label("The selected objects act on what is beneath them.");
                    for lens in curvexa_core::lens::KINDS {
                        if ui.button(lens.name()).clicked() {
                            self.set_lens(Some(lens));
                        }
                    }
                    ui.separator();
                    if ui.button("No Lens").clicked() {
                        self.set_lens(None);
                    }
                });
            });
            ui.menu_button("Bitmaps", |ui| self.bitmaps_menu(ui));
            ui.menu_button("Text", |ui| self.text_menu(ui));
            ui.menu_button("Tools", |ui| {
                if ui.button("Insert Barcode...").clicked() {
                    self.open_code_dialog(false);
                }
                if ui.button("Insert QR Code...").clicked() {
                    self.open_code_dialog(true);
                }
                ui.separator();
                self.tools_menu(ui);
                ui.separator();
                ui.menu_button("Colour Palettes", |ui| self.palette_menu(ui));
                ui.separator();
                self.extras_tools_menu(ui);
            });
            ui.menu_button("Layout", |ui| {
                if ui.button("Insert Page").clicked() {
                    let p = &self.engine.doc.pages[self.page];
                    let (width, height) = (p.width, p.height);
                    self.apply(Command::AddPage { width, height });
                    self.page = self.engine.doc.pages.len() - 1;
                }
                if ui.button("Delete Page").clicked() {
                    self.apply(Command::DeletePage { page: self.page });
                }
                self.layout_menu_more(ui);
                self.layout_menu_more2(ui);
                if ui.button("Labels...").on_hover_text("Avery and other label sheets").clicked() {
                    self.view.labels = Some(0);
                }
            });
            ui.menu_button("Window", |ui| self.window_menu(ui));
            ui.menu_button("Help", |ui| {
                if ui.button(&*crate::ui_style::keys("Command Palette       Ctrl+Shift+P")).on_hover_text("Find any command, tool or window by typing part of its name").clicked() {
                    self.palette.show();
                }
                if ui.button("Welcome Screen").on_hover_text("New drawings, templates and the recent ones").clicked() {
                    self.files.welcome = true;
                }
                if ui.button("Keyboard Shortcuts...").clicked() {
                    self.view.keys_window = true;
                }
                ui.separator();
                for (label, url) in [
                    ("Curvexa Website", "https://curvexa.vercel.app/"),
                    ("Report a Problem", "https://github.com/kishangeo/curvexa/issues/new"),
                ] {
                    if ui.button(label).clicked() {
                        curvexa_core::dirs::open_url(url);
                    }
                }
                if ui.button("Check for Updates...").on_hover_text("Ask GitHub whether a newer Curvexa is out").clicked() {
                    self.check_for_updates();
                }
                ui.separator();
                if ui.button("About Curvexa").clicked() {
                    self.about = true;
                }
            });
        });
    }

    /// Help > About: the logo, version and author.
    fn about_ui(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let logo = self.logo.get_or_insert_with(|| {
            let pm = tiny_skia::Pixmap::decode_png(include_bytes!("../../../assets/curvexa-256.png")).expect("bundled logo");
            let img = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
            ctx.load_texture("curvexa-logo", img, egui::TextureOptions::LINEAR)
        });
        let id = logo.id();
        let mut open = true;
        crate::ui_style::window("About Curvexa").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.image((id, Vec2::new(128.0, 128.0)));
                ui.heading("Curvexa");
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("An open-source vector illustration and layout editor");
                ui.label("Kishan Tiwari  ·  kishantiwari@iitkgp.ac.in");
                ui.label("Licence: MIT");
            });
        });
        self.about = open;
    }

    fn palette(&mut self, ui: &mut egui::Ui) {
        self.restore_palette();
        ui.spacing_mut().item_spacing = Vec2::splat(2.0);
        ui.add_space(3.0);
        // The palette menu: which palette is shown, its columns, opening and saving palettes.
        let name = self.edit.palette.as_ref().map_or(colour::BUILTIN[0].to_string(), |p| p.0.clone());
        ui.menu_button(egui::RichText::new("\u{25B8}").size(12.0), |ui| self.palette_chooser(ui)).response.on_hover_text(format!("{name}\nClick to choose another palette or change the columns"));
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::click());
        ui.painter().rect_stroke(rect, 3.0, (1.0, Color32::GRAY), egui::StrokeKind::Inside);
        ui.painter().line_segment([rect.left_bottom() + Vec2::new(3.0, -3.0), rect.right_top() + Vec2::new(-3.0, 3.0)], (1.5, Color32::from_rgb(0xE5, 0x48, 0x4D)));
        let resp = resp.on_hover_text("No fill (left click) / no outline (right click)");
        if resp.clicked() {
            let c = self.each(|id| Command::SetFill { id, fill: Fill::None });
            self.apply(c);
        }
        if resp.secondary_clicked() {
            let c = self.each(|id| Command::SetStroke { id, stroke: None });
            self.apply(c);
        }
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                for (name, col) in self.palette_colours() {
                    let hover = format!("{name}\n{}", colour::describe(col, &self.engine.doc));
                    let _ = self.swatch(ui, col, hover, false);
                }
            });
            // The document's spot inks, at full strength.
            ui.add_space(4.0);
            let inks = self.engine.doc.inks.clone();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                for ink in &inks {
                    let [c, m, y, k] = ink.cmyk.map(|v| (v * 100.0).round());
                    if self.swatch(ui, ink.at(1.0), format!("{} (spot ink)  ~ C{c} M{m} Y{y} K{k}\nDouble-click: edit", ink.name), true) {
                        self.ink_dialog = Some((Some(ink.id), ink.name.clone(), ink.cmyk));
                    }
                }
            });
            if ui.add_sized([16.0, 16.0], egui::Button::new("+").small()).on_hover_text("New spot colour").clicked() {
                self.ink_dialog = Some((None, String::new(), [0.0, 0.0, 0.0, 0.0]));
            }
        });
    }

    /// A palette swatch: left click sets the fill, right click the outline colour; pressing
    /// and holding shows its shades. Returns true when double-clicked.
    fn swatch(&mut self, ui: &mut egui::Ui, col: Color, hover: String, spot: bool) -> bool {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
        let r = if resp.hovered() { rect.expand(1.5) } else { rect };
        ui.painter().rect_filled(r, 2.0, color32(col));
        ui.painter().rect_stroke(r, 2.0, (1.0, if resp.hovered() { Color32::WHITE } else { Color32::from_white_alpha(28) }), egui::StrokeKind::Inside);
        if spot {
            // Spot swatches carry a white corner mark, as in CorelDRAW's palettes.
            let c = rect.right_bottom();
            ui.painter().add(egui::Shape::convex_polygon(vec![c, c - egui::vec2(7.0, 0.0), c - egui::vec2(0.0, 7.0)], Color32::WHITE, (1.0, Color32::DARK_GRAY)));
        }
        if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.press_start_time().is_some_and(|t| i.time - t > 0.45)) && self.fills.shades.is_none() {
            self.fills.shades = Some((col, rect.left_top() - egui::vec2(6.0, 0.0)));
        }
        let double = resp.double_clicked();
        let resp = resp.on_hover_text(format!("{hover}\nLeft click: fill (or the selected characters), right click: outline\n{}+click: mix a little of it in\nPress and hold: shades of this colour", ui_style::keys("Ctrl")));
        // Ctrl+click mixes a tenth of the colour into what is there, as in CorelDRAW.
        let mix = ui.input(|i| i.modifiers.command);
        if resp.clicked() && self.fills.shades.is_none() {
            if mix { self.mix_colour(col, false) } else { self.paint_fill(col) }
        }
        if resp.secondary_clicked() {
            if mix { self.mix_colour(col, true) } else { self.paint_outline(col) }
        }
        double
    }

    /// The "New spot colour" dialog: a name and the CMYK stand-in used on screen and by
    /// printers without that ink.
    fn ink_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some((editing, mut name, mut cmyk)) = self.ink_dialog.clone() else { return };
        let (mut add, mut close, mut delete) = (false, false, false);
        crate::ui_style::window(if editing.is_some() { "Spot colour" } else { "New spot colour" }).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut name).on_hover_text("e.g. PANTONE 286 C; the name the print shop's plates use");
            });
            for (label, v) in ["C", "M", "Y", "K"].iter().zip(&mut cmyk) {
                let mut pct = *v * 100.0;
                ui.add(Slider::new(&mut pct, 0.0..=100.0).text(*label).suffix("%"));
                *v = pct / 100.0;
            }
            let preview = Color::Cmyk { c: cmyk[0], m: cmyk[1], y: cmyk[2], k: cmyk[3] };
            let (rect, _) = ui.allocate_exact_size(Vec2::new(60.0, 20.0), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, color32(preview));
            ui.horizontal(|ui| {
                add = ui.add_enabled(!name.trim().is_empty(), egui::Button::new(if editing.is_some() { "Save" } else { "Add" })).clicked();
                close = ui.button("Cancel").clicked();
                if editing.is_some() {
                    delete = ui.button("Delete ink").on_hover_text("Its colours become their process (CMYK) stand-ins").clicked();
                }
            });
        });
        if add {
            let cmd = match editing {
                Some(id) => Command::EditInk { id, name: name.clone(), cmyk },
                None => Command::AddInk { name: name.clone(), cmyk },
            };
            if self.engine.apply(cmd).map_err(|e| self.status = e).is_ok() {
                close = true;
            }
        }
        if let (true, Some(id)) = (delete, editing) {
            self.apply(Command::DeleteInk { id });
            close = true;
        }
        self.ink_dialog = if close { None } else { Some((editing, name, cmyk)) };
    }

    fn property_bar(&mut self, ui: &mut egui::Ui) {
        // One row that scrolls sideways when it is too long, instead of wrapping onto a second
        // row: wrapping moved the canvas and palette down as soon as something was selected.
        let jump = egui::Id::unique("property_bar_jump");
        let mut area = egui::ScrollArea::horizontal().id_salt("property_bar").auto_shrink([false, true]);
        if let Some(x) = ui.ctx().data_mut(|d| d.remove_temp::<f32>(jump)) {
            area = area.horizontal_scroll_offset(x);
        }
        let out = area.show(ui, |ui| self.property_bar_row(ui));
        // More controls past an edge: a fade with an arrow there (the scroll bar only shows on hover).
        // A click on the arrow scrolls a screenful; the mouse wheel scrolls too.
        let (r, x, room) = (out.inner_rect, out.state.clamped_offset().x, out.content_size.x - out.inner_rect.width());
        for (more, right) in [(x > 1.0, false), (x < room - 1.0, true)] {
            if !more {
                continue;
            }
            // A solid strip under the arrow at the very edge, faded in over `fade` before it.
            let (solid_w, fade) = (18.0, 24.0);
            let (s0, s1, f0, f1) = if right { (r.max.x - solid_w, r.max.x, r.max.x - solid_w - fade, r.max.x - solid_w) } else { (r.min.x, r.min.x + solid_w, r.min.x + solid_w + fade, r.min.x + solid_w) };
            let bg = ui_style::PANEL;
            let strip = egui::Rect::from_x_y_ranges(s0.min(s1)..=s0.max(s1), r.y_range());
            ui.painter().rect_filled(strip, 0.0, bg);
            let mut mesh = egui::Mesh::default();
            // f0 is the clear side, f1 meets the solid strip.
            mesh.colored_vertex(egui::pos2(f0, r.min.y), egui::Color32::TRANSPARENT);
            mesh.colored_vertex(egui::pos2(f1, r.min.y), bg);
            mesh.colored_vertex(egui::pos2(f1, r.max.y), bg);
            mesh.colored_vertex(egui::pos2(f0, r.max.y), egui::Color32::TRANSPARENT);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            ui.painter().add(mesh);
            let hit = ui.interact(strip, egui::Id::unique(("property_bar_more", right)), egui::Sense::click()).on_hover_text("More controls: click, or scroll with the mouse wheel");
            let colour = if hit.hovered() { ui_style::ACCENT } else { ui.visuals().strong_text_color() };
            ui.painter().text(strip.center(), egui::Align2::CENTER_CENTER, if right { "›" } else { "‹" }, egui::FontId::proportional(20.0), colour);
            if hit.clicked() {
                let to = (x + if right { r.width() * 0.8 } else { -r.width() * 0.8 }).clamp(0.0, room);
                ui.ctx().data_mut(|d| d.insert_temp(jump, to));
                ui.ctx().request_repaint();
            }
        }
    }

    fn property_bar_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.tech_props(ui);
            self.edit_tool_props(ui);
            self.shaping_tool_props(ui);
            self.impact_props(ui);
            self.node_props(ui);
            self.shapes_props(ui);
            if matches!(self.tool, Tool::Polygon | Tool::Star) {
                ui.label("Points/sides");
                ui.add(DragValue::new(&mut self.sides).range(3..=100));
                if self.tool == Tool::Star {
                    ui.label("Sharpness");
                    ui.add(DragValue::new(&mut self.star).range(0.05..=0.95).speed(0.01));
                }
                ui.separator();
            }
            let Some(b) = self.engine.doc.bbox_of(&self.sel) else {
                return self.page_props(ui);
            };
            // Position and size of the selection, in mm.
            let mut v = [b.x0 / MM, b.y0 / MM, b.width() / MM, b.height() / MM];
            let mut changed = false;
            for (label, val) in ["X", "Y", "W", "H"].iter().zip(&mut v) {
                ui.label(*label);
                changed |= ui.add(DragValue::new(val).speed(0.5).suffix(" mm").max_decimals(3)).changed();
            }
            if changed {
                let base = self.engine.base().bbox_of(&self.sel).unwrap_or(b);
                let new = kurbo::Rect::new(v[0] * MM, v[1] * MM, (v[0] + v[2].max(0.001)) * MM, (v[1] + v[3].max(0.001)) * MM);
                let sx = if base.width() > 1e-9 { new.width() / base.width() } else { 1.0 };
                let sy = if base.height() > 1e-9 { new.height() / base.height() } else { 1.0 };
                let by = Affine::translate(new.origin().to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-base.origin().to_vec2());
                let cmd = self.each(|id| Command::Transform { id, by });
                self.preview(cmd);
            }
            ui.separator();
            // Angle as CorelDRAW shows it: counter-clockwise degrees of the first object.
            if let Some(first) = self.sel.first().and_then(|&id| self.engine.doc.find(id)) {
                let c = first.transform.as_coeffs();
                let shown = -c[1].atan2(c[0]).to_degrees();
                let mut angle = (shown * 100.0).round() / 100.0 + 0.0; // never "-0"
                if ui.add(DragValue::new(&mut angle).speed(1.0).suffix("°").max_decimals(2)).on_hover_text("Rotation angle").changed() {
                    let base_shown = self.engine.base().find(first.id).map_or(shown, |s| {
                        let c = s.transform.as_coeffs();
                        -c[1].atan2(c[0]).to_degrees()
                    });
                    let centre = self.pivot.unwrap_or(self.engine.base().bbox_of(&self.sel).unwrap_or(b).center());
                    let by = Affine::rotate_about(-(angle - base_shown).to_radians(), centre);
                    let cmd = self.each(|id| Command::Transform { id, by });
                    self.preview(cmd);
                }
            }
            if ui.button("⟲").on_hover_text("Rotate 90° counter-clockwise").clicked() {
                self.transform_sel(|c| Affine::rotate_about(-std::f64::consts::FRAC_PI_2, c));
            }
            if ui.button("⟳").on_hover_text("Rotate 90° clockwise").clicked() {
                self.transform_sel(|c| Affine::rotate_about(std::f64::consts::FRAC_PI_2, c));
            }
            if ui.button("⇔").on_hover_text("Mirror horizontally").clicked() {
                self.transform_sel(|c| Affine::translate(c.to_vec2()) * Affine::FLIP_X * Affine::translate(-c.to_vec2()));
            }
            if ui.button("⇕").on_hover_text("Mirror vertically").clicked() {
                self.transform_sel(|c| Affine::translate(c.to_vec2()) * Affine::FLIP_Y * Affine::translate(-c.to_vec2()));
            }
            ui.separator();
            self.fill_outline_props(ui);
        });
    }

    fn page_props(&mut self, ui: &mut egui::Ui) {
        let p = &self.engine.doc.pages[self.page];
        let (mut w, mut h) = (p.width / MM, p.height / MM);
        let preset = PAGE_SIZES.iter().find(|s| (s.1 - w.min(h)).abs() < 0.5 && (s.2 - w.max(h)).abs() < 0.5).map_or("Custom", |s| s.0);
        ComboBox::from_id_salt("page_size").selected_text(preset).show_ui(ui, |ui| {
            for &(name, pw, ph) in PAGE_SIZES.iter() {
                if ui.selectable_label(preset == name, name).clicked() {
                    (w, h) = if w > h { (ph, pw) } else { (pw, ph) };
                }
            }
        });
        ui.label("W");
        ui.add(DragValue::new(&mut w).range(1.0..=10000.0).suffix(" mm").max_decimals(2));
        ui.label("H");
        ui.add(DragValue::new(&mut h).range(1.0..=10000.0).suffix(" mm").max_decimals(2));
        if ui.button("Portrait/Landscape").clicked() {
            (w, h) = (h, w);
        }
        ui.label("Bleed");
        let mut bleed = self.engine.doc.bleed / MM;
        if ui.add(DragValue::new(&mut bleed).range(0.0..=50.0).speed(0.1).suffix(" mm")).on_hover_text("Artwork may run this far past the page edge for print").changed() {
            self.apply(Command::SetBleed { bleed: bleed * MM });
        }
        let p = &self.engine.doc.pages[self.page];
        if (w * MM - p.width).abs() > 1e-6 || (h * MM - p.height).abs() > 1e-6 {
            self.preview(Command::SetPageSize { page: self.page, width: w * MM, height: h * MM });
        }
    }

    fn text_props(&mut self, ui: &mut egui::Ui, shape: &curvexa_core::Shape) {
        let Geometry::Text { text: old_text, font, size, spans, align, wrap, para } = &shape.geometry else { return };
        let mut wrap = *wrap;
        let mut para = para.clone();
        let (id, mut text, mut font, mut spans, mut align) = (shape.id, old_text.clone(), font.clone(), spans.clone(), *align);
        let styled = !spans.is_empty();
        let typing = self.text_edit.as_ref().is_some_and(|e| e.id == id);
        // Selected characters on the canvas: the controls below style just them.
        let chars = self.selected_runs();
        if !typing {
            let hint = if styled { "Text. Typing here replaces the mixed styles with plain text. Double-click the text to type on the canvas." } else { "Text (Enter for a new line). Double-click the text to type on the canvas." };
            // Scrolls rather than grows: a long paragraph must not make the property bar as tall as itself.
            egui::ScrollArea::vertical().id_salt("text_field").max_height(24.0).min_scrolled_height(24.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut text).desired_rows(1).desired_width(180.0)).on_hover_text(hint);
            });
            if text != *old_text {
                spans.clear();
            }
        }
        let first = chars.as_ref().and_then(|c| c.first().cloned());
        if self.fonts.is_empty() {
            self.fonts = curvexa_core::text::families();
        }
        let shown_font = match &first {
            Some(c) => c.font.clone().unwrap_or(font.clone()),
            None if spans.iter().any(|s| s.font.is_some()) => format!("{font} (mixed)"),
            None => font.clone(),
        };
        let mut picked = None;
        ComboBox::from_id_salt("font").selected_text(shown_font.clone()).width(140.0).height(400.0).show_ui(ui, |ui| {
            for f in &self.fonts {
                if ui.selectable_label(*f == shown_font, f).clicked() {
                    picked = Some(f.clone());
                }
            }
        });
        if let Some(f) = picked {
            if !self.restyle_selection(|s| s.font = Some(f.clone())) {
                font = f;
                spans.iter_mut().for_each(|s| s.font = None);
            }
        }
        // Size in real points: local size times the object's scale.
        let c = shape.transform.as_coeffs();
        let scale = (c[0] * c[3] - c[1] * c[2]).abs().sqrt().max(1e-9);
        let mut pts = first.as_ref().and_then(|c| c.size).unwrap_or(*size) * scale;
        let mut size = *size;
        if ui.add(DragValue::new(&mut pts).range(1.0..=2000.0).suffix(" pt").max_decimals(1)).changed() && !self.restyle_selection(|s| s.size = Some(pts / scale)) {
            let k = pts / scale / size;
            size *= k;
            for s in &mut spans {
                s.size = s.size.map(|v| v * k);
                s.shift *= k;
            }
        }
        // Bold/italic for the whole text; plain text becomes one styled span.
        for (label, bold) in [("B", true), ("I", false)] {
            let pick = |s: &curvexa_core::text::TextSpan| if bold { s.bold } else { s.italic };
            let on = match &chars {
                Some(c) => c.iter().all(pick),
                None => !spans.is_empty() && spans.iter().all(pick),
            };
            let clicked = ui.add(egui::Button::selectable(on, egui::RichText::new(label).strong())).on_hover_text(if bold { "Bold" } else { "Italic" }).clicked();
            if clicked && self.restyle_selection(|s| if bold { s.bold = !on } else { s.italic = !on }) {
                continue;
            }
            if clicked {
                if spans.is_empty() {
                    spans.push(curvexa_core::text::TextSpan { text: text.clone(), ..Default::default() });
                }
                for s in &mut spans {
                    if bold { s.bold = !on } else { s.italic = !on }
                }
            }
        }
        if let Some(c) = &chars {
            use curvexa_core::text::Script;
            for (script, label, tip) in [(Script::Super, "x²", "Superscript"), (Script::Sub, "x₂", "Subscript")] {
                let on = c.iter().all(|s| s.script == script);
                if ui.add(egui::Button::selectable(on, label)).on_hover_text(tip).clicked() {
                    self.restyle_selection(|s| s.script = if on { Script::Normal } else { script });
                }
            }
            // Underline, strikethrough, character angle and width for the selected characters.
            let first = c.first().cloned().unwrap_or_default();
            for (label, tip, on, set) in [
                ("U", "Underline", first.underline, (|s: &mut curvexa_core::text::TextSpan, v: bool| s.underline = v) as fn(&mut curvexa_core::text::TextSpan, bool)),
                ("S", "Strikethrough", first.strike, |s: &mut curvexa_core::text::TextSpan, v: bool| s.strike = v),
                ("O", "Overline", first.overline, |s: &mut curvexa_core::text::TextSpan, v: bool| s.overline = v),
            ] {
                if ui.add(egui::Button::selectable(on, label)).on_hover_text(tip).clicked() {
                    self.restyle_selection(|s| set(s, !on));
                }
            }
            let mut angle = first.angle;
            if ui.add(DragValue::new(&mut angle).range(-360.0..=360.0).suffix("°")).on_hover_text("Character angle").changed() {
                self.restyle_selection(|s| s.angle = angle);
            }
            let mut width = ((1.0 + first.hscale) * 100.0).round();
            if ui.add(DragValue::new(&mut width).range(10.0..=500.0).suffix("%")).on_hover_text("Character width").changed() {
                self.restyle_selection(|s| s.hscale = width / 100.0 - 1.0);
            }
        }
        use curvexa_core::text::Align;
        for (a, label, tip) in [(Align::Left, "⇤", "Align left"), (Align::Center, "↔", "Centre"), (Align::Right, "⇥", "Align right"), (Align::Justify, "≡", "Full justify: every line but a paragraph's last fills the frame")] {
            if a == Align::Justify && wrap.is_none() {
                continue;
            }
            // While typing: of the paragraphs picked, or the one the caret is in.
            let own = if typing { self.paragraph_align() } else { None };
            if ui.add(egui::Button::selectable(own.unwrap_or(align) == a, label)).on_hover_text(tip).clicked() && !(typing && self.align_picked(a)) {
                align = a;
                spans.iter_mut().for_each(|s| s.align = None);
            }
        }
        // Paragraph text: lines wrap to a width.
        let mut wrapped = wrap.is_some();
        if ui.checkbox(&mut wrapped, "Wrap").on_hover_text("Paragraph text: lines wrap to a width").changed() {
            wrap = wrapped.then(|| kurbo::Shape::bounding_box(&shape.geometry.to_local_path()).width().max(10.0));
        }
        if let Some(w) = &mut wrap {
            let mut mm = *w * scale / MM;
            if ui.add(DragValue::new(&mut mm).range(1.0..=2000.0).speed(0.5).suffix(" mm")).on_hover_text("Paragraph width").changed() {
                *w = mm * MM / scale;
            }
        }
        // Paragraph settings: drop cap and tab stops.
        let mut cap = para.drop_cap > 0;
        if ui.checkbox(&mut cap, "Drop cap").on_hover_text("The first letter spans several lines").changed() {
            para.drop_cap = if cap { 3 } else { 0 };
            para.cap_gap = cap.then_some(0.1 * size);
        }
        if para.drop_cap > 0 {
            ui.add(DragValue::new(&mut para.drop_cap).range(2..=10).suffix(" lines"));
        }
        let mut tabs = para.tabs.iter().map(|t| format!("{}", (t * scale / MM * 10.0).round() / 10.0)).collect::<Vec<_>>().join(" ");
        let resp = ui.add(egui::TextEdit::singleline(&mut tabs).desired_width(80.0).hint_text("tabs (mm)")).on_hover_text("Tab stops in mm from the line start, e.g. 20 45 80. Empty: every 12.7 mm");
        if resp.changed() {
            let mut v: Vec<f64> = tabs.split([' ', ',', ';']).filter_map(|s| s.trim().parse::<f64>().ok()).filter(|v| *v > 0.0 && *v < 1e9).map(|v| v * MM / scale).collect();
            v.sort_by(f64::total_cmp);
            para.tabs = v;
        }
        let mut rules = !(para.no_start.is_empty() && para.no_end.is_empty());
        if ui.checkbox(&mut rules, "Break rules").on_hover_text("Paragraph text: characters that may not start a line, and characters that may not end one").changed() {
            (para.no_start, para.no_end) = if rules { ("!%),.:;?]}\u{00BB}".into(), "([{\u{00AB}".into()) } else { Default::default() };
        }
        if rules {
            ui.add(egui::TextEdit::singleline(&mut para.no_start).desired_width(70.0)).on_hover_text("No line starts with one of these characters");
            ui.add(egui::TextEdit::singleline(&mut para.no_end).desired_width(40.0)).on_hover_text("No line ends with one of these characters");
        }
        let geometry = Geometry::Text { text, font: font.clone(), size, spans, align, wrap, para };
        if shape.geometry != geometry {
            self.font = font;
            // Text hangs from its alignment's edge: another alignment keeps the frame where it is.
            if let (Geometry::Text { align: old, wrap: Some(_), .. }, Some(w)) = (&shape.geometry, wrap)
                && align.origin(w) != old.origin(w)
            {
                let by = shape.transform * Affine::translate((align.origin(w) - old.origin(w), 0.0)) * shape.transform.inverse();
                self.apply(Command::Batch(vec![Command::Transform { id, by }, Command::SetGeometry { id, geometry }]));
            } else {
                self.preview(Command::SetGeometry { id, geometry });
            }
        }
        ui.separator();
    }

    fn fill_outline_props(&mut self, ui: &mut egui::Ui) {
        let Some(first) = self.sel.first().and_then(|&id| self.engine.doc.find(id)).cloned() else { return };
        if matches!(first.geometry, Geometry::Text { .. }) && self.sel.len() == 1 {
            self.text_props(ui, &first);
        }
        if matches!(first.geometry, Geometry::Blend { .. }) && self.sel.len() == 1 {
            return self.blend_props(ui, &first);
        }
        if matches!(first.geometry, Geometry::Contour { .. }) && self.sel.len() == 1 {
            return self.contour_props(ui, &first);
        }
        if matches!(first.geometry, Geometry::Envelope { .. }) && self.sel.len() == 1 {
            self.envelope_props(ui, &first);
        }
        if matches!(first.geometry, Geometry::Distort { .. }) && self.sel.len() == 1 {
            self.distort_props(ui, &first);
        }
        if matches!(first.geometry, Geometry::Extrude { .. }) && self.sel.len() == 1 {
            self.extrude_props(ui, &first);
        }
        if matches!(first.geometry, Geometry::Media { .. }) && self.sel.len() == 1 {
            self.media_props(ui, &first);
        }
        if first.lens.is_some() && self.sel.len() == 1 {
            self.lens_props(ui, &first);
        }
        // Uniform transparency, shown as CorelDRAW does: 0% = opaque.
        ui.label(egui::RichText::new("Transparency").size(11.0).color(ui_style::MUTED));
        let mut transparency = ((1.0 - first.opacity) * 100.0).round();
        if ui.add(DragValue::new(&mut transparency).range(0.0..=100.0).suffix("%")).on_hover_text("Transparency").changed() {
            let opacity = 1.0 - transparency / 100.0;
            let cmd = self.each(|id| Command::SetOpacity { id, opacity });
            self.preview(cmd);
        }
        // Fountain transparency: none, linear or radial, from one amount to another.
        let fade = first.fade;
        let mut kind = match fade { None => 0, Some(f) if f.radial => 2, _ => 1 };
        let before = kind;
        egui::ComboBox::from_id_salt("fade").width(70.0).selected_text(["Flat", "Fade ↔", "Fade ◎"][kind]).show_ui(ui, |ui| {
            for (i, n) in ["Flat", "Linear fade", "Radial fade"].iter().enumerate() {
                ui.selectable_value(&mut kind, i, *n);
            }
        }).response.on_hover_text("Fountain transparency: the object fades out across itself");
        let mut new = fade;
        if kind != before {
            new = match kind { 0 => None, k => Some(fade.map_or(curvexa_core::Fade { radial: k == 2, angle: 0.0, start: 1.0, end: 0.0 }, |f| curvexa_core::Fade { radial: k == 2, ..f })) };
        }
        if let Some(f) = &mut new {
            let (mut a, mut b) = (((1.0 - f.start) * 100.0).round(), ((1.0 - f.end) * 100.0).round());
            let ca = ui.add(DragValue::new(&mut a).range(0.0..=100.0).suffix("%")).on_hover_text("Transparency at the start (centre)").changed();
            let cb = ui.add(DragValue::new(&mut b).range(0.0..=100.0).suffix("%")).on_hover_text("Transparency at the end (rim)").changed();
            (f.start, f.end) = (1.0 - a / 100.0, 1.0 - b / 100.0);
            if !f.radial {
                ui.add(DragValue::new(&mut f.angle).range(-360.0..=360.0).suffix("°")).on_hover_text("Direction of the fade");
            }
            let _ = (ca, cb);
        }
        if new != fade {
            let cmd = self.each(|id| Command::SetFade { id, fade: new });
            if kind != before { drop(self.apply(cmd)) } else { self.preview(cmd) }
        }
        // What a group's transparency works on.
        if matches!(first.geometry, Geometry::Group(_) | Geometry::Clip { .. }) {
            let mut together = first.together;
            if ui.checkbox(&mut together, "As one").on_hover_text("Transparency and merge mode work on the group as one object, so its overlapping objects do not show through each other").changed() {
                let cmd = self.each(|id| Command::SetTogether { id, together });
                self.apply(cmd);
            }
        }
        // Merge mode: how the object mixes with what is beneath it.
        let mut blend = first.blend;
        let name = curvexa_core::BLENDS.iter().find(|b| b.0 == blend).map_or("Normal", |b| b.1);
        egui::ComboBox::from_id_salt("merge").width(80.0).selected_text(name).show_ui(ui, |ui| {
            for (b, n) in curvexa_core::BLENDS {
                ui.selectable_value(&mut blend, b, n);
            }
        }).response.on_hover_text("Merge mode: how the object mixes with what is beneath it");
        if blend != first.blend {
            let cmd = self.each(|id| Command::SetMergeMode { id, blend });
            self.apply(cmd);
        }
        // Pattern and texture transparency: the object seen through a pattern's lightness.
        let mask_now = match first.mask.as_deref() { None => 0, Some(Fill::Texture(_)) => 3, Some(Fill::Pattern(p)) if matches!(&p.tile, curvexa_core::pattern::Tile::TwoColor { rows, .. } if rows.len() == 1) => 2, Some(_) => 1 };
        let mut mk = mask_now;
        let names = ["No pattern", "Checks", "Stripes", "Clouds texture"];
        egui::ComboBox::from_id_salt("mask").width(80.0).selected_text(names[mk]).show_ui(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                ui.selectable_value(&mut mk, i, *n);
            }
        }).response.on_hover_text("Pattern or texture transparency: white parts of the pattern stay opaque, black parts clear");
        if mk != mask_now {
            use curvexa_core::pattern::{Pattern, Tile};
            let (white, black) = (Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }, Color::BLACK);
            let mask = match mk {
                1 => Some(Fill::Pattern(Box::new(Pattern::new(Tile::TwoColor { rows: vec!["#.".into(), ".#".into()], fore: white, back: Some(black) }, 10.0 * MM, 10.0 * MM)))),
                2 => Some(Fill::Pattern(Box::new(Pattern::new(Tile::TwoColor { rows: vec!["#.".into()], fore: white, back: Some(black) }, 6.0 * MM, 6.0 * MM)))),
                3 => Some(Fill::Texture(curvexa_core::texture::Texture { kind: curvexa_core::texture::Kind::Clouds, a: black, b: white, scale: 10.0 * MM, seed: 1, angle: 0.0, softness: 0.0, detail: 5 })),
                _ => None,
            };
            let cmd = self.each(|id| Command::SetMask { id, mask: mask.clone().map(Box::new) });
            self.apply(cmd);
        }
        ui.separator();
        // Fill.
        ui.label(egui::RichText::new("Fill").size(11.0).color(ui_style::MUTED));
        let mut fill = first.fill.clone();
        let mut mesh_for = false;
        let mode = match fill {
            Fill::None => "No fill",
            Fill::Solid(_) => "Uniform",
            Fill::Linear { .. } | Fill::Fountain(_) => "Fountain",
            Fill::Pattern(_) => "Pattern",
            Fill::Texture(_) => "Texture",
            Fill::Mesh(_) => "Mesh",
        };
        let fallback = match &fill {
            Fill::Solid(c) => *c,
            Fill::Linear { start, .. } => *start,
            Fill::Fountain(f) => f.color(0.0),
            Fill::Pattern(p) => p.average(),
            Fill::Texture(t) => t.a,
            Fill::Mesh(m) => m.average(),
            Fill::None => Color::BLACK,
        };
        ComboBox::from_id_salt("fill_mode").selected_text(mode).width(80.0).show_ui(ui, |ui| {
            if ui.selectable_label(mode == "No fill", "No fill").clicked() {
                fill = Fill::None;
            }
            if ui.selectable_label(mode == "Uniform", "Uniform").clicked() {
                fill = Fill::Solid(fallback);
            }
            if ui.selectable_label(mode == "Fountain", "Fountain").clicked() {
                use curvexa_core::fountain::{Fountain, Kind};
                fill = Fill::Fountain(Box::new(Fountain::two(Kind::Linear, fallback, Color::cmyk(0.0, 0.0, 0.0, 0.0), 0.0)));
            }
            if ui.selectable_label(mode == "Pattern", "Pattern").clicked() {
                use curvexa_core::pattern::{Pattern, Tile, preset};
                let tile = Tile::TwoColor { rows: preset("Checker"), fore: fallback, back: Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)) };
                fill = Fill::Pattern(Box::new(Pattern::new(tile, 5.0 * MM, 5.0 * MM)));
            }
            if ui.selectable_label(mode == "Mesh", "Mesh").on_hover_text("A grid of coloured nodes; shape and colour it with the Shape tool (F10)").clicked() && mode != "Mesh" {
                mesh_for = true;
            }
            if ui.selectable_label(mode == "Texture", "Texture").clicked() {
                use curvexa_core::texture::{Kind, Texture};
                fill = Fill::Texture(Texture { kind: Kind::Clouds, a: fallback, b: Color::cmyk(0.0, 0.0, 0.0, 0.0), scale: 5.0 * MM, seed: 1, angle: 0.0, softness: 0.0, detail: 5 });
            }
        });
        match &mut fill {
            Fill::None => {}
            Fill::Solid(c) => {
                if let Some(n) = rgb_edit(ui, *c) {
                    *c = n;
                }
                tint_edit(ui, c, &self.engine.doc);
            }
            Fill::Linear { start, end, angle } => {
                // Older two-colour fills: edited as a fountain, which they become once changed.
                use curvexa_core::fountain::{Fountain, Kind};
                let old = Fountain::two(Kind::Linear, *start, *end, *angle);
                let mut f = old.clone();
                fountain_props(ui, &mut f);
                if f != old {
                    fill = Fill::Fountain(Box::new(f));
                }
            }
            Fill::Fountain(f) => fountain_props(ui, f),
            Fill::Pattern(p) => self.pattern_props(ui, p),
            Fill::Mesh(m) => self.mesh_props(ui, m, first.id),
            Fill::Texture(t) => texture_props(ui, t),
        }
        if mesh_for {
            // Each object gets a 2 x 2 mesh over its own area, in its current colour.
            let doc = &self.engine.doc;
            let cmd = Command::Batch(
                self.sel
                    .iter()
                    .filter_map(|&id| doc.find(id))
                    .map(|s| {
                        let area = kurbo::Shape::bounding_box(&s.geometry.to_local_path());
                        let mesh = curvexa_core::mesh::Mesh::grid(area, 2, 2, fallback);
                        Command::SetFill { id: s.id, fill: Fill::Mesh(Box::new(mesh)) }
                    })
                    .collect(),
            );
            self.apply(cmd);
            self.set_tool(Tool::Shape);
            self.status = "Mesh fill: drag its nodes with the Shape tool; click a node, then a palette colour".into();
        } else if fill != first.fill {
            let cmd = self.each(|id| Command::SetFill { id, fill: fill.clone() });
            self.preview(cmd);
        }
        // Overprint, for prepress: fill and outline each.
        let (mut opf, mut opl) = (first.overprint_fill, first.overprint_line);
        let a = ui.checkbox(&mut opf, "OP").on_hover_text("Overprint the fill (prints over what is beneath)").changed();
        let b = ui.checkbox(&mut opl, "OP line").on_hover_text("Overprint the outline").changed();
        if a || b {
            let cmd = self.each(|id| Command::SetOverprint { id, fill: opf, line: opl });
            self.apply(cmd);
        }
        ui.separator();
        // Outline: each control changes only its own property, on every selected object.
        let mut edit: Option<OutlineEdit> = None;
        let mut on = first.stroke.is_some();
        if ui.checkbox(&mut on, "Outline").changed() {
            edit = Some(OutlineEdit::On(on));
        }
        if let Some(st) = &first.stroke {
            let mut width = st.width;
            if ui.add(DragValue::new(&mut width).range(0.0..=500.0).speed(0.1).suffix(" pt").max_decimals(2)).on_hover_text("0 = hairline").changed() {
                edit = Some(OutlineEdit::Width(width));
            }
            if let Some(n) = rgb_edit(ui, st.color) {
                edit = Some(OutlineEdit::Color(n));
            }
            let mut col = st.color;
            tint_edit(ui, &mut col, &self.engine.doc);
            if col != st.color {
                edit = Some(OutlineEdit::Color(col));
            }
            let dash_name = DASHES.iter().find(|(_, d)| *d == st.dash.as_slice()).map_or("Custom", |(n, _)| n);
            ComboBox::from_id_salt("dash").selected_text(dash_name).width(76.0).show_ui(ui, |ui| {
                for (name, d) in DASHES {
                    if ui.selectable_label(dash_name == *name, *name).clicked() {
                        edit = Some(OutlineEdit::Dash(d.to_vec()));
                    }
                }
            });
            ComboBox::from_id_salt("cap").selected_text(format!("{:?} cap", st.cap)).width(82.0).show_ui(ui, |ui| {
                for cap in [Cap::Butt, Cap::Round, Cap::Square] {
                    if ui.selectable_label(st.cap == cap, format!("{cap:?}")).clicked() {
                        edit = Some(OutlineEdit::Cap(cap));
                    }
                }
            });
            ComboBox::from_id_salt("join").selected_text(format!("{:?} join", st.join)).width(82.0).show_ui(ui, |ui| {
                for join in [Join::Miter, Join::Round, Join::Bevel] {
                    if ui.selectable_label(st.join == join, format!("{join:?}")).clicked() {
                        edit = Some(OutlineEdit::Join(join));
                    }
                }
            });
            for (start, label, tip) in [(true, "◀", "Arrowhead at the start"), (false, "▶", "Arrowhead at the end")] {
                let has = if start { st.start_arrow.is_some() } else { st.end_arrow.is_some() };
                if ui.add(egui::Button::selectable(has, label)).on_hover_text(format!("{tip} (open curves only)")).clicked() {
                    edit = Some(OutlineEdit::Arrow { start, on: !has });
                }
            }
            if !self.extras.arrows.is_empty() {
                ComboBox::from_id_salt("custom_arrows").selected_text("Arrowheads").width(90.0).show_ui(ui, |ui| {
                    for (i, a) in self.extras.arrows.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("Drawn {}", i + 1));
                            if ui.small_button("Start").clicked() {
                                edit = Some(OutlineEdit::Custom { start: true, head: a.clone() });
                            }
                            if ui.small_button("End").clicked() {
                                edit = Some(OutlineEdit::Custom { start: false, head: a.clone() });
                            }
                        });
                    }
                });
            }
        }
        if let Some(edit) = edit {
            // Applied to each object's outline as it was before this edit began.
            let base = self.engine.base();
            let cmds = self
                .sel
                .iter()
                .filter_map(|&id| base.find(id))
                .map(|s| Command::SetStroke { id: s.id, stroke: edit.apply(s.stroke.clone()) })
                .collect();
            self.preview(Command::Batch(cmds));
        }
        ui.separator();
        self.shadow_props(ui, &first);
    }

    /// Drop shadow controls; like outlines, each changes only its own property on each object.
    fn shadow_props(&mut self, ui: &mut egui::Ui, first: &curvexa_core::Shape) {
        let mut edit: Option<ShadowEdit> = None;
        let mut on = first.shadow.is_some();
        if ui.checkbox(&mut on, "Shadow").changed() {
            edit = Some(ShadowEdit::On(on));
        }
        if let Some(sh) = &first.shadow {
            let (mut dx, mut dy, mut blur) = (sh.dx / MM, sh.dy / MM, sh.blur / MM);
            let mut pct = (sh.opacity * 100.0).round();
            if ui.add(DragValue::new(&mut dx).speed(0.1).suffix(" mm").max_decimals(2)).on_hover_text("Shadow offset right").changed() {
                edit = Some(ShadowEdit::Offset(dx * MM, sh.dy));
            }
            if ui.add(DragValue::new(&mut dy).speed(0.1).suffix(" mm").max_decimals(2)).on_hover_text("Shadow offset down").changed() {
                edit = Some(ShadowEdit::Offset(sh.dx, dy * MM));
            }
            if ui.add(DragValue::new(&mut blur).range(0.0..=50.0).speed(0.05).suffix(" mm").max_decimals(2)).on_hover_text("Feathering").changed() {
                edit = Some(ShadowEdit::Blur(blur * MM));
            }
            if ui.add(DragValue::new(&mut pct).range(0.0..=100.0).suffix("%")).on_hover_text("Shadow opacity").changed() {
                edit = Some(ShadowEdit::Opacity(pct / 100.0));
            }
            if let Some(c) = rgb_edit(ui, sh.color) {
                edit = Some(ShadowEdit::Color(c));
            }
        }
        if let Some(edit) = edit {
            let base = self.engine.base();
            let cmds = self
                .sel
                .iter()
                .filter_map(|&id| base.find(id))
                .map(|s| Command::SetShadow { id: s.id, shadow: edit.apply(s.shadow.clone()) })
                .collect();
            self.preview(Command::Batch(cmds));
        }
    }

    fn objects_docker(&mut self, ui: &mut egui::Ui) {
        use ui_style::{eye_icon, kind_icon, list_row, lock_icon, MUTED, TEXT};
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Objects").strong().size(14.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+ Layer").on_hover_text("New layer on this page").clicked() {
                    let n = self.engine.doc.pages[self.page].layers.len() + 1;
                    self.apply(Command::AddLayer { page: self.page, name: format!("Layer {n}") });
                    self.layer = n - 1;
                }
            });
        });
        ui.add_space(2.0);
        let shift = ui.input(|i| i.modifiers.shift);
        let page = self.engine.doc.pages[self.page].clone();
        self.master_docker(ui);
        let mut cmd = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 1.0);
            for (li, layer) in page.layers.iter().enumerate().rev() {
                // The layer row: eye, lock, name; click makes it the active layer.
                let (rect, resp) = list_row(ui, 26.0, self.layer == li, Sense::click());
                let eye = egui::Rect::from_min_size(rect.min + Vec2::new(4.0, 4.0), Vec2::splat(18.0));
                let lock = eye.translate(Vec2::new(20.0, 0.0));
                let p = ui.painter();
                eye_icon(p, eye, layer.visible, if layer.visible { TEXT } else { MUTED });
                lock_icon(p, lock, layer.locked, if layer.locked { TEXT } else { MUTED });
                p.text(rect.left_center() + Vec2::new(48.0, 0.0), egui::Align2::LEFT_CENTER, &layer.name, egui::FontId::proportional(13.0), Color32::WHITE);
                p.text(rect.right_center() - Vec2::new(8.0, 0.0), egui::Align2::RIGHT_CENTER, layer.shapes.len().to_string(), egui::FontId::proportional(11.0), MUTED);
                if resp.clicked() {
                    let at = resp.interact_pointer_pos().unwrap_or_default();
                    if eye.contains(at) {
                        cmd = Some(Command::SetLayer { page: self.page, layer: li, visible: !layer.visible, locked: layer.locked });
                    } else if lock.contains(at) {
                        cmd = Some(Command::SetLayer { page: self.page, layer: li, visible: layer.visible, locked: !layer.locked });
                    } else {
                        self.layer = li;
                    }
                }
                resp.on_hover_text("Active layer: new objects go here. Eye shows or hides it, the lock locks it");
                for s in layer.shapes.iter().rev() {
                    let kind = self.engine.doc.kind_name(s);
                    let (rect, resp) = list_row(ui, 24.0, self.sel.contains(&s.id), Sense::click());
                    let eye = egui::Rect::from_min_size(rect.min + Vec2::new(22.0, 3.0), Vec2::splat(18.0));
                    let lock = eye.translate(Vec2::new(20.0, 0.0));
                    let icon = egui::Rect::from_min_size(rect.min + Vec2::new(66.0, 4.0), Vec2::splat(16.0));
                    let p = ui.painter();
                    let dim = if s.hidden { MUTED } else { TEXT };
                    // Eye and lock show when they matter, or under the pointer.
                    if s.hidden || resp.hovered() {
                        eye_icon(p, eye, !s.hidden, MUTED);
                    }
                    if s.locked || resp.hovered() {
                        lock_icon(p, lock, s.locked, MUTED);
                    }
                    kind_icon(p, icon, kind, dim);
                    p.text(rect.left_center() + Vec2::new(90.0, 0.0), egui::Align2::LEFT_CENTER, format!("{kind} {}", s.id), egui::FontId::proportional(12.5), dim);
                    if resp.clicked() {
                        let at = resp.interact_pointer_pos().unwrap_or_default();
                        if eye.contains(at) {
                            cmd = Some(Command::SetHidden { id: s.id, hidden: !s.hidden });
                        } else if lock.contains(at) {
                            cmd = Some(Command::SetLocked { id: s.id, locked: !s.locked });
                        } else if shift {
                            if let Some(i) = self.sel.iter().position(|&x| x == s.id) {
                                self.sel.remove(i);
                            } else {
                                self.sel.push(s.id);
                            }
                        } else {
                            self.sel = vec![s.id];
                        }
                    }
                }
                ui.add_space(6.0);
            }
        });
        if let Some(c) = cmd {
            self.apply(c);
        }
    }

    fn page_tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let n = self.engine.doc.pages.len();
            if ui.small_button("+").on_hover_text("Insert page").clicked() {
                let p = &self.engine.doc.pages[self.page];
                let (width, height) = (p.width, p.height);
                self.apply(Command::AddPage { width, height });
                self.page = n;
            }
            if ui.add_enabled(n > 1, egui::Button::new("−").small()).on_hover_text("Delete this page").clicked() {
                self.apply(Command::DeletePage { page: self.page });
            }
            for i in 0..self.engine.doc.pages.len() {
                let name = &self.engine.doc.pages[i].name;
                let label = if name.is_empty() { format!("Page {}", i + 1) } else { format!("{}: {name}", i + 1) };
                let tab = ui.selectable_label(self.page == i, label).on_hover_text("Double-click to rename");
                if tab.double_clicked() {
                    self.edit.rename = Some((i, self.engine.doc.pages[i].name.clone()));
                }
                if tab.clicked() {
                    self.go_to_page(i);
                }
            }
            // The Document palette: every colour the drawing uses, as CorelDRAW keeps at the bottom.
            let rev = self.engine.rev();
            if self.fills.document.0 != rev {
                self.fills.document = (rev, curvexa_core::edit::colours_of(self.engine.doc.shapes()));
            }
            let room = ((ui.available_width() - 30.0) / 18.0).max(0.0) as usize;
            if room > 0 && !self.fills.document.1.is_empty() {
                ui.separator();
                ui.spacing_mut().item_spacing.x = 2.0;
                for col in self.fills.document.1.iter().copied().take(room).collect::<Vec<_>>() {
                    let hover = format!("Document palette: {}", self.colour_label(col));
                    self.swatch(ui, col, hover, matches!(col, Color::Spot { .. }));
                }
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        // A message stays 8 seconds after it last changed, then makes way for the tool hints
        // (the typing note stays while text is being typed). Something that went wrong shows in red
        // and stays a minute.
        let now = ui.input(|i| i.time);
        let wrong = self.status.contains("ould not") || self.status.contains(" failed");
        if self.status != self.status_seen.0 {
            self.status_seen = (self.status.clone(), now);
        } else if !self.status.is_empty() && self.text_edit.is_none() && now - self.status_seen.1 > if wrong { 60.0 } else { 8.0 } {
            self.status.clear();
            self.status_seen.0.clear();
        }
        if !self.status.is_empty() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        }
        use ui_style::{LINE, MUTED, TEXT};
        let small = |t: String| egui::RichText::new(t).size(11.5).color(MUTED);
        let sep = |ui: &mut egui::Ui| {
            let r = ui.allocate_exact_size(Vec2::new(9.0, 14.0), Sense::hover()).0;
            ui.painter().vline(r.center().x, r.y_range(), (1.0, LINE));
        };
        ui.horizontal(|ui| {
            let pos = self.cursor.map_or(String::new(), |p| format!("{:.2}, {:.2} mm", p.x / MM, p.y / MM));
            ui.add_sized([130.0, 16.0], egui::Label::new(small(pos)));
            sep(ui);
            let zoom = format!("{:.0}%", self.zoom * 100.0 * 72.0 / 96.0);
            if ui.add(egui::Button::new(egui::RichText::new(zoom).size(11.5)).small()).on_hover_text("Zoom: click to fit the page").clicked() {
                self.fit = true;
            }
            sep(ui);
            let doc = &self.engine.doc;
            let mut chips: Option<(Fill, Option<Stroke>)> = None;
            let what = match self.sel.as_slice() {
                [] => "No selection".to_string(),
                [id] => {
                    let s = doc.find(*id);
                    let layer = self.locate(*id).map_or(String::new(), |(p, l)| doc.pages[p].layers[l].name.clone());
                    chips = s.map(|s| (s.fill.clone(), s.stroke.clone()));
                    format!("{} on {layer}", s.map_or("Object", |s| doc.kind_name(s)))
                }
                many => format!("{} objects selected", many.len()),
            };
            ui.label(egui::RichText::new(what).size(11.5).color(TEXT));
            if self.opening.is_some() || self.tracing.is_some() || self.extras.converting.is_some() || !self.importing.is_empty() {
                sep(ui);
                ui.spinner();
            }
            // Messages and hints give way to the print check and the fill and outline at the right.
            let room = ui.available_width() - 500.0;
            let brief = |ui: &mut egui::Ui, t: egui::RichText| {
                if room > 60.0 {
                    ui.allocate_ui(Vec2::new(room, 16.0), |ui| ui.add(egui::Label::new(t).truncate()));
                }
            };
            if !self.status.is_empty() {
                sep(ui);
                let t = small(self.status.clone());
                brief(ui, if wrong { t.color(Color32::from_rgb(0xFF, 0x7A, 0x70)) } else { t });
            } else {
                // What the modifier keys do with this tool, as CorelDRAW's status bar hints.
                use canvas::Tool as T;
                let hint = match self.tool {
                    T::Pick => "Shift: add to selection \u{00B7} Ctrl: constrain \u{00B7} Alt: select inside",
                    T::Shape => "Drag a node, a handle or the curve \u{00B7} Shift or a box: more nodes \u{00B7} Double-click: add or delete a node",
                    T::Rect | T::Ellipse => "Ctrl: square or circle \u{00B7} Shift: draw from the centre",
                    T::InteractiveFill => "Drag across the object \u{00B7} Ctrl: radial \u{00B7} Double-click the arrow: add a colour \u{00B7} Right-click a colour: remove",
                    T::Transparency => "Drag across the object \u{00B7} Ctrl: radial",
                    T::Zoom => "Click to zoom in \u{00B7} Right-click to zoom out \u{00B7} Drag a box",
                    T::Text => "Click to type a line of text \u{00B7} Drag a box for paragraph text",
                    T::Pan => "Drag to move the view \u{00B7} The wheel scrolls, Ctrl+wheel zooms",
                    _ => "",
                };
                if !hint.is_empty() {
                    sep(ui);
                    brief(ui, small(ui_style::keys(hint)));
                }
            }
            // Live preflight, as CorelDRAW's status-bar warning: rerun once a second.
            // Limitation: time-based rerun; key it to a document revision if preflight gets slow.
            let now = ui.input(|i| i.time);
            if now - self.preflight_n.0 > 1.0 {
                let o = curvexa_io::press::PressOptions { bleed: self.engine.doc.bleed, ..Default::default() };
                self.preflight_n = (now, curvexa_io::press::preflight(&self.engine.doc, &o));
            }
            sep(ui);
            // The print check: problems (errors, warnings) in amber or red; notes (objects off the
            // page, on hidden layers ...) in grey, since they need no action. Hover lists them all.
            use curvexa_io::press::Severity;
            let issues = &self.preflight_n.1;
            let count = |s: Severity| issues.iter().filter(|i| i.severity == s).count();
            let (errors, warnings, notes) = (count(Severity::Error), count(Severity::Warning), issues.len() - count(Severity::Error) - count(Severity::Warning));
            let plural = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
            let (label, colour) = if errors > 0 {
                (format!("Print check: {}", plural(errors + warnings, "problem")), Color32::from_rgb(0xE5, 0x48, 0x4D))
            } else if warnings > 0 {
                (format!("Print check: {}", plural(warnings, "warning")), Color32::from_rgb(0xE5, 0xA0, 0x2D))
            } else if notes > 0 {
                (format!("Print check: {}", plural(notes, "note")), MUTED)
            } else {
                ("Print check: OK".to_string(), Color32::from_rgb(0x3C, 0xB3, 0x71))
            };
            let details = if issues.is_empty() {
                "Nothing that would stop this drawing printing well.".to_string()
            } else {
                let lines: Vec<String> = issues
                    .iter()
                    .map(|i| {
                        let kind = match i.severity {
                            Severity::Error => "Problem",
                            Severity::Warning => "Warning",
                            _ => "Note",
                        };
                        format!("{kind} (page {}): {}", i.page + 1, i.message)
                    })
                    .collect();
                lines.join("\n") + "\n\nClick to select the objects concerned; File > Export for Print shows the full check."
            };
            let resp = ui.add(egui::Button::new(egui::RichText::new(format!("\u{25CF} {label}")).size(11.5).color(colour)).small().frame(false)).on_hover_text(details);
            if resp.clicked() {
                // The objects the first finding is about, on its page, selected to look at.
                match issues.iter().find(|i| !i.ids.is_empty()) {
                    Some(i) => {
                        self.page = i.page;
                        self.sel = i.ids.clone();
                        self.status = i.message.clone();
                    }
                    None if !issues.is_empty() => self.press = Some(press_ui::PressDialog::new()),
                    None => {}
                }
            }
            // The selection's fill and outline, as CorelDRAW shows them at the right.
            if let Some((fill, stroke)) = chips {
                self.status_chips(ui, &fill, &stroke);
            }
        });
    }
}

impl App {
    /// The mouse and keys of a test script (CURVEXA_SHOT) in place of the real mouse.
    fn scripted(&self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let (script, n) = (shot_script(), ctx.cumulative_frame_nr());
        if script.is_empty() {
            return;
        }
        // (A click stays one where a frame takes long, without a graphics card.)
        ctx.options_mut(|o| o.input_options.max_click_duration = 60.0);
        // Only the script moves the mouse: a real one over the window would spoil the run.
        raw.events.retain(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } | egui::Event::MouseMoved(_) | egui::Event::PointerGone | egui::Event::Zoom(_)));
        if n < 4 {
            return;
        }
        // "drop:<file>": a file dropped where the mouse is; "hover:<file>" at the end: held over the window.
        if let Some(held) = script.last().and_then(|l| l.strip_prefix("hover:")).filter(|_| (n - 4) / 6 + 1 >= script.len() as u64) {
            raw.hovered_files = vec![egui::HoveredFile { path: Some(held.into()), ..Default::default() }];
            return;
        }
        let Some(item) = script.get(((n - 4) / 6) as usize) else { return };
        if let Some(file) = item.strip_prefix("drop:") {
            if (n - 4) % 6 == 1 {
                raw.dropped_files = vec![std::sync::Arc::new(import_ui::Dropped(file.into()))];
            }
            return;
        }
        // "text:<words>" types them; "wait:<seconds>" gives work on other threads time.
        if let Some(words) = item.strip_prefix("text:") {
            if (n - 4) % 6 == 1 {
                raw.events.push(egui::Event::Text(words.into()));
            }
            return;
        }
        if let Some(s) = item.strip_prefix("wait:") {
            if (n - 4) % 6 == 1 {
                std::thread::sleep(std::time::Duration::from_secs_f64(s.parse().unwrap_or(1.0)));
            }
            return;
        }
        // "key:ctrl+1", "key:alt+2", "key:delete": a key press (letters, digits, delete, escape).
        if let Some(chord) = item.strip_prefix("key:") {
            if (n - 4) % 6 == 1 {
                let parts: Vec<&str> = chord.split('+').collect();
                let has = |m: &str| parts.contains(&m);
                let modifiers = egui::Modifiers { ctrl: has("ctrl"), command: has("ctrl"), alt: has("alt"), shift: has("shift"), ..Default::default() };
                let name = parts.last().copied().unwrap_or("");
                if let Some(key) = egui::Key::from_name(name).or_else(|| egui::Key::from_name(&name.to_uppercase())) {
                    raw.events.push(egui::Event::ModifiersChanged(modifiers));
                    raw.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
                    raw.events.push(egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
                }
            } else if (n - 4) % 6 == 3 {
                raw.events.push(egui::Event::ModifiersChanged(egui::Modifiers::default()));
            }
            return;
        }
        let pt = |s: &str| {
            let mut v = s.split(',').filter_map(|v| v.trim().parse::<f32>().ok());
            Some(egui::pos2(v.next()?, v.next()?))
        };
        let (from, to) = item.split_once('>').unwrap_or((item, item));
        let (Some(a), Some(b)) = (pt(from), pt(to)) else { return };
        let (double, drag) = (item.ends_with(",d"), a != b);
        // ",c" holds Ctrl for the click.
        if item.ends_with(",c") {
            let on = (n - 4) % 6 < 5;
            raw.events.push(egui::Event::ModifiersChanged(egui::Modifiers { ctrl: on, command: on, ..Default::default() }));
        }
        let button = if item.ends_with(",r") { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
        let press = |pos, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        match (n - 4) % 6 {
            0 => raw.events.push(egui::Event::PointerMoved(a)),
            1 => raw.events.push(press(a, true)),
            2 if drag => raw.events.push(egui::Event::PointerMoved(a + (b - a) * 0.5)),
            2 => raw.events.push(press(a, false)),
            3 if drag => raw.events.push(egui::Event::PointerMoved(b)),
            3 if double => raw.events.push(press(a, true)),
            4 if drag => {
                // ",R": the right button pressed and let go in the middle of the drag.
                if item.ends_with(",R") {
                    raw.events.extend([true, false].map(|pressed| egui::Event::PointerButton { pos: b, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() }));
                }
                raw.events.push(press(b, false))
            }
            4 if double => raw.events.push(press(a, false)),
            _ => {}
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.scripted(ctx, raw);
        if cfg!(windows) {
            clip::key_events(&mut raw.events, self.clip.on);
        }
        self.canvas_events(ctx, &mut raw.events);
    }

    /// What must happen even while the window is minimised, when nothing is drawn and `ui` is
    /// not called: closing (it asks about unsaved work) and a screen capture falling due.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_clip(ctx);
        #[cfg(target_os = "macos")]
        {
            let (file, quit) = mac::asked(ctx, self.dirty());
            if let Some(p) = file.filter(|_| self.confirm_discard()) {
                self.files.welcome = false;
                self.open_path_bg(p);
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            if quit {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        self.capture_due(ctx);
        if let Some(since) = self.close_when_back {
            // Not in the first redraw after coming back: Windows shows no dialog until that one
            // is finished, and it would wait for the dialog's answer.
            if ctx.input(|i| i.viewport().minimized) == Some(true) {
                self.close_when_back = Some(std::time::Instant::now());
            } else if since.elapsed().as_millis() > 300 {
                self.close_when_back = None;
                if self.confirm_discard() {
                    self.updates.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.dirty() && !self.updates.closing && ctx.input(|i| i.viewport().minimized) == Some(true) {
                // Comes back first, then asks: asked while minimised, the question can sit unseen
                // behind other windows.
                for c in [egui::ViewportCommand::CancelClose, egui::ViewportCommand::Minimized(false), egui::ViewportCommand::Focus] {
                    ctx.send_viewport_cmd(c);
                }
                self.close_when_back = Some(std::time::Instant::now());
                ctx.request_repaint();
            } else if self.exporting() && !self.updates.closing {
                // The files would be lost half-way.
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.status = "Still exporting: close Curvexa when it is done".into();
            } else if self.extras.converting.is_some() && !self.updates.closing {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.extras.converter.get_or_insert_with(wizards_ui::Converter::new);
                self.status = "Still converting files: press Stop in the File Converter to end that".into();
            } else if self.updates.closing || self.confirm_discard() {
                // A normal close: no recovery needed next time.
                files_ui::closing();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui_style::set_centre(ctx.content_rect().center());
        screenshot_tick(&ctx);
        self.poll_open(&ctx);
        self.poll_import(&ctx);
        self.poll_trace(&ctx);
        // Screenshot mode: CURVEXA_SHOT_SELECT=<object id> selects it first (to show the property bar).
        if ctx.cumulative_frame_nr() == 2 {
            if let Some(id) = std::env::var("CURVEXA_SHOT_SELECT").ok().and_then(|v| v.parse().ok()) {
                self.sel = vec![id];
            }
            // CURVEXA_SHOT_TOOL=<toolbox label> picks a tool; CURVEXA_SHOT_OPEN=fill|pen|updates|export|new|para opens that window (pdf: the question a PDF is opened with).
            if let Some(t) = std::env::var("CURVEXA_SHOT_TOOL").ok().and_then(|v| TOOLS.iter().find(|t| t.1.eq_ignore_ascii_case(&v))) {
                self.set_tool(t.0);
            }
            match std::env::var("CURVEXA_SHOT_OPEN").as_deref() {
                Ok("fill") => self.open_fill_dialog(),
                Ok("pen") => self.open_pen_dialog(),
                Ok("updates") => self.check_for_updates(),
                Ok("export") => self.export_any(),
                Ok("new") => self.new_document(),
                Ok("para") => self.text_tools.para_window = true,
                // convert=<folder>|<folder>
                Ok(v) if let Some((from, to)) = v.strip_prefix("convert=").and_then(|v| v.split_once('|')) => {
                    self.extras.converter = Some(wizards_ui::Converter::between(from.into(), to.into()));
                }
                _ => {}
            }
        }

        // A property edit or drag ends when nothing is held and no field has focus.
        let idle = !ctx.input(|i| i.pointer.any_down()) && ctx.memory(|m| m.focused().is_none());
        if self.engine.previewing() && idle && matches!(self.drag, Drag::None) && !self.fill_dialog_open() {
            self.engine.commit();
        }

        // Keep indices and selection valid after undo, page deletion and so on.
        self.stay_on_a_page();
        let page = &self.engine.doc.pages[self.page];
        self.sel.retain(|&id| page.layers.iter().any(|l| l.shapes.iter().any(|s| s.id == id)));
        if self.sel != self.pivot_for {
            // A new selection gets its centre as the pivot again.
            (self.pivot, self.pivot_for) = (None, self.sel.clone());
            if self.sel.is_empty() {
                self.rotate_mode = false;
            }
        }

        let name = self.path.as_ref().and_then(|p| p.file_name()).map_or("Untitled".into(), |n| n.to_string_lossy().into_owned());
        let title = format!("{}{name} - Curvexa", if self.dirty() { "*" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        self.check_text_edit();
        self.text_keys(&ctx);
        self.shortcuts(&ctx);

        if self.view.full {
            egui::CentralPanel::no_frame().show(ui, |ui| self.full_preview(ui));
            return;
        }
        use ui_style::{bar, BG, PANEL};
        egui::Panel::top("menu").frame(bar(BG, 8, 3)).show(ui, |ui| self.menu(ui));
        if self.view.workspace.property_bar {
            egui::Panel::top("props").frame(bar(PANEL, 10, 6)).show(ui, |ui| self.property_bar(ui));
        }
        if self.view.workspace.status {
            egui::Panel::bottom("status").frame(bar(BG, 10, 4)).show(ui, |ui| self.status_bar(ui));
        }
        if self.view.workspace.page_tabs {
            egui::Panel::bottom("pages").frame(bar(PANEL, 8, 4)).show(ui, |ui| self.page_tabs(ui));
        }
        let tools = if self.view.workspace.toolbox_right { egui::Panel::right("tools") } else { egui::Panel::left("tools") };
        tools.resizable(false).exact_size(46.0).frame(bar(PANEL, 0, 0)).show(ui, |ui| self.toolbox_ui(ui));
        if self.view.workspace.palette {
            egui::Panel::right("palette").resizable(false).exact_size(14.0 + self.fills.columns as f32 * 18.0).frame(bar(ui_style::BG, 6, 0)).show(ui, |ui| self.palette(ui));
        }
        if self.view.workspace.objects {
            let docker = if self.view.workspace.docker_left { egui::Panel::left("objects") } else { egui::Panel::right("objects") };
            docker.default_size(240.0).frame(bar(PANEL, 8, 8)).show(ui, |ui| self.objects_docker(ui));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            self.canvas_ui(ui);
            self.drops(ui, rect);
        });
        self.ink_dialog_ui(&ctx);
        self.shades_popup(&ctx);
        self.fill_dialog_ui(&ctx);
        self.pen_dialog_ui(&ctx);
        self.about_ui(&ctx);
        self.press_ui(&ctx);
        self.prepress_dialogs(&ctx);
        self.bitmap_dialogs_ui(&ctx);
        self.script_ui(&ctx);
        self.ai_ui(&ctx);
        self.code_ui(&ctx);
        self.cut_ui(&ctx);
        self.edit_windows(&ctx);
        self.shaping_windows(&ctx);
        self.presets_window(&ctx);
        self.view_windows(&ctx);
        self.extras_windows(&ctx);
        self.page_sorter(&ctx);
        self.thesaurus_window(&ctx);
        self.updates_window(&ctx);
        self.options_window(&ctx);
        self.encode_window(&ctx);
        self.palette_window(&ctx);
        self.objects_windows(&ctx);
        self.transformations_window(&ctx);
        self.text_windows(&ctx);
        self.files_windows(&ctx);
        self.export_window(&ctx);
        self.pdf_window(&ctx);
        self.library_windows(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::Shape;

    #[test]
    fn a_picture_opens_on_a_page_of_its_size() {
        let p = std::env::temp_dir().join(format!("curvexa-picture-{}.PNG", std::process::id()));
        std::fs::write(&p, curvexa_trace::Bitmap { w: 40, h: 20, rgba: vec![90; 3200] }.png()).unwrap();
        let (doc, save, _) = load_any(&p, &Default::default()).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!((doc.pages[0].width, doc.pages[0].height, doc.shapes().count()), (30.0, 15.0, 1));
        // Save never writes a drawing over the picture.
        assert!(save.is_none() && doc.find(doc.next_id - 1).is_some());
    }

    #[test]
    fn a_new_drawing_keeps_the_settings() {
        let mut app = App::default();
        (app.nudge, app.wheel_zooms, app.autosave_secs, app.text_tools.quick, app.extras.hints) = (9.0, true, 300, false, false);
        app.clipboard_inks = vec![curvexa_core::Ink { id: 3, name: "Gold".into(), cmyk: [0.0; 4] }];
        app.text_tools.rules = vec![("a".into(), "b".into())];
        app.reset(Document::default(), None);
        assert!((app.nudge - 9.0).abs() < 1e-9 && app.wheel_zooms && app.autosave_secs == 300 && !app.text_tools.quick && !app.extras.hints);
        assert_eq!((app.clipboard_inks.len(), app.text_tools.rules.len()), (1, 1));
        assert!(!app.dirty());
    }

    #[test]
    fn saved_names_get_their_ending() {
        let dir = std::env::temp_dir().join(format!("curvexa-ending-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let end = |n: &str| super::with_ending(dir.join(n), &["cvx"], "cvx").map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        assert_eq!(end("map.CVX").as_deref(), Ok("map.CVX"));
        assert_eq!(end("fig 1.2").as_deref(), Ok("fig 1.2.cvx"));
        std::fs::write(dir.join("map.cvx"), "x").unwrap();
        assert!(end("map").is_err(), "never replaces a file unasked");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn spot_inks_travel_with_copied_objects() {
        let mut app = App::default();
        let pms = app.apply(Command::AddInk { name: "PANTONE 286 C".into(), cmyk: [1.0, 0.75, 0.0, 0.0] })[0] as u32;
        let id = rect_at(&mut app, 10.0, 10.0, 20.0);
        let blue = app.engine.doc.ink(pms).unwrap().at(0.5);
        app.apply(Command::SetFill { id, fill: Fill::Solid(blue) });
        app.sel = vec![id];
        app.copy();
        // Another document that already has a different ink first.
        let mut other = Engine::new(Document::default());
        other.apply(Command::AddInk { name: "Gold".into(), cmyk: [0.0, 0.2, 0.8, 0.2] }).unwrap();
        app.engine = other;
        app.paste();
        let doc = &app.engine.doc;
        assert_eq!(doc.inks.len(), 2);
        let here = doc.inks.iter().find(|i| i.name == "PANTONE 286 C").unwrap().id;
        assert_ne!(here, pms, "renumbered");
        assert_eq!(app.sel.len(), 1, "only the pasted object is selected");
        assert!(matches!(doc.find(app.sel[0]).unwrap().fill, Fill::Solid(Color::Spot { ink, .. }) if ink == here));
        // Pasting again reuses the ink by name.
        app.paste();
        assert_eq!(app.engine.doc.inks.len(), 2);
    }

    /// Shows one frame with these events, as the window does.
    fn frame(app: &mut App, ctx: &egui::Context, mut events: Vec<egui::Event>) {
        app.canvas_events(ctx, &mut events);
        let mut out = ctx.run_ui(egui::RawInput { events, focused: true, ..Default::default() }, |ui| {
            let ctx = ui.ctx().clone();
            app.text_keys(&ctx);
            app.shortcuts(&ctx);
            let _ = ui.button("the first thing Tab would go to");
        });
        out.textures_delta.clear();
    }

    fn press(key: Key, modifiers: Modifiers) -> Vec<egui::Event> {
        vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
    }

    #[test]
    fn tab_goes_through_the_objects_and_types_in_text() {
        let (mut app, ctx) = (App::default(), egui::Context::default());
        // Nothing to select: Tab is the toolkit's, for using the program by keys alone.
        frame(&mut app, &ctx, press(Key::Tab, Modifiers::NONE));
        assert!(ctx.egui_wants_keyboard_input());
        frame(&mut app, &ctx, press(Key::Escape, Modifiers::NONE));
        let ids = [rect_at(&mut app, 0.0, 0.0, 10.0), rect_at(&mut app, 20.0, 0.0, 10.0), rect_at(&mut app, 40.0, 0.0, 10.0)];
        app.sel.clear();
        for want in [2, 1, 0, 2] {
            frame(&mut app, &ctx, press(Key::Tab, Modifiers::NONE));
            assert_eq!(app.sel, [ids[want]]);
        }
        frame(&mut app, &ctx, press(Key::Tab, Modifiers::SHIFT));
        assert_eq!(app.sel, [ids[0]]);
        // The keys still work after it.
        frame(&mut app, &ctx, press(Key::Delete, Modifiers::NONE));
        assert!(app.engine.doc.find(ids[0]).is_none());
        // Ctrl+Enter takes the keyboard to the controls all the same, and Esc back: with what was selected.
        app.sel = vec![ids[1]];
        frame(&mut app, &ctx, press(Key::Enter, Modifiers::COMMAND));
        assert!(ctx.egui_wants_keyboard_input());
        frame(&mut app, &ctx, press(Key::Escape, Modifiers::NONE));
        assert!(!ctx.egui_wants_keyboard_input() && app.sel == [ids[1]]);
        frame(&mut app, &ctx, press(Key::Escape, Modifiers::NONE));
        assert!(app.sel.is_empty());
        // While typing it is a tab, in its place among the letters.
        app.tool = Tool::Text;
        app.text_click(kurbo::Point::new(100.0, 100.0));
        let words = |t: &str| vec![egui::Event::Text(t.into())];
        frame(&mut app, &ctx, [words("Fe"), press(Key::Tab, Modifiers::NONE), words("Ni")].concat());
        frame(&mut app, &ctx, words("!"));
        assert!(matches!(&app.engine.doc.find(app.sel[0]).unwrap().geometry, Geometry::Text { text, .. } if text == "Fe\tNi!"));
    }

    #[test]
    fn copies_left_while_dragging() {
        let (mut app, ctx) = (App::default(), egui::Context::default());
        let id = rect_at(&mut app, 0.0, 0.0, 10.0);
        let at = |app: &App| { let mut v: Vec<f64> = app.engine.doc.shapes().map(|s| s.bbox().x0).collect(); v.sort_by(f64::total_cmp); v };
        // The plus of the number pad: a copy in place, selected.
        app.sel = vec![id];
        frame(&mut app, &ctx, press(Key::Plus, Modifiers::NONE));
        assert!(at(&app) == [0.0, 0.0] && app.sel.len() == 1 && app.sel[0] != id);
        app.engine.undo();
        app.sel = vec![id];
        // Space in the middle of a move leaves one there, and the move goes on.
        let button = |button, pressed| egui::Event::PointerButton { pos: egui::pos2(5.0, 5.0), button, pressed, modifiers: Modifiers::NONE };
        let (left, right) = (egui::PointerButton::Primary, egui::PointerButton::Secondary);
        frame(&mut app, &ctx, vec![button(left, true)]);
        app.drag = Drag::Move(kurbo::Point::ZERO);
        let drag = |app: &mut App, x: f64| { let cmd = app.each(|id| Command::Transform { id, by: Affine::translate((x, 0.0)) }); app.preview(cmd) };
        drag(&mut app, 30.0);
        frame(&mut app, &ctx, press(Key::Space, Modifiers::NONE));
        assert_eq!((app.tool, at(&app)), (Tool::Pick, vec![0.0, 30.0]));
        drag(&mut app, 60.0);
        assert_eq!(at(&app), [30.0, 60.0]);
        // The right button pressed in it: the original stays. The toolkit never hears of it.
        frame(&mut app, &ctx, vec![button(right, true), button(right, false)]);
        assert!(app.leave_original && !ctx.input(|i| i.pointer.secondary_down() || i.pointer.any_released()));
        app.end_drag(kurbo::Point::new(60.0, 0.0), false, false, false);
        assert_eq!(at(&app), [0.0, 30.0, 60.0]);
        assert!(!app.leave_original && app.sel != [id] && app.engine.doc.find(id).unwrap().bbox().x0 == 0.0);
        assert!(app.engine.undo() && at(&app) == [0.0, 30.0]);
    }

    fn rect_at(app: &mut App, x: f64, y: f64, w: f64) -> ShapeId {
        let mut s = Shape::new(Geometry::Rect { w, h: w, radius: 0.0 }, Affine::translate((x, y)));
        s.fill = Fill::Solid(Color::BLACK);
        app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0]
    }

    #[test]
    fn editing_commands() {
        let mut app = App::default();
        let a = rect_at(&mut app, 10.0, 10.0, 20.0);
        let b = rect_at(&mut app, 50.0, 40.0, 20.0);
        let c = rect_at(&mut app, 200.0, 5.0, 20.0);
        let bbox = |app: &App, id| app.engine.doc.find(id).unwrap().bbox();

        // Align left to the last selected (c).
        app.sel = vec![a, b, c];
        app.align(Align::Left);
        assert_eq!((bbox(&app, a).x0, bbox(&app, b).x0), (200.0, 200.0));
        app.engine.undo();

        // Distribute: middle centre goes halfway between the outer two.
        app.distribute(true, Some(0.5));
        assert_eq!(bbox(&app, b).center().x, (20.0 + 210.0) / 2.0);
        app.engine.undo();
        // Left edges; then equal gaps between objects of different widths.
        app.distribute(true, Some(0.0));
        assert_eq!(bbox(&app, b).x0, (bbox(&app, a).x0 + bbox(&app, c).x0) / 2.0);
        app.engine.undo();
        app.distribute(true, None);
        let [l, m, r] = [a, b, c].map(|i| bbox(&app, i));
        assert!(((m.x0 - l.x1) - (r.x0 - m.x1)).abs() < 1e-9);
        app.engine.undo();

        // Weld a and b (they do not touch): one object with two subpaths, b's style.
        app.sel = vec![a, b];
        app.shaping("weld");
        assert_eq!(app.sel, vec![b]);
        assert!(app.engine.doc.find(a).is_none());
        // Break apart gives two objects back.
        app.break_apart();
        assert_eq!(app.sel.len(), 2);
        app.engine.undo();
        app.engine.undo();

        // Trim: overlapping squares, target loses the overlap area.
        let d = rect_at(&mut app, 20.0, 20.0, 20.0);
        app.sel = vec![a, d];
        app.shaping("trim");
        let area = kurbo::Shape::area(&app.engine.doc.find(d).unwrap().to_path()).abs();
        assert!((area - (400.0 - 100.0)).abs() < 1e-3, "{area}");

        // Copy and paste in place adds new objects; group then ungroup restores them.
        app.sel = vec![a, c];
        app.copy();
        app.paste();
        let pasted = app.sel.clone();
        assert_eq!(pasted.len(), 2);
        assert_eq!(bbox(&app, pasted[0]), bbox(&app, a));
        app.group();
        assert_eq!(app.sel.len(), 1);
        app.ungroup();
        assert_eq!(app.sel, pasted);

        // PowerClip: place, refuse lossy commands on it, extract.
        app.sel = vec![c, a];
        app.place_inside();
        assert_eq!(app.sel, vec![a]);
        let before = app.engine.doc.clone();
        app.to_curves();
        app.break_apart();
        app.sel = vec![b, a];
        app.shaping("weld");
        app.combine();
        assert_eq!(app.engine.doc, before, "outline commands left the PowerClip alone");
        app.sel = vec![a];
        app.extract_contents();
        assert_eq!(app.sel, vec![c]);
    }
}

#[cfg(test)]
mod outline_tests {
    use super::*;

    #[test]
    fn outline_edits_change_only_their_own_property() {
        let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
        let thin = Some(Stroke::solid(Color::BLACK, 0.5));
        let thick = Some(Stroke { cap: Cap::Round, ..Stroke::solid(red, 4.0) });

        // A dash change keeps each object's own width, colour and cap.
        let dash = OutlineEdit::Dash(vec![4.0, 2.0]);
        let (a, b) = (dash.apply(thin.clone()).unwrap(), dash.apply(thick.clone()).unwrap());
        assert_eq!((a.width, a.color, a.dash.clone()), (0.5, Color::BLACK, vec![4.0, 2.0]));
        assert_eq!((b.width, b.color, b.cap, b.dash.clone()), (4.0, red, Cap::Round, vec![4.0, 2.0]));

        // Objects without an outline stay without one, except when switching outlines on.
        assert_eq!(dash.apply(None), None);
        assert_eq!(OutlineEdit::On(true).apply(None), Some(Stroke::solid(Color::BLACK, 0.5)));
        assert_eq!(OutlineEdit::On(false).apply(thick.clone()), None);
        assert_eq!(OutlineEdit::On(true).apply(thick.clone()), thick, "already on: unchanged");

        // Arrowheads: added at the chosen end, scaled with later width changes.
        let with_end = OutlineEdit::Arrow { start: false, on: true }.apply(thick.clone()).unwrap();
        assert!(with_end.start_arrow.is_none() && with_end.end_arrow.is_some());
        let len = |s: &Stroke| kurbo::Shape::bounding_box(&s.end_arrow.as_ref().unwrap().head).width();
        let doubled = OutlineEdit::Width(8.0).apply(Some(with_end.clone())).unwrap();
        assert!((len(&doubled) - 2.0 * len(&with_end)).abs() < 1e-9);
        let off = OutlineEdit::Arrow { start: false, on: false }.apply(Some(with_end)).unwrap();
        assert!(off.end_arrow.is_none());
    }

    #[test]
    fn dash_presets_are_recognised() {
        for (name, d) in DASHES {
            let st = OutlineEdit::Dash(d.to_vec()).apply(Some(Stroke::solid(Color::BLACK, 1.0))).unwrap();
            assert_eq!(DASHES.iter().find(|(_, x)| *x == st.dash.as_slice()).map(|(n, _)| n), Some(name));
        }
    }

    #[test]
    fn shadow_edits_change_only_their_own_property() {
        use curvexa_core::Shadow;
        let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
        let soft = Some(Shadow { color: red, blur: 9.0, ..Shadow::default() });
        assert_eq!(ShadowEdit::On(true).apply(None), Some(Shadow::default()));
        assert_eq!(ShadowEdit::On(true).apply(soft.clone()), soft, "already on: unchanged");
        assert_eq!(ShadowEdit::On(false).apply(soft.clone()), None);
        assert_eq!(ShadowEdit::Blur(2.0).apply(None), None, "no shadow stays none");
        let moved = ShadowEdit::Offset(1.0, -3.0).apply(soft.clone()).unwrap();
        assert_eq!((moved.dx, moved.dy, moved.blur, moved.color), (1.0, -3.0, 9.0, red));
        assert_eq!(ShadowEdit::Opacity(1.7).apply(soft).unwrap().opacity, 1.0);
    }
}
