//! Files and pages: bitmap export with options, SVG and text import,
//! duplicate page, page background, page orientation, document properties,
//! hyperlinks, templates, automatic backup and recovery, new windows, recent files
//! and the Welcome screen.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_core::{Color, Command, Fill, Geometry, Shape};
use curvexa_trace::bitmap::{self, Bitmap};
use eframe::egui::{self};
use crate::ui_style::{DragValue, Slider};
use kurbo::{Affine, Rect};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct BitmapExport {
    format: &'static str,
    dpi: f64,
    transparent: bool,
    quality: u8,
    selection: bool,
    /// Also an HTML page showing the picture, with hotspots on linked objects.
    html: bool,
    /// PNG and GIF: at most this many colours (0 = full colour), dithered or not.
    colours: u32,
    dither: bool,
}

/// CorelDRAW 2018's bitmap export presets (Custom Data\Export): name, format, colours (0 = full), dither, JPEG quality.
const EXPORT_PRESETS: &[(&str, &str, u32, bool, u8)] = &[
    ("PNG 24-bit", "png", 0, false, 90),
    ("PNG 8-bit 256 dithered", "png", 256, true, 90),
    ("PNG 8-bit 256 no dither", "png", 256, false, 90),
    ("PNG 8-bit 128 dithered", "png", 128, true, 90),
    ("PNG 8-bit 128 no dither", "png", 128, false, 90),
    ("PNG 8-bit 64 dithered", "png", 64, true, 90),
    ("PNG 8-bit 64 no dither", "png", 64, false, 90),
    ("GIF 256 dithered", "gif", 256, true, 90),
    ("GIF 256 no dither", "gif", 256, false, 90),
    ("GIF 128 dithered", "gif", 128, true, 90),
    ("GIF 128 no dither", "gif", 128, false, 90),
    ("GIF 64 dithered", "gif", 64, true, 90),
    ("GIF 64 no dither", "gif", 64, false, 90),
    ("High quality JPEG", "jpg", 0, false, 80),
    ("Medium quality JPEG", "jpg", 0, false, 50),
    ("Low quality JPEG", "jpg", 0, false, 20),
];

pub struct FilesState {
    pub export: Option<BitmapExport>,
    pub info: bool,
    pub background: Option<Color>,
    /// The Hyperlink window: address and alternative text.
    pub link: Option<(String, String)>,
    /// New from Template: the templates found.
    pub templates: Option<Vec<PathBuf>>,
    pub template_name: Option<String>,
    last_backup: Option<Instant>,
    /// An unsaved drawing left behind by a crash, offered back once.
    pub recover: Option<PathBuf>,
    checked: bool,
    /// The Welcome screen, shown at start-up when no drawing was opened.
    pub welcome: bool,
}

impl Default for FilesState {
    fn default() -> Self {
        FilesState { export: None, info: false, background: None, link: None, templates: None, template_name: None, last_backup: None, recover: None, checked: false, welcome: false }
    }
}

fn app_dir(sub: &str) -> Option<PathBuf> {
    Some(curvexa_core::dirs::config()?.join(sub))
}

/// Where this window's automatic backup of unsaved work goes (one per running window).
pub fn backup_file() -> Option<PathBuf> {
    app_dir(&format!("autosave-{}.cvx", std::process::id()))
}

/// Held locked while this window runs; the system lets go of it however the window ends.
static RUNNING: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

/// Marks this window's backup as belonging to a running window.
fn mark_running(backup: &std::path::Path) {
    let dir = backup.parent().unwrap_or(backup);
    let _ = std::fs::create_dir_all(dir);
    // Locks of windows that crashed with nothing to recover.
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.starts_with("autosave-") && name.ends_with(".lock") && !p.with_extension("cvx").exists() && std::fs::File::open(&p).is_ok_and(|f| f.try_lock().is_ok()) {
            let _ = std::fs::remove_file(&p);
        }
    }
    if let Ok(f) = std::fs::File::create(backup.with_extension("lock")) {
        if f.try_lock().is_ok() {
            let _ = RUNNING.set(f);
        }
    }
}

/// A backup in `dir` whose window is gone. `mine` is this window's, where it has written nothing
/// yet: one there is from an earlier window that had the same process number.
fn orphaned_backup(dir: &std::path::Path, mine: &std::path::Path, stale: Duration) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !name.starts_with("autosave-") || !name.ends_with(".cvx") {
            return false;
        }
        if p == mine {
            return true;
        }
        let old = || p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d > stale));
        match std::fs::File::open(p.with_extension("lock")).map(|f| f.try_lock()) {
            Ok(Ok(())) => true,
            Ok(Err(std::fs::TryLockError::WouldBlock)) => false,
            // No lock (Curvexa 0.1.7 and earlier) or no locking on this disk: a running window
            // refreshes its backup, so one left alone for long has no window.
            _ => old(),
        }
    })
}

/// Writes `bytes` to `path` without ever leaving half a file there: to a file beside it first,
/// on the disk for certain before it takes the old one's place.
pub fn replace_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    // Through a link, so the file it points to is replaced and not the link.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let tmp = path.with_extension("cvx.tmp");
    let r = std::fs::File::create(&tmp).and_then(|mut f| {
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()
    });
    let r = r.and_then(|()| std::fs::rename(&tmp, &path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

impl FilesState {
    /// What stays when another drawing takes this one's place.
    pub fn kept(self) -> FilesState {
        FilesState { recover: self.recover, checked: self.checked, ..Default::default() }
    }
}

/// How many drawings File > Open Recent remembers.
const RECENT: usize = 10;

/// The drawings opened or saved lately, newest first, from `list` (one path a line).
fn parse_recent(list: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for p in list.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from) {
        if !out.contains(&p) && out.len() < RECENT {
            out.push(p);
        }
    }
    out
}

/// The recent drawings that still exist.
pub fn recent() -> Vec<PathBuf> {
    let list = app_dir("recent.txt").and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    parse_recent(&list).into_iter().filter(|p| p.exists()).collect()
}

/// Puts `p` at the top of the recent drawings.
pub fn remember(p: &std::path::Path) {
    // Screenshot runs leave the list alone.
    let Some(f) = app_dir("recent.txt").filter(|_| std::env::var_os("CURVEXA_SHOT").is_none()) else { return };
    let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let old = std::fs::read_to_string(&f).unwrap_or_default();
    let list = parse_recent(&format!("{}\n{old}", p.display()));
    let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
    let _ = std::fs::write(f, list.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"));
}

/// Whether the Welcome screen shows at start-up (Tools > Options can't turn it off; its own box can).
pub fn welcome_at_start() -> bool {
    app_dir("no-welcome").is_none_or(|f| !f.exists())
}

fn set_welcome_at_start(on: bool) {
    let Some(f) = app_dir("no-welcome") else { return };
    if on {
        let _ = std::fs::remove_file(f);
    } else {
        let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
        let _ = std::fs::write(f, "");
    }
}

/// A recent drawing's name for a menu: file name, then its folder.
fn recent_label(p: &std::path::Path) -> (String, String) {
    let name = p.file_name().map_or("?".into(), |n| n.to_string_lossy().into_owned());
    (name, p.parent().map(|d| d.display().to_string()).unwrap_or_default())
}

/// The field that marks a page-background rectangle.
const BACKGROUND_FIELD: &str = "Page background";

impl App {
    fn show_templates(&mut self) {
        let found = app_dir("templates").and_then(|d| std::fs::read_dir(d).ok()).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "cvx")).collect()).unwrap_or_default();
        self.files.templates = Some(found);
    }

    /// File > Open Recent.
    pub fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let list = recent();
        ui.add_enabled_ui(!list.is_empty(), |ui| {
            ui.menu_button("Open Recent", |ui| {
                for p in list {
                    let (name, folder) = recent_label(&p);
                    if ui.button(name).on_hover_text(folder).clicked() && self.confirm_discard() {
                        self.open_path_bg(p);
                    }
                }
            });
        });
    }

    /// The Welcome screen: start a drawing, open one, or pick up a recent one.
    fn welcome_window(&mut self, ctx: &egui::Context) {
        if !self.files.welcome {
            return;
        }
        let mut open = true;
        let mut act: Option<Box<dyn FnOnce(&mut App)>> = None;
        crate::ui_style::window("Welcome to Curvexa").open(&mut open).resizable(false).default_width(420.0).show(ctx, |ui| {
            ui.weak(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("New Document").clicked() {
                    act = Some(Box::new(|a: &mut App| a.files.welcome = false));
                }
                if ui.button("Open...").clicked() {
                    act = Some(Box::new(|a: &mut App| a.open_dialog()));
                }
                if ui.button("New from Template...").clicked() {
                    act = Some(Box::new(|a: &mut App| {
                        a.files.welcome = false;
                        a.show_templates();
                    }));
                }
            });
            ui.add_space(8.0);
            ui.strong("Recent drawings");
            let list = recent();
            if list.is_empty() {
                ui.weak("Drawings you open or save are listed here.");
            }
            for p in list {
                let (name, folder) = recent_label(&p);
                if ui.add(egui::Button::new(name).frame(false)).on_hover_text(&folder).clicked() {
                    act = Some(Box::new(move |a: &mut App| a.open_path_bg(p)));
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.hyperlink_to("What's new", "https://curvexa.vercel.app/download#whats-new");
                let mut on = welcome_at_start();
                if ui.checkbox(&mut on, "Show at start-up").changed() {
                    set_welcome_at_start(on);
                }
            });
        });
        if let Some(f) = act {
            f(self);
        }
        if !open {
            self.files.welcome = false;
        }
    }

    pub fn files_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("New Window").on_hover_text("Another Curvexa window, for another drawing").clicked() {
            if let Some(exe) = std::env::current_exe().ok().filter(|_| !curvexa_core::dirs::fenced()) {
                let _ = std::process::Command::new(exe).spawn();
            }
        }
        if ui.button("New from Template...").clicked() {
            self.show_templates();
        }
        if ui.button("Save as Template...").clicked() {
            self.files.template_name = Some(String::new());
        }
        if ui.button("Document Properties...").clicked() {
            self.files.info = true;
        }
    }

    /// File > Export As > Bitmap: the export with size, colours and quality.
    pub fn export_bitmap_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Bitmap (JPEG, PNG, TIFF, BMP, GIF, WebP)...").clicked() {
            self.files.export = Some(BitmapExport { format: "png", dpi: 300.0, transparent: false, quality: 90, selection: !self.sel.is_empty(), html: false, colours: 0, dither: true });
        }
    }

    pub fn layout_menu_more2(&mut self, ui: &mut egui::Ui) {
        if ui.button("Page Number Settings...").on_hover_text("The first page's number and the numbering style used by page-number fields").clicked() {
            self.extras.numbering = Some(self.engine.doc.page_numbering);
        }
        if ui.button("Duplicate Page").on_hover_text("A copy of this page and its layers, after it").clicked() {
            self.duplicate_page();
        }
        if ui.button("Switch Page Orientation").clicked() {
            let p = &self.engine.doc.pages[self.page];
            let (width, height) = (p.height, p.width);
            self.apply(Command::SetPageSize { page: self.page, width, height });
            self.fit = true;
        }
        if ui.button("Page Background...").clicked() {
            self.files.background = Some(Color::cmyk(0.0, 0.0, 0.1, 0.0));
        }
    }

    pub fn object_link_menu(&mut self, ui: &mut egui::Ui) {
        if ui.add_enabled(self.sel.len() == 1, egui::Button::new("Hyperlink and Alt Text...")).on_hover_text("A web address (clickable in exported PDF, SVG and HTML) and alternative text describing the object").clicked() {
            let data = self.engine.doc.object_data.get(&self.sel[0]);
            let cur = data.and_then(|f| f.get(curvexa_io::URL_FIELD)).cloned().unwrap_or_else(|| "https://".into());
            let alt = data.and_then(|f| f.get(curvexa_io::ALT_FIELD)).cloned().unwrap_or_default();
            self.files.link = Some((cur, alt));
        }
    }

    fn duplicate_page(&mut self) {
        let doc = &self.engine.doc;
        let src = doc.pages[self.page].clone();
        let new = doc.pages.len();
        let mut cmds = vec![Command::AddPage { width: src.width, height: src.height }];
        for (li, l) in src.layers.iter().enumerate() {
            if li > 0 {
                cmds.push(Command::AddLayer { page: new, name: l.name.clone() });
            }
            cmds.push(Command::SetLayer { page: new, layer: li, visible: l.visible, locked: false });
            cmds.extend(l.shapes.iter().map(|s| Command::AddShape { page: new, layer: li, shape: s.clone() }));
            if l.locked {
                cmds.push(Command::SetLayer { page: new, layer: li, visible: l.visible, locked: true });
            }
        }
        cmds.push(Command::SetGuides { page: new, guides: src.guides.clone() });
        if !src.name.is_empty() {
            cmds.push(Command::RenamePage { page: new, name: format!("{} copy", src.name) });
        }
        self.apply(Command::Batch(cmds));
        self.page = new;
        self.sel.clear();
    }

    /// The pixels of the page (or the selection) at `dpi`, and the area they cover.
    fn render_area(&self, dpi: f64, selection: bool, transparent: bool) -> Option<(Bitmap, Rect)> {
        let doc = &self.engine.doc;
        let pg = &doc.pages[self.page];
        let (shapes, area): (Vec<Shape>, Rect) = if selection {
            (self.sel.iter().filter_map(|&id| doc.find(id)).cloned().collect(), doc.bbox_of(&self.sel)?)
        } else {
            (pg.layers.iter().filter(|l| l.visible).flat_map(|l| l.shapes.iter().cloned()).collect(), Rect::new(0.0, 0.0, pg.width, pg.height))
        };
        let k = dpi / 72.0;
        let (w, h) = ((area.width() * k).ceil() as u32, (area.height() * k).ceil() as u32);
        if w == 0 || h == 0 || w as u64 * h as u64 > 200_000_000 {
            return None;
        }
        let pm = crate::bitmaps_ui::rasterise(shapes, Affine::scale(k) * Affine::translate(-area.origin().to_vec2()), w, h, !transparent)?;
        Some((Bitmap::decode(&pm.encode_png().ok()?).ok()?, area))
    }

    fn numbering_window(&mut self, ctx: &egui::Context) {
        let Some(mut n) = self.extras.numbering.take() else { return };
        let (mut open, mut ok) = (true, false);
        crate::ui_style::window("Page Number Settings").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Start with");
                ui.add(DragValue::new(&mut n.start).range(1..=9999));
            });
            egui::ComboBox::from_label("Style").selected_text(curvexa_core::edit::NUMBER_STYLES[n.style as usize]).show_ui(ui, |ui| {
                for (i, s) in curvexa_core::edit::NUMBER_STYLES.iter().enumerate() {
                    ui.selectable_value(&mut n.style, i as u8, *s);
                }
            });
            ui.weak("Applies to page-number fields (Layout > Insert Page Number).");
            ok = ui.button("OK").clicked();
        });
        if ok {
            self.apply(Command::SetPageNumbering { numbering: n });
        } else if open {
            self.extras.numbering = Some(n);
        }
    }

    /// File > Export For Office: the selection (or the page) as a 300 dpi PNG with a clear background.
    pub fn export_for_office(&mut self) {
        let Some((b, _)) = self.render_area(300.0, !self.sel.is_empty(), true) else {
            self.status = "Nothing to export".into();
            return;
        };
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map_or("drawing".into(), |s| s.to_string_lossy().into_owned());
        let Some(p) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name(format!("{name}.png")).save_file() else { return };
        self.status = match std::fs::write(&p, b.png()) {
            Ok(()) => format!("Exported {} for Office ({} x {} px, 300 dpi)", p.display(), b.w, b.h),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    /// File > Send To: the drawing as a PDF in the user's Desktop or Documents folder.
    pub fn send_to(&mut self, folder: &str) {
        let Some(dir) = curvexa_core::dirs::user(folder) else {
            self.status = "Cannot find your user folder".into();
            return;
        };
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".into(), |s| s.to_string_lossy().into_owned());
        // A name not yet taken there.
        let mut p = dir.join(format!("{name}.pdf"));
        let mut n = 2;
        while p.exists() {
            p = dir.join(format!("{name} ({n}).pdf"));
            n += 1;
        }
        self.status = match std::fs::write(&p, curvexa_io::to_pdf(&self.engine.doc)) {
            Ok(()) => format!("Sent to {}", p.display()),
            Err(e) => format!("Could not write {}: {e}", p.display()),
        };
    }

    pub fn files_windows(&mut self, ctx: &egui::Context) {
        self.numbering_window(ctx);
        self.welcome_window(ctx);
        self.backup_tick(ctx);
        self.export_window(ctx);
        self.info_window(ctx);
        self.background_window(ctx);
        self.link_window(ctx);
        self.template_windows(ctx);
        self.recover_window(ctx);
    }

    fn export_window(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.files.export.take() else { return };
        let (mut open, mut go) = (true, false);
        crate::ui_style::window("Export Bitmap").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.menu_button("Presets", |ui| {
                for &(name, f, n, d, q) in EXPORT_PRESETS {
                    if ui.button(name).clicked() {
                        (e.format, e.colours, e.dither, e.quality) = (f, n, d, q);
                    }
                }
            });
            ui.horizontal(|ui| {
                for f in ["png", "jpg", "tif", "bmp", "gif", "webp", "tga", "ico"] {
                    ui.selectable_value(&mut e.format, f, f.to_uppercase());
                }
            });
            ui.horizontal(|ui| {
                ui.label("Resolution");
                ui.add(DragValue::new(&mut e.dpi).range(10.0..=2400.0).suffix(" dpi"));
                for d in [72.0, 150.0, 300.0, 600.0] {
                    if ui.small_button(format!("{d}")).clicked() {
                        e.dpi = d;
                    }
                }
            });
            ui.add_enabled(e.format != "jpg", egui::Checkbox::new(&mut e.transparent, "Transparent background"));
            if e.format == "jpg" {
                ui.add(Slider::new(&mut e.quality, 10..=100).text("JPEG quality"));
            }
            if matches!(e.format, "png" | "gif") {
                ui.horizontal(|ui| {
                    let mut eight = e.colours > 0 || e.format == "gif";
                    ui.add_enabled(e.format == "png", egui::Checkbox::new(&mut eight, "8-bit (paletted)"));
                    if eight && e.colours == 0 {
                        e.colours = 256;
                    } else if !eight {
                        e.colours = 0;
                    }
                    if e.colours > 0 {
                        ui.add(DragValue::new(&mut e.colours).range(2..=256).suffix(" colours"));
                        ui.checkbox(&mut e.dither, "Dither");
                    }
                });
            }
            ui.add_enabled(!self.sel.is_empty(), egui::Checkbox::new(&mut e.selection, "Selected objects only"));
            ui.checkbox(&mut e.html, "Also an HTML page with hotspots").on_hover_text("A web page showing the picture, where linked objects are clickable (with their alternative text)");
            go = ui.button("Export...").clicked();
        });
        if go {
            match self.render_area(e.dpi, e.selection && !self.sel.is_empty(), e.transparent && e.format != "jpg") {
                Some((b, area)) => {
                    if let Some(p) = rfd::FileDialog::new().add_filter(e.format.to_uppercase(), &[e.format]).set_file_name(format!("export.{}", e.format)).save_file() {
                        let bytes = match (e.format, e.colours) {
                            ("png", n) if n > 0 => bitmap::encode_indexed_png(&b, n, e.dither),
                            ("gif", n) if n > 0 => bitmap::encode(&bitmap::reduced(&b, n, e.dither), "gif", 90),
                            _ => bitmap::encode(&b, e.format, e.quality),
                        };
                        match bytes.and_then(|bytes| std::fs::write(&p, bytes).map_err(|x| x.to_string())) {
                            Ok(()) => {
                                self.status = format!("Exported {} ({} × {} px)", p.display(), b.w, b.h);
                                if e.html {
                                    let img = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                                    let html = curvexa_io::web::image_map_html(&self.engine.doc, self.page, &img, area, e.dpi / 72.0);
                                    let hp = p.with_extension("html");
                                    match std::fs::write(&hp, html) {
                                        Ok(()) => self.status.push_str(&format!(" and {}", hp.display())),
                                        Err(x) => self.status = format!("HTML page not written: {x}"),
                                    }
                                }
                            }
                            Err(x) => self.status = format!("Export failed: {x}"),
                        }
                    }
                    open = false;
                }
                None => self.status = "Nothing to export, or too large at that resolution".into(),
            }
        }
        if open {
            self.files.export = Some(e);
        }
    }

    fn info_window(&mut self, ctx: &egui::Context) {
        let mut open = self.files.info;
        let mut cmds = vec![];
        crate::ui_style::window("Document Properties").open(&mut open).resizable(false).show(ctx, |ui| {
            egui::Grid::new("info").show(ui, |ui| {
                for key in ["Title", "Subject", "Author", "Keywords", "Notes"] {
                    ui.label(key);
                    let old = self.engine.doc.info.get(key).cloned().unwrap_or_default();
                    let mut v = old.clone();
                    let r = if key == "Notes" { ui.add(egui::TextEdit::multiline(&mut v).desired_rows(3)) } else { ui.text_edit_singleline(&mut v) };
                    if r.lost_focus() && v != old {
                        cmds.push(Command::SetDocInfo { key: key.into(), value: v });
                    }
                    ui.end_row();
                }
            });
            let doc = &self.engine.doc;
            let objects: usize = doc.shapes().count();
            ui.weak(format!("{} pages, {objects} objects, {} spot inks; written into exported PDFs.", doc.pages.len(), doc.inks.len()));
        });
        if !cmds.is_empty() {
            self.apply(Command::Batch(cmds));
        }
        self.files.info = open;
    }

    fn background_window(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.files.background.take() else { return };
        let (mut open, mut set, mut clear) = (true, false, false);
        crate::ui_style::window("Page Background").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            crate::edit_ui::cmyk_edit(ui, &mut c);
            ui.weak("A locked rectangle the size of the page, behind everything. It prints and exports.");
            ui.horizontal(|ui| {
                set = ui.button("Set").clicked();
                clear = ui.button("No Background").clicked();
            });
        });
        if set || clear {
            let doc = &self.engine.doc;
            let pg = &doc.pages[self.page];
            let old: Vec<u64> = pg.layers.iter().flat_map(|l| &l.shapes).filter(|s| doc.object_data.get(&s.id).is_some_and(|f| f.contains_key(BACKGROUND_FIELD))).map(|s| s.id).collect();
            let mut cmds: Vec<Command> = old.iter().map(|&id| Command::DeleteShape { id }).collect();
            if set {
                let mut s = Shape::new(Geometry::Rect { w: pg.width, h: pg.height, radius: 0.0 }, Affine::IDENTITY);
                (s.fill, s.stroke, s.locked) = (Fill::Solid(c), None, true);
                cmds.push(Command::AddShape { page: self.page, layer: 0, shape: s });
            }
            let made = self.apply(Command::Batch(cmds));
            if let Some(&id) = made.last() {
                let _ = self.engine.amend(Command::Batch(vec![Command::Restack { id, page: self.page, layer: 0, index: 0 }, Command::SetObjectData { id, key: BACKGROUND_FIELD.into(), value: Some("yes".into()) }]));
            }
            open = false;
        }
        if open {
            self.files.background = Some(c);
        }
    }

    fn link_window(&mut self, ctx: &egui::Context) {
        let Some((mut url, mut alt)) = self.files.link.take() else { return };
        let (mut open, mut ok) = (true, false);
        crate::ui_style::window("Hyperlink and Alt Text").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label("Address");
            ui.text_edit_singleline(&mut url);
            ui.weak("Leave it empty to remove the link.");
            ui.label("Alternative text");
            ui.text_edit_singleline(&mut alt).on_hover_text("Read out by screen readers and shown as a tooltip in SVG and HTML");
            ok = ui.button("OK").clicked();
        });
        if ok {
            if let Some(&id) = self.sel.first() {
                let u = url.trim().to_string();
                let value = (!u.is_empty() && u != "https://").then_some(u);
                let a = alt.trim().to_string();
                self.apply(Command::Batch(vec![
                    Command::SetObjectData { id, key: curvexa_io::URL_FIELD.into(), value },
                    Command::SetObjectData { id, key: curvexa_io::ALT_FIELD.into(), value: (!a.is_empty()).then_some(a) },
                ]));
            }
        } else if open {
            self.files.link = Some((url, alt));
        }
    }

    fn template_windows(&mut self, ctx: &egui::Context) {
        if let Some(list) = self.files.templates.take() {
            let mut open = true;
            let mut pick = None;
            crate::ui_style::window("New from Template").open(&mut open).resizable(false).show(ctx, |ui| {
                if list.is_empty() {
                    ui.weak("No templates yet: use File > Save as Template.");
                }
                for p in &list {
                    if ui.button(p.file_stem().map_or("?".into(), |s| s.to_string_lossy().into_owned())).clicked() {
                        pick = Some(p.clone());
                    }
                }
                if ui.small_button("Open the templates folder").clicked() {
                    if let Some(d) = app_dir("templates") {
                        let _ = std::fs::create_dir_all(&d);
                        curvexa_core::dirs::reveal(&d);
                    }
                }
            });
            if let Some(p) = pick {
                match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| curvexa_io::read_cvx(&b)) {
                    Ok(doc) if self.confirm_discard() => self.reset(doc, None),
                    Ok(_) => {}
                    Err(e) => self.status = e,
                }
            } else if open {
                self.files.templates = Some(list);
            }
        }
        if let Some(mut name) = self.files.template_name.take() {
            let (mut open, mut ok) = (true, false);
            crate::ui_style::window("Save as Template").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut name);
                });
                ok = ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Save")).clicked();
            });
            if ok {
                let safe: String = name.trim().chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect();
                let r = app_dir("templates").ok_or("no settings folder".to_string()).and_then(|d| {
                    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
                    std::fs::write(d.join(format!("{safe}.cvx")), curvexa_io::save_cvx(&self.engine.doc)).map_err(|e| e.to_string())
                });
                self.status = match r {
                    Ok(()) => format!("Template {safe} saved"),
                    Err(e) => e,
                };
            } else if open {
                self.files.template_name = Some(name);
            }
        }
    }

    /// Keeps the backup of unsaved work current, and offers back a lost one.
    fn backup_tick(&mut self, ctx: &egui::Context) {
        if !self.files.checked {
            self.files.checked = true;
            if let Some(mine) = backup_file() {
                mark_running(&mine);
                let stale = Duration::from_secs((self.autosave_secs * 3).max(180));
                self.files.recover = mine.parent().and_then(|d| orphaned_backup(d, &mine, stale));
            }
        }
        // Every minute: the drawing written when it has unsaved changes, else the backup kept fresh.
        let due = self.files.last_backup.is_none_or(|t| t.elapsed() >= Duration::from_secs(self.autosave_secs));
        if due {
            self.files.last_backup = Some(Instant::now());
            if let Some(p) = backup_file() {
                if self.dirty() {
                    // Compressing a large drawing takes a moment: done on a worker thread.
                    let doc = self.engine.doc.clone();
                    std::thread::spawn(move || {
                        let _ = std::fs::create_dir_all(p.parent().unwrap());
                        let tmp = p.with_extension("tmp");
                        // A backup still being written when the window closes must not come
                        // back after the close removed it (that looked like a crash next time).
                        if std::fs::write(&tmp, curvexa_io::save_cvx(&doc)).is_ok() && !CLOSING.load(std::sync::atomic::Ordering::SeqCst) {
                            let _ = std::fs::rename(&tmp, &p);
                        }
                        let _ = std::fs::remove_file(&tmp);
                    });
                } else if let Ok(f) = std::fs::File::options().append(true).open(&p) {
                    let _ = f.set_modified(std::time::SystemTime::now());
                }
            }
        }
        ctx.request_repaint_after(Duration::from_secs(self.autosave_secs));
    }

    /// The drawing counts as changed (so closing asks to save it).
    fn mark_unsaved(&mut self) {
        self.saved = 0;
    }

    fn recover_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.files.recover.clone() else { return };
        let (mut open, mut take, mut drop_it) = (true, false, false);
        let when = std::fs::metadata(&p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| {
            let m = d.as_secs() / 60;
            if m < 60 { format!("{m} minutes ago") } else if m < 48 * 60 { format!("{} hours ago", m / 60) } else { format!("{} days ago", m / 1440) }
        });
        crate::ui_style::window("Recover Unsaved Work").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.label("Curvexa did not close normally last time (it crashed, or the computer shut down), and a drawing had unsaved changes. A backup of it was kept.");
            if let Some(w) = &when {
                ui.weak(format!("Backup saved {w}."));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                take = ui.button("Open the Backup").clicked();
                drop_it = ui.button("Discard It").on_hover_text("Deletes the backup").clicked();
            });
            ui.weak("Closing this window keeps the backup for next time.");
        });
        let mut failed = false;
        if take {
            match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| curvexa_io::read_cvx(&b)) {
                Ok(doc) => {
                    self.reset(doc, None);
                    // Unsaved: compare with an empty document so it counts as changed.
                    self.mark_unsaved();
                    // It stays this window's backup until the drawing is saved.
                    if let Some(mine) = backup_file() {
                        let _ = std::fs::rename(&p, mine);
                    }
                }
                Err(e) => {
                    failed = true;
                    self.status = format!("The backup could not be opened, and was kept ({}): {e}", p.display());
                }
            }
        }
        if drop_it {
            let _ = std::fs::remove_file(&p);
        }
        if (take || drop_it) && !failed && backup_file().is_none_or(|m| m != p) {
            let _ = std::fs::remove_file(p.with_extension("lock"));
        }
        // Closed with x: the backup stays, and is offered again next time.
        if take || drop_it || !open {
            self.files.recover = None;
        }
    }
}

/// Set when the window is closing normally: backups being written then are dropped.
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Removes the backup (on a normal close, or once saved).
pub fn clear_backup() {
    if let Some(p) = backup_file() {
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("tmp"));
    }
}

/// A normal close: no backup may be written from now on, and the existing one goes.
pub fn closing() {
    CLOSING.store(true, std::sync::atomic::Ordering::SeqCst);
    clear_backup();
    if let Some(p) = backup_file() {
        let _ = std::fs::remove_file(p.with_extension("lock"));
    }
}

#[cfg(test)]
mod backup_tests {
    use super::*;

    #[test]
    fn a_crashed_windows_backup_is_found_at_once_and_a_running_ones_is_not() {
        let dir = std::env::temp_dir().join(format!("curvexa-backup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mine, other, hour) = (dir.join("autosave-1.cvx"), dir.join("autosave-2.cvx"), Duration::from_secs(3600));
        std::fs::write(&other, "x").unwrap();
        let running = std::fs::File::create(dir.join("autosave-2.lock")).unwrap();
        running.try_lock().unwrap();
        assert_eq!(orphaned_backup(&dir, &mine, hour), None);
        drop(running);
        assert_eq!(orphaned_backup(&dir, &mine, hour), Some(other.clone()));
        // Without a lock (an older Curvexa) only its age tells.
        std::fs::remove_file(dir.join("autosave-2.lock")).unwrap();
        assert_eq!(orphaned_backup(&dir, &mine, hour), None);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(orphaned_backup(&dir, &mine, Duration::ZERO), Some(other));

        let f = dir.join("d.cvx");
        std::fs::write(&f, "old").unwrap();
        replace_file(&f, b"new").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        assert!(replace_file(&dir.join("none/d.cvx"), b"new").is_err());
        assert!(!dir.join("d.cvx.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MM;
    use curvexa_core::Stroke;

    #[test]
    fn duplicate_page_copies_layers_and_objects() {
        let mut app = App::default();
        app.apply(Command::AddLayer { page: 0, name: "Notes".into() });
        let mut s = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY);
        s.stroke = Some(Stroke::solid(Color::BLACK, 1.0));
        app.apply(Command::AddShape { page: 0, layer: 1, shape: s });
        app.duplicate_page();
        let d = &app.engine.doc;
        assert_eq!(d.pages.len(), 2);
        assert_eq!(d.pages[1].layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Layer 1", "Notes"]);
        assert_eq!(d.pages[1].layers[1].shapes.len(), 1);
        assert_ne!(d.pages[1].layers[1].shapes[0].id, d.pages[0].layers[1].shapes[0].id);
        assert_eq!(app.page, 1);
    }

    #[test]
    fn bitmap_export_area() {
        let mut app = App::default();
        let mut s = Shape::new(Geometry::Rect { w: 72.0, h: 72.0, radius: 0.0 }, Affine::translate((72.0, 72.0)));
        s.fill = Fill::Solid(Color::BLACK);
        s.stroke = None;
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0];
        app.sel = vec![id];
        let (b, area) = app.render_area(100.0, true, true).unwrap();
        assert_eq!((b.w, b.h), (100, 100));
        assert_eq!(area, Rect::new(72.0, 72.0, 144.0, 144.0));
        let (page, _) = app.render_area(72.0, false, false).unwrap();
        assert_eq!((page.w, page.h), (596, 842), "A4 at 72 dpi");
        assert_eq!(page.rgba[3], 255, "white background");
        let _ = MM;
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;

    #[test]
    fn recent_list_is_newest_first_without_repeats() {
        let l = parse_recent("a.cvx\n\nb.cvx\na.cvx\n");
        assert_eq!(l, vec![PathBuf::from("a.cvx"), PathBuf::from("b.cvx")]);
        let many: String = (0..15).map(|i| format!("{i}.cvx\n")).collect();
        assert_eq!(parse_recent(&many).len(), RECENT);
    }
}
