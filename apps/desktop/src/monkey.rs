//! A test that uses Curvexa as a monkey would: random clicks on whatever is on screen, drags,
//! keys and typing, with no window. File dialogs and questions answer themselves.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! Run with `CURVEXA_FENCED=1 cargo test -p curvexa monkey -- --ignored --nocapture`, and the
//! settings and home folders pointed at an empty folder. CURVEXA_MONKEY=first,last picks the seeds.

use crate::App;
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

thread_local! {
    static RANDOM: Cell<u64> = const { Cell::new(1) };
    static LOG: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
}

fn random(n: usize) -> usize {
    let mut x = RANDOM.get();
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    RANDOM.set(x);
    (x >> 16) as usize % n.max(1)
}

fn note(s: String) {
    println!("{s}");
    LOG.with_borrow_mut(|l| l.push(s));
}

fn folder() -> PathBuf {
    let d = std::env::temp_dir().join("curvexa-monkey");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A copy of one of the project's files, as the monkey also saves.
fn sample(file: &str) -> PathBuf {
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(file);
    let to = folder().join(from.file_name().unwrap());
    std::fs::copy(&from, &to).unwrap();
    to
}

/// Stands in for the file dialogs: cancels, or answers with a sample or a test folder.
#[derive(Default)]
pub struct FileDialog {
    name: String,
}

impl FileDialog {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add_filter<S: ToString>(self, _: impl Into<String>, _: &[S]) -> Self {
        self
    }
    pub fn set_file_name(self, name: impl Into<String>) -> Self {
        FileDialog { name: name.into() }
    }
    pub fn set_directory(self, _: impl AsRef<std::path::Path>) -> Self {
        self
    }
    pub fn pick_file(self) -> Option<PathBuf> {
        let files = ["packaging/store/demo/poster.cvx", "packaging/store/demo/package.cvx", "assets/curvexa-256.png", "crates/io/tests/data/picture.emf", "crates/io/tests/data/pantone286.cdr", "plugins/crop_marks.rhai", "Cargo.toml"];
        let p = (random(3) > 0).then(|| sample(files[random(files.len())]));
        note(format!("  picked {p:?}"));
        p
    }
    pub fn pick_files(self) -> Option<Vec<PathBuf>> {
        self.pick_file().map(|p| vec![p])
    }
    pub fn pick_folder(self) -> Option<PathBuf> {
        (random(3) > 0).then(folder)
    }
    pub fn save_file(self) -> Option<PathBuf> {
        let p = (random(3) > 0).then(|| folder().join(if self.name.is_empty() { "out" } else { &self.name }));
        note(format!("  saved as {p:?}"));
        p
    }
}

pub enum MessageButtons {
    YesNoCancelCustom(String, String, String),
}

#[derive(PartialEq)]
#[allow(dead_code)] // The real ones, of which only some come up here.
pub enum MessageDialogResult {
    Yes,
    No,
    Custom(String),
}

/// Stands in for the questions: any answer.
#[derive(Default)]
pub struct MessageDialog {
    buttons: Vec<String>,
}

impl MessageDialog {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_title(self, _: impl Into<String>) -> Self {
        self
    }
    pub fn set_description(self, _: impl Into<String>) -> Self {
        self
    }
    pub fn set_buttons(self, MessageButtons::YesNoCancelCustom(a, b, c): MessageButtons) -> Self {
        MessageDialog { buttons: vec![a, b, c] }
    }
    pub fn show(mut self) -> MessageDialogResult {
        MessageDialogResult::Custom(self.buttons.swap_remove(random(3)))
    }
}

struct Monkey {
    app: App,
    ctx: egui::Context,
    time: f64,
    slowest: (f64, String),
    height: f32,
    /// The words on screen in the last frame, and where.
    words: Vec<(Rect, String)>,
}

impl Monkey {
    fn frame(&mut self, mut events: Vec<Event>, modifiers: Modifiers) {
        events.insert(0, Event::ModifiersChanged(modifiers));
        self.app.canvas_events(&self.ctx, &mut events);
        self.time += 0.06;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, self.height))), time: Some(self.time), events, focused: true, ..Default::default() };
        let (app, mut frame, t) = (&mut self.app, eframe::Frame::_new_kittest(), std::time::Instant::now());
        let mut out = self.ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            eframe::App::logic(app, &ctx, &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        });
        out.textures_delta.clear();
        self.words.clear();
        out.shapes.iter().for_each(|s| words_of(&s.shape, &mut self.words));
        let t = t.elapsed().as_secs_f64();
        if t > 1.0 {
            // The drawing is kept to look into.
            let page = &self.app.engine.doc.pages[self.app.page.min(self.app.engine.doc.pages.len() - 1)];
            let clock = std::time::Instant::now();
            let n = page.drawn().len();
            println!("SLOW FRAME {t:.1} s with {:?}; {n} pieces worked out in {:.1?}", self.app.tool, clock.elapsed());
            let _ = std::fs::write(folder().join(format!("slow-{:.0}.cvx", self.time * 100.0)), curvexa_io::save_cvx(&self.app.engine.doc));
        }
        if t > self.slowest.0 {
            self.slowest = (t, LOG.with_borrow(|l| l.last().cloned().unwrap_or_default()));
        }
    }

    fn mouse(&mut self, from: Pos2, to: Pos2, button: PointerButton, m: Modifiers) {
        let press = |pos, pressed| Event::PointerButton { pos, button, pressed, modifiers: m };
        self.frame(vec![Event::PointerMoved(from)], m);
        self.frame(vec![press(from, true)], m);
        if from != to {
            self.frame(vec![Event::PointerMoved(from + (to - from) * 0.3)], m);
            self.frame(vec![Event::PointerMoved(from + (to - from) * 0.7)], m);
            self.frame(vec![Event::PointerMoved(to)], m);
        }
        self.frame(vec![press(to, false)], m);
    }

    /// A stroke through `at`, as a hand draws it.
    fn stroke(&mut self, at: &[Pos2], m: Modifiers) {
        let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: m };
        self.frame(vec![Event::PointerMoved(at[0])], m);
        self.frame(vec![press(at[0], true)], m);
        // Several moves come in one frame, as from a real mouse.
        at.chunks(4).for_each(|c| self.frame(c.iter().map(|&p| Event::PointerMoved(p)).collect(), m));
        self.frame(vec![press(at[at.len() - 1], false)], m);
    }

    fn step(&mut self) {
        let any = || Pos2::new(random(1280) as f32, random(800) as f32);
        let canvas = || Pos2::new(60.0 + random(980) as f32, 80.0 + random(640) as f32);
        let m = match random(8) {
            0 => Modifiers::SHIFT,
            1 => Modifiers::CTRL | Modifiers::COMMAND,
            2 => Modifiers::ALT,
            _ => Modifiers::NONE,
        };
        match random(100) {
            0..=39 => {
                // Something on screen that can be clicked or dragged; the ones on top more often.
                let mut rects: Vec<(egui::LayerId, Rect)> = self.ctx.viewport(|v| {
                    let w = &v.prev_pass.widgets;
                    w.layers().flat_map(|(l, ws)| ws.iter().filter(|w| w.enabled && w.sense.interactive() && w.interact_rect.width() < 500.0).map(|w| (*l, w.interact_rect))).collect()
                });
                if random(4) > 0 && rects.iter().any(|r| r.0.order != egui::Order::Background) {
                    rects.retain(|r| r.0.order != egui::Order::Background);
                }
                // egui lists them in a different order each time.
                rects.sort_by_key(|(l, r)| (l.order, [r.min.x, r.min.y, r.max.x, r.max.y].map(|v| (v * 8.0) as i64)));
                if !rects.is_empty() {
                    let r = rects[random(rects.len())].1;
                    let to = if random(6) == 0 { r.center() + Vec2::new(random(400) as f32 - 200.0, random(60) as f32 - 30.0) } else { r.center() };
                    note(format!("click widget {:?} -> {to:?}", r.center()));
                    self.mouse(r.center(), to, PointerButton::Primary, Modifiers::NONE);
                }
            }
            40..=46 => {
                // Loops and waves, shaken.
                let (c, r) = (canvas(), 10.0 + random(200) as f32);
                let (n, turns, drift) = (5 + random(60), random(300) as f32 / 100.0, random(200) as f32 - 100.0);
                let at: Vec<Pos2> = (0..n)
                    .map(|i| {
                        let t = i as f32 / n as f32;
                        let (s, k) = (t * turns * std::f32::consts::TAU).sin_cos();
                        (c + Vec2::new(r * k + drift * t + random(3) as f32, r * s + random(3) as f32)).round()
                    })
                    .collect();
                note(format!("stroke of {n} points, {turns} turns, round {c:?} by {r} {m:?} with {:?}", self.app.tool));
                self.stroke(&at, m);
            }
            47..=61 => {
                let (a, b) = (canvas(), canvas());
                note(format!("drag {a:?} -> {b:?} {m:?} with {:?}", self.app.tool));
                self.mouse(a, b, PointerButton::Primary, m);
            }
            62..=67 => {
                let p = canvas();
                note(format!("clicks at {p:?} {m:?} with {:?}", self.app.tool));
                (0..1 + random(3)).for_each(|_| self.mouse(p, p, PointerButton::Primary, m));
            }
            68..=70 => {
                let p = any();
                note(format!("right click {p:?}"));
                self.mouse(p, p, PointerButton::Secondary, m);
            }
            71..=78 => {
                let t = crate::TOOLS[random(crate::TOOLS.len())];
                note(format!("tool {}", t.1));
                self.app.set_tool(t.0);
                self.frame(vec![], Modifiers::NONE);
            }
            79..=88 => {
                let keys = [Key::A, Key::B, Key::C, Key::D, Key::E, Key::G, Key::I, Key::J, Key::K, Key::L, Key::N, Key::O, Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z, Key::Num0, Key::Num1, Key::Num9, Key::Delete, Key::Backspace, Key::Enter, Key::Tab, Key::Escape, Key::Space, Key::Plus, Key::Minus, Key::Home, Key::End, Key::PageUp, Key::PageDown, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12];
                let (key, m) = (keys[random(keys.len())], if random(2) == 0 { Modifiers::CTRL | Modifiers::COMMAND } else { m });
                note(format!("key {m:?} {key:?}"));
                for pressed in [true, false] {
                    self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: m }], m);
                }
            }
            89..=93 => {
                let t = ["0", "-5", "1e9", "12.5", "Rock", "é漢\u{202e}字 😀", "a\nb", "999999", "NaN", " "][random(10)];
                note(format!("type {t:?}"));
                self.frame(vec![Event::Text(t.into())], Modifiers::NONE);
            }
            94..=96 => {
                note("select everything".into());
                self.app.sel = self.app.engine.doc.pages[self.app.page].layers.iter().flat_map(|l| &l.shapes).map(|s| s.id).collect();
                self.frame(vec![], Modifiers::NONE);
            }
            97 => {
                note("undo and redo everything".into());
                while self.app.engine.undo() {}
                self.frame(vec![], Modifiers::NONE);
                while self.app.engine.redo() {}
                self.frame(vec![], Modifiers::NONE);
            }
            _ => {
                let d = random(200) as f32 - 100.0;
                note(format!("wheel {d} {m:?}"));
                self.frame(vec![Event::PointerMoved(canvas()), Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, d), modifiers: m, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel }], m);
            }
        }
    }
}

#[test]
#[ignore = "long; see the top of the file"]
fn a_monkey_cannot_crash_it() {
    // As at the start of the program: otherwise the first menu with fonts in it looks slow.
    curvexa_core::text::fonts();
    assert!(curvexa_core::dirs::fenced(), "set CURVEXA_FENCED and point the settings folder somewhere empty");
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    let (first, last) = var("CURVEXA_MONKEY").split_once(',').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).unwrap_or((1u64, 3));
    let steps: usize = var("CURVEXA_STEPS").parse().unwrap_or(400);
    let check = !var("CURVEXA_CHECK").is_empty();
    let mut bad = vec![];
    for seed in first..=last {
        RANDOM.set(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        LOG.with_borrow_mut(Vec::clear);
        let t = std::time::Instant::now();
        let r = std::panic::catch_unwind(|| {
            let ctx = egui::Context::default();
            crate::ui_style::apply_theme(&ctx);
            let mut k = Monkey { app: App::default(), ctx, time: 0.0, slowest: (0.0, String::new()), height: 800.0, words: vec![] };
            if seed % 2 == 0 {
                k.app.open_path(sample("packaging/store/demo/poster.cvx"), std::time::Duration::from_secs(60));
            }
            for _ in 0..steps {
                if check {
                    // What a step that hangs or crashes was given.
                    let _ = std::fs::write(folder().join("before.json"), k.app.engine.doc.to_json());
                }
                k.step();
                // CURVEXA_CHECK=1 finds the step that spoils the drawing (slow).
                if check {
                    let doc = &k.app.engine.doc;
                    // A number gone wrong is not equal to itself, or comes back as another.
                    assert!(curvexa_core::Document::from_json(&doc.to_json()).is_ok_and(|d| d.pages == doc.pages), "this step spoilt the drawing");
                }
            }
            // What came of it can be saved and opened again.
            let saved = curvexa_io::save_cvx(&k.app.engine.doc);
            curvexa_io::read_cvx(&saved).unwrap_or_else(|e| panic!("saved, but cannot be opened: {e}"));
            if check {
                // Drawings nobody would think of, for trying the exports on.
                let _ = std::fs::write(folder().join(format!("{seed}.cvx")), &saved);
            }
            k.slowest
        });
        match r {
            Ok(s) => println!("seed {seed}: fine in {:.0?}, slowest frame {:.1} s after {}", t.elapsed(), s.0, s.1),
            Err(_) => {
                let l = LOG.with_borrow(|l| l.iter().rev().take(6).rev().cloned().collect::<Vec<_>>().join("\n    "));
                println!("seed {seed}: CRASHED after\n    {l}");
                bad.push(seed);
            }
        }
    }
    assert!(bad.is_empty(), "seeds {bad:?}");
}

/// A shaky loop drawn with the mouse becomes one smooth closed curve of few nodes that keeps
/// to where the mouse went. Run it as the test above.
#[test]
#[ignore = "opens the whole program; see the top of the file"]
fn a_shaky_hand_draws_a_smooth_curve() {
    use kurbo::{ParamCurveNearest as _, Shape as _};
    assert!(curvexa_core::dirs::fenced(), "set CURVEXA_FENCED and point the settings folder somewhere empty");
    RANDOM.set(5);
    let ctx = egui::Context::default();
    crate::ui_style::apply_theme(&ctx);
    let mut k = Monkey { app: App::default(), ctx, time: 0.0, slowest: (0.0, String::new()), height: 800.0, words: vec![] };
    let m = Modifiers::default();
    (0..3).for_each(|_| k.frame(vec![], m));
    k.app.tool = crate::Tool::Freehand;
    let at: Vec<Pos2> = (0..=150)
        .map(|i| {
            let t = i as f32 / 150.0 * std::f32::consts::TAU;
            // Whole pixels, one off either way.
            Pos2::new((600.0 + 150.0 * t.cos()).round() + random(2) as f32, (400.0 + 100.0 * t.sin()).round() + random(2) as f32)
        })
        .collect();
    k.stroke(&at, m);
    let shapes: Vec<_> = k.app.engine.doc.shapes().cloned().collect();
    assert_eq!(shapes.len(), 1);
    let path = shapes[0].to_path();
    let (b, z) = (path.bounding_box(), k.app.zoom);
    println!("{} elements, {:.0} x {:.0} screen points", path.elements().len(), b.width() * z, b.height() * z);
    // The shake is a little more than the tool smooths away (1 screen point), so not just 4 or 8.
    assert!(path.elements().len() < at.len() / 3, "{} elements", path.elements().len());
    assert!((b.width() * z - 301.0).abs() < 4.0 && (b.height() * z - 201.0).abs() < 4.0, "{b:?}");
    // The middle of the loop is well away from the line all round: no loops or spikes.
    let near = path.segments().map(|s| s.nearest(b.center(), 1e-6).distance_sq).fold(f64::MAX, f64::min).sqrt() * z;
    assert!(near > 95.0, "comes within {near} of the middle");
}

fn words_of(s: &egui::Shape, out: &mut Vec<(Rect, String)>) {
    match s {
        egui::Shape::Text(t) => out.push((Rect::from_min_size(t.pos, t.galley.size()), t.galley.text().to_string())),
        egui::Shape::Vec(v) => v.iter().for_each(|s| words_of(s, out)),
        // What a menu or window covers is not to be read.
        egui::Shape::Rect(r) if r.fill.is_opaque() => out.retain(|w| !r.rect.contains(w.0.center())),
        _ => {}
    }
}

/// What a command is tried on. Something lies under it and something over it.
fn start(kind: &str) -> Monkey {
    use curvexa_core::{text, Color, Command, Fill, Geometry, Shape, Stroke};
    use kurbo::Affine;
    let ctx = egui::Context::default();
    crate::ui_style::apply_theme(&ctx);
    crate::files_ui::clear_backup();
    let mut k = Monkey { app: App::default(), ctx, time: 0.0, slowest: (0.0, String::new()), height: 2040.0, words: vec![] };
    let made = |g: Geometry, x: f64, y: f64, c: [f64; 4]| Shape { fill: Fill::Solid(Color::cmyk(c[0], c[1], c[2], c[3])), stroke: Some(Stroke::solid(Color::BLACK, 3.0)), ..Shape::new(g, Affine::translate((x, y))) };
    let rect = |x: f64, y: f64, w: f64, h: f64, c| made(Geometry::Rect { w, h, radius: 0.0 }, x, y, c);
    let words = |wrap| Shape { stroke: None, fill: Fill::Solid(Color::BLACK), ..Shape::new(Geometry::Text { text: "Some words\nof two lines".into(), font: "Arial".into(), size: 24.0, spans: vec![], align: text::Align::Left, wrap, para: Default::default() }, Affine::translate((150.0, 200.0))) };
    let mut add = |s: Shape| k.app.apply(Command::AddShape { page: 0, layer: 0, shape: s })[0];
    add(rect(50.0, 50.0, 400.0, 500.0, [0.3, 0.1, 0.0, 0.0]));
    let a = rect(150.0, 150.0, 120.0, 90.0, [0.0, 0.5, 0.9, 0.0]);
    let b = made(Geometry::Ellipse { rx: 60.0, ry: 50.0 }, 260.0, 250.0, [0.8, 0.0, 0.9, 0.0]);
    let wave = Shape { fill: Fill::None, ..made(Geometry::Path(kurbo::BezPath::from_svg("M0 0 C40 -60 80 60 120 0 L160 40").unwrap()), 150.0, 200.0, [0.0; 4]) };
    let picture = || {
        let rgba: Vec<u8> = (0..40 * 30).flat_map(|i| [(i % 40 * 6) as u8, (i / 40 * 8) as u8, 90, 255]).collect();
        Shape { fill: Fill::None, stroke: None, ..made(Geometry::Image { w: 160.0, h: 120.0, png: curvexa_trace::bitmap::Bitmap { w: 40, h: 30, rgba }.png().into() }, 150.0, 180.0, [0.0; 4]) }
    };
    let sel = match kind {
        "rect" => vec![add(a)],
        "curve" => vec![add(wave)],
        "text" => vec![add(words(None))],
        "paragraph" => vec![add(words(Some(140.0)))],
        "picture" => vec![add(picture())],
        "two" => vec![add(a), add(b)],
        "group" => vec![add(Shape { fill: Fill::None, stroke: None, ..made(Geometry::Group(vec![a, b]), 0.0, 0.0, [0.0; 4]) })],
        "clip" => vec![add(Shape { fill: Fill::None, stroke: None, ..made(Geometry::Clip { frame: Box::new(b), contents: vec![a, picture()] }, 0.0, 0.0, [0.0; 4]) })],
        _ => vec![],
    };
    add(rect(240.0, 210.0, 60.0, 60.0, [0.0, 0.9, 0.2, 0.0]));
    k.app.sel = sel;
    k.app.engine = curvexa_core::Engine::new(k.app.engine.doc.clone());
    (0..2).for_each(|_| k.frame(vec![], Modifiers::NONE));
    k
}

impl Monkey {
    /// The rows of the menus that are open: layer, place, words.
    fn rows(&self) -> Vec<(egui::LayerId, Rect, String)> {
        let rects: Vec<(egui::LayerId, Rect)> = self.ctx.viewport(|v| {
            let w = &v.prev_pass.widgets;
            w.layers().filter(|(l, _)| l.order == egui::Order::Foreground).flat_map(|(l, ws)| ws.iter().filter(|w| w.enabled && w.sense.senses_click()).map(|w| (*l, w.interact_rect))).collect()
        });
        let text = |r: Rect| self.words.iter().filter(|(t, _)| r.contains(t.center())).map(|t| t.1.as_str()).collect::<Vec<_>>().join(" ");
        rects.into_iter().map(|(l, r)| (l, r, text(r))).filter(|r| !r.2.trim().is_empty()).collect()
    }

    fn click(&mut self, p: Pos2) {
        self.mouse(p, p, PointerButton::Primary, Modifiers::NONE);
        (0..2).for_each(|_| self.frame(vec![], Modifiers::NONE));
    }

    /// Clicks through the menus; false where a name is not there. What the last click opened as a menu is returned.
    fn menu(&mut self, path: &[String]) -> Option<Vec<String>> {
        let bar = self.words.iter().find(|(r, t)| r.min.y < 30.0 && *t == path[0])?.0.center();
        self.click(bar);
        for p in &path[1..] {
            let row = self.rows().into_iter().find(|r| r.2 == *p)?.1.center();
            let before: Vec<_> = self.rows().iter().map(|r| r.0).collect();
            self.click(row);
            if p == path.last().unwrap() {
                let rows: Vec<String> = self.rows().into_iter().filter(|r| !before.contains(&r.0)).map(|r| r.2).collect();
                // A window with buttons is no menu.
                return Some(if rows.iter().any(|r| r == "OK" || r == "Cancel") { vec![] } else { rows });
            }
        }
        Some(self.rows().into_iter().map(|r| r.2).collect())
    }
}

/// Every command of the menus on every kind of object: what it does to the drawing, its order, the
/// undo steps and the objects beside it. CURVEXA_KINDS=rect,text picks the kinds, CURVEXA_ONLY a
/// part of the commands' names; prints a table. CURVEXA_PICTURES=folder keeps a picture of each result.
#[test]
#[ignore = "long; see the top of the file"]
fn every_command_on_everything() {
    curvexa_core::text::fonts();
    assert!(curvexa_core::dirs::fenced(), "set CURVEXA_FENCED and point the settings folder somewhere empty");
    let kinds = std::env::var("CURVEXA_KINDS").unwrap_or("rect,curve,text,paragraph,picture,two,group,clip,none".into());
    let menus = std::env::var("CURVEXA_MENUS").unwrap_or("Edit,View,Object,Effects,Bitmaps,Text,Tools,Layout,Window".into());
    let only = std::env::var("CURVEXA_ONLY").unwrap_or_default();
    for kind in kinds.split(',') {
        let mut todo: Vec<Vec<String>> = menus.split(',').map(|m| vec![m.to_string()]).collect();
        while let Some(path) = todo.pop() {
            let name = format!("{kind} | {}", path.join(" > ").replace('\n', " "));
            let r = std::panic::catch_unwind(|| {
                RANDOM.set(9);
                let mut k = start(kind);
                let (old, sel, status) = (k.app.engine.doc.clone(), k.app.sel.clone(), k.app.status.clone());
                let windows = |k: &Monkey| k.ctx.memory(|m| m.areas().visible_layer_ids().iter().filter(|l| l.order == egui::Order::Middle || l.order == egui::Order::Foreground).count());
                let n = windows(&k);
                let opened = k.menu(&path)?;
                if !opened.is_empty() {
                    return Some(Err(opened));
                }
                (0..3).for_each(|_| k.frame(vec![], Modifiers::NONE));
                let order = |d: &curvexa_core::Document| d.pages[0].layers[0].shapes.iter().map(|s| s.id).collect::<Vec<_>>();
                let (was, now, steps) = (order(&old), order(&k.app.engine.doc), k.app.engine.history().0.len());
                let mut f = vec![];
                let same = k.app.engine.doc == old;
                if steps > 1 {
                    f.push(format!("{steps} UNDO STEPS"));
                }
                if !same && steps == 0 {
                    f.push("CHANGED WITHOUT UNDO".into());
                }
                // Those beside it: untouched, and in their places.
                let (low, high) = (was[0], *was.last().unwrap());
                for (id, w) in [(low, "below"), (high, "above")] {
                    if k.app.engine.doc.find(id) != old.find(id) {
                        f.push(format!("THE ONE {w} CHANGED"));
                    }
                }
                if now.first() != Some(&low) || now.last() != Some(&high) {
                    f.push(format!("ORDER {now:?}"));
                }
                if k.app.sel.iter().any(|&id| k.app.engine.doc.find(id).is_none()) {
                    f.push("SELECTION OF WHAT IS GONE".into());
                }
                if k.app.sel != sel {
                    f.push(format!("selection {:?}", k.app.sel));
                }
                let (opens, says) = (windows(&k) > n, k.app.status.clone());
                if same && !opens && says == status {
                    f.push("nothing".into());
                }
                if opens {
                    f.push("window".into());
                }
                if !same {
                    f.push(format!("changed {was:?} {now:?}"));
                    let (new, page) = (k.app.engine.doc.clone(), &k.app.engine.doc.pages[0]);
                    if let (Some(b), Some(d)) = (old.bbox_of(&sel), new.bbox_of(&now.iter().copied().filter(|i| *i != low && *i != high).collect::<Vec<_>>())) {
                        f.push(format!("box {:.0} {:.0} {:.0} {:.0} -> {:.0} {:.0} {:.0} {:.0}", b.x0, b.y0, b.x1, b.y1, d.x0, d.y0, d.x1, d.y1));
                    }
                    let _ = page.drawn();
                    if let Some(d) = std::env::var_os("CURVEXA_PICTURES") {
                        let file: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(90).collect();
                        let png = curvexa_render::render_page(&new, 0, 36.0).ok().and_then(|p| p.encode_png().ok()).unwrap_or_default();
                        let _ = std::fs::write(PathBuf::from(d).join(file + ".png"), png);
                    }
                    while k.app.engine.undo() {}
                    if k.app.engine.doc != old {
                        f.push("UNDO DOES NOT BRING IT BACK".into());
                    }
                }
                if says != status {
                    f.push(format!("says {says:?}"));
                }
                Some(Ok(f.join("; ")))
            });
            match r {
                Err(_) => println!("{name} | CRASHED"),
                Ok(None) => println!("{name} | NOT FOUND"),
                Ok(Some(Ok(f))) => println!("{name} | {f}"),
                Ok(Some(Err(rows))) => todo.extend(rows.into_iter().map(|r| [path.clone(), vec![r]].concat()).filter(|p| p.len() < 3 || p.join(" > ").contains(&only))),
            }
        }
    }
}
