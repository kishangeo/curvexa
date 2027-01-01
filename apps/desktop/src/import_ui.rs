//! File > Import, and files dropped on the drawing: drawings, pictures and texts, read on a
//! worker thread and placed on the current page.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM, PICTURES};
use curvexa_core::{Color, Command, Document, Fill, Geometry, Ink, Page, Shape, ShapeId, text, text::TextSpan};
use curvexa_io::{LOADABLE, pdf_import::Wanted};
use eframe::egui::{self, Pos2, Rect as ERect};
use kurbo::{Affine, Point, Vec2};
use std::path::{Path, PathBuf};

/// Files that come in as paragraph text, by extension.
const TEXTS: [&str; 3] = ["txt", "rtf", "docx"];

/// Files being read, and where they go (None: drawings where they were, pictures mid-page).
pub struct Importing {
    from: std::sync::mpsc::Receiver<(PathBuf, Result<(Document, String), String>)>,
    at: Option<Point>,
    placed: usize,
    failed: Vec<String>,
}

/// A file dropped by the test script.
#[derive(Debug)]
pub struct Dropped(pub PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn ending(p: &Path) -> String {
    p.extension().map_or(String::new(), |e| e.to_string_lossy().to_ascii_lowercase())
}

fn name(p: &Path) -> String {
    p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())
}

/// Any file that can be placed on a page; texts as paragraph text `wide` across.
fn read(p: &Path, wide: f64, font: &str, wanted: &Wanted) -> Result<(Document, String), String> {
    let kind = ending(p);
    if !TEXTS.contains(&kind.as_str()) {
        if !LOADABLE.contains(&kind.as_str()) && !PICTURES.contains(&kind.as_str()) {
            return Err(format!("Curvexa does not read .{kind} files"));
        }
        return curvexa_io::load_as(p, wanted).map(|(doc, notes)| (doc, notes.into_iter().next().unwrap_or_default()));
    }
    let b = std::fs::read(p).map_err(|e| e.to_string())?;
    let runs = match kind.as_str() {
        "rtf" => curvexa_io::text_import::rtf(&String::from_utf8_lossy(&b))?,
        "docx" => curvexa_io::text_import::docx(&b)?,
        _ => text::runs(&curvexa_io::text_import::plain(&b), &[]),
    };
    Ok((text_page(runs, wide, font), "imported as paragraph text".into()))
}

/// How wide a paragraph is that fills a page: between margins of 20 mm.
pub fn text_width(page: f64) -> f64 {
    (page - 40.0 * MM).max(40.0 * MM)
}

/// A page with a paragraph on it.
pub fn text_page(runs: Vec<TextSpan>, wide: f64, font: &str) -> Document {
    let spans = if runs.iter().all(text::is_unstyled) { vec![] } else { runs.clone() };
    let geometry = Geometry::Text { text: text::plain(&runs), font: font.into(), size: 11.0, spans, align: Default::default(), wrap: Some(wide), para: Default::default() };
    let mut s = Shape::new(geometry, Affine::translate((20.0 * MM, 20.0 * MM + 11.0)));
    (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
    let mut doc = Document::default();
    doc.pages[0].layers[0].shapes.push(s);
    doc
}

/// The mouse over the window, in its points. While a file is dragged in from another program the
/// window hears nothing of the mouse, so Windows is asked.
fn mouse(ctx: &egui::Context) -> Option<Pos2> {
    #[cfg(windows)]
    if std::env::var_os("CURVEXA_SHOT").is_none() {
        let inner = ctx.input(|i| i.viewport().inner_rect)?;
        let (x, y) = crate::capture::cursor()?;
        let k = ctx.pixels_per_point();
        return Some(Pos2::new(x as f32 / k, y as f32 / k) - inner.min.to_vec2());
    }
    ctx.input(|i| i.pointer.latest_pos())
}

impl App {
    pub fn import_dialog(&mut self) {
        let all: Vec<&str> = LOADABLE.iter().chain(&TEXTS).chain(&PICTURES).copied().collect();
        let pick = rfd::FileDialog::new().add_filter("Everything Curvexa reads", &all).add_filter("Drawings", &LOADABLE).add_filter("Pictures", &PICTURES).add_filter("Texts", &TEXTS).pick_files();
        self.import(pick.unwrap_or_default(), None);
    }

    /// Imports `files`, one PDF after asking what of it.
    pub fn import(&mut self, mut files: Vec<PathBuf>, at: Option<Point>) {
        if files.len() == 1 && crate::pdf_ui::asks(&files[0]) {
            self.ask_pdf(files.remove(0), crate::pdf_ui::Then::Import(at));
        } else {
            self.import_as(files, at, Wanted::default());
        }
    }

    /// Reads `files` on a worker thread; `poll_import` places each as it comes.
    pub fn import_as(&mut self, files: Vec<PathBuf>, at: Option<Point>, wanted: Wanted) {
        let [first, rest @ ..] = &files[..] else { return };
        self.status = if rest.is_empty() { format!("Reading {}...", name(first)) } else { format!("Reading {} files...", files.len()) };
        let (send, from) = std::sync::mpsc::channel();
        let (wide, font) = (text_width(self.engine.doc.pages[self.page].width), self.font.clone());
        std::thread::spawn(move || {
            for p in files {
                let r = read(&p, wide, &font, &wanted);
                if send.send((p, r)).is_err() {
                    break;
                }
            }
        });
        self.importing.push(Importing { from, at, placed: 0, failed: vec![] });
    }

    pub fn poll_import(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError::{Disconnected, Empty};
        for mut job in std::mem::take(&mut self.importing) {
            let left = loop {
                match job.from.try_recv() {
                    Ok((p, Ok((doc, note)))) => {
                        // Several pictures step down the page, so that each can be got at.
                        let step = Vec2::new(5.0 * MM, 5.0 * MM) * job.placed as f64;
                        let page = &self.engine.doc.pages[self.page];
                        let middle = PICTURES.contains(&ending(&p).as_str()).then(|| Point::new(page.width / 2.0, page.height / 2.0));
                        // (A text's frame is as wide as the page allows: it keeps to the margins.)
                        let at = job.at.or(middle).filter(|_| !TEXTS.contains(&ending(&p).as_str()));
                        let n = self.place(doc.pages, &doc.inks, at.map(|at| at + step));
                        if n == 0 {
                            job.failed.push(format!("{} is empty", name(&p)));
                            continue;
                        }
                        job.placed += 1;
                        self.status = format!("{}: {note}{}", name(&p), if n > 1 { format!(". Its {} other pages are new pages at the end", n - 1) } else { String::new() });
                    }
                    Ok((p, Err(e))) => job.failed.push(format!("{}: {e}", name(&p))),
                    Err(Empty) => break true,
                    Err(Disconnected) => break false,
                }
            };
            if left {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                self.importing.push(job);
            } else if !job.failed.is_empty() {
                self.status = format!("Could not import {}{}", job.failed.join("; "), if job.placed > 0 { format!(" ({} imported)", job.placed) } else { String::new() });
            } else if job.placed > 1 {
                self.status = format!("Imported {} files", job.placed);
            }
        }
    }

    /// Puts the objects of another drawing's first page on the current layer and selects them, about
    /// the point `at` if there is one, and its other pages after the last page. Spot inks travel with them:
    /// matched by name, or added to this drawing. How many pages had something on them.
    pub fn place(&mut self, pages: Vec<Page>, inks: &[Ink], at: Option<Point>) -> usize {
        let mut map = std::collections::HashMap::new();
        let mut cmds = vec![];
        let mut next = self.engine.doc.inks.iter().map(|i| i.id + 1).max().unwrap_or(1);
        for ink in inks {
            match self.engine.doc.inks.iter().find(|i| i.name.eq_ignore_ascii_case(&ink.name)) {
                Some(here) => drop(map.insert(ink.id, here.id)),
                None => {
                    map.insert(ink.id, next);
                    cmds.push(Command::AddInk { name: ink.name.clone(), cmyk: ink.cmyk });
                    next += 1;
                }
            }
        }
        let added = cmds.len(); // each new ink returns its id first
        let (mut here, mut used, mut last) = (0, 0, self.engine.doc.pages.len());
        for p in pages {
            let mut shapes: Vec<Shape> = p.layers.into_iter().flat_map(|l| l.shapes).collect();
            if shapes.is_empty() {
                continue;
            }
            if !inks.is_empty() {
                curvexa_core::remap_inks(&mut shapes, &map);
            }
            used += 1;
            let mut page = self.page;
            if used == 1 {
                here = shapes.len();
                if let (Some(at), Some(all)) = (at, shapes.iter().map(Shape::bbox).reduce(|a, b| a.union(b))) {
                    shapes.iter_mut().for_each(|s| s.transform = Affine::translate(at - all.center()) * s.transform);
                }
            } else {
                cmds.push(Command::AddPage { width: p.width, height: p.height });
                (page, last) = (last, last + 1);
            }
            let layer = if used == 1 { self.layer } else { 0 };
            cmds.extend(shapes.into_iter().map(|shape| Command::AddShape { page, layer, shape }));
        }
        let ids: Vec<ShapeId> = self.apply(Command::Batch(cmds)).into_iter().skip(added).take(here).collect();
        if !ids.is_empty() {
            self.sel = ids;
        }
        used
    }

    /// Files dragged in from another program: one drawing opens while nothing is drawn yet; anything
    /// else is placed where it is dropped.
    pub fn drops(&mut self, ui: &egui::Ui, rect: ERect) {
        let files: Vec<PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !files.is_empty() {
            self.files.welcome = false;
            let new = self.path.is_none() && !self.dirty() && self.engine.doc.shapes().next().is_none();
            if let ([one], true) = (&files[..], new) {
                if LOADABLE.contains(&ending(one).as_str()) {
                    self.open_path_bg(one.clone());
                    return;
                }
            }
            let at = mouse(ui.ctx()).filter(|p| rect.contains(*p)).unwrap_or(rect.center());
            self.import(files, Some(self.to_page(rect, at)));
        } else if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            let accent = egui::Color32::from_rgb(0x4A, 0x9E, 0xFF);
            ui.painter().rect_stroke(rect.shrink(3.0), 4.0, egui::Stroke::new(3.0, accent), egui::StrokeKind::Inside);
            let text = ui.painter().layout_no_wrap("Drop to place on the page".into(), egui::FontId::proportional(16.0), egui::Color32::WHITE);
            let at = rect.center_top() + egui::vec2(-text.size().x / 2.0, 28.0);
            ui.painter().rect_filled(ERect::from_min_size(at, text.size()).expand2(egui::vec2(14.0, 8.0)), 6.0, accent);
            ui.painter().galley(at, text, egui::Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs what was asked for to its end, without a window.
    fn done(app: &mut App) {
        let ctx = egui::Context::default();
        for _ in 0..400 {
            app.poll_import(&ctx);
            if app.importing.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("still reading: {}", app.status);
    }

    #[test]
    fn files_are_placed_with_their_inks_and_pages() {
        let dir = std::env::temp_dir().join(format!("curvexa-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Two pages, with a spot colour whose number means another ink in the drawing they come into.
        let mut from = Document::new(200.0, 100.0);
        from.inks = vec![Ink { id: 1, name: "Gold".into(), cmyk: [0.0, 0.2, 0.9, 0.1] }];
        from.pages.push(from.pages[0].clone());
        for p in &mut from.pages {
            let mut s = Shape::new(Geometry::Rect { w: 20.0, h: 10.0, radius: 0.0 }, Affine::translate((5.0, 5.0)));
            s.fill = Fill::Solid(Color::Spot { ink: 1, tint: 1.0, c: 0.0, m: 0.2, y: 0.9, k: 0.1 });
            p.layers[0].shapes = vec![s];
        }
        let (cvx, png, bad) = (dir.join("two.cvx"), dir.join("dot.PNG"), dir.join("no.png"));
        std::fs::write(&cvx, curvexa_io::save_cvx(&from)).unwrap();
        std::fs::write(&png, curvexa_trace::Bitmap { w: 40, h: 20, rgba: vec![90; 3200] }.png()).unwrap();
        std::fs::write(&bad, b"nothing").unwrap();

        let mut app = App::default();
        app.apply(Command::AddInk { name: "Silver".into(), cmyk: [0.0, 0.0, 0.0, 0.3] });
        app.import(vec![cvx], None);
        done(&mut app);
        let doc = &app.engine.doc;
        assert_eq!((doc.pages.len(), doc.inks.len(), app.sel.len()), (2, 2, 1), "{}", app.status);
        let gold = doc.inks.iter().find(|i| i.name == "Gold").unwrap().id;
        assert_ne!(gold, 1);
        assert!(doc.shapes().all(|s| matches!(s.fill, Fill::Solid(Color::Spot { ink, .. }) if ink == gold)));
        assert_eq!(doc.find(app.sel[0]).unwrap().bbox().origin(), Point::new(5.0, 5.0));

        // A picture where it is dropped; what cannot be read is named.
        app.import(vec![png, bad], Some(Point::new(100.0, 80.0)));
        done(&mut app);
        assert!(app.status.contains("no.png") && app.status.contains("1 imported"), "{}", app.status);
        let b = app.engine.doc.find(app.sel[0]).unwrap().bbox();
        assert!((b.center() - Point::new(100.0, 80.0)).hypot() < 1e-6 && (b.width() - 30.0).abs() < 1e-6, "{b:?}");
        assert!(app.engine.undo() && app.engine.doc.shapes().count() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
