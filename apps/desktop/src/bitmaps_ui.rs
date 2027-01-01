//! Bitmaps menu: convert to bitmap, colour modes, adjustments, effects,
//! resample, colour mask, crop, and tracing (quick, outline with preview,
//! centreline).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_core::{Command, Geometry, Layer, Page, Shape, ShapeId, scalebar};
use curvexa_trace::bitmap::{self, Adjust, Bitmap, Effect, Mode};
use curvexa_trace::filters;
use curvexa_trace::outline::{self, Background, Preset, TraceOptions};
use eframe::egui::{self, Color32, ComboBox, Vec2};
use crate::ui_style::{DragValue, Slider};
use kurbo::Affine;

/// The open Trace Bitmap window.
pub struct TraceDialog {
    id: curvexa_core::ShapeId,
    preset: Preset,
    o: TraceOptions,
    keep_original: bool,
    /// The options the preview was made with, its image and the trace's numbers.
    shown: Option<(TraceOptions, egui::TextureHandle, Vec<[u8; 3]>, usize)>,
    before: Option<egui::TextureHandle>,
    /// The bitmap at most 1600 pixels across: what the preview traces.
    copy: Option<std::sync::Arc<Bitmap>>,
    /// The preview being traced on a worker thread, with the options it uses.
    job: Option<(TraceOptions, std::sync::mpsc::Receiver<Option<(tiny_skia::Pixmap, Vec<[u8; 3]>, usize)>>)>,
}

/// The open Adjust window.
pub struct AdjustDialog {
    kind: usize,
    a: [f64; 3],
    /// Before and after previews; the after one with the settings it shows.
    before: Option<egui::TextureHandle>,
    shown: Option<(usize, [f64; 3], egui::TextureHandle)>,
}

/// Filter Gallery: the chosen filter, its amount, and the preview made for them.
pub struct GalleryDialog {
    pick: usize,
    amount: f64,
    shown: Option<(usize, f64, egui::TextureHandle)>,
    before: Option<egui::TextureHandle>,
}

#[derive(Default)]
pub struct BitmapDialogs {
    trace: Option<TraceDialog>,
    adjust: Option<AdjustDialog>,
    gallery: Option<GalleryDialog>,
    /// Tone Curve: outputs at 1/4, 1/2, 3/4 input.
    tone: Option<[f64; 3]>,
    /// Duotone: dark and light ink.
    duotone: Option<(curvexa_core::Color, curvexa_core::Color)>,
    /// Image Adjustment Lab: settings and the preview made for them.
    lab: Option<(bitmap::Lab, Option<(bitmap::Lab, egui::TextureHandle)>)>,
    /// Displace or Canvas with a map file: canvas (true) or displace, the map, the amount.
    maps: Option<(bool, Option<std::path::PathBuf>, f64)>,
    /// Mesh Warp: cells across, node positions (0..1), and the preview picture.
    mesh: Option<(usize, Vec<(f64, f64)>, Option<egui::TextureHandle>)>,
    /// User Defined: the 5 x 5 kernel, divisor and offset.
    kernel: Option<([f64; 25], f64, f64)>,
    /// Scale Bar: how it looks, the length typed, and how much the pictures show across, if typed.
    scale: Option<(scalebar::Look, String, String)>,
    /// Straighten: angle, crop, and the preview made for them.
    straighten: Option<(f64, bool, Option<((f64, bool), egui::TextureHandle)>)>,
    /// Prep and Stretch: the edge width in mm (None = 20 mm).
    wrap: Option<f64>,
    /// The bitmap (first selected) and document revision the previews were made from.
    source: Option<(Option<curvexa_core::ShapeId>, u64)>,
    /// That bitmap cut down for the previews, and its full width (decoding it takes a while).
    small: Option<(std::rc::Rc<Bitmap>, u32)>,
}

/// Screen RGB bytes of a colour.
fn rgb8(c: curvexa_core::Color) -> [u8; 3] {
    c.to_rgb().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
}

const ADJUSTS: [&str; 9] = ["Brightness / contrast", "Levels", "Hue / saturation / lightness", "Colour balance", "Posterise", "Threshold", "Selective colour", "Channel mixer (monochrome)", "Contrast enhancement"];

fn adjust_of(kind: usize, a: [f64; 3]) -> Adjust {
    match kind {
        0 => Adjust::BrightnessContrast { brightness: a[0], contrast: a[1] },
        1 => Adjust::Levels { black: a[0], white: a[1], gamma: a[2] },
        2 => Adjust::HueSaturation { hue: a[0], saturation: a[1], lightness: a[2] },
        3 => Adjust::ColourBalance { r: a[0], g: a[1], b: a[2] },
        4 => Adjust::Posterise { levels: a[0] as u32 },
        6 => Adjust::Selective { family: a[0].round() as u8, saturation: a[1], lightness: a[2] },
        7 => Adjust::ChannelMix { r: a[0], g: a[1], b: a[2] },
        8 => Adjust::ContrastEnhance { clip: a[0] },
        _ => Adjust::Threshold { level: a[0] },
    }
}

fn adjust_defaults(kind: usize) -> [f64; 3] {
    match kind {
        1 => [0.0, 1.0, 1.0],
        4 => [4.0, 0.0, 0.0],
        5 => [0.5, 0.0, 0.0],
        7 => [0.3, 0.59, 0.11],
        8 => [0.01, 0.0, 0.0],
        _ => [0.0, 0.0, 0.0],
    }
}

/// Shapes drawn into an RGBA bitmap through `view` (page points to pixels).
pub(crate) fn rasterise(shapes: Vec<Shape>, view: Affine, w: u32, h: u32, white: bool) -> Option<tiny_skia::Pixmap> {
    let mut pm = tiny_skia::Pixmap::new(w.max(1), h.max(1))?;
    if white {
        pm.fill(tiny_skia::Color::WHITE);
    }
    curvexa_render::draw_page(&mut pm, &page_of(shapes), view);
    Some(pm)
}

/// The pixels that hold `n`; 125.0000001 is 125, not an empty row more.
pub(crate) fn whole(n: f64) -> u32 {
    (n - 1e-6).ceil() as u32
}

/// A page of nothing but `shapes`.
pub(crate) fn page_of(shapes: Vec<Shape>) -> Page {
    Page { width: 0.0, height: 0.0, layers: vec![Layer { name: String::new(), visible: true, locked: false, shapes }], guides: vec![], name: String::new() }
}

fn texture(ctx: &egui::Context, name: &str, pm: &tiny_skia::Pixmap) -> egui::TextureHandle {
    let img = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
    ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
}

/// Files with these extensions in CorelDRAW 2018's Custom Data `folder`, when it is installed (read only).
pub fn corel_files(folder: &str, exts: &[&str]) -> Vec<std::path::PathBuf> {
    let base = std::path::Path::new(r"C:\Program Files\Corel\CorelDRAW Graphics Suite 2018\Custom Data").join(folder);
    let mut v: Vec<_> = std::fs::read_dir(base).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))).collect();
    v.sort();
    v
}

/// The image's pixels, at most `max` on the long side (for previews).
fn small(b: &Bitmap, max: u32) -> Bitmap {
    let k = (max as f64 / b.w.max(b.h) as f64).min(1.0);
    if k >= 1.0 { b.clone() } else { bitmap::resample(b, ((b.w as f64 * k).round() as u32).max(1), ((b.h as f64 * k).round() as u32).max(1), true) }
}

impl App {
    /// The Adjust window at one of its kinds (see `ADJUSTS`), for the selected picture.
    pub fn open_adjust(&mut self, kind: usize) {
        if self.selected_images().is_empty() {
            self.status = "Select a bitmap first".into();
        } else {
            self.bitmap_dialogs.adjust = Some(AdjustDialog { kind, a: adjust_defaults(kind), before: None, shown: None });
        }
    }

    fn selected_images(&self) -> Vec<Shape> {
        self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).filter(|s| matches!(s.geometry, Geometry::Image { .. })).cloned().collect()
    }

    /// The selected bitmap's area inside the selected four-cornered outline, made rectangular.
    fn correct_perspective(&mut self) -> Result<(), String> {
        let doc = &self.engine.doc;
        let img = self.selected_images().into_iter().next().ok_or("Select a bitmap and a four-cornered outline over it")?;
        let guide = self.sel.iter().filter_map(|&id| doc.find(id)).find(|s| s.id != img.id).ok_or("Also select a four-cornered outline drawn over the bitmap")?;
        // The outline's corners (page space): its nodes, the closing one not repeated.
        let mut pts: Vec<kurbo::Point> = vec![];
        for el in guide.to_path().elements() {
            if let Some(p) = el.end_point() {
                if pts.last().is_none_or(|q: &kurbo::Point| (*q - p).hypot() > 1e-6) {
                    pts.push(p);
                }
            }
        }
        if pts.len() == 5 && (pts[0] - pts[4]).hypot() < 1e-6 {
            pts.pop();
        }
        if pts.len() != 4 {
            return Err(format!("The outline needs exactly four corners (it has {})", pts.len()));
        }
        // Top-left first, then round the centre clockwise (Y down).
        let c = pts.iter().fold(kurbo::Point::ZERO, |a, p| a + p.to_vec2() / 4.0);
        pts.sort_by(|a, b| (a.y - c.y).atan2(a.x - c.x).total_cmp(&(b.y - c.y).atan2(b.x - c.x)));
        let start = (0..4).min_by(|&i, &j| (pts[i].x + pts[i].y).total_cmp(&(pts[j].x + pts[j].y))).unwrap();
        pts.rotate_left(start);
        let Geometry::Image { w, h, .. } = img.geometry else { unreachable!() };
        let b = Bitmap::of(&img).ok_or("unreadable bitmap")?;
        let inv = img.transform.inverse();
        let to_px = |p: kurbo::Point| {
            let q = inv * p;
            (q.x / w * b.w as f64, q.y / h * b.h as f64)
        };
        let quad = [to_px(pts[0]), to_px(pts[1]), to_px(pts[2]), to_px(pts[3])];
        let d = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
        let (ow, oh) = ((d(quad[0], quad[1]) + d(quad[3], quad[2])) / 2.0, (d(quad[0], quad[3]) + d(quad[1], quad[2])) / 2.0);
        if ow < 2.0 || oh < 2.0 {
            return Err("That outline is too small".into());
        }
        let out = bitmap::unwarp(&b, quad, ow.round() as u32, oh.round() as u32);
        // Same pixels per point on the page as the original.
        let k = w / b.w as f64 * img.transform.determinant().abs().sqrt();
        let place = kurbo::Rect::from_points(pts[0], pts[2]).union_pt(pts[1]).union_pt(pts[3]);
        let mut s = Shape::new(Geometry::Image { w: out.w as f64 * k, h: out.h as f64 * k, png: out.png().into() }, kurbo::Affine::translate(place.origin().to_vec2()));
        s.stroke = None;
        let made = self.apply(Command::Batch(vec![Command::DeleteShape { id: guide.id }, Command::Replace { ids: vec![img.id], with: vec![s] }]));
        self.sel = made;
        Ok(())
    }

    /// Every selected bitmap's pixels changed by `f` (same size on the page).
    fn each_bitmap(&mut self, f: impl Fn(&Bitmap) -> Bitmap) {
        let images = self.selected_images();
        if images.is_empty() {
            self.status = "Select a bitmap first".into();
            return;
        }
        let cmds = images
            .iter()
            .filter_map(|s| {
                let Geometry::Image { w, h, .. } = s.geometry else { return None };
                let b = f(&Bitmap::of(s)?);
                Some(Command::SetGeometry { id: s.id, geometry: Geometry::Image { w, h, png: b.png().into() } })
            })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// Prep and Stretch: each selected bitmap grows by `mm` on every side, the edge mirrored
    /// or stretched from the picture, so the picture itself stays where it was.
    fn wrap_edges(&mut self, mm: f64, mirror: bool) {
        let cmds: Vec<Command> = self
            .selected_images()
            .iter()
            .filter_map(|s| {
                let Geometry::Image { w, .. } = s.geometry else { return None };
                let b = Bitmap::of(s)?;
                let k = w / b.w as f64; // the picture's own units per pixel
                let c = s.transform.as_coeffs();
                let scale = c[0].hypot(c[1]).max(1e-9); // page points per picture unit
                let e = (mm * crate::MM / scale / k).round().max(1.0) as u32;
                let out = bitmap::wrap_edges(&b, e, mirror);
                let geometry = Geometry::Image { w: out.w as f64 * k, h: out.h as f64 * k, png: out.png().into() };
                let d = e as f64 * k;
                let by = s.transform * Affine::translate((-d, -d)) * s.transform.inverse();
                Some([Command::SetGeometry { id: s.id, geometry }, Command::Transform { id: s.id, by }])
            })
            .flatten()
            .collect();
        if cmds.is_empty() {
            self.status = "Select a bitmap first".into();
        } else {
            self.apply(Command::Batch(cmds));
        }
    }

    /// The selection drawn into one bitmap at `dpi`, replacing it: all that is seen of it, so with
    /// its outlines and shadows.
    fn convert_to_bitmap(&mut self, dpi: f64) {
        let shapes: Vec<Shape> = self.engine.doc.pages[self.page].layers.iter().flat_map(|l| &l.shapes).filter(|s| self.sel.contains(&s.id)).cloned().collect();
        let ids: Vec<ShapeId> = shapes.iter().map(|s| s.id).collect();
        let Some(bb) = curvexa_render::seen(&page_of(shapes.clone())) else { return };
        // One picture of known scale among them: what comes out keeps it.
        let known: Vec<f64> = shapes.iter().flat_map(scalebar::marked).filter(|m| !m.bar).map(|m| m.per_um).collect();
        let micron = known.first().map(|k| 1.0 / k).filter(|_| known.iter().all(|k| (k / known[0] - 1.0).abs() < 1e-6));
        let k = dpi / 72.0;
        let (w, h) = (whole(bb.width() * k), whole(bb.height() * k));
        if w as u64 * h as u64 > 400_000_000 {
            self.status = "Too large for a bitmap at this resolution".into();
            return;
        }
        let Some(pm) = rasterise(shapes, Affine::scale(k) * Affine::translate(-bb.origin().to_vec2()), w, h, false) else { return };
        let Ok(png) = pm.encode_png() else { return };
        let (pw, ph) = (w as f64 / k, h as f64 / k);
        let mut s = Shape::new(Geometry::Image { w: pw, h: ph, png: png.into() }, Affine::translate(bb.origin().to_vec2()));
        s.stroke = None;
        s.micron = micron;
        let made = self.apply(Command::Replace { ids, with: vec![s] });
        if made.is_empty() {
            return; // The status says why.
        }
        self.sel = made;
        self.status = format!("Converted to a {w} × {h} px bitmap ({dpi:.0} dpi)");
    }

    /// Resolution of each selected bitmap changed by `k`, keeping its size on the page.
    fn resample_by(&mut self, k: f64) {
        self.each_bitmap(|b| bitmap::resample(b, ((b.w as f64 * k).round() as u32).max(1), ((b.h as f64 * k).round() as u32).max(1), true));
    }

    /// The selected bitmaps turned by `deg` inside their frames. They keep their scale on the page
    /// and their middle: the size follows the new pixel count.
    fn straighten(&mut self, deg: f64, crop: bool) {
        let cmds = self
            .selected_images()
            .iter()
            .filter_map(|s| {
                let Geometry::Image { w, h, .. } = s.geometry else { return None };
                let b = Bitmap::of(s)?;
                let k = w / b.w as f64;
                let r = bitmap::rotate(&b, deg, crop);
                let (nw, nh) = (r.w as f64 * k, r.h as f64 * k);
                let mut n = s.clone();
                n.geometry = Geometry::Image { w: nw, h: nh, png: r.png().into() };
                n.transform = s.transform * Affine::translate(((w - nw) / 2.0, (h - nh) / 2.0));
                Some(Command::SetShape { id: s.id, shape: n })
            })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// Transparent edges cut away, the bitmap staying where it was.
    fn crop_bitmaps(&mut self) {
        let cmds = self
            .selected_images()
            .iter()
            .filter_map(|s| {
                let Geometry::Image { w, h, .. } = s.geometry else { return None };
                let b = Bitmap::of(s)?;
                let (t, x0, y0) = bitmap::trim(&b);
                let (sx, sy) = (w / b.w as f64, h / b.h as f64);
                let mut n = s.clone();
                n.geometry = Geometry::Image { w: t.w as f64 * sx, h: t.h as f64 * sy, png: t.png().into() };
                n.transform = s.transform * Affine::translate((x0 as f64 * sx, y0 as f64 * sy));
                Some(Command::SetShape { id: s.id, shape: n })
            })
            .collect();
        self.apply(Command::Batch(cmds));
    }

    /// Traces of the selected bitmaps added over them, selected.
    fn add_traces(&mut self, traces: Vec<(curvexa_core::ShapeId, Shape)>, keep: bool) {
        if traces.is_empty() {
            return;
        }
        let mut cmds = vec![];
        for (id, g) in traces {
            cmds.push(if keep { Command::AddShape { page: self.page, layer: self.layer, shape: g } } else { Command::Replace { ids: vec![id], with: vec![g] } });
        }
        self.sel = self.apply(Command::Batch(cmds));
    }

    /// Quick Trace runs on a worker thread; `poll_trace` adds the result.
    pub fn quick_trace(&mut self) {
        let images = self.selected_images();
        if images.is_empty() || self.tracing.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.status = format!("Tracing {} bitmap(s)...", images.len());
        std::thread::spawn(move || {
            let (mut out, mut note) = (vec![], String::new());
            for s in images {
                match outline::trace_image(&s, &TraceOptions::default()) {
                    Ok((g, t)) => {
                        note = format!("Traced: {}", t.note());
                        out.push((s.id, g));
                    }
                    Err(e) => note = format!("Trace failed: {e}"),
                }
            }
            let _ = tx.send((out, note, true));
        });
        self.tracing = Some(rx);
    }

    pub fn poll_trace(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.tracing else { return };
        match rx.try_recv() {
            Ok((out, note, keep)) => {
                self.tracing = None;
                self.status = note;
                self.add_traces(out, keep);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
            Err(_) => self.tracing = None,
        }
    }

    /// The trace window, for the first bitmap selected.
    fn trace_dialog(&mut self, preset: Preset) {
        if let Some(s) = self.selected_images().first() {
            self.bitmap_dialogs.trace = Some(TraceDialog { id: s.id, preset, o: outline::preset(preset), keep_original: false, shown: None, before: None, copy: None, job: None });
        }
    }

    pub fn bitmaps_menu(&mut self, ui: &mut egui::Ui) {
        let has = !self.selected_images().is_empty();
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Convert to Bitmap (300 dpi)")).clicked() {
            self.convert_to_bitmap(300.0);
        }
        ui.separator();
        let has_trace = has && self.tracing.is_none();
        if ui.add_enabled(has_trace, egui::Button::new("Quick Trace")).on_hover_text("Trace with the Logo settings in one click").clicked() {
            self.quick_trace();
        }
        if ui.add_enabled(has_trace, egui::Button::new("Outline Trace...")).clicked() {
            self.trace_dialog(Preset::Logo);
        }
        if ui.add_enabled(has_trace, egui::Button::new("Centreline Trace...")).on_hover_text("Line art traced down the middle of each stroke").clicked() {
            self.trace_dialog(Preset::Technical);
        }
        ui.separator();
        if ui.add_enabled(has || !self.known_scales().is_empty(), egui::Button::new("Scale Bar...")).on_hover_text("A bar of the right length on pictures from a microscope. Zeiss, FEI/Thermo, JEOL, ImageJ and OME files say how large things in them are; for others, type how much the picture shows").clicked() {
            // Letters a thirtieth of the picture's height, as microscopes have them.
            let high = self.known_scales().first().map(|m| m.area.height()).or_else(|| Some(self.selected_images().first()?.bbox().height()));
            let letters = (high.unwrap_or(240.0) / 30.0).round().clamp(5.0, 72.0);
            let look = scalebar::Look { letters, thick: letters * 0.2, font: self.font.clone(), ..Default::default() };
            self.bitmap_dialogs.scale = Some((look, String::new(), String::new()));
        }
        ui.add_enabled_ui(has, |ui| {
            ui.menu_button("Mode", |ui| {
                if ui.button("Greyscale").clicked() {
                    self.each_bitmap(|b| bitmap::colour_mode(b, &Mode::Greyscale));
                }
                ui.menu_button("Black and White", |ui| {
                    for (d, name) in bitmap::DITHERS {
                        if ui.button(name).clicked() {
                            self.each_bitmap(|b| bitmap::colour_mode(b, &Mode::BlackWhite { dither: d, threshold: 0.5 }));
                        }
                    }
                });
                for n in [2u32, 16, 256] {
                    if ui.button(format!("Paletted ({n} colours)")).clicked() {
                        self.each_bitmap(|b| bitmap::colour_mode(b, &Mode::Paletted { colours: n }));
                    }
                }
                for (name, ink) in [("Duotone (sepia)", [112u8, 66, 20]), ("Duotone (blue)", [0, 56, 168])] {
                    if ui.button(name).clicked() {
                        self.each_bitmap(|b| bitmap::colour_mode(b, &Mode::Duotone { ink }));
                    }
                }
            });
            if ui.button("Filter Gallery...").on_hover_text("Art strokes, creative, distort, texture, contour, colour transform and camera filters, with a preview").clicked() {
                self.bitmap_dialogs.gallery = Some(GalleryDialog { pick: 0, amount: filters::FILTERS[0].2.range().2, shown: None, before: None });
            }
            if ui.button("Image Adjustment Lab...").on_hover_text("Temperature, tint, saturation and tone in one place, with a preview").clicked() {
                self.bitmap_dialogs.lab = Some((bitmap::Lab::default(), None));
            }
            if ui.button("Straighten Image...").clicked() {
                self.bitmap_dialogs.straighten = Some((0.0, true, None));
            }
            if ui.button("Correct Perspective").on_hover_text("Draw a four-cornered outline over the bitmap round what should be a rectangle (a page, a sign, a sample holder), select both, then this").clicked() {
                if let Err(e) = self.correct_perspective() {
                    self.status = e;
                }
            }
            if ui.button("Displace with Map...").on_hover_text("Pixels pushed by a displacement map (the installed maps, when there are any)").clicked() {
                self.bitmap_dialogs.maps = Some((false, corel_files("Displace", &["bmp"]).into_iter().next(), 8.0));
            }
            if ui.button("Canvas with Texture...").on_hover_text("The picture embossed with a canvas or paper texture (the installed ones, when there are any)").clicked() {
                self.bitmap_dialogs.maps = Some((true, corel_files("Canvas", &["bmp"]).into_iter().next(), 0.6));
            }
            if ui.add_enabled(!self.selected_images().is_empty(), egui::Button::new("Mesh Warp...")).on_hover_text("Bend the bitmap by dragging the nodes of a grid over it").clicked() {
                self.bitmap_dialogs.mesh = Some((4, filters::mesh_grid(4), None));
            }
            if ui.button("User Defined (convolution)...").on_hover_text("Your own 5 x 5 filter kernel").clicked() {
                self.bitmap_dialogs.kernel = Some((filters::KERNELS[2].1, 0.0, 0.0));
            }
            if ui.button("Tone Curve...").clicked() {
                self.bitmap_dialogs.tone = Some([0.25, 0.5, 0.75]);
            }
            if ui.button("Duotone (two inks)...").clicked() {
                self.bitmap_dialogs.duotone = Some((curvexa_core::Color::cmyk(1.0, 0.6, 0.0, 0.4), curvexa_core::Color::cmyk(0.0, 0.2, 0.5, 0.0)));
            }
            if ui.button("Adjust...").clicked() {
                self.open_adjust(0);
            }
            if ui.button("Auto Adjust").on_hover_text("Stretches the tones so the darkest parts are black and the lightest white").clicked() {
                self.each_bitmap(bitmap::auto_adjust);
            }
            ui.menu_button("Prep and Stretch", |ui| {
                ui.label("Edges for wrapping a canvas frame");
                let mut mm = self.bitmap_dialogs.wrap.unwrap_or(20.0);
                if ui.add(DragValue::new(&mut mm).range(1.0..=200.0).suffix(" mm")).on_hover_text("Edge width on every side").changed() {
                    self.bitmap_dialogs.wrap = Some(mm);
                }
                if ui.button("Mirror Edges").on_hover_text("The edge is the picture reflected").clicked() {
                    self.wrap_edges(mm, true);
                }
                if ui.button("Stretch Edges").on_hover_text("The edge repeats the picture's outermost pixels").clicked() {
                    self.wrap_edges(mm, false);
                }
            });
            if ui.button("Dust and Scratch").on_hover_text("Removes specks and thin scratches (3 x 3 median)").clicked() {
                self.each_bitmap(bitmap::dust_and_scratch);
            }
            if ui.button("Invert").clicked() {
                self.each_bitmap(|b| bitmap::adjust(b, &Adjust::Invert));
            }
            if ui.button("Desaturate").clicked() {
                self.each_bitmap(|b| bitmap::adjust(b, &Adjust::Desaturate));
            }
            ui.menu_button("Effects", |ui| {
                for (name, e) in [
                    ("Blur", Effect::Blur { radius: 2.0 }),
                    ("Sharpen", Effect::Sharpen { amount: 1.0 }),
                    ("Add Noise", Effect::Noise { amount: 0.1 }),
                    ("Emboss", Effect::Emboss),
                    ("Pixelate", Effect::Pixelate { size: 8 }),
                ] {
                    if ui.button(name).clicked() {
                        self.each_bitmap(|b| bitmap::effect(b, &e));
                    }
                }
            });
            ui.separator();
            if ui.button("Resample: Double Resolution").clicked() {
                self.resample_by(2.0);
            }
            if ui.button("Resample: Halve Resolution").clicked() {
                self.resample_by(0.5);
            }
            if ui.button("Remove Background").on_hover_text("Clears the background connected to the edges, keeping the same colour inside the subject, with soft edges").clicked() {
                self.each_bitmap(|b| bitmap::remove_background(b, 0.08));
            }
            for k in [2u32, 4] {
                if ui.button(format!("Upscale {k}x (enlarge with detail)")).on_hover_text("More pixels, same size on the page: before tracing a small image").clicked() {
                    self.each_bitmap(|b| bitmap::upscale(b, k));
                }
            }
            if ui.button("Colour Mask: Hide Background").on_hover_text("The colour round the edge becomes transparent").clicked() {
                self.each_bitmap(|b| bitmap::colour_mask(b, bitmap::border_colour(b), 0.1));
            }
            if ui.button("Crop to Content").on_hover_text("Cut away transparent edges").clicked() {
                self.crop_bitmaps();
            }
        });
        if let Some(s) = self.selected_images().first() {
            if let (Geometry::Image { w, .. }, Some(b)) = (&s.geometry, Bitmap::of(s)) {
                let scale = s.transform.as_coeffs()[0].hypot(s.transform.as_coeffs()[1]);
                ui.separator();
                ui.weak(format!("{} × {} px, {:.0} dpi", b.w, b.h, b.w as f64 / (w * scale / 72.0)));
            }
        }
    }

    pub fn bitmap_dialogs_ui(&mut self, ctx: &egui::Context) {
        // Another bitmap selected, or the drawing changed (Apply, Undo): every preview is
        // made again from the bitmap as it is now.
        let source = (self.selected_images().first().map(|s| s.id), self.engine.rev());
        if self.bitmap_dialogs.source != Some(source) {
            self.bitmap_dialogs.source = Some(source);
            self.bitmap_dialogs.small = None;
            self.clear_bitmap_previews();
        }
        self.trace_ui(ctx);
        self.adjust_ui(ctx);
        self.gallery_ui(ctx);
        self.tone_ui(ctx);
        self.lab_ui(ctx);
        self.scale_ui(ctx);
    }

    /// The first selected bitmap at most 260 pixels across, and its full width.
    fn small_bitmap(&mut self) -> Option<(std::rc::Rc<Bitmap>, u32)> {
        if self.bitmap_dialogs.small.is_none() {
            let full = self.selected_images().first().and_then(Bitmap::of)?;
            self.bitmap_dialogs.small = Some((small(&full, 260).into(), full.w));
        }
        self.bitmap_dialogs.small.clone()
    }

    /// The pictures of known scale in the selection, in groups and PowerClips too.
    fn known_scales(&self) -> Vec<scalebar::Marked> {
        self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).flat_map(scalebar::marked).filter(|m| !m.bar).collect()
    }

    fn scale_ui(&mut self, ctx: &egui::Context) {
        let Some((mut look, mut long, mut across)) = self.bitmap_dialogs.scale.take() else { return };
        let (mut open, mut make, mut tell) = (true, false, false);
        let known = self.known_scales();
        let images = self.selected_images();
        // A line drawn over the bar that is in the picture already.
        let line = self.sel.iter().filter_map(|&id| self.engine.doc.find(id)).find(|s| matches!(s.geometry, Geometry::Path(_))).cloned();
        crate::ui_style::window("Scale Bar").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            match &known[..] {
                [] if images.is_empty() => drop(ui.label("Select the pictures first.")),
                [] => drop(ui.label("The scale of this picture is not known.")),
                [one] => drop(ui.label(format!("The picture shows {} across.", scalebar::say(one.area.width() / one.per_um)))),
                all => drop(ui.label(format!("{} pictures of known scale: each gets its own bar.", all.len()))),
            }
            if !images.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(if line.is_some() { "The line drawn on it is" } else { "It shows" });
                    ui.add(egui::TextEdit::singleline(&mut across).hint_text("200 µm").desired_width(70.0));
                    ui.label(if line.is_some() { "long" } else { "across" });
                    tell = ui.add_enabled(scalebar::parse(&across).is_some(), egui::Button::new("Set")).clicked();
                });
                if line.is_none() {
                    ui.weak("Or draw a line over the bar in the picture, select both,\nand type how long it is.");
                }
            }
            ui.separator();
            egui::Grid::new("scale bar").num_columns(2).show(ui, |ui| {
                ui.label("Length");
                ui.add(egui::TextEdit::singleline(&mut long).hint_text("fitting").desired_width(70.0));
                ui.end_row();
                ui.label("Corner");
                ui.horizontal(|ui| {
                    for (name, right, top) in [("Top left", false, true), ("Top right", true, true), ("Bottom left", false, false), ("Bottom right", true, false)] {
                        if ui.selectable_label((look.right, look.top) == (right, top), name).clicked() {
                            (look.right, look.top) = (right, top);
                        }
                    }
                });
                ui.end_row();
                ui.label("Colours");
                ui.horizontal(|ui| {
                    let (white, black) = (curvexa_core::Color::cmyk(0.0, 0.0, 0.0, 0.0), curvexa_core::Color::BLACK);
                    for (name, ink, plate) in [("White on black", white, Some(black)), ("Black on white", black, Some(white)), ("White", white, None), ("Black", black, None)] {
                        if ui.selectable_label((look.ink, look.plate) == (ink, plate), name).clicked() {
                            (look.ink, look.plate) = (ink, plate);
                        }
                    }
                });
                ui.end_row();
                ui.label("Letters");
                ui.add(DragValue::new(&mut look.letters).range(0.0..=72.0).speed(0.1).suffix(" pt")).on_hover_text("0 = no letters");
                ui.end_row();
                ui.label("Thickness");
                ui.add(DragValue::new(&mut look.thick).range(0.1..=20.0).speed(0.05).suffix(" pt"));
                ui.end_row();
            });
            let fits = long.trim().is_empty() || scalebar::parse(&long).is_some();
            if !fits {
                ui.weak("Type a length such as 20 µm, 500 nm or 1 mm.");
            }
            make = ui.add_enabled(fits && !known.is_empty(), egui::Button::new("Make Scale Bar")).on_hover_text("Takes the place of a bar made before").clicked();
        });
        if tell {
            let um = scalebar::parse(&across).unwrap_or(1.0);
            self.set_scale(&images, line.as_ref(), um);
        }
        if make {
            look.um = scalebar::parse(&long);
            self.scale_bars(&known, &look);
        }
        if open {
            self.bitmap_dialogs.scale = Some((look, long, across));
        }
    }

    /// Tells the pictures their scale: `um` is what they show across, or how long `line` on them is.
    fn set_scale(&mut self, images: &[Shape], line: Option<&Shape>, um: f64) {
        let cmds = images.iter().filter_map(|s| {
            let Geometry::Image { w, .. } = s.geometry else { return None };
            let own = line.map_or(w, |l| {
                // The line's length on the page, in the picture's own units.
                let b = kurbo::Shape::bounding_box(&(s.transform.inverse() * l.to_path()));
                b.width().hypot(b.height())
            });
            let mut n = s.clone();
            n.micron = Some(um / own).filter(|m| m.is_finite());
            Some(Command::SetShape { id: s.id, shape: n })
        });
        let cmds = cmds.collect();
        self.apply(Command::Batch(cmds));
        self.status = "Scale set".into();
    }

    /// A bar on each of the pictures, in place of those they have.
    fn scale_bars(&mut self, on: &[scalebar::Marked], look: &scalebar::Look) {
        let made: Result<Vec<Shape>, String> = on.iter().map(|p| scalebar::bar(p, look)).collect();
        let made = match made {
            Ok(m) => m,
            Err(e) => return self.status = e,
        };
        let page = &self.engine.doc.pages[self.page];
        let old = page.layers.iter().flat_map(|l| &l.shapes).filter(|s| s.micron.is_some() && matches!(s.geometry, Geometry::Group(_)));
        let old: Vec<ShapeId> = old.filter(|s| on.iter().any(|p| p.area.contains(s.bbox().center()))).map(|s| s.id).collect();
        let n = made.len();
        let mut cmds: Vec<Command> = old.into_iter().map(|id| Command::DeleteShape { id }).collect();
        for (p, shape) in on.iter().zip(made) {
            let (page, layer) = self.locate(p.top).unwrap_or((self.page, self.layer));
            cmds.push(Command::AddShape { page, layer, shape });
        }
        // The pictures stay selected, so that another length or corner can be tried.
        self.apply(Command::Batch(cmds));
        self.status = format!("{n} scale bar{} made", if n == 1 { "" } else { "s" });
    }

    /// Drops every bitmap dialog's cached preview (they are made again on the next frame).
    fn clear_bitmap_previews(&mut self) {
        let d = &mut self.bitmap_dialogs;
        if let Some(a) = &mut d.adjust {
            (a.before, a.shown) = (None, None);
        }
        if let Some(g) = &mut d.gallery {
            (g.before, g.shown) = (None, None);
        }
        if let Some((_, shown)) = &mut d.lab {
            *shown = None;
        }
        if let Some((_, _, shown)) = &mut d.straighten {
            *shown = None;
        }
        if let Some((_, _, tex)) = &mut d.mesh {
            *tex = None;
        }
    }

    fn gallery_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.bitmap_dialogs.gallery.take() else { return };
        let Some((prev, full_w)) = self.small_bitmap() else { return };
        let show = |ctx: &egui::Context, name: &str, b: &Bitmap| tiny_skia::Pixmap::decode_png(&b.png()).ok().map(|pm| texture(ctx, name, &pm));
        if d.before.is_none() {
            d.before = show(ctx, "gallery_before", &prev);
        }
        let (_, _, kind) = filters::FILTERS[d.pick];
        if d.shown.as_ref().is_none_or(|s| s.0 != d.pick || s.1 != d.amount) {
            // The preview works on a small copy; the amount is in pixels of the full image, so scale it.
            let k = prev.w as f64 / full_w as f64;
            let scaled = if kind.in_pixels() { (d.amount * k).max(1.0) } else { d.amount };
            d.shown = show(ctx, "gallery_after", &filters::apply(&prev, kind, scaled)).map(|t| (d.pick, d.amount, t));
        }
        let (mut open, mut apply) = (true, false);
        crate::ui_style::window("Filter Gallery").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    ui.set_width(150.0);
                    let mut family = "";
                    for (i, (fam, name, _)) in filters::FILTERS.iter().enumerate() {
                        if *fam != family {
                            ui.label(egui::RichText::new(*fam).strong());
                            family = fam;
                        }
                        if ui.selectable_label(d.pick == i, format!("  {name}")).clicked() && d.pick != i {
                            d.pick = i;
                            d.amount = filters::FILTERS[i].2.range().2;
                        }
                    }
                });
                for t in [&d.before, &d.shown.as_ref().map(|s| s.2.clone())].into_iter().flatten() {
                    ui.add(egui::Image::new((t.id(), t.size_vec2())));
                }
            });
            let (lo, hi, _, what) = kind.range();
            ui.add(Slider::new(&mut d.amount, lo..=hi).text(what));
            apply = ui.button("Apply").clicked();
        });
        if apply {
            let amount = d.amount;
            self.each_bitmap(|b| filters::apply(b, kind, amount));
            d.before = None;
            d.shown = None;
        }
        if open {
            self.bitmap_dialogs.gallery = Some(d);
        }
    }

    fn lab_ui(&mut self, ctx: &egui::Context) {
        if self.bitmap_dialogs.lab.is_none() && self.bitmap_dialogs.straighten.is_none() {
            return;
        }
        let Some((prev, _)) = self.small_bitmap() else {
            self.bitmap_dialogs.lab = None;
            self.bitmap_dialogs.straighten = None;
            return;
        };
        let show = |ctx: &egui::Context, name: &str, b: &Bitmap| tiny_skia::Pixmap::decode_png(&b.png()).ok().map(|pm| texture(ctx, name, &pm));
        if let Some((mut s, mut shown)) = self.bitmap_dialogs.lab.take() {
            if shown.as_ref().is_none_or(|x| x.0 != s) {
                shown = show(ctx, "lab", &bitmap::lab(&prev, &s)).map(|t| (s, t));
            }
            let (mut open, mut apply) = (true, false);
            crate::ui_style::window("Image Adjustment Lab").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        for (name, v) in [("Temperature", &mut s.temperature), ("Tint", &mut s.tint), ("Saturation", &mut s.saturation), ("Brightness", &mut s.brightness), ("Contrast", &mut s.contrast), ("Highlights", &mut s.highlights), ("Shadows", &mut s.shadows), ("Mid-tones", &mut s.midtones)] {
                            ui.add(Slider::new(v, -1.0..=1.0).text(name));
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Reset").clicked() {
                                s = bitmap::Lab::default();
                            }
                            apply = ui.button("Apply").clicked();
                        });
                    });
                    if let Some((_, t)) = &shown {
                        ui.add(egui::Image::new((t.id(), t.size_vec2())));
                    }
                });
            });
            if apply {
                self.each_bitmap(|b| bitmap::lab(b, &s));
            } else if open {
                self.bitmap_dialogs.lab = Some((s, shown));
            }
        }
        if let Some((mut deg, mut crop, mut shown)) = self.bitmap_dialogs.straighten.take() {
            if shown.as_ref().is_none_or(|x| x.0 != (deg, crop)) {
                shown = show(ctx, "straighten", &bitmap::rotate(&prev, deg, crop)).map(|t| ((deg, crop), t));
            }
            let (mut open, mut apply) = (true, false);
            crate::ui_style::window("Straighten Image").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
                ui.add(Slider::new(&mut deg, -45.0..=45.0).step_by(0.1).text("degrees"));
                ui.checkbox(&mut crop, "Crop the empty corners away");
                if let Some((_, t)) = &shown {
                    ui.add(egui::Image::new((t.id(), t.size_vec2())));
                }
                apply = ui.button("Apply").clicked();
            });
            if apply {
                self.straighten(deg, crop);
            } else if open {
                self.bitmap_dialogs.straighten = Some((deg, crop, shown));
            }
        }
    }

    fn tone_ui(&mut self, ctx: &egui::Context) {
        if let Some(mut pts) = self.bitmap_dialogs.tone.take() {
            let (mut open, mut apply, mut crv) = (true, false, None::<std::path::PathBuf>);
            crate::ui_style::window("Tone Curve").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                // The curve, drawn as it will map input (across) to output (up).
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(160.0), egui::Sense::hover());
                let p = ui.painter();
                p.rect_stroke(rect, 0.0, (1.0, Color32::GRAY), egui::StrokeKind::Inside);
                p.line_segment([rect.left_bottom(), rect.right_top()], (1.0, Color32::from_gray(200)));
                let curve = [(0.25, pts[0]), (0.5, pts[1]), (0.75, pts[2])];
                let line: Vec<egui::Pos2> = (0..=64).map(|i| {
                    let x = i as f64 / 64.0;
                    let y = filters::curve_at(&[(0.0, 0.0), curve[0], curve[1], curve[2], (1.0, 1.0)], x);
                    egui::pos2(rect.left() + x as f32 * rect.width(), rect.bottom() - y as f32 * rect.height())
                }).collect();
                p.add(egui::Shape::line(line, (2.0, Color32::BLACK)));
                for (name, v) in ["Shadows", "Mid-tones", "Highlights"].iter().zip(pts.iter_mut()) {
                    ui.add(Slider::new(v, 0.0..=1.0).text(*name));
                }
                ui.horizontal(|ui| {
                    apply = ui.button("Apply").clicked();
                    if ui.button("Reset").clicked() {
                        pts = [0.25, 0.5, 0.75];
                    }
                    ui.menu_button("Presets", |ui| {
                        // CorelDRAW's own tone curves, when it is installed, and any .crv file.
                        for f in corel_files("Tonecrve", &["crv"]) {
                            if ui.button(f.file_stem().unwrap_or_default().to_string_lossy()).clicked() {
                                crv = Some(f);
                            }
                        }
                        if ui.button("Other .crv file...").clicked() {
                            crv = rfd::FileDialog::new().add_filter("Tone curve", &["crv"]).pick_file();
                        }
                    });
                });
            });
            if let Some(f) = crv {
                match std::fs::read(&f).ok().and_then(|b| filters::read_crv(&b)) {
                    Some(t) => self.each_bitmap(|b| filters::apply_crv(b, &t)),
                    None => self.status = format!("{} is not a tone curve file", f.display()),
                }
            }
            if apply {
                let curve = [(0.25, pts[0]), (0.5, pts[1]), (0.75, pts[2])];
                self.each_bitmap(|b| filters::tone_curve(b, &curve));
            }
            if open {
                self.bitmap_dialogs.tone = Some(pts);
            }
        }
        if let Some((canvas, mut file, mut amount)) = self.bitmap_dialogs.maps.take() {
            let (mut open, mut apply) = (true, false);
            crate::ui_style::window(if canvas { "Canvas with Texture" } else { "Displace with Map" }).collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                let shown = file.as_ref().and_then(|f| f.file_stem()).map_or("(choose)".to_string(), |s| s.to_string_lossy().into_owned());
                egui::ComboBox::from_id_salt("mapfile").selected_text(shown).show_ui(ui, |ui| {
                    for f in corel_files(if canvas { "Canvas" } else { "Displace" }, &["bmp"]) {
                        let name = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        if ui.selectable_label(file.as_ref() == Some(&f), name).clicked() {
                            file = Some(f);
                        }
                    }
                    if ui.selectable_label(false, "Other image...").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("Images", &["bmp", "png", "jpg", "tif", "tiff"]).pick_file() {
                            file = Some(f);
                        }
                    }
                });
                if canvas {
                    ui.add(Slider::new(&mut amount, 0.0..=2.0).text("Relief"));
                } else {
                    ui.add(Slider::new(&mut amount, 0.0..=60.0).text("Scale (px)"));
                }
                apply = ui.add_enabled(file.is_some(), egui::Button::new("Apply")).clicked();
            });
            if apply {
                match file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| Bitmap::decode(&b).ok()) {
                    Some(map) if canvas => self.each_bitmap(|b| filters::canvas_texture(b, &map, amount)),
                    Some(map) => self.each_bitmap(|b| filters::displace_map(b, &map, amount)),
                    None => self.status = "Could not read that map".into(),
                }
            }
            if open {
                self.bitmap_dialogs.maps = Some((canvas, file, amount));
            }
        }
        if let Some((mut n, mut nodes, mut tex)) = self.bitmap_dialogs.mesh.take() {
            let (mut open, mut apply) = (true, false);
            if tex.is_none() {
                let pic = self.selected_images().into_iter().find_map(|s| match &s.geometry {
                    Geometry::Image { png, .. } => Bitmap::decode(png).ok(),
                    _ => None,
                });
                if let Some(b) = pic.map(|b| small(&b, 360)) {
                    let img = egui::ColorImage::from_rgba_unmultiplied([b.w as usize, b.h as usize], &b.rgba);
                    tex = Some(ctx.load_texture("meshwarp", img, egui::TextureOptions::LINEAR));
                }
            }
            crate::ui_style::window("Mesh Warp").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Grid");
                    let before = n;
                    ui.add(DragValue::new(&mut n).range(1..=10).suffix(" cells"));
                    if n != before || ui.button("Reset").clicked() {
                        nodes = filters::mesh_grid(n);
                    }
                });
                let Some(t) = &tex else {
                    ui.label("Select a bitmap");
                    return;
                };
                let size = t.size_vec2();
                let (r, painter) = ui.allocate_painter(size, egui::Sense::hover());
                painter.image(t.id(), r.rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                let to_screen = |p: (f64, f64)| r.rect.min + egui::vec2(p.0 as f32 * size.x, p.1 as f32 * size.y);
                let line = egui::Stroke::new(1.0, egui::Color32::from_rgb(0, 140, 255));
                for j in 0..=n {
                    for i in 0..=n {
                        let a = to_screen(nodes[j * (n + 1) + i]);
                        if i < n {
                            painter.line_segment([a, to_screen(nodes[j * (n + 1) + i + 1])], line);
                        }
                        if j < n {
                            painter.line_segment([a, to_screen(nodes[(j + 1) * (n + 1) + i])], line);
                        }
                    }
                }
                for (k, node) in nodes.iter_mut().enumerate() {
                    let at = to_screen(*node);
                    let resp = ui.interact(egui::Rect::from_center_size(at, egui::vec2(12.0, 12.0)), egui::Id::unique(("meshwarp", k)), egui::Sense::drag());
                    if resp.dragged() {
                        let d = resp.drag_delta();
                        *node = (node.0 + (d.x / size.x) as f64, node.1 + (d.y / size.y) as f64);
                    }
                    let c = if resp.hovered() || resp.dragged() { egui::Color32::YELLOW } else { egui::Color32::WHITE };
                    painter.circle(at, 4.0, c, line);
                }
                ui.weak("Drag the nodes; the picture follows them when you apply.");
                apply = ui.button("Apply").clicked();
            });
            if apply {
                let nodes2 = nodes.clone();
                self.each_bitmap(|b| filters::mesh_warp(b, n, &nodes2));
                tex = None;
                nodes = filters::mesh_grid(n);
            }
            if open {
                self.bitmap_dialogs.mesh = Some((n, nodes, tex));
            }
        }
        if let Some((mut k, mut div, mut off)) = self.bitmap_dialogs.kernel.take() {
            let (mut open, mut apply) = (true, false);
            crate::ui_style::window("User Defined").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (name, preset) in filters::KERNELS {
                        if ui.small_button(*name).clicked() {
                            k = *preset;
                        }
                    }
                });
                egui::Grid::new("kernel").show(ui, |ui| {
                    for j in 0..5 {
                        for i in 0..5 {
                            ui.add(DragValue::new(&mut k[j * 5 + i]).speed(0.1).range(-100.0..=100.0));
                        }
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Divide by");
                    ui.add(DragValue::new(&mut div).speed(0.1)).on_hover_text("0 = the sum of the kernel");
                    ui.label("Add");
                    ui.add(DragValue::new(&mut off).range(-255.0..=255.0));
                });
                apply = ui.button("Apply").clicked();
            });
            if apply {
                self.each_bitmap(|b| filters::convolve(b, &k, div, off));
            }
            if open {
                self.bitmap_dialogs.kernel = Some((k, div, off));
            }
        }
        if let Some((mut dark, mut light)) = self.bitmap_dialogs.duotone.take() {
            let (mut open, mut apply) = (true, false);
            crate::ui_style::window("Duotone").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Dark ink");
                    crate::edit_ui::cmyk_edit(ui, &mut dark);
                });
                ui.horizontal(|ui| {
                    ui.label("Light ink");
                    crate::edit_ui::cmyk_edit(ui, &mut light);
                });
                apply = ui.button("Apply").clicked();
            });
            if apply {
                let (d, l) = (rgb8(dark), rgb8(light));
                self.each_bitmap(|b| filters::duotone(b, d, l));
            }
            if open {
                self.bitmap_dialogs.duotone = Some((dark, light));
            }
        }
    }

    fn adjust_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.bitmap_dialogs.adjust.take() else { return };
        // Live preview on a small copy of the first selected bitmap, as in the Filter Gallery.
        let Some((prev, _)) = self.small_bitmap() else { return };
        {
            let show = |name: &str, b: &Bitmap| tiny_skia::Pixmap::decode_png(&b.png()).ok().map(|pm| texture(ctx, name, &pm));
            if d.before.is_none() {
                d.before = show("adjust_before", &prev);
            }
            if d.shown.as_ref().is_none_or(|x| x.0 != d.kind || x.1 != d.a) {
                let after = bitmap::adjust(&prev, &adjust_of(d.kind, d.a));
                d.shown = show("adjust_after", &after).map(|t| (d.kind, d.a, t));
            }
        }
        let (mut open, mut apply) = (true, false);
        crate::ui_style::window("Adjust Bitmap").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            if let (Some(b), Some((_, _, a))) = (&d.before, &d.shown) {
                ui.horizontal(|ui| {
                    for (t, label) in [(b, "Before"), (a, "After")] {
                        ui.vertical(|ui| {
                            ui.weak(label);
                            ui.image((t.id(), t.size_vec2()));
                        });
                    }
                });
            }
            ComboBox::from_id_salt("adjust_kind").selected_text(ADJUSTS[d.kind]).show_ui(ui, |ui| {
                for (i, n) in ADJUSTS.iter().enumerate() {
                    if ui.selectable_label(i == d.kind, *n).clicked() {
                        (d.kind, d.a) = (i, adjust_defaults(i));
                    }
                }
            });
            let labels: &[(&str, f64, f64)] = match d.kind {
                0 => &[("Brightness", -1.0, 1.0), ("Contrast", -1.0, 1.0)],
                1 => &[("Black point", 0.0, 1.0), ("White point", 0.0, 1.0), ("Gamma", 0.1, 4.0)],
                2 => &[("Hue (°)", -180.0, 180.0), ("Saturation", -1.0, 1.0), ("Lightness", -1.0, 1.0)],
                3 => &[("Cyan – red", -1.0, 1.0), ("Magenta – green", -1.0, 1.0), ("Yellow – blue", -1.0, 1.0)],
                4 => &[("Levels", 2.0, 32.0)],
                6 => &[("Colours (0 reds, 1 yellows, 2 greens, 3 cyans, 4 blues, 5 magentas)", 0.0, 5.0), ("Saturation", -1.0, 1.0), ("Lightness", -1.0, 1.0)],
                7 => &[("Red", -2.0, 2.0), ("Green", -2.0, 2.0), ("Blue", -2.0, 2.0)],
                8 => &[("Clip (share of pixels at each end)", 0.0, 0.2)],
                _ => &[("Level", 0.0, 1.0)],
            };
            for (i, (name, lo, hi)) in labels.iter().enumerate() {
                ui.add(Slider::new(&mut d.a[i], *lo..=*hi).text(*name));
            }
            apply = ui.button("Apply").clicked();
        });
        if apply {
            let a = adjust_of(d.kind, d.a);
            self.each_bitmap(|b| bitmap::adjust(b, &a));
            (d.before, d.shown) = (None, None);
        }
        if open {
            self.bitmap_dialogs.adjust = Some(d);
        }
    }

    fn trace_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.bitmap_dialogs.trace.take() else { return };
        let Some(image) = self.engine.doc.find(d.id).cloned() else { return };
        // Most bitmaps as they are (thin lines go when they are made smaller), large ones less so to keep up.
        if d.copy.is_none() {
            d.copy = Bitmap::of(&image).map(|b| small(&b, 1600).into());
        }
        let Some(prev) = d.copy.clone() else { return };
        if d.before.is_none() {
            let pm = tiny_skia::Pixmap::decode_png(&small(&prev, 800).png()).ok();
            d.before = pm.map(|pm| texture(ctx, "trace_before", &pm));
        }
        let dragging = ctx.input(|i| i.pointer.any_down());
        // The preview traces on a worker thread, so the dialog stays responsive; a
        // result for options since changed is shown, then traced again.
        if let Some((o, rx)) = &d.job {
            match rx.try_recv() {
                Ok(r) => {
                    if let Some((pm, colours, nodes)) = r {
                        d.shown = Some((*o, texture(ctx, "trace_after", &pm), colours, nodes));
                    }
                    d.job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                Err(_) => d.job = None,
            }
        }
        if !dragging && d.job.is_none() && d.shown.as_ref().is_none_or(|s| s.0 != d.o) {
            let (tx, rx) = std::sync::mpsc::channel();
            let (o, prev) = (d.o, prev.clone());
            std::thread::spawn(move || {
                let r = outline::trace(&prev, &o).ok().and_then(|t| {
                    let (colours, nodes) = (t.colours.clone(), t.nodes);
                    let k = (800.0 / prev.w.max(prev.h) as f64).min(1.0);
                    rasterise(t.shapes, Affine::scale(k), (prev.w as f64 * k).round() as u32, (prev.h as f64 * k).round() as u32, true).map(|pm| (pm, colours, nodes))
                });
                let _ = tx.send(r);
            });
            d.job = Some((d.o, rx));
        }
        let (mut open, mut ok, mut drop_colour) = (true, false, None);
        crate::ui_style::window("Trace Bitmap").collapsible(false).resizable(true).default_width(760.0).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Preset");
                let name = outline::PRESETS.iter().find(|p| p.0 == d.preset).map_or("", |p| p.1);
                ComboBox::from_id_salt("trace_preset").selected_text(name).show_ui(ui, |ui| {
                    for (p, n) in outline::PRESETS {
                        if ui.selectable_label(p == d.preset, n).clicked() {
                            (d.preset, d.o) = (p, outline::preset(p));
                        }
                    }
                });
            });
            ui.columns(2, |c| {
                let fit = |ui: &egui::Ui| {
                    let wmax = ui.available_width();
                    let k = (wmax / prev.w as f32).min(320.0 / prev.h as f32);
                    Vec2::new(prev.w as f32 * k, prev.h as f32 * k)
                };
                c[0].horizontal(|ui| ui.label("Before"));
                if let Some(t) = &d.before {
                    let sz = fit(&c[0]);
                    c[0].image((t.id(), sz));
                }
                c[1].horizontal(|ui| {
                    ui.label("After");
                    if d.job.is_some() {
                        ui.add(egui::Spinner::new().size(12.0));
                    }
                });
                if let Some((_, t, _, _)) = &d.shown {
                    let sz = fit(&c[1]);
                    c[1].image((t.id(), sz));
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.o.centreline, "Centreline").on_hover_text("Lines down the middle of each stroke, instead of shapes round their edges");
                ui.checkbox(&mut d.o.mono, "Black and white");
                if d.o.mono {
                    ui.add(Slider::new(&mut d.o.threshold, 0.05..=0.95).text("Threshold"));
                } else {
                    ui.add(Slider::new(&mut d.o.colours, 0..=256).text("Colours (0 = automatic)"));
                }
            });
            ui.add(Slider::new(&mut d.o.detail, 0.0..=1.0).text("Detail"));
            ui.add(Slider::new(&mut d.o.smoothing, 0.0..=1.0).text("Smoothing"));
            ui.add(Slider::new(&mut d.o.corners, 0.0..=1.0).text("Corner smoothness"));
            ui.horizontal(|ui| {
                let mut remove = d.o.background != Background::Keep;
                if ui.checkbox(&mut remove, "Remove background").changed() {
                    d.o.background = if remove { Background::Auto } else { Background::Keep };
                }
                let mut overlap = !d.o.stacked;
                if ui.checkbox(&mut overlap, "Remove object overlap").changed() {
                    d.o.stacked = !overlap;
                }
                ui.checkbox(&mut d.o.merge, "Merge objects of the same colour");
                ui.add_enabled(!d.o.merge, egui::Checkbox::new(&mut d.o.group, "Group objects by colour"));
            });
            if let Some((_, _, colours, nodes)) = &d.shown {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{} colour{}, {nodes} nodes:", colours.len(), if colours.len() == 1 { "" } else { "s" }));
                    for c in colours {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::click());
                        ui.painter().rect_filled(r, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                        if resp.on_hover_text("Click to leave this colour out of the trace").clicked() {
                            drop_colour = Some(*c);
                        }
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.keep_original, "Keep the original bitmap");
                ok = ui.button("OK").clicked();
            });
        });
        // Limitation: one left-out colour at a time (it replaces the background setting); a list if users need several.
        if let Some(c) = drop_colour {
            d.o.background = Background::Colour(c);
        }
        if ok && self.tracing.is_some() {
            self.status = "A trace is still running".into();
        } else if ok {
            // The full-size trace runs on a worker thread; `poll_trace` adds it.
            let (tx, rx) = std::sync::mpsc::channel();
            let (o, keep) = (d.o, d.keep_original);
            self.status = "Tracing...".into();
            std::thread::spawn(move || {
                let r = match outline::trace_image(&image, &o) {
                    Ok((g, t)) => (vec![(image.id, g)], format!("Traced: {}", t.note()), keep),
                    Err(e) => (vec![], format!("Trace failed: {e}"), true),
                };
                let _ = tx.send(r);
            });
            self.tracing = Some(rx);
            return;
        }
        if open {
            self.bitmap_dialogs.trace = Some(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correct_perspective_replaces_bitmap_and_outline() {
        let mut app = App::default();
        let b = Bitmap { w: 100, h: 100, rgba: vec![200; 100 * 100 * 4] };
        // Drawn at twice its own size: the result has the size seen on the page.
        let mut img = Shape::new(Geometry::Image { w: 50.0, h: 50.0, png: b.png().into() }, kurbo::Affine::scale(2.0));
        img.stroke = None;
        let i = app.apply(Command::AddShape { page: 0, layer: 0, shape: img })[0];
        let quad = kurbo::BezPath::from_svg("M70 20 L90 80 L10 80 L30 20 Z").unwrap();
        let q = app.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Path(quad), kurbo::Affine::IDENTITY) })[0];
        app.sel = vec![i, q];
        app.correct_perspective().unwrap();
        assert_eq!(app.engine.doc.shapes().count(), 1);
        let s = app.engine.doc.find(app.sel[0]).unwrap();
        let Geometry::Image { w, h, .. } = s.geometry else { panic!() };
        assert!((w - 60.0).abs() < 1.0 && (h - 63.2).abs() < 1.0, "{w} x {h}");
    }

    #[test]
    fn what_takes_an_objects_place_lies_where_it_lay() {
        let order = |app: &App| app.engine.doc.pages[0].layers[0].shapes.iter().map(|s| s.id).collect::<Vec<_>>();
        let steps = |app: &App| app.engine.history().0.len();
        let square = |x: f64, size: f64| Shape { fill: curvexa_core::Fill::Solid(curvexa_core::Color::BLACK), ..Shape::new(Geometry::Rect { w: size, h: size, radius: 0.0 }, Affine::translate((x, x))) };
        let start = || {
            let mut app = App::default();
            let mut ids = vec![];
            for (x, size) in [(0.0, 100.0), (20.0, 40.0), (30.0, 40.0)] {
                ids.extend(app.apply(Command::AddShape { page: 0, layer: 0, shape: square(x, size) }));
            }
            (app, ids)
        };
        // Into a bitmap: under what lay over it, and with its thick outline whole.
        let (mut app, ids) = start();
        app.apply(Command::SetStroke { id: ids[1], stroke: Some(curvexa_core::Stroke::solid(curvexa_core::Color::BLACK, 10.0)) });
        app.sel = vec![ids[1]];
        let n = steps(&app);
        app.convert_to_bitmap(72.0);
        assert_eq!((order(&app), steps(&app)), (vec![ids[0], app.sel[0], ids[2]], n + 1));
        let b = app.engine.doc.find(app.sel[0]).unwrap().bbox();
        assert!((b.x0 - 15.0).abs() < 0.1 && (b.width() - 50.0).abs() < 1.1, "{b:?}");
        // Repeat must not take the next object away.
        app.sel = vec![ids[2]];
        app.repeat();
        assert!(app.status.contains("cannot be repeated"), "{}", app.status);
        assert!(app.engine.doc.find(ids[2]).is_some() && steps(&app) == n + 1);
        // Broken apart or its outline made an object: all of it stays under the top one.
        let (mut app, ids) = start();
        app.sel = vec![ids[1]];
        app.outline_to_object();
        let o = order(&app);
        assert!(o.len() == 4 && o[..2] == ids[..2] && o[2] == app.sel[0] && o[3] == ids[2], "{o:?}");
        app.break_apart();
        let o = order(&app);
        assert!(o.len() == 5 && o[2..4] == app.sel[..] && o[4] == ids[2], "{o:?}");
        // Cropped with a picture in the middle: one step, the order as it was, the picture in a frame.
        let (mut app, ids) = start();
        let png: std::sync::Arc<[u8]> = Bitmap { w: 4, h: 4, rgba: vec![9; 64] }.png().into();
        app.apply(Command::SetGeometry { id: ids[1], geometry: Geometry::Image { w: 40.0, h: 40.0, png } });
        let n = steps(&app);
        app.crop_to(kurbo::Rect::new(10.0, 10.0, 50.0, 50.0));
        let o = order(&app);
        assert!(o.len() == 3 && o[0] == ids[0] && o[2] == ids[2] && steps(&app) == n + 1, "{o:?}");
        assert!(matches!(&app.engine.doc.find(o[1]).unwrap().geometry, Geometry::Clip { contents, .. } if contents[0].id == ids[1]));
        assert_eq!(app.engine.doc.bbox_of(&o).unwrap(), kurbo::Rect::new(10.0, 10.0, 50.0, 50.0));
        // A symbol and a table made of it lie there too.
        let (mut app, ids) = start();
        let made = app.apply(Command::CreateSymbol { name: String::new(), ids: vec![ids[1]] });
        assert_eq!(order(&app), vec![ids[0], made[1], ids[2]]);
        let table = curvexa_core::library::Table::from_cells(0, vec![vec!["a".into(), "b".into()]], "Arial", 10.0);
        let t = app.apply(Command::InsertTable { page: 0, layer: 0, at: Default::default(), table, instead: Some(made[1]) });
        assert_eq!(order(&app), vec![ids[0], t[0], ids[2]]);
        assert!(app.engine.doc.tables.iter().any(|x| x.id == t[0]));
    }

    /// A group combined keeps a look, all its levels come off in one step, and text comes apart in place.
    #[test]
    fn groups_and_text_come_apart() {
        let mut app = App::default();
        let red = curvexa_core::Fill::Solid(curvexa_core::Color::Rgb { r: 1.0, g: 0.0, b: 0.0 });
        let mut ids = vec![];
        for x in [0.0, 30.0, 60.0] {
            let s = Shape { fill: red.clone(), ..Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((x, 0.0))) };
            ids.extend(app.apply(Command::AddShape { page: 0, layer: 0, shape: s }));
        }
        let inner = app.apply(Command::Group { ids: ids[..2].to_vec() })[0];
        let outer = app.apply(Command::Group { ids: vec![inner, ids[2]] })[0];
        let before = app.engine.doc.clone();
        app.sel = vec![outer];
        app.combine();
        let one = app.engine.doc.find(outer).unwrap();
        assert_eq!((&one.fill, curvexa_core::edit::subpaths(&one.to_path()).len()), (&red, 3));
        app.undo();
        assert_eq!(app.engine.doc, before);
        app.ungroup_all();
        app.sel.sort();
        assert_eq!(app.sel, ids);
        app.undo();
        assert_eq!(app.engine.doc, before, "one step");
        // One plain object is not combined, and that is said.
        app.undo();
        app.undo();
        app.sel = vec![ids[0]];
        app.combine();
        assert!(app.status.contains("at least two") && matches!(app.engine.doc.find(ids[0]).unwrap().geometry, Geometry::Rect { .. }));
        // A picture keeps its contents, whatever is asked of it.
        let png: std::sync::Arc<[u8]> = Bitmap { w: 4, h: 4, rgba: vec![9; 64] }.png().into();
        app.apply(Command::SetGeometry { id: ids[0], geometry: Geometry::Image { w: 40.0, h: 40.0, png } });
        let kept = app.engine.doc.clone();
        app.make_media(curvexa_core::media::Media::Calligraphic { width: 4.0, angle: 45.0 });
        app.set_lens(Some(curvexa_core::lens::Lens::Invert));
        app.envelope(true);
        app.distort(Some(curvexa_core::distort::Distortion::PushPull { amplitude: 0.2 }));
        app.add_perspective(None);
        app.make_revolve();
        app.break_apart();
        assert_eq!(app.engine.doc, kept);
        assert!(app.status.contains("nothing here"), "{}", app.status);
        // Frames that share a text are not taken apart; a new one is made in one step.
        let para = curvexa_core::text::Para { frame_height: 30.0, ..Default::default() };
        let text = Shape::new(Geometry::Text { text: "one two three four five six".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: Default::default(), wrap: Some(60.0), para }, Affine::translate((100.0, 100.0)));
        let t = app.apply(Command::AddShape { page: 0, layer: 0, shape: text })[0];
        let n = app.engine.history().0.len();
        app.flow_into_new_frame(t);
        assert_eq!((app.engine.history().0.len(), app.engine.doc.text_links.as_slice()), (n + 1, &[(t, app.sel[0])][..]));
        app.sel = vec![t];
        app.break_apart();
        assert!(app.status.contains("Unlink") && app.engine.doc.find(t).is_some());
    }

    #[test]
    fn scaled_pictures_keep_their_size_and_get_scale_bars() {
        let mut app = App::default();
        let b = Bitmap { w: 100, h: 80, rgba: vec![120; 32000] };
        // 100 units across, drawn at half size.
        let img = Shape::new(Geometry::Image { w: 100.0, h: 80.0, png: b.png().into() }, Affine::translate((50.0, 50.0)) * Affine::scale(0.5));
        let id = app.apply(Command::AddShape { page: 0, layer: 0, shape: img })[0];
        app.sel = vec![id];
        app.straighten(0.0, true);
        let at = app.engine.doc.find(id).unwrap().bbox();
        assert!((at.width() - 50.0).abs() < 0.6 && (at.center() - kurbo::Point::new(75.0, 70.0)).hypot() < 0.6, "{at:?}");

        // A line 10 points long on the page is 40 µm: the picture shows 200 µm.
        let mut line = kurbo::BezPath::new();
        line.move_to((60.0, 60.0));
        line.line_to((70.0, 60.0));
        let line = app.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Path(line), Affine::IDENTITY) })[0];
        let of = |app: &App, id| app.engine.doc.find(id).unwrap().clone();
        let (picture, l) = (of(&app, id), of(&app, line));
        app.set_scale(&[picture], Some(&l), 40.0);
        let known = app.known_scales();
        assert!((known[0].area.width() / known[0].per_um - 200.0).abs() < 2.5);
        let n = app.engine.doc.shapes().count();
        let look = scalebar::Look { um: Some(50.0), ..Default::default() };
        app.scale_bars(&known, &look);
        app.scale_bars(&known, &scalebar::Look { um: Some(20.0), ..look.clone() });
        assert_eq!(app.engine.doc.shapes().count(), n + 1, "the second takes the place of the first");
        app.scale_bars(&known, &scalebar::Look { um: Some(500.0), ..look });
        assert!(app.status.contains("longer than the picture"), "{}", app.status);
        // Drawn into one bitmap at half the resolution, the scale stays.
        app.convert_to_bitmap(36.0);
        let all = app.known_scales();
        assert!((all[0].per_um / known[0].per_um - 1.0).abs() < 1e-6);
    }
}
