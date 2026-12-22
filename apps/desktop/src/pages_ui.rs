//! View > Page Sorter: every page as a thumbnail, to go to, reorder,
//! duplicate or delete pages.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_core::Command;
use eframe::egui;

/// Thumbnails by page, rebuilt when the document changes.
#[derive(Default)]
pub struct Sorter {
    pub open: bool,
    thumbs: Vec<egui::TextureHandle>,
    /// The undo depth the thumbnails were made at.
    made_at: Option<usize>,
    size: f32,
}

impl App {
    pub fn page_sorter(&mut self, ctx: &egui::Context) {
        if !self.sorter.open {
            return;
        }
        if self.sorter.size == 0.0 {
            self.sorter.size = 160.0;
        }
        // Limitation: rebuilt when the undo history or page count changes; an amended step keeps old thumbnails until Refresh.
        let (done, undone) = self.engine.history();
        let stamp = done.len() + undone.len() * 100_000 + self.engine.doc.pages.len() * 10_000_000;
        if self.sorter.made_at != Some(stamp) || self.sorter.thumbs.len() != self.engine.doc.pages.len() {
            self.sorter.thumbs = (0..self.engine.doc.pages.len())
                .filter_map(|i| {
                    let pg = &self.engine.doc.pages[i];
                    // About 160 px on the long side.
                    let dpi = 160.0 * 72.0 / pg.width.max(pg.height).max(1.0);
                    let pm = curvexa_render::render_page(&self.engine.doc, i, dpi).ok()?;
                    let img = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
                    Some(ctx.load_texture(format!("sorter{i}"), img, Default::default()))
                })
                .collect();
            self.sorter.made_at = Some(stamp);
        }
        let mut open = true;
        let mut cmd = None;
        let mut go = None;
        crate::ui_style::window("Page Sorter").open(&mut open).default_size([720.0, 480.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Thumbnail size");
                ui.add(crate::ui_style::Slider::new(&mut self.sorter.size, 80.0..=320.0));
                if ui.button("Refresh").clicked() {
                    self.sorter.made_at = None;
                }
            });
            ui.weak("Click a page to go to it. Arrows move it; the page number is its place in the document.");
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let n = self.sorter.thumbs.len();
                    for (i, t) in self.sorter.thumbs.iter().enumerate() {
                        ui.vertical(|ui| {
                            let s = t.size_vec2();
                            let k = self.sorter.size / s.x.max(s.y);
                            let img = egui::Image::new((t.id(), s * k)).sense(egui::Sense::click());
                            let r = ui.add(img);
                            if i == self.page {
                                ui.painter().rect_stroke(r.rect.expand(2.0), 2.0, egui::Stroke::new(2.0, ui.visuals().selection.bg_fill), egui::StrokeKind::Outside);
                            }
                            if r.clicked() {
                                go = Some(i);
                            }
                            let name = &self.engine.doc.pages[i].name;
                            ui.horizontal(|ui| {
                                if ui.add_enabled(i > 0, egui::Button::new("◀").small()).on_hover_text("Move earlier").clicked() {
                                    cmd = Some((Command::MovePage { from: i, to: i - 1 }, i - 1));
                                }
                                ui.label(if name.is_empty() { format!("{}", i + 1) } else { format!("{}: {name}", i + 1) });
                                if ui.add_enabled(i + 1 < n, egui::Button::new("▶").small()).on_hover_text("Move later").clicked() {
                                    cmd = Some((Command::MovePage { from: i, to: i + 1 }, i + 1));
                                }
                                if ui.add_enabled(n > 1, egui::Button::new("✖").small()).on_hover_text("Delete this page").clicked() {
                                    cmd = Some((Command::DeletePage { page: i }, i.saturating_sub(1)));
                                }
                            });
                        });
                    }
                });
            });
        });
        if let Some(i) = go {
            self.page = i;
            self.layer = 0;
            self.sel.clear();
            self.fit = true;
        }
        if let Some((c, at)) = cmd {
            self.apply(c);
            self.page = at.min(self.engine.doc.pages.len() - 1);
            self.layer = 0;
            self.sel.clear();
        }
        self.sorter.open = open;
    }
}
