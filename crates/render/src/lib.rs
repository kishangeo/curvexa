//! Curvexa CPU renderer (tiny-skia). Used for the canvas, PNG export and tests.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use kurbo::{Affine, BezPath, PathEl};
use curvexa_core::{Color, Document, Fill, Geometry, Page, Shape, gradient_line};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed}};
use tiny_skia::{FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, RadialGradient, SpreadMode, Transform};

pub fn to_skia(path: &BezPath) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => pb.move_to(p.x as f32, p.y as f32),
            PathEl::LineTo(p) => pb.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(a, p) => pb.quad_to(a.x as f32, a.y as f32, p.x as f32, p.y as f32),
            PathEl::CurveTo(a, b, p) => {
                pb.cubic_to(a.x as f32, a.y as f32, b.x as f32, b.y as f32, p.x as f32, p.y as f32)
            }
            PathEl::ClosePath => pb.close(),
        }
    }
    pb.finish()
}

fn skia_color(c: Color) -> tiny_skia::Color {
    let [r, g, b] = c.to_rgb().map(|v| v.clamp(0.0, 1.0) as f32);
    tiny_skia::Color::from_rgba(r, g, b, 1.0).unwrap()
}

fn solid(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(skia_color(c));
    p
}

/// Draws a page's visible shapes with `view` mapping page points to pixels.
pub fn draw_page(pm: &mut Pixmap, page: &Page, view: Affine) {
    draw_pieces(pm, page.drawn().iter().map(|p| &p.1), view);
}

/// How far a shape's outline (mitred corners, arrowheads) reaches past its path, in page units.
fn reach(shape: &Shape) -> f64 {
    let Some(s) = &shape.stroke else { return 0.0 };
    let head = |a: &curvexa_core::outline::Arrow| {
        let b = kurbo::Shape::bounding_box(&a.head);
        b.x0.abs().max(b.x1.abs()).hypot(b.y0.abs().max(b.y1.abs()))
    };
    let line = s.width * if s.join == curvexa_core::Join::Miter { s.miter_ratio().max(1.0) } else { 1.0 };
    [&s.start_arrow, &s.end_arrow].into_iter().flatten().map(head).fold(line, f64::max)
}

/// The part of the page a drawn piece can leave marks on.
pub fn marked(shape: &Shape) -> kurbo::Rect {
    let r = shape.shadow.as_ref().map_or(0.0, |s| s.blur * 1.5 + s.dx.abs().max(s.dy.abs())) + reach(shape);
    match &shape.geometry {
        Geometry::Group(kids) if shape.shadow.is_none() && !kids.is_empty() => kids.iter().map(marked).reduce(|a, b| a.union(b)).unwrap_or_default(),
        _ => shape.bbox().inflate(r, r),
    }
}

/// The page area `shapes` cover as seen: outlines, arrowheads and shadows included, what PowerClips
/// hide left out.
pub fn seen(page: &Page) -> Option<kurbo::Rect> {
    let drawn = page.drawn();
    // Cut to the PowerClip frames a piece is drawn inside.
    let cut = |r: kurbo::Rect, s: &Shape| s.clip.iter().fold(r, |r, c| r.intersect(kurbo::Shape::bounding_box(&c.0)));
    let union = |a: kurbo::Rect, b: kurbo::Rect| a.union(b);
    let exact = drawn
        .iter()
        .filter(|(_, s)| s.shadow.is_none())
        .map(|(_, s)| {
            let half = s.stroke.as_ref().map_or(0.0, |k| k.width / 2.0);
            cut(s.bbox().inflate(half, half), s)
        })
        .reduce(union)?;
    // Mitred corners, arrowheads and shadows reach further: looked for in a small picture.
    let loose = drawn.iter().map(|(_, s)| cut(marked(s), s)).reduce(union)?.union(exact);
    let k = 1000.0 / loose.width().max(loose.height()).max(1e-6);
    let Some(mut pm) = Pixmap::new((loose.width() * k).ceil() as u32 + 2, (loose.height() * k).ceil() as u32 + 2) else { return Some(exact) };
    draw_pieces(&mut pm, drawn.iter().map(|p| &p.1), Affine::scale(k) * Affine::translate(-loose.origin().to_vec2()));
    let w = pm.width() as usize;
    let mut ink: Option<[usize; 4]> = None;
    for (i, _) in pm.pixels().iter().enumerate().filter(|(_, p)| p.alpha() > 2) {
        let (x, y) = (i % w, i / w);
        let b = ink.get_or_insert([x, y, x, y]);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    let Some(b) = ink else { return Some(exact) };
    let r = kurbo::Rect::new(loose.x0 + b[0] as f64 / k, loose.y0 + b[1] as f64 / k, loose.x0 + (b[2] + 1) as f64 / k, loose.y0 + (b[3] + 1) as f64 / k);
    // A pixel more than the exact edge is only its smoothing.
    let near = 1.5 / k;
    let side = |e: f64, seen: f64, out: f64| if (seen - e) * out > near { seen } else { e };
    Some(kurbo::Rect::new(side(exact.x0, r.x0, -1.0), side(exact.y0, r.y0, -1.0), side(exact.x1, r.x1, 1.0), side(exact.y1, r.y1, 1.0)))
}

/// The drawing with only the objects `ids` of `page` in it, on one page cut to them; None if there are none.
pub fn only(doc: &Document, page: usize, ids: &[curvexa_core::ShapeId]) -> Option<Document> {
    let mut pg = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page))?;
    for l in &mut pg.layers {
        l.shapes.retain(|s| ids.contains(&s.id));
    }
    pg.layers.retain(|l| !l.shapes.is_empty());
    let area = seen(&pg)?;
    let to = Affine::translate(-area.origin().to_vec2());
    for s in pg.layers.iter_mut().flat_map(|l| &mut l.shapes) {
        s.transform = to * s.transform;
    }
    pg.guides.clear();
    // A line drawn without width still needs a page.
    (pg.width, pg.height) = (area.width().max(0.1), area.height().max(0.1));
    Some(Document { pages: vec![pg], master: vec![], ..doc.clone() })
}

/// What [`Page::drawn`] gives, drawn.
fn draw_pieces<'a>(pm: &mut Pixmap, pieces: impl Iterator<Item = &'a Shape>, view: Affine) {
    let c = view.as_coeffs().map(|v| v as f32);
    let ts = Transform::from_row(c[0], c[1], c[2], c[3], c[4], c[5]);
    let on_screen = |shape: &Shape| view.transform_rect_bbox(marked(shape)).inflate(2.0, 2.0);
    let all = kurbo::Rect::new(0.0, 0.0, pm.width() as f64, pm.height() as f64);
    // The masks last made, as runs of pieces share them (bevels, PowerClips, pattern transparency).
    let mut clipped: Option<(&[(BezPath, bool)], Option<tiny_skia::Mask>)> = None;
    let mut seen_through: Option<(&std::sync::Arc<Vec<Shape>>, Option<tiny_skia::Mask>)> = None;
    for shape in pieces {
        if let Some(sh) = &shape.shadow {
            // A shadow piece: its tinted, feathered silhouette, at the view's resolution.
            let c = view.as_coeffs();
            let px = (c[0] * c[3] - c[1] * c[2]).abs().sqrt();
            if let Some((img, rect, px)) = shadow_image(shape, px, Some(view.inverse().transform_rect_bbox(all))) {
                let place = view * Affine::translate(rect.origin().to_vec2()) * Affine::scale(1.0 / px);
                let paint = tiny_skia::PixmapPaint { blend_mode: blend_mode(sh.blend), quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
                pm.draw_pixmap(0, 0, img.as_ref(), &paint, skia_ts(place), None);
            }
            continue;
        }
        // PowerClip contents: a mask of the frame outlines they sit inside.
        // Nothing of it in this picture. (A number gone wrong is left to the painter.)
        let place = on_screen(shape);
        if place.x1 < all.x0 || place.x0 > all.x1 || place.y1 < all.y0 || place.y0 > all.y1 {
            continue;
        }
        if !shape.clip.is_empty() && clipped.as_ref().is_none_or(|c| c.0 != &shape.clip[..]) {
            clipped = Some((&shape.clip, clip_mask(pm.width(), pm.height(), &shape.clip, ts)));
        }
        let mask = clipped.as_ref().filter(|_| !shape.clip.is_empty()).and_then(|c| c.1.as_ref());
        if !shape.clip.is_empty() && mask.is_none() {
            continue; // Clipped to nothing.
        }
        if shape.opacity <= 0.0 {
            continue;
        }
        if shape.opacity >= 1.0 && shape.blend.is_normal() && shape.fade.is_none() && shape.mask_pieces.is_none() {
            draw_shape(pm, shape, ts, mask);
            continue;
        }
        // Drawn apart, so that fill and outline do not show through each other, then laid down.
        // Only the object's own box on screen is needed; the merge modes done by hand work on
        // the whole canvas.
        let by_hand = matches!(shape.blend, curvexa_core::Blend::Add | curvexa_core::Blend::Subtract | curvexa_core::Blend::Texturize);
        let r = if by_hand { all } else { place };
        let (x0, y0) = (r.x0.floor().max(0.0), r.y0.floor().max(0.0));
        let (x1, y1) = (r.x1.ceil().min(all.x1), r.y1.ceil().min(all.y1));
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let (x, y, w, h) = (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
        let here = ts.post_translate(-x0 as f32, -y0 as f32);
        let Some(mut tmp) = Pixmap::new(w, h) else { continue };
        let mask = mask.and_then(|m| cut(m, x, y, w, h));
        if let Geometry::Group(kids) = &shape.geometry {
            // A group that mixes as one object.
            draw_pieces(&mut tmp, kids.iter(), Affine::translate((-x0, -y0)) * view);
            if let Some(m) = &mask {
                tmp.apply_mask(m);
            }
        } else {
            draw_shape(&mut tmp, shape, here, mask.as_ref());
        }
        // Fountain transparency.
        if let Some(m) = shape.fade.and_then(|f| fade_mask(w, h, &f, shape.bbox(), here)) {
            tmp.apply_mask(&m);
        }
        // Pattern or texture transparency.
        if let Some(p) = &shape.mask_pieces {
            if seen_through.as_ref().is_none_or(|s| !std::sync::Arc::ptr_eq(s.0, p)) {
                seen_through = Some((p, pieces_mask(pm.width(), pm.height(), p, ts)));
            }
            if let Some(m) = seen_through.as_ref().and_then(|s| cut(s.1.as_ref()?, x, y, w, h)) {
                tmp.apply_mask(&m);
            }
        }
        if by_hand {
            composite_corel(pm, &tmp, shape.blend, shape.opacity);
            continue;
        }
        let paint = tiny_skia::PixmapPaint { opacity: shape.opacity as f32, blend_mode: blend_mode(shape.blend), ..Default::default() };
        pm.draw_pixmap(x as i32, y as i32, tmp.as_ref(), &paint, Transform::identity(), None);
    }
}

/// The part of `m` from (`x`, `y`), `w` by `h`.
fn cut(m: &tiny_skia::Mask, x: u32, y: u32, w: u32, h: u32) -> Option<tiny_skia::Mask> {
    let mut out = tiny_skia::Mask::new(w, h)?;
    for (row, to) in out.data_mut().chunks_exact_mut(w as usize).enumerate() {
        let from = (y as usize + row) * m.width() as usize + x as usize;
        to.copy_from_slice(&m.data()[from..from + w as usize]);
    }
    Some(out)
}

/// CorelDRAW's Add, Subtract and Texturize, which tiny-skia lacks: `src` laid
/// over `dst` pixel by pixel, weighted by its coverage and `opacity`.
fn composite_corel(dst: &mut Pixmap, src: &Pixmap, mode: curvexa_core::Blend, opacity: f64) {
    let (d, s) = (dst.data_mut(), src.data());
    for i in 0..s.len() / 4 {
        let a = s[i * 4 + 3] as f64 / 255.0 * opacity;
        if a <= 0.0 {
            continue;
        }
        let sa = (s[i * 4 + 3] as f64).max(1.0);
        let da = d[i * 4 + 3] as f64 / 255.0;
        // Straight (not premultiplied) source colour; the destination is the page (opaque) or the desk.
        let sc: [f64; 3] = std::array::from_fn(|c| s[i * 4 + c] as f64 / sa);
        let dc: [f64; 3] = std::array::from_fn(|c| if da > 0.0 { d[i * 4 + c] as f64 / 255.0 / da } else { 1.0 });
        let grey = 0.299 * sc[0] + 0.587 * sc[1] + 0.114 * sc[2];
        // Coverage after laying this pixel down (premultiplied output uses it).
        let out_a = da + a * (1.0 - da);
        for c in 0..3 {
            let r = match mode {
                curvexa_core::Blend::Add => (dc[c] + sc[c]).min(1.0),
                curvexa_core::Blend::Subtract => (dc[c] + sc[c] - 1.0).max(0.0),
                _ => dc[c] * grey,
            };
            let out = dc[c] + (r - dc[c]) * a;
            d[i * 4 + c] = (out * out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        d[i * 4 + 3] = (out_a * 255.0).round() as u8;
    }
}

/// A lightness mask from drawn pieces (white opaque, black clear).
fn pieces_mask(w: u32, h: u32, pieces: &[curvexa_core::Shape], ts: Transform) -> Option<tiny_skia::Mask> {
    let mut pm = Pixmap::new(w, h)?;
    for p in pieces {
        let cm = (!p.clip.is_empty()).then(|| clip_mask(w, h, &p.clip, ts)).flatten();
        draw_shape(&mut pm, p, ts, cm.as_ref());
    }
    Some(tiny_skia::Mask::from_pixmap(pm.as_ref(), tiny_skia::MaskType::Luminance))
}

/// The alpha mask of a fountain transparency over an object filling `bbox` (page space).
fn fade_mask(w: u32, h: u32, f: &curvexa_core::Fade, bbox: kurbo::Rect, ts: Transform) -> Option<tiny_skia::Mask> {
    let (a, b) = f.ends(bbox);
    let pt = |p: kurbo::Point| Point::from_xy(p.x as f32, p.y as f32);
    let stop = |pos: f32, alpha: f64| GradientStop::new(pos, tiny_skia::Color::from_rgba(0.0, 0.0, 0.0, alpha.clamp(0.0, 1.0) as f32).unwrap());
    let stops = vec![stop(0.0, f.start), stop(1.0, f.end)];
    let shader = if f.radial {
        RadialGradient::new(pt(a), 0.0, pt(a), (b - a).hypot() as f32, stops, SpreadMode::Pad, ts)?
    } else {
        LinearGradient::new(pt(a), pt(b), stops, SpreadMode::Pad, ts)?
    };
    let mut pm = Pixmap::new(w, h)?;
    pm.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32)?, &Paint { shader, ..Default::default() }, Transform::identity(), None);
    Some(tiny_skia::Mask::from_pixmap(pm.as_ref(), tiny_skia::MaskType::Alpha))
}

fn skia_ts(a: Affine) -> Transform {
    let c = a.as_coeffs().map(|v| v as f32);
    Transform::from_row(c[0], c[1], c[2], c[3], c[4], c[5])
}

/// Half as wide and high, each pixel the mean of four.
fn half(p: &Pixmap) -> Option<Pixmap> {
    let (w, h, px) = (p.width() as usize, p.height() as usize, p.data());
    let mut to = Pixmap::new(w.div_ceil(2) as u32, h.div_ceil(2) as u32)?;
    for (y, row) in to.data_mut().chunks_exact_mut(w.div_ceil(2) * 4).enumerate() {
        let line = |y: usize| &px[y.min(h - 1) * w * 4..][..w * 4];
        let (a, b) = (line(2 * y), line(2 * y + 1));
        for (x, t) in row.chunks_exact_mut(4).enumerate() {
            let (l, r) = (x * 8, (2 * x + 1).min(w - 1) * 4);
            for c in 0..4 {
                t[c] = ((a[l + c] as u16 + a[r + c] as u16 + b[l + c] as u16 + b[r + c] as u16 + 2) / 4) as u8;
            }
        }
    }
    Some(to)
}

/// The picture made smaller `k` times by half, never holding it in full.
fn shrunk(png: &[u8], k: u32) -> Option<Pixmap> {
    fn add<const N: usize>(sum: &mut [[u32; 4]], row: &[u8], n: usize) {
        for (s, block) in sum.iter_mut().zip(row.as_chunks::<N>().0.chunks(n)) {
            for p in block {
                match N {
                    1 => s[0] += p[0] as u32,
                    3 => (0..3).for_each(|c| s[c] += p[c] as u32),
                    // Straight opacity: colours count by it.
                    _ => {
                        let a = p[N - 1] as u32;
                        (0..N - 1).for_each(|c| s[c] += p[c] as u32 * a);
                        s[3] += a;
                    }
                }
            }
        }
    }
    let mut from = png::Decoder::new(std::io::Cursor::new(png));
    from.set_transformations(png::Transformations::normalize_to_color8());
    let mut from = from.read_info().ok()?;
    if from.info().interlaced {
        return None;
    }
    let (w, h, n) = (from.info().width as usize, from.info().height as usize, 1usize << k);
    let parts = from.output_color_type().0.samples();
    let mut to = Pixmap::new(w.div_ceil(n) as u32, h.div_ceil(n) as u32)?;
    let mut sum = vec![[0u32; 4]; w.div_ceil(n)];
    for (y, out) in to.data_mut().chunks_exact_mut(w.div_ceil(n) * 4).enumerate() {
        let rows = n.min(h - y * n);
        sum.fill([0; 4]);
        for _ in 0..rows {
            let row = from.next_row().ok()??;
            match parts {
                1 => add::<1>(&mut sum, row.data(), n),
                2 => add::<2>(&mut sum, row.data(), n),
                3 => add::<3>(&mut sum, row.data(), n),
                _ => add::<4>(&mut sum, row.data(), n),
            }
        }
        for (x, (s, t)) in sum.iter().zip(out.as_chunks_mut::<4>().0).enumerate() {
            let count = (rows * n.min(w - x * n)) as u32;
            let mean = |v: u32, one: u32| ((v + count * one / 2) / (count * one)) as u8;
            *t = match parts {
                1 => [mean(s[0], 1), mean(s[0], 1), mean(s[0], 1), 255],
                3 => [mean(s[0], 1), mean(s[1], 1), mean(s[2], 1), 255],
                2 => [mean(s[0], 255), mean(s[0], 255), mean(s[0], 255), mean(s[3], 1)],
                _ => [mean(s[0], 255), mean(s[1], 255), mean(s[2], 255), mean(s[3], 1)],
            };
        }
    }
    Some(to)
}

/// Pictures with more pixels than this are held smaller until they are drawn larger.
const HELD: u64 = 40_000_000;

/// What the unpacked pictures may take together, in bytes; those not drawn for longest go first.
const ALL_HELD: usize = 1_500_000_000;

/// Unpacked image and its copies, each half the one before: drawn much smaller, the full one
/// would skip over thin lines. The first is large enough for `wide` x `high` pixels, if the
/// image is. Known by the address of its shared bytes, which are kept, so that no others get it.
fn unpacked(png: &Arc<[u8]>, wide: f64, high: f64) -> Option<Arc<Vec<Pixmap>>> {
    #[derive(Default)]
    struct Slot {
        used: AtomicU64,
        bytes: AtomicUsize,
        /// How many times the first is halved, and all of them. (None at all: damaged.)
        sizes: Mutex<Option<(u32, Arc<Vec<Pixmap>>)>>,
    }
    type Slots = HashMap<usize, (Arc<[u8]>, Arc<Slot>)>;
    // One for all threads: the canvas's bands are drawn on new threads each time.
    static SLOTS: LazyLock<Mutex<Slots>> = LazyLock::new(Default::default);
    static CLOCK: AtomicU64 = AtomicU64::new(0);
    let side = |at: usize| png.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let (w, h) = (side(16)?, side(20)?);
    let key = png.as_ptr() as usize;
    let slot = SLOTS.lock().unwrap_or_else(|e| e.into_inner()).entry(key).or_insert_with(|| (png.clone(), Default::default())).1.clone();
    slot.used.store(CLOCK.fetch_add(1, Relaxed), Relaxed);
    let size = |k: u32| (w.div_ceil(1 << k), h.div_ceil(1 << k));
    let most = (0..16).find(|k| size(*k).0 as u64 * size(*k).1 as u64 <= HELD).unwrap_or(16);
    let k = (0..=most).rev().find(|k| size(*k).0 as f64 >= wide && size(*k).1 as f64 >= high).unwrap_or(0);
    // Other pictures can be unpacked meanwhile; whoever wants this one waits for it.
    let mut held = slot.sizes.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((first, sizes)) = &*held
        && *first <= k
    {
        return Some(sizes.clone());
    }
    let (k, first) = match (k > 0).then(|| shrunk(png, k)).flatten() {
        Some(p) => (k, Some(p)),
        None => (0, Pixmap::decode_png(png).ok()),
    };
    let mut sizes: Vec<Pixmap> = first.into_iter().collect();
    while let Some(p) = sizes.last().filter(|p| p.width().max(p.height()) > 32).and_then(half) {
        sizes.push(p);
    }
    slot.bytes.store(sizes.iter().map(|p| p.data().len()).sum(), Relaxed);
    let sizes = Arc::new(sizes);
    *held = Some((k, sizes.clone()));
    drop(held);
    let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    while slots.values().map(|s| s.1.bytes.load(Relaxed)).sum::<usize>() > ALL_HELD
        && let Some(old) = slots.iter().filter(|s| *s.0 != key).min_by_key(|s| s.1.1.used.load(Relaxed)).map(|s| *s.0)
    {
        slots.remove(&old);
    }
    Some(sizes)
}

/// Unpacks the page's pictures, several at a time, so that drawing it does not wait for each.
pub fn unpack(page: &Page) {
    fn find<'a>(shapes: &'a [Shape], out: &mut HashMap<usize, &'a Arc<[u8]>>) {
        for s in shapes {
            match &s.geometry {
                Geometry::Image { png, .. } => {
                    out.insert(png.as_ptr() as usize, png);
                }
                Geometry::Group(kids) => find(kids, out),
                Geometry::Clip { contents, .. } => find(contents, out),
                _ => {}
            }
        }
    }
    let mut all = HashMap::new();
    page.layers.iter().filter(|l| l.visible).for_each(|l| find(&l.shapes, &mut all));
    let all: Vec<_> = all.into_values().collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|sc| {
        for _ in 0..all.len().min(4) {
            sc.spawn(|| {
                while let Some(png) = all.get(next.fetch_add(1, Relaxed)) {
                    unpacked(png, 0.0, 0.0);
                }
            });
        }
    });
}

fn blend_mode(b: curvexa_core::Blend) -> tiny_skia::BlendMode {
    use curvexa_core::Blend as B;
    use tiny_skia::BlendMode as T;
    match b {
        B::Normal => T::SourceOver,
        B::Multiply => T::Multiply,
        B::Screen => T::Screen,
        B::Overlay => T::Overlay,
        B::Darken => T::Darken,
        B::Lighten => T::Lighten,
        B::ColorDodge => T::ColorDodge,
        B::ColorBurn => T::ColorBurn,
        B::HardLight => T::HardLight,
        B::SoftLight => T::SoftLight,
        B::Difference => T::Difference,
        B::Exclusion => T::Exclusion,
        B::Hue => T::Hue,
        B::Saturation => T::Saturation,
        B::Color => T::Color,
        B::Luminosity => T::Luminosity,
        // Composited by hand (see `composite_corel`); never reaches tiny-skia.
        B::Add | B::Subtract | B::Texturize => T::SourceOver,
    }
}

/// A feather wider than this many pixels is drawn coarser: nothing finer is left in it.
const FEATHER_MAX_PX: f64 = 48.0;

/// Largest side of a shadow raster, in pixels; bigger shadows are drawn coarser.
const SHADOW_MAX_PX: f64 = 6000.0;

/// A shadow piece (see `Shape::leaves`) rasterised at `px_per_pt`: the tinted,
/// feathered silhouette, and the page rectangle the pixels cover. The shadow's
/// own opacity is in the pixels; its blend mode is for the caller.
/// Only what falls in `seen` (page points) is drawn, if given. Also returns the pixels per point
/// it was drawn at.
pub fn shadow_image(piece: &curvexa_core::Shape, px_per_pt: f64, seen: Option<kurbo::Rect>) -> Option<(Pixmap, kurbo::Rect, f64)> {
    let sh = piece.shadow.as_ref()?;
    let parts = piece.silhouette();
    let bbox = parts.iter().map(|p| p.bbox()).reduce(|a, b| a.union(b))?;
    let line = parts.iter().filter_map(|p| p.stroke.as_ref()).map(|s| s.width).fold(0.0, f64::max);
    let margin = sh.blur * 1.5 + line + 1.0;
    let rect = (bbox + kurbo::Vec2::new(sh.dx, sh.dy)).inflate(margin, margin);
    let mut px = px_per_pt.min(FEATHER_MAX_PX / sh.blur.max(1e-9));
    let mut rect = rect;
    if let Some(seen) = seen {
        // With room for the feather to reach in from outside, and on the same pixel grid
        // whatever part is seen, so that the canvas's bands join.
        let seen = rect.intersect(seen.inflate(sh.blur * 2.0 + 4.0 / px, sh.blur * 2.0 + 4.0 / px));
        if seen.width() <= 0.0 || seen.height() <= 0.0 {
            return None;
        }
        let snap = |v: f64, from: f64| from + ((v - from) * px).floor() / px;
        rect = kurbo::Rect::new(snap(seen.x0, rect.x0), snap(seen.y0, rect.y0), seen.x1, seen.y1);
    }
    px = px.min(SHADOW_MAX_PX / rect.width().max(rect.height()).max(1e-9));
    let (w, h) = ((rect.width() * px).ceil() as u32, (rect.height() * px).ceil() as u32);
    let mut pm = Pixmap::new(w.max(1), h.max(1))?;
    // Page -> pixels, with the shadow's offset: the whole silhouette (clips included) moves.
    let to_px = skia_ts(Affine::scale(px) * Affine::translate(kurbo::Vec2::new(sh.dx, sh.dy) - rect.origin().to_vec2()));
    for part in &parts {
        let mask = (!part.clip.is_empty()).then(|| clip_mask(pm.width(), pm.height(), &part.clip, to_px)).flatten();
        if part.clip.is_empty() || mask.is_some() {
            draw_shape(&mut pm, part, to_px, mask.as_ref());
        }
    }
    let (pw, ph) = (pm.width() as usize, pm.height() as usize);
    let mut alpha: Vec<u8> = pm.data().chunks_exact(4).map(|p| p[3]).collect();
    blur_alpha(&mut alpha, pw, ph, (sh.blur * px).round() as usize);
    let [r, g, b] = sh.color.to_rgb().map(|v| v.clamp(0.0, 1.0));
    let op = sh.opacity.clamp(0.0, 1.0);
    for (px, a) in pm.data_mut().chunks_exact_mut(4).zip(alpha) {
        let a = a as f64 / 255.0 * op;
        px.copy_from_slice(&[r * a, g * a, b * a, a].map(|v| (v * 255.0).round() as u8));
    }
    Some((pm, rect, px))
}

/// Feathers an alpha mask: three box blurs, close to a Gaussian spreading about `radius` pixels.
fn blur_alpha(a: &mut [u8], w: usize, h: usize, radius: usize) {
    let r = (radius as f64 / 1.7).round() as usize;
    if r == 0 {
        return;
    }
    let mut tmp = vec![0u8; a.len()];
    for _ in 0..3 {
        box_pass(a, &mut tmp, w, h, r, true);
        box_pass(&tmp, a, w, h, r, false);
    }
}

fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    let div = (2 * r + 1) as u32;
    for line in 0..lines {
        // Running sum over the window [i - r, i + r], edges as transparent.
        let mut sum: u32 = (0..=r.min(len - 1)).map(|i| src[at(line, i)] as u32).sum();
        for i in 0..len {
            dst[at(line, i)] = ((sum + div / 2) / div) as u8;
            if i + r + 1 < len {
                sum += src[at(line, i + r + 1)] as u32;
            }
            if i >= r {
                sum -= src[at(line, i - r)] as u32;
            }
        }
    }
}

/// A shadow piece as an image object at `dpi`, for exports. The shadow's blend mode is kept.
pub fn shadow_as_image(piece: &curvexa_core::Shape, dpi: f64) -> Option<curvexa_core::Shape> {
    let (pm, rect, _) = shadow_image(piece, dpi / 72.0, None)?;
    let png = pm.encode_png().ok()?;
    let geometry = curvexa_core::Geometry::Image { w: rect.width(), h: rect.height(), png: png.into() };
    let mut img = curvexa_core::Shape::new(geometry, Affine::translate(rect.origin().to_vec2()));
    img.stroke = None;
    img.blend = piece.shadow.as_ref()?.blend;
    Some(img)
}

fn clip_mask(w: u32, h: u32, clips: &[(BezPath, bool)], ts: Transform) -> Option<tiny_skia::Mask> {
    let mut mask = tiny_skia::Mask::new(w, h)?;
    for (i, (path, even_odd)) in clips.iter().enumerate() {
        let path = to_skia(path)?;
        let rule = if *even_odd { FillRule::EvenOdd } else { FillRule::Winding };
        if i == 0 {
            mask.fill_path(&path, rule, true, ts);
        } else {
            mask.intersect_path(&path, rule, true, ts);
        }
    }
    Some(mask)
}

fn draw_shape(pm: &mut Pixmap, shape: &curvexa_core::Shape, ts: Transform, mask: Option<&tiny_skia::Mask>) {
    if let curvexa_core::Geometry::Image { w, h, png } = &shape.geometry {
        let at = ts.pre_concat(skia_ts(shape.transform));
        let (wide, high) = (at.sx.hypot(at.ky) as f64 * w.abs(), at.kx.hypot(at.sy) as f64 * h.abs());
        let sizes = unpacked(png, wide, high).unwrap_or_default();
        if let Some(img) = sizes.iter().rev().find(|p| p.width() as f64 >= wide && p.height() as f64 >= high).or(sizes.first()) {
            let fit = Affine::scale_non_uniform(w / img.width() as f64, h / img.height() as f64);
            let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
            pm.draw_pixmap(0, 0, img.as_ref(), &paint, ts.pre_concat(skia_ts(shape.transform * fit)), mask);
        }
        return;
    }
    let bez = shape.to_path();
    let paint = match &shape.fill {
        // Patterns arrive as their tile pieces (Shape::leaves); a stray one gets its main colour.
        Fill::None => None,
        Fill::Pattern(p) => Some(solid(p.average())),
        Fill::Texture(t) => Some(solid(t.average())),
        Fill::Mesh(m) => Some(solid(m.average())),
        Fill::Fountain(f) => {
            let b = kurbo::Shape::bounding_box(&bez);
            let pt = |p: kurbo::Point| Point::from_xy(p.x as f32, p.y as f32);
            let stops: Vec<GradientStop> = f.render_stops().iter().map(|s| GradientStop::new(s.pos as f32, skia_color(s.color))).collect();
            let shader = if f.kind == curvexa_core::fountain::Kind::Radial {
                let c = pt(f.centre(b));
                RadialGradient::new(c, 0.0, c, f.radius(b) as f32, stops, SpreadMode::Pad, Transform::identity())
            } else {
                let (a, e) = f.line(b);
                LinearGradient::new(pt(a), pt(e), stops, SpreadMode::Pad, Transform::identity())
            };
            Some(shader.map_or_else(|| solid(f.average()), |shader| Paint { shader, ..Default::default() }))
        }
        Fill::Solid(c) => Some(solid(*c)),
        Fill::Linear { start, end, angle } => {
            let (a, b) = gradient_line(kurbo::Shape::bounding_box(&bez), *angle);
            let stops = vec![GradientStop::new(0.0, skia_color(*start)), GradientStop::new(1.0, skia_color(*end))];
            let shader = LinearGradient::new(
                Point::from_xy(a.x as f32, a.y as f32),
                Point::from_xy(b.x as f32, b.y as f32),
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            );
            // A zero-size box gives no gradient; fall back to the start colour.
            Some(shader.map_or_else(|| solid(*start), |shader| Paint { shader, ..Default::default() }))
        }
    };
    // Open subpaths outline but never fill.
    if let (Some(paint), Some(area)) = (paint, to_skia(&curvexa_core::outline::closed_only(&bez))) {
        let rule = if shape.even_odd { FillRule::EvenOdd } else { FillRule::Winding };
        pm.fill_path(&area, &paint, rule, ts, mask);
    }
    if let Some(s) = &shape.stroke {
        let (line, heads) = curvexa_core::outline::arrows(&bez, s);
        let Some(path) = to_skia(&line) else { return };
        // Hairline (0) draws one device pixel wide, as in CorelDRAW.
        let mut st = tiny_skia::Stroke {
            width: s.width as f32,
            line_cap: match s.cap {
                curvexa_core::Cap::Butt => tiny_skia::LineCap::Butt,
                curvexa_core::Cap::Round => tiny_skia::LineCap::Round,
                curvexa_core::Cap::Square => tiny_skia::LineCap::Square,
            },
            line_join: match s.join {
                curvexa_core::Join::Miter => tiny_skia::LineJoin::Miter,
                curvexa_core::Join::Round => tiny_skia::LineJoin::Round,
                curvexa_core::Join::Bevel => tiny_skia::LineJoin::Bevel,
            },
            miter_limit: s.miter_ratio() as f32,
            ..Default::default()
        };
        let dash = s.dash_lengths();
        if !dash.is_empty() {
            st.dash = tiny_skia::StrokeDash::new(dash.iter().map(|&d| d as f32).collect(), s.dash_offset() as f32);
        }
        pm.stroke_path(&path, &solid(s.color), &st, ts, mask);
        for head in heads.iter().filter_map(to_skia) {
            pm.fill_path(&head, &solid(s.color), FillRule::Winding, ts, mask);
        }
    }
}

/// The part `area` (page points) of what [`Page::drawn`] gives, on white.
pub fn render_part<'a>(pieces: impl Iterator<Item = &'a Shape>, area: kurbo::Rect, dpi: f64) -> Option<Pixmap> {
    let px = dpi / 72.0;
    let mut pm = Pixmap::new((area.width() * px).ceil() as u32, (area.height() * px).ceil() as u32)?;
    pm.fill(tiny_skia::Color::WHITE);
    draw_pieces(&mut pm, pieces, Affine::scale(px) * Affine::translate(-area.origin().to_vec2()));
    Some(pm)
}

/// Renders one page at `dpi` on a white background.
pub fn render_page(doc: &Document, page: usize, dpi: f64) -> Result<Pixmap, String> {
    let composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let pg = &composed;
    let w = (pg.width * dpi / 72.0).ceil() as u32;
    let h = (pg.height * dpi / 72.0).ceil() as u32;
    let mut pm = Pixmap::new(w, h).ok_or(format!("bad page size {w}x{h} px"))?;
    pm.fill(tiny_skia::Color::WHITE);
    unpack(pg);
    draw_page(&mut pm, pg, Affine::scale(dpi / 72.0));
    Ok(pm)
}

/// The page as printed with overprints honoured: each plate rendered, then the
/// inks recombined (CMYK through `cms` when given; spot inks multiply in).
/// `view` maps page points to pixels; outside the page stays `outside` (RGBA).
pub fn render_overprint(doc: &Document, page: usize, view: Affine, w: u32, h: u32, cms: Option<&curvexa_core::cms::Cms>, outside: [u8; 4]) -> Option<Pixmap> {
    use curvexa_core::separations::{Plate, plate_page, plates};
    let composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page))?;
    let pg = &composed;
    let plates = plates(doc);
    let layers: Vec<(Plate, Pixmap)> = plates
        .iter()
        .filter_map(|&p| {
            let mut pm = Pixmap::new(w.max(1), h.max(1))?;
            pm.fill(tiny_skia::Color::WHITE);
            draw_page(&mut pm, &plate_page(pg, p, cms), view);
            Some((p, pm))
        })
        .collect();
    let naive = |c: [f64; 4]| [(1.0 - c[0]) * (1.0 - c[3]), (1.0 - c[1]) * (1.0 - c[3]), (1.0 - c[2]) * (1.0 - c[3])];
    let to_rgb = |c: [f64; 4]| cms.map_or_else(|| naive(c), |m| m.cmyk_to_rgb(c));
    let spot_rgb: Vec<[f64; 3]> = layers.iter().map(|(p, _)| to_rgb(p.ink_cmyk(doc))).collect();
    let mut out = Pixmap::new(w.max(1), h.max(1))?;
    let r = view.transform_rect_bbox(kurbo::Rect::new(0.0, 0.0, pg.width, pg.height));
    // Limitation: one profile lookup per pixel; fine for a preview at screen size.
    let mut memo: std::collections::HashMap<[u8; 4], [f64; 3]> = std::collections::HashMap::new();
    for y in 0..h.max(1) {
        for x in 0..w.max(1) {
            let i = (y * w.max(1) + x) as usize;
            let px = &mut out.pixels_mut()[i];
            if (x as f64) < r.x0 || (x as f64) >= r.x1 || (y as f64) < r.y0 || (y as f64) >= r.y1 {
                *px = tiny_skia::PremultipliedColorU8::from_rgba(outside[0], outside[1], outside[2], outside[3]).unwrap();
                continue;
            }
            let ink = |k: usize| 1.0 - layers[k].1.pixels()[i].demultiply().red() as f64 / 255.0;
            let key = [0, 1, 2, 3].map(|k| (ink(k) * 255.0).round() as u8);
            let mut rgb = *memo.entry(key).or_insert_with(|| to_rgb(key.map(|v| v as f64 / 255.0)));
            for k in 4..layers.len() {
                let t = ink(k);
                for c in 0..3 {
                    rgb[c] *= 1.0 - t * (1.0 - spot_rgb[k][c]);
                }
            }
            let b = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            *px = tiny_skia::PremultipliedColorU8::from_rgba(b[0], b[1], b[2], 255).unwrap();
        }
    }
    Some(out)
}

/// Film for a plate: `negative` swaps black and white, `mirror` flips left to right
/// (emulsion down).
pub fn film(pm: &mut Pixmap, negative: bool, mirror: bool) {
    let w = pm.width() as usize;
    if negative {
        for px in pm.pixels_mut() {
            let c = px.demultiply();
            *px = tiny_skia::PremultipliedColorU8::from_rgba(255 - c.red(), 255 - c.green(), 255 - c.blue(), 255).unwrap();
        }
    }
    if mirror {
        for row in pm.pixels_mut().chunks_mut(w) {
            row.reverse();
        }
    }
}

/// Renders the editing canvas: grey desktop, page with shadow, shapes.
/// `view` maps page points to canvas pixels.
pub fn render_canvas(page: &Page, view: Affine, w: u32, h: u32) -> Option<Pixmap> {
    // Working out the pieces (contours, extrusions, blends...) is the slow part: done once for
    // all the bands, and kept while only the view changes.
    thread_local! {
        static LAST: std::cell::RefCell<Option<(Page, std::sync::Arc<Vec<(usize, Shape)>>)>> = const { std::cell::RefCell::new(None) };
    }
    let kept = LAST.with_borrow(|l| l.as_ref().filter(|(p, _)| p == page).map(|(_, d)| d.clone()));
    let pieces = kept.unwrap_or_else(|| {
        let d = std::sync::Arc::new(page.drawn());
        LAST.set(Some((page.clone(), d.clone())));
        d
    });
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8) as u32;
    // Small views draw on one thread; large ones in horizontal bands, one per core.
    if threads < 2 || (w as u64) * (h as u64) < 400_000 {
        return render_band(page, &pieces, view, w.max(1), h.max(1), 0);
    }
    render_banded(page, &pieces, view, w, h, threads)
}

/// Rows `top..top + h` of the canvas.
fn render_band(page: &Page, pieces: &[(usize, Shape)], view: Affine, w: u32, h: u32, top: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(w, h)?;
    // The desk round the page (dark, to match the app's theme).
    pm.fill(tiny_skia::Color::from_rgba8(0x30, 0x33, 0x39, 0xFF));
    let view = Affine::translate((0.0, -(top as f64))) * view;
    draw_paper(&mut pm, page, view);
    draw_pieces(&mut pm, pieces.iter().map(|p| &p.1), view);
    Some(pm)
}

/// The canvas drawn as `bands` horizontal bands on as many threads. Each band is drawn with
/// a margin above and below, so blurs and shadows reaching across a band's edge come out
/// as in one piece; only its own rows are kept.
// Limitation: a blur wider than MARGIN px can show a seam at a band edge; widen MARGIN if seen.
fn render_banded(page: &Page, pieces: &[(usize, Shape)], view: Affine, w: u32, h: u32, bands: u32) -> Option<Pixmap> {
    const MARGIN: u32 = 96;
    let mut pm = Pixmap::new(w, h)?;
    let band = h.div_ceil(bands);
    let row = w as usize * 4;
    let pieces: Vec<Option<(u32, u32, Pixmap)>> = std::thread::scope(|sc| {
        let jobs: Vec<_> = (0..bands)
            .map(|b| {
                sc.spawn(move || {
                    let (y0, y1) = (b * band, ((b + 1) * band).min(h));
                    if y0 >= y1 {
                        return None;
                    }
                    let (top, bottom) = (y0.saturating_sub(MARGIN), (y1 + MARGIN).min(h));
                    render_band(page, pieces, view, w, bottom - top, top).map(|p| (y0 - top, y1 - y0, p))
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
    });
    let data = pm.data_mut();
    let mut y = 0usize;
    for (skip, rows, p) in pieces.into_iter().flatten() {
        let from = skip as usize * row;
        data[y * row..(y + rows as usize) * row].copy_from_slice(&p.data()[from..from + rows as usize * row]);
        y += rows as usize;
    }
    Some(pm)
}

/// A page as a sheet on the desk: its drop shadow, the white paper, then its objects.
pub fn draw_sheet(pm: &mut Pixmap, page: &Page, view: Affine) {
    draw_paper(pm, page, view);
    draw_page(pm, page, view);
}

fn draw_paper(pm: &mut Pixmap, page: &Page, view: Affine) {
    let r = view.transform_rect_bbox(kurbo::Rect::new(0.0, 0.0, page.width, page.height));
    let fill = |pm: &mut Pixmap, r: kurbo::Rect, c: tiny_skia::Color| {
        if let Some(rect) = tiny_skia::Rect::from_ltrb(r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32) {
            let mut p = Paint::default();
            p.set_color(c);
            pm.fill_rect(rect, &p, Transform::identity(), None);
        }
    };
    // A soft drop shadow: a few widening, fainter layers.
    for (k, a) in [(1.0, 0x50), (2.5, 0x30), (5.0, 0x18)] {
        fill(pm, r.inflate(k, k) + kurbo::Vec2::new(0.0, 2.0 + k), tiny_skia::Color::from_rgba8(0, 0, 0, a));
    }
    fill(pm, r, tiny_skia::Color::WHITE);
}

#[cfg(test)]
mod tests {
    #[test]
    fn overprint_preview_mixes_inks() {
        use curvexa_core::{Color, Document, Fill, Geometry, Shape};
        use kurbo::Affine;
        let mut doc = Document::new(100.0, 100.0);
        let mut cyan = Shape::new(Geometry::Rect { w: 60.0, h: 60.0, radius: 0.0 }, Affine::IDENTITY);
        (cyan.fill, cyan.stroke) = (Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), None);
        let mut yellow = Shape::new(Geometry::Rect { w: 60.0, h: 60.0, radius: 0.0 }, Affine::translate((40.0, 40.0)));
        (yellow.fill, yellow.stroke) = (Fill::Solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), None);
        yellow.overprint_fill = true;
        doc.pages[0].layers[0].shapes.extend([cyan, yellow]);
        let at = |pm: &tiny_skia::Pixmap, x: u32, y: u32| {
            let p = pm.pixel(x, y).unwrap().demultiply();
            [p.red(), p.green(), p.blue()]
        };
        let plain = super::render_page(&doc, 0, 72.0).unwrap();
        let op = super::render_overprint(&doc, 0, Affine::IDENTITY, 100, 100, None, [0; 4]).unwrap();
        // The overlap: yellow knocks out cyan normally, and mixes with it to green overprinted.
        assert_eq!(at(&plain, 50, 50), [255, 255, 0]);
        assert_eq!(at(&op, 50, 50), [0, 255, 0]);
        assert_eq!(at(&op, 10, 10), [0, 255, 255]);
        assert_eq!(at(&op, 90, 90), [255, 255, 0]);
    }

    #[test]
    fn pictures_drawn_small_keep_thin_lines() {
        // Black and white columns, one pixel each: grey from afar, at any size.
        let mut img = tiny_skia::Pixmap::new(401, 300).unwrap();
        for (i, p) in img.pixels_mut().iter_mut().enumerate() {
            let v = if i % 401 % 2 == 0 { 0 } else { 255 };
            *p = tiny_skia::PremultipliedColorU8::from_rgba(v, v, v, 255).unwrap();
        }
        let geometry = curvexa_core::Geometry::Image { w: 80.0, h: 60.0, png: img.encode_png().unwrap().into() };
        let mut doc = curvexa_core::Document::new(80.0, 60.0);
        doc.pages[0].layers[0].shapes.push(curvexa_core::Shape::new(geometry, kurbo::Affine::IDENTITY));
        for dpi in [72.0, 50.0, 23.0] {
            let pm = super::render_page(&doc, 0, dpi).unwrap();
            let (w, h) = (pm.width(), pm.height());
            for p in (2..w - 2).map(|x| pm.pixel(x, h / 2).unwrap()) {
                assert!((110..=145).contains(&p.red()), "{dpi} {p:?}");
            }
        }
    }

    #[test]
    fn large_pictures_come_smaller_right_away() {
        // In every kind of picture: as if made half as large, again and again.
        for parts in [1u8, 2, 3, 4] {
            let (w, h) = (64usize, 48usize);
            let px: Vec<u8> = (0..w * h * parts as usize).map(|i| (i * i / 7 % 251) as u8).collect();
            let mut file = vec![];
            let mut e = png::Encoder::new(&mut file, w as u32, h as u32);
            e.set_color([png::ColorType::Grayscale, png::ColorType::GrayscaleAlpha, png::ColorType::Rgb, png::ColorType::Rgba][parts as usize - 1]);
            e.write_header().unwrap().write_image_data(&px).unwrap();
            let slow = (0..2).fold(tiny_skia::Pixmap::decode_png(&file).unwrap(), |p, _| super::half(&p).unwrap());
            let quick = super::shrunk(&file, 2).unwrap();
            assert_eq!((quick.width(), quick.height()), (16, 12));
            assert!(quick.data().iter().zip(slow.data()).all(|(a, b)| a.abs_diff(*b) <= 2), "{parts}");
            // Sides that do not come out even.
            assert_eq!(super::shrunk(&file, 5).map(|p| (p.width(), p.height())), Some((2, 2)));
        }
    }

    #[test]
    fn sample_renders_shapes() {
        let pm = super::render_page(&curvexa_core::sample(), 0, 72.0).unwrap();
        assert_eq!((pm.width(), pm.height()), (400, 300));
        // Centre of the cyan ellipse.
        let px = pm.pixel(260, 180).unwrap();
        // 80% cyan over white: red = 0.2 * 255.
        assert!((40..=65).contains(&px.red()) && px.green() > 220 && px.blue() > 220, "{px:?}");
        // Gradient rect runs red (left) to magenta (right).
        let (l, r) = (pm.pixel(45, 90).unwrap(), pm.pixel(195, 90).unwrap());
        assert!(l.blue() < 80 && r.blue() > 200, "{l:?} {r:?}");
        // Corner of the page stays white.
        assert_eq!(pm.pixel(1, 1).unwrap().green(), 255);
    }
}

#[cfg(test)]
mod band_tests {
    #[test]
    fn bands_match_one_piece() {
        let doc = curvexa_core::sample();
        let page = curvexa_core::library::composed(&doc, 0);
        let view = kurbo::Affine::translate((40.0, 30.0)) * kurbo::Affine::scale(2.0);
        let (w, h) = (900, 1300);
        let whole = super::render_band(&page, &page.drawn(), view, w, h, 0).unwrap();
        let banded = super::render_banded(&page, &page.drawn(), view, w, h, 5).unwrap();
        assert!(whole.data() == banded.data(), "banded rendering differs");
    }
}

#[cfg(test)]
mod clip_tests {
    use kurbo::Affine;
    use curvexa_core::{Color, Command, Document, Engine, Fill, Geometry, Shape};

    #[test]
    fn powerclip_hides_contents_outside_the_frame() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let mut big = Shape::new(Geometry::Rect { w: 100.0, h: 100.0, radius: 0.0 }, Affine::IDENTITY);
        (big.fill, big.stroke) = (Fill::Solid(Color::BLACK), None);
        let frame = Shape::new(Geometry::Ellipse { rx: 20.0, ry: 20.0 }, Affine::translate((50.0, 50.0)));
        let ids = e.apply(Command::Batch(vec![
            Command::AddShape { page: 0, layer: 0, shape: big },
            Command::AddShape { page: 0, layer: 0, shape: frame },
        ]));
        let ids = ids.unwrap();
        e.apply(Command::PlaceInside { frame: ids[1], contents: vec![ids[0]] }).unwrap();
        let pm = super::render_page(&e.doc, 0, 72.0).unwrap();
        assert_eq!(pm.pixel(50, 50).unwrap().red(), 0, "inside the frame: black");
        assert_eq!(pm.pixel(5, 5).unwrap().red(), 255, "outside the frame: clipped away");
    }

    #[test]
    fn the_seen_part_of_a_shadow_is_as_in_the_whole() {
        use super::shadow_image;
        use curvexa_core::{Geometry, Shadow, Shape};
        use kurbo::Affine;
        for blur in [0.0, 2.0, 5.0, 30.0] {
            let mut s = Shape::new(Geometry::Rect { w: 60.0, h: 40.0, radius: 12.0 }, Affine::rotate(0.3));
            s.shadow = Some(Shadow { dx: 7.0, dy: 9.0, blur, opacity: 1.0, ..Shadow::default() });
            let (whole, at, px) = shadow_image(&s, 8.0, None).unwrap();
            // A window over the shadow's corner, as a zoomed-in screen has.
            let b = s.bbox() + kurbo::Vec2::new(7.0, 9.0);
            let seen = kurbo::Rect::new(b.x1 - 25.0, b.y0 - 3.0, b.x1 + 3.0, b.center().y);
            let (part, from, px2) = shadow_image(&s, 8.0, Some(seen)).unwrap();
            assert_eq!(px, px2);
            let shift = ((from.origin() - at.origin()) * px).round();
            let (mut worst, mut n) = (0, 0);
            for y in ((seen.y0 - from.y0) * px).ceil() as u32..((seen.y1 - from.y0) * px) as u32 {
                for x in ((seen.x0 - from.x0) * px).ceil() as u32..(((seen.x1 - from.x0) * px) as u32).min(part.width()) {
                    let (Some(a), Some(b)) = (part.pixel(x, y), whole.pixel(x + shift.x as u32, y + shift.y as u32)) else { continue };
                    worst = worst.max(a.alpha().abs_diff(b.alpha()));
                    n += 1;
                }
            }
            println!("blur {blur}: {n} pixels, worst {worst}");
            // A hard edge can land one step of its smoothing (64) apart.
            assert!(n > 1000 && worst <= if blur == 0.0 { 64 } else { 3 }, "blur {blur}: {n} pixels, worst {worst}");
        }
    }

    #[test]
    fn drop_shadow_is_offset_and_feathered() {
        use curvexa_core::Shadow;
        let mut doc = Document::new(100.0, 100.0);
        let mut sq = Shape::new(Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, Affine::translate((20.0, 20.0)));
        (sq.fill, sq.stroke) = (Fill::Solid(Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }), None);
        sq.shadow = Some(Shadow { dx: 10.0, dy: 10.0, blur: 4.0, opacity: 1.0, ..Shadow::default() });
        doc.pages[0].layers[0].shapes.push(sq);
        let pm = super::render_page(&doc, 0, 72.0).unwrap();
        let red = |x, y| pm.pixel(x, y).unwrap().red();
        assert_eq!(red(40, 40), 255, "the white square covers its own shadow");
        assert!(red(65, 65) < 30, "solid shadow below-right of the square: {}", red(65, 65));
        assert_eq!(red(15, 15), 255, "nothing above-left");
        // Feathered: the edge at x = 70 fades instead of stepping.
        let (inside, edge, out) = (red(66, 50), red(70, 50), red(74, 50));
        assert!(inside < edge && edge < out && edge > 60 && edge < 200, "{inside} {edge} {out}");
    }

    #[test]
    fn corel_blend_modes() {
        use curvexa_core::{Blend, Geometry, Shape};
        let draw = |blend: Blend, top: Color| {
            let mut doc = Document::new(10.0, 10.0);
            let mut under = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, kurbo::Affine::IDENTITY);
            (under.fill, under.stroke) = (Fill::Solid(Color::Rgb { r: 0.6, g: 0.6, b: 0.6 }), None);
            let mut over = under.clone();
            (over.fill, over.blend) = (Fill::Solid(top), blend);
            doc.pages[0].layers[0].shapes.extend([under, over]);
            let pm = crate::render_page(&doc, 0, 72.0).unwrap();
            pm.pixel(5, 5).unwrap().demultiply().red()
        };
        let half = Color::Rgb { r: 0.5, g: 0.5, b: 0.5 };
        // 0.6 + 0.5 = 1.1 -> 1; 0.6 + 0.5 - 1 = 0.1; 0.6 * 0.5 = 0.3.
        assert!((draw(Blend::Add, half) as i32 - 255).abs() <= 2);
        assert!((draw(Blend::Subtract, half) as i32 - 26).abs() <= 2);
        assert!((draw(Blend::Texturize, half) as i32 - 77).abs() <= 2);
    }

    #[test]
    fn pattern_transparency_follows_the_tile() {
        // A red square seen through a black-and-white two-colour pattern: red only where the tile is white.
        let mut doc = Document::new(40.0, 40.0);
        let mut s = curvexa_core::Shape::new(curvexa_core::Geometry::Rect { w: 40.0, h: 40.0, radius: 0.0 }, kurbo::Affine::IDENTITY);
        (s.fill, s.stroke) = (Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), None);
        let tile = curvexa_core::pattern::Tile::TwoColor { rows: vec!["#.".into(), ".#".into()], fore: Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }, back: Some(Color::BLACK) };
        s.mask = Some(Box::new(Fill::Pattern(Box::new(curvexa_core::pattern::Pattern::new(tile, 20.0, 20.0)))));
        doc.pages[0].layers[0].shapes.push(s);
        let pm = crate::render_page(&doc, 0, 72.0).unwrap();
        let px = |x: u32, y: u32| pm.pixel(x, y).unwrap().demultiply();
        let (a, b) = (px(5, 5), px(15, 5));
        // One cell red, the next white paper (the page background).
        assert!(a.red() > 200 && a.green() < 60, "{a:?}");
        assert!(b.green() > 200, "{b:?}");
    }

    #[test]
    fn fountain_transparency_fades_across() {
        let mut doc = curvexa_core::Document::new(100.0, 20.0);
        let mut s = curvexa_core::Shape::new(curvexa_core::Geometry::Rect { w: 100.0, h: 20.0, radius: 0.0 }, kurbo::Affine::IDENTITY);
        s.fill = curvexa_core::Fill::Solid(curvexa_core::Color::BLACK);
        s.stroke = None;
        s.fade = Some(curvexa_core::Fade { radial: false, angle: 0.0, start: 1.0, end: 0.0 });
        doc.pages[0].layers[0].shapes.push(s);
        let pm = crate::render_page(&doc, 0, 72.0).unwrap();
        let px = |x: u32| pm.pixel(x, 10).unwrap().red();
        assert!(px(2) < 30 && px(97) > 225 && px(50) > 90 && px(50) < 170, "{} {} {}", px(2), px(50), px(97));
    }
}

#[cfg(test)]
mod only_tests {
    use super::*;
    use curvexa_core::{Color, Layer, Shadow, Stroke};

    #[test]
    fn selection_alone_on_a_page_cut_to_it() {
        let sq = |id: u32, x: f64| {
            let mut s = Shape::new(Geometry::Rect { w: 72.0, h: 36.0, radius: 0.0 }, Affine::translate((x, 100.0)));
            s.fill = Fill::Solid(Color::BLACK);
            s.stroke = None;
            s.id = id as _;
            s
        };
        let mut doc = Document::default();
        doc.pages[0].layers[0].shapes = vec![sq(1, 100.0), sq(2, 300.0)];
        doc.master = vec![Layer { shapes: vec![sq(3, -500.0)], ..Layer::new("Desktop") }];
        let one = only(&doc, 0, &[2]).unwrap();
        let p = &one.pages[0];
        assert_eq!((p.width, p.height, one.pages.len(), one.shapes().count()), (72.0, 36.0, 1, 1));
        assert_eq!(p.layers[0].shapes[0].bbox().origin(), kurbo::Point::ZERO);
        // Off the page, on a master layer.
        assert_eq!(only(&doc, 0, &[3]).unwrap().pages[0].width, 72.0);
        assert!(only(&doc, 0, &[]).is_none() && only(&doc, 5, &[1]).is_none());
        // Outlines and shadows count.
        doc.pages[0].layers[0].shapes[0].stroke = Some(Stroke::solid(Color::BLACK, 4.0));
        assert!((only(&doc, 0, &[1]).unwrap().pages[0].width - 76.0).abs() < 0.01);
        doc.pages[0].layers[0].shapes[1].shadow = Some(Shadow { dx: 10.0, dy: 0.0, blur: 0.0, color: Color::BLACK, opacity: 0.5, blend: curvexa_core::Blend::Normal });
        let w = only(&doc, 0, &[2]).unwrap().pages[0].width;
        assert!((82.0..82.5).contains(&w), "{w}");
    }
}
