//! Views and the workspace: full-screen preview, pixel view, the View
//! Manager, baseline and pixel grids, workspaces (which tools and panels show),
//! the keyboard shortcut editor, and label sheets (Layout > Labels).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::canvas::Tool;
use crate::shapes_ui::TfTab;
use crate::{App, MM, TOOLS};
use curvexa_core::{Command, Geometry, Shape};
use eframe::egui::{self, Key};
use crate::ui_style::DragValue;
use serde::{Deserialize, Serialize};

/// Things a keyboard shortcut can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    New,
    Open,
    Save,
    SaveAs,
    CommandPalette,
    Import,
    Print,
    Undo,
    Redo,
    Repeat,
    Cut,
    Copy,
    Paste,
    Duplicate,
    Group,
    Ungroup,
    Combine,
    BreakApart,
    ToCurves,
    OutlineToObject,
    Find,
    FullScreen,
    ViewManager,
    ZoomToPage,
    ZoomIn,
    ZoomOut,
    ActualSize,
    ZoomToSelection,
    ZoomToAll,
    Export,
    PixelView,
    ShapeTool,
    EditFill,
    OutlinePen,
    FreehandTool,
    RectTool,
    EllipseTool,
    PolygonTool,
    TextTool,
    ZoomTool,
    PanTool,
    SpiralTool,
    GraphPaperTool,
    InteractiveFillTool,
    MeshFillTool,
    ArtMediaTool,
    SmartDrawTool,
    LiveSketchTool,
    EraserTool,
    EnvelopeTool,
    ContourTool,
    PreviousPage,
    NextPage,
    StepRepeat,
    MoveExactly,
    RotateExactly,
    ScaleExactly,
    SizeExactly,
    JoinCurves,
    TypeIntoText,
    TextProperties,
    ConvertText,
    Bullets,
    InsertCharacter,
    SpellCheck,
    Brightness,
    HueSaturation,
    ColourBalance,
    SymbolManager,
    Styles,
    SnapToObjects,
    SnapOff,
    SmartGuides,
    Wireframe,
}

/// A key with Ctrl / Shift / Alt, written like "Ctrl+Shift+Q".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Binding {
    fn new(s: &str) -> Binding {
        Binding::parse(s).unwrap_or_else(|| panic!("bad default binding {s}"))
    }

    pub fn parse(s: &str) -> Option<Binding> {
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let (key, mods) = parts.split_last()?;
        let has = |m: &str| mods.iter().any(|x| x.eq_ignore_ascii_case(m));
        Some(Binding { key: Key::from_name(key)?, ctrl: has("Ctrl") || has("Cmd"), shift: has("Shift"), alt: has("Alt") })
    }

    pub fn text(&self) -> String {
        let mut s = String::new();
        for (on, n) in [(self.ctrl, if cfg!(target_os = "macos") { "Cmd+" } else { "Ctrl+" }), (self.shift, "Shift+"), (self.alt, "Alt+")] {
            if on {
                s.push_str(n);
            }
        }
        s + self.key.name()
    }

    /// Whether the key was pressed, with these modifiers and no others; takes the press.
    fn pressed(&self, i: &mut egui::InputState) -> bool {
        // Signs and digits may need Shift to be typed at all (+ on many keyboards).
        let plain = self.key.symbol_or_name().starts_with(|c: char| c.is_ascii_alphabetic());
        let n = i.events.len();
        i.events.retain(|e| !matches!(e, egui::Event::Key { key, pressed: true, modifiers: m, .. }
            if *key == self.key && m.command == self.ctrl && m.ctrl <= m.command && m.alt == self.alt && (m.shift == self.shift || m.shift && !plain)));
        i.events.len() < n
    }
}

pub const ACTIONS: [(Action, &str, &[&str]); 74] = [
    (Action::New, "New document", &["Ctrl+N"]),
    (Action::Open, "Open", &["Ctrl+O"]),
    (Action::Save, "Save", &["Ctrl+S"]),
    (Action::SaveAs, "Save As", &["Ctrl+Shift+S"]),
    (Action::CommandPalette, "Command Palette", &["Ctrl+Shift+P"]),
    (Action::Import, "Import", &["Ctrl+I"]),
    (Action::Print, "Print", &["Ctrl+P"]),
    (Action::Undo, "Undo", &["Ctrl+Z", "Alt+Backspace"]),
    (Action::Redo, "Redo", &["Ctrl+Y", "Ctrl+Shift+Z"]),
    (Action::Repeat, "Repeat", &["Ctrl+R"]),
    (Action::Cut, "Cut", &["Ctrl+X"]),
    (Action::Copy, "Copy", &["Ctrl+C"]),
    (Action::Paste, "Paste", &["Ctrl+V"]),
    (Action::Duplicate, "Duplicate", &["Ctrl+D"]),
    (Action::Group, "Group", &["Ctrl+G"]),
    (Action::Ungroup, "Ungroup", &["Ctrl+U"]),
    (Action::Combine, "Combine", &["Ctrl+L"]),
    (Action::BreakApart, "Break Apart", &["Ctrl+K"]),
    (Action::ToCurves, "Convert to Curves", &["Ctrl+Q"]),
    (Action::OutlineToObject, "Convert Outline to Object", &["Ctrl+Shift+Q"]),
    (Action::Find, "Find and Replace", &["Ctrl+F"]),
    (Action::FullScreen, "Full-screen Preview", &["F9"]),
    (Action::ViewManager, "View Manager", &["Ctrl+F2"]),
    (Action::ZoomToPage, "Zoom to Page", &["Shift+F4"]),
    (Action::ZoomIn, "Zoom In", &["Ctrl+Plus", "Ctrl+Equals"]),
    (Action::ZoomOut, "Zoom Out", &["Ctrl+Minus", "F3"]),
    (Action::ActualSize, "Actual Size (100%)", &["Ctrl+0"]),
    (Action::ZoomToSelection, "Zoom to Selection", &["Shift+F2"]),
    (Action::ZoomToAll, "Zoom to All Objects", &["F4"]),
    (Action::Export, "Export", &["Ctrl+E"]),
    (Action::PixelView, "Pixel View", &[]),
    (Action::ShapeTool, "Shape tool", &["F10"]),
    (Action::EditFill, "Edit Fill", &["F11", "Shift+F11"]),
    (Action::OutlinePen, "Outline Pen", &["F12", "Shift+F12"]),
    (Action::FreehandTool, "Freehand tool", &["F5"]),
    (Action::RectTool, "Rectangle tool", &["F6"]),
    (Action::EllipseTool, "Ellipse tool", &["F7"]),
    (Action::PolygonTool, "Polygon tool", &["Y"]),
    (Action::TextTool, "Text tool", &["F8"]),
    (Action::ZoomTool, "Zoom tool", &["Z", "F2"]),
    (Action::PanTool, "Pan tool", &["H"]),
    (Action::SpiralTool, "Spiral tool", &["A"]),
    (Action::GraphPaperTool, "Graph Paper tool", &["D"]),
    (Action::InteractiveFillTool, "Interactive Fill tool", &["G"]),
    (Action::MeshFillTool, "Mesh Fill tool", &["M"]),
    (Action::ArtMediaTool, "Artistic Media tool", &["I"]),
    (Action::SmartDrawTool, "Smart Drawing tool", &["Shift+S"]),
    (Action::LiveSketchTool, "LiveSketch tool", &["S"]),
    (Action::EraserTool, "Eraser tool", &["X"]),
    (Action::EnvelopeTool, "Envelope tool", &["Ctrl+F7"]),
    (Action::ContourTool, "Contour tool", &["Ctrl+F9"]),
    (Action::PreviousPage, "Previous Page", &["PageUp"]),
    (Action::NextPage, "Next Page", &["PageDown"]),
    (Action::StepRepeat, "Step and Repeat", &["Ctrl+Shift+D"]),
    (Action::MoveExactly, "Transformations: Position", &["Alt+F7"]),
    (Action::RotateExactly, "Transformations: Rotate", &["Alt+F8"]),
    (Action::ScaleExactly, "Transformations: Scale and Mirror", &["Alt+F9"]),
    (Action::SizeExactly, "Transformations: Size", &["Alt+F10"]),
    (Action::JoinCurves, "Join Curves", &["Ctrl+Shift+J"]),
    (Action::TypeIntoText, "Type into the Selected Text", &["Ctrl+Shift+T"]),
    (Action::TextProperties, "Paragraph Formatting", &["Ctrl+T"]),
    (Action::ConvertText, "Convert Text (artistic, paragraph)", &["Ctrl+F8"]),
    (Action::Bullets, "Bullets", &["Ctrl+M"]),
    (Action::InsertCharacter, "Insert Character", &["Ctrl+F11"]),
    (Action::SpellCheck, "Spell Check", &["Ctrl+F12"]),
    (Action::Brightness, "Picture: Brightness and Contrast", &["Ctrl+B"]),
    (Action::HueSaturation, "Picture: Hue and Saturation", &["Ctrl+Shift+U"]),
    (Action::ColourBalance, "Picture: Colour Balance", &["Ctrl+Shift+B"]),
    (Action::SymbolManager, "Symbol Manager", &["Ctrl+F3"]),
    (Action::Styles, "Object Styles and Colour Styles", &["Ctrl+F5"]),
    (Action::SnapToObjects, "Snap to Objects", &["Alt+Z"]),
    // (Alt+Q is Convert to Curves on a Mac.)
    (Action::SnapOff, "Snapping Off", if cfg!(target_os = "macos") { &[] } else { &["Alt+Q"] }),
    (Action::SmartGuides, "Smart Guides", &["Shift+Alt+D", "Shift+Alt+A"]),
    (Action::Wireframe, "Wireframe and Back", &["Shift+F9"]),
];

pub fn default_keys() -> Vec<(Action, Vec<Binding>)> {
    ACTIONS.iter().map(|(a, _, b)| (*a, b.iter().map(|s| Binding::new(&crate::ui_style::keys(s))).collect())).collect()
}

fn settings_file(name: &str) -> Option<std::path::PathBuf> {
    Some(curvexa_core::dirs::config()?.join(name))
}

fn load_keys() -> Vec<(Action, Vec<Binding>)> {
    let saved: Option<Vec<(Action, Vec<String>)>> = settings_file("keys.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok());
    let mut keys = default_keys();
    for (a, list) in saved.unwrap_or_default() {
        if let Some(e) = keys.iter_mut().find(|e| e.0 == a) {
            e.1 = list.iter().filter_map(|s| Binding::parse(s)).collect();
        }
    }
    keys
}

fn save_settings<T: Serialize>(name: &str, v: &T) -> Result<(), String> {
    let p = settings_file(name).ok_or("no settings folder")?;
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(p, serde_json::to_string_pretty(v).unwrap()).map_err(|e| e.to_string())
}

/// Which tools and panels show.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    /// Toolbox entries by label; empty = all.
    pub tools: Vec<String>,
    pub objects: bool,
    pub palette: bool,
    pub status: bool,
    /// Toolbox on the right instead of the left.
    #[serde(default)]
    pub toolbox_right: bool,
    /// Objects docker on the left instead of the right.
    #[serde(default)]
    pub docker_left: bool,
    #[serde(default = "yes")]
    pub property_bar: bool,
    #[serde(default = "yes")]
    pub page_tabs: bool,
}

fn yes() -> bool {
    true
}

impl Workspace {
    pub fn shows(&self, label: &str) -> bool {
        self.tools.is_empty() || self.tools.iter().any(|t| t == label)
    }

    /// The toolbox in this workspace's order.
    pub fn toolbox(&self) -> Vec<(Tool, &'static str, &'static str)> {
        if self.tools.is_empty() {
            return TOOLS.to_vec();
        }
        self.tools.iter().filter_map(|n| TOOLS.iter().find(|t| t.1 == n).copied()).collect()
    }
}

pub fn builtin_workspaces() -> Vec<Workspace> {
    let ws = |name: &str, tools: &[&str], objects: bool| Workspace { name: name.into(), tools: tools.iter().map(|s| s.to_string()).collect(), objects, palette: true, status: true, toolbox_right: false, docker_left: false, property_bar: true, page_tabs: true };
    vec![
        ws("Default", &[], true),
        ws("Lite", &["Pick", "Shape", "Freehand", "Bézier", "Rectangle", "Ellipse", "Text", "Eyedropper"], false),
        ws("Illustration", &["Pick", "Shape", "Freehand", "Bézier", "Rectangle", "Ellipse", "Polygon", "Star", "Text", "Brushes", "LiveSketch", "Smart Fill", "Eraser", "Eyedropper", "3-pt Curve", "Spiral"], true),
        ws("Page Layout", &["Pick", "Shape", "Rectangle", "Ellipse", "Text", "Dimension", "Connector", "Graph Paper", "Eyedropper"], true),
        ws("Technical", &["Pick", "Shape", "Bézier", "Rectangle", "Ellipse", "Polygon", "Text", "Dimension", "Connector", "3-pt Rect", "3-pt Ellipse", "Free Transform"], true),
    ]
}

/// A label sheet: name, sheet size, label size, grid and margins (mm).
pub struct LabelSheet {
    pub name: &'static str,
    pub sheet: (f64, f64),
    pub label: (f64, f64),
    pub grid: (u32, u32),
    /// Left and top margins, then the distance from one label to the next across and down.
    pub left: f64,
    pub top: f64,
    pub pitch: (f64, f64),
}

const INCH: f64 = 25.4;

pub const LABELS: [LabelSheet; 7] = [
    LabelSheet { name: "Avery L7160 (A4, 21 address labels 63.5 × 38.1 mm)", sheet: (210.0, 297.0), label: (63.5, 38.1), grid: (3, 7), left: 7.2, top: 15.15, pitch: (66.04, 38.1) },
    LabelSheet { name: "Avery L7163 (A4, 14 labels 99.1 × 38.1 mm)", sheet: (210.0, 297.0), label: (99.1, 38.1), grid: (2, 7), left: 4.65, top: 15.15, pitch: (101.6, 38.1) },
    LabelSheet { name: "Avery L7165 (A4, 8 labels 99.1 × 67.7 mm)", sheet: (210.0, 297.0), label: (99.1, 67.7), grid: (2, 4), left: 4.65, top: 13.1, pitch: (101.6, 67.7) },
    LabelSheet { name: "Avery L7651 (A4, 65 mini labels 38.1 × 21.2 mm)", sheet: (210.0, 297.0), label: (38.1, 21.2), grid: (5, 13), left: 4.75, top: 10.7, pitch: (40.64, 21.2) },
    LabelSheet { name: "Avery 5160 (Letter, 30 address labels 1 × 2⅝ in)", sheet: (8.5 * INCH, 11.0 * INCH), label: (2.625 * INCH, 1.0 * INCH), grid: (3, 10), left: 0.1875 * INCH, top: 0.5 * INCH, pitch: (2.75 * INCH, 1.0 * INCH) },
    LabelSheet { name: "Avery 5163 (Letter, 10 shipping labels 2 × 4 in)", sheet: (8.5 * INCH, 11.0 * INCH), label: (4.0 * INCH, 2.0 * INCH), grid: (2, 5), left: 0.15625 * INCH, top: 0.5 * INCH, pitch: (4.1875 * INCH, 2.0 * INCH) },
    LabelSheet { name: "Avery 5164 (Letter, 6 labels 3⅓ × 4 in)", sheet: (8.5 * INCH, 11.0 * INCH), label: (4.0 * INCH, 10.0 / 3.0 * INCH), grid: (2, 3), left: 0.15625 * INCH, top: 0.5 * INCH, pitch: (4.1875 * INCH, 10.0 / 3.0 * INCH) },
];

#[derive(Clone, Debug, PartialEq)]
pub struct SavedView {
    pub name: String,
    pub page: usize,
    pub zoom: f64,
    pub pan: egui::Vec2,
}

pub struct ViewState {
    pub full: bool,
    pub pixel: bool,
    /// Baseline grid spacing (points) when shown.
    pub baseline: Option<f64>,
    pub pixel_grid: bool,
    /// The bleed limit drawn around the page (View > Bleed).
    pub bleed: bool,
    /// View > Page > Printable Area: the default printer's paper width and height, the
    /// printable part's left and top offsets, and its width and height (points).
    pub printable: Option<[f64; 6]>,
    /// The document grid drawn as dots rather than lines.
    pub dot_grid: bool,
    /// Facing pages: the other page of the spread drawn beside this one (page 1 alone on the right).
    pub facing: bool,
    /// How objects are drawn on the canvas (View > Enhanced, Draft, Wireframe, Simple Wireframe).
    pub display: Display,
    /// Full-screen preview of the selected objects only.
    pub preview_selected: bool,
    /// Marks for spaces, tabs and paragraph ends in text.
    pub nonprinting: bool,
    pub views: Vec<SavedView>,
    pub manager: bool,
    pub keys: Vec<(Action, Vec<Binding>)>,
    pub keys_window: bool,
    /// The action waiting for its new key.
    pub capturing: Option<Action>,
    pub workspace: Workspace,
    pub workspace_window: bool,
    /// Layout > Labels: the chosen sheet.
    pub labels: Option<usize>,
    /// View > Guidelines > Guidelines Setup.
    pub guides_window: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        let workspace = settings_file("workspace.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| builtin_workspaces().remove(0));
        ViewState { full: false, pixel: false, baseline: None, pixel_grid: false, bleed: false, printable: None, dot_grid: false, facing: false, display: Display::Enhanced, preview_selected: false, nonprinting: false, views: vec![], manager: false, keys: load_keys(), keys_window: false, capturing: None, workspace, workspace_window: false, labels: None, guides_window: false }
    }
}

impl App {
    pub fn run_action(&mut self, a: Action) {
        match a {
            Action::New => self.new_document(),
            Action::Open => self.open_dialog(),
            Action::Save => self.save(false),
            Action::SaveAs => self.save(true),
            Action::CommandPalette => self.palette.show(),
            Action::Import => self.import_dialog(),
            Action::Print => self.print(true),
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::Repeat => self.repeat(),
            Action::Cut => {
                self.copy();
                self.delete_selection();
            }
            Action::Copy => self.copy(),
            Action::Paste => self.paste(),
            Action::Duplicate => self.duplicate(),
            Action::Group => self.group(),
            Action::Ungroup => self.ungroup(),
            Action::Combine => self.combine(),
            Action::BreakApart => self.break_apart(),
            Action::ToCurves => self.to_curves(),
            Action::OutlineToObject => self.outline_to_object(),
            Action::Find => self.open_find(),
            Action::FullScreen => self.view.full = !self.view.full,
            Action::ViewManager => self.view.manager = !self.view.manager,
            Action::ZoomToPage => self.fit = true,
            Action::ZoomIn => self.zoom_centre(1.25),
            Action::ZoomOut => self.zoom_centre(0.8),
            Action::ActualSize => self.zoom_centre(crate::canvas::ACTUAL_ZOOM / self.zoom),
            Action::ZoomToSelection => self.zoom_to_selection(),
            Action::ZoomToAll => self.zoom_to_all(),
            Action::Export => self.export_any(),
            Action::PixelView => self.view.pixel = !self.view.pixel,
            Action::ShapeTool => self.set_tool(Tool::Shape),
            Action::EditFill => self.open_fill_dialog(),
            Action::OutlinePen => self.open_pen_dialog(),
            Action::FreehandTool => self.set_tool(Tool::Freehand),
            Action::RectTool => self.set_tool(Tool::Rect),
            Action::EllipseTool => self.set_tool(Tool::Ellipse),
            Action::PolygonTool => self.set_tool(Tool::Polygon),
            Action::TextTool => self.set_tool(Tool::Text),
            Action::ZoomTool => self.set_tool(Tool::Zoom),
            Action::PanTool => self.set_tool(Tool::Pan),
            Action::SpiralTool => self.set_tool(Tool::Spiral),
            Action::GraphPaperTool => self.set_tool(Tool::GraphPaper),
            Action::InteractiveFillTool => self.set_tool(Tool::InteractiveFill),
            Action::MeshFillTool => self.set_tool(Tool::MeshFill),
            Action::ArtMediaTool => self.set_tool(Tool::ArtMedia),
            Action::SmartDrawTool => self.set_tool(Tool::SmartDraw),
            Action::LiveSketchTool => self.set_tool(Tool::LiveSketch),
            Action::EraserTool => self.set_tool(Tool::Eraser),
            Action::EnvelopeTool => self.set_tool(Tool::EnvelopeTool),
            Action::ContourTool => self.set_tool(Tool::ContourTool),
            Action::PreviousPage => self.go_to_page(self.page.saturating_sub(1)),
            Action::NextPage => self.go_to_page((self.page + 1).min(self.engine.doc.pages.len() - 1)),
            Action::StepRepeat => drop(self.edit.step.get_or_insert((3, 10.0, 0.0))),
            Action::MoveExactly => self.shapes.tf = Some(TfTab::Position),
            Action::RotateExactly => self.shapes.tf = Some(TfTab::Rotate),
            Action::ScaleExactly => self.shapes.tf = Some(TfTab::Scale),
            Action::SizeExactly => self.shapes.tf = Some(TfTab::Size),
            Action::JoinCurves => self.join_curves(),
            Action::TypeIntoText => {
                if let [id] = self.sel[..] {
                    self.begin_text_edit(id, None, false);
                }
            }
            Action::TextProperties => self.text_tools.para_window = !self.text_tools.para_window,
            Action::ConvertText => self.convert_text(),
            Action::Bullets => self.toggle_bullets(),
            Action::InsertCharacter => self.insert_character_window(),
            Action::SpellCheck => self.start_spell_check(),
            Action::Brightness => self.open_adjust(0),
            Action::HueSaturation => self.open_adjust(2),
            Action::ColourBalance => self.open_adjust(3),
            Action::SymbolManager => self.library.symbols = true,
            Action::Styles => self.edit.styles = true,
            Action::SnapToObjects => {
                self.snap_objects = !self.snap_objects;
                self.status = format!("Snap to objects: {}", if self.snap_objects { "on" } else { "off" });
            }
            Action::SnapOff => {
                (self.snap_objects, self.snap_guides, self.snap_grid) = (false, false, false);
                self.status = "Snapping is off (View menu: each kind by itself)".into();
            }
            Action::SmartGuides => {
                self.edit.smart_guides = !self.edit.smart_guides;
                self.status = format!("Smart guides: {}", if self.edit.smart_guides { "on" } else { "off" });
            }
            Action::Wireframe => self.view.display = if self.view.display == Display::Wireframe { Display::Enhanced } else { Display::Wireframe },
        }
    }

    pub fn go_to_page(&mut self, page: usize) {
        if page != self.page {
            self.end_text_edit();
            (self.page, self.layer) = (page, 0);
            self.sel.clear();
        }
    }

    /// The keyboard shortcuts in the keymap.
    pub fn run_keymap(&mut self, ctx: &egui::Context) {
        let all: Vec<(Action, Binding)> = self.view.keys.iter().flat_map(|(a, bs)| bs.iter().map(move |b| (*a, *b))).collect();
        for (a, b) in all {
            if ctx.input_mut(|i| b.pressed(i)) {
                self.run_action(a);
            }
        }
    }

    pub fn view_menu_more(&mut self, ui: &mut egui::Ui) {
        for (d, name, tip) in [
            (Display::SimpleWireframe, "Simple Wireframe", "Outlines of the objects only, without the steps of blends, contours and extrusions"),
            (Display::Wireframe, "Wireframe", "Outlines of every drawn piece, no fills"),
            (Display::Draft, "Draft", "Fills shown as plain colours; no shadows or lenses (faster on heavy drawings)"),
            (Display::Enhanced, "Enhanced", "Everything as it prints"),
        ] {
            if ui.radio(self.view.display == d, name).on_hover_text(tip).clicked() {
                self.view.display = d;
            }
        }
        ui.separator();
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Preview Selected Only")).on_hover_text("Full-screen preview of the selected objects alone").clicked() {
            self.view.preview_selected = true;
            self.view.full = true;
        }
        if ui.button("Full-screen Preview   F9").clicked() {
            self.view.preview_selected = false;
            self.view.full = true;
        }
        ui.checkbox(&mut self.view.pixel, "Pixel View").on_hover_text("The page as pixels at 72 per inch, as it would be exported for the web");
        if ui.button(&*crate::ui_style::keys("View Manager...  Ctrl+F2")).clicked() {
            self.view.manager = true;
        }
        ui.menu_button("Grid", |ui| {
            let mut base = self.view.baseline.is_some();
            if ui.checkbox(&mut base, "Baseline Grid").on_hover_text("Horizontal lines to line text up across columns; snapping follows it").changed() {
                self.view.baseline = base.then_some(14.0);
            }
            if let Some(g) = &mut self.view.baseline {
                ui.horizontal(|ui| {
                    ui.label("    Spacing");
                    ui.add(DragValue::new(g).range(2.0..=144.0).suffix(" pt"));
                });
            }
            ui.checkbox(&mut self.view.pixel_grid, "Pixel Grid").on_hover_text("Shown when zoomed in far enough");
            ui.checkbox(&mut self.view.dot_grid, "Grid as Dots").on_hover_text("The document grid (when shown) as dots where its lines cross");
        });
        ui.menu_button("Page", |ui| {
            ui.checkbox(&mut self.view.bleed, "Bleed").on_hover_text("A dashed line where the bleed ends (its size is in Layout > Page Setup)");
            let mut area = self.view.printable.is_some();
            if ui.checkbox(&mut area, "Printable Area").on_hover_text("The default printer's paper (grey) and the part of it that printer can print on (blue), centred on the page").changed() {
                self.view.printable = if area { crate::capture::printable() } else { None };
                if area && self.view.printable.is_none() {
                    self.status = "No default printer was found, so there is no printable area to show".into();
                }
            }
            if ui.checkbox(&mut self.view.facing, "Facing Pages").on_hover_text("Shows the other page of each spread beside this one; click it to work on it").changed() {
                self.fit = true;
            }
        });
        ui.checkbox(&mut self.view.nonprinting, "Nonprinting Characters").on_hover_text("Marks spaces (·), tabs (→) and paragraph ends (¶) in text");
    }

    pub fn window_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Workspace", |ui| {
            for w in builtin_workspaces() {
                if ui.selectable_label(self.view.workspace.name == w.name, &w.name).clicked() {
                    self.set_workspace(w);
                }
            }
            ui.separator();
            if ui.button("Customize...").clicked() {
                self.view.workspace_window = true;
            }
        });
        if ui.button("Keyboard Shortcuts...").clicked() {
            self.view.keys_window = true;
        }
        if ui.button("View Manager...").clicked() {
            self.view.manager = true;
        }
    }

    fn set_workspace(&mut self, w: Workspace) {
        if let Err(e) = save_settings("workspace.json", &w) {
            self.status = e;
        }
        self.view.workspace = w;
    }

    /// Guidelines Setup: every guideline of the page by numbers, with its angle, lock and colour.
    fn guides_window(&mut self, ctx: &egui::Context) {
        if !self.view.guides_window {
            return;
        }
        let old = self.engine.doc.pages[self.page].guides.clone();
        let mut guides = old.clone();
        let mut open = true;
        crate::ui_style::window("Guidelines").open(&mut open).default_width(380.0).show(ctx, |ui| {
            let mut gone = None;
            egui::Grid::new("guides").striped(true).show(ui, |ui| {
                for (i, g) in guides.iter_mut().enumerate() {
                    ui.label(if g.vertical { "Vertical" } else { "Horizontal" });
                    let mut mm = g.pos / MM;
                    if ui.add(DragValue::new(&mut mm).speed(0.5).suffix(" mm")).on_hover_text("Distance from the page's left or top edge").changed() {
                        g.pos = mm * MM;
                    }
                    ui.add(DragValue::new(&mut g.angle).speed(0.5).range(-89.0..=89.0).suffix("°")).on_hover_text("An angled guideline: turned about the point where it was last dropped");
                    ui.checkbox(&mut g.locked, "Lock").on_hover_text("A locked guideline cannot be dragged");
                    let mut c = g.color.unwrap_or([40, 40, 255]);
                    if ui.color_edit_button_srgb(&mut c).changed() {
                        g.color = Some(c);
                    }
                    if ui.small_button("Delete").clicked() {
                        gone = Some(i);
                    }
                    ui.end_row();
                }
            });
            if let Some(i) = gone {
                guides.remove(i);
            }
            if guides.is_empty() {
                ui.weak("No guidelines on this page.");
            }
            ui.horizontal(|ui| {
                let page = &self.engine.doc.pages[self.page];
                if ui.button("Add Horizontal").clicked() {
                    guides.push(curvexa_core::Guide { vertical: false, pos: page.height / 2.0, at: page.width / 2.0, ..Default::default() });
                }
                if ui.button("Add Vertical").clicked() {
                    guides.push(curvexa_core::Guide { vertical: true, pos: page.width / 2.0, at: page.height / 2.0, ..Default::default() });
                }
                if ui.add_enabled(!guides.is_empty(), egui::Button::new("Lock All")).clicked() {
                    guides.iter_mut().for_each(|g| g.locked = true);
                }
                if ui.add_enabled(guides.iter().any(|g| g.locked), egui::Button::new("Unlock All")).clicked() {
                    guides.iter_mut().for_each(|g| g.locked = false);
                }
            });
        });
        if guides != old {
            self.apply(Command::SetGuides { page: self.page, guides });
        }
        self.view.guides_window = open;
    }

    pub fn view_windows(&mut self, ctx: &egui::Context) {
        self.manager_window(ctx);
        self.guides_window(ctx);
        self.keys_window(ctx);
        self.workspace_window(ctx);
        self.labels_window(ctx);
    }

    fn manager_window(&mut self, ctx: &egui::Context) {
        let mut open = self.view.manager;
        let mut go = None;
        crate::ui_style::window("View Manager").open(&mut open).resizable(false).show(ctx, |ui| {
            let mut remove = None;
            for (i, v) in self.view.views.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button("Go").clicked() {
                        go = Some(v.clone());
                    }
                    ui.add(egui::TextEdit::singleline(&mut v.name).desired_width(120.0));
                    ui.weak(format!("page {}, {:.0}%", v.page + 1, v.zoom * 100.0 * 72.0 / 96.0));
                    if ui.small_button("×").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.view.views.remove(i);
            }
            if ui.button("Add Current View").clicked() {
                let n = self.view.views.len() + 1;
                self.view.views.push(SavedView { name: format!("View {n}"), page: self.page, zoom: self.zoom, pan: self.pan });
            }
        });
        if let Some(v) = go {
            self.page = v.page.min(self.engine.doc.pages.len() - 1);
            (self.zoom, self.pan, self.fit) = (v.zoom, v.pan, false);
        }
        self.view.manager = open;
    }

    /// The shortcut an action has now, as text ("" without one).
    pub fn keys_of(&self, a: Action) -> String {
        self.view.keys.iter().find(|e| e.0 == a).map_or(String::new(), |e| e.1.iter().map(Binding::text).collect::<Vec<_>>().join(", "))
    }

    fn keys_window(&mut self, ctx: &egui::Context) {
        if let Some(a) = self.view.capturing {
            // The next key pressed (with its modifiers) becomes the action's shortcut.
            let got = ctx.input_mut(|i| {
                let hit = i.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } if *key != Key::Escape => Some(Binding { key: *key, ctrl: modifiers.command, shift: modifiers.shift, alt: modifiers.alt }),
                    _ => None,
                });
                if hit.is_some() || i.key_pressed(Key::Escape) {
                    i.events.clear();
                }
                hit.map(Some).or_else(|| i.key_pressed(Key::Escape).then_some(None))
            });
            if let Some(b) = got {
                if let (Some(b), Some(e)) = (b, self.view.keys.iter_mut().find(|e| e.0 == a)) {
                    e.1 = vec![b];
                    let names: Vec<(Action, Vec<String>)> = self.view.keys.iter().map(|(a, bs)| (*a, bs.iter().map(Binding::text).collect())).collect();
                    if let Err(e) = save_settings("keys.json", &names) {
                        self.status = e;
                    }
                }
                self.view.capturing = None;
            }
        }
        let mut open = self.view.keys_window;
        crate::ui_style::window("Keyboard Shortcuts").open(&mut open).default_height(420.0).show(ctx, |ui| {
            ui.collapsing("Keys that stay the same", |ui| {
                for (key, does) in [
                    ("Tab, Shift+Tab", "the next object, the one before"),
                    ("Space", "the Pick tool and back; with Ctrl also while typing"),
                    ("+ (number pad)", "a copy in place; while dragging, a copy left there (Space too)"),
                    ("Right button while dragging", "the original stays, a copy is made"),
                    ("L R T B E C P", "align the selected objects; with Shift, and Shift+A, distribute"),
                    ("Arrows", "nudge; with Ctrl finer, with Shift further, with Alt move the view"),
                    ("Ctrl+1 to 9, Alt+1 to 9", "keep a selection, bring it back"),
                    ("Ctrl+Enter", "to the menus and fields; Tab goes on, Esc comes back"),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&*crate::ui_style::keys(key));
                        ui.weak(does);
                    });
                }
            });
            let used: Vec<String> = self.view.keys.iter().flat_map(|(_, bs)| bs.iter().map(Binding::text)).collect();
            egui::ScrollArea::vertical().max_height((ui.available_height() - 64.0).max(120.0)).show(ui, |ui| {
                egui::Grid::new("keys").striped(true).show(ui, |ui| {
                    for (a, name, _) in ACTIONS {
                        ui.label(name);
                        let bs = self.view.keys.iter().find(|e| e.0 == a).map(|e| e.1.clone()).unwrap_or_default();
                        let text = if bs.is_empty() { "—".to_string() } else { bs.iter().map(Binding::text).collect::<Vec<_>>().join(", ") };
                        let clash = bs.iter().any(|b| used.iter().filter(|u| **u == b.text()).count() > 1);
                        ui.label(if clash { egui::RichText::new(text).color(egui::Color32::RED) } else { egui::RichText::new(text) }).on_hover_text(if clash { "Also used by another command" } else { "" });
                        let waiting = self.view.capturing == Some(a);
                        if ui.selectable_label(waiting, if waiting { "Press a key…" } else { "Change" }).clicked() {
                            self.view.capturing = Some(a);
                        }
                        ui.end_row();
                    }
                });
            });
            if ui.button("Export List...").on_hover_text("Every command and its keys as a text file, to print or keep").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Text", &["txt"]).set_file_name("curvexa_shortcuts.txt").save_file() {
                    let lines: Vec<String> = ACTIONS
                        .iter()
                        .map(|(a, name, _)| format!("{name}\t{}", self.view.keys.iter().find(|e| e.0 == *a).map(|e| e.1.iter().map(Binding::text).collect::<Vec<_>>().join(", ")).unwrap_or_default()))
                        .collect();
                    self.status = std::fs::write(&p, lines.join("\r\n")).map_or_else(|e| e.to_string(), |_| format!("Saved {}", p.display()));
                }
            }
            if ui.button("Reset All").clicked() {
                self.view.keys = default_keys();
                let _ = settings_file("keys.json").map(std::fs::remove_file);
            }
        });
        self.view.keys_window = open;
    }

    fn workspace_window(&mut self, ctx: &egui::Context) {
        let mut open = self.view.workspace_window;
        let mut w = self.view.workspace.clone();
        crate::ui_style::window("Customize Workspace").open(&mut open).default_width(300.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut w.name);
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut w.objects, "Objects docker");
                ui.checkbox(&mut w.docker_left, "on the left");
            });
            ui.checkbox(&mut w.palette, "Colour palette");
            ui.checkbox(&mut w.property_bar, "Property bar");
            ui.checkbox(&mut w.page_tabs, "Page tabs");
            ui.checkbox(&mut w.status, "Status bar");
            ui.checkbox(&mut w.toolbox_right, "Toolbox on the right");
            ui.label("Toolbox (ticked tools show, in this order):");
            if w.tools.is_empty() {
                w.tools = TOOLS.iter().map(|t| t.1.to_string()).collect();
            }
            // Shown tools first, in their order, then the hidden ones.
            let hidden: Vec<&str> = TOOLS.iter().map(|t| t.1).filter(|n| !w.tools.iter().any(|x| x == n)).collect();
            let mut change: Option<(String, i32)> = None;
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (i, name) in w.tools.clone().iter().enumerate() {
                    ui.horizontal(|ui| {
                        let mut on = true;
                        if ui.checkbox(&mut on, name.as_str()).changed() {
                            change = Some((name.clone(), 0));
                        }
                        if ui.add_enabled(i > 0, egui::Button::new("▲").small()).clicked() {
                            change = Some((name.clone(), -1));
                        }
                        if ui.add_enabled(i + 1 < w.tools.len(), egui::Button::new("▼").small()).clicked() {
                            change = Some((name.clone(), 1));
                        }
                    });
                }
                for name in hidden {
                    let mut on = false;
                    if ui.checkbox(&mut on, name).changed() {
                        w.tools.push(name.to_string());
                    }
                }
            });
            if let Some((name, dir)) = change {
                let i = w.tools.iter().position(|t| *t == name).unwrap();
                match dir {
                    0 => drop(w.tools.remove(i)),
                    d => {
                        let j = (i as i32 + d) as usize;
                        w.tools.swap(i, j);
                    }
                }
            }
            if w.tools.len() == TOOLS.len() && w.tools.iter().zip(TOOLS.iter()).all(|(a, b)| a == b.1) {
                w.tools.clear();
            }
        });
        if w != self.view.workspace {
            self.set_workspace(w);
        }
        self.view.workspace_window = open;
    }

    fn labels_window(&mut self, ctx: &egui::Context) {
        let Some(mut i) = self.view.labels else { return };
        let (mut open, mut size, mut sheet) = (true, false, false);
        crate::ui_style::window("Labels").open(&mut open).resizable(false).show(ctx, |ui| {
            for (k, l) in LABELS.iter().enumerate() {
                ui.radio_value(&mut i, k, l.name);
            }
            ui.separator();
            ui.label("Design one label on a page of its size, then make the sheet: every label a copy of it.");
            ui.horizontal(|ui| {
                size = ui.button("Set Page to Label Size").clicked();
                sheet = ui.button("Make Sheet").on_hover_text("Adds a page with the current page's objects repeated on every label").clicked();
            });
            ui.weak("Sheet layouts follow the makers' templates; check with a test print.");
        });
        let l = &LABELS[i];
        if size {
            self.apply(Command::SetPageSize { page: self.page, width: l.label.0 * MM, height: l.label.1 * MM });
            self.fit = true;
        }
        if sheet {
            let cmd = label_sheet(&self.engine.doc, self.page, l);
            let before = self.engine.doc.pages.len();
            self.apply(cmd);
            if self.engine.doc.pages.len() > before {
                self.page = before;
                self.fit = true;
            }
        }
        self.view.labels = open.then_some(i);
    }

    /// Full-screen preview: just the page, fitted, until a key or click.
    pub fn full_preview(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click());
        let rect = resp.rect;
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(40));
        let mut page = self.shown_page();
        if self.view.preview_selected {
            let sel = self.sel.clone();
            for l in &mut page.layers {
                l.shapes.retain(|s| sel.contains(&s.id));
            }
        }
        let ppp = ui.ctx().pixels_per_point() as f64;
        let k = ((rect.width() as f64 - 20.0) / page.width).min((rect.height() as f64 - 20.0) / page.height).max(0.01);
        let (pw, ph) = ((page.width * k * ppp).round() as u32, (page.height * k * ppp).round() as u32);
        if let Some(pm) = curvexa_render::render_canvas(&page, kurbo::Affine::scale(k * ppp), pw.max(1), ph.max(1)) {
            let img = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
            let tex = ui.ctx().load_texture("full_preview", img, egui::TextureOptions::LINEAR);
            let size = egui::vec2((page.width * k) as f32, (page.height * k) as f32);
            painter.image(tex.id(), egui::Rect::from_center_size(rect.center(), size), egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        let any_key = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })));
        if resp.clicked() || any_key {
            self.view.full = false;
        }
    }
}

/// How the canvas draws objects.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display {
    Enhanced,
    Draft,
    Wireframe,
    SimpleWireframe,
}

/// `page` as `d` shows it: wireframes are thin black outlines of the pieces
/// (Simple Wireframe: of the objects themselves, effects not expanded);
/// Draft fills with plain colours and leaves out shadows and lenses.
pub fn display_page(page: &curvexa_core::Page, d: Display) -> curvexa_core::Page {
    use curvexa_core::{Color, Fill, Geometry, Stroke};
    if d == Display::Enhanced {
        return page.clone();
    }
    let mut out = page.clone();
    for l in &mut out.layers {
        let shapes = std::mem::take(&mut l.shapes);
        for s in shapes {
            let pieces: Vec<Shape> = match d {
                Display::SimpleWireframe => vec![s.clone()],
                _ => s.leaves(),
            };
            for mut p in pieces {
                if d == Display::Draft {
                    if p.shadow.is_some() {
                        continue;
                    }
                    p.lens = None;
                    if let Fill::Fountain(f) = &p.fill {
                        p.fill = Fill::Solid(f.stops.get(f.stops.len() / 2).map_or(Color::BLACK, |st| st.color));
                    }
                    if let Fill::Pattern(x) = &p.fill {
                        p.fill = Fill::Solid(x.average());
                    }
                    if let Fill::Texture(x) = &p.fill {
                        p.fill = Fill::Solid(x.average());
                    }
                    if let Fill::Mesh(x) = &p.fill {
                        p.fill = Fill::Solid(x.average());
                    }
                    l.shapes.push(p);
                    continue;
                }
                if p.shadow.is_some() {
                    continue;
                }
                // Outlines only: the piece's path, a hairline, no effects.
                let path = match &p.geometry {
                    Geometry::Image { w, h, .. } => p.transform * kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, *w, *h), 0.1),
                    _ => p.to_path(),
                };
                let mut w = Shape::new(Geometry::Path(path), kurbo::Affine::IDENTITY);
                (w.fill, w.stroke, w.id) = (Fill::None, Some(Stroke::solid(Color::BLACK, 0.3)), p.id);
                w.clip = p.clip.clone();
                l.shapes.push(w);
            }
        }
    }
    out
}

/// A new page of the sheet's size with the objects of `page` repeated in every label.
pub fn label_sheet(doc: &curvexa_core::Document, page: usize, l: &LabelSheet) -> Command {
    let shapes: Vec<Shape> = doc.pages[page].layers.iter().filter(|x| x.visible).flat_map(|x| x.shapes.iter().cloned()).collect();
    let new_page = doc.pages.len();
    let mut cmds = vec![Command::AddPage { width: l.sheet.0 * MM, height: l.sheet.1 * MM }];
    if !shapes.is_empty() {
        let one = Shape::new(Geometry::Group(shapes.into_iter().map(|mut s| {
            s.id = 0;
            s
        }).collect()), kurbo::Affine::IDENTITY);
        for row in 0..l.grid.1 {
            for col in 0..l.grid.0 {
                let mut s = one.clone();
                s.transform = kurbo::Affine::translate(((l.left + col as f64 * l.pitch.0) * MM, (l.top + row as f64 * l.pitch.1) * MM));
                cmds.push(Command::AddShape { page: new_page, layer: 0, shape: s });
            }
        }
    }
    Command::Batch(cmds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers;

    #[test]
    fn shift_makes_another_shortcut() {
        // Ctrl+Shift+P opens the palette; it must not fall through to Print (Ctrl+P).
        let ctx = egui::Context::default();
        let modifiers = Modifiers::COMMAND | Modifiers::SHIFT;
        let events = vec![egui::Event::Key { key: Key::P, physical_key: None, pressed: true, repeat: false, modifiers }];
        let mut app = App::default();
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| app.run_keymap(ui.ctx()));
        out.textures_delta.clear();
        assert!(app.palette.open && app.status.is_empty(), "{}", app.status);
    }

    #[test]
    fn bindings_read_and_write() {
        let b = Binding::parse("Ctrl+Shift+G").unwrap();
        assert!(b.ctrl && b.shift && !b.alt && b.key == Key::G);
        assert_eq!(b.text(), crate::ui_style::keys("Ctrl+Shift+G"));
        assert_eq!(Binding::parse(&b.text()), Some(b));
        assert_eq!(Binding::parse("F9").unwrap().text(), "F9");
        assert!(Binding::parse("Ctrl+Nonsense").is_none());
        // Every default parses and no two commands share one.
        let all: Vec<String> = default_keys().iter().flat_map(|(_, bs)| bs.iter().map(Binding::text)).collect();
        let mut uniq = all.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), all.len());
    }

    #[test]
    fn label_sheets_fit_their_paper() {
        for l in &LABELS {
            let right = l.left + (l.grid.0 - 1) as f64 * l.pitch.0 + l.label.0;
            let bottom = l.top + (l.grid.1 - 1) as f64 * l.pitch.1 + l.label.1;
            assert!(right <= l.sheet.0 + 0.1 && bottom <= l.sheet.1 + 0.1, "{}: {right} × {bottom}", l.name);
            assert!(l.pitch.0 >= l.label.0 - 1e-9 && l.pitch.1 >= l.label.1 - 1e-9, "{}", l.name);
        }
        let mut app = App::default();
        let mut s = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, kurbo::Affine::IDENTITY);
        s.fill = curvexa_core::Fill::Solid(curvexa_core::Color::BLACK);
        app.apply(Command::AddShape { page: 0, layer: 0, shape: s });
        let cmd = label_sheet(&app.engine.doc, 0, &LABELS[0]);
        app.apply(cmd);
        let sheet = &app.engine.doc.pages[1];
        assert_eq!(sheet.layers[0].shapes.len(), 21);
        let last = sheet.layers[0].shapes.last().unwrap().bbox();
        assert!((last.x0 - (7.2 + 2.0 * 66.04) * MM).abs() < 1e-6);
        let ids: std::collections::HashSet<_> = app.engine.doc.shapes().flat_map(|s| s.leaves()).map(|l| l.id).collect();
        assert_eq!(ids.len(), 22, "every copy has ids of its own");
    }

    #[test]
    fn workspaces_pick_tools() {
        let ws = builtin_workspaces();
        assert!(ws[0].shows("Spiral"));
        let lite = &ws[1];
        assert!(lite.shows("Pick") && !lite.shows("Spiral"));
        // A workspace's own tool order, and an old workspace file without the layout fields.
        let mine = Workspace { tools: vec!["Text".into(), "Pick".into()], ..ws[0].clone() };
        assert_eq!(mine.toolbox().iter().map(|t| t.1).collect::<Vec<_>>(), ["Text", "Pick"]);
        let old: Workspace = serde_json::from_str(r#"{"name":"X","tools":[],"objects":true,"palette":true,"status":true}"#).unwrap();
        assert!(old.property_bar && old.page_tabs && !old.toolbox_right);
        // Every tool named in a workspace exists in the toolbox.
        for w in &ws {
            for t in &w.tools {
                assert!(TOOLS.iter().any(|x| x.1 == t), "{}: {t}", w.name);
            }
        }
    }
}

/// The other page of `page`'s spread (page 1 stands alone on the right) and
/// where it sits: true when it is to the right.
pub fn facing_partner(page: usize, pages: usize) -> Option<(usize, bool)> {
    match page {
        0 => None,
        p if p % 2 == 1 => (p + 1 < pages).then_some((p + 1, true)),
        p => Some((p - 1, false)),
    }
}

#[cfg(test)]
mod facing_tests {
    #[test]
    fn spreads_pair_two_and_three() {
        use super::facing_partner as f;
        assert_eq!(f(0, 5), None);
        assert_eq!(f(1, 5), Some((2, true)));
        assert_eq!(f(2, 5), Some((1, false)));
        assert_eq!(f(4, 5), Some((3, false)));
        assert_eq!(f(3, 4), None);
    }
}
