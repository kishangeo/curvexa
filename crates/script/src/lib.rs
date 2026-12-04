//! Scripting for Curvexa: Rhai scripts that draw and edit through the same
//! commands as the editor (so a whole run is one undo step), macros recorded
//! from the editor and replayed on another selection, and plugins (scripts
//! in a plugins folder, shown in the Tools menu).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! Units are points (1/72 inch), Y down from the page's top-left corner;
//! `mm()` and `inch()` convert. RGB is 0 to 255 and CMYK 0 to 100, as in
//! CorelDRAW macros. Every function is listed in [`HELP`].

pub mod ai;
pub mod thesaurus;
pub mod update;

use curvexa_core::text::Align;
use curvexa_core::{Color, Command, Document, Engine, Fill, Geometry, Shape, ShapeId, Stroke};
use kurbo::{Affine, BezPath, Point};
use rhai::{Array, Dynamic, EvalAltResult, ImmutableString, Map};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

pub const HELP: &str = "Curvexa script functions (points, Y down; mm(v), inch(v) convert):
  rect(x, y, w, h)  ellipse(cx, cy, rx, ry)  polygon(cx, cy, r, sides)  star(cx, cy, r, points, inner)
  line(x1, y1, x2, y2)  path(\"M 0 0 L 10 10 Z\")  text(x, y, \"words\", size)      -> id
  fill(id, \"#rrggbb\" | \"none\")  fill_rgb(id, r, g, b)  fill_cmyk(id, c, m, y, k)
  outline(id, width, \"#rrggbb\")  no_outline(id)  opacity(id, 0..1)
  move_by(id, dx, dy)  rotate(id, degrees)  scale(id, sx, sy)  delete(id)  duplicate(id) -> id
  group([ids]) -> id  ungroup(id) -> [ids]  bbox(id) -> #{x, y, w, h}
  selection() -> [ids]  select([ids])  shapes() -> [ids on this page]
  page_width()  page_height()  page_count()  add_page(w, h)  goto_page(i)
  barcode(kind, data, x, y, module, height) -> id   kind: EAN-13, EAN-8, UPC-A, Code 128, Code 39, Code 93, ITF, Codabar
  qr(data, x, y, module) -> id   (error correction M)
  dimension(kind, x1, y1, x2, y2) -> id   kind: parallel, horizontal, vertical, angular, radius, diameter, callout
  connect(id1, id2) -> id   right-angled connector between two objects; it follows them
  symmetry(id, mirror_lines) -> id   drawing_scale(n)   (1:n for dimensions)
  tuck_box(width_mm, depth_mm, height_mm) -> id   carton dieline (Die Cut / Crease inks)
  cut_contour(id)   makes the object's outline a CutContour line
  revolve(id, tilt_degrees) -> id   spins the outline round a vertical axis at its left edge (3D)
  apply(json) -> [ids]   any editor command as JSON (what recorded macros use)
  print(x)";

/// What a script run leaves behind.
pub struct Outcome {
    pub doc: Document,
    pub page: usize,
    pub selection: Vec<ShapeId>,
    /// What the script printed.
    pub log: Vec<String>,
}

struct State {
    engine: Engine,
    page: usize,
    layer: usize,
    selection: Vec<ShapeId>,
    log: Vec<String>,
    /// Recorded id -> id in this document (macro replay).
    ids: HashMap<u64, u64>,
}

type Res<T> = Result<T, Box<EvalAltResult>>;

fn err<T>(msg: impl Into<String>) -> Res<T> {
    Err(msg.into().into())
}

fn colour(spec: &str) -> Res<Option<Color>> {
    let s = spec.trim();
    if s.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let hex = s.strip_prefix('#').unwrap_or(s);
    let v = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6);
    let Some(v) = v else { return err(format!("not a colour: {spec:?} (use \"#rrggbb\" or \"none\")")) };
    let c = |sh: u32| ((v >> sh) & 255) as f64 / 255.0;
    Ok(Some(Color::Rgb { r: c(16), g: c(8), b: c(0) }))
}

fn ids_of(a: &Array) -> Vec<ShapeId> {
    a.iter().filter_map(|d| d.as_int().ok()).map(|i| i as ShapeId).collect()
}

fn array(ids: &[ShapeId]) -> Array {
    ids.iter().map(|&i| Dynamic::from(i as i64)).collect()
}

/// Shape ids inside a command's JSON, under these keys, changed through `map`.
fn remap(v: &mut serde_json::Value, map: &HashMap<u64, u64>) {
    const KEYS: [&str; 6] = ["id", "ids", "a", "b", "frame", "contents"];
    let swap = |x: &mut serde_json::Value| {
        if let Some(n) = x.as_u64().and_then(|n| map.get(&n)) {
            *x = (*n).into();
        }
    };
    match v {
        serde_json::Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if KEYS.contains(&k.as_str()) {
                    match x {
                        serde_json::Value::Array(a) => a.iter_mut().for_each(swap),
                        _ => swap(x),
                    }
                }
                remap(x, map);
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| remap(x, map)),
        _ => {}
    }
}

/// Runs `source` on a copy of `doc`, starting on `page` with `selection`.
pub fn run(doc: &Document, page: usize, layer: usize, selection: &[ShapeId], source: &str) -> Result<Outcome, String> {
    let st = Rc::new(RefCell::new(State { engine: Engine::new(doc.clone()), page, layer, selection: selection.to_vec(), log: vec![], ids: HashMap::new() }));
    let mut e = rhai::Engine::new();
    e.set_max_operations(200_000_000);
    {
        let s = st.clone();
        e.on_print(move |t| s.borrow_mut().log.push(t.to_string()));
    }
    e.register_fn("mm", |v: f64| v * 72.0 / 25.4);
    e.register_fn("inch", |v: f64| v * 72.0);
    e.register_fn("mm", |v: i64| v as f64 * 72.0 / 25.4);
    e.register_fn("inch", |v: i64| v as f64 * 72.0);

    // Every edit goes through the engine.
    macro_rules! with {
        ($name:literal, |$s:ident $(, $a:ident : $t:ty)*| $body:expr) => {{
            let st = st.clone();
            e.register_fn($name, move |$($a: $t),*| { let $s = &mut *st.borrow_mut(); $body });
        }};
    }
    fn exec(s: &mut State, cmd: Command) -> Res<Vec<ShapeId>> {
        s.engine.apply(cmd).map_err(|e| e.into())
    }
    fn add(s: &mut State, geometry: Geometry, at: Affine) -> Res<i64> {
        let shape = Shape::new(geometry, at);
        let ids = exec(s, Command::AddShape { page: s.page, layer: s.layer, shape })?;
        Ok(ids.first().copied().unwrap_or(0) as i64)
    }
    fn find(s: &State, id: i64) -> Res<Shape> {
        match s.engine.doc.find(id as ShapeId) {
            Some(sh) => Ok(sh.clone()),
            None => err(format!("no object {id}")),
        }
    }
    fn about_centre(s: &mut State, id: i64, f: impl Fn(Point) -> Affine) -> Res<()> {
        let c = find(s, id)?.bbox().center();
        exec(s, Command::Transform { id: id as ShapeId, by: f(c) }).map(|_| ())
    }

    with!("rect", |s, x: f64, y: f64, w: f64, h: f64| add(s, Geometry::Rect { w, h, radius: 0.0 }, Affine::translate((x, y))));
    with!("ellipse", |s, x: f64, y: f64, rx: f64, ry: f64| add(s, Geometry::Ellipse { rx, ry }, Affine::translate((x, y))));
    with!("polygon", |s, x: f64, y: f64, r: f64, n: i64| add(s, Geometry::Polygon { sides: n.max(3) as u32, rx: r, ry: r, star: None }, Affine::translate((x, y))));
    with!("star", |s, x: f64, y: f64, r: f64, n: i64, inner: f64| add(s, Geometry::Polygon { sides: n.max(3) as u32, rx: r, ry: r, star: Some(inner) }, Affine::translate((x, y))));
    with!("line", |s, x1: f64, y1: f64, x2: f64, y2: f64| {
        let mut p = BezPath::new();
        p.move_to((x1, y1));
        p.line_to((x2, y2));
        add(s, Geometry::Path(p), Affine::IDENTITY)
    });
    with!("path", |s, d: ImmutableString| match BezPath::from_svg(&d) {
        Ok(p) => add(s, Geometry::Path(p), Affine::IDENTITY),
        Err(e) => err(format!("bad path data: {e}")),
    });
    with!("text", |s, x: f64, y: f64, words: ImmutableString, size: f64| {
        let g = Geometry::Text { text: words.to_string(), font: "Arial".into(), size, spans: vec![], align: Align::Left, wrap: None, para: Default::default() };
        let id = add(s, g, Affine::translate((x, y)))?;
        exec(s, Command::SetFill { id: id as ShapeId, fill: Fill::Solid(Color::BLACK) })?;
        exec(s, Command::SetStroke { id: id as ShapeId, stroke: None })?;
        Ok::<_, Box<EvalAltResult>>(id)
    });
    with!("barcode", |s, kind: ImmutableString, data: ImmutableString, x: f64, y: f64, module: f64, height: f64| {
        use curvexa_core::barcode::{self, SYMBOLOGIES};
        let want = kind.to_lowercase().replace(['-', ' '], "");
        let Some((k, _, _)) = SYMBOLOGIES.iter().find(|(_, n, _)| n.to_lowercase().replace(['-', ' '], "").contains(&want)) else {
            return err(format!("unknown barcode type {kind:?}"));
        };
        let mut shape = barcode::barcode(*k, &data, module, height, true).map_err(|e| format!("{kind}: {e}"))?;
        shape.transform = Affine::translate((x, y));
        let ids = exec(s, Command::AddShape { page: s.page, layer: s.layer, shape })?;
        Ok::<_, Box<EvalAltResult>>(ids.first().copied().unwrap_or(0) as i64)
    });
    with!("qr", |s, data: ImmutableString, x: f64, y: f64, module: f64| {
        let mut shape = curvexa_core::barcode::qr(&data, curvexa_core::barcode::Correction::M, module).map_err(|e| format!("QR code: {e}"))?;
        shape.transform = Affine::translate((x, y));
        let ids = exec(s, Command::AddShape { page: s.page, layer: s.layer, shape })?;
        Ok::<_, Box<EvalAltResult>>(ids.first().copied().unwrap_or(0) as i64)
    });
    with!("dimension", |s, kind: ImmutableString, x1: f64, y1: f64, x2: f64, y2: f64| {
        use curvexa_core::technical::{self, Anchor, Dimension};
        let Some((k, _)) = technical::DIM_KINDS.iter().find(|(_, n)| n.eq_ignore_ascii_case(&kind)) else {
            return err(format!("unknown dimension kind {kind:?}"));
        };
        let mut d = Dimension::new(*k, vec![Anchor::free(Point::new(x1, y1)), Anchor::free(Point::new(x2, y2))]);
        d.scale = s.engine.doc.drawing_scale;
        add(s, Geometry::Dimension(Box::new(d)), Affine::IDENTITY)
    });
    with!("connect", |s, a: i64, b: i64| {
        use curvexa_core::technical::{Anchor, Connector, Route};
        let (sa, sb) = (find(s, a)?, find(s, b)?);
        let c = Connector { from: Anchor::on(&sa, sa.bbox().center()), to: Anchor::on(&sb, sb.bbox().center()), route: Route::RightAngle, boxes: [None, None] };
        add(s, Geometry::Connector(Box::new(c)), Affine::IDENTITY)
    });
    with!("symmetry", |s, id: i64, n: i64| {
        let base = find(s, id)?;
        let b = base.bbox();
        let mut out = Shape::new(Geometry::Symmetry { base: Box::new(base.clone()), mirrors: n.clamp(1, 12) as u32, centre: Point::new(b.x1, b.center().y) }, Affine::IDENTITY);
        (out.id, out.stroke) = (base.id, None);
        exec(s, Command::SetShape { id: id as ShapeId, shape: out }).map(|_| id)
    });
    with!("tuck_box", |s, w: f64, d: f64, h: f64| {
        use curvexa_core::cutting::{self, CREASE, DIE_CUT};
        let mut colours = vec![];
        for name in [DIE_CUT, CREASE] {
            let (add, c) = cutting::role_colour(&s.engine.doc, name);
            if let Some(cmd) = add {
                exec(s, cmd)?;
            }
            colours.push(c);
        }
        let mut shape = cutting::tuck_box(w, d, h, colours[0], colours[1]);
        shape.transform = Affine::translate((36.0, 36.0)) * shape.transform;
        let ids = exec(s, Command::AddShape { page: s.page, layer: s.layer, shape })?;
        Ok::<_, Box<EvalAltResult>>(ids.first().copied().unwrap_or(0) as i64)
    });
    with!("cut_contour", |s, id: i64| {
        let cmd = curvexa_core::cutting::make_cut_contour(&s.engine.doc, &[id as ShapeId]);
        exec(s, cmd).map(|_| ())
    });
    with!("revolve", |s, id: i64, tilt: f64| {
        let base = find(s, id)?;
        let profile = base.to_path();
        let b = kurbo::Shape::bounding_box(&profile);
        let colour = match base.fill {
            Fill::Solid(c) => c,
            _ => Color::Rgb { r: 0.6, g: 0.6, b: 0.65 },
        };
        let mut r = curvexa_core::revolve::Revolve::new(profile, b.x0, colour);
        r.tilt = tilt;
        let mut out = Shape::new(Geometry::Revolve(Box::new(r)), Affine::IDENTITY);
        (out.id, out.stroke) = (base.id, None);
        exec(s, Command::SetShape { id: id as ShapeId, shape: out }).map(|_| id)
    });
    with!("drawing_scale", |s, n: f64| exec(s, Command::SetDrawingScale { scale: n }).map(|_| ()));
    with!("fill", |s, id: i64, spec: ImmutableString| {
        let fill = colour(&spec)?.map_or(Fill::None, Fill::Solid);
        exec(s, Command::SetFill { id: id as ShapeId, fill }).map(|_| ())
    });
    with!("fill_rgb", |s, id: i64, r: i64, g: i64, b: i64| {
        let c = Color::Rgb { r: r as f64 / 255.0, g: g as f64 / 255.0, b: b as f64 / 255.0 };
        exec(s, Command::SetFill { id: id as ShapeId, fill: Fill::Solid(c) }).map(|_| ())
    });
    with!("fill_cmyk", |s, id: i64, c: i64, m: i64, y: i64, k: i64| {
        let col = Color::cmyk(c as f64 / 100.0, m as f64 / 100.0, y as f64 / 100.0, k as f64 / 100.0);
        exec(s, Command::SetFill { id: id as ShapeId, fill: Fill::Solid(col) }).map(|_| ())
    });
    with!("outline", |s, id: i64, width: f64, spec: ImmutableString| {
        let stroke = colour(&spec)?.map(|c| Stroke::solid(c, width));
        exec(s, Command::SetStroke { id: id as ShapeId, stroke }).map(|_| ())
    });
    with!("no_outline", |s, id: i64| exec(s, Command::SetStroke { id: id as ShapeId, stroke: None }).map(|_| ()));
    with!("opacity", |s, id: i64, o: f64| exec(s, Command::SetOpacity { id: id as ShapeId, opacity: o.clamp(0.0, 1.0) }).map(|_| ()));
    with!("move_by", |s, id: i64, dx: f64, dy: f64| exec(s, Command::Transform { id: id as ShapeId, by: Affine::translate((dx, dy)) }).map(|_| ()));
    // Counter-clockwise on the page, as in CorelDRAW.
    with!("rotate", |s, id: i64, deg: f64| about_centre(s, id, |c| Affine::rotate_about(-deg.to_radians(), c)));
    with!("scale", |s, id: i64, sx: f64, sy: f64| about_centre(s, id, |c| Affine::translate(c.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-c.to_vec2())));
    with!("delete", |s, id: i64| exec(s, Command::DeleteShape { id: id as ShapeId }).map(|_| ()));
    with!("duplicate", |s, id: i64| {
        let shape = find(s, id)?;
        let page = s.engine.doc.pages.iter().position(|p| p.layers.iter().any(|l| l.shapes.iter().any(|x| x.id == id as ShapeId))).unwrap_or(s.page);
        let ids = exec(s, Command::AddShape { page, layer: s.layer, shape })?;
        Ok::<_, Box<EvalAltResult>>(ids.first().copied().unwrap_or(0) as i64)
    });
    with!("group", |s, ids: Array| {
        let ids = exec(s, Command::Group { ids: ids_of(&ids) })?;
        Ok::<_, Box<EvalAltResult>>(ids.first().copied().unwrap_or(0) as i64)
    });
    with!("ungroup", |s, id: i64| exec(s, Command::Ungroup { id: id as ShapeId }).map(|ids| array(&ids)));
    with!("bbox", |s, id: i64| {
        let b = find(s, id)?.bbox();
        let mut m = Map::new();
        for (k, v) in [("x", b.x0), ("y", b.y0), ("w", b.width()), ("h", b.height())] {
            m.insert(k.into(), Dynamic::from(v));
        }
        Ok::<_, Box<EvalAltResult>>(m)
    });
    with!("selection", |s| array(&s.selection));
    with!("select", |s, ids: Array| s.selection = ids_of(&ids));
    with!("shapes", |s| {
        let page = &s.engine.doc.pages[s.page];
        array(&page.layers.iter().flat_map(|l| l.shapes.iter().map(|x| x.id)).collect::<Vec<_>>())
    });
    with!("page_width", |s| s.engine.doc.pages[s.page].width);
    with!("page_height", |s| s.engine.doc.pages[s.page].height);
    with!("page_count", |s| s.engine.doc.pages.len() as i64);
    with!("add_page", |s, w: f64, h: f64| {
        exec(s, Command::AddPage { width: w, height: h })?;
        s.page = s.engine.doc.pages.len() - 1;
        Ok::<_, Box<EvalAltResult>>(s.page as i64)
    });
    with!("goto_page", |s, i: i64| {
        if i < 0 || i as usize >= s.engine.doc.pages.len() {
            return err::<()>(format!("no page {i}"));
        }
        s.page = i as usize;
        Ok::<_, Box<EvalAltResult>>(())
    });
    with!("apply", |s, json: ImmutableString| apply_json(s, &json, &Array::new()));
    with!("apply", |s, json: ImmutableString, recorded: Array| apply_json(s, &json, &recorded));
    // A macro's recorded selection stands for the current one, in order.
    with!("use_selection", |s, recorded: Array| {
        let now = s.selection.clone();
        if !recorded.is_empty() && now.len() < recorded.len() {
            return err::<()>(format!("this macro needs {} selected object(s)", recorded.len()));
        }
        for (old, new) in ids_of(&recorded).into_iter().zip(now) {
            s.ids.insert(old, new);
        }
        Ok::<_, Box<EvalAltResult>>(())
    });

    fn apply_json(s: &mut State, json: &str, recorded: &Array) -> Res<Array> {
        let mut v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("bad command JSON: {e}"))?;
        // Ink commands hold ink ids under "id", not shape ids.
        let ink = v.as_object().is_some_and(|o| o.keys().any(|k| k.contains("Ink")));
        if !ink {
            remap(&mut v, &s.ids);
        }
        let cmd: Command = serde_json::from_value(v).map_err(|e| format!("not a Curvexa command: {e}"))?;
        let made = exec(s, cmd)?;
        for (old, new) in ids_of(recorded).into_iter().zip(&made) {
            s.ids.insert(old, *new);
        }
        Ok(array(&made))
    }

    let result = e.run(source);
    drop(e);
    let st = Rc::try_unwrap(st).map_err(|_| "script state still in use")?.into_inner();
    result.map_err(|e| e.to_string())?;
    Ok(Outcome { doc: st.engine.doc, page: st.page, selection: st.selection, log: st.log })
}

/// A recorded macro as a script: replays on whatever is selected, the way
/// the recording's starting selection was used.
pub fn macro_source(recorded: &[(Command, Vec<ShapeId>)], selection: &[ShapeId]) -> String {
    let mut out = String::from("// Curvexa macro. Select as many objects as when it was recorded, then run it.\n");
    let list = |ids: &[ShapeId]| ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
    out.push_str(&format!("use_selection([{}]);\n", list(selection)));
    for (cmd, made) in recorded {
        let json = serde_json::to_string(cmd).unwrap_or_default();
        // A JSON string is a valid Rhai string literal.
        let lit = serde_json::to_string(&json).unwrap_or_default();
        if made.is_empty() {
            out.push_str(&format!("apply({lit});\n"));
        } else {
            out.push_str(&format!("apply({lit}, [{}]);\n", list(made)));
        }
    }
    out
}

/// The plugin folders: `plugins` in the working folder and beside the
/// program, and Curvexa\plugins under the user's application-data folder (last).
pub fn plugin_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::current_dir().ok().map(|d| d.join("plugins")).into_iter().collect();
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("plugins"))) {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    if let Some(d) = curvexa_core::dirs::config() {
        dirs.push(d.join("plugins"));
    }
    dirs
}

/// Plugins found: (menu name, script). The name is the script's first
/// `//!` line, else its file name.
pub fn plugins() -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    for d in plugin_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "rhai")).collect();
        files.sort();
        for p in files {
            let first = std::fs::read_to_string(&p).ok().and_then(|s| s.lines().next().and_then(|l| l.strip_prefix("//!")).map(|l| l.trim().to_string()));
            let name = first.filter(|n| !n.is_empty()).unwrap_or_else(|| p.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()));
            out.push((name, p));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_and_edits() {
        let doc = Document::new(595.0, 842.0);
        let src = r##"
            let r = rect(mm(10), mm(10), mm(50), mm(20));
            fill(r, "#ff0000");
            outline(r, 2.0, "#000000");
            let stars = [];
            for i in 0..5 {
                let s = star(100.0 + i * 60.0, 300.0, 25.0, 5, 0.4);
                fill_cmyk(s, 0, 20, 100, 0);
                stars.push(s);
            }
            let g = group(stars);
            move_by(g, 0.0, 100.0);
            let b = bbox(g);
            print(`stars ${b.w.round()} wide`);
            select([r, g]);
        "##;
        let out = run(&doc, 0, 0, &[], src).unwrap();
        let shapes = &out.doc.pages[0].layers[0].shapes;
        assert_eq!(shapes.len(), 2);
        assert_eq!(shapes[0].fill, Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }));
        let b = shapes[0].bbox();
        assert!((b.x0 - 10.0 * 72.0 / 25.4).abs() < 1.5 && (b.width() - 50.0 * 72.0 / 25.4).abs() < 2.5, "{b:?}");
        assert!((shapes[1].bbox().center().y - 400.0).abs() < 3.0);
        assert_eq!(out.log, ["stars 288.0 wide"]);
        assert_eq!(out.selection.len(), 2);
        // Errors come back as messages, and the document is untouched.
        assert!(run(&doc, 0, 0, &[], "fill(99, \"#zz\")").is_err());
        assert!(run(&doc, 0, 0, &[], "loop {}").is_err(), "runaway scripts stop");
    }

    /// Recording in the engine, then replaying the macro on another object.
    #[test]
    fn macro_replays_on_a_new_selection() {
        let mut e = Engine::new(Document::new(400.0, 400.0));
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap()[0];
        let b = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Ellipse { rx: 5.0, ry: 5.0 }, Affine::translate((200.0, 200.0))) }).unwrap()[0];
        // Record: fill the selected object blue, move it 50 right, and draw a copy-sized square beside it.
        e.recording = Some(vec![]);
        e.apply(Command::SetFill { id: a, fill: Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }) }).unwrap();
        e.preview(Command::Transform { id: a, by: Affine::translate((25.0, 0.0)) }).unwrap();
        e.preview(Command::Transform { id: a, by: Affine::translate((50.0, 0.0)) }).unwrap();
        e.commit();
        let made = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 5.0, h: 5.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap();
        e.apply(Command::SetOpacity { id: made[0], opacity: 0.5 }).unwrap();
        let rec = e.recording.take().unwrap();
        assert_eq!(rec.len(), 4, "the drag is one step");
        let src = macro_source(&rec, &[a]);
        // Replayed on the ellipse.
        let out = run(&e.doc, 0, 0, &[b], &src).unwrap();
        let ell = out.doc.find(b).unwrap();
        assert_eq!(ell.fill, Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }));
        assert!((ell.bbox().center().x - 250.0).abs() < 1e-6);
        let new = out.doc.pages[0].layers[0].shapes.last().unwrap();
        assert!((new.opacity - 0.5).abs() < 1e-9, "the new square's id was followed");
        // The rectangle the macro was recorded on is untouched by the replay.
        assert_eq!(out.doc.find(a), e.doc.find(a));
    }
}
