//! Copy and paste shared with other programs. Copied objects go to the system's clipboard as
//! objects for another window of Curvexa, as a metafile and an SVG drawing for programs that take
//! drawings (Word, PowerPoint, Inkscape) and as a picture for the rest; drawings, pictures, texts
//! and files copied elsewhere are pasted as objects.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_core::{Document, Geometry, ShapeId, text, text::TextSpan};
use eframe::egui::{self, Event, Key, Modifiers};
use kurbo::Point;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

/// Pictures put on the clipboard: this fine, and with no more pixels than this.
const DPI: f64 = 300.0;
const PIXELS: f64 = 20e6;

/// What other programs get.
struct Made {
    /// What to put there, by the format's name.
    #[cfg(windows)]
    formats: Vec<(sys::Format, Vec<u8>)>,
    #[cfg(not(windows))]
    picture: egui::ColorImage,
}

#[derive(Default)]
pub struct Clip {
    /// Whether the system's clipboard is used: not in tests and screenshot runs.
    pub on: bool,
    /// What was copied last, being made ready for other programs.
    making: Option<Receiver<Result<Made, String>>>,
    /// The state the clipboard had when it was last ours.
    #[cfg(windows)]
    ours: Option<u32>,
    #[cfg(not(windows))]
    ours: Option<egui::ColorImage>,
    /// Words copied last while typing, with their styles; sizes as on the page.
    words: Vec<TextSpan>,
    /// macOS and Linux: what the paste key brought.
    brought: Option<Event>,
}

/// Something copied in another program. (Objects and files: Windows only.)
#[cfg_attr(not(windows), allow(dead_code))]
enum Got {
    /// Objects from another window of Curvexa: they keep their place.
    Objects(Document),
    Drawing(Document),
    Words(Vec<TextSpan>),
    Files(Vec<PathBuf>),
}

/// Text from another program: an SVG drawing if it is one.
fn words(t: &str, runs: Option<Vec<TextSpan>>) -> Option<Got> {
    let t = t.trim_matches(['\0', '\u{FEFF}']);
    let start = t.trim_start();
    if start.starts_with("<svg") || start.starts_with("<?xml") && start.contains("<svg") {
        if let Ok((d, _)) = curvexa_io::svg_import::import(start) {
            return Some(Got::Drawing(d));
        }
    }
    // (Word gives "/" as the text of a picture.)
    (!matches!(t.trim(), "" | "/")).then(|| Got::Words(runs.unwrap_or_else(|| text::runs(t.replace("\r\n", "\n").trim_end_matches('\n'), &[]))))
}

/// The objects as other programs take them. `own`: as they are, for another window of Curvexa.
fn make(doc: &Document, page: usize, ids: &[ShapeId], own: &Document) -> Result<Made, String> {
    let cut = curvexa_render::only(doc, page, ids).ok_or("nothing to be seen in it")?;
    let (w, h) = (cut.pages[0].width, cut.pages[0].height);
    let dpi = DPI.min(72.0 * (PIXELS / (w * h)).sqrt());
    let cut = curvexa_io::lighter(&cut, dpi);
    #[cfg(windows)]
    {
        let mut formats = vec![(sys::Format::Named("Curvexa Drawing"), {
            // (Memory from the clipboard may be longer than what was put there.)
            let b = curvexa_io::save_cvx(own);
            [&(b.len() as u64).to_le_bytes()[..], &b].concat()
        })];
        if let Ok(b) = curvexa_io::emf_write::to_emf(&cut, 0, dpi) {
            formats.push((sys::Format::Metafile, b));
        }
        if let Ok(s) = curvexa_io::to_svg(&cut, 0) {
            formats.push((sys::Format::Named("image/svg+xml"), s.into_bytes()));
        }
        formats.push((sys::Format::Named("PNG"), crate::export_ui::clear_png(&cut, dpi)?));
        let pm = curvexa_render::render_page(&cut, 0, dpi)?;
        let rgb: Vec<u8> = pm.pixels().iter().flat_map(|p| [p.red(), p.green(), p.blue()]).collect();
        formats.push((sys::Format::Dib, curvexa_io::emf_write::dib(pm.width(), pm.height(), &rgb)));
        Ok(Made { formats })
    }
    #[cfg(not(windows))]
    {
        let _ = own;
        let pm = curvexa_render::render_page(&cut, 0, dpi)?;
        Ok(Made { picture: egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data()) })
    }
}

impl Clip {
    /// Puts words being typed on the clipboard, set in `font` at `size` where they have no other.
    pub fn copy_words(&mut self, ctx: &egui::Context, runs: Vec<TextSpan>, font: &str, size: f64) {
        #[cfg(windows)]
        if self.on {
            let wide: Vec<u8> = text::plain(&runs).replace('\n', "\r\n").encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            let rich = curvexa_io::text_import::to_rtf(&runs, font, size) + "\0";
            if sys::put(&[(sys::Format::Named("Rich Text Format"), rich.into_bytes()), (sys::Format::Text, wide)]).is_ok() {
                self.words = runs;
                return;
            }
        }
        let _ = (font, size);
        ctx.copy_text(text::plain(&runs));
        self.words = runs;
    }

    /// The styles of `s`, which was pasted: our own, or bold, italics, super- and subscripts of another program.
    pub fn styled(&self, s: &str) -> Vec<TextSpan> {
        if text::plain(&self.words) == s {
            return self.words.clone();
        }
        #[cfg(windows)]
        if let Some(mut runs) = self.on.then(sys::rich).flatten() {
            // (Without the line end that word processors add.)
            let t = text::plain(&runs);
            if let (Some(rest), Some(last)) = (s.strip_prefix(t.as_str()).filter(|r| r.trim().is_empty()), runs.last_mut()) {
                last.text += rest;
                return runs;
            }
        }
        text::runs(s, &[])
    }

    /// Something another program put on the clipboard after our last copy; None: paste our own.
    fn outside(&mut self) -> Option<Result<Got, String>> {
        let brought = self.brought.take();
        if !self.on || self.making.is_some() {
            return None;
        }
        #[cfg(windows)]
        {
            let _ = brought;
            if self.ours == Some(sys::state()) || sys::is_empty() {
                return None;
            }
            Some(sys::take().and_then(|got| got.ok_or("What is on the clipboard cannot be pasted here".into())))
        }
        #[cfg(not(windows))]
        match brought? {
            Event::Paste(t) => words(&t, None).map(Ok),
            Event::PasteImage(i) if self.ours.as_ref().is_some_and(|o| alike(o, &i)) => None,
            Event::PasteImage(i) => {
                let b = curvexa_trace::bitmap::Bitmap { w: i.width() as u32, h: i.height() as u32, rgba: i.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect() };
                Some(curvexa_io::picture_page(b.png(), None).map(|(d, _)| Got::Drawing(d)))
            }
            _ => None,
        }
    }
}

/// Whether two pictures are the same but for rounding.
#[cfg(not(windows))]
fn alike(a: &egui::ColorImage, b: &egui::ColorImage) -> bool {
    let step = (a.pixels.len() / 1000).max(1);
    let off: u32 = a.pixels.iter().zip(&b.pixels).step_by(step).map(|(a, b)| a.to_array().iter().zip(b.to_array()).map(|(a, b)| a.abs_diff(b) as u32).sum::<u32>()).sum();
    a.size == b.size && off < 8 * (a.pixels.len() / step) as u32
}

/// Cut, copy and paste keys as the events text fields know. (On Windows egui is told not to send
/// them itself: it sends nothing at all where the clipboard holds neither text nor a picture.)
pub fn key_events(events: &mut [Event], on: bool) {
    for e in events {
        let Event::Key { key, pressed: true, modifiers: m, .. } = e else { continue };
        *e = match key {
            Key::Cut => Event::Cut,
            Key::X if m.command_only() => Event::Cut,
            Key::Delete if m.shift && !m.command => Event::Cut,
            Key::Copy => Event::Copy,
            Key::C if m.command_only() => Event::Copy,
            Key::Insert if m.command_only() => Event::Copy,
            Key::V if m.command_only() => Event::Paste(typed(on)),
            Key::Insert if m.shift && !m.command => Event::Paste(typed(on)),
            Key::Paste => Event::Paste(typed(on)),
            _ => continue,
        };
    }
}

/// The text on the clipboard, for text fields.
fn typed(on: bool) -> String {
    #[cfg(windows)]
    if on {
        return sys::text().unwrap_or_default().replace("\r\n", "\n");
    }
    let _ = on;
    String::new()
}

impl App {
    /// Puts the selected objects on the clipboard.
    pub fn copy(&mut self) {
        if self.sel.is_empty() {
            return;
        }
        self.clipboard = self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).cloned().collect();
        self.clipboard_inks = self.engine.doc.inks.clone();
        if !self.clip.on {
            return;
        }
        // Empty until the formats for other programs are ready, so that none pastes what was there before.
        #[cfg(windows)]
        {
            // (Should another program have it open just now, what is there is older than this copy all the same.)
            let _ = sys::put(&[]);
            self.clip.ours = Some(sys::state());
        }
        let (doc, page, ids) = (self.engine.doc.clone(), self.page, self.sel.clone());
        let size = &doc.pages[page];
        let mut own = Document::new(size.width, size.height);
        (own.pages[0].layers[0].shapes, own.inks) = (self.clipboard.clone(), self.clipboard_inks.clone());
        let (send, from) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(make(&doc, page, &ids, &own)));
        self.clip.making = Some(from);
    }

    /// Hands over what was copied once it is ready. Runs while the window is minimised too.
    pub fn poll_clip(&mut self, ctx: &egui::Context) {
        let Some(from) = &self.clip.making else { return };
        let made = match from.try_recv() {
            Err(TryRecvError::Empty) => return ctx.request_repaint_after(std::time::Duration::from_millis(30)),
            Err(TryRecvError::Disconnected) => Err("the copy could not be made ready".into()),
            Ok(m) => m,
        };
        self.clip.making = None;
        #[cfg(windows)]
        let done = made.and_then(|m| {
            // (Unless another program has copied something meanwhile.)
            if self.clip.ours == Some(sys::state()) {
                sys::put(&m.formats)?;
                self.clip.ours = Some(sys::state());
            }
            Ok(())
        });
        #[cfg(not(windows))]
        let done = made.map(|m| {
            ctx.copy_image(m.picture.clone());
            self.clip.ours = Some(m.picture);
        });
        if let Err(e) = done {
            self.status = format!("Copied within Curvexa; not for other programs: {e}");
        }
    }

    /// The cut, copy and paste keys as the keys they are, for the shortcuts.
    pub fn clip_keys(&mut self, ctx: &egui::Context) {
        let mut brought = None;
        ctx.input_mut(|i| {
            for e in &mut i.events {
                let key = match e {
                    Event::Cut => Key::X,
                    Event::Copy => Key::C,
                    Event::Paste(_) | Event::PasteImage(_) => Key::V,
                    _ => continue,
                };
                let was = std::mem::replace(e, Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND });
                if key == Key::V {
                    brought = Some(was);
                }
            }
        });
        if brought.is_some() {
            self.clip.brought = brought;
        }
    }

    /// Edit > Paste. (On macOS and Linux the window is asked for the clipboard, and the answer
    /// comes as if the key had been pressed.)
    pub fn paste_from_menu(&mut self, ctx: &egui::Context) {
        if cfg!(windows) || !self.clip.on { self.paste() } else { ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste) }
    }

    /// Pastes: our own objects in place on the active layer, like CorelDRAW; things copied in other
    /// programs in the middle of the page.
    pub fn paste(&mut self) {
        let page = &self.engine.doc.pages[self.page];
        let (middle, wide) = (Point::new(page.width / 2.0, page.height / 2.0), crate::import_ui::text_width(page.width));
        match self.clip.outside() {
            None if self.clipboard.is_empty() => self.status = "There is nothing to paste".into(),
            None => {
                let mut from = Document::new(1.0, 1.0);
                from.pages[0].layers[0].shapes = self.clipboard.clone();
                let inks = self.clipboard_inks.clone();
                self.place(from.pages, &inks, None);
            }
            Some(Err(e)) => self.status = e,
            Some(Ok(Got::Objects(d))) => drop(self.place(d.pages, &d.inks, None)),
            Some(Ok(Got::Files(f))) => self.import(f, None),
            Some(Ok(Got::Drawing(d))) => drop(self.place(d.pages, &d.inks, Some(middle))),
            Some(Ok(Got::Words(runs))) => {
                // A line of its own is a label; more is a paragraph.
                let t = text::plain(&runs);
                let one = !t.contains('\n') && t.chars().count() <= 60;
                let mut d = crate::import_ui::text_page(runs, wide, &self.font);
                if let (true, Geometry::Text { wrap, .. }) = (one, &mut d.pages[0].layers[0].shapes[0].geometry) {
                    *wrap = None;
                }
                self.place(d.pages, &[], one.then_some(middle));
            }
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::{Got, TextSpan};
    use curvexa_io::text_import;
    use std::path::PathBuf;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::Graphics::Gdi::{DeleteEnhMetaFile, GetEnhMetaFileBits, HENHMETAFILE, SetEnhMetaFileBits};
    use windows::Win32::System::DataExchange::{CloseClipboard, CountClipboardFormats, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
    use windows::core::HSTRING;

    #[derive(Clone, Copy)]
    pub enum Format {
        Named(&'static str),
        Metafile,
        Dib,
        Text,
        Files,
    }

    impl Format {
        fn id(self) -> u32 {
            match self {
                Format::Named(n) => unsafe { RegisterClipboardFormatW(&HSTRING::from(n)) },
                Format::Metafile => 14,
                Format::Dib => 8,
                Format::Text => 13,
                Format::Files => 15,
            }
        }
    }

    /// Changes with everything put on the clipboard, by any program.
    pub fn state() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn is_empty() -> bool {
        unsafe { CountClipboardFormats() == 0 }
    }

    /// The clipboard, open until dropped.
    struct Open;

    impl Open {
        fn new() -> Result<Open, String> {
            // Another program may have it open for a moment.
            for _ in 0..20 {
                if unsafe { OpenClipboard(None) }.is_ok() {
                    return Ok(Open);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err("the clipboard is in use by another program".into())
        }

        fn get(&self, f: Format) -> Option<Vec<u8>> {
            unsafe {
                let h = GetClipboardData(f.id()).ok()?;
                match f {
                    Format::Metafile => {
                        let m = HENHMETAFILE(h.0);
                        let mut b = vec![0; GetEnhMetaFileBits(m, None) as usize];
                        let n = GetEnhMetaFileBits(m, Some(&mut b)) as usize;
                        (n > 0 && n == b.len()).then_some(b)
                    }
                    Format::Files => {
                        let d = HDROP(h.0);
                        let names = (0..DragQueryFileW(d, u32::MAX, None)).map(|i| {
                            let mut w = vec![0u16; DragQueryFileW(d, i, None) as usize + 1];
                            let n = DragQueryFileW(d, i, Some(&mut w)) as usize;
                            String::from_utf16_lossy(&w[..n])
                        });
                        Some(names.collect::<Vec<_>>().join("\n").into_bytes())
                    }
                    _ => {
                        let m = HGLOBAL(h.0);
                        let p = GlobalLock(m) as *const u8;
                        if p.is_null() {
                            return None;
                        }
                        let b = std::slice::from_raw_parts(p, GlobalSize(m)).to_vec();
                        let _ = GlobalUnlock(m);
                        Some(b)
                    }
                }
            }
        }

        fn text(&self) -> Option<String> {
            let w: Vec<u16> = self.get(Format::Text)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
            Some(String::from_utf16_lossy(&w))
        }

        fn rich(&self) -> Option<Vec<TextSpan>> {
            let b = self.get(Format::Named("Rich Text Format"))?;
            text_import::rtf(&String::from_utf8_lossy(&b)).ok().filter(|r| !curvexa_core::text::plain(r).trim().is_empty())
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }

    /// Empties the clipboard and puts these on it.
    pub fn put(formats: &[(Format, Vec<u8>)]) -> Result<(), String> {
        let _open = Open::new()?;
        unsafe {
            EmptyClipboard().map_err(|e| e.message())?;
            for (f, b) in formats {
                // (The clipboard owns what it takes.)
                if let Format::Metafile = f {
                    let m = SetEnhMetaFileBits(b);
                    if !m.is_invalid() && SetClipboardData(f.id(), Some(HANDLE(m.0))).is_err() {
                        let _ = DeleteEnhMetaFile(Some(m));
                    }
                    continue;
                }
                let m = GlobalAlloc(GMEM_MOVEABLE, b.len()).map_err(|e| e.message())?;
                let p = GlobalLock(m) as *mut u8;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
                    let _ = GlobalUnlock(m);
                    if SetClipboardData(f.id(), Some(HANDLE(m.0))).is_ok() {
                        continue;
                    }
                }
                let _ = GlobalFree(Some(m));
            }
        }
        Ok(())
    }

    /// What is on it, as the richest thing Curvexa reads; None: nothing it reads.
    pub fn take() -> Result<Option<Got>, String> {
        Open::new().map(|c| read(&c))
    }

    fn read(c: &Open) -> Option<Got> {
        let filled = |d: curvexa_core::Document| {
            let any = d.shapes().next().is_some();
            any.then_some(Got::Drawing(d))
        };
        if let Some(b) = c.get(Format::Named("Curvexa Drawing")).filter(|b| b.len() > 8) {
            let n = u64::from_le_bytes(b[..8].try_into().unwrap()) as usize;
            if let Ok(d) = curvexa_io::read_cvx(b[8..].get(..n)?) {
                return Some(Got::Objects(d));
            }
        }
        if let Some(b) = c.get(Format::Files) {
            return Some(Got::Files(String::from_utf8_lossy(&b).lines().map(PathBuf::from).collect()));
        }
        for name in ["image/svg+xml", "image/x-inkscape-svg"] {
            if let Some(g) = c.get(Format::Named(name)).and_then(|b| curvexa_io::svg_import::import(text_import::plain(&b).trim_matches('\0')).ok()).and_then(|(d, _)| filled(d)) {
                return Some(g);
            }
        }
        if let Some(t) = c.text() {
            if let Some(g) = super::words(&t, c.rich()) {
                return Some(g);
            }
        }
        if let Some(g) = c.get(Format::Metafile).and_then(|b| curvexa_io::emf::import(&b).ok()).and_then(|(d, _)| filled(d)) {
            return Some(g);
        }
        let b = c.get(Format::Named("PNG")).filter(|b| b.starts_with(b"\x89PNG")).or_else(|| c.get(Format::Dib).map(|b| curvexa_io::emf::bmp(&b)))?;
        curvexa_io::picture_page(b, None).ok().and_then(|(d, _)| filled(d))
    }

    pub fn text() -> Option<String> {
        Open::new().ok()?.text()
    }

    pub fn rich() -> Option<Vec<TextSpan>> {
        Open::new().ok()?.rich()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::Command;

    /// Ctrl+C and Ctrl+V reach the canvas as egui sends them, and text fields keep theirs.
    #[test]
    fn the_keys_copy_and_paste_objects() {
        let mut app = App::default();
        let s = curvexa_core::Shape::new(Geometry::Rect { w: 20.0, h: 10.0, radius: 0.0 }, kurbo::Affine::IDENTITY);
        app.sel = app.apply(Command::AddShape { page: 0, layer: 0, shape: s });
        let ctx = egui::Context::default();
        let press = |app: &mut App, mut events: Vec<Event>| {
            key_events(&mut events, false);
            let mut out = ctx.run_ui(egui::RawInput { events, focused: true, ..Default::default() }, |ui| {
                let ctx = ui.ctx().clone();
                app.shortcuts(&ctx)
            });
            out.textures_delta.clear();
        };
        let key = |key, modifiers| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let count = |app: &App| app.engine.doc.shapes().count();
        press(&mut app, vec![Event::Copy]);
        press(&mut app, vec![Event::Paste("words".into())]);
        assert_eq!(count(&app), 2);
        press(&mut app, vec![key(Key::V, Modifiers::COMMAND)]);
        assert_eq!(count(&app), 3);
        press(&mut app, vec![Event::Cut]);
        assert_eq!(count(&app), 2);
        press(&mut app, vec![key(Key::Insert, Modifiers::SHIFT)]);
        assert_eq!(count(&app), 3);
    }

    #[test]
    fn texts_that_are_drawings() {
        let svg = r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#;
        assert!(matches!(words(svg, None), Some(Got::Drawing(d)) if d.shapes().count() == 1));
        assert!(matches!(words("olivine\r\n", None), Some(Got::Words(r)) if text::plain(&r) == "olivine"));
        assert!(words(" / ", None).is_none());
    }
}
