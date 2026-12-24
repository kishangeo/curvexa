//! The Edit Fill and Outline Pen dialogs (laid out like CorelDRAW's: fill types across the
//! top, colour viewers, colour models, mixers and palettes), the colour picker used by every
//! colour box, the palette chooser, and the fill and outline boxes of the status bar.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::colour::{self, Colours, MODELS, Model, hex_of, hsb_to_rgb, parse_hex, rgb_to_hsb};
use crate::{App, MM, color32};
use curvexa_core::fountain::Fountain;
use curvexa_core::outline::{Cap, Join};
use curvexa_core::pattern::{Pattern, Tile};
use curvexa_core::{Color, Command, Fill, Stroke};
use eframe::egui::{self, Color32, ComboBox, Rect, Sense, Vec2, pos2, vec2};
use crate::ui_style::DragValue;
use kurbo::Point;

/// What the fill dialogs and the palette strip keep between frames.
pub struct FillState {
    pub dialog: Option<FillDialog>,
    pub pen: Option<PenDialog>,
    /// Columns of the palette strip.
    pub columns: usize,
    /// The palette shown: a built-in name or a file path; empty = the default.
    source: String,
    loaded: bool,
    /// The swatch whose shades are popped up (press and hold), and where.
    pub shades: Option<(Color, egui::Pos2)>,
    /// The Document palette: the colours the drawing uses, and the revision they were read at.
    pub document: (u64, Vec<Color>),
}

impl Default for FillState {
    fn default() -> Self {
        FillState { dialog: None, pen: None, columns: 2, source: String::new(), loaded: false, shades: None, document: (0, vec![]) }
    }
}

/// The colour picker's state: the model shown and where the viewer stands.
#[derive(Clone)]
pub struct Pick {
    pub model: Model,
    /// Which HSB part the bar shows (0 hue, 1 saturation, 2 brightness); the square shows the other two.
    pub axis: usize,
    /// The viewer's position, kept apart from the colour so that greys and black keep their hue.
    hsb: [f64; 3],
    shown: Option<Color>,
    hex: String,
}

impl Pick {
    pub fn new(c: Color) -> Pick {
        Pick { model: Model::of(c), axis: 0, hsb: rgb_to_hsb(c.to_rgb()), shown: Some(c), hex: hex_of(c) }
    }

    /// Brings the viewer in line with a colour that was set from outside it.
    fn sync(&mut self, c: Color) {
        if self.shown == Some(c) {
            return;
        }
        let n = rgb_to_hsb(c.to_rgb());
        self.hsb = [if n[1] > 1e-6 && n[2] > 1e-6 { n[0] } else { self.hsb[0] }, if n[2] > 1e-6 { n[1] } else { self.hsb[1] }, n[2]];
        (self.shown, self.hex) = (Some(c), hex_of(c));
        // The fields follow the kind of colour picked (a CMYK swatch shows CMYK values).
        let ink_model = matches!(self.model, Model::Cmy | Model::Cmyk | Model::Gray | Model::Registration);
        if matches!(c, Color::Rgb { .. }) == ink_model {
            self.model = Model::of(c);
        }
    }
}

fn c32(hsb: [f64; 3]) -> Color32 {
    let [r, g, b] = hsb_to_rgb(hsb).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The colour viewer: a square of two HSB parts beside a bar of the third. True when moved.
fn viewer(ui: &mut egui::Ui, p: &mut Pick, c: &mut Color, size: f32) -> bool {
    const N: u32 = 24;
    let (a, b) = match p.axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let axis = p.axis.min(2);
    let mut moved = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (sq, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
        let mut mesh = egui::Mesh::default();
        for j in 0..=N {
            for i in 0..=N {
                let mut v = p.hsb;
                (v[a], v[b]) = (i as f64 / N as f64, 1.0 - j as f64 / N as f64);
                mesh.colored_vertex(sq.lerp_inside(vec2(i as f32 / N as f32, j as f32 / N as f32)), c32(v));
            }
        }
        for j in 0..N {
            for i in 0..N {
                let k = j * (N + 1) + i;
                mesh.add_triangle(k, k + 1, k + N + 1);
                mesh.add_triangle(k + 1, k + N + 2, k + N + 1);
            }
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked() || resp.is_pointer_button_down_on()) {
            p.hsb[a] = ((pos.x - sq.left()) / sq.width()).clamp(0.0, 1.0) as f64;
            p.hsb[b] = 1.0 - ((pos.y - sq.top()) / sq.height()).clamp(0.0, 1.0) as f64;
            moved = true;
        }
        let at = pos2(sq.left() + p.hsb[a] as f32 * sq.width(), sq.top() + (1.0 - p.hsb[b] as f32) * sq.height());
        ui.painter().circle_stroke(at, 5.0, (1.5, Color32::WHITE));
        ui.painter().circle_stroke(at, 6.5, (1.0, Color32::BLACK));

        let (bar, resp) = ui.allocate_exact_size(vec2(20.0, size), Sense::click_and_drag());
        let mut mesh = egui::Mesh::default();
        for j in 0..=N {
            let t = 1.0 - j as f64 / N as f64;
            // The hue bar shows the pure hues; the other bars show this colour along their part.
            let mut v = if axis == 0 { [t, 1.0, 1.0] } else { p.hsb };
            v[axis] = t;
            let y = bar.top() + bar.height() * j as f32 / N as f32;
            mesh.colored_vertex(pos2(bar.left(), y), c32(v));
            mesh.colored_vertex(pos2(bar.right(), y), c32(v));
        }
        for j in 0..N {
            let k = j * 2;
            mesh.add_triangle(k, k + 1, k + 2);
            mesh.add_triangle(k + 1, k + 3, k + 2);
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked() || resp.is_pointer_button_down_on()) {
            p.hsb[axis] = (1.0 - ((pos.y - bar.top()) / bar.height()).clamp(0.0, 1.0) as f64).min(if axis == 0 { 0.9999 } else { 1.0 });
            moved = true;
        }
        let y = bar.top() + (1.0 - p.hsb[axis] as f32) * bar.height();
        let mark = Rect::from_min_max(pos2(bar.left() - 2.0, y - 3.0), pos2(bar.right() + 2.0, y + 3.0));
        ui.painter().rect_stroke(mark, 1.0, (1.5, Color32::WHITE), egui::StrokeKind::Outside);
        ui.painter().rect_stroke(mark.expand(1.5), 1.0, (1.0, Color32::BLACK), egui::StrokeKind::Outside);
    });
    if moved {
        let [r, g, b] = hsb_to_rgb(p.hsb);
        *c = p.model.keep(Color::Rgb { r, g, b });
        (p.shown, p.hex) = (Some(*c), hex_of(*c));
    }
    moved
}

/// The model list, a field for each part of the model, and the hex value. True when the
/// colour changed. `compact` lists the models as a row of names (inside pop-ups).
fn fields(ui: &mut egui::Ui, p: &mut Pick, c: &mut Color, compact: bool) -> bool {
    let mut changed = false;
    let before = p.model;
    if compact {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            for (m, name) in MODELS {
                ui.selectable_value(&mut p.model, m, if m == Model::Registration { "Reg." } else if m == Model::Gray { "Gray" } else { name });
            }
        });
    } else {
        ui.horizontal(|ui| {
            ui.label("Model:");
            ComboBox::from_id_salt("colour_model").selected_text(p.model.name()).width(150.0).show_ui(ui, |ui| {
                for (m, name) in MODELS {
                    ui.selectable_value(&mut p.model, m, name);
                }
            });
        });
    }
    if p.model != before {
        *c = p.model.keep(*c);
        changed = true;
    }
    // HSB fields read the viewer's own position, so the hue of a grey can still be set.
    let hsb = p.model == Model::Hsb;
    let mut v = if hsb { vec![p.hsb[0] * 360.0, p.hsb[1] * 100.0, p.hsb[2] * 100.0] } else { p.model.values(*c) };
    let mut edited = false;
    egui::Grid::new("colour_parts").num_columns(2).spacing([6.0, 3.0]).show(ui, |ui| {
        for (x, (name, lo, hi)) in v.iter_mut().zip(p.model.parts()) {
            ui.label(*name);
            edited |= ui.add(DragValue::new(x).range(*lo..=*hi).speed(1.0).max_decimals(0)).changed();
            ui.end_row();
        }
        ui.label("Hex");
        let r = ui.add(egui::TextEdit::singleline(&mut p.hex).desired_width(64.0));
        if r.lost_focus() {
            if let Some(n) = parse_hex(&p.hex).filter(|n| hex_of(*n) != hex_of(*c)) {
                *c = p.model.keep(n);
                changed = true;
            }
            p.hex = hex_of(*c);
        }
        ui.end_row();
    });
    if edited {
        *c = p.model.color(&v);
        if hsb {
            p.hsb = [v[0] / 360.0, v[1] / 100.0, v[2] / 100.0];
            (p.shown, p.hex) = (Some(*c), hex_of(*c));
        }
        changed = true;
    }
    if changed {
        p.sync(*c);
    }
    changed
}

/// A colour box that opens the picker (viewer, colour models, hex value) when clicked.
/// True when the colour changed.
pub fn color_button(ui: &mut egui::Ui, c: &mut Color) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 18.0), Sense::click());
    ui.painter().rect_filled(rect, 3.0, color32(*c));
    ui.painter().rect_stroke(rect, 3.0, (1.0, if resp.hovered() { Color32::WHITE } else { Color32::from_white_alpha(60) }), egui::StrokeKind::Inside);
    let id = resp.id.with("picker");
    let resp = resp.on_hover_text(format!("{}\nClick to choose a colour (any colour model)", curvexa_core::edit::colour_name(c.process())));
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let mut p: Pick = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| Pick::new(*c));
        p.sync(*c);
        ui.horizontal(|ui| {
            changed |= viewer(ui, &mut p, c, 150.0);
            ui.vertical(|ui| {
                ui.set_width(150.0);
                changed |= fields(ui, &mut p, c, true);
            });
        });
        ui.data_mut(|d| d.insert_temp(id, p));
    });
    changed
}

/// A plain swatch that can be clicked.
fn chip(ui: &mut egui::Ui, c: Color, size: Vec2, hover: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let r = if resp.hovered() { rect.expand(1.0) } else { rect };
    ui.painter().rect_filled(r, 2.0, color32(c));
    ui.painter().rect_stroke(r, 2.0, (1.0, if resp.hovered() { Color32::WHITE } else { Color32::from_white_alpha(40) }), egui::StrokeKind::Inside);
    if hover.is_empty() { resp } else { resp.on_hover_text(hover) }
}

/// The fill types across the top of the Edit Fill dialog.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    None,
    Uniform,
    Fountain,
    Vector,
    Bitmap,
    TwoColour,
    Texture,
    PostScript,
    /// Not in the row: made and edited with the Mesh Fill tool.
    Mesh,
}

const KINDS: [(Kind, &str); 8] = [
    (Kind::None, "No fill"),
    (Kind::Uniform, "Uniform fill"),
    (Kind::Fountain, "Fountain fill"),
    (Kind::Vector, "Vector pattern fill"),
    (Kind::Bitmap, "Bitmap pattern fill"),
    (Kind::TwoColour, "Two-color pattern fill"),
    (Kind::Texture, "Texture fill"),
    (Kind::PostScript, "PostScript fill"),
];

fn kind_of(f: &Fill) -> Kind {
    match f {
        Fill::None => Kind::None,
        Fill::Solid(_) => Kind::Uniform,
        Fill::Linear { .. } | Fill::Fountain(_) => Kind::Fountain,
        Fill::Texture(_) => Kind::Texture,
        Fill::Mesh(_) => Kind::Mesh,
        Fill::Pattern(p) => match &p.tile {
            Tile::TwoColor { .. } => Kind::TwoColour,
            Tile::Bitmap { .. } => Kind::Bitmap,
            Tile::Vector { .. } if curvexa_core::postscript::name_of(&p.tile).is_some() => Kind::PostScript,
            Tile::Vector { .. } => Kind::Vector,
        },
    }
}

fn kind_icon(p: &egui::Painter, r: Rect, k: Kind, ink: Color32) {
    let r = Rect::from_center_size(r.center(), vec2(16.0, 14.0));
    let frame = |p: &egui::Painter| {
        p.rect_stroke(r, 1.0, (1.0, ink), egui::StrokeKind::Inside);
    };
    match k {
        Kind::None => {
            frame(p);
            p.line_segment([r.left_bottom(), r.right_top()], (1.5, Color32::from_rgb(0xE5, 0x48, 0x4D)));
        }
        Kind::Uniform | Kind::Mesh => drop(p.rect_filled(r, 1.0, ink)),
        Kind::Fountain => {
            let mut mesh = egui::Mesh::default();
            for (q, c) in [(r.left_top(), ink), (r.left_bottom(), ink), (r.right_top(), Color32::TRANSPARENT), (r.right_bottom(), Color32::TRANSPARENT)] {
                mesh.colored_vertex(q, c);
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(1, 3, 2);
            p.add(egui::Shape::mesh(mesh));
            frame(p);
        }
        Kind::Vector => {
            frame(p);
            for (dx, dy) in [(-3.5, -2.5), (3.5, 2.5)] {
                p.circle_stroke(r.center() + vec2(dx, dy), 2.5, (1.0, ink));
            }
        }
        Kind::Bitmap | Kind::TwoColour => {
            let (nx, ny) = if k == Kind::Bitmap { (4, 4) } else { (2, 2) };
            for j in 0..ny {
                for i in 0..nx {
                    let cell = Rect::from_min_size(r.min + vec2(r.width() * i as f32 / nx as f32, r.height() * j as f32 / ny as f32), vec2(r.width() / nx as f32, r.height() / ny as f32));
                    let shade = if k == Kind::TwoColour { if (i + j) % 2 == 0 { 1.0 } else { 0.0 } } else { [0.9, 0.35, 0.6, 0.15][(i * 3 + j * 2) % 4] };
                    p.rect_filled(cell, 0.0, ink.gamma_multiply(shade));
                }
            }
            frame(p);
        }
        Kind::Texture => {
            frame(p);
            for (i, (dx, dy)) in [(-5.0, -3.0), (-1.0, 2.0), (3.0, -2.0), (5.0, 3.0), (-4.0, 3.0), (1.0, -4.0), (-2.0, -1.0), (4.0, 0.5)].iter().enumerate() {
                p.circle_filled(r.center() + vec2(*dx, *dy), 1.0 + (i % 3) as f32 * 0.5, ink.gamma_multiply(0.5 + (i % 2) as f32 * 0.5));
            }
        }
        Kind::PostScript => {
            p.text(r.center(), egui::Align2::CENTER_CENTER, "PS", egui::FontId::proportional(11.0), ink);
        }
    }
}

/// The Edit Fill dialog's working copy; the drawing follows it until OK or Cancel.
pub struct FillDialog {
    fill: Fill,
    old: Fill,
    kind: Kind,
    /// The colour last used, so that switching fill types keeps it.
    ink: Color,
    /// Non-zero winding (checked, CorelDRAW's "Fill winding") instead of even-odd.
    winding: bool,
    overprint: bool,
    /// 0 models, 1 mixers, 2 palettes.
    tab: usize,
    pick: Pick,
    names: bool,
    /// The palette of the Palettes tab; none = the palette strip's.
    library: Option<(String, Colours)>,
    harmony: usize,
    variation: usize,
    /// The eyedropper is waiting for a click in the drawing.
    pub sampling: bool,
    applied: Option<(Fill, bool, bool)>,
}

fn ink_of(f: &Fill) -> Option<Color> {
    Some(match f {
        Fill::None => return None,
        Fill::Solid(c) => *c,
        Fill::Linear { start, .. } => *start,
        Fill::Fountain(f) => f.color(0.0),
        Fill::Pattern(p) => match &p.tile {
            Tile::TwoColor { fore, .. } => *fore,
            _ => p.average(),
        },
        Fill::Texture(t) => t.a,
        Fill::Mesh(m) => m.average(),
    })
}

impl FillDialog {
    fn set_kind(&mut self, k: Kind, doc: &curvexa_core::Document) {
        if let Some(c) = ink_of(&self.fill) {
            self.ink = c;
        }
        let (ink, paper) = (self.ink, Color::cmyk(0.0, 0.0, 0.0, 0.0));
        self.kind = k;
        match k {
            Kind::None => self.fill = Fill::None,
            Kind::Uniform => self.fill = Fill::Solid(ink),
            Kind::Fountain => self.fill = Fill::Fountain(Box::new(Fountain::two(curvexa_core::fountain::Kind::Linear, ink, paper, 0.0))),
            Kind::TwoColour => {
                let tile = Tile::TwoColor { rows: curvexa_core::pattern::preset("Checker"), fore: ink, back: Some(paper) };
                self.fill = Fill::Pattern(Box::new(Pattern::new(tile, 5.0 * MM, 5.0 * MM)));
            }
            Kind::PostScript => self.fill = postscript_fill(curvexa_core::postscript::NAMES[0], ink, Some(paper), 10.0 * MM),
            Kind::Texture => {
                use curvexa_core::texture::{Kind, Texture};
                self.fill = Fill::Texture(Texture { kind: Kind::Clouds, a: ink, b: paper, scale: 5.0 * MM, seed: 1, angle: 0.0, softness: 0.0, detail: 5 });
            }
            Kind::Vector => {
                if let Some(p) = doc.patterns.first() {
                    self.fill = Fill::Pattern(Box::new(p.clone()));
                }
            }
            // A bitmap pattern starts once an image is chosen on its page.
            Kind::Bitmap | Kind::Mesh => {}
        }
    }
}

fn postscript_fill(name: &str, ink: Color, paper: Option<Color>, width: f64) -> Fill {
    let mut p = Pattern::new(curvexa_core::postscript::tile(name, ink, paper, 3.0), width, width);
    p.h = p.w * curvexa_core::postscript::cell_height(name) / 100.0;
    Fill::Pattern(Box::new(p))
}

/// A row of the gradient with its colour stops; a click on the row adds a stop there.
fn fountain_bar(ui: &mut egui::Ui, f: &mut Fountain) {
    let (bar, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(520.0), 26.0), Sense::click());
    const N: u32 = 64;
    let mut mesh = egui::Mesh::default();
    for i in 0..=N {
        let x = bar.left() + bar.width() * i as f32 / N as f32;
        let c = color32(f.color(i as f64 / N as f64));
        mesh.colored_vertex(pos2(x, bar.top()), c);
        mesh.colored_vertex(pos2(x, bar.bottom()), c);
    }
    for i in 0..N {
        let k = i * 2;
        mesh.add_triangle(k, k + 1, k + 2);
        mesh.add_triangle(k + 1, k + 3, k + 2);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().rect_stroke(bar, 0.0, (1.0, Color32::from_white_alpha(70)), egui::StrokeKind::Outside);
    for s in &f.stops {
        let x = bar.left() + bar.width() * s.pos as f32;
        let tip = pos2(x, bar.bottom() + 1.0);
        ui.painter().add(egui::Shape::convex_polygon(vec![tip, tip + vec2(-5.0, 8.0), tip + vec2(5.0, 8.0)], color32(s.color), (1.0, Color32::WHITE)));
    }
    let resp = resp.on_hover_text("Click to add a colour here");
    if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
        let t = ((pos.x - bar.left()) / bar.width()).clamp(0.01, 0.99) as f64;
        f.stops.push(curvexa_core::fountain::Stop { pos: t, color: f.color(t) });
        f.stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    }
    ui.add_space(10.0);
}

/// The Outline Pen dialog's working copy.
pub struct PenDialog {
    stroke: Option<Stroke>,
    overprint: bool,
    applied: Option<(Option<Stroke>, bool)>,
}

/// Outline widths offered in the Outline Pen dialog, points (0 = hairline).
const WIDTHS: [f64; 16] = [0.0, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 10.0, 12.0, 16.0, 24.0, 36.0];

impl App {
    /// Shows a palette on the strip: a built-in name or a palette file.
    pub fn choose_palette(&mut self, source: &str) {
        match colour::load_palette(source) {
            Ok((name, cols)) => {
                self.status = format!("{name}: {} colours", cols.len());
                self.edit.palette = (source != colour::BUILTIN[0]).then_some((name, cols));
                self.fills.source = source.to_string();
                self.remember_palette();
            }
            Err(e) => self.status = e,
        }
    }

    fn remember_palette(&self) {
        if let Some(dir) = curvexa_core::dirs::config() {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("palette.txt"), format!("{}\n{}", self.fills.columns, self.fills.source));
        }
    }

    /// Once, at the first frame: the palette and column count of the last session.
    pub fn restore_palette(&mut self) {
        if std::mem::replace(&mut self.fills.loaded, true) {
            return;
        }
        let Some(text) = curvexa_core::dirs::config().and_then(|d| std::fs::read_to_string(d.join("palette.txt")).ok()) else { return };
        let mut lines = text.lines();
        self.fills.columns = lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(2).clamp(1, 6);
        if let Some(source) = lines.next().map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok((name, cols)) = colour::load_palette(source) {
                self.edit.palette = (source != colour::BUILTIN[0]).then_some((name, cols));
                self.fills.source = source.to_string();
            }
        }
    }

    /// The palettes to choose from, as menu entries; returns the one clicked.
    fn palette_list(&self, ui: &mut egui::Ui) -> Option<String> {
        let mut chosen = None;
        let current = if self.fills.source.is_empty() { colour::BUILTIN[0] } else { self.fills.source.as_str() };
        for name in colour::BUILTIN {
            if ui.radio(current == name, name).clicked() {
                chosen = Some(name.to_string());
            }
        }
        let files = colour::palette_files();
        let mut tops: Vec<&str> = files.iter().map(|(g, _)| g.split(" / ").next().unwrap_or(g)).collect();
        tops.dedup();
        for top in tops {
            ui.menu_button(format!("{top} palettes"), |ui| {
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    let mut groups: Vec<&str> = files.iter().filter(|(g, _)| g.split(" / ").next() == Some(top)).map(|(g, _)| g.as_str()).collect();
                    groups.dedup();
                    for group in groups {
                        let mut list = |ui: &mut egui::Ui| {
                            for (_, p) in files.iter().filter(|(g, _)| g == group) {
                                let source = p.to_string_lossy().into_owned();
                                if ui.radio(current == source, p.file_stem().unwrap_or_default().to_string_lossy()).clicked() {
                                    chosen = Some(source);
                                }
                            }
                        };
                        match group.strip_prefix(top).map(|r| r.trim_start_matches(" / ")) {
                            Some(rest) if !rest.is_empty() => drop(ui.menu_button(rest, |ui| egui::ScrollArea::vertical().max_height(420.0).show(ui, list))),
                            _ => list(ui),
                        }
                    }
                });
            });
        }
        chosen
    }

    /// The palette strip's menu: which palette it shows, how many columns, and the palette commands.
    pub fn palette_chooser(&mut self, ui: &mut egui::Ui) {
        if let Some(source) = self.palette_list(ui) {
            self.choose_palette(&source);
        }
        ui.separator();
        ui.menu_button("Columns", |ui| {
            for n in 1..=6 {
                if ui.radio(self.fills.columns == n, n.to_string()).clicked() {
                    self.fills.columns = n;
                    self.remember_palette();
                }
            }
        });
        ui.separator();
        self.palette_menu(ui);
    }

    /// Gives the selection this fill colour, as a click on a palette swatch does.
    pub fn paint_fill(&mut self, col: Color) {
        if self.restyle_selection(|s| s.color = Some(col)) || self.color_mesh_node(col) || self.color_fill_stop(col) {
            return;
        }
        let cmd = self.each(|id| Command::SetFill { id, fill: Fill::Solid(col) });
        self.apply(cmd);
    }

    /// Gives the selection's outlines this colour (objects without an outline get a 0.5 pt one).
    /// The selection's outline at `width` points (0 = hairline), or none; black where there was none.
    pub fn outline_width(&mut self, width: Option<f64>) {
        let doc = &self.engine.doc;
        let cmds = self
            .sel
            .iter()
            .filter_map(|&id| doc.find(id))
            .map(|s| Command::SetStroke { id: s.id, stroke: width.map(|w| Stroke { width: w, ..s.stroke.clone().unwrap_or(Stroke::solid(Color::BLACK, w)) }) })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// Ctrl+click on a swatch: a tenth of that colour goes into the selection's uniform fills
    /// (or outlines).
    pub fn mix_colour(&mut self, col: Color, outline: bool) {
        let doc = &self.engine.doc;
        let cmds = self
            .sel
            .iter()
            .filter_map(|&id| doc.find(id))
            .filter_map(|s| match (&s.fill, &s.stroke) {
                (Fill::Solid(c), _) if !outline => Some(Command::SetFill { id: s.id, fill: Fill::Solid(curvexa_core::blend::mix(*c, col, 0.1)) }),
                (_, Some(st)) if outline => Some(Command::SetStroke { id: s.id, stroke: Some(Stroke { color: curvexa_core::blend::mix(st.color, col, 0.1), ..st.clone() }) }),
                _ => None,
            })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// A colour's name for a tooltip: the spot ink's, or its ink percentages.
    pub fn colour_label(&self, c: Color) -> String {
        match c {
            Color::Spot { ink, .. } => self.engine.doc.inks.iter().find(|i| i.id == ink).map_or("Spot colour".into(), |i| i.name.clone()),
            c => curvexa_core::edit::colour_name(c),
        }
    }

    pub fn paint_outline(&mut self, col: Color) {
        let doc = &self.engine.doc;
        let cmds = self
            .sel
            .iter()
            .filter_map(|&id| doc.find(id))
            .map(|s| {
                let width = s.stroke.as_ref().map_or(0.5, |st| st.width);
                Command::SetStroke { id: s.id, stroke: Some(Stroke { color: col, ..s.stroke.clone().unwrap_or(Stroke::solid(col, width)) }) }
            })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// The shades of a swatch that was pressed and held: lighter above, darker below, the
    /// neighbouring hues to the sides. A left click fills, a right click outlines.
    pub fn shades_popup(&mut self, ctx: &egui::Context) {
        let Some((base, at)) = self.fills.shades else { return };
        let [h, s, b] = rgb_to_hsb(base.to_rgb());
        let mut picked: Option<(Color, bool)> = None;
        let area = egui::Area::new(egui::Id::unique("swatch_shades")).order(egui::Order::Foreground).fixed_pos(at).pivot(egui::Align2::RIGHT_TOP).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(1.0);
                for row in -3i32..=3 {
                    ui.horizontal(|ui| {
                        for col in -3i32..=3 {
                            let k = row.unsigned_abs() as f64 / 4.0;
                            let (s2, b2) = if row < 0 { (s * (1.0 - k), b + (1.0 - b) * k) } else { (s, b * (1.0 - k)) };
                            let [r, g, bl] = hsb_to_rgb([h + col as f64 * 0.02, s2, b2]);
                            let c = if (row, col) == (0, 0) { base } else { Model::of(base).keep(Color::Rgb { r, g, b: bl }) };
                            let resp = chip(ui, c, Vec2::splat(18.0), &curvexa_core::edit::colour_name(c.process()));
                            if resp.clicked() {
                                picked = Some((c, false));
                            }
                            if resp.secondary_clicked() {
                                picked = Some((c, true));
                            }
                        }
                    });
                }
            });
        });
        if let Some((c, outline)) = picked {
            if outline { self.paint_outline(c) } else { self.paint_fill(c) }
            self.fills.shades = None;
        } else if ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.fills.shades = None;
        }
    }

    /// The fill and outline boxes at the right of the status bar, with their values, as
    /// CorelDRAW shows them; a double-click opens Edit Fill or Outline Pen.
    pub fn status_chips(&mut self, ui: &mut egui::Ui, fill: &Fill, stroke: &Option<Stroke>) {
        let text = |s: String| egui::RichText::new(s).size(11.5).color(crate::ui_style::MUTED);
        let none = |ui: &mut egui::Ui, r: Rect| {
            ui.painter().rect_stroke(r, 2.0, (1.0, crate::ui_style::MUTED), egui::StrokeKind::Inside);
            ui.painter().line_segment([r.left_bottom(), r.right_top()], (1.0, Color32::from_rgb(0xE5, 0x48, 0x4D)));
        };
        let doc = &self.engine.doc;
        let outline = stroke.as_ref().map_or("None".to_string(), |s| format!("{}  {}", colour::describe(s.color, doc), if s.width > 0.0 { format!("{:.2} pt", s.width) } else { "Hairline".into() }));
        let filled = match fill {
            Fill::None => "None".to_string(),
            Fill::Solid(c) => colour::describe(*c, doc),
            Fill::Linear { .. } | Fill::Fountain(_) => "Fountain".into(),
            Fill::Pattern(_) => KINDS.iter().find(|k| k.0 == kind_of(fill)).map_or("Pattern", |k| k.1).trim_end_matches(" fill").to_string(),
            Fill::Texture(_) => "Texture".into(),
            Fill::Mesh(_) => "Mesh".into(),
        };
        let (mut edit_fill, mut edit_pen) = (false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(text(outline));
            let (r, resp) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::click());
            match stroke {
                Some(s) => drop(ui.painter().rect_stroke(r.shrink(1.0), 2.0, (3.0, color32(s.color)), egui::StrokeKind::Inside)),
                None => none(ui, r),
            }
            edit_pen = resp.on_hover_text("Outline: double-click for the Outline Pen dialog (F12)").double_clicked();
            ui.add_space(10.0);
            ui.label(text(filled));
            let (r, resp) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::click());
            match ink_of(fill) {
                Some(_) if matches!(fill, Fill::Linear { .. } | Fill::Fountain(_)) => {
                    let f = match fill {
                        Fill::Fountain(f) => (**f).clone(),
                        Fill::Linear { start, end, angle } => Fountain::two(curvexa_core::fountain::Kind::Linear, *start, *end, *angle),
                        _ => unreachable!(),
                    };
                    let mut mesh = egui::Mesh::default();
                    for i in 0..=8u32 {
                        let c = color32(f.color(i as f64 / 8.0));
                        let x = r.left() + r.width() * i as f32 / 8.0;
                        mesh.colored_vertex(pos2(x, r.top()), c);
                        mesh.colored_vertex(pos2(x, r.bottom()), c);
                    }
                    for i in 0..8u32 {
                        mesh.add_triangle(i * 2, i * 2 + 1, i * 2 + 2);
                        mesh.add_triangle(i * 2 + 1, i * 2 + 3, i * 2 + 2);
                    }
                    ui.painter().add(egui::Shape::mesh(mesh));
                }
                Some(c) => drop(ui.painter().rect_filled(r, 2.0, color32(c))),
                None => none(ui, r),
            }
            edit_fill = resp.on_hover_text("Fill: double-click for the Edit Fill dialog (F11)").double_clicked();
        });
        if edit_fill {
            self.open_fill_dialog();
        }
        if edit_pen {
            self.open_pen_dialog();
        }
    }

    /// Opens Edit Fill on the selection (F11, or a double-click on the status bar's fill box).
    pub fn open_fill_dialog(&mut self) {
        let Some(first) = self.sel.first().and_then(|&id| self.engine.doc.find(id)) else {
            self.status = "Select an object first, then edit its fill".into();
            return;
        };
        let mut fill = first.fill.clone();
        if let Fill::Linear { start, end, angle } = fill {
            fill = Fill::Fountain(Box::new(Fountain::two(curvexa_core::fountain::Kind::Linear, start, end, angle)));
        }
        let ink = ink_of(&fill).unwrap_or(Color::BLACK);
        let (winding, overprint) = (!first.even_odd, first.overprint_fill);
        self.engine.commit();
        self.fills.pen = None;
        self.fills.dialog = Some(FillDialog {
            kind: kind_of(&fill),
            old: fill.clone(),
            ink,
            winding,
            overprint,
            tab: 0,
            pick: Pick::new(ink),
            names: false,
            library: None,
            harmony: 0,
            variation: 0,
            sampling: false,
            applied: Some((fill.clone(), winding, overprint)),
            fill,
        });
    }

    /// The eyedropper of Edit Fill: takes the colour of the object clicked in the drawing.
    /// True while it is waiting for that click (the click is then used up).
    pub fn fill_sample(&mut self, p: Point, tol: f64) -> bool {
        let Some(d) = self.fills.dialog.as_mut().filter(|d| d.sampling) else { return false };
        d.sampling = false;
        let doc = &self.engine.doc;
        let hit = doc.pages[self.page].hit(p, tol).and_then(|id| doc.find(id));
        let sampled = hit.and_then(|s| ink_of(&s.fill).or(s.stroke.as_ref().map(|st| st.color)));
        if let (Some(c), Fill::Solid(mine)) = (sampled, &mut d.fill) {
            *mine = c;
        }
        true
    }

    /// True while a fill or outline dialog holds the drawing in preview.
    pub fn fill_dialog_open(&self) -> bool {
        self.fills.dialog.is_some() || self.fills.pen.is_some()
    }

    pub fn fill_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.fills.dialog.take() else { return };
        if self.sel.is_empty() {
            return self.engine.cancel();
        }
        if d.sampling {
            // The dialog steps aside until a colour is clicked in the drawing.
            egui::Area::new(egui::Id::unique("fill_sampling")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, vec2(0.0, 96.0)).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| ui.label("Click an object in the drawing to take its colour  \u{00B7}  Esc returns to Edit Fill"));
            });
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                d.sampling = false;
            }
            self.fills.dialog = Some(d);
            return;
        }
        let mut close: Option<bool> = None;
        egui::Modal::new(egui::Id::unique("edit_fill")).show(ctx, |ui| {
            ui.set_width(600.0);
            ui.heading("Edit Fill");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (k, tip) in KINDS {
                    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 26.0), Sense::click());
                    if d.kind == k {
                        ui.painter().rect_filled(rect, 4.0, crate::ui_style::ACCENT.gamma_multiply(0.6));
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 4.0, Color32::from_white_alpha(22));
                    }
                    kind_icon(ui.painter(), rect, k, if d.kind == k || resp.hovered() { Color32::WHITE } else { crate::ui_style::TEXT });
                    if resp.on_hover_text(tip).clicked() && d.kind != k {
                        d.set_kind(k, &self.engine.doc);
                    }
                }
                ui.add_space(12.0);
                ui.label(egui::RichText::new(KINDS.iter().find(|x| x.0 == d.kind).map_or("Mesh fill", |x| x.1)).strong());
            });
            ui.separator();
            ui.allocate_ui_with_layout(vec2(600.0, 330.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_height(330.0);
                self.fill_page(ui, &mut d);
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.winding, "Fill winding").on_hover_text("Fill every part the outline winds round; off = overlapping parts of a curve leave holes (even-odd)");
                ui.checkbox(&mut d.overprint, "Overprint fill").on_hover_text("The fill prints over what is beneath it instead of knocking it out");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_sized([80.0, 24.0], egui::Button::new("Cancel")).clicked() {
                        close = Some(false);
                    }
                    if ui.add_sized([80.0, 24.0], egui::Button::new("OK")).clicked() {
                        close = Some(true);
                    }
                });
            });
        });
        if close.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) && ctx.memory(|m| m.focused().is_none()) {
            close = Some(false);
        }
        // The drawing follows the dialog; OK keeps the change as one undo step.
        let state = (d.fill.clone(), d.winding, d.overprint);
        if d.applied.as_ref() != Some(&state) {
            let base = self.engine.base();
            let cmds = self
                .sel
                .iter()
                .filter_map(|&id| base.find(id))
                .flat_map(|s| [Command::SetFill { id: s.id, fill: state.0.clone() }, Command::SetOverprint { id: s.id, fill: state.2, line: s.overprint_line }, Command::SetFillRule { id: s.id, even_odd: !state.1 }])
                .collect();
            self.preview(Command::Batch(cmds));
            d.applied = Some(state);
        }
        match close {
            Some(true) => self.engine.commit(),
            Some(false) => self.engine.cancel(),
            None => self.fills.dialog = Some(d),
        }
    }

    /// The page of the dialog for the fill type chosen.
    fn fill_page(&mut self, ui: &mut egui::Ui, d: &mut FillDialog) {
        match d.kind {
            Kind::None => drop(ui.weak("The object has no fill: what is behind it shows through.")),
            Kind::Mesh => drop(ui.weak("This object has a mesh fill. Shape and colour it with the Mesh Fill tool (M), or pick another fill type above.")),
            Kind::Uniform => self.uniform_page(ui, d),
            Kind::Fountain => {
                let Fill::Fountain(f) = &mut d.fill else { return };
                fountain_bar(ui, f);
                ui.horizontal_wrapped(|ui| crate::fountain_props(ui, f));
                ui.add_space(6.0);
                ui.weak("Type, angle, centre, edge pad and colour direction, then each colour with its position. Click the bar to add a colour.");
            }
            Kind::Texture => {
                let Fill::Texture(t) = &mut d.fill else { return };
                ui.horizontal_wrapped(|ui| crate::texture_props(ui, t));
                ui.add_space(6.0);
                ui.weak("Kind, the two colours, texture number, feature size, angle, softness and detail.");
            }
            Kind::TwoColour | Kind::Vector | Kind::Bitmap | Kind::PostScript => self.pattern_page(ui, d),
        }
    }

    fn pattern_page(&mut self, ui: &mut egui::Ui, d: &mut FillDialog) {
        use curvexa_core::pattern::{PRESETS, preset};
        let paper = Some(Color::cmyk(0.0, 0.0, 0.0, 0.0));
        let colours = match &d.fill {
            Fill::Pattern(p) => match &p.tile {
                Tile::TwoColor { fore, back, .. } => (*fore, *back),
                _ => (d.ink, paper),
            },
            _ => (d.ink, paper),
        };
        let width = match &d.fill {
            Fill::Pattern(p) => p.w,
            _ => 10.0 * MM,
        };
        match d.kind {
            Kind::TwoColour => {
                ui.horizontal_wrapped(|ui| {
                    for name in PRESETS {
                        let on = matches!(&d.fill, Fill::Pattern(p) if matches!(&p.tile, Tile::TwoColor { rows, .. } if *rows == preset(name)));
                        if ui.selectable_label(on, name).clicked() {
                            if let Fill::Pattern(p) = &mut d.fill {
                                p.tile = Tile::TwoColor { rows: preset(name), fore: colours.0, back: colours.1 };
                            }
                        }
                    }
                });
            }
            Kind::PostScript => {
                ui.horizontal_wrapped(|ui| {
                    for name in curvexa_core::postscript::NAMES {
                        let on = matches!(&d.fill, Fill::Pattern(p) if curvexa_core::postscript::name_of(&p.tile) == Some(name));
                        if ui.selectable_label(on, name).clicked() {
                            d.fill = postscript_fill(name, colours.0, colours.1, width);
                        }
                    }
                });
            }
            Kind::Vector => {
                let made = self.engine.doc.patterns.clone();
                if made.is_empty() {
                    ui.weak("This document has no vector patterns yet. Select the objects of one tile and choose Object > Create > Pattern Fill; it is then listed here.");
                }
                ui.horizontal_wrapped(|ui| {
                    for (i, p) in made.iter().enumerate() {
                        let on = matches!(&d.fill, Fill::Pattern(q) if **q == *p);
                        if ui.selectable_label(on, format!("Vector pattern {}", i + 1)).clicked() {
                            d.fill = Fill::Pattern(Box::new(p.clone()));
                        }
                    }
                });
            }
            _ => {
                let mut pick: Option<std::path::PathBuf> = None;
                ui.horizontal(|ui| {
                    if ui.button("Choose image...").on_hover_text("Any picture file becomes the tile").clicked() {
                        pick = rfd::FileDialog::new().add_filter("Images", &["png", "jpg", "jpeg", "bmp", "tif", "tiff", "gif", "webp", "tga", "jp2"]).pick_file();
                    }
                    let textures = crate::bitmaps_ui::corel_files("Textures", &["tif", "tiff", "bmp", "jpg"]);
                    if !textures.is_empty() {
                        ui.menu_button("Installed textures", |ui| {
                            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                                for t in textures {
                                    if ui.button(t.file_stem().unwrap_or_default().to_string_lossy()).clicked() {
                                        pick = Some(t);
                                    }
                                }
                            });
                        });
                    }
                });
                if let Some(f) = pick {
                    match std::fs::read(&f).map_err(|e| e.to_string()).and_then(|b| curvexa_trace::Bitmap::decode(&b)) {
                        // 96 dpi, as imported bitmaps.
                        Ok(b) => d.fill = Fill::Pattern(Box::new(Pattern::new(Tile::Bitmap { png: b.png().into() }, b.w as f64 * 0.75, b.h as f64 * 0.75))),
                        Err(e) => self.status = format!("Could not read {}: {e}", f.display()),
                    }
                }
                if !matches!(&d.fill, Fill::Pattern(p) if matches!(p.tile, Tile::Bitmap { .. })) {
                    ui.weak("Choose a picture to tile across the object.");
                }
            }
        }
        if let Fill::Pattern(p) = &mut d.fill {
            if kind_of(&Fill::Pattern(p.clone())) == d.kind {
                ui.separator();
                ui.horizontal_wrapped(|ui| self.pattern_props(ui, p));
                ui.add_space(6.0);
                ui.weak("Tile, colours, tile width and height, angle, row or column offset, mirroring.");
            }
        }
    }

    fn uniform_page(&mut self, ui: &mut egui::Ui, d: &mut FillDialog) {
        let Fill::Solid(c) = &mut d.fill else { return };
        ui.horizontal(|ui| {
            for (i, t) in ["Models", "Mixers", "Palettes"].iter().enumerate() {
                ui.selectable_value(&mut d.tab, i, *t);
            }
        });
        ui.add_space(4.0);
        d.pick.sync(*c);
        match d.tab {
            0 => {
                ui.horizontal(|ui| {
                    viewer(ui, &mut d.pick, c, 250.0);
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.set_width(250.0);
                        ui.horizontal(|ui| {
                            // The colour the object had (left) and the new one; the arrows swap them.
                            if let Fill::Solid(old) = &mut d.old {
                                chip(ui, *old, vec2(46.0, 26.0), "The colour before");
                                if ui.button("\u{21C4}").on_hover_text("Swap the old and the new colour").clicked() {
                                    std::mem::swap(old, c);
                                }
                            }
                            chip(ui, *c, vec2(46.0, 26.0), "The new colour");
                            let eye = ui.add(egui::Button::new("Eyedropper").sense(Sense::click_and_drag())).on_hover_text(if cfg!(windows) { "Click, then click an object in the drawing to take its colour.\nOr press here, drag to any point on the screen (outside Curvexa too) and let go: that pixel's colour is taken" } else { "Click, then click an object in the drawing to take its colour" });
                            if eye.clicked() {
                                d.sampling = true;
                            }
                            if eye.drag_stopped() {
                                if let Some([r, g, b]) = crate::capture::pixel_under_cursor() {
                                    *c = Color::Rgb { r: r as f64 / 255.0, g: g as f64 / 255.0, b: b as f64 / 255.0 };
                                }
                            }
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("Color viewers:");
                            ComboBox::from_id_salt("colour_viewers").selected_text(["HSB - Hue Based (Default)", "HSB - Saturation Based", "HSB - Brightness Based"][d.pick.axis.min(2)]).width(170.0).show_ui(ui, |ui| {
                                for (i, n) in ["HSB - Hue Based (Default)", "HSB - Saturation Based", "HSB - Brightness Based"].iter().enumerate() {
                                    ui.selectable_value(&mut d.pick.axis, i, *n);
                                }
                            }).response.on_hover_text("Which part the bar beside the square shows");
                        });
                        ui.add_space(4.0);
                        fields(ui, &mut d.pick, c, false);
                        ui.add_space(6.0);
                        // The palette's name for this colour, and every palette colour by name.
                        let cols = self.palette_colours();
                        let name = cols.iter().find(|(_, x)| x == c).map_or(String::new(), |(n, _)| n.clone());
                        ui.horizontal(|ui| {
                            ui.label("Name:");
                            ComboBox::from_id_salt("colour_name").selected_text(name).width(170.0).show_ui(ui, |ui| {
                                for (n, x) in &cols {
                                    if ui.selectable_label(x == c, n).clicked() {
                                        *c = *x;
                                    }
                                }
                            });
                        });
                        if matches!(c, Color::Spot { .. }) {
                            ui.horizontal(|ui| crate::tint_edit(ui, c, &self.engine.doc));
                        }
                    });
                });
            }
            1 => {
                use curvexa_core::edit::{HARMONIES, turn_hue};
                const VARIATIONS: [&str; 6] = ["None", "Cooler", "Warmer", "Darker", "Lighter", "Less saturated"];
                ui.horizontal(|ui| {
                    ui.label("Hues:");
                    ComboBox::from_id_salt("harmony").selected_text(HARMONIES[d.harmony.min(HARMONIES.len() - 1)].0).width(170.0).show_ui(ui, |ui| {
                        for (i, (n, _)) in HARMONIES.iter().enumerate() {
                            ui.selectable_value(&mut d.harmony, i, *n);
                        }
                    });
                    ui.label("Variation:");
                    ComboBox::from_id_salt("variation").selected_text(VARIATIONS[d.variation.min(5)]).width(130.0).show_ui(ui, |ui| {
                        for (i, n) in VARIATIONS.iter().enumerate() {
                            ui.selectable_value(&mut d.variation, i, *n);
                        }
                    });
                });
                ui.add_space(8.0);
                let base = *c;
                let hues: Vec<Color> = std::iter::once(base).chain(HARMONIES[d.harmony.min(HARMONIES.len() - 1)].1.iter().map(|deg| turn_hue(base, *deg))).collect();
                let rows = if d.variation == 0 { 1 } else { 6 };
                let mut picked = None;
                for step in 0..rows {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        for hue in &hues {
                            let [h, s, b] = rgb_to_hsb(hue.to_rgb());
                            let t = step as f64 * 0.15;
                            let v = match d.variation {
                                1 => [h + (2.0 / 3.0 - h) * t, s, b],
                                2 => [h + (1.0 / 12.0 - h) * t, s, b],
                                3 => [h, s, b * (1.0 - t)],
                                4 => [h, s * (1.0 - t), b + (1.0 - b) * t],
                                5 => [h, s * (1.0 - t), b],
                                _ => [h, s, b],
                            };
                            let [r, g, bl] = hsb_to_rgb(v);
                            let col = if step == 0 { *hue } else { Model::of(base).keep(Color::Rgb { r, g, b: bl }) };
                            if chip(ui, col, vec2(44.0, 30.0), &curvexa_core::edit::colour_name(col.process())).clicked() {
                                picked = Some(col);
                            }
                        }
                    });
                }
                if let Some(col) = picked {
                    *c = col;
                }
                ui.add_space(8.0);
                ui.weak("The first box is the colour itself; the others are the hues that go with it. Click one to use it.");
            }
            _ => {
                let mut chosen = None;
                ui.horizontal(|ui| {
                    ui.label("Palette:");
                    let shown = d.library.as_ref().map_or_else(|| self.edit.palette.as_ref().map_or(colour::BUILTIN[0].to_string(), |p| p.0.clone()), |l| l.0.clone());
                    ui.menu_button(format!("{shown}  \u{25BE}"), |ui| chosen = self.palette_list(ui));
                    ui.checkbox(&mut d.names, "Show color names");
                });
                if let Some(source) = chosen {
                    match colour::load_palette(&source) {
                        Ok(lib) => d.library = Some(lib),
                        Err(e) => self.status = e,
                    }
                }
                let cols = d.library.as_ref().map_or_else(|| self.palette_colours(), |l| l.1.clone());
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(270.0).auto_shrink([false, false]).show(ui, |ui| {
                    if d.names {
                        for (n, x) in &cols {
                            ui.horizontal(|ui| {
                                let a = chip(ui, *x, vec2(28.0, 16.0), "").clicked();
                                if a || ui.selectable_label(x == c, format!("{n}   {}", curvexa_core::edit::colour_name(x.process()))).clicked() {
                                    *c = *x;
                                }
                            });
                        }
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                            for (n, x) in &cols {
                                let resp = chip(ui, *x, Vec2::splat(18.0), &format!("{n}\n{}", curvexa_core::edit::colour_name(x.process())));
                                if x == c {
                                    ui.painter().rect_stroke(resp.rect.expand(1.0), 2.0, (1.5, Color32::WHITE), egui::StrokeKind::Outside);
                                }
                                if resp.clicked() {
                                    *c = *x;
                                }
                            }
                        });
                    }
                });
            }
        }
    }

    /// Opens Outline Pen on the selection (F12, or a double-click on the status bar's outline box).
    pub fn open_pen_dialog(&mut self) {
        let Some(first) = self.sel.first().and_then(|&id| self.engine.doc.find(id)) else {
            self.status = "Select an object first, then edit its outline".into();
            return;
        };
        let (stroke, overprint) = (first.stroke.clone(), first.overprint_line);
        self.engine.commit();
        self.fills.dialog = None;
        self.fills.pen = Some(PenDialog { applied: Some((stroke.clone(), overprint)), stroke, overprint });
    }

    pub fn pen_dialog_ui(&mut self, ctx: &egui::Context) {
        use crate::OutlineEdit;
        let Some(mut d) = self.fills.pen.take() else { return };
        if self.sel.is_empty() {
            return self.engine.cancel();
        }
        let mut close: Option<bool> = None;
        egui::Modal::new(egui::Id::unique("outline_pen")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Outline Pen");
            ui.add_space(4.0);
            let mut on = d.stroke.is_some();
            if ui.checkbox(&mut on, "Outline").on_hover_text("Off: the object has no outline").changed() {
                d.stroke = OutlineEdit::On(on).apply(d.stroke.take());
            }
            let mut edit: Option<OutlineEdit> = None;
            if let Some(st) = &mut d.stroke {
                egui::Grid::new("pen").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Color:");
                    ui.horizontal(|ui| {
                        color_button(ui, &mut st.color);
                        ui.weak(curvexa_core::edit::colour_name(st.color.process()));
                    });
                    ui.end_row();
                    ui.label("Width:");
                    ui.horizontal(|ui| {
                        let name = |w: f64| if w <= 0.0 { "Hairline".to_string() } else { format!("{w} pt") };
                        ComboBox::from_id_salt("pen_width").selected_text(name(st.width)).width(90.0).show_ui(ui, |ui| {
                            for w in WIDTHS {
                                if ui.selectable_label(st.width == w, name(w)).clicked() {
                                    edit = Some(OutlineEdit::Width(w));
                                }
                            }
                        });
                        let mut w = st.width;
                        if ui.add(DragValue::new(&mut w).range(0.0..=500.0).speed(0.1).suffix(" pt").max_decimals(3)).changed() {
                            edit = Some(OutlineEdit::Width(w));
                        }
                        ui.weak(format!("{:.3} mm", st.width / MM));
                    });
                    ui.end_row();
                    ui.label("Style:");
                    let dash = crate::DASHES.iter().find(|(_, x)| *x == st.dash.as_slice()).map_or("Custom", |(n, _)| n);
                    ComboBox::from_id_salt("pen_style").selected_text(dash).width(160.0).show_ui(ui, |ui| {
                        for (name, x) in crate::DASHES {
                            if ui.selectable_label(dash == *name, *name).clicked() {
                                (st.dash, st.dash_start) = (x.to_vec(), 0.0);
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Dash start:");
                    ui.horizontal(|ui| {
                        let mut at = st.dash_offset();
                        let whole: f64 = st.dash_lengths().iter().sum();
                        if ui.add_enabled(whole > 0.0, DragValue::new(&mut at).range(0.0..=whole).speed(0.1).suffix(" pt").max_decimals(3)).on_hover_text("How far into the dash pattern the line begins").changed() {
                            st.dash_start = at / if st.width > 0.0 { st.width } else { 1.0 };
                        }
                    });
                    ui.end_row();
                    ui.label("Corners:");
                    ui.horizontal(|ui| {
                        for (j, n) in [(Join::Miter, "Mitered"), (Join::Round, "Round"), (Join::Bevel, "Beveled")] {
                            ui.selectable_value(&mut st.join, j, n);
                        }
                    });
                    ui.end_row();
                    ui.label("Miter limit:");
                    ui.horizontal(|ui| {
                        let mut m = st.miter_degrees();
                        if ui.add_enabled(st.join == Join::Miter, DragValue::new(&mut m).range(1.0..=45.0).speed(0.2).suffix("\u{00B0}")).on_hover_text("Mitered corners sharper than this are cut off square").changed() {
                            st.miter = m;
                        }
                    });
                    ui.end_row();
                    ui.label("Line caps:");
                    ui.horizontal(|ui| {
                        for (c, n) in [(Cap::Butt, "Square"), (Cap::Round, "Round"), (Cap::Square, "Extended square")] {
                            ui.selectable_value(&mut st.cap, c, n);
                        }
                    });
                    ui.end_row();
                    ui.label("Calligraphy:");
                    ui.horizontal(|ui| {
                        let (mut stretch, mut angle) = st.nib.map_or((100.0, 0.0), |n| (n.0 * 100.0, n.1));
                        ui.label("Stretch");
                        let a = ui.add(DragValue::new(&mut stretch).range(1.0..=100.0).suffix(" %")).on_hover_text("How thick the nib is: 100 % is the round nib, less a flat one").changed();
                        ui.label("Angle");
                        let b = ui.add(DragValue::new(&mut angle).range(-180.0..=180.0).suffix("\u{00B0}")).on_hover_text("How the flat nib is held").changed();
                        if a || b {
                            st.nib = (stretch < 99.95).then_some((stretch / 100.0, angle));
                        }
                        if ui.small_button("Default").on_hover_text("The round nib").clicked() {
                            st.nib = None;
                        }
                    });
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut st.behind, "Behind fill").on_hover_text("The outline lies under the fill, so only its outer half shows");
                        ui.checkbox(&mut st.scale, "Scale with object").on_hover_text("The outline gets thicker and thinner as the object is scaled");
                    });
                    ui.end_row();
                    ui.label("Arrows:");
                    ui.horizontal(|ui| {
                        for (start, label) in [(true, "Start"), (false, "End")] {
                            let has = if start { st.start_arrow.is_some() } else { st.end_arrow.is_some() };
                            let mut now = has;
                            if ui.checkbox(&mut now, label).on_hover_text("An arrowhead at this end of an open curve").changed() {
                                edit = Some(OutlineEdit::Arrow { start, on: now });
                            }
                        }
                        if !self.extras.arrows.is_empty() {
                            ui.menu_button("Drawn arrowheads", |ui| {
                                for (i, a) in self.extras.arrows.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.label(format!("Drawn {}", i + 1));
                                        for (start, label) in [(true, "Start"), (false, "End")] {
                                            if ui.small_button(label).clicked() {
                                                edit = Some(OutlineEdit::Custom { start, head: a.clone() });
                                            }
                                        }
                                    });
                                }
                            });
                        }
                    });
                    ui.end_row();
                });
            }
            if let Some(e) = edit {
                d.stroke = e.apply(d.stroke.take());
            }
            ui.add_space(4.0);
            ui.checkbox(&mut d.overprint, "Overprint outline").on_hover_text("The outline prints over what is beneath it instead of knocking it out");
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_sized([80.0, 24.0], egui::Button::new("Cancel")).clicked() {
                    close = Some(false);
                }
                if ui.add_sized([80.0, 24.0], egui::Button::new("OK")).clicked() {
                    close = Some(true);
                }
            });
        });
        if close.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) && ctx.memory(|m| m.focused().is_none()) {
            close = Some(false);
        }
        let state = (d.stroke.clone(), d.overprint);
        if d.applied.as_ref() != Some(&state) {
            let base = self.engine.base();
            let cmds = self
                .sel
                .iter()
                .filter_map(|&id| base.find(id))
                .flat_map(|s| [Command::SetStroke { id: s.id, stroke: state.0.clone() }, Command::SetOverprint { id: s.id, fill: s.overprint_fill, line: state.1 }])
                .collect();
            self.preview(Command::Batch(cmds));
            d.applied = Some(state);
        }
        match close {
            Some(true) => self.engine.commit(),
            Some(false) => self.engine.cancel(),
            None => self.fills.pen = Some(d),
        }
    }
}
