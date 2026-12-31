//! Tools > Calendar Wizard, Colour Chart Creator, File Converter and Project Timer (CorelDRAW's
//! GMS macros and Project Timer extension). The timer log is kept in
//! %APPDATA%\Curvexa\project_timer.json.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use curvexa_core::wizards;
use curvexa_core::{Command, Document};
use curvexa_io::PICTURES;
use eframe::egui::{self};
use crate::ui_style::DragValue;
use kurbo::Rect;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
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
const CONVERT_TO: [&str; 10] = ["pdf", "jpg", "png", "tif", "svg", "eps", "dxf", "cdr", "cmx", "cvx"];

/// Tools > File Converter: what to convert, and how.
#[derive(Clone, Default)]
pub struct Converter {
    from: Option<PathBuf>,
    to: Option<PathBuf>,
    /// Place in `CONVERT_TO`.
    format: usize,
    dpi: f64,
    /// Folders inside the folder too.
    inside: bool,
    /// Each page in a file of its own, also in formats that hold several.
    split: bool,
    /// Files already there make way; else the new ones get a number.
    replace: bool,
    /// What the last run did.
    report: Option<Report>,
}

#[derive(Clone, Default)]
struct Report {
    read: usize,
    written: usize,
    stopped: bool,
    failed: Vec<String>,
}

/// A folder being converted on a worker thread.
pub struct Converting {
    news: Receiver<News>,
    stop: Arc<AtomicBool>,
    /// Which file of how many, and its name.
    at: (usize, usize, String),
}

enum News {
    At(usize, usize, String),
    Done(Report),
}

impl Converter {
    pub fn new() -> Converter {
        Converter { dpi: 300.0, ..Default::default() }
    }

    pub fn between(from: PathBuf, to: PathBuf) -> Converter {
        Converter { from: Some(from), to: Some(to), ..Converter::new() }
    }

    /// The files to convert, in order of their names.
    fn files(&self, src: &Path, dst: &Path) -> Vec<PathBuf> {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let (top, out) = (real(src), real(dst));
        let (mut folders, mut files) = (vec![top.clone()], vec![]);
        while let Some(f) = folders.pop() {
            for e in std::fs::read_dir(&f).into_iter().flatten().flatten() {
                let (p, kind) = (e.path(), e.file_type());
                if kind.is_ok_and(|k| k.is_dir()) {
                    // (What an earlier run wrote is not converted again.)
                    if self.inside && p != out {
                        folders.push(p);
                    }
                } else if p.extension().is_some_and(|e| {
                    let e = e.to_string_lossy().to_ascii_lowercase();
                    curvexa_io::LOADABLE.contains(&e.as_str()) || PICTURES.contains(&e.as_str())
                }) {
                    files.push(p);
                }
            }
        }
        files.sort();
        files
    }

    /// Converts every readable file of the folder. `step` hears which file of how many comes
    /// next, and says whether to go on.
    fn run(&self, mut step: impl FnMut(usize, usize, &Path) -> bool) -> Report {
        let mut r = Report::default();
        let (Some(src), Some(dst)) = (&self.from, &self.to) else { return r };
        if let Err(e) = std::fs::read_dir(src) {
            r.failed.push(format!("{}: {e}", src.display()));
            return r;
        }
        let (files, ext) = (self.files(src, dst), CONVERT_TO[self.format]);
        let top = std::fs::canonicalize(src).unwrap_or_else(|_| src.clone());
        // Never written over: what is converted, and what this run made (a.cdr and a.svg are both a.pdf).
        let mut keep: HashSet<PathBuf> = files.iter().cloned().collect();
        for (i, p) in files.iter().enumerate() {
            if !step(i, files.len(), p) {
                r.stopped = true;
                break;
            }
            let folder = dst.join(p.parent().and_then(|f| f.strip_prefix(&top).ok()).unwrap_or(Path::new("")));
            let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let mut one = || -> Result<usize, String> {
                let (doc, _) = curvexa_io::load(p)?;
                std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
                let pages = doc.pages.len();
                let each = pages > 1 && (self.split || crate::export_ui::one_page(ext));
                for page in 0..if each { pages } else { 1 } {
                    let own = each && !crate::export_ui::one_page(ext);
                    let alone = own.then(|| Document { pages: vec![curvexa_core::library::composed(&doc, page)], master: vec![], ..doc.clone() });
                    let (doc, page_in) = alone.as_ref().map_or((&doc, page), |d| (d, 0));
                    let bytes = match ext {
                        "cvx" => curvexa_io::save_cvx(doc),
                        _ => crate::export_ui::convert(doc, page_in, ext, self.dpi, &stem)?,
                    };
                    let name = if each { format!("{stem}-{}", page + 1) } else { stem.clone() };
                    let file = free(&folder, &name, ext, self.replace, &keep);
                    crate::files_ui::replace_file(&file, &bytes).map_err(|e| e.to_string())?;
                    keep.insert(std::fs::canonicalize(&file).unwrap_or(file));
                }
                Ok(if each { pages } else { 1 })
            };
            // A fault in a reader or a writer costs one file, not the rest.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut one)).unwrap_or(Err("this drawing could not be written in that format".into())) {
                Ok(n) => (r.read, r.written) = (r.read + 1, r.written + n),
                Err(e) => r.failed.push(format!("{}: {e}", p.file_name().unwrap_or_default().to_string_lossy())),
            }
        }
        r
    }
}

/// Where a file called `name` can go: where it is not in the way of one to `keep`, nor of any
/// other unless those are replaced.
fn free(folder: &Path, name: &str, ext: &str, replace: bool, keep: &HashSet<PathBuf>) -> PathBuf {
    let at = |n: usize| folder.join(if n == 1 { format!("{name}.{ext}") } else { format!("{name} ({n}).{ext}") });
    (1..).map(at).find(|p| match std::fs::canonicalize(p) {
        Ok(there) => replace && !keep.contains(&there),
        Err(_) => !p.exists(),
    }).unwrap_or_else(|| at(1))
}

impl Report {
    fn line(&self) -> String {
        let some = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let mut s = format!("File Converter: {} converted into {}", some(self.read, "file"), some(self.written, "file"));
        if !self.failed.is_empty() {
            s.push_str(&format!(", {} failed", self.failed.len()));
        }
        if self.stopped {
            s.push_str(", then stopped");
        }
        s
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
    std::process::Command::new("date").arg("+%Y-%m-%d %H:%M").output().map_or(String::new(), |o| String::from_utf8_lossy(&o.stdout).trim().to_string())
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
    pub fn open_calendar(&mut self) {
        let y = local_now().get(..4).and_then(|y| y.parse().ok()).unwrap_or(2026);
        self.extras.calendar = Some((y, 0, true, false, true));
    }

    pub fn wizards_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Calendar Wizard...").on_hover_text("A month or a whole year as editable objects").clicked() {
            self.open_calendar();
        }
        if ui.button("Colour Chart Creator...").on_hover_text("A swatch chart of the current palette, each labelled with its values").clicked() {
            self.extras.chart = Some(6);
        }
        if ui.button("File Converter...").on_hover_text("Every drawing in a folder saved in one format").clicked() {
            self.extras.converter = Some(Converter::new());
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
        while let Some(job) = &mut self.extras.converting {
            let done = match job.news.try_recv() {
                Ok(News::At(i, n, name)) => {
                    self.status = format!("Converting {} of {n}: {name}", i + 1);
                    job.at = (i, n, name);
                    continue;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    break;
                }
                Ok(News::Done(r)) => r,
                Err(_) => Report { stopped: true, ..Default::default() },
            };
            self.status = done.line();
            self.extras.converting = None;
            if let Some(c) = &mut self.extras.converter {
                c.report = Some(done);
            }
        }
        let Some(mut c) = self.extras.converter.take() else { return };
        let (mut open, mut go) = (true, false);
        let running = self.extras.converting.as_ref();
        crate::ui_style::window("File Converter").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.add_enabled_ui(running.is_none(), |ui| {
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
                pick(ui, "Files in...", &mut c.from);
                ui.checkbox(&mut c.inside, "Folders inside it too");
                pick(ui, "Save to...", &mut c.to);
                ui.horizontal(|ui| {
                    for (i, f) in CONVERT_TO.iter().enumerate() {
                        ui.selectable_value(&mut c.format, i, f.to_uppercase());
                    }
                });
                let ext = CONVERT_TO[c.format];
                if matches!(ext, "png" | "jpg" | "tif") {
                    ui.add(DragValue::new(&mut c.dpi).range(10.0..=1200.0).suffix(" dpi"));
                }
                if crate::export_ui::one_page(ext) {
                    ui.weak("Drawings with several pages give a file for each: name-1, name-2, ...");
                } else {
                    ui.checkbox(&mut c.split, "Each page in a file of its own");
                }
                ui.checkbox(&mut c.replace, "Replace files already there").on_hover_text("Otherwise the new file gets a number. The files being converted are never replaced.");
                ui.weak(format!("Reads {} and pictures ({}).", curvexa_io::LOADABLE.join(", "), PICTURES.join(", ")));
            });
            if let Some(job) = running {
                let (i, n, name) = &job.at;
                ui.add(egui::ProgressBar::new(*i as f32 / (*n).max(1) as f32).text(format!("{} of {n}: {name}", i + 1)));
                if job.stop.load(Relaxed) {
                    ui.label("Stopping after this file...");
                } else if ui.button("Stop").clicked() {
                    job.stop.store(true, Relaxed);
                }
            } else {
                go = ui.add_enabled(c.from.is_some() && c.to.is_some(), egui::Button::new("Convert")).clicked();
            }
            if let Some(r) = c.report.as_ref().filter(|_| running.is_none()) {
                ui.label(r.line().replace("File Converter: ", ""));
                egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                    r.failed.iter().for_each(|f| {
                        ui.weak(f);
                    });
                });
            }
        });
        if go {
            let (tx, news) = channel();
            let stop = Arc::new(AtomicBool::new(false));
            let (work, halt) = (c.clone(), stop.clone());
            std::thread::spawn(move || {
                let r = work.run(|i, n, p| tx.send(News::At(i, n, p.file_name().unwrap_or_default().to_string_lossy().into_owned())).is_ok() && !halt.load(Relaxed));
                let _ = tx.send(News::Done(r));
            });
            self.extras.converting = Some(Converting { news, stop, at: (0, 0, String::new()) });
            c.report = None;
            ctx.request_repaint();
        }
        if open {
            self.extras.converter = Some(c);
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
    fn converter_writes_each_drawing_and_keeps_the_old() {
        let base = std::env::temp_dir().join(format!("cvx_conv_{}", std::process::id()));
        let (src, dst) = (base.join("in"), base.join("in/out"));
        std::fs::create_dir_all(src.join("more")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        let mut two = curvexa_core::sample();
        two.pages.push(two.pages[0].clone());
        std::fs::write(src.join("a.cvx"), two.to_json()).unwrap();
        std::fs::write(src.join("a.svg"), curvexa_io::to_svg(&two, 0).unwrap()).unwrap();
        std::fs::write(src.join("more/b.cvx"), curvexa_core::sample().to_json()).unwrap();
        std::fs::write(src.join("bad.cvx"), "not a drawing").unwrap();
        std::fs::write(src.join("notes.txt"), "not a drawing").unwrap();
        let to = |ext: &str| CONVERT_TO.iter().position(|e| *e == ext).unwrap();
        let mut c = Converter { from: Some(src.clone()), to: Some(dst.clone()), format: to("svg"), ..Converter::new() };
        let has = |names: &[&str]| names.iter().all(|n| dst.join(n).exists());
        let r = c.run(|_, _, _| true);
        assert_eq!((r.read, r.written, r.failed.len()), (2, 3, 1), "{:?}", r.failed);
        assert!(has(&["a-1.svg", "a-2.svg", "a.svg"]) && !has(&["b.svg"]));
        // Again: the old ones stay, or make way. Folders inside keep their place, the results are left out.
        c.inside = true;
        assert_eq!(c.run(|_, _, _| true).written, 4);
        assert!(has(&["a-1 (2).svg", "a (2).svg", "more/b.svg"]));
        c.replace = true;
        c.run(|_, _, _| true);
        assert!(!has(&["a (3).svg"]) && !has(&["more/b (2).svg"]));
        // Into the same folder, in the same format: the drawings themselves are not written over.
        let was = std::fs::read(src.join("a.cvx")).unwrap();
        (c.to, c.format, c.inside, c.split) = (Some(src.clone()), to("cvx"), false, true);
        c.run(|_, _, _| true);
        assert_eq!(std::fs::read(src.join("a.cvx")).unwrap(), was);
        assert!(src.join("a-2.cvx").exists() && src.join("a (2).cvx").exists());
        assert_eq!(curvexa_io::load(&src.join("a-2.cvx")).unwrap().0.pages.len(), 1);
        assert!(c.run(|i, _, _| i < 1).stopped);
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
