//! File > Export for Print: bleed, printer marks, overprint of black, PDF/X-4
//! with a press profile, a preflight list whose entries select the objects, and
//! print styles (named sets of these settings, kept in %APPDATA%\Curvexa\print_styles.json).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use curvexa_core::Command;
use curvexa_io::press::{self, Issue, PdfX, PressOptions, Severity};
use eframe::egui::{self, Color32, ComboBox};
use crate::ui_style::DragValue;
use std::path::PathBuf;

/// The open Export for Print window.
pub struct PressDialog {
    marks: bool,
    overprint_black: bool,
    /// Trap width in points (0 = off).
    trap: f64,
    pdfx: bool,
    profiles: Vec<(String, PathBuf)>,
    profile: usize,
    issues: Vec<Issue>,
    /// Options changed since the last preflight.
    stale: bool,
    styles: Vec<PrintStyle>,
    style_name: String,
    /// A bookmark per page in the PDF.
    bookmarks: bool,
    /// Smaller files: bitmaps down to this resolution (0: kept), and JPEG quality (0: lossless).
    max_dpi: f64,
    jpeg: u8,
    /// Plain text as real text in embedded fonts (smaller files) instead of outlines.
    text_as_fonts: bool,
    /// Password protection (None: off).
    security: Option<curvexa_io::pdf_secure::Security>,
}

/// A saved set of Export for Print settings (the profile by name, as found on the machine).
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
pub struct PrintStyle {
    pub name: String,
    pub bleed_mm: f64,
    pub marks: bool,
    pub overprint_black: bool,
    pub trap: f64,
    pub pdfx: bool,
    pub profile: String,
}

fn styles_file() -> Option<PathBuf> {
    Some(curvexa_core::dirs::config()?.join("print_styles.json"))
}

fn load_styles() -> Vec<PrintStyle> {
    styles_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_styles(v: &[PrintStyle]) -> Result<(), String> {
    let p = styles_file().ok_or("no settings folder")?;
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(p, serde_json::to_string_pretty(v).unwrap()).map_err(|e| e.to_string())
}

impl PressDialog {
    pub fn new() -> PressDialog {
        let profiles = press::find_cmyk_profiles();
        // Coated FOGRA39 by default (the usual European sheet-fed condition), else the first.
        let profile = profiles.iter().position(|(n, _)| n.contains("FOGRA39")).unwrap_or(0);
        PressDialog { marks: true, overprint_black: true, trap: 0.0, pdfx: !profiles.is_empty(), profiles, profile, issues: vec![], stale: true, styles: load_styles(), style_name: String::new(), bookmarks: true, security: None, max_dpi: 0.0, jpeg: 0, text_as_fonts: false }
    }

    fn style(&self, name: String, bleed: f64) -> PrintStyle {
        PrintStyle { name, bleed_mm: bleed / MM, marks: self.marks, overprint_black: self.overprint_black, trap: self.trap, pdfx: self.pdfx, profile: self.profiles.get(self.profile).map(|p| p.0.clone()).unwrap_or_default() }
    }

    /// Takes on a style's settings; its bleed (points) for the document.
    fn use_style(&mut self, s: &PrintStyle) -> f64 {
        (self.marks, self.overprint_black, self.trap, self.pdfx) = (s.marks, s.overprint_black, s.trap, s.pdfx);
        if let Some(i) = self.profiles.iter().position(|p| p.0 == s.profile) {
            self.profile = i;
        }
        self.stale = true;
        s.bleed_mm * MM
    }
}

impl App {
    fn press_options(&self, d: &PressDialog) -> Result<PressOptions, String> {
        let title = self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".into(), |s| s.to_string_lossy().into_owned());
        let pdfx = match (d.pdfx, d.profiles.get(d.profile)) {
            (true, Some((_, path))) => Some(PdfX::from_profile(path)?),
            (true, None) => return Err("No CMYK output profile found on this computer".into()),
            (false, _) => None,
        };
        Ok(PressOptions { bleed: self.engine.doc.bleed, marks: d.marks, slug: 0.0, overprint_black: d.overprint_black, pdfx, title, trap: d.trap, max_dpi: d.max_dpi, jpeg_quality: d.jpeg, text_as_fonts: d.text_as_fonts })
    }

    pub fn press_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.press.take() else { return };
        if d.stale {
            // Preflight without reading the profile file each time: only whether PDF/X is on matters.
            let mut o = self.press_options(&d).unwrap_or_default();
            o.bleed = self.engine.doc.bleed;
            d.issues = press::preflight(&self.engine.doc, &o);
            d.stale = false;
        }
        let mut open = true;
        let (mut export, mut pick) = (false, None);
        crate::ui_style::window("Export for Print").collapsible(false).resizable(true).default_width(460.0).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Print style");
                let mut chosen = None;
                ComboBox::from_id_salt("print_style").selected_text("Choose...").show_ui(ui, |ui| {
                    for s in &d.styles {
                        if ui.selectable_label(false, &s.name).clicked() {
                            chosen = Some(s.clone());
                        }
                    }
                });
                if let Some(s) = chosen {
                    let bleed = d.use_style(&s);
                    if bleed != self.engine.doc.bleed {
                        self.apply(Command::SetBleed { bleed });
                    }
                    d.style_name = s.name;
                }
                ui.add(egui::TextEdit::singleline(&mut d.style_name).desired_width(110.0).hint_text("name"));
                let name = d.style_name.trim().to_string();
                if ui.add_enabled(!name.is_empty(), egui::Button::new("Save")).on_hover_text("Keep these settings under this name (replaces a style of the same name)").clicked() {
                    let s = d.style(name.clone(), self.engine.doc.bleed);
                    d.styles.retain(|x| x.name != name);
                    d.styles.push(s);
                    if let Err(e) = save_styles(&d.styles) {
                        self.status = e;
                    }
                }
                if ui.add_enabled(d.styles.iter().any(|x| x.name == name), egui::Button::new("Delete")).clicked() {
                    d.styles.retain(|x| x.name != name);
                    if let Err(e) = save_styles(&d.styles) {
                        self.status = e;
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Bleed");
                let mut mm = self.engine.doc.bleed / MM;
                if ui.add(DragValue::new(&mut mm).range(0.0..=50.0).speed(0.1).suffix(" mm")).on_hover_text("How far artwork may run past the page edge and still print (3 mm is usual)").changed() {
                    self.apply(Command::SetBleed { bleed: mm * MM });
                    d.stale = true;
                }
            });
            d.stale |= ui.checkbox(&mut d.marks, "Printer marks (crop, registration, colour bar, file info)").changed();
            d.stale |= ui.checkbox(&mut d.overprint_black, "Overprint solid black").on_hover_text("Black text and lines print over other colours, so no white gaps show if plates shift").changed();
            ui.horizontal(|ui| {
                ui.label("Trapping");
                d.stale |= ui.add(DragValue::new(&mut d.trap).range(0.0..=2.0).speed(0.01).suffix(" pt")).on_hover_text("Where inks meet, the lighter spreads under the darker by this much (0 = off; 0.25 pt is usual)").changed();
            });
            ui.horizontal(|ui| {
                d.stale |= ui.checkbox(&mut d.pdfx, "PDF/X-4 for").changed();
                let shown = d.profiles.get(d.profile).map_or("no CMYK profile found".to_string(), |p| p.0.clone());
                ui.add_enabled_ui(d.pdfx, |ui| {
                    ComboBox::from_id_salt("press_profile").selected_text(shown).width(260.0).height(400.0).show_ui(ui, |ui| {
                        for (i, (name, path)) in d.profiles.iter().enumerate() {
                            if ui.selectable_label(i == d.profile, name).on_hover_text(path.display().to_string()).clicked() {
                                d.profile = i;
                            }
                        }
                    });
                });
            });
            ui.horizontal(|ui| {
                ui.label("Bitmaps: at most");
                ui.add(DragValue::new(&mut d.max_dpi).range(0.0..=2400.0).speed(5.0).suffix(" dpi")).on_hover_text("Finer bitmaps are resampled down (0: kept as they are). 300 is usual for print, 150 for screen");
                ui.label("JPEG quality");
                ui.add(DragValue::new(&mut d.jpeg).range(0..=100)).on_hover_text("Stores bitmaps as JPEG for much smaller files (0: lossless)");
            });
            ui.checkbox(&mut d.text_as_fonts, "Text as fonts (embedded subsets)").on_hover_text("Plain text goes in as real text in its own font, embedding only the letters used: smaller files, sharp at every zoom. Text with outlines or effects stays as curves (always searchable)");
            ui.checkbox(&mut d.bookmarks, "Bookmarks for pages").on_hover_text("Each page listed by name in the reader's bookmarks panel");
            let mut protect = d.security.is_some();
            if ui.checkbox(&mut protect, "Password protect").on_hover_text("AES-256 encryption (not allowed in PDF/X, which is turned off)").changed() {
                d.security = protect.then(|| curvexa_io::pdf_secure::Security { print: true, ..Default::default() });
                if protect {
                    d.pdfx = false;
                }
                d.stale = true;
            }
            if let Some(s) = &mut d.security {
                egui::Grid::new("pdf_security").show(ui, |ui| {
                    ui.label("    Password to open");
                    ui.add(egui::TextEdit::singleline(&mut s.user).password(true)).on_hover_text("Empty: opens without one, but the limits below still hold");
                    ui.end_row();
                    ui.label("    Password for changes");
                    ui.add(egui::TextEdit::singleline(&mut s.owner).password(true)).on_hover_text("Lifts the limits below. Empty: a random one nobody knows");
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    ui.label("    Allow");
                    ui.checkbox(&mut s.print, "printing");
                    ui.checkbox(&mut s.copy, "copying");
                    ui.checkbox(&mut s.modify, "changes");
                });
                if d.pdfx {
                    d.pdfx = false;
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Preflight");
                if ui.small_button("Check again").clicked() {
                    d.stale = true;
                }
            });
            if d.issues.is_empty() {
                ui.colored_label(Color32::from_rgb(30, 140, 60), "No problems found.");
            }
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for (k, issue) in d.issues.iter().enumerate() {
                    let (mark, colour) = match issue.severity {
                        Severity::Error => ("✖", Color32::from_rgb(200, 30, 30)),
                        Severity::Warning => ("⚠", Color32::from_rgb(200, 130, 0)),
                        Severity::Info => ("ℹ", Color32::GRAY),
                    };
                    let text = format!("{mark}  p.{}  {}", issue.page + 1, issue.message);
                    let r = ui.add(egui::Label::new(egui::RichText::new(text).color(colour)).sense(egui::Sense::click()));
                    if !issue.ids.is_empty() && r.on_hover_text("Click to select these objects").clicked() {
                        pick = Some(k);
                    }
                }
            });
            ui.separator();
            let errors = d.issues.iter().filter(|i| i.severity == Severity::Error).count();
            ui.horizontal(|ui| {
                export = ui.button(if errors > 0 { "Export anyway..." } else { "Export PDF..." }).clicked();
                if errors > 0 {
                    ui.colored_label(Color32::from_rgb(200, 30, 30), format!("{errors} error(s)"));
                }
            });
        });
        if let Some(k) = pick {
            let issue = &d.issues[k];
            (self.page, self.sel) = (issue.page, issue.ids.clone());
        }
        if export {
            match self.press_options(&d) {
                Err(e) => self.status = e,
                Ok(o) => {
                    let name = format!("{}.pdf", o.title);
                    if let Some(p) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).set_file_name(name).save_file() {
                        let doc = &self.engine.doc;
                        let titles: Vec<String> = if d.bookmarks { doc.pages.iter().enumerate().map(|(i, pg)| if pg.name.is_empty() { format!("Page {}", i + 1) } else { pg.name.clone() }).collect() } else { vec![] };
                        let bytes = curvexa_io::to_pdf_with(doc, &o);
                        let bytes = if titles.is_empty() && d.security.is_none() { Ok(bytes) } else { curvexa_io::pdf_secure::finish(&bytes, &titles, d.security.as_ref()) };
                        self.status = match bytes.and_then(|b| std::fs::write(&p, b).map_err(|e| e.to_string())) {
                            Ok(()) => format!("Exported {}{}", p.display(), if o.pdfx.is_some() { " (PDF/X-4)" } else { "" }),
                            Err(e) => format!("Export failed: {e}"),
                        };
                    }
                }
            }
        }
        if open {
            self.press = Some(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_style_round_trip() {
        let mut d = PressDialog::new();
        (d.marks, d.overprint_black, d.trap, d.pdfx) = (false, true, 0.25, false);
        let s = d.style("Digital".into(), 3.0 * MM);
        let back: PrintStyle = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let mut e = PressDialog::new();
        let bleed = e.use_style(&back);
        assert!((bleed - 3.0 * MM).abs() < 1e-9);
        assert_eq!((e.marks, e.trap, e.pdfx), (false, 0.25, false));
    }
}
