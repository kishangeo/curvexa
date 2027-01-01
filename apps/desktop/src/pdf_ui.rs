//! The question a PDF is opened with: which of its pages, and whether its words come as text or
//! as curves, with a picture of what comes of it.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, files_ui};
use curvexa_io::pdf_import::{self, Wanted, Words};
use eframe::egui;
use kurbo::Point;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// What the file is read for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Then {
    Open,
    Import(Option<Point>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Which {
    All,
    Shown,
    These,
}

type Counted = Result<Option<(Arc<Vec<u8>>, usize)>, String>;

/// A PDF waiting for an answer.
pub struct Ask {
    path: PathBuf,
    then: Then,
    /// The file and how many pages it has, once read.
    counting: Option<Receiver<Counted>>,
    file: Arc<Vec<u8>>,
    count: usize,
    locked: bool,
    password: String,
    words: Words,
    which: Which,
    these: String,
    /// The page shown, from 0.
    page: usize,
    made: Option<(usize, Words)>,
    making: Option<Receiver<Result<(egui::ColorImage, String), String>>>,
    picture: Option<egui::TextureHandle>,
    note: String,
}

const WORDS: [(Words, &str, &str); 3] = [
    (Words::Alike, "Text where the font is here, else curves", "The page looks as it should. Words in fonts that are not installed can't be edited as text."),
    (Words::Text, "Always text", "Words in fonts that are not installed get the nearest font here, set as wide as they were."),
    (Words::Curves, "Always curves", "No text at all: every word is a shape."),
];

/// The last choice, kept for the next PDF.
fn kept() -> Option<PathBuf> {
    files_ui::app_dir("pdf-words.txt").filter(|_| files_ui::own_settings())
}

/// Whether to ask about a file: one that is a PDF by its name. (Screenshot and test runs are not asked, unless they want to see it.)
pub fn asks(p: &Path) -> bool {
    (files_ui::own_settings() || std::env::var("CURVEXA_SHOT_OPEN").is_ok_and(|v| v == "pdf")) && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf") || e.eq_ignore_ascii_case("ai"))
}

impl Ask {
    fn new(path: PathBuf, then: Then) -> Ask {
        let last = kept().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let words = WORDS.iter().find(|w| w.1 == last.trim()).map_or(Words::Alike, |w| w.0);
        let mut a = Ask { path, then, counting: None, file: Arc::default(), count: 0, locked: false, password: String::new(), words, which: Which::All, these: String::new(), page: 0, made: None, making: None, picture: None, note: String::new() };
        a.read();
        a
    }

    /// Reads the file and counts its pages on a worker thread.
    fn read(&mut self) {
        let (tx, rx) = channel();
        let (path, file, password) = (self.path.clone(), self.file.clone(), self.password.clone());
        std::thread::spawn(move || {
            let read = || -> Counted {
                let file = if file.is_empty() { Arc::new(std::fs::read(&path).map_err(|e| e.to_string())?) } else { file };
                // (Older Illustrator files are PostScript: one page, nothing to ask.)
                if !pdf_import::is(&file) {
                    return Ok(None);
                }
                let n = pdf_import::pages(&file, &password)?;
                Ok(Some((file, n)))
            };
            let _ = tx.send(read());
        });
        self.counting = Some(rx);
    }

    /// The answer so far; None while the list of pages is none.
    fn wanted(&self) -> Option<Wanted> {
        let pages = match self.which {
            Which::All => None,
            Which::Shown => Some(vec![self.page]),
            Which::These => Some(pdf_import::page_list(&self.these, self.count)?),
        };
        Some(Wanted { words: self.words, pages, password: self.password.clone() })
    }

    /// Starts on the picture of the page shown, or takes it.
    fn poll_picture(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.making {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                r => {
                    self.making = None;
                    (self.picture, self.note) = match r {
                        Ok(Ok((img, note))) => (Some(ctx.load_texture("pdf page", img, egui::TextureOptions::LINEAR)), note),
                        Ok(Err(e)) => (None, e),
                        Err(_) => (None, "This page can't be shown".into()),
                    };
                }
            }
        } else if self.made != Some((self.page, self.words)) && !ctx.input(|i| i.pointer.any_down()) {
            self.made = Some((self.page, self.words));
            let (tx, rx) = channel();
            let (file, page) = (self.file.clone(), self.page);
            let wanted = Wanted { words: self.words, pages: Some(vec![page]), password: self.password.clone() };
            std::thread::spawn(move || {
                let _ = tx.send(look(&file, &wanted));
            });
            self.making = Some(rx);
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}

const LOOK: f32 = 380.0;

/// A page as it will be, and what the reader says of it.
fn look(file: &[u8], wanted: &Wanted) -> Result<(egui::ColorImage, String), String> {
    let (doc, report) = pdf_import::import_as(file, wanted)?;
    let (w, h) = (doc.pages[0].width, doc.pages[0].height);
    let pm = curvexa_render::render_page(&doc, 0, 2.0 * LOOK as f64 * 72.0 / w.max(h).max(1.0))?;
    Ok((egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data()), report.summary().replacen("PDF: 1 page, ", "This page: ", 1)))
}

impl App {
    /// Asks how `path` is wanted, then opens or imports it.
    pub fn ask_pdf(&mut self, path: PathBuf, then: Then) {
        self.status = format!("Reading {}...", path.display());
        self.pdf = Some(Ask::new(path, then));
    }

    fn pdf_answered(&mut self, a: Ask, wanted: Wanted) {
        match a.then {
            Then::Open => self.open_as(a.path, wanted),
            Then::Import(at) => self.import_as(vec![a.path], at, wanted),
        }
    }

    pub fn pdf_window(&mut self, ctx: &egui::Context) {
        let Some(mut a) = self.pdf.take() else { return };
        if let Some(rx) = &a.counting {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                r => {
                    a.counting = None;
                    match r.unwrap_or_else(|_| Err("the file is damaged".into())) {
                        Ok(Some((file, n))) => {
                            (a.file, a.count, a.locked) = (file, n, false);
                            self.status = String::new();
                        }
                        Ok(None) => return self.pdf_answered(a, Wanted::default()),
                        Err(e) if e == pdf_import::LOCKED => {
                            a.note = if a.password.is_empty() { String::new() } else { "That is not its password".into() };
                            (a.locked, self.status) = (true, String::new());
                        }
                        Err(e) => {
                            self.status = format!("Could not open {}: {e}", a.path.display());
                            return;
                        }
                    }
                }
            }
        }
        if a.count == 0 && !a.locked {
            self.pdf = Some(a);
            return;
        }
        if !a.locked {
            a.poll_picture(ctx);
        }
        let (mut open, mut go, mut cancel) = (true, false, false);
        let verb = if a.then == Then::Open { "Open" } else { "Import" };
        let name = a.path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let wanted = a.wanted();
        let mut enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        crate::ui_style::window(format!("{verb} PDF")).open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            if a.locked {
                ui.label(format!("{name} is locked with a password."));
                ui.horizontal(|ui| {
                    ui.label("Password");
                    let r = ui.add(egui::TextEdit::singleline(&mut a.password).password(true).desired_width(220.0));
                    if a.note.is_empty() && a.password.is_empty() {
                        r.request_focus();
                    }
                });
                if !a.note.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(200, 30, 30), &a.note);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if (ui.add_enabled(a.counting.is_none() && !a.password.is_empty(), egui::Button::new("Unlock")).clicked() || enter && !a.password.is_empty()) && a.counting.is_none() {
                        a.read();
                    }
                    cancel = ui.button("Cancel").clicked();
                });
                return;
            }
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    let (frame, _) = ui.allocate_exact_size(egui::vec2(LOOK, LOOK), egui::Sense::hover());
                    ui.painter().rect_filled(frame, 0.0, egui::Color32::from_gray(128));
                    if let Some(t) = &a.picture {
                        let size = t.size_vec2();
                        let at = egui::Rect::from_center_size(frame.center(), size * ((LOOK - 12.0) / size.x.max(size.y)));
                        ui.painter().rect_filled(at, 0.0, egui::Color32::WHITE);
                        ui.painter().image(t.id(), at, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                    }
                    // (Only painted: one more widget would change what the others are between press and release, and lose clicks.)
                    if a.making.is_some() {
                        egui::Spinner::new().paint_at(ui, egui::Rect::from_center_size(frame.center(), egui::vec2(32.0, 32.0)));
                    }
                    if a.count > 1 {
                        ui.horizontal(|ui| {
                            if ui.add_enabled(a.page > 0, egui::Button::new("<")).on_hover_text("The page before").clicked() {
                                a.page -= 1;
                            }
                            ui.label("Page");
                            let mut n = a.page + 1;
                            // Enter after typing a number shows that page, no more.
                            enter &= !ui.add(crate::ui_style::DragValue::new(&mut n).range(1..=a.count)).lost_focus();
                            a.page = n.clamp(1, a.count) - 1;
                            ui.label(format!("of {}", a.count));
                            if ui.add_enabled(a.page + 1 < a.count, egui::Button::new(">")).on_hover_text("The next page").clicked() {
                                a.page += 1;
                            }
                        });
                    }
                });
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    ui.strong(name);
                    ui.add_space(6.0);
                    if a.count > 1 {
                        ui.label("Pages");
                        ui.radio_value(&mut a.which, Which::All, format!("All {}", a.count));
                        ui.radio_value(&mut a.which, Which::Shown, format!("The one shown ({})", a.page + 1));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut a.which, Which::These, "These");
                            if ui.add(egui::TextEdit::singleline(&mut a.these).hint_text("1-3, 5, 8-").desired_width(160.0)).changed() {
                                a.which = Which::These;
                            }
                        });
                        ui.add_space(10.0);
                    }
                    ui.label("Words");
                    for (w, name, what) in WORDS {
                        ui.radio_value(&mut a.words, w, name).on_hover_text(what);
                    }
                    ui.add_space(10.0);
                    ui.weak(&a.note);
                });
            });
            ui.separator();
            ui.horizontal(|ui| {
                go = ui.add_enabled(wanted.is_some(), egui::Button::new(verb)).clicked() || enter && wanted.is_some();
                cancel = ui.button("Cancel").clicked();
                if wanted.is_none() && !a.these.trim().is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(200, 30, 30), format!("No such pages: it has {}", a.count));
                }
            });
        });
        if let (true, Some(w)) = (go, a.wanted()) {
            if let Some(f) = kept() {
                let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
                let _ = std::fs::write(f, WORDS.iter().find(|x| x.0 == w.words).map_or("", |x| x.1));
            }
            self.pdf_answered(a, w);
        } else if open && !cancel && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.pdf = Some(a);
        }
    }
}
