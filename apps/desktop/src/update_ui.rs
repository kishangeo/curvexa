//! Help > Check for Updates: compares this version with the latest release
//! (online, only when asked) and installs it without leaving Curvexa: the
//! Windows installer is downloaded here and run, closing and restarting
//! Curvexa; a Microsoft Store copy is updated through the Store. Elsewhere
//! the download page opens.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_script::update::{self, Release};
use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Slot<T> = Arc<Mutex<Option<Result<T, String>>>>;

const DOWNLOAD: &str = "https://curvexa.vercel.app/download";
const NOTES: &str = "https://github.com/kishangeo/curvexa/releases/latest";

#[derive(Default)]
pub struct Updates {
    pub open: bool,
    pending: Option<Slot<Release>>,
    result: Option<Result<Release, String>>,
    /// Downloading (or, from the Store, installing): share done and the outcome.
    getting: Option<(Arc<Mutex<f32>>, Slot<PathBuf>)>,
    /// What the download or Store update came to, when it failed or finished.
    note: Option<Result<String, String>>,
    /// Checked at start-up: the window opens only if there is a newer version.
    quiet: bool,
    /// Closing for the installer: no "discard changes?" question (asked already).
    pub closing: bool,
}

/// Installed from the Microsoft Store (packaged apps live under WindowsApps).
fn from_store() -> bool {
    std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains("\\WindowsApps\\"))
}

fn spawn<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Slot<T> {
    let slot: Slot<T> = Default::default();
    let out = slot.clone();
    std::thread::spawn(move || *out.lock().unwrap() = Some(f()));
    slot
}

/// The Store downloads and installs the update (it shows its own progress and restarts Curvexa).
#[cfg(windows)]
fn store_update(hwnd: isize) -> Result<PathBuf, String> {
    use windows::core::Interface;
    use windows::Services::Store::{StoreContext, StorePackageUpdateState};
    use windows::Win32::UI::Shell::IInitializeWithWindow;
    let e = |e: windows::core::Error| format!("the Microsoft Store: {}", e.message());
    let store = StoreContext::GetDefault().map_err(e)?;
    // A desktop app must tell the Store which window its dialogs belong to.
    unsafe { store.cast::<IInitializeWithWindow>().map_err(e)?.Initialize(windows::Win32::Foundation::HWND(hwnd as _)).map_err(e)? };
    let updates = store.GetAppAndOptionalStorePackageUpdatesAsync().map_err(e)?.join().map_err(e)?;
    if updates.Size().map_err(e)? == 0 {
        return Err("the Microsoft Store has no update for this copy yet; it may take a few hours to reach the Store".into());
    }
    let r = store.RequestDownloadAndInstallStorePackageUpdatesAsync(&updates).map_err(e)?.join().map_err(e)?;
    match r.OverallState().map_err(e)? {
        StorePackageUpdateState::Completed => Ok(PathBuf::new()),
        StorePackageUpdateState::Canceled => Err("the update was cancelled".into()),
        s => Err(format!("the Microsoft Store could not install the update ({})", s.0)),
    }
}

#[cfg(not(windows))]
fn store_update(_: isize) -> Result<PathBuf, String> {
    Err("not a Microsoft Store copy".into())
}

#[cfg(windows)]
fn this_window() -> isize {
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize }
}

#[cfg(not(windows))]
fn this_window() -> isize {
    0
}

/// The switch for checking at start-up: this file exists (off unless the user turns it on).
fn at_start_file() -> Option<PathBuf> {
    Some(curvexa_core::dirs::config()?.join("check_updates_at_start"))
}

pub fn check_at_start() -> bool {
    at_start_file().is_some_and(|f| f.exists())
}

fn set_check_at_start(on: bool) {
    if let Some(f) = at_start_file() {
        let _ = if on { std::fs::create_dir_all(f.parent().unwrap()).and_then(|_| std::fs::write(&f, b"")) } else { std::fs::remove_file(&f) };
    }
}

impl App {
    pub fn check_for_updates(&mut self) {
        self.updates = Updates { open: true, pending: Some(spawn(update::latest)), ..Default::default() };
    }

    /// At start-up: says nothing unless a newer version is out.
    pub fn check_for_updates_quietly(&mut self) {
        self.updates = Updates { quiet: true, pending: Some(spawn(update::latest)), ..Default::default() };
    }

    pub fn updates_window(&mut self, ctx: &egui::Context) {
        let u = &mut self.updates;
        if let Some(r) = u.pending.as_ref().and_then(|s| s.lock().unwrap().take()) {
            (u.result, u.pending) = (Some(r), None);
            if std::mem::take(&mut u.quiet) {
                u.open = matches!(&u.result, Some(Ok(r)) if update::is_newer(&r.version, env!("CARGO_PKG_VERSION")));
            }
        }
        if u.quiet {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        if !u.open {
            return;
        }
        let mut install: Option<PathBuf> = None;
        if let Some(r) = u.getting.as_ref().and_then(|g| g.1.lock().unwrap().take()) {
            u.getting = None;
            match r {
                // From the Store: done (it restarts Curvexa when it needs to).
                Ok(p) if p.as_os_str().is_empty() => u.note = Some(Ok("Updated. Restart Curvexa to use the new version.".into())),
                Ok(p) => install = Some(p),
                Err(e) => u.note = Some(Err(e)),
            }
        }
        if u.pending.is_some() || u.getting.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        let current = env!("CARGO_PKG_VERSION");
        let mut open = true;
        let mut again = false;
        let mut start: Option<Release> = None;
        crate::ui_style::window("Check for Updates").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            ui.label(format!("This is Curvexa {current}."));
            match &u.result {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Asking GitHub for the latest version...");
                    });
                }
                Some(Ok(r)) if update::is_newer(&r.version, current) => {
                    ui.strong(format!("Curvexa {} is available.", r.version));
                    if let Some((share, _)) = &u.getting {
                        let share = *share.lock().unwrap();
                        if from_store() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("The Microsoft Store is updating Curvexa...");
                            });
                        } else {
                            ui.add(egui::ProgressBar::new(share).show_percentage().text(format!("Downloading {}", r.version)));
                        }
                    } else {
                        match &u.note {
                            Some(Ok(m)) => {
                                ui.label(m);
                            }
                            Some(Err(e)) => {
                                ui.colored_label(ui.visuals().error_fg_color, e);
                            }
                            None => {}
                        }
                        ui.horizontal(|ui| {
                            let can = from_store() || r.installer.is_some();
                            let label = if can { "Download and Install" } else { "Open the Download Page" };
                            if ui.button(label).on_hover_text(if can { "Curvexa closes for the installer and starts again; you are asked about unsaved work first" } else { DOWNLOAD }).clicked() {
                                if can {
                                    start = Some(r.clone());
                                } else {
                                    curvexa_core::dirs::open_url(DOWNLOAD);
                                }
                            }
                            if ui.button("What's New").clicked() {
                                curvexa_core::dirs::open_url(NOTES);
                            }
                        });
                    }
                }
                Some(Ok(_)) => {
                    ui.label("You have the latest version.");
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    again = ui.button("Try Again").clicked();
                }
            }
            let mut at_start = check_at_start();
            if ui.checkbox(&mut at_start, "Check when Curvexa starts").on_hover_text("Off: Curvexa only goes online when you choose Check for Updates").changed() {
                set_check_at_start(at_start);
            }
            ui.weak("Asks api.github.com for the latest release; nothing else is sent.");
        });
        u.open = open || u.getting.is_some();
        if let Some(r) = start {
            let share = Arc::new(Mutex::new(0.0f32));
            let out = share.clone();
            u.note = None;
            let slot = if from_store() {
                let hwnd = this_window();
                spawn(move || store_update(hwnd))
            } else {
                let url = r.installer.unwrap_or_default();
                let dest = std::env::temp_dir().join("curvexa-update").join(format!("Curvexa-{}-setup.exe", r.version));
                spawn(move || {
                    std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
                    update::download(&url, &dest, |s| *out.lock().unwrap() = s)?;
                    Ok(dest)
                })
            };
            u.getting = Some((share, slot));
        }
        if let Some(setup) = install {
            self.run_installer(ctx, setup);
        }
        if again {
            self.check_for_updates();
        }
    }

    /// Runs the downloaded installer (progress only, then Curvexa starts again) and closes Curvexa.
    fn run_installer(&mut self, ctx: &egui::Context, setup: PathBuf) {
        if !self.confirm_discard() {
            self.updates.note = Some(Err("Not installed: there is unsaved work. Save it, then choose Download and Install again.".into()));
            return;
        }
        match std::process::Command::new(&setup).args(["/P", "/R"]).spawn() {
            Ok(_) => {
                self.updates.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => self.updates.note = Some(Err(format!("could not start the installer: {e}"))),
        }
    }
}
