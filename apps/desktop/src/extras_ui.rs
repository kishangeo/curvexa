//! The Impact tool, Border and Grommet, Pointillizer, PhotoCocktail, Validate
//! Barcode, the Object Data Manager and object hints, Font Playground and Font
//! Manager, web rollovers and Flash export, screen capture and scanning (WIA).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::canvas::Tool;
use crate::{App, MM};
use curvexa_core::extras::{self, Impact};
use curvexa_core::{Color, Command, Geometry, Shape, ShapeId};
use curvexa_trace::bitmap::Bitmap;
use curvexa_trace::mosaic;
use eframe::egui::{self};
use crate::ui_style::{DragValue, Slider};
use kurbo::{Affine, Rect};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub struct ExtrasState {
    pub impact: Impact,
    pub impact_colour: Color,
    /// Border and Grommet: border width, inset, spacing, diameter (mm), colour.
    pub grommet: Option<(f64, f64, f64, f64, Color)>,
    pub points: Option<mosaic::Points>,
    /// PhotoCocktail: tile folder, cells across, tint.
    pub cocktail: Option<(Option<std::path::PathBuf>, u32, f64)>,
    pub validate: Option<Vec<(bool, String)>>,
    pub data_window: bool,
    new_field: String,
    pub hints: bool,
    pub fonts: Option<FontWindow>,
    /// Screen capture: when to take it.
    pub capture_at: Option<std::time::Instant>,
    /// A scan running in the background: its result when done.
    pub scan: Option<Arc<Mutex<Option<Result<std::path::PathBuf, String>>>>>,
    /// Bevel window: width (mm), light angle, strength, emboss.
    pub bevel: Option<(f64, f64, f64, bool)>,
    pub calendar: Option<crate::wizards_ui::CalendarOpts>,
    /// Colour Chart Creator: swatches across.
    pub chart: Option<usize>,
    pub timer: crate::wizards_ui::Timer,
    /// Edit PowerClip: the frame and the contents taken out to edit.
    pub clip_edit: Option<(ShapeId, Vec<ShapeId>)>,
    /// Copy PowerClip From: waiting for a click on the PowerClip to copy.
    pub copy_clip: bool,
    pub converter: Option<crate::wizards_ui::Converter>,
    pub converting: Option<crate::wizards_ui::Converting>,
    /// Arrowheads drawn with Tools > Create > Arrowhead (made for a 1 pt line).
    pub arrows: Vec<curvexa_core::Arrow>,
    /// Layout > Page Number Settings window: start number and style.
    pub numbering: Option<curvexa_core::edit::PageNumbering>,
    /// Text > Encode window: the chosen code page (index into encode_ui::PAGES).
    pub encode: Option<usize>,
}

impl Default for ExtrasState {
    fn default() -> Self {
        ExtrasState {
            impact: Impact::default(),
            impact_colour: Color::BLACK,
            grommet: None,
            points: None,
            cocktail: None,
            validate: None,
            data_window: false,
            new_field: String::new(),
            hints: true,
            fonts: None,
            capture_at: None,
            scan: None,
            bevel: None,
            calendar: None,
            chart: None,
            timer: Default::default(),
            clip_edit: None,
            copy_clip: false,
            converter: None,
            converting: None,
            arrows: vec![],
            numbering: None,
            encode: None,
        }
    }
}

pub struct FontWindow {
    sample: String,
    size: f32,
    filter: String,
    /// Installed fonts tab instead of the playground.
    installed: bool,
    families: Vec<String>,
    cache: HashMap<(String, String, u32), Option<egui::TextureHandle>>,
}

/// `text` in `family` drawn black on transparent, `px` high.
pub(crate) fn text_texture(ctx: &egui::Context, family: &str, text: &str, px: f32) -> Option<egui::TextureHandle> {
    let path = curvexa_core::text::outline(text, family, px as f64, curvexa_core::text::Align::Left);
    let b = kurbo::Shape::bounding_box(&path);
    if b.width() <= 0.0 || b.width() > 4000.0 {
        return None;
    }
    let (w, h) = ((b.width() + 4.0).ceil() as u32, (px * 1.4).ceil() as u32);
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    let mut pb = tiny_skia::PathBuilder::new();
    let place = Affine::translate((2.0 - b.x0, px as f64 * 1.05)) * path;
    for el in place.iter() {
        match el {
            kurbo::PathEl::MoveTo(p) => pb.move_to(p.x as f32, p.y as f32),
            kurbo::PathEl::LineTo(p) => pb.line_to(p.x as f32, p.y as f32),
            kurbo::PathEl::QuadTo(a, p) => pb.quad_to(a.x as f32, a.y as f32, p.x as f32, p.y as f32),
            kurbo::PathEl::CurveTo(a, c, p) => pb.cubic_to(a.x as f32, a.y as f32, c.x as f32, c.y as f32, p.x as f32, p.y as f32),
            kurbo::PathEl::ClosePath => pb.close(),
        }
    }
    let p = pb.finish()?;
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(0, 0, 0, 255);
    pm.fill_path(&p, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
    let img = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], pm.data());
    Some(ctx.load_texture(format!("font:{family}"), img, egui::TextureOptions::LINEAR))
}

impl App {
    /// The selection as pixels (a bitmap as it is, other objects drawn at 150 dpi)
    /// and where it lies on the page.
    pub fn selection_pixels(&self) -> Option<(Bitmap, Rect)> {
        let doc = &self.engine.doc;
        if let [id] = self.sel[..] {
            if let Some(s) = doc.find(id).filter(|s| matches!(s.geometry, Geometry::Image { .. })) {
                return Some((Bitmap::of(s)?, s.bbox()));
            }
        }
        let shapes: Vec<Shape> = doc.pages[self.page].layers.iter().flat_map(|l| &l.shapes).filter(|s| self.sel.contains(&s.id)).cloned().collect();
        let bb = curvexa_render::seen(&crate::bitmaps_ui::page_of(shapes.clone()))?;
        let k = 150.0 / 72.0;
        let (w, h) = (crate::bitmaps_ui::whole(bb.width() * k), crate::bitmaps_ui::whole(bb.height() * k));
        if w == 0 || h == 0 || w as u64 * h as u64 > 60_000_000 {
            return None;
        }
        let pm = crate::bitmaps_ui::rasterise(shapes, Affine::scale(k) * Affine::translate(-bb.origin().to_vec2()), w, h, false)?;
        let png = pm.encode_png().ok()?;
        Some((Bitmap::decode(&png).ok()?, bb))
    }

    pub fn impact_props(&mut self, ui: &mut egui::Ui) {
        if self.tool != Tool::Impact {
            return;
        }
        let o = &mut self.extras.impact;
        ui.selectable_value(&mut o.radial, true, "Radial");
        ui.selectable_value(&mut o.radial, false, "Parallel");
        ui.label("Lines");
        ui.add(DragValue::new(&mut o.lines).range(3..=600));
        ui.label("Width");
        ui.add(DragValue::new(&mut o.width).range(0.1..=100.0).speed(0.1).suffix(" pt"));
        ui.label("Variety");
        ui.add(DragValue::new(&mut o.variety).range(0.0..=1.0).speed(0.01));
        ui.label(if o.radial { "Clear middle" } else { "Angle" });
        if o.radial {
            ui.add(DragValue::new(&mut o.inner).range(0.0..=0.95).speed(0.01));
        } else {
            ui.add(DragValue::new(&mut o.inner).range(-180.0..=180.0).suffix("°"));
        }
        if ui.button("New pattern").on_hover_text("Another random arrangement").clicked() {
            o.seed = o.seed.wrapping_add(1);
        }
        crate::edit_ui::cmyk_edit(ui, &mut self.extras.impact_colour);
        ui.separator();
    }

    pub fn impact_shape(&self, r: Rect) -> Option<Shape> {
        (r.width() > 1.0 && r.height() > 1.0).then(|| extras::impact(r, &self.extras.impact, self.extras.impact_colour))
    }

    pub fn extras_tools_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Border and Grommet...").on_hover_text("A border round the page and grommet marks for banners").clicked() {
            self.extras.grommet = Some((10.0, 15.0, 300.0, 10.0, Color::cmyk(0.0, 0.0, 0.0, 1.0)));
        }
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Pointillizer...")).on_hover_text("The selection remade as coloured dots").clicked() {
            self.extras.points = Some(mosaic::Points { across: 40, size: 1.0, vary: false, squares: false });
        }
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("PhotoCocktail...")).on_hover_text("The selection remade from a folder of photos as tiles").clicked() {
            self.extras.cocktail = Some((None, 30, 0.25));
        }
        let has_code = self.sel.iter().any(|id| self.engine.doc.object_data.get(id).is_some_and(|d| d.contains_key(extras::BARCODE_FIELD)));
        if ui.add_enabled(has_code, egui::Button::new("Validate Barcode")).on_hover_text("Checks the selected barcode's data, bar width, quiet zones and colour").clicked() {
            self.validate_barcode();
        }
        if ui.button(&*crate::ui_style::keys("Options...    Ctrl+J")).clicked() {
            self.options_open = true;
        }
        ui.separator();
        ui.menu_button("Create", |ui| {
            if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Arrowhead from Selection")).on_hover_text("The selected shapes become an arrowhead (their right-most point is the tip); choose it from Arrowheads on the outline property bar").clicked() {
                let path: kurbo::BezPath = self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).flat_map(|s| s.to_path().into_iter()).collect();
                match curvexa_core::Arrow::from_shape(&path, 1.0) {
                    Some(a) => {
                        self.extras.arrows.push(a);
                        self.status = format!("Arrowhead {} made: pick it under Arrowheads on the outline property bar", self.extras.arrows.len());
                    }
                    None => self.status = "Select a shape with some width and height".into(),
                }
            }
            if ui.button("Pattern from Selection").clicked() {
                self.create_pattern();
            }
        });
        self.wizards_menu(ui);
        ui.separator();
        if ui.button("Object Data Manager...").clicked() {
            self.extras.data_window = true;
        }
        if ui.button("Font Manager...").clicked() {
            self.open_fonts(true);
        }
        ui.separator();
        if ui.button("Capture Screen").on_hover_text("Curvexa steps aside, the whole screen is taken after 2 s and comes in as a bitmap").clicked() {
            self.start_capture(ui.ctx());
        }
        if cfg!(windows) && ui.add_enabled(self.extras.scan.is_none(), egui::Button::new("Acquire Image (scanner or camera)...")).on_hover_text("Windows' own scanning dialog (WIA)").clicked() {
            self.start_scan();
        }
    }

    pub fn open_fonts(&mut self, installed: bool) {
        self.extras.fonts = Some(FontWindow { sample: "The quick brown fox jumps over the lazy dog 0123".into(), size: 28.0, filter: String::new(), installed, families: curvexa_core::text::families(), cache: HashMap::new() });
    }

    fn validate_barcode(&mut self) {
        let doc = &self.engine.doc;
        let page: Vec<Shape> = doc.pages[self.page].layers.iter().flat_map(|l| l.shapes.iter().cloned()).collect();
        let Some((id, field)) = self.sel.iter().find_map(|id| Some((*id, doc.object_data.get(id)?.get(extras::BARCODE_FIELD)?.clone()))) else { return };
        let Some(s) = doc.find(id) else { return };
        self.extras.validate = Some(extras::validate_barcode(&field, s, &page));
    }

    fn start_scan(&mut self) {
        if curvexa_core::dirs::fenced() {
            return;
        }
        let slot: Arc<Mutex<Option<Result<std::path::PathBuf, String>>>> = Arc::new(Mutex::new(None));
        let out = slot.clone();
        std::thread::spawn(move || {
            let script = "$d = New-Object -ComObject WIA.CommonDialog; try { $i = $d.ShowAcquireImage() } catch { Write-Error $_.Exception.Message; exit 3 }; if ($null -eq $i) { exit 2 }; $p = Join-Path $env:TEMP ('curvexa_scan.' + $i.FileExtension); if (Test-Path $p) { Remove-Item $p }; $i.SaveFile($p); Write-Output $p";
            let r = std::process::Command::new("powershell").args(["-NoProfile", "-STA", "-Command", script]).output();
            let res = match r {
                Ok(o) if o.status.success() => Ok(std::path::PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())),
                Ok(o) if o.status.code() == Some(2) => Err("scanning cancelled".into()),
                Ok(o) => Err(format!("no scanner or camera found ({})", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("").trim())),
                Err(e) => Err(e.to_string()),
            };
            *out.lock().unwrap() = Some(res);
        });
        self.extras.scan = Some(slot);
        self.status = "Waiting for the scanner dialog...".into();
    }

    /// Adds a picture file as a bitmap object, selected.
    fn add_picture(&mut self, bytes: Vec<u8>) {
        match crate::image_shape(bytes, &self.engine.doc.pages[self.page]) {
            Ok((s, note)) => {
                self.status = note;
                let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape: s });
                if !ids.is_empty() {
                    self.sel = ids;
                }
            }
            Err(e) => self.status = e,
        }
    }

    /// Tools > Capture Screen: Curvexa steps aside, `capture_due` does the rest.
    pub fn start_capture(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        self.extras.capture_at = Some(std::time::Instant::now() + std::time::Duration::from_millis(2000));
    }

    /// Takes the screen once Curvexa has stepped aside, then comes back.
    pub fn capture_due(&mut self, ctx: &egui::Context) {
        if let Some(at) = self.extras.capture_at {
            if std::time::Instant::now() >= at {
                self.extras.capture_at = None;
                match if curvexa_core::dirs::fenced() { Err("test run".into()) } else { crate::capture::screen() } {
                    Ok(png) => self.add_picture(png),
                    Err(e) => self.status = format!("Capture failed: {e}"),
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }

    pub fn extras_windows(&mut self, ctx: &egui::Context) {
        // A scan finishing.
        if let Some(slot) = &self.extras.scan {
            let done = slot.lock().unwrap().take();
            match done {
                Some(Ok(p)) => {
                    self.extras.scan = None;
                    match std::fs::read(&p) {
                        Ok(b) => self.add_picture(b),
                        Err(e) => self.status = e.to_string(),
                    }
                }
                Some(Err(e)) => {
                    self.extras.scan = None;
                    self.status = e;
                }
                None => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
            }
        }
        self.grommet_window(ctx);
        self.points_window(ctx);
        self.cocktail_window(ctx);
        self.validate_window(ctx);
        self.data_window(ctx);
        self.fonts_window(ctx);
        self.bevel_window(ctx);
        self.wizards_windows(ctx);
    }

    pub fn bevel_menu(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Bevel...")).on_hover_text("Light and shade round the edges (soft edge), or the shape raised from the page (emboss)").clicked() {
            self.extras.bevel = Some((2.0, 135.0, 0.7, false));
        }
    }

    fn bevel_window(&mut self, ctx: &egui::Context) {
        let Some((mut width, mut angle, mut strength, mut emboss)) = self.extras.bevel.take() else { return };
        let (mut open, mut make) = (true, false);
        crate::ui_style::window("Bevel").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut emboss, false, "Soft edge");
                ui.selectable_value(&mut emboss, true, "Emboss");
            });
            ui.horizontal(|ui| {
                ui.label("Width");
                ui.add(DragValue::new(&mut width).range(0.1..=50.0).speed(0.1).suffix(" mm"));
                ui.label("Light from");
                ui.add(DragValue::new(&mut angle).range(-360.0..=360.0).suffix("°"));
            });
            ui.add(Slider::new(&mut strength, 0.05..=1.0).text("strength"));
            ui.weak("The shading is added over the selection as a bitmap.");
            make = ui.button("Apply").clicked();
        });
        if make {
            match self.selection_pixels() {
                Some((b, area)) => {
                    // Room round the edge for an emboss's outer shading.
                    let k = area.width() / b.w as f64;
                    let pad = if emboss { (width * MM / k).ceil() as u32 + 2 } else { 0 };
                    let (pw, ph) = (b.w + 2 * pad, b.h + 2 * pad);
                    let mut big = vec![0u8; (pw * ph * 4) as usize];
                    for y in 0..b.h {
                        let (from, to) = (((y * b.w) * 4) as usize, (((y + pad) * pw + pad) * 4) as usize);
                        big[to..to + (b.w * 4) as usize].copy_from_slice(&b.rgba[from..from + (b.w * 4) as usize]);
                    }
                    let shade = curvexa_trace::mosaic::bevel(&Bitmap { w: pw, h: ph, rgba: big }, width * MM / k, angle, strength, emboss);
                    let mut s = Shape::new(Geometry::Image { w: pw as f64 * k, h: ph as f64 * k, png: shade.png().into() }, Affine::translate((area.x0 - pad as f64 * k, area.y0 - pad as f64 * k)));
                    s.stroke = None;
                    let made = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape: s });
                    if !made.is_empty() {
                        self.sel = made;
                    }
                }
                None => self.status = "Bevel: select something".into(),
            }
        } else if open {
            self.extras.bevel = Some((width, angle, strength, emboss));
        }
    }

    fn grommet_window(&mut self, ctx: &egui::Context) {
        let Some((mut border, mut inset, mut spacing, mut dia, mut colour)) = self.extras.grommet.take() else { return };
        let (mut open, mut make) = (true, false);
        crate::ui_style::window("Border and Grommet").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            egui::Grid::new("grommet").show(ui, |ui| {
                for (label, v) in [("Border width", &mut border), ("Grommets in from the edge", &mut inset), ("Grommets at most this far apart", &mut spacing), ("Grommet diameter", &mut dia)] {
                    ui.label(label);
                    ui.add(DragValue::new(v).range(0.0..=5000.0).speed(0.5).suffix(" mm"));
                    ui.end_row();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Border colour");
                crate::edit_ui::cmyk_edit(ui, &mut colour);
            });
            ui.weak("Grommets go on a layer of their own, so they can be printed as marks or hidden.");
            make = ui.button("Create").clicked();
        });
        if make {
            let pg = &self.engine.doc.pages[self.page];
            let (b, g) = extras::border_and_grommets(Rect::new(0.0, 0.0, pg.width, pg.height), border * MM, colour, inset * MM, spacing * MM, dia * MM);
            let layer = pg.layers.len();
            let mut cmds = vec![Command::AddLayer { page: self.page, name: "Grommets".into() }];
            cmds.extend(b.map(|shape| Command::AddShape { page: self.page, layer: self.layer, shape }));
            cmds.push(Command::AddShape { page: self.page, layer, shape: g });
            self.apply(Command::Batch(cmds));
        } else if open {
            self.extras.grommet = Some((border, inset, spacing, dia, colour));
        }
    }

    fn points_window(&mut self, ctx: &egui::Context) {
        let Some(mut o) = self.extras.points.take() else { return };
        let (mut open, mut make) = (true, false);
        crate::ui_style::window("Pointillizer").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Dots across");
                ui.add(DragValue::new(&mut o.across).range(2..=400));
                ui.label("Size");
                ui.add(DragValue::new(&mut o.size).range(0.1..=2.0).speed(0.01));
            });
            ui.checkbox(&mut o.vary, "Bigger dots where it is darker");
            ui.checkbox(&mut o.squares, "Squares");
            make = ui.button("Create").clicked();
        });
        if make {
            match self.selection_pixels() {
                Some((b, area)) => {
                    let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape: mosaic::pointillize(&b, area, &o) });
                    if !ids.is_empty() {
                        self.sel = ids;
                    }
                }
                None => self.status = "Pointillizer: select something to remake".into(),
            }
        } else if open {
            self.extras.points = Some(o);
        }
    }

    fn cocktail_window(&mut self, ctx: &egui::Context) {
        let Some((mut folder, mut across, mut tint)) = self.extras.cocktail.take() else { return };
        let (mut open, mut make) = (true, false);
        crate::ui_style::window("PhotoCocktail").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Tile Photos Folder...").clicked() {
                    folder = rfd::FileDialog::new().pick_folder().or(folder.clone());
                }
                ui.label(folder.as_ref().map_or("none chosen".into(), |p| p.display().to_string()));
            });
            ui.horizontal(|ui| {
                ui.label("Tiles across");
                ui.add(DragValue::new(&mut across).range(2..=200));
                ui.label("Tint");
                ui.add(DragValue::new(&mut tint).range(0.0..=1.0).speed(0.01)).on_hover_text("How much of the picture's own colour is laid over each tile");
            });
            make = ui.add_enabled(folder.is_some(), egui::Button::new("Create")).clicked();
        });
        if make {
            let photos: Vec<Bitmap> = std::fs::read_dir(folder.as_ref().unwrap())
                .map(|d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| matches!(x.to_string_lossy().to_lowercase().as_str(), "jpg" | "jpeg" | "png" | "bmp" | "gif" | "webp" | "tif" | "tiff"))).take(400).filter_map(|e| Bitmap::decode(&std::fs::read(e.path()).ok()?).ok()).collect())
                .unwrap_or_default();
            let tiles = mosaic::tiles(&photos, 64);
            match (self.selection_pixels(), tiles.is_empty()) {
                (_, true) => self.status = "PhotoCocktail: no photos found in that folder".into(),
                (None, _) => self.status = "PhotoCocktail: select something to remake".into(),
                (Some((b, area)), false) => {
                    if let Some(shape) = mosaic::photo_cocktail(&b, area, &tiles, across, tint) {
                        let ids = self.apply(Command::AddShape { page: self.page, layer: self.layer, shape });
                        if !ids.is_empty() {
                            self.sel = ids;
                        }
                        self.status = format!("PhotoCocktail from {} photos", tiles.len());
                    }
                }
            }
        } else if open {
            self.extras.cocktail = Some((folder, across, tint));
        }
    }

    fn validate_window(&mut self, ctx: &egui::Context) {
        let Some(list) = self.extras.validate.take() else { return };
        let mut open = true;
        crate::ui_style::window("Validate Barcode").open(&mut open).resizable(false).show(ctx, |ui| {
            for (ok, what) in &list {
                ui.label(egui::RichText::new(format!("{} {what}", if *ok { "✔" } else { "✘" })).color(if *ok { egui::Color32::DARK_GREEN } else { egui::Color32::RED }));
            }
            if list.iter().all(|r| r.0) {
                ui.label("This barcode should scan.");
            }
        });
        if open {
            self.extras.validate = Some(list);
        }
    }

    fn data_window(&mut self, ctx: &egui::Context) {
        let mut open = self.extras.data_window;
        let mut cmds = vec![];
        crate::ui_style::window("Object Data Manager").open(&mut open).default_width(420.0).show(ctx, |ui| {
            let doc = &self.engine.doc;
            // Every field name used in the document, Name first.
            let mut keys: Vec<String> = vec!["Name".into()];
            for f in doc.object_data.values() {
                for k in f.keys() {
                    if !keys.contains(k) {
                        keys.push(k.clone());
                    }
                }
            }
            let ids: Vec<ShapeId> = if self.sel.is_empty() { doc.object_data.keys().copied().collect() } else { self.sel.clone() };
            ui.weak(if self.sel.is_empty() { "Objects with data (select objects to edit theirs)" } else { "The selected objects" });
            egui::ScrollArea::both().max_height(300.0).show(ui, |ui| {
                egui::Grid::new("data").striped(true).show(ui, |ui| {
                    ui.strong("Object");
                    for k in &keys {
                        ui.strong(k);
                    }
                    ui.end_row();
                    for id in &ids {
                        let kind = doc.find_deep(*id).map_or("?", |f| f.0.geometry.kind_name());
                        if ui.link(format!("{kind} #{id}")).clicked() {
                            cmds.push(None);
                            self.sel = vec![*id];
                        }
                        for k in &keys {
                            let old = doc.object_data.get(id).and_then(|f| f.get(k)).cloned().unwrap_or_default();
                            let mut v = old.clone();
                            if ui.add(egui::TextEdit::singleline(&mut v).desired_width(90.0)).lost_focus() && v != old {
                                cmds.push(Some(Command::SetObjectData { id: *id, key: k.clone(), value: (!v.is_empty()).then_some(v) }));
                            }
                        }
                        ui.end_row();
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.extras.new_field).on_hover_text("Name of a new field, e.g. Cost or Sample");
                if ui.add_enabled(!self.sel.is_empty() && !self.extras.new_field.trim().is_empty(), egui::Button::new("Add Field")).clicked() {
                    let key = std::mem::take(&mut self.extras.new_field);
                    cmds.extend(self.sel.iter().map(|&id| Some(Command::SetObjectData { id, key: key.clone(), value: Some(String::new()) })));
                }
                if ui.button("Export CSV...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).set_file_name("object data.csv").save_file() {
                        let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
                        let mut csv = std::iter::once("Object".to_string()).chain(keys.iter().cloned()).map(|k| q(&k)).collect::<Vec<_>>().join(",") + "\n";
                        for (id, f) in &doc.object_data {
                            csv += &std::iter::once(id.to_string()).chain(keys.iter().map(|k| f.get(k).cloned().unwrap_or_default())).map(|v| q(&v)).collect::<Vec<_>>().join(",");
                            csv.push('\n');
                        }
                        if let Err(e) = std::fs::write(p, csv) {
                            self.status = e.to_string();
                        }
                    }
                }
            });
            ui.checkbox(&mut self.extras.hints, "Show an object's data when the pointer rests on it");
        });
        // An empty value given to a new field still makes the field exist.
        let real: Vec<Command> = cmds.into_iter().flatten().map(|c| match c {
            Command::SetObjectData { id, key, value: Some(v) } if v.is_empty() => Command::SetObjectData { id, key, value: Some("—".into()) },
            c => c,
        }).collect();
        if !real.is_empty() {
            self.apply(Command::Batch(real));
        }
        self.extras.data_window = open;
    }

    /// Object hints: the text to show for the object under the pointer.
    pub fn hint_at(&self, p: kurbo::Point) -> Option<String> {
        // No object data, nothing to show: skip the hit test (it runs on every hover frame).
        if !self.extras.hints || self.engine.doc.object_data.is_empty() {
            return None;
        }
        let id = self.engine.doc.pages[self.page].hit(p, 2.0 / self.zoom)?;
        let f = self.engine.doc.object_data.get(&id)?;
        Some(f.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"))
    }

    fn fonts_window(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.extras.fonts.take() else { return };
        let mut open = true;
        let mut apply_font = None;
        crate::ui_style::window(if w.installed { "Font Manager" } else { "Font Playground" }).open(&mut open).default_size([560.0, 480.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut w.installed, false, "Playground");
                ui.selectable_value(&mut w.installed, true, "Installed fonts");
                ui.separator();
                ui.label("Find");
                ui.add(egui::TextEdit::singleline(&mut w.filter).desired_width(120.0));
            });
            if !w.installed {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut w.sample).desired_width(300.0));
                    ui.add(Slider::new(&mut w.size, 10.0..=72.0).text("size"));
                });
            }
            let filter = w.filter.to_lowercase();
            let list: Vec<String> = w.families.iter().filter(|f| f.to_lowercase().contains(&filter)).cloned().collect();
            ui.weak(format!("{} fonts", list.len()));
            let row = if w.installed { 22.0 } else { w.size * 1.5 + 22.0 };
            egui::ScrollArea::vertical().show_rows(ui, row, list.len(), |ui, range| {
                for fam in &list[range] {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Use").small()).on_hover_text("Give the selected text this font").clicked() {
                            apply_font = Some(fam.clone());
                        }
                        ui.strong(fam);
                        if w.installed {
                            let files = curvexa_core::text::font_files(fam);
                            ui.weak(files.first().map_or(String::new(), |p| p.display().to_string()));
                            if let Some(dir) = files.first().and_then(|p| p.parent()) {
                                if ui.small_button("Folder").clicked() {
                                    curvexa_core::dirs::reveal(dir);
                                }
                            }
                        }
                    });
                    if !w.installed {
                        let key = (fam.clone(), w.sample.clone(), w.size as u32);
                        let tex = w.cache.entry(key).or_insert_with(|| text_texture(ctx, fam, &w.sample, w.size));
                        match tex {
                            Some(t) => drop(ui.add(egui::Image::new((t.id(), t.size_vec2())))),
                            None => drop(ui.weak("(cannot show this font)")),
                        }
                    }
                }
            });
            // Only the current sample at the current size stays cached, so scrolling never
            // drops the visible previews all at once.
            let (sample, size) = (w.sample.clone(), w.size);
            w.cache.retain(|k, _| k.1 == sample && k.2 == size as u32);
        });
        if let Some(font) = apply_font {
            self.font = font.clone();
            let doc = &self.engine.doc;
            let cmds = self
                .sel
                .iter()
                .filter_map(|&id| match &doc.find(id)?.geometry {
                    Geometry::Text { text, size, spans, align, wrap, para, .. } => Some(Command::SetGeometry { id, geometry: Geometry::Text { text: text.clone(), font: font.clone(), size: *size, spans: spans.clone(), align: *align, wrap: *wrap, para: para.clone() } }),
                    _ => None,
                })
                .collect();
            self.apply(Command::Batch(cmds));
        }
        if open {
            self.extras.fonts = Some(w);
        }
    }

    /// File > Export Web Rollover: the first two or three selected objects as
    /// the normal, pointer-over and pressed looks of a button.
    pub fn export_rollover(&mut self) {
        let doc = &self.engine.doc;
        let states: Vec<&Shape> = self.sel.iter().filter_map(|&id| doc.find(id)).take(3).collect();
        let Some(first) = states.first() else {
            self.status = "Select the button's looks: normal, pointer over, pressed".into();
            return;
        };
        let Some(p) = rfd::FileDialog::new().add_filter("Web page", &["html"]).set_file_name("button.html").save_file() else { return };
        match curvexa_io::web::rollover_html(first, states.get(1).copied(), states.get(2).copied(), "#") {
            Ok(html) => {
                if let Err(e) = std::fs::write(&p, html) {
                    self.status = e.to_string();
                }
            }
            Err(e) => self.status = e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_show_object_data() {
        let mut app = App::default();
        let mut s = Shape::new(Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 }, Affine::translate((100.0, 100.0)));
        s.fill = curvexa_core::Fill::Solid(Color::BLACK);
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0];
        app.zoom = 1.0;
        assert!(app.hint_at(kurbo::Point::new(120.0, 120.0)).is_none());
        app.apply(Command::SetObjectData { id, key: "Name".into(), value: Some("Fusion crust".into()) });
        assert_eq!(app.hint_at(kurbo::Point::new(120.0, 120.0)).as_deref(), Some("Name: Fusion crust"));
        app.extras.hints = false;
        assert!(app.hint_at(kurbo::Point::new(120.0, 120.0)).is_none());
    }

    #[test]
    fn selection_pixels_of_vector_objects() {
        let mut app = App::default();
        let mut s = Shape::new(Geometry::Rect { w: 72.0, h: 36.0, radius: 0.0 }, Affine::translate((10.0, 10.0)));
        (s.fill, s.stroke) = (curvexa_core::Fill::Solid(Color::BLACK), None);
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0];
        app.sel = vec![id];
        let (b, area) = app.selection_pixels().unwrap();
        assert_eq!((b.w, b.h), (150, 75), "150 dpi of 1 × 0.5 inch");
        assert!((area.width() - 72.0).abs() < 0.6);
        // An outline belongs to it.
        app.apply(Command::SetStroke { id, stroke: Some(curvexa_core::Stroke::solid(Color::BLACK, 24.0)) });
        let (b, _) = app.selection_pixels().unwrap();
        assert_eq!((b.w, b.h), (200, 125));
    }
}
