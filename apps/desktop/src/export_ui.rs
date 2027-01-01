//! File > Export (Ctrl+E): one window for every format, with what to export (the selected
//! objects, this page or all pages), the options of the chosen format, a preview, and the size
//! the file will have. Files are written on a worker thread, so a large drawing does not freeze
//! the window.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::ui_style::{DragValue, Slider};
use crate::{App, MM};
use curvexa_core::Document;
use curvexa_io::press::PressOptions;
use curvexa_trace::bitmap::{self, Bitmap};
use eframe::egui::{self, ComboBox};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// What a format can hold.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Pixels, one page to a file.
    Picture,
    /// One page to a file.
    Page,
    /// The whole drawing.
    Pages,
}
use Kind::{Page, Pages, Picture};

/// The formats: (ending, name, kind), the usual ones first.
const FORMATS: [(&str, &str, Kind); 20] = [
    ("pdf", "PDF document", Pages),
    ("jpg", "JPEG picture", Picture),
    ("png", "PNG picture", Picture),
    ("tif", "TIFF picture", Picture),
    ("svg", "SVG drawing", Page),
    ("eps", "EPS (Encapsulated PostScript)", Page),
    ("emf", "EMF for Word and PowerPoint", Page),
    ("ai", "Adobe Illustrator (PDF-compatible)", Pages),
    ("cdr", "CDR drawing", Pages),
    ("cmx", "CMX exchange", Pages),
    ("dxf", "AutoCAD DXF", Page),
    ("plt", "HPGL / PLT for cutters", Page),
    ("gif", "GIF picture", Picture),
    ("webp", "WebP picture", Picture),
    ("bmp", "Windows bitmap", Picture),
    ("tga", "Targa picture", Picture),
    ("ico", "Windows icon", Picture),
    ("ps", "PostScript", Pages),
    ("obj", "3D objects (OBJ)", Page),
    ("swf", "Flash (SWF)", Page),
];

/// Bitmap presets: name, format, colours (0 = full), dither, JPEG quality.
const PRESETS: &[(&str, &str, u32, bool, u8)] = &[
    ("High quality JPEG", "jpg", 0, false, 80),
    ("Medium quality JPEG", "jpg", 0, false, 50),
    ("Low quality JPEG", "jpg", 0, false, 20),
    ("PNG 24-bit", "png", 0, false, 90),
    ("PNG 8-bit 256 dithered", "png", 256, true, 90),
    ("PNG 8-bit 256 no dither", "png", 256, false, 90),
    ("PNG 8-bit 128 dithered", "png", 128, true, 90),
    ("PNG 8-bit 128 no dither", "png", 128, false, 90),
    ("PNG 8-bit 64 dithered", "png", 64, true, 90),
    ("PNG 8-bit 64 no dither", "png", 64, false, 90),
    ("GIF 256 dithered", "gif", 256, true, 90),
    ("GIF 256 no dither", "gif", 256, false, 90),
    ("GIF 128 dithered", "gif", 128, true, 90),
    ("GIF 128 no dither", "gif", 128, false, 90),
    ("GIF 64 dithered", "gif", 64, true, 90),
    ("GIF 64 no dither", "gif", 64, false, 90),
];

/// PDF qualities: name, bitmaps at most this fine (0: kept), JPEG quality (0: nothing lost).
const PDF_QUALITY: [(&str, f64, u8); 5] = [
    ("As in the drawing (largest file)", 0.0, 0),
    ("Print (300 dpi)", 300.0, 95),
    ("Office (200 dpi)", 200.0, 85),
    ("Screen (150 dpi)", 150.0, 75),
    ("Smallest file (96 dpi)", 96.0, 60),
];

/// Pictures larger than this many pixels are not made.
const MOST_PIXELS: f64 = 200e6;

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
enum Range {
    Selection,
    Page,
    All,
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
enum Colours {
    Full,
    Grey,
    /// Cyan, magenta, yellow and black (TIFF).
    Ink,
}

/// The settings, kept from one export to the next.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    format: String,
    range: Range,
    /// Pictures: pixels per inch.
    dpi: f64,
    colours: Colours,
    transparent: bool,
    quality: u8,
    /// PNG and GIF: at most this many colours (0: all).
    palette: u32,
    dither: bool,
    /// Also an HTML page showing the picture, with hotspots on linked objects.
    html: bool,
    /// Vector files: bitmaps in them at most this fine (0: kept), and as JPEG in PDF (0: lossless).
    max_dpi: f64,
    jpeg: u8,
    text_as_fonts: bool,
    /// SVG: text stays text.
    svg_text: bool,
    /// EPS and PostScript: see-through parts as pictures this fine.
    flat_dpi: f64,
    dxf: usize,
    cdr: u16,
    overcut_mm: f64,
    knife_mm: f64,
    weed_mm: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options { format: "pdf".into(), range: Range::All, dpi: 300.0, colours: Colours::Full, transparent: false, quality: 90, palette: 0, dither: true, html: false, max_dpi: 0.0, jpeg: 0, text_as_fonts: false, svg_text: false, flat_dpi: 300.0, dxf: 1, cdr: curvexa_io::cdr_write::DEFAULT_VERSION, overcut_mm: 0.0, knife_mm: 0.0, weed_mm: 0.0 }
    }
}

impl Options {
    fn kind(&self) -> Kind {
        FORMATS.iter().find(|f| f.0 == self.format).map_or(Pages, |f| f.2)
    }

    fn sees_through(&self) -> bool {
        matches!(self.format.as_str(), "png" | "tif" | "webp" | "gif" | "tga" | "ico") && self.colours != Colours::Ink
    }

    /// Settings of one format that another does not know are put back.
    fn tidy(&mut self) {
        if self.colours == Colours::Ink && self.format != "tif" || self.colours == Colours::Grey && !matches!(self.format.as_str(), "png" | "jpg" | "tif" | "bmp") {
            self.colours = Colours::Full;
        }
        if self.format == "gif" && self.palette == 0 {
            self.palette = 256;
        }
    }

    fn file() -> Option<PathBuf> {
        crate::files_ui::app_dir("export.json").filter(|_| crate::files_ui::own_settings())
    }

    fn load() -> Options {
        let o: Options = Self::file().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if FORMATS.iter().any(|f| f.0 == o.format) { o } else { Options::default() }
    }

    fn save(&self) {
        if let Some(f) = Self::file() {
            let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
            let _ = std::fs::write(f, serde_json::to_vec_pretty(self).unwrap_or_default());
        }
    }
}

/// The pixels of page `page` as `o` asks for them, with the file made of them.
fn picture(doc: &Document, page: usize, o: &Options) -> Result<(Bitmap, Vec<u8>), String> {
    let pg = doc.pages.get(page).map(|_| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let k = o.dpi / 72.0;
    let (w, h) = ((pg.width * k - 0.01).ceil().max(1.0), (pg.height * k - 0.01).ceil().max(1.0));
    if w * h > MOST_PIXELS {
        return Err(format!("{w} x {h} pixels is too large: choose a lower resolution"));
    }
    let blank = || tiny_skia::Pixmap::new(w as u32, h as u32).ok_or("not enough memory for a picture this large".to_string());
    if o.colours == Colours::Ink {
        // Each ink on its own, so black stays black ink only.
        let mut cmyk = vec![0u8; w as usize * h as usize * 4];
        for i in 0..4 {
            let mut pm = blank()?;
            pm.fill(tiny_skia::Color::WHITE);
            curvexa_render::draw_page(&mut pm, &curvexa_core::separations::process_page(&pg, i), kurbo::Affine::scale(k));
            cmyk.iter_mut().skip(i).step_by(4).zip(pm.pixels()).for_each(|(c, p)| *c = 255 - p.red());
        }
        let bytes = bitmap::cmyk_tiff(w as u32, h as u32, &cmyk, o.dpi)?;
        let show = |c: u8, k: u8| ((255 - c as u32) * (255 - k as u32) / 255) as u8;
        let rgba = cmyk.chunks(4).flat_map(|p| [show(p[0], p[3]), show(p[1], p[3]), show(p[2], p[3]), 255]).collect();
        return Ok((Bitmap { w: w as u32, h: h as u32, rgba }, bytes));
    }
    let mut pm = blank()?;
    if !(o.transparent && o.sees_through()) {
        pm.fill(tiny_skia::Color::WHITE);
    }
    curvexa_render::draw_page(&mut pm, &pg, kurbo::Affine::scale(k));
    let mut b = Bitmap { w: w as u32, h: h as u32, rgba: pm.take_demultiplied() };
    let grey = o.colours == Colours::Grey;
    let bytes = match o.format.as_str() {
        "png" if o.palette > 0 && !grey => bitmap::encode_indexed_png(&b, o.palette, o.dither, o.dpi)?,
        "gif" => {
            b = bitmap::reduced(&b, o.palette.max(2), o.dither);
            bitmap::encode(&b, "gif", 90, o.dpi, false)?
        }
        f => {
            if f == "ico" {
                b = bitmap::icon(&b);
            }
            bitmap::encode(&b, f, o.quality, o.dpi, grey)?
        }
    };
    Ok((b, bytes))
}

/// Page `page` of `doc` (or all of it, for formats that hold every page) as a file, and what to
/// say about it.
fn make(doc: &Document, page: usize, o: &Options, title: &str) -> Result<(Vec<u8>, String), String> {
    use curvexa_io::{cdr_write, cmx_write, dxf, hpgl, ps, web};
    if o.kind() == Picture {
        let (b, bytes) = picture(doc, page, o)?;
        return Ok((bytes, format!("{} x {} pixels", b.w, b.h)));
    }
    let light;
    let doc = if o.max_dpi > 0.0 && !matches!(o.format.as_str(), "pdf" | "ai") {
        light = curvexa_io::lighter(doc, o.max_dpi);
        &light
    } else {
        doc
    };
    let plain = |b: Vec<u8>| Ok((b, String::new()));
    match o.format.as_str() {
        "svg" => plain(curvexa_io::to_svg_with(doc, page, o.svg_text)?.into_bytes()),
        "eps" => plain(ps::to_eps_at(doc, page, title, o.flat_dpi)?.into_bytes()),
        "emf" => plain(curvexa_io::emf_write::to_emf(doc, page, o.flat_dpi)?),
        "ps" => plain(ps::to_ps_at(doc, title, o.flat_dpi).into_bytes()),
        "dxf" => plain(dxf::to_dxf(doc, page, dxf::VERSIONS.get(o.dxf).map_or(dxf::DEFAULT_VERSION, |v| v.1))?),
        "obj" => plain(doc.pages.get(page).and_then(curvexa_core::revolve::to_obj).ok_or("there are no 3D objects (revolves or extrusions) in it")?.into_bytes()),
        "swf" => plain(web::to_swf(doc, page)?),
        "plt" => {
            let cut = hpgl::CutOptions { overcut_mm: o.overcut_mm, knife_offset_mm: o.knife_mm, weed_box_mm: (o.weed_mm > 0.0).then_some(o.weed_mm), only_ink: None };
            plain(hpgl::to_hpgl_with(doc, page, &cut)?.into_bytes())
        }
        "cdr" => {
            let (b, report) = cdr_write::export(doc, o.cdr);
            Ok((b, report.summary()))
        }
        "cmx" => {
            let (b, report) = cmx_write::export(doc);
            Ok((b, report.summary()))
        }
        _ => plain(curvexa_io::to_pdf_with(doc, &PressOptions { max_dpi: o.max_dpi, jpeg_quality: o.jpeg, text_as_fonts: o.text_as_fonts, ..Default::default() })),
    }
}

/// `doc` as a file of the format `ext`: this page for formats of one page (File Converter).
pub fn convert(doc: &Document, page: usize, ext: &str, dpi: f64, title: &str) -> Result<Vec<u8>, String> {
    let mut o = Options { format: ext.into(), dpi, ..Default::default() };
    o.tidy();
    make(doc, page, &o, title).map(|r| r.0)
}

/// The first page as a PNG with a clear background (the clipboard).
#[cfg(windows)]
pub fn clear_png(doc: &Document, dpi: f64) -> Result<Vec<u8>, String> {
    picture(doc, 0, &Options { format: "png".into(), dpi, transparent: true, ..Default::default() }).map(|p| p.1)
}

/// Whether files of this format hold one page only.
pub fn one_page(ext: &str) -> bool {
    FORMATS.iter().any(|f| f.0 == ext && f.2 != Pages)
}

/// A file size as people read it.
pub fn bytes_text(n: usize) -> String {
    match n {
        0..1024 => format!("{n} bytes"),
        1024..1_048_576 => format!("{:.0} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

/// What the preview shows, made on a worker thread.
struct Look {
    whole: egui::ColorImage,
    /// The middle at full size, for pictures.
    close: Option<egui::ColorImage>,
    /// The file's size, where it was made (pictures that are not huge).
    bytes: Option<usize>,
}

/// The preview's largest side in points.
const LOOK: f32 = 300.0;

fn colour_image(b: &Bitmap) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([b.w as usize, b.h as usize], &b.rgba)
}

fn look(doc: &Document, page: usize, o: &Options) -> Option<Look> {
    let pg = doc.pages.get(page)?;
    let inches = pg.width * pg.height / 5184.0;
    // Made in full where that takes a moment only: its size and any loss of quality are then true.
    if o.kind() == Picture && inches * o.dpi * o.dpi <= 40e6 {
        let (b, bytes) = picture(doc, page, o).ok()?;
        // As the file shows it, with what JPEG lost.
        let b = if o.colours == Colours::Ink { b } else { Bitmap::decode(&bytes).unwrap_or(b) };
        let (w, h) = (b.w.min(LOOK as u32), b.h.min(LOOK as u32));
        let (x0, y0) = ((b.w - w) / 2, (b.h - h) / 2);
        let row = |y: u32| ((y0 + y) as usize * b.w as usize + x0 as usize) * 4;
        let close = Bitmap { w, h, rgba: (0..h).flat_map(|y| b.rgba[row(y)..row(y) + w as usize * 4].iter().copied()).collect() };
        let k = (LOOK as f64 * 2.0 / b.w.max(b.h) as f64).min(1.0);
        let small = if k < 1.0 { bitmap::resample(&b, ((b.w as f64 * k) as u32).max(1), ((b.h as f64 * k) as u32).max(1), true) } else { b };
        return Some(Look { whole: colour_image(&small), close: Some(colour_image(&close)), bytes: Some(bytes.len()) });
    }
    let small = Options { format: "png".into(), dpi: 72.0 * LOOK as f64 * 2.0 / pg.width.max(pg.height), palette: 0, colours: if o.kind() == Picture && o.colours == Colours::Grey { Colours::Grey } else { Colours::Full }, transparent: o.transparent && o.kind() == Picture, ..o.clone() };
    let b = Bitmap::decode(&picture(doc, page, &small).ok()?.1).ok()?;
    Some(Look { whole: colour_image(&b), close: None, bytes: None })
}

#[derive(Default)]
struct Preview {
    /// What it was made for.
    key: String,
    whole: Option<egui::TextureHandle>,
    close: Option<egui::TextureHandle>,
    bytes: Option<usize>,
    /// The size exported, in points.
    size: Option<(f64, f64)>,
    making: Option<Receiver<Option<Look>>>,
}

#[derive(Default)]
pub struct ExportState {
    options: Option<Options>,
    pub open: bool,
    preview: Preview,
    full_size: bool,
    /// The files being written, on a worker thread: what to say when they are.
    writing: Option<Receiver<Result<String, String>>>,
}

impl ExportState {
    /// What stays when another drawing takes this one's place.
    pub fn kept(self) -> ExportState {
        ExportState { options: self.options, writing: self.writing, ..Default::default() }
    }
}

impl App {
    /// File > Export (Ctrl+E).
    pub fn export_any(&mut self) {
        self.export_as(None);
    }

    /// The Export window, on `format` if given.
    pub fn export_as(&mut self, format: Option<&str>) {
        let mut o = self.export.options.take().unwrap_or_else(Options::load);
        if let Some(f) = format {
            o.format = f.into();
        }
        // What is selected is most likely what is wanted; the window says so and shows it.
        o.range = if !self.sel.is_empty() {
            Range::Selection
        } else if o.kind() == Pages {
            Range::All
        } else {
            Range::Page
        };
        o.tidy();
        self.export.options = Some(o);
        self.export.preview = Preview::default();
        self.export.open = true;
    }

    /// File > Export As: the Export window on each format.
    pub fn export_as_menu(&mut self, ui: &mut egui::Ui) {
        for (ext, name, _) in FORMATS {
            if ui.button(format!("{name}...")).clicked() {
                self.export_as(Some(ext));
            }
        }
    }

    /// The drawing holding only what `range` takes, and the pages of it to write one by one.
    fn ranged(&self, range: Range) -> Option<(Document, std::ops::Range<usize>)> {
        let doc = &self.engine.doc;
        match range {
            Range::Selection => curvexa_render::only(doc, self.page, &self.sel).map(|d| (d, 0..1)),
            Range::Page => Some((Document { pages: vec![curvexa_core::library::composed(doc, self.page)], master: vec![], ..doc.clone() }, 0..1)),
            Range::All => Some((doc.clone(), 0..doc.pages.len())),
        }
    }

    /// File > Export For Office: the selection (or the page) as a 300 dpi PNG with a clear background.
    pub fn export_for_office(&mut self) {
        let range = if self.sel.is_empty() { Range::Page } else { Range::Selection };
        self.write_export(Options { format: "png".into(), range, transparent: true, ..Default::default() });
    }

    /// Asks for the file's name and starts writing.
    fn write_export(&mut self, o: Options) -> bool {
        let Some((doc, mut pages)) = self.ranged(o.range) else {
            self.status = "Nothing to export".into();
            return false;
        };
        if o.format == "obj" && !doc.pages[pages.clone()].iter().any(|p| curvexa_core::revolve::to_obj(p).is_some()) {
            self.status = "OBJ holds 3D objects only, and there are no revolves or extrusions to export".into();
            return false;
        }
        if o.kind() == Pages {
            pages = 0..1;
        }
        let ext = o.format.clone();
        let kind = FORMATS.iter().find(|f| f.0 == ext).map_or("", |f| f.1);
        let title = self.title_stem();
        let endings: Vec<&str> = match ext.as_str() {
            "jpg" => vec!["jpg", "jpeg"],
            "tif" => vec!["tif", "tiff"],
            "plt" => vec!["plt", "hpgl"],
            e => vec![e],
        };
        let mut dialog = rfd::FileDialog::new().add_filter(kind, &endings).set_file_name(format!("{title}.{ext}"));
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(p) = dialog.save_file() else { return false };
        let p = match crate::with_ending(p, &endings, &ext) {
            Ok(p) => p,
            Err(e) => {
                self.status = e;
                return false;
            }
        };
        let jobs = one_each(&p, pages);
        // The dialog asked about the name typed, not about the numbered ones.
        let there = if jobs.len() > 1 { jobs.iter().filter(|j| j.0.exists()).count() } else { 0 };
        if there > 0 {
            let (yes, no) = ("Replace", "Don't Replace");
            let answer = rfd::MessageDialog::new()
                .set_title("Curvexa")
                .set_description(format!("Each page goes in a file of its own ({} and on), and {there} of these files are already there. Replace them?", jobs[0].0.file_name().unwrap_or_default().to_string_lossy()))
                .set_buttons(rfd::MessageButtons::YesNoCancelCustom(yes.into(), no.into(), "Cancel".into()))
                .show();
            use rfd::MessageDialogResult as R;
            if !(answer == R::Yes || matches!(answer, R::Custom(c) if c == yes)) {
                self.status = "Not exported: the files already there were kept".into();
                return false;
            }
        }
        let (tx, rx) = channel();
        self.status = format!("Exporting {}...", p.display());
        std::thread::spawn(move || {
            let write = || -> Result<String, String> {
                let (mut note, mut size) = (String::new(), 0);
                for (file, page) in &jobs {
                    let (bytes, n) = make(&doc, *page, &o, &title)?;
                    // Beside the old file first: a full disk or a crash leaves that one whole.
                    crate::files_ui::replace_file(file, &bytes).map_err(|e| format!("{}: {e} (is it open in another program?)", file.display()))?;
                    (note, size) = (n, size + bytes.len());
                    if o.html && o.kind() == Picture {
                        let img = file.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                        let pg = &doc.pages[*page];
                        let html = curvexa_io::web::image_map_html(&doc, *page, &img, kurbo::Rect::new(0.0, 0.0, pg.width, pg.height), o.dpi / 72.0);
                        std::fs::write(file.with_extension("html"), html).map_err(|e| format!("HTML page not written: {e}"))?;
                    }
                }
                let what = if jobs.len() > 1 { format!("{} files, {} and on", jobs.len(), jobs[0].0.display()) } else { p.display().to_string() };
                let note = if note.is_empty() || jobs.len() > 1 { String::new() } else { format!("{note}, ") };
                Ok(format!("Exported {what} ({note}{})", bytes_text(size)))
            };
            // A fault in a writer is reported, not left as a window that says "Exporting".
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write)).unwrap_or(Err("this drawing could not be written in that format".into()));
            let _ = tx.send(r);
        });
        self.export.writing = Some(rx);
        true
    }

    /// Whether files are still being written (closing now would lose them).
    pub fn exporting(&self) -> bool {
        self.export.writing.is_some()
    }

    fn poll_export(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.export.writing else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            r => {
                self.export.writing = None;
                self.status = match r {
                    Ok(Ok(done)) => done,
                    Ok(Err(e)) => format!("Export failed: {e}"),
                    Err(_) => "Export failed".into(),
                };
            }
        }
    }

    /// Keeps the preview in step with the settings, one picture at a time.
    fn poll_preview(&mut self, ctx: &egui::Context, o: &Options) {
        if let Some(rx) = &self.export.preview.making {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                r => {
                    let p = &mut self.export.preview;
                    p.making = None;
                    let l = r.ok().flatten();
                    p.bytes = l.as_ref().and_then(|l| l.bytes);
                    let mut tex = |i: egui::ColorImage| ctx.load_texture("export preview", i, egui::TextureOptions::LINEAR);
                    (p.whole, p.close) = l.map_or((None, None), |l| (Some(tex(l.whole)), l.close.map(&mut tex)));
                }
            }
            return;
        }
        // Not while a value is dragged.
        if ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let key = format!("{o:?} {} {} {:?}", self.engine.rev(), self.page, self.sel);
        if key == self.export.preview.key {
            return;
        }
        let part = self.ranged(o.range);
        let page = if o.range == Range::All { self.page } else { 0 };
        let p = &mut self.export.preview;
        p.key = key;
        p.bytes = None;
        p.size = part.as_ref().map(|(d, _)| (d.pages[page].width, d.pages[page].height));
        let Some((doc, _)) = part else {
            (p.whole, p.close) = (None, None);
            return;
        };
        let (tx, rx) = channel();
        let o = o.clone();
        std::thread::spawn(move || {
            let l = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| look(&doc, page, &o))).unwrap_or(None);
            let _ = tx.send(l);
        });
        p.making = Some(rx);
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    pub fn export_window(&mut self, ctx: &egui::Context) {
        self.poll_export(ctx);
        if !self.export.open {
            return;
        }
        let mut o = self.export.options.clone().unwrap_or_default();
        if o.range == Range::Selection && self.sel.is_empty() {
            o.range = Range::Page;
        }
        self.poll_preview(ctx, &o);
        let (mut open, mut go, mut print) = (true, false, false);
        let (count, pages, busy) = (self.sel.len(), self.engine.doc.pages.len(), self.exporting());
        let mut full_size = self.export.full_size;
        // Escape shuts an open list first, the window only after that.
        let listing = egui::Popup::is_any_open(ctx);
        let p = &self.export.preview;
        crate::ui_style::window("Export").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(330.0);
                    ui.horizontal(|ui| {
                        ui.label("Format");
                        let name = |f: &(&str, &str, Kind)| format!("{} (.{})", f.1, f.0);
                        let now = FORMATS.iter().find(|f| f.0 == o.format).map_or(String::new(), name);
                        ComboBox::from_id_salt("export_format").selected_text(now).width(250.0).height(480.0).show_ui(ui, |ui| {
                            for f in &FORMATS {
                                if ui.selectable_label(o.format == f.0, name(f)).clicked() {
                                    o.format = f.0.into();
                                }
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.strong("What to export");
                    let label = match count {
                        0 => "Selected objects only (nothing is selected)".to_string(),
                        1 => "Selected object only".to_string(),
                        n => format!("Selected objects only ({n})"),
                    };
                    ui.add_enabled_ui(count > 0, |ui| ui.radio_value(&mut o.range, Range::Selection, label).on_hover_text("Without the page round them: the file is as large as the objects"));
                    ui.radio_value(&mut o.range, Range::Page, format!("This page (page {})", self.page + 1));
                    if pages > 1 {
                        let how = if o.kind() == Pages { "" } else { ", a file each" };
                        ui.radio_value(&mut o.range, Range::All, format!("All {pages} pages{how}"));
                    } else if o.range == Range::All {
                        o.range = Range::Page;
                    }
                    ui.add_space(6.0);
                    ui.strong("Quality");
                    options_ui(ui, &mut o, p.size, &mut print);
                });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.set_width(LOOK);
                    let shown = if full_size && p.close.is_some() { &p.close } else { &p.whole };
                    let (frame, _) = ui.allocate_exact_size(egui::Vec2::splat(LOOK), egui::Sense::hover());
                    ui.painter().rect_filled(frame, 2.0, egui::Color32::from_gray(150));
                    if let Some(t) = shown {
                        let size = t.size_vec2();
                        let k = if full_size && p.close.is_some() { 1.0 / ctx.pixels_per_point() } else { LOOK / size.x.max(size.y) };
                        let at = egui::Rect::from_center_size(frame.center(), size * k);
                        ui.painter().image(t.id(), at, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                    } else if p.making.is_none() && p.size.is_none() {
                        ui.painter().text(frame.center(), egui::Align2::CENTER_CENTER, "Nothing to export", egui::FontId::proportional(14.0), egui::Color32::BLACK);
                    }
                    ui.add_enabled(p.close.is_some(), egui::Checkbox::new(&mut full_size, "Actual pixels")).on_hover_text("The middle of the picture, a screen pixel for each of its pixels, to judge the quality");
                    if let Some((w, h)) = p.size {
                        ui.label(format!("{:.1} x {:.1} mm", w / MM, h / MM));
                        if o.kind() == Picture {
                            let px = |v: f64| (v * o.dpi / 72.0 - 0.01).ceil().max(1.0);
                            let icon = px(w).max(px(h)).min(256.0);
                            let (across, down) = if o.format == "ico" { (icon, icon) } else { (px(w), px(h)) };
                            ui.label(format!("{across} x {down} pixels"));
                            if px(w) * px(h) > MOST_PIXELS {
                                ui.colored_label(egui::Color32::from_rgb(200, 30, 30), "Too large: choose a lower resolution");
                            }
                        }
                    }
                    ui.label(match (p.bytes, p.making.is_some()) {
                        (_, true) => "Working out the file size...".to_string(),
                        (Some(n), _) => format!("File size {}", bytes_text(n)),
                        _ => String::new(),
                    });
                });
            });
            ui.separator();
            ui.horizontal(|ui| {
                go = ui.add_enabled(!busy && p.size.is_some(), egui::Button::new(if busy { "Exporting..." } else { "Export..." })).clicked();
                if ui.button("Cancel").clicked() {
                    self.export.open = false;
                }
            });
        });
        self.export.full_size = full_size;
        o.tidy();
        self.export.options = Some(o.clone());
        if print {
            self.export.open = false;
            self.press = Some(crate::press_ui::PressDialog::new());
        } else if go {
            o.save();
            if self.write_export(o) {
                self.export.open = false;
            }
        }
        if !open || !listing && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.export.open = false;
        }
    }
}

/// The options of the chosen format. `size`: what is exported, in points.
fn options_ui(ui: &mut egui::Ui, o: &mut Options, size: Option<(f64, f64)>, print: &mut bool) {
    let dpi_box = |ui: &mut egui::Ui, v: &mut f64, lo: f64| ui.add(DragValue::new(v).range(lo..=2400.0).speed(1.0).max_decimals(1).suffix(" dpi"));
    if o.kind() == Picture {
        ui.menu_button("Presets", |ui| {
            for &(name, f, n, d, q) in PRESETS {
                if ui.button(name).clicked() {
                    (o.format, o.palette, o.dither, o.quality, o.colours) = (f.into(), n, d, q, Colours::Full);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Resolution");
            dpi_box(ui, &mut o.dpi, 10.0);
            for d in [96.0, 150.0, 300.0, 600.0, 1200.0] {
                if ui.small_button(format!("{d}")).clicked() {
                    o.dpi = d;
                }
            }
        });
        if let Some((w, h)) = size {
            ui.horizontal(|ui| {
                let mut dpi = o.dpi;
                for (name, side) in [("Width", w), ("Height", h)] {
                    ui.label(name);
                    let mut px = (side * o.dpi / 72.0 - 0.01).ceil().max(1.0);
                    if ui.add(DragValue::new(&mut px).range(1.0..=40000.0).max_decimals(0).suffix(" px")).on_hover_text("Changes the resolution to match").changed() {
                        dpi = (px / side * 72.0).clamp(10.0, 2400.0);
                    }
                }
                o.dpi = dpi;
            });
        }
        if matches!(o.format.as_str(), "png" | "jpg" | "tif" | "bmp") {
            ui.horizontal(|ui| {
                ui.label("Colours");
                ui.selectable_value(&mut o.colours, Colours::Full, "RGB");
                ui.selectable_value(&mut o.colours, Colours::Grey, "Greys");
                if o.format == "tif" {
                    ui.selectable_value(&mut o.colours, Colours::Ink, "CMYK").on_hover_text("Printing inks; black text stays black ink only");
                }
            });
        }
        if o.format == "jpg" {
            ui.add(Slider::new(&mut o.quality, 10..=100).text("Quality")).on_hover_text("Lower is a smaller file with more blur and blocks round edges. For figures with text or lines, PNG or TIFF stay sharp");
        }
        if o.sees_through() {
            ui.checkbox(&mut o.transparent, "Transparent background");
        }
        if matches!(o.format.as_str(), "png" | "gif") && o.colours == Colours::Full {
            ui.horizontal(|ui| {
                let mut few = o.palette > 0;
                if o.format == "png" && ui.checkbox(&mut few, "Few colours (8-bit)").on_hover_text("A smaller file, for flat artwork").changed() {
                    o.palette = if few { 256 } else { 0 };
                }
                if o.palette > 0 {
                    ui.add(DragValue::new(&mut o.palette).range(2..=256).suffix(" colours"));
                    ui.checkbox(&mut o.dither, "Dither");
                }
            });
        }
        if matches!(o.format.as_str(), "png" | "jpg" | "gif" | "webp") {
            ui.checkbox(&mut o.html, "Also an HTML page with hotspots").on_hover_text("A web page showing the picture, where linked objects are clickable (with their alternative text)");
        }
        return;
    }
    let bitmaps = |ui: &mut egui::Ui, v: &mut f64| {
        ui.horizontal(|ui| {
            ui.label("Bitmaps in it: at most");
            let unit = if *v > 0.0 { " dpi" } else { " (as they are)" };
            ui.add(DragValue::new(v).range(0.0..=2400.0).speed(1.0).max_decimals(0).suffix(unit)).on_hover_text("Finer bitmaps get fewer pixels, for a smaller file. 0 keeps them as they are; 300 is usual for print, 150 for screen");
        });
    };
    match o.format.as_str() {
        "pdf" | "ai" => {
            let now = PDF_QUALITY.iter().find(|q| (q.1, q.2) == (o.max_dpi, o.jpeg)).map_or("Own settings", |q| q.0);
            ComboBox::from_id_salt("pdf_quality").selected_text(now).width(250.0).show_ui(ui, |ui| {
                for (name, dpi, jpeg) in PDF_QUALITY {
                    if ui.selectable_label(now == name, name).clicked() {
                        (o.max_dpi, o.jpeg) = (dpi, jpeg);
                    }
                }
            });
            bitmaps(ui, &mut o.max_dpi);
            ui.horizontal(|ui| {
                ui.label("JPEG quality of bitmaps");
                let lossless = if o.jpeg > 0 { "" } else { " (nothing lost)" };
                ui.add(DragValue::new(&mut o.jpeg).range(0..=100).suffix(lossless)).on_hover_text("Lower is a smaller file; 0 keeps them without loss");
            });
            ui.checkbox(&mut o.text_as_fonts, "Text as fonts").on_hover_text("Plain text goes in as text in its own font, embedding only the letters used, instead of as curves (which are searchable too)");
            if o.format == "pdf" && ui.button("Printer marks, PDF/X, passwords...").clicked() {
                *print = true;
            }
        }
        "svg" | "cmx" => {
            bitmaps(ui, &mut o.max_dpi);
            if o.format == "svg" {
                ui.horizontal(|ui| {
                    ui.label("Text");
                    ui.radio_value(&mut o.svg_text, false, "As curves").on_hover_text("Looks the same everywhere");
                    ui.radio_value(&mut o.svg_text, true, "As text").on_hover_text("The words can be changed, searched and copied in other programs. It needs the same fonts there. Text on a path, with an outline or with letters set by hand still goes in as curves");
                });
            }
        }
        "eps" | "ps" | "emf" => {
            bitmaps(ui, &mut o.max_dpi);
            ui.horizontal(|ui| {
                ui.label("See-through parts as pictures of");
                dpi_box(ui, &mut o.flat_dpi, 72.0).on_hover_text("This format has no transparency: such parts go in as pictures, already mixed with what is beneath");
            });
        }
        "cdr" => {
            ui.horizontal(|ui| {
                ui.label("Version");
                let name = |v: u16| match v {
                    13..=18 => format!("{v} (X{})", v - 10),
                    19.. => format!("{v} ({})", v as u32 + 1998),
                    _ => v.to_string(),
                };
                ComboBox::from_id_salt("cdr_version").selected_text(name(o.cdr)).show_ui(ui, |ui| {
                    for v in curvexa_io::cdr_write::versions() {
                        ui.selectable_value(&mut o.cdr, v, name(v));
                    }
                });
                ui.weak("and later open it");
            });
            bitmaps(ui, &mut o.max_dpi);
        }
        "dxf" => {
            ui.horizontal(|ui| {
                ui.label("AutoCAD version");
                let all = curvexa_io::dxf::VERSIONS;
                ComboBox::from_id_salt("dxf_version").selected_text(all.get(o.dxf).map_or("2000", |v| v.0)).show_ui(ui, |ui| {
                    for (i, v) in all.iter().enumerate() {
                        ui.selectable_value(&mut o.dxf, i, v.0);
                    }
                });
            });
        }
        "plt" => {
            for (name, v, tip) in [
                ("Overcut", &mut o.overcut_mm, "Closed shapes are cut this far past where they started, so they come free"),
                ("Knife offset", &mut o.knife_mm, "How far a drag knife's tip trails: corners get a turning loop"),
                ("Weed box", &mut o.weed_mm, "A box round everything, this far out (0: none)"),
            ] {
                ui.horizontal(|ui| {
                    ui.label(name);
                    ui.add(DragValue::new(v).range(0.0..=50.0).speed(0.05).suffix(" mm")).on_hover_text(tip);
                });
            }
        }
        "obj" => {
            ui.label("Revolves and extrusions only.");
        }
        _ => {
            ui.label("No settings for this format.");
        }
    }
}

/// The file of each page: `p` itself for one page, else numbered beside it.
fn one_each(p: &std::path::Path, pages: std::ops::Range<usize>) -> Vec<(PathBuf, usize)> {
    if pages.len() == 1 {
        return vec![(p.to_path_buf(), pages.start)];
    }
    let (stem, ext) = (p.file_stem().unwrap_or_default().to_string_lossy(), p.extension().unwrap_or_default().to_string_lossy());
    pages.map(|i| (p.with_file_name(format!("{stem}-{}.{ext}", i + 1)), i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Color, Command, Fill, Geometry, Shape};
    use kurbo::Affine;

    fn app() -> App {
        let mut app = App::default();
        for x in [72.0, 300.0] {
            let mut s = Shape::new(Geometry::Rect { w: 72.0, h: 36.0, radius: 0.0 }, Affine::translate((x, 72.0)));
            s.fill = Fill::Solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
            s.stroke = None;
            app.sel = app.apply(Command::AddShape { page: 0, layer: 0, shape: s });
        }
        app
    }

    #[test]
    fn every_format_exports_the_selection_alone() {
        let app = app();
        let (doc, pages) = app.ranged(Range::Selection).unwrap();
        assert_eq!((doc.shapes().count(), pages), (1, 0..1));
        for (ext, _, kind) in FORMATS.iter().filter(|f| f.0 != "obj") {
            let mut o = Options { format: ext.to_string(), dpi: 100.0, ..Default::default() };
            o.tidy();
            let (bytes, _) = make(&doc, 0, &o, "t").unwrap_or_else(|e| panic!("{ext}: {e}"));
            assert!(!bytes.is_empty(), "{ext}");
            if *kind == Picture {
                let b = Bitmap::decode(&bytes).unwrap_or_else(|e| panic!("{ext}: {e}"));
                let tall = if *ext == "ico" { 100 } else { 50 };
                assert_eq!((b.w, b.h), (100, tall), "{ext}");
                let c = b.px(50, tall / 2);
                assert!(c[0] > 200 && c[1] < 60 && c[3] == 255, "{ext}: {c:?}");
            }
        }
        assert!(make(&doc, 0, &Options { format: "obj".into(), ..Default::default() }, "t").is_err());
        // All pages, and a page's own size.
        let (doc, _) = app.ranged(Range::Page).unwrap();
        let (b, _) = picture(&doc, 0, &Options { format: "png".into(), dpi: 72.0, ..Default::default() }).unwrap();
        assert_eq!((b.w, b.h), (596, 842), "A4 at 72 dpi");
    }

    #[test]
    fn picture_options() {
        let (doc, _) = app().ranged(Range::Page).unwrap();
        let o = |f: &str| Options { format: f.into(), dpi: 72.0, ..Default::default() };
        let px = |o: &Options, x, y| Bitmap::decode(&picture(&doc, 0, o).unwrap().1).unwrap().px(x, y);
        assert_eq!(px(&o("png"), 5, 5), [255; 4]);
        assert_eq!(px(&Options { transparent: true, ..o("png") }, 5, 5)[3], 0);
        assert_eq!(px(&Options { transparent: true, ..o("jpg") }, 5, 5)[3], 255);
        let g = px(&Options { colours: Colours::Grey, ..o("tif") }, 100, 90);
        assert!(g[0] == g[1] && g[1] == g[2]);
        // Magenta ink alone.
        let (b, tif) = picture(&doc, 0, &Options { colours: Colours::Ink, ..o("tif") }).unwrap();
        assert_eq!(b.px(100, 90), [255, 0, 255, 255]);
        assert!(tif.starts_with(b"II"));
        let small = picture(&doc, 0, &Options { quality: 20, ..o("jpg") }).unwrap().1.len();
        assert!(small < picture(&doc, 0, &Options { quality: 95, ..o("jpg") }).unwrap().1.len());
        assert!(picture(&doc, 0, &Options { dpi: 2400.0, ..o("png") }).is_err());
    }

    /// Every format from a real drawing, for a look in other programs:
    /// `CX_IN=a.cdr CX_OUT=dir CX_PAGE=2 cargo test -p curvexa write_all -- --ignored`
    #[test]
    #[ignore]
    fn write_all_formats() {
        let mut app = App::default();
        let out = PathBuf::from(std::env::var("CX_OUT").unwrap());
        app.engine.doc = crate::load_any(std::path::Path::new(&std::env::var("CX_IN").unwrap()), &Default::default()).unwrap().0;
        app.page = std::env::var("CX_PAGE").map_or(0, |p| p.parse::<usize>().unwrap() - 1);
        let ids: Vec<_> = app.engine.doc.pages[app.page].layers.iter().flat_map(|l| &l.shapes).map(|s| s.id).collect();
        app.sel = ids[..ids.len().min(12)].to_vec();
        for (range, name) in [(Range::Selection, "sel"), (Range::Page, "page")] {
            let (doc, pages) = app.ranged(range).unwrap();
            for (ext, ..) in &FORMATS {
                let mut o = Options { format: ext.to_string(), dpi: 200.0, ..Default::default() };
                o.tidy();
                let t = std::time::Instant::now();
                match make(&doc, pages.start, &o, "t") {
                    Ok((b, note)) => {
                        std::fs::write(out.join(format!("{name}.{ext}")), &b).unwrap();
                        println!("{name}.{ext} {} {:.1} s {note}", bytes_text(b.len()), t.elapsed().as_secs_f64());
                    }
                    Err(e) => println!("{name}.{ext} NOT WRITTEN: {e}"),
                }
            }
        }
    }

    #[test]
    fn pages_get_numbered_files() {
        let p = std::path::Path::new("a/fig 1.png");
        assert_eq!(one_each(p, 2..3), [(p.to_path_buf(), 2)]);
        assert_eq!(one_each(p, 0..2), [(PathBuf::from("a/fig 1-1.png"), 0), (PathBuf::from("a/fig 1-2.png"), 1)]);
    }
}
