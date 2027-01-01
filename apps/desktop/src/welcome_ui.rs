//! The Welcome screen (new, open, from a template, recent drawings with pictures of them) and
//! File > New's window (page size, orientation, number of pages).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::ui_style::DragValue;
use crate::{App, MM, PAGE_SIZES, files_ui};
use curvexa_core::Document;
use eframe::egui::{self, Color32, ComboBox, RichText, Vec2};
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

/// Pictures of drawings larger than this are not made: reading them takes too long.
const LARGEST: u64 = 60 << 20;
/// The largest side of those pictures, in pixels.
const THUMB: f64 = 360.0;

struct Card {
    path: PathBuf,
    name: String,
    folder: String,
    about: String,
    picture: Option<egui::TextureHandle>,
}

struct Recent {
    cards: Vec<Card>,
    pictures: Receiver<(usize, egui::ColorImage)>,
}

/// File > New: size in millimetres and pages.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct NewDocument {
    width: f64,
    height: f64,
    pages: usize,
    /// "Don't ask again": File > New then makes this at once.
    quiet: bool,
}

impl Default for NewDocument {
    fn default() -> Self {
        NewDocument { width: 210.0, height: 297.0, pages: 1, quiet: false }
    }
}

impl NewDocument {
    fn load() -> NewDocument {
        let d: NewDocument = files_ui::app_dir("new.json").filter(|_| files_ui::own_settings()).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // A damaged file must not make a page nothing fits on.
        if [d.width, d.height].iter().all(|v| (1.0..=50_000.0).contains(v)) && (1..=999).contains(&d.pages) { d } else { NewDocument::default() }
    }

    fn save(&self) {
        if let Some(f) = files_ui::app_dir("new.json").filter(|_| files_ui::own_settings()) {
            let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
            let _ = std::fs::write(f, serde_json::to_vec_pretty(self).unwrap_or_default());
        }
    }

    fn document(&self) -> Document {
        let mut doc = Document::new(self.width * MM, self.height * MM);
        let page = doc.pages[0].clone();
        doc.pages = vec![page; self.pages];
        doc
    }
}

#[derive(Default)]
pub struct WelcomeState {
    recent: Option<Recent>,
    new: Option<NewDocument>,
}

impl WelcomeState {
    /// Whether the New Document window is open.
    pub fn asking(&self) -> bool {
        self.new.is_some()
    }
}

/// Whether the Welcome screen shows at start-up.
pub fn at_start() -> bool {
    files_ui::app_dir("no-welcome").is_none_or(|f| !f.exists())
}

fn set_at_start(on: bool) {
    let Some(f) = files_ui::app_dir("no-welcome") else { return };
    if on {
        let _ = std::fs::remove_file(f);
    } else {
        let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
        let _ = std::fs::write(f, "");
    }
}

/// How long ago, as people say it.
fn ago(secs: u64) -> String {
    let n = |v: u64, what: &str| format!("{v} {what}{} ago", if v == 1 { "" } else { "s" });
    match secs {
        0..60 => "just now".into(),
        60..3600 => n(secs / 60, "minute"),
        3600..86_400 => n(secs / 3600, "hour"),
        86_400..2_592_000 => n(secs / 86_400, "day"),
        2_592_000..31_536_000 => n(secs / 2_592_000, "month"),
        _ => n(secs / 31_536_000, "year"),
    }
}

/// The picture of the drawing at `p`: its first page, kept in `store` until the file changes.
fn thumbnail(p: &Path, store: &Path) -> Option<egui::ColorImage> {
    let meta = std::fs::metadata(p).ok()?;
    let image = |b: &[u8]| curvexa_trace::bitmap::Bitmap::decode(b).ok().map(|b| egui::ColorImage::from_rgba_unmultiplied([b.w as usize, b.h as usize], &b.rgba));
    if let Some(i) = std::fs::read(store).ok().and_then(|b| image(&b)) {
        return Some(i);
    }
    if meta.len() > LARGEST {
        return None;
    }
    // A damaged drawing must not end the thread: the others still get their pictures.
    let png = std::panic::catch_unwind(|| {
        let doc = crate::load_any(p, &curvexa_io::pdf_import::Wanted { pages: Some(vec![0]), ..Default::default() }).ok()?.0;
        let pg = doc.pages.first()?;
        curvexa_render::render_page(&doc, 0, 72.0 * THUMB / pg.width.max(pg.height)).ok()?.encode_png().ok()
    })
    .ok()??;
    let _ = std::fs::write(store, &png);
    image(&png)
}

/// The recent drawings, their pictures following from a worker thread.
fn gather(ctx: &egui::Context) -> Recent {
    let (tx, pictures) = channel();
    let (mut cards, mut jobs) = (vec![], vec![]);
    let folder = files_ui::app_dir("thumbnails");
    for path in files_ui::recent() {
        let (name, dir) = files_ui::recent_label(&path);
        let meta = std::fs::metadata(&path).ok();
        let when = meta.as_ref().and_then(|m| m.modified().ok());
        let size = meta.map_or(0, |m| m.len());
        let about = match when.and_then(|w| w.elapsed().ok()) {
            Some(t) => format!("{}, {}", ago(t.as_secs()), crate::export_ui::bytes_text(size as usize)),
            None => crate::export_ui::bytes_text(size as usize),
        };
        let mut h = std::hash::DefaultHasher::new();
        (&path, when, size).hash(&mut h);
        jobs.push((path.clone(), format!("{:016x}.png", h.finish())));
        cards.push(Card { path, name, folder: dir.trim_start_matches(r"\\?\").into(), about, picture: None });
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let Some(folder) = folder else { return };
        let _ = std::fs::create_dir_all(&folder);
        // Pictures of drawings no longer listed.
        for f in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|e| e == "png") && !jobs.iter().any(|j| f.file_name() == *j.1) {
                let _ = std::fs::remove_file(f.path());
            }
        }
        for (i, (p, name)) in jobs.iter().enumerate() {
            if let Some(img) = thumbnail(p, &folder.join(name)) {
                if tx.send((i, img)).is_err() {
                    return; // The Welcome screen was closed.
                }
                ctx.request_repaint();
            }
        }
    });
    Recent { cards, pictures }
}

impl App {
    /// File > New: asks for the page first, unless told not to.
    pub fn new_document(&mut self) {
        let d = NewDocument::load();
        if d.quiet { self.make_new(&d) } else { self.welcome.new = Some(d) }
    }

    fn make_new(&mut self, d: &NewDocument) {
        if self.confirm_discard() {
            self.reset(d.document(), None);
            self.files.welcome = false;
        }
    }

    fn new_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.welcome.new.take() else { return };
        let listing = egui::Popup::is_any_open(ctx);
        let (mut open, mut ok, mut cancel) = (true, false, false);
        crate::ui_style::window("Create a New Document").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            egui::Grid::new("new_document").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Size");
                let (short, long) = (d.width.min(d.height), d.width.max(d.height));
                let now = PAGE_SIZES.iter().find(|s| (s.1 - short).abs() < 0.5 && (s.2 - long).abs() < 0.5).map_or("Custom", |s| s.0);
                ComboBox::from_id_salt("new_size").selected_text(now).width(160.0).height(360.0).show_ui(ui, |ui| {
                    for &(name, w, h) in PAGE_SIZES.iter() {
                        if ui.selectable_label(now == name, name).on_hover_text(format!("{w} x {h} mm")).clicked() {
                            (d.width, d.height) = if d.width > d.height { (h, w) } else { (w, h) };
                        }
                    }
                });
                ui.end_row();
                let size = |ui: &mut egui::Ui, v: &mut f64| ui.add(DragValue::new(v).range(1.0..=50_000.0).speed(0.5).max_decimals(2).suffix(" mm"));
                ui.label("Width");
                size(ui, &mut d.width);
                ui.end_row();
                ui.label("Height");
                size(ui, &mut d.height);
                ui.end_row();
                ui.label("Orientation");
                ui.horizontal(|ui| {
                    let wide = d.width > d.height;
                    if ui.selectable_label(!wide, "Portrait").clicked() && wide || ui.selectable_label(wide, "Landscape").clicked() && !wide {
                        std::mem::swap(&mut d.width, &mut d.height);
                    }
                });
                ui.end_row();
                ui.label("Pages");
                ui.add(DragValue::new(&mut d.pages).range(1..=999));
                ui.end_row();
            });
            ui.add_space(4.0);
            ui.checkbox(&mut d.quiet, "Don't ask again").on_hover_text("File > New then makes this page at once. Help > Welcome Screen > New Document asks again");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ok = ui.button("Create").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        // Enter makes it, but not the Enter that ends typing in a box.
        ok |= ctx.memory(|m| m.focused().is_none()) && ctx.input(|i| i.key_pressed(egui::Key::Enter));
        cancel |= !listing && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if ok {
            d.save();
            self.make_new(&d);
        } else if open && !cancel {
            self.welcome.new = Some(d);
        }
    }

    pub fn welcome_windows(&mut self, ctx: &egui::Context) {
        let asking = self.welcome.asking();
        self.new_window(ctx);
        if !self.files.welcome {
            self.welcome.recent = None;
            return;
        }
        let mut recent = self.welcome.recent.take().unwrap_or_else(|| gather(ctx));
        while let Ok((i, img)) = recent.pictures.try_recv() {
            recent.cards[i].picture = Some(ctx.load_texture("recent drawing", img, egui::TextureOptions::LINEAR));
        }
        let mut open = true;
        let mut act: Option<Box<dyn FnOnce(&mut App)>> = None;
        let screen = ctx.content_rect().size();
        let (wide, tall) = ((screen.x - 80.0).clamp(480.0, 860.0), (screen.y - 160.0).clamp(300.0, 540.0));
        crate::ui_style::window("Welcome").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.set_width(wide);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    ui.set_min_height(tall);
                    ui.label(RichText::new("Curvexa").size(28.0));
                    ui.weak(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.add_space(18.0);
                    let link = |ui: &mut egui::Ui, name: &str, tip: &str| ui.add(egui::Button::new(RichText::new(name).size(15.0)).frame(false)).on_hover_text(tip).clicked();
                    if link(ui, "What's New", "What changed in each version") {
                        curvexa_core::dirs::open_url("https://curvexa.vercel.app/download#whats-new");
                    }
                    if link(ui, "Keyboard Shortcuts", "See them all, and change them") {
                        act = Some(Box::new(|a: &mut App| a.view.keys_window = true));
                    }
                    if link(ui, "Find a Command", "Any command, tool or window by part of its name") {
                        act = Some(Box::new(|a: &mut App| {
                            a.files.welcome = false;
                            a.palette.show();
                        }));
                    }
                    if link(ui, "Check for Updates", "Ask whether a newer Curvexa is out") {
                        act = Some(Box::new(|a: &mut App| a.check_for_updates()));
                    }
                    if link(ui, "Website", "curvexa.vercel.app") {
                        curvexa_core::dirs::open_url("https://curvexa.vercel.app/");
                    }
                    ui.add_space(18.0);
                    let mut on = at_start();
                    if ui.checkbox(&mut on, "Show at start-up").on_hover_text("Help > Welcome Screen always opens it").changed() {
                        set_at_start(on);
                    }
                });
                ui.add_sized([8.0, tall], egui::Separator::default().vertical());
                ui.vertical(|ui| {
                    let room = ui.available_width();
                    let each = (room - 2.0 * 12.0) / 3.0;
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.horizontal(|ui| {
                        let big = |ui: &mut egui::Ui, name: &str| ui.add_sized([each, 34.0], egui::Button::new(RichText::new(name).size(15.0))).clicked();
                        if big(ui, "New Document") {
                            act = Some(Box::new(|a: &mut App| a.welcome.new = Some(NewDocument { quiet: false, ..NewDocument::load() })));
                        }
                        if big(ui, "New from Template") {
                            act = Some(Box::new(|a: &mut App| {
                                a.files.welcome = false;
                                a.show_templates();
                            }));
                        }
                        if big(ui, "Open Document") {
                            act = Some(Box::new(|a: &mut App| a.open_dialog()));
                        }
                    });
                    ui.add_space(10.0);
                    ui.label(RichText::new("Recent").size(16.0));
                    if recent.cards.is_empty() {
                        ui.weak("Drawings you open or save are listed here.");
                    }
                    egui::ScrollArea::vertical().max_height(tall - 90.0).auto_shrink([false, false]).show(ui, |ui| {
                        for row in recent.cards.chunks(3) {
                            ui.horizontal_top(|ui| {
                                for c in row {
                                    if card(ui, c, each - 4.0) {
                                        let p = c.path.clone();
                                        act = Some(Box::new(move |a: &mut App| {
                                            if a.confirm_discard() {
                                                a.open_path_bg(p);
                                            }
                                        }));
                                    }
                                }
                            });
                            ui.add_space(8.0);
                        }
                    });
                });
            });
        });
        self.welcome.recent = Some(recent);
        if let Some(f) = act {
            f(self);
        }
        if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !asking {
            self.files.welcome = false;
        }
    }
}

/// A recent drawing: its picture, name, age and size. True when clicked.
fn card(ui: &mut egui::Ui, c: &Card, width: f32) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(width, 150.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &c.name));
    let v = ui.visuals();
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 4.0, v.widgets.hovered.weak_bg_fill);
    }
    let area = egui::Rect::from_min_size(r.min + Vec2::splat(6.0), Vec2::new(width - 12.0, 98.0));
    let size = c.picture.as_ref().map_or(Vec2::new(70.0, 98.0), |t| t.size_vec2());
    let at = egui::Rect::from_center_size(area.center(), size * (area.width() / size.x).min(area.height() / size.y));
    match &c.picture {
        Some(t) => {
            ui.painter().image(t.id(), at, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        // An empty page until (or if ever) there is one.
        None => {
            ui.painter().rect_filled(at, 1.0, Color32::from_gray(225));
        }
    }
    let line = |y: f32, text: &str, size: f32, colour: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), egui::FontId::proportional(size), colour);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width - 12.0);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(egui::pos2(area.left(), y), g, colour);
    };
    line(area.bottom() + 5.0, &c.name, 13.0, v.text_color());
    line(area.bottom() + 23.0, &c.about, 11.0, v.weak_text_color());
    let clicked = resp.clicked();
    resp.on_hover_text(format!("{}\n{}", c.name, c.folder));
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_documents_and_ages() {
        let d = NewDocument { width: 297.0, height: 210.0, pages: 3, quiet: false }.document();
        assert_eq!(d.pages.len(), 3);
        assert!((d.pages[2].width - 841.89).abs() < 0.1 && (d.pages[2].height - 595.28).abs() < 0.1);
        assert_eq!([30, 60, 7200, 172_800, 40_000_000].map(ago), ["just now", "1 minute ago", "2 hours ago", "2 days ago", "1 year ago"]);
    }

    #[test]
    fn pictures_of_drawings() {
        let dir = std::env::temp_dir().join(format!("curvexa-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (f, store) = (dir.join("a.cvx"), dir.join("a.png"));
        std::fs::write(&f, curvexa_io::save_cvx(&curvexa_core::sample())).unwrap();
        let i = thumbnail(&f, &store).unwrap();
        assert!(i.size.iter().any(|&s| (s as f64 - THUMB).abs() <= 1.0) && store.exists());
        std::fs::write(dir.join("bad.cvx"), b"nothing").unwrap();
        assert!(thumbnail(&dir.join("bad.cvx"), &dir.join("bad.png")).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
