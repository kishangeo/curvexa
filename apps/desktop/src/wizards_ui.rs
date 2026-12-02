//! Tools > Calendar Wizard, Colour Chart Creator, File Converter and Project Timer (CorelDRAW's
//! GMS macros and Project Timer extension). The timer log is kept in
//! %APPDATA%\Curvexa\project_timer.json.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use curvexa_core::wizards;
use curvexa_core::Command;
use eframe::egui::{self, DragValue};
use kurbo::Rect;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Calendar Wizard: year, month (0 = the whole year), one month per page, Monday first, cell lines.
pub type CalendarOpts = (i32, u32, bool, bool, bool);

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub project: String,
    pub task: String,
    /// Local wall-clock start, "YYYY-MM-DD HH:MM".
    pub start: String,
    pub secs: u64,
}

#[derive(Default)]
pub struct Timer {
    pub open: bool,
    project: String,
    task: String,
    /// Running since, with its local start time.
    running: Option<(Instant, String)>,
    last_input: Option<Instant>,
    log: Option<Vec<Entry>>,
    /// Pause after this many idle minutes (0 = never).
    idle_min: u32,
}

/// Formats the File Converter writes.
const CONVERT_TO: [&str; 7] = ["pdf", "svg", "png", "eps", "cdr", "cmx", "cvx"];

/// Converts every readable drawing in `src` into `dst` as `ext`; a one-line report.
// Limitation: runs on the UI thread; a folder of large files freezes the window until done.
pub fn convert_folder(src: &std::path::Path, dst: &std::path::Path, ext: &str, dpi: f64) -> String {
    let Ok(dir) = std::fs::read_dir(src) else { return format!("Cannot read {}", src.display()) };
    let (mut done, mut failed) = (0, vec![]);
    for p in dir.flatten().map(|e| e.path()) {
        let Some(e) = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()) else { continue };
        if !curvexa_io::LOADABLE.contains(&e.as_str()) {
            continue;
        }
        let out = dst.join(p.file_stem().unwrap_or_default()).with_extension(ext);
        let r = curvexa_io::load(&p).and_then(|(doc, _)| {
            let bytes = match ext {
                "pdf" => curvexa_io::to_pdf(&doc),
                "svg" => curvexa_io::to_svg(&doc, 0)?.into_bytes(),
                "eps" => curvexa_io::ps::to_eps(&doc, 0, "Curvexa")?.into_bytes(),
                "cdr" => curvexa_io::cdr_write::export(&doc, curvexa_io::cdr_write::DEFAULT_VERSION).0,
                "cmx" => curvexa_io::cmx_write::export(&doc).0,
                "png" => curvexa_render::render_page(&doc, 0, dpi)?.encode_png().map_err(|e| e.to_string())?,
                _ => curvexa_io::save_cvx(&doc),
            };
            std::fs::write(&out, bytes).map_err(|e| e.to_string())
        });
        match r {
            Ok(()) => done += 1,
            Err(e) => failed.push(format!("{}: {e}", p.file_name().unwrap_or_default().to_string_lossy())),
        }
    }
    match failed.first() {
        None => format!("File Converter: {done} converted into {}", dst.display()),
        Some(f) => format!("File Converter: {done} converted, {} failed (first: {f})", failed.len()),
    }
}

/// Time without input after which a running timer pauses itself.
const DEFAULT_IDLE_MIN: u32 = 5;

fn log_file() -> Option<PathBuf> {
    Some(curvexa_core::dirs::config()?.join("project_timer.json"))
}

fn local_now() -> String {
    #[cfg(windows)]
    {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    }
    #[cfg(not(windows))]
    {
        let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        format!("{} UTC (s since 1970)", s)
    }
}

pub fn hms(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// Totals per project, largest first.
pub fn totals(log: &[Entry]) -> Vec<(String, u64)> {
    let mut t: Vec<(String, u64)> = vec![];
    for e in log {
        match t.iter_mut().find(|(p, _)| *p == e.project) {
            Some((_, s)) => *s += e.secs,
            None => t.push((e.project.clone(), e.secs)),
        }
    }
    t.sort_by(|a, b| b.1.cmp(&a.1));
    t
}

pub fn csv(log: &[Entry]) -> String {
    let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut out = String::from("Project,Task,Start,Duration,Seconds\n");
    for e in log {
        out += &format!("{},{},{},{},{}\n", q(&e.project), q(&e.task), e.start, hms(e.secs), e.secs);
    }
    out
}

impl Timer {
    fn log(&mut self) -> &mut Vec<Entry> {
        self.log.get_or_insert_with(|| log_file().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
    }

    fn save(&mut self) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(self.log()).map_err(|e| e.to_string())?;
        let p = log_file().ok_or("no settings folder")?;
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(p, json).map_err(|e| e.to_string())
    }

    /// Ends a running stretch at `until` and logs it.
    fn stop(&mut self, until: Instant) -> Result<(), String> {
        let Some((since, start)) = self.running.take() else { return Ok(()) };
        let secs = until.saturating_duration_since(since).as_secs();
        let e = Entry { project: self.project.clone(), task: self.task.clone(), start, secs };
        if secs > 0 {
            self.log().push(e);
            self.save()?;
        }
        Ok(())
    }

    fn running_secs(&self) -> u64 {
        self.running.as_ref().map_or(0, |(t, _)| t.elapsed().as_secs())
    }
}

impl App {
    pub fn wizards_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Calendar Wizard...").on_hover_text("A month or a whole year as editable objects").clicked() {
            #[cfg(windows)]
            let y = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wYear as i32;
            #[cfg(not(windows))]
            let y = 2026;
            self.extras.calendar = Some((y, 0, true, false, true));
        }
        if ui.button("Colour Chart Creator...").on_hover_text("A swatch chart of the current palette, each labelled with its values").clicked() {
            self.extras.chart = Some(6);
        }
        if ui.button("File Converter...").on_hover_text("Every drawing in a folder saved in one format").clicked() {
            self.extras.converter = Some((None, None, 0, 300.0));
        }
        if ui.button("Project Timer...").on_hover_text("Logs the time spent on each project; pauses when you stop working").clicked() {
            self.extras.timer.open = true;
            if self.extras.timer.project.is_empty() {
                self.extras.timer.project = self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".into(), |s| s.to_string_lossy().into_owned());
            }
            if self.extras.timer.idle_min == 0 && self.extras.timer.log.is_none() {
                self.extras.timer.idle_min = DEFAULT_IDLE_MIN;
            }
        }
    }

    pub fn wizards_windows(&mut self, ctx: &egui::Context) {
        self.calendar_window(ctx);
        self.chart_window(ctx);
        self.converter_window(ctx);
        self.timer_tick(ctx);
        self.timer_window(ctx);
    }

    fn calendar_window(&mut self, ctx: &egui::Context) {
        let Some((mut year, mut month, mut per_page, mut monday, mut grid)) = self.extras.calendar.take() else { return };
        let (mut open, mut make) = (true, false);
        crate::ui_style::window("Calendar Wizard").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            egui::Grid::new("cal").show(ui, |ui| {
                ui.label("Year");
                ui.add(DragValue::new(&mut year).range(1583..=9999));
                ui.end_row();
                ui.label("Month");
                egui::ComboBox::from_id_salt("calmonth").selected_text(if month == 0 { "Whole year" } else { wizards::MONTHS[month as usize - 1] }).show_ui(ui, |ui| {
                    ui.selectable_value(&mut month, 0, "Whole year");
                    for (i, m) in wizards::MONTHS.iter().enumerate() {
                        ui.selectable_value(&mut month, i as u32 + 1, *m);
                    }
                });
                ui.end_row();
            });
            if month == 0 {
                ui.checkbox(&mut per_page, "One month per page (pages are added as needed)");
            }
            ui.checkbox(&mut monday, "Weeks start on Monday");
            if month != 0 || per_page {
                ui.checkbox(&mut grid, "Cell lines");
            }
            ui.weak("Fills the current page inside a 15 mm margin. Weekends are red.");
            make = ui.button("Create").clicked();
        });
        if make {
            let font = self.font.clone();
            let page_area = |w: f64, h: f64| Rect::new(15.0 * MM, 15.0 * MM, w - 15.0 * MM, h - 15.0 * MM);
            let pg = &self.engine.doc.pages[self.page];
            let (w, h) = (pg.width, pg.height);
            let mut cmds = vec![];
            if month == 0 && per_page {
                let pages = self.engine.doc.pages.len();
                // January on this page, the other months on new pages at the end.
                for m in 1..=12u32 {
                    let page = if m == 1 { self.page } else { pages + m as usize - 2 };
                    if m > 1 {
                        cmds.push(Command::AddPage { width: w, height: h });
                    }
                    cmds.push(Command::AddShape { page, layer: 0, shape: wizards::month(year, m, page_area(w, h), &font, monday, grid) });
                }
            } else if month == 0 {
                cmds.push(Command::AddShape { page: self.page, layer: self.layer, shape: wizards::year(year, page_area(w, h), &font, monday, if w > h { 4 } else { 3 }) });
            } else {
                cmds.push(Command::AddShape { page: self.page, layer: self.layer, shape: wizards::month(year, month, page_area(w, h), &font, monday, grid) });
            }
            self.apply(Command::Batch(cmds));
        } else if open {
            self.extras.calendar = Some((year, month, per_page, monday, grid));
        }
    }

    fn chart_window(&mut self, ctx: &egui::Context) {
        let Some(mut cols) = self.extras.chart.take() else { return };
        let (mut open, mut make) = (true, false);
        let colours = self.palette_colours();
        crate::ui_style::window("Colour Chart Creator").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label(format!("{} colours from the current palette", colours.len()));
            ui.horizontal(|ui| {
                ui.label("Swatches across");
                ui.add(DragValue::new(&mut cols).range(1..=20));
            });
            ui.weak("Long palettes run past the page bottom; add pages and move rows as needed.");
            make = ui.button("Create").clicked();
        });
        if make {
            let pg = &self.engine.doc.pages[self.page];
            let area = Rect::new(15.0 * MM, 15.0 * MM, pg.width - 15.0 * MM, pg.height - 15.0 * MM);
            let shape = wizards::colour_chart(&colours, area, cols, &self.font);
            self.apply(Command::AddShape { page: self.page, layer: self.layer, shape });
        } else if open {
            self.extras.chart = Some(cols);
        }
    }

    fn converter_window(&mut self, ctx: &egui::Context) {
        let Some((mut from, mut to, mut fmt, mut dpi)) = self.extras.converter.take() else { return };
        let (mut open, mut go) = (true, false);
        crate::ui_style::window("File Converter").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            let pick = |ui: &mut egui::Ui, label: &str, dir: &mut Option<PathBuf>| {
                ui.horizontal(|ui| {
                    if ui.button(label).clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            *dir = Some(d);
                        }
                    }
                    ui.label(dir.as_ref().map_or("(none)".into(), |d| d.display().to_string()));
                });
            };
            pick(ui, "Drawings in...", &mut from);
            pick(ui, "Save to...", &mut to);
            ui.horizontal(|ui| {
                for (i, f) in CONVERT_TO.iter().enumerate() {
                    ui.selectable_value(&mut fmt, i, f.to_uppercase());
                }
            });
            if CONVERT_TO[fmt] == "png" {
                ui.add(DragValue::new(&mut dpi).range(10.0..=1200.0).suffix(" dpi"));
            }
            ui.weak(format!("Reads {}. PNG, SVG and EPS take page 1.", curvexa_io::LOADABLE.join(", ")));
            go = ui.add_enabled(from.is_some() && to.is_some(), egui::Button::new("Convert")).clicked();
        });
        if go {
            let (Some(src), Some(dst)) = (&from, &to) else { return };
            self.status = convert_folder(src, dst, CONVERT_TO[fmt], dpi);
        }
        if open {
            self.extras.converter = Some((from, to, fmt, dpi));
        }
    }

    /// Notes input and pauses a running timer after the idle time.
    fn timer_tick(&mut self, ctx: &egui::Context) {
        let t = &mut self.extras.timer;
        let busy = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::PointerButton { .. } | egui::Event::Text(_) | egui::Event::MouseWheel { .. })) || i.pointer.is_moving());
        if busy {
            t.last_input = Some(Instant::now());
        }
        if t.running.is_some() {
            let idle = Duration::from_secs(t.idle_min as u64 * 60);
            if let Some(last) = t.last_input.filter(|l| t.idle_min > 0 && l.elapsed() > idle) {
                let r = t.stop(last);
                self.status = match r {
                    Ok(()) => format!("Project Timer paused: no activity for {} min", self.extras.timer.idle_min),
                    Err(e) => format!("Project Timer: {e}"),
                };
            }
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn timer_window(&mut self, ctx: &egui::Context) {
        if !self.extras.timer.open {
            return;
        }
        let mut open = true;
        let mut msg = None;
        crate::ui_style::window("Project Timer").open(&mut open).resizable(true).default_width(380.0).show(ctx, |ui| {
            let t = &mut self.extras.timer;
            egui::Grid::new("timer").show(ui, |ui| {
                ui.label("Project");
                ui.add_enabled(t.running.is_none(), egui::TextEdit::singleline(&mut t.project));
                ui.end_row();
                ui.label("Task");
                ui.add_enabled(t.running.is_none(), egui::TextEdit::singleline(&mut t.task).hint_text("Design, revisions, ..."));
                ui.end_row();
                ui.label("Pause when idle for");
                ui.add(DragValue::new(&mut t.idle_min).range(0..=120).suffix(" min"));
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ui.heading(hms(t.running_secs()));
                if t.running.is_none() {
                    if ui.button("Start").clicked() {
                        t.running = Some((Instant::now(), local_now()));
                        t.last_input = Some(Instant::now());
                    }
                } else if ui.button("Stop").clicked() {
                    if let Err(e) = t.stop(Instant::now()) {
                        msg = Some(e);
                    }
                }
            });
            ui.separator();
            let totals = totals(t.log());
            ui.label("Totals");
            for (p, s) in totals.iter().take(8) {
                ui.label(format!("{}  {p}", hms(*s)));
            }
            ui.separator();
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                egui::Grid::new("timerlog").striped(true).show(ui, |ui| {
                    for e in t.log().iter().rev().take(200) {
                        ui.label(&e.start);
                        ui.label(&e.project);
                        ui.label(&e.task);
                        ui.label(hms(e.secs));
                        ui.end_row();
                    }
                });
            });
            ui.horizontal(|ui| {
                if ui.button("Export CSV...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).set_file_name("project_time.csv").save_file() {
                        let text = csv(t.log());
                        msg = Some(std::fs::write(&p, text).map_or_else(|e| e.to_string(), |_| format!("Saved {}", p.display())));
                    }
                }
                if ui.button("Clear Project").on_hover_text("Removes this project's entries from the log").clicked() {
                    let p = t.project.clone();
                    t.log().retain(|e| e.project != p);
                    if let Err(e) = t.save() {
                        msg = Some(e);
                    }
                }
            });
        });
        if let Some(m) = msg {
            self.status = m;
        }
        if !open {
            // Closing the window keeps a running timer going; the menu brings it back.
            self.extras.timer.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converter_writes_each_drawing() {
        let base = std::env::temp_dir().join(format!("cvx_conv_{}", std::process::id()));
        let (src, dst) = (base.join("in"), base.join("out"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("a.cvx"), curvexa_core::sample().to_json()).unwrap();
        std::fs::write(src.join("notes.txt"), "not a drawing").unwrap();
        let r = convert_folder(&src, &dst, "svg", 96.0);
        assert!(r.contains("1 converted"), "{r}");
        assert!(std::fs::read_to_string(dst.join("a.svg")).unwrap().contains("<svg"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn timer_totals_and_csv() {
        let e = |p: &str, s| Entry { project: p.into(), task: "a \"b\"".into(), start: "2026-11-30 09:00".into(), secs: s };
        let log = vec![e("Poster", 60), e("Logo", 3700), e("Poster", 30)];
        assert_eq!(totals(&log), vec![("Logo".to_string(), 3700), ("Poster".to_string(), 90)]);
        assert_eq!(hms(3700), "1:01:40");
        assert!(csv(&log).contains("\"Logo\",\"a \"\"b\"\"\",2026-11-30 09:00,1:01:40,3700"));
    }
}
