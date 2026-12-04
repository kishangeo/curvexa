//! Help > Check for Updates: compares this version with the latest release
//! (online, only when asked) and offers the download, or the Store page for
//! a Microsoft Store install, which the Store updates itself.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_script::update;
use eframe::egui;
use std::sync::{Arc, Mutex};

type Reply = Arc<Mutex<Option<Result<String, String>>>>;

const STORE: &str = "ms-windows-store://pdp/?productid=9P5H33Q976ZT";
const DOWNLOAD: &str = "https://curvexa.vercel.app/download";
const NOTES: &str = "https://github.com/kishangeo/curvexa/releases/latest";

#[derive(Default)]
pub struct Updates {
    pub open: bool,
    pending: Option<Reply>,
    result: Option<Result<String, String>>,
}

/// Installed from the Microsoft Store (packaged apps live under WindowsApps).
fn from_store() -> bool {
    std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains("\\WindowsApps\\"))
}

impl App {
    pub fn check_for_updates(&mut self) {
        let slot: Reply = Default::default();
        let out = slot.clone();
        std::thread::spawn(move || *out.lock().unwrap() = Some(update::latest()));
        self.updates = Updates { open: true, pending: Some(slot), result: None };
    }

    pub fn updates_window(&mut self, ctx: &egui::Context) {
        let u = &mut self.updates;
        if !u.open {
            return;
        }
        let done = u.pending.as_ref().map(|slot| slot.lock().unwrap().take());
        match done {
            Some(Some(r)) => {
                u.result = Some(r);
                u.pending = None;
            }
            Some(None) => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
            None => {}
        }
        let current = env!("CARGO_PKG_VERSION");
        let mut open = true;
        let mut again = false;
        crate::ui_style::window("Check for Updates").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            ui.label(format!("This is Curvexa {current}."));
            match &u.result {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Asking GitHub for the latest version...");
                    });
                }
                Some(Ok(latest)) if update::is_newer(latest, current) => {
                    ui.strong(format!("Curvexa {latest} is available."));
                    ui.horizontal(|ui| {
                        if from_store() {
                            if ui.button("Update in the Microsoft Store").clicked() {
                                curvexa_core::dirs::open_url(STORE);
                            }
                        } else if ui.button(format!("Download {latest}")).on_hover_text(DOWNLOAD).clicked() {
                            curvexa_core::dirs::open_url(DOWNLOAD);
                        }
                        if ui.button("What's New").clicked() {
                            curvexa_core::dirs::open_url(NOTES);
                        }
                    });
                }
                Some(Ok(_)) => {
                    ui.label("You have the latest version.");
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    again = ui.button("Try Again").clicked();
                }
            }
            ui.weak("Asks api.github.com for the latest release; nothing else is sent.");
        });
        u.open = open;
        if again {
            self.check_for_updates();
        }
    }
}
