//! What a Mac app must answer besides its window: Finder opening a drawing (a double-click,
//! Open With, a drop on the Dock icon) and Quit (Cmd+Q, the Dock, log-out). winit answers
//! neither: opened files were ignored, and Quit dropped unsaved work without asking.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use eframe::egui;
use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSURL};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};

static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
static QUIT: AtomicBool = AtomicBool::new(false);
static DIRTY: AtomicBool = AtomicBool::new(false);
static CTX: OnceLock<egui::Context> = OnceLock::new();

fn wake() {
    if let Some(c) = CTX.get() {
        c.request_repaint();
    }
}

extern "C-unwind" fn open_urls(_: &AnyObject, _: Sel, _: &AnyObject, urls: &NSArray<NSURL>) {
    OPENED.lock().unwrap().extend(urls.iter().filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())));
    wake();
}

/// NSTerminateNow (1) with nothing to save. Otherwise NSTerminateCancel (0): the window is
/// asked to close instead, which asks about the unsaved work first.
extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: &AnyObject) -> usize {
    if !DIRTY.load(SeqCst) {
        crate::files_ui::closing();
        return 1;
    }
    QUIT.store(true, SeqCst);
    wake();
    0
}

/// Gives winit's application delegate the two answers. After the event loop is built, before it runs.
fn install() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let Some(delegate) = app.delegate() else { return };
    let object: &AnyObject = (*delegate).as_ref();
    let class = object.class() as *const AnyClass as *mut AnyClass;
    // SAFETY: both functions have the signatures AppKit calls these methods with
    // (Q = NSUInteger, @ = object, : = selector, v = void); classes live for ever.
    unsafe {
        let open: Imp = std::mem::transmute(open_urls as extern "C-unwind" fn(_, _, _, _));
        let quit: Imp = std::mem::transmute(should_terminate as extern "C-unwind" fn(_, _, _) -> usize);
        class_addMethod(class, sel!(application:openURLs:), open, c"v@:@@".as_ptr());
        class_addMethod(class, sel!(applicationShouldTerminate:), quit, c"Q@:@".as_ptr());
    }
    // Set again: AppKit notes which methods a delegate has when it is set.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
}

/// eframe::run_native, with the answers above in place.
pub fn run(name: &str, opts: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event().build()?;
    install();
    let mut app = eframe::create_native(name, opts, creator, &event_loop);
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// Each frame: what Finder asked to open, and whether Quit was chosen.
pub fn asked(ctx: &egui::Context, dirty: bool) -> (Option<PathBuf>, bool) {
    CTX.get_or_init(|| ctx.clone());
    DIRTY.store(dirty, SeqCst);
    (OPENED.lock().unwrap().pop(), QUIT.swap(false, SeqCst))
}
