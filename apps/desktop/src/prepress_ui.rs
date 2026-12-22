//! Prepress in the editor: the press profile, soft proof and gamut alarm,
//! overprint preview, single-plate view, converting colours to the press's
//! CMYK, and the separation, imposition, print-merge, PostScript, print and
//! collect-for-output commands.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM, PAGE_SIZES};
use curvexa_core::cms::{Cms, INTENTS, Intent};
use curvexa_core::separations::{Plate, plate_page, plates, proof_page};
use curvexa_core::{Color, Command, Page};
use eframe::egui::{self, ComboBox};
use crate::ui_style::DragValue;
use std::path::PathBuf;
use std::sync::Arc;

/// How the canvas shows the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ViewMode {
    #[default]
    Normal,
    /// As the press profile prints it (with the gamut alarm when on).
    Proof,
    /// Inks recombined plate by plate, overprints honoured.
    Overprint,
    /// One printing plate, in greys.
    Plate(Plate),
}

/// The press profile and what the canvas shows; kept across documents.
#[derive(Default)]
pub struct Colour {
    pub profiles: Option<Vec<(String, PathBuf)>>,
    pub profile: Option<usize>,
    pub intent: Intent,
    pub cms: Option<Arc<Cms>>,
    pub mode: ViewMode,
    pub gamut_alarm: bool,
    /// (page shown from, mode, alarm) -> page shown.
    cache: Option<(Page, ViewMode, bool, Page)>,
}

/// Open prepress dialogs.
#[derive(Default)]
pub struct Dialogs {
    impose: Option<ImposeForm>,
    seps: Option<SepsForm>,
    merge: Option<(PathBuf, Vec<Vec<String>>)>,
}

struct ImposeForm {
    kind: usize,
    cols: u32,
    rows: u32,
    sheet: usize,
    gap: f64,
    marks: bool,
}

struct SepsForm {
    dpi: f64,
    negative: bool,
    mirror: bool,
}

impl App {
    /// The press profile's colour engine, loading the profile list and default (FOGRA39) on first use.
    pub fn cms(&mut self) -> Option<Arc<Cms>> {
        if self.colour.cms.is_none() {
            let list = self.colour.profiles.get_or_insert_with(curvexa_io::press::find_cmyk_profiles);
            let pick = self.colour.profile.or_else(|| list.iter().position(|(n, _)| n.contains("FOGRA39")).or((!list.is_empty()).then_some(0)))?;
            self.colour.profile = Some(pick);
            let path = list.get(pick)?.1.clone();
            match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| Cms::new(&b, self.colour.intent)) {
                Ok(c) => self.colour.cms = Some(Arc::new(c)),
                Err(e) => self.status = format!("Colour profile {}: {e}", path.display()),
            }
        }
        self.colour.cms.clone()
    }

    /// The page the canvas draws, as the view mode shows it (cached while unchanged).
    pub fn shown_page(&mut self) -> Page {
        let page = crate::view_ui::display_page(&curvexa_core::library::composed(&self.engine.doc, self.page), self.view.display);
        let (mode, alarm) = (self.colour.mode, self.colour.gamut_alarm);
        if mode == ViewMode::Normal || mode == ViewMode::Overprint {
            return page;
        }
        if let Some((src, m, a, out)) = &self.colour.cache {
            if *src == page && *m == mode && *a == alarm {
                return out.clone();
            }
        }
        let cms = self.cms();
        let out = match (mode, cms.as_deref()) {
            (ViewMode::Proof, Some(c)) => proof_page(&page, c, alarm.then_some(Color::Rgb { r: 0.0, g: 1.0, b: 0.25 })),
            (ViewMode::Plate(p), c) => plate_page(&page, p, c),
            _ => page.clone(),
        };
        self.colour.cache = Some((page, mode, alarm, out.clone()));
        out
    }

    /// View menu: proof, gamut alarm, overprint preview, plates, profile.
    pub fn view_menu_prepress(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        let mut mode = self.colour.mode;
        ui.radio_value(&mut mode, ViewMode::Normal, "Enhanced (screen colours)");
        ui.radio_value(&mut mode, ViewMode::Proof, "Proof Colours (press profile)");
        ui.radio_value(&mut mode, ViewMode::Overprint, "Simulate Overprints");
        ui.menu_button("Plate", |ui| {
            for p in plates(&self.engine.doc) {
                ui.radio_value(&mut mode, ViewMode::Plate(p), p.name(&self.engine.doc));
            }
        });
        ui.checkbox(&mut self.colour.gamut_alarm, "Gamut alarm (with Proof Colours)");
        ui.menu_button("Press Profile", |ui| {
            let list = self.colour.profiles.get_or_insert_with(curvexa_io::press::find_cmyk_profiles).clone();
            if list.is_empty() {
                ui.label("No CMYK profiles found on this computer");
            }
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for (i, (name, path)) in list.iter().enumerate() {
                    if ui.radio(self.colour.profile == Some(i), name).on_hover_text(path.display().to_string()).clicked() {
                        (self.colour.profile, self.colour.cms, self.colour.cache) = (Some(i), None, None);
                    }
                }
            });
            ui.separator();
            for (intent, name) in INTENTS {
                if ui.radio(self.colour.intent == intent, name).clicked() {
                    (self.colour.intent, self.colour.cms, self.colour.cache) = (intent, None, None);
                }
            }
        });
        if mode != self.colour.mode {
            self.colour.mode = mode;
            if mode != ViewMode::Normal && self.cms().is_none() && matches!(mode, ViewMode::Proof) {
                self.status = "No press profile: proof colours need a CMYK ICC profile".into();
            }
        }
    }

    /// Converts the RGB colours of the selection (or, with nothing selected, the
    /// document) to the press profile's CMYK.
    /// Spot colours (PANTONE and other inks) of the selection, or the whole document, to their CMYK stand-ins.
    pub fn spot_to_process(&mut self) {
        let doc = &self.engine.doc;
        let ids = self.sel.clone();
        let found = std::cell::RefCell::new(Vec::<Color>::new());
        for s in doc.shapes().filter(|s| ids.is_empty() || ids.contains(&s.id)) {
            curvexa_core::map_shape_colors(s, |c| {
                if matches!(c, Color::Spot { .. }) && !found.borrow().contains(&c) {
                    found.borrow_mut().push(c);
                }
                None
            });
        }
        let table: Vec<(Color, Color)> = found.into_inner().into_iter().map(|c| (c, process(c))).collect();
        let n = table.len();
        self.apply(Command::MapColors { ids, table });
        self.status = format!("{n} spot colour(s) converted to process CMYK");
    }

    pub fn convert_to_cmyk(&mut self) {
        let Some(cms) = self.cms() else {
            self.status = "No press profile to convert with".into();
            return;
        };
        let doc = &self.engine.doc;
        let ids = self.sel.clone();
        let found = std::cell::RefCell::new(Vec::<Color>::new());
        for s in doc.shapes().filter(|s| ids.is_empty() || ids.contains(&s.id)) {
            curvexa_core::map_shape_colors(s, |c| {
                if matches!(c, Color::Rgb { .. }) && !found.borrow().contains(&c) {
                    found.borrow_mut().push(c);
                }
                None
            });
        }
        let table: Vec<(Color, Color)> = found.into_inner().into_iter().map(|c| (c, cms.to_press(c))).collect();
        let n = table.len();
        self.apply(Command::MapColors { ids, table });
        self.status = format!("{n} RGB colour(s) converted to CMYK for the press profile (bitmaps keep their RGB)");
    }

    /// File menu: the prepress outputs.
    pub fn file_menu_prepress(&mut self, ui: &mut egui::Ui) {
        if ui.button("Export Separations...").on_hover_text("One greyscale image per printing plate").clicked() {
            self.dialogs.seps = Some(SepsForm { dpi: 300.0, negative: false, mirror: false });
        }
        if ui.button("Impose...").on_hover_text("N-up, step and repeat, booklet").clicked() {
            self.dialogs.impose = Some(ImposeForm { kind: 0, cols: 2, rows: 2, sheet: PAGE_SIZES.iter().position(|s| s.0 == "A3").unwrap_or(0), gap: 5.0, marks: true });
        }
        if ui.button("Print Merge...").on_hover_text("One copy per record of a CSV file; «Field» or {{Field}} in text").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("CSV data", &["csv", "txt", "tsv"]).pick_file() {
                match std::fs::read_to_string(&p) {
                    Ok(t) => self.dialogs.merge = Some((p, curvexa_core::merge::parse_csv(&t))),
                    Err(e) => self.status = format!("Could not read {}: {e}", p.display()),
                }
            }
        }
        if ui.button("Export PostScript...").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("PostScript", &["ps"]).set_file_name(format!("{}.ps", self.title_stem())).save_file() {
                let ps = curvexa_io::ps::to_ps(&self.engine.doc, &self.title_stem());
                self.status = std::fs::write(&p, ps).map_or_else(|e| format!("Export failed: {e}"), |_| format!("Exported {} (no transparency in PostScript)", p.display()));
            }
        }
        if ui.button("Collect for Output...").on_hover_text("Drawing, press PDF, profile, fonts and bitmaps in one folder").clicked() {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                let name = self.title_stem();
                let mut o = curvexa_io::press::PressOptions { bleed: self.engine.doc.bleed, marks: true, overprint_black: true, title: name.clone(), ..Default::default() };
                if let Some(path) = self.colour.profiles.as_ref().and_then(|l| self.colour.profile.and_then(|i| l.get(i))).map(|p| p.1.clone()) {
                    o.pdfx = curvexa_io::press::PdfX::from_profile(&path).ok();
                }
                let dir = dir.join(format!("{name} output"));
                self.status = match curvexa_io::collect::collect(&self.engine.doc, &dir, &name, &o) {
                    Ok(_) => format!("Collected into {}", dir.display()),
                    Err(e) => format!("Collect failed: {e}"),
                };
            }
        }
        ui.separator();
        if ui.button("Print Preview").on_hover_text("Opens the press PDF in your PDF viewer").clicked() {
            self.print(false);
        }
        if ui.button(&*crate::ui_style::keys("Print...        Ctrl+P")).on_hover_text("Prints through your PDF viewer").clicked() {
            self.print(true);
        }
    }

    pub fn title_stem(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".into(), |s| s.to_string_lossy().into_owned())
    }

    /// Writes the document as PDF to a temporary file and hands it to the system to
    /// print (or to show, for a preview).
    // Limitation: printing goes through the system's PDF handler (no printer list, copies or tiling here).
    pub fn print(&mut self, really: bool) {
        let pdf = curvexa_io::to_pdf(&self.engine.doc);
        let mut path = std::env::temp_dir().join(format!("{} (Curvexa print).pdf", self.title_stem()));
        let mut r = std::fs::write(&path, &pdf);
        // Some viewers keep the last one locked while it is open: then under another name.
        for n in 2..20 {
            if r.is_ok() {
                break;
            }
            path = std::env::temp_dir().join(format!("{} (Curvexa print {n}).pdf", self.title_stem()));
            r = std::fs::write(&path, &pdf);
        }
        if let Err(e) = r {
            self.status = format!("Could not write {}: {e}", path.display());
            return;
        }
        let p = path.display().to_string();
        if curvexa_core::dirs::fenced() {
            return;
        }
        let r = if cfg!(windows) {
            // Not every viewer prints on command (Edge does not): then it opens, to print from there.
            let file = p.replace('\'', "''");
            let cmd = if really { format!("try {{ Start-Process -FilePath '{file}' -Verb Print -ErrorAction Stop }} catch {{ Start-Process -FilePath '{file}' }}") } else { format!("Start-Process -FilePath '{file}'") };
            std::process::Command::new("powershell").args(["-NoProfile", "-Command", &cmd]).spawn()
        } else {
            // The viewer has the print dialog: printer, copies, paper.
            std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(&p).spawn()
        };
        self.status = match r {
            Ok(_) if really && cfg!(windows) => "Printing through your PDF viewer: if it opens the drawing, print it from there".into(),
            Ok(_) if really => "Opened in your PDF viewer: print it from there".into(),
            Ok(_) => format!("Opened {p}"),
            Err(e) => format!("Could not open the PDF viewer: {e}"),
        };
    }

    /// The open prepress dialogs.
    pub fn prepress_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(mut f) = self.dialogs.seps.take() {
            let (mut open, mut go) = (true, false);
            crate::ui_style::window("Export Separations").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Resolution");
                    ui.add(DragValue::new(&mut f.dpi).range(36.0..=2400.0).suffix(" dpi"));
                });
                ui.checkbox(&mut f.negative, "Negative");
                ui.checkbox(&mut f.mirror, "Emulsion down (mirrored)");
                let names: Vec<String> = plates(&self.engine.doc).iter().map(|p| p.name(&self.engine.doc)).collect();
                ui.label(format!("Plates: {}", names.join(", ")));
                go = ui.button("Choose folder and export").clicked();
            });
            if go {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let cms = self.cms();
                    let doc = self.engine.doc.clone();
                    let mut n = 0;
                    for (pi, page) in doc.pages.iter().enumerate() {
                        for plate in plates(&doc) {
                            let mut d = doc.clone();
                            d.pages = vec![plate_page(page, plate, cms.as_deref())];
                            if let Ok(mut pm) = curvexa_render::render_page(&d, 0, f.dpi) {
                                curvexa_render::film(&mut pm, f.negative, f.mirror);
                                if pm.save_png(dir.join(format!("{} p{} {}.png", self.title_stem(), pi + 1, plate.name(&doc)))).is_ok() {
                                    n += 1;
                                }
                            }
                        }
                    }
                    self.status = format!("{n} plate image(s) written to {}", dir.display());
                    open = false;
                }
            }
            if open {
                self.dialogs.seps = Some(f);
            }
        }
        if let Some(mut f) = self.dialogs.impose.take() {
            use curvexa_core::impose::{Imposition, Layout, impose};
            let (mut open, mut go) = (true, false);
            crate::ui_style::window("Impose").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (i, name) in ["N-up", "Step and repeat", "Booklet (saddle stitch)"].iter().enumerate() {
                        ui.radio_value(&mut f.kind, i, *name);
                    }
                });
                if f.kind < 2 {
                    ui.horizontal(|ui| {
                        ui.label("Columns");
                        ui.add(DragValue::new(&mut f.cols).range(1..=20));
                        ui.label("Rows");
                        ui.add(DragValue::new(&mut f.rows).range(1..=20));
                        ui.label("Gap");
                        ui.add(DragValue::new(&mut f.gap).range(0.0..=100.0).suffix(" mm"));
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Sheet");
                    let shown = PAGE_SIZES.get(f.sheet).map_or("Fit the pages".to_string(), |s| s.0.to_string());
                    ComboBox::from_id_salt("impose_sheet").selected_text(shown).height(400.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut f.sheet, usize::MAX, "Fit the pages");
                        for (i, s) in PAGE_SIZES.iter().enumerate() {
                            ui.selectable_value(&mut f.sheet, i, s.0);
                        }
                    });
                });
                ui.checkbox(&mut f.marks, "Crop marks");
                go = ui.button("Export PDF...").clicked();
            });
            if go {
                let layout = match f.kind {
                    0 => Layout::NUp { cols: f.cols, rows: f.rows },
                    1 => Layout::StepRepeat { cols: f.cols, rows: f.rows },
                    _ => Layout::Booklet,
                };
                // The sheet runs landscape when the cells are wider than tall.
                let sheet = PAGE_SIZES.get(f.sheet).map(|s| {
                    let p = &self.engine.doc.pages[0];
                    let (cols, rows) = if f.kind == 2 { (2.0, 1.0) } else { (f.cols as f64, f.rows as f64) };
                    let wide = cols * p.width > rows * p.height;
                    let (a, b) = (s.1.min(s.2) * MM, s.1.max(s.2) * MM);
                    if wide { (b, a) } else { (a, b) }
                });
                let sheets = impose(&self.engine.doc, &Imposition { layout, sheet, gap: f.gap * MM, marks: f.marks });
                if let Some(p) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).set_file_name(format!("{} imposed.pdf", self.title_stem())).save_file() {
                    self.status = std::fs::write(&p, curvexa_io::to_pdf(&sheets)).map_or_else(|e| format!("Export failed: {e}"), |_| format!("{} sheet side(s) written to {}", sheets.pages.len(), p.display()));
                    open = false;
                }
            }
            if open {
                self.dialogs.impose = Some(f);
            }
        }
        if let Some((path, rows)) = self.dialogs.merge.take() {
            let (mut open, mut go) = (true, false);
            let wanted = curvexa_core::merge::placeholders(&self.engine.doc);
            crate::ui_style::window("Print Merge").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.label(format!("{}: {} record(s)", path.display(), rows.len().saturating_sub(1)));
                let head = rows.first().cloned().unwrap_or_default();
                ui.label(format!("Fields in the file: {}", head.join(", ")));
                let missing: Vec<&String> = wanted.iter().filter(|w| *w != "#" && !head.iter().any(|h| h.trim() == w.as_str())).collect();
                if wanted.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(200, 130, 0), "The drawing has no «Field» or {{Field}} placeholders in its text.");
                } else if !missing.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(200, 30, 30), format!("Not in the file: {}", missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
                }
                go = ui.button("Merge and export PDF...").clicked();
            });
            if go {
                match curvexa_core::merge::merge(&self.engine.doc, &rows) {
                    Err(e) => self.status = e,
                    Ok(m) => {
                        if let Some(p) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).set_file_name(format!("{} merged.pdf", self.title_stem())).save_file() {
                            self.status = std::fs::write(&p, curvexa_io::to_pdf(&m)).map_or_else(|e| format!("Export failed: {e}"), |_| format!("{} page(s) written to {}", m.pages.len(), p.display()));
                            open = false;
                        }
                    }
                }
            }
            if open {
                self.dialogs.merge = Some((path, rows));
            }
        }
    }
}

/// A spot colour's process stand-in at its tint; other colours unchanged.
pub fn process(c: Color) -> Color {
    match c {
        Color::Spot { tint, c, m, y, k, .. } => Color::cmyk(c * tint, m * tint, y * tint, k * tint),
        other => other,
    }
}

#[cfg(test)]
mod spot_tests {
    #[test]
    fn spot_becomes_its_tinted_stand_in() {
        let s = curvexa_core::Color::Spot { ink: 3, tint: 0.5, c: 0.0, m: 1.0, y: 0.8, k: 0.2 };
        assert_eq!(super::process(s), curvexa_core::Color::cmyk(0.0, 0.5, 0.4, 0.1));
    }
}
