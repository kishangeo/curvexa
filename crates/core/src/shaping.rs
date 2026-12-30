//! Block shadows, Smart Fill, Copy Effect From, the freehand (lasso) pick and
//! the Free Transform tool's transforms.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{BoolOp, Geometry, Page, Shape, ShapeId, boolean, outline};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape as _, Vec2};

/// Closed outline of `s` in page space, as one non-zero region (holes kept).
fn region(s: &Shape) -> Option<BezPath> {
    let p = outline::closed_only(&s.to_path());
    if p.is_empty() {
        return None;
    }
    if s.even_odd {
        // Even-odd holes stay holes under non-zero rules once untangled.
        let r = crate::untangle_even_odd(&p).ok()?;
        return (!r.is_empty()).then_some(r);
    }
    let r = boolean(&p, &BezPath::new(), BoolOp::Union).ok()?;
    (!r.is_empty()).then_some(r)
}

/// The shape's outline in page space, ready for boolean cutting: an even-odd shape's closed
/// part is untangled into the same area under non-zero filling (holes stay holes), and any
/// open parts follow unchanged. Results cut from it are drawn with `even_odd = false`.
pub fn untangled(s: &Shape) -> BezPath {
    let full = s.to_path();
    if !s.even_odd {
        return full;
    }
    let closed = outline::closed_only(&full);
    let Some(mut out) = (!closed.is_empty()).then(|| region(s)).flatten() else { return full };
    // Open subpaths (lines) keep their place after the untangled area.
    for sub in crate::edit::subpaths(&full) {
        if !sub.elements().iter().any(|e| matches!(e, kurbo::PathEl::ClosePath)) {
            sub.iter().for_each(|e| out.push(e));
        }
    }
    out
}

/// The solid shadow `s` casts when swept `by` (CorelDRAW's Block Shadow): the
/// object, its copy moved `by`, and everything between, as one outline.
pub fn block_shadow(s: &Shape, by: Vec2) -> Option<BezPath> {
    let mut r = region(s)?;
    if r.elements().len() > 200 {
        // A brush stroke has thousands of points, each of which would sweep a piece.
        r = crate::nodes::reduce(&r, 0.05);
    }
    let mut all = BezPath::new();
    let mut add = |p: BezPath| {
        // Every piece counts positively, so overlaps join under non-zero filling.
        let p = if p.area() < 0.0 { p.reverse_subpaths() } else { p };
        p.iter().for_each(|e| all.push(e));
    };
    for sub in crate::edit::subpaths(&r) {
        let mut pts: Vec<Point> = vec![];
        kurbo::flatten(sub.iter(), 0.05, |e| match e {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push(p),
            _ => {}
        });
        pts.dedup_by(|a, b| (*a - *b).hypot() < 1e-9);
        for w in pts.windows(2).chain(std::iter::once(&[*pts.last().unwrap(), pts[0]][..])) {
            let (a, b) = (w[0], w[1]);
            if (b - a).hypot() < 1e-9 {
                continue;
            }
            let mut q = BezPath::new();
            q.move_to(a);
            q.line_to(b);
            q.line_to(b + by);
            q.line_to(a + by);
            q.close_path();
            add(q);
        }
        add(sub.clone());
        add(Affine::translate(by) * sub);
    }
    // Swept in short straight pieces: made curves again.
    let out = crate::fit::curves(boolean(&all, &BezPath::new(), BoolOp::Union).ok()?, 0.05);
    (!out.is_empty()).then_some(out)
}

/// Smart Fill: the area at `p` closed in by the page's objects (inside every closed one containing `p`, outside
/// the others) and by open lines, whose ends may stop a little short of what they meet. None if nothing closes it in.
pub fn smart_fill(page: &Page, p: Point) -> Option<BezPath> {
    let on_page = page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).filter(|s| !s.hidden);
    // The letters of a label in an area are no holes in it, unless the click was on the label.
    let pieces: Vec<Shape> = on_page.flat_map(Shape::leaves).filter(|s| s.shadow.is_none() && (!matches!(s.geometry, Geometry::Text { .. }) || s.bbox().contains(p))).collect();
    // Everything there is, with room round it: an area that reaches its edge is not closed in. A window round the
    // click is tried first, as most areas are small.
    let ends = pieces.iter().map(Shape::bbox).filter(|b| b.is_finite()).reduce(|a, b| a.union(b))?.union(Rect::from_center_size(p, (1.0, 1.0))).inflate(50.0, 50.0);
    [16.0, 4.0, 0.0].into_iter().find_map(|n| {
        let window = if n > 0.0 { Rect::from_center_size(p, ends.size() / n) } else { ends };
        let near: Vec<&Shape> = pieces.iter().filter(|s| s.bbox().overlaps(window)).collect();
        let mut all: Vec<(BezPath, Rect)> = near.iter().filter_map(|s| region(s)).map(|r| { let b = r.bounding_box(); (r, b) }).collect();
        all.push((window.to_path(0.1), window));
        let area = area_at(&all, p, &walls(&near))?;
        let (b, room) = (area.bounding_box(), window.inflate(-1.0, -1.0));
        room.contains_rect(b).then_some(area)
    })
}

/// How far up in `shapes` (one layer) a Smart Fill at `p` goes: above the topmost filled object it lies on, so
/// that lines and labels stay in view.
pub fn smart_fill_place(shapes: &[Shape], p: Point) -> usize {
    let filled = |l: &Shape| !matches!(l.fill, crate::Fill::None) && !matches!(l.geometry, Geometry::Text { .. }) && outline::closed_only(&l.to_path()).contains(p) || matches!(l.geometry, Geometry::Image { .. }) && l.bbox().contains(p);
    shapes.iter().rposition(|s| !s.hidden && s.bbox().contains(p) && s.leaves().iter().any(filled)).map_or(0, |i| i + 1)
}

/// Whether a piece hides what is under it at some place, or fills it: not the lines and words.
fn covers(s: &Shape) -> bool {
    s.shadow.is_none() && (matches!(s.geometry, Geometry::Image { .. }) || !matches!(s.fill, crate::Fill::None) && !matches!(s.geometry, Geometry::Text { .. }))
}

/// A colour laid over a picture (see [`picture_at`]), so that the lines in it shine through.
pub fn is_tint(s: &Shape) -> bool {
    s.blend == crate::Blend::Multiply && matches!((&s.geometry, &s.fill), (Geometry::Path(_), crate::Fill::Solid(_)))
}

/// Smart Fill in a picture: where the picture is that shows at `p`, if one does, and what is drawn there, for
/// finding the lines round `p`. Words and earlier tints are left out.
pub fn picture_at(page: &Page, p: Point) -> Option<(Rect, Vec<Shape>)> {
    let pieces: Vec<Shape> = page.drawn().into_iter().map(|d| d.1).filter(|s| !is_tint(s) && !matches!(s.geometry, Geometry::Text { .. })).collect();
    let top = pieces.iter().rev().filter(|s| covers(s)).find(|s| s.hit(p, 0.0)).filter(|s| matches!(s.geometry, Geometry::Image { .. }))?;
    let seen = top.clip.iter().fold(top.bbox(), |r, (c, _)| r.intersect(c.bounding_box()));
    (seen.width() > 0.0 && seen.height() > 0.0).then_some((seen, pieces))
}

/// How far up in `shapes` (one layer) a tint of `area`, found at `p`, goes: above all it lies on but lines and words.
pub fn tint_place(shapes: &[Shape], p: Point, area: &BezPath) -> usize {
    let b = area.bounding_box();
    let on = |l: &Shape| covers(l) && !is_tint(l) && l.bbox().overlaps(b) && region(l).and_then(|r| boolean(&r, area, BoolOp::Intersect).ok()).is_some_and(|r| r.area().abs() > 0.5);
    let above = shapes.iter().rposition(|s| !s.hidden && s.bbox().overlaps(b) && s.leaves().iter().any(on)).map_or(0, |i| i + 1);
    above.max(smart_fill_place(shapes, p))
}

/// How wide the cuts along open lines are.
const CUT: f64 = 0.04;

/// Thin strips along the open lines of `pieces`, and from line ends to what they almost meet.
fn walls(pieces: &[&Shape]) -> BezPath {
    let outlines: Vec<(BezPath, Rect, f64)> = pieces.iter().map(|s| (s.to_path(), s.bbox(), s.stroke.as_ref().map_or(0.0, |k| k.width * s.transform.determinant().abs().sqrt()))).collect();
    let mut lines = BezPath::new();
    for (i, (path, _, wide)) in outlines.iter().enumerate() {
        for sub in crate::edit::subpaths(path) {
            let (Some(PathEl::MoveTo(a)), Some(last)) = (sub.elements().first().copied(), sub.elements().last()) else { continue };
            let Some(b) = last.end_point().filter(|_| !matches!(last, PathEl::ClosePath) && sub.elements().len() > 1) else { continue };
            sub.iter().for_each(|e| lines.push(e));
            for (end, other) in [(a, b), (b, a)] {
                // The nearest line that the end reaches with its width, or nearly.
                let near = |q: Point, w: f64| Some(((q - end).hypot(), q)).filter(|n| n.0 <= (0.5 * (wide + w)).max(1.0));
                let meets = outlines.iter().enumerate().filter(|(k, o)| *k != i && o.1.inflate(o.2.max(1.0), o.2.max(1.0)).inflate(*wide, *wide).contains(end)).flat_map(|(_, o)| o.0.segments().filter_map(|s| near(kurbo::ParamCurve::eval(&s, kurbo::ParamCurveNearest::nearest(&s, end, 1e-3).t), o.2)));
                if let Some((d, q)) = meets.chain(near(other, *wide)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|n| n.0 > 1e-6) {
                    // A little past it, to be sure.
                    lines.move_to(end);
                    lines.line_to(q + (q - end) * (CUT / d));
                }
            }
        }
    }
    if lines.is_empty() {
        return lines;
    }
    let pen = kurbo::Stroke::new(CUT).with_caps(kurbo::Cap::Square).with_join(kurbo::Join::Miter);
    crate::close_subpaths(&kurbo::stroke(lines.iter(), &pen, &Default::default(), 0.002))
}

/// `p` is inside region `r` (whose bounding box is `b`): the box is checked first, as it is cheap.
fn inside(r: &BezPath, b: &kurbo::Rect, p: Point) -> bool {
    b.contains(p) && r.contains(p)
}

/// The area at `p` bounded by `shapes` (closed regions): inside every one containing
/// `p`, outside the others and not across `walls` (thin strips); the piece `p` is in, with its holes.
fn area_at(shapes: &[(BezPath, kurbo::Rect)], p: Point, walls: &BezPath) -> Option<BezPath> {
    let (within, outside): (Vec<&(BezPath, kurbo::Rect)>, Vec<&(BezPath, kurbo::Rect)>) = shapes.iter().partition(|(r, b)| inside(r, b, p));
    let mut area = within.first()?.0.clone();
    for (r, _) in &within[1..] {
        area = boolean(&area, r, BoolOp::Intersect).ok()?;
    }
    let bb = area.bounding_box();
    // All at once: they run the same way round, so together they cover what each does.
    let others: BezPath = outside.iter().filter(|(_, b)| b.overlaps(bb)).flat_map(|(r, _)| r.iter()).collect();
    if !others.is_empty() {
        area = boolean(&area, &others, BoolOp::Difference).ok()?;
    }
    if !walls.is_empty() {
        area = boolean(&area, walls, BoolOp::Difference).ok()?;
    }
    // Keep only the piece the click was in.
    let piece = crate::edit::subpaths(&area).into_iter().filter(|s| s.area() > 0.0).filter(|s| s.contains(p)).min_by(|a, b| a.area().total_cmp(&b.area()))?;
    let holes: Vec<BezPath> = crate::edit::subpaths(&area).into_iter().filter(|s| s.area() < 0.0 && piece.bounding_box().contains_rect(s.bounding_box())).collect();
    let whole = holes.into_iter().fold(piece, |mut acc, h| {
        h.iter().for_each(|e| acc.push(e));
        acc
    });
    if walls.is_empty() {
        return Some(whole);
    }
    // Out to the middle of the lines again, which also closes the slits of lines that end in it.
    let pen = kurbo::Stroke::new(1.05 * CUT).with_join(kurbo::Join::Miter);
    let edge = crate::close_subpaths(&kurbo::stroke(whole.iter(), &pen, &Default::default(), 0.002));
    let out = crate::fit::curves(boolean(&whole, &edge, BoolOp::Union).ok()?, 0.05);
    (!out.is_empty()).then_some(out)
}

/// The distinct areas `points` fall in, each with its bounding box.
fn areas_along(paths: &[(BezPath, kurbo::Rect)], points: &[Point]) -> Vec<(BezPath, kurbo::Rect)> {
    let mut picked: Vec<(BezPath, kurbo::Rect)> = vec![];
    for &p in points {
        if picked.iter().any(|(a, b)| inside(a, b, p)) {
            continue;
        }
        if let Some(a) = area_at(paths, p, &BezPath::new()) {
            let b = a.bounding_box();
            picked.push((a, b));
        }
    }
    picked
}

/// The Shape Builder's areas under the drag so far (`track`), or under the pointer when
/// hovering (a one-point track), for highlighting before anything changes.
pub fn builder_areas(shapes: &[Shape], track: &[Point]) -> Vec<BezPath> {
    // Cheap boxes first: nothing to find where no object's box holds a point (hovering
    // over empty canvas), and only objects whose boxes reach the ones hit can bound an area.
    let boxes: Vec<kurbo::Rect> = shapes.iter().map(Shape::bbox).collect();
    let hit: Vec<kurbo::Rect> = boxes.iter().copied().filter(|b| track.iter().any(|p| b.contains(*p))).collect();
    let Some(reach) = hit.into_iter().reduce(|a, b| a.union(b)) else { return vec![] };
    let paths: Vec<(BezPath, kurbo::Rect)> = shapes
        .iter()
        .zip(&boxes)
        .filter(|(_, b)| b.overlaps(reach))
        .filter_map(|(s, _)| region(s))
        .map(|r| {
            let b = r.bounding_box();
            (r, b)
        })
        .collect();
    areas_along(&paths, track).into_iter().map(|a| a.0).collect()
}

/// What the Shape Builder does to `shapes` for a drag along `track`.
pub struct Built {
    /// Each changed source shape's new outline (page space), or None where nothing is left.
    pub changed: Vec<(crate::ShapeId, Option<BezPath>)>,
    /// The areas dragged across, merged into one (None when erasing).
    pub merged: Option<BezPath>,
}

/// Shape Builder: the areas into which overlapping `shapes` divide each other that the
/// drag `track` passes through are merged into one new object (cut out of the shapes they
/// came from), or with `erase` simply cut away. None when the track crosses no area.
pub fn shape_builder(shapes: &[Shape], track: &[Point], erase: bool) -> Option<Built> {
    let regions: Vec<(crate::ShapeId, BezPath)> = shapes.iter().filter_map(|s| region(s).map(|r| (s.id, r))).collect();
    let paths: Vec<(BezPath, kurbo::Rect)> = regions.iter().map(|r| (r.1.clone(), r.1.bounding_box())).collect();
    // The track sampled finely enough not to skip a sliver between two points.
    let reach = paths.iter().map(|p| p.1).fold(kurbo::Rect::ZERO, |a, b| if a.area() == 0.0 { b } else { a.union(b) });
    let step = (reach.width().max(reach.height()) / 400.0).max(1e-3);
    let mut samples = vec![];
    for w in track.windows(2) {
        let n = ((w[1] - w[0]).hypot() / step).ceil().max(1.0) as usize;
        samples.extend((0..n).map(|i| w[0].lerp(w[1], i as f64 / n as f64)));
    }
    samples.extend(track.last().copied());
    let picked = areas_along(&paths, &samples);
    let first = picked.first()?.0.clone();
    let merged = picked[1..].iter().try_fold(first, |acc, a| boolean(&acc, &a.0, BoolOp::Union).ok())?;
    let mb = merged.bounding_box();
    let changed = regions
        .iter()
        .zip(&paths)
        .filter(|(_, (_, b))| b.overlaps(mb))
        .map(|(r, _)| r)
        .filter_map(|(id, r)| {
            let left = boolean(r, &merged, BoolOp::Difference).ok()?;
            // Untouched shapes stay as they are.
            if (left.area().abs() - r.area().abs()).abs() < 1e-6 * r.area().abs().max(1.0) {
                return None;
            }
            Some((*id, (left.area().abs() > 1e-9).then_some(left)))
        })
        .collect();
    Some(Built { changed, merged: (!erase).then_some(merged) })
}

/// `target` given the live effect (contour, envelope, distortion, extrusion,
/// perspective), drop shadow and lens of `src`, fitted to its own size
/// (Effects > Copy Effect From). None when `src` has none of these.
pub fn copy_effect(src: &Shape, target: &Shape) -> Option<Shape> {
    let mut base = target.clone();
    base.id = 0;
    let bt = base.to_path().bounding_box();
    let fit = |inner: &Shape| {
        // The source's settings live in its local space; map its base's box onto the target's.
        let bs = inner.to_path().bounding_box();
        let to = Affine::translate(bt.origin().to_vec2()) * Affine::scale_non_uniform(bt.width() / bs.width().max(1e-9), bt.height() / bs.height().max(1e-9)) * Affine::translate(-bs.origin().to_vec2());
        to
    };
    let geometry = match &src.geometry {
        Geometry::Contour { dir, steps, gap, fill, line, opts, .. } => Some(Geometry::Contour { base: Box::new(base.clone()), dir: *dir, steps: *steps, gap: *gap, fill: *fill, line: *line, opts: *opts }),
        Geometry::Envelope { base: b, sides, mapping } => {
            let m = fit(b);
            Some(Geometry::Envelope { base: Box::new(base.clone()), sides: sides.map(|side| side.map(|q| m * q)), mapping: *mapping })
        }
        Geometry::Distort { base: b, distortion, centre } => Some(Geometry::Distort { base: Box::new(base.clone()), distortion: distortion.clone(), centre: fit(b) * *centre }),
        Geometry::Extrude { base: b, kind, vp, depth, faces, rotation, light, bevel } => {
            Some(Geometry::Extrude { base: Box::new(base.clone()), kind: *kind, vp: fit(b) * *vp, depth: *depth, faces: faces.clone(), rotation: *rotation, light: light.clone(), bevel: *bevel })
        }
        Geometry::Perspective { base: b, corners } => {
            let m = fit(b);
            Some(Geometry::Perspective { base: Box::new(base.clone()), corners: corners.map(|q| m * q) })
        }
        _ => None,
    };
    if geometry.is_none() && src.shadow.is_none() && src.lens.is_none() {
        return None;
    }
    let mut out = match geometry {
        Some(g) => {
            let mut w = Shape::new(g, Affine::IDENTITY);
            w.stroke = None;
            w
        }
        None => target.clone(),
    };
    out.id = target.id;
    if src.shadow.is_some() {
        out.shadow = src.shadow.clone();
    }
    if src.lens.is_some() {
        (out.lens, out.lens_opts) = (src.lens, src.lens_opts.clone());
    }
    Some(out)
}

/// Whether `s` carries one of the effects [`copy_effect`] copies as a wrapper.
fn has_effect(s: &Shape) -> bool {
    matches!(s.geometry, Geometry::Contour { .. } | Geometry::Envelope { .. } | Geometry::Distort { .. } | Geometry::Extrude { .. } | Geometry::Perspective { .. })
}

/// The object inside an effect (in page space, with the effect object's id),
/// or the object itself when it has none.
pub fn effect_base(s: &Shape) -> Shape {
    let inner = match &s.geometry {
        Geometry::Contour { base, .. } | Geometry::Envelope { base, .. } | Geometry::Distort { base, .. } | Geometry::Extrude { base, .. } | Geometry::Perspective { base, .. } => base,
        _ => return s.clone(),
    };
    let mut b = inner.as_ref().clone();
    (b.id, b.transform) = (s.id, s.transform * b.transform);
    b
}

/// Brings every Clone Effect copy into line with its source; links whose source or
/// clone is gone, or whose clone had its effect cleared, are dropped.
pub fn update_clones(doc: &mut crate::Document) {
    let links = std::mem::take(&mut doc.effect_clones);
    let mut kept = vec![];
    for (src, dst) in links {
        let (Some(s), Some(d)) = (doc.find(src).cloned(), doc.find(dst).cloned()) else { continue };
        if has_effect(&s) && !has_effect(&d) {
            continue;
        }
        let Some(new) = copy_effect(&s, &effect_base(&d)) else { continue };
        if new != d {
            if let Ok(slot) = doc.find_mut(dst) {
                *slot = new;
            }
        }
        kept.push((src, dst));
    }
    doc.effect_clones = kept;
}

/// Objects on `page` lying wholly inside the freehand outline `track` (the
/// Freehand Pick tool), on visible, unlocked layers.
pub fn lasso(page: &Page, track: &[Point]) -> Vec<ShapeId> {
    if track.len() < 3 {
        return vec![];
    }
    let mut poly = BezPath::new();
    poly.move_to(track[0]);
    track[1..].iter().for_each(|&q| poly.line_to(q));
    poly.close_path();
    let inside = |r: Rect| [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)].iter().all(|&c| poly.winding(c) != 0);
    page.layers.iter().filter(|l| l.visible && !l.locked).flat_map(|l| &l.shapes).filter(|s| inside(s.bbox())).map(|s| s.id).collect()
}

/// What the Free Transform tool does while dragging.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FreeMode {
    #[default]
    Rotate,
    /// Mirror across the line through the anchor and the pointer.
    Mirror,
    Scale,
    Skew,
}

/// Free Transform: the change for a drag from `anchor`, where the first move went
/// along `first` and the pointer now is at `now` (both from the anchor).
pub fn free_transform(mode: FreeMode, anchor: Point, first: Vec2, now: Vec2) -> Affine {
    let about = |m: Affine| Affine::translate(anchor.to_vec2()) * m * Affine::translate(-anchor.to_vec2());
    match mode {
        FreeMode::Rotate => Affine::rotate_about(now.atan2() - first.atan2(), anchor),
        FreeMode::Mirror => {
            let a = 2.0 * now.atan2();
            about(Affine::new([a.cos(), a.sin(), a.sin(), -a.cos(), 0.0, 0.0]))
        }
        FreeMode::Scale => about(Affine::scale(now.hypot() / first.hypot().max(1e-9))),
        FreeMode::Skew => {
            // Shear along the dominant direction of the first move.
            if first.x.abs() >= first.y.abs() {
                about(Affine::new([1.0, (now.y - first.y) / first.x, 0.0, 1.0, 0.0, 0.0]))
            } else {
                about(Affine::new([1.0, 0.0, (now.x - first.x) / first.y, 1.0, 0.0, 0.0]))
            }
        }
    }
}

/// Keeps every clone's shape and look the same as its master's (its own place
/// on the page, visibility and lock stay its own); links to deleted objects go.
pub fn update_object_clones(doc: &mut crate::Document) {
    let links = std::mem::take(&mut doc.clones);
    let mut kept = vec![];
    for (m, c) in links {
        let (Some(master), Some(clone)) = (doc.find(m).cloned(), doc.find(c).cloned()) else { continue };
        let want = Shape { id: c, transform: clone.transform, hidden: clone.hidden, locked: clone.locked, ..master };
        if want != clone {
            if let Ok(slot) = doc.find_mut(c) {
                *slot = want;
            }
        }
        kept.push((m, c));
    }
    doc.clones = kept;
}

/// The page's top-level objects in drawing order (back first), with layer and index.
pub fn stacking(page: &Page) -> Vec<(usize, usize, ShapeId)> {
    page.layers.iter().enumerate().flat_map(|(li, l)| l.shapes.iter().enumerate().map(move |(i, s)| (li, i, s.id))).collect()
}

/// Simplify: each object loses the parts hidden by the objects in front of it.
/// `shapes` back to front; returns the new outlines (None = nothing left).
pub fn simplify(shapes: &[Shape]) -> Result<Vec<Option<BezPath>>, String> {
    let mut out = vec![];
    for (k, s) in shapes.iter().enumerate() {
        let Some(mut mine) = region(s) else {
            out.push(Some(s.to_path()));
            continue;
        };
        for front in &shapes[k + 1..] {
            if let Some(f) = region(front).filter(|f| f.bounding_box().overlaps(mine.bounding_box())) {
                mine = boolean(&mine, &f, BoolOp::Difference)?;
            }
        }
        out.push((!mine.is_empty()).then_some(mine));
    }
    Ok(out)
}

/// The outline of `keep` with every other object's area cut away (Front Minus
/// Back keeps the front one, Back Minus Front the back one).
pub fn minus(keep: &Shape, others: &[Shape]) -> Result<BezPath, String> {
    let mut mine = region(keep).ok_or("that object has no area")?;
    for o in others {
        if let Some(r) = region(o) {
            mine = boolean(&mine, &r, BoolOp::Difference)?;
        }
    }
    Ok(mine)
}

/// Boundary: one outline round all of `shapes`.
pub fn boundary(shapes: &[Shape]) -> Result<BezPath, String> {
    let mut acc = BezPath::new();
    for s in shapes {
        if let Some(r) = region(s) {
            acc = if acc.is_empty() { r } else { boolean(&acc, &r, BoolOp::Union)? };
        }
    }
    if acc.is_empty() {
        return Err("nothing with an area to go round".into());
    }
    Ok(acc)
}

/// Fit Objects to Path: where each of `objects` goes along `path`, evenly
/// spaced (ends included on an open path), turned to follow it when `rotate`.
pub fn fit_to_path(path: &BezPath, objects: &[Shape], rotate: bool) -> Vec<Affine> {
    use kurbo::{ParamCurve, ParamCurveArclen, ParamCurveDeriv};
    let segs: Vec<kurbo::PathSeg> = path.segments().collect();
    let lens: Vec<f64> = segs.iter().map(|s| s.arclen(1e-3)).collect();
    let total: f64 = lens.iter().sum();
    let n = objects.len();
    if n == 0 || total <= 0.0 {
        return vec![Affine::IDENTITY; n];
    }
    let closed = matches!(path.elements().last(), Some(PathEl::ClosePath));
    let step = if closed || n == 1 { total / n as f64 } else { total / (n - 1) as f64 };
    objects
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut d = (i as f64 * step).min(total);
            let mut k = 0;
            while k + 1 < segs.len() && d > lens[k] {
                d -= lens[k];
                k += 1;
            }
            let t = segs[k].inv_arclen(d, 1e-4);
            let at = segs[k].eval(t);
            let tan = match segs[k] {
                kurbo::PathSeg::Line(l) => l.p1 - l.p0,
                kurbo::PathSeg::Quad(q) => q.deriv().eval(t).to_vec2(),
                kurbo::PathSeg::Cubic(c) => c.deriv().eval(t).to_vec2(),
            };
            let c = o.bbox().center();
            let turn = if rotate { Affine::rotate(tan.atan2()) } else { Affine::IDENTITY };
            Affine::translate(at.to_vec2()) * turn * Affine::translate(-c.to_vec2())
        })
        .collect()
}
/// Linked text frames: each chain's first frame holds the text; every frame shows
/// the lines that fit its height (`Para::frame_height`, else ten lines) and the
/// following frame takes the rest.
// Limitation: following frames hold a copy of the overflow, re-made on every change; edit in the first frame.
pub fn update_text_links(doc: &mut crate::Document) {
    use crate::text;
    if doc.text_links.is_empty() {
        return;
    }
    let frame = |doc: &crate::Document, id: ShapeId| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Text { wrap: Some(_), .. }));
    let links: Vec<(ShapeId, ShapeId)> = doc.text_links.iter().copied().filter(|&(a, b)| frame(doc, a) && frame(doc, b)).collect();
    doc.text_links = links.clone();
    let heads: Vec<ShapeId> = links.iter().map(|l| l.0).filter(|a| !links.iter().any(|l| l.1 == *a)).collect();
    for head in heads {
        let Some(Geometry::Text { text, spans, .. }) = doc.find(head).map(|s| &s.geometry) else { continue };
        let mut rest = text::runs(text, spans);
        let (mut cur, mut seen) = (head, vec![head]);
        // Whether the frame starts inside a paragraph, and how many numbered ones came before it.
        let (mut continued, mut number) = (false, None::<u32>);
        loop {
            let next = links.iter().find(|l| l.0 == cur).map(|l| l.1).filter(|n| !seen.contains(n));
            let Ok(s) = doc.find_mut(cur) else { break };
            let Geometry::Text { text: t, spans: sp, font, size, wrap: Some(w), para, align } = &mut s.geometry else { break };
            if cur != head {
                let plain = text::plain(&rest);
                let styled = if rest.iter().all(text::is_unstyled) { vec![] } else { rest.clone() };
                if *t != plain || *sp != styled {
                    (*t, *sp) = (plain, styled);
                }
                para.continued = continued;
                if let (Some(l), Some(n)) = (&mut para.list, number) {
                    l.start = n;
                }
            }
            let Some(n) = next else {
                para.max_lines = 0;
                break;
            };
            let lh = para.line_height(*size);
            let height = if para.frame_height > 0.0 { para.frame_height } else { 10.0 * lh };
            let wrapped = text::wrap_aligned(&rest, font, *size, *w, para, *align);
            let carets = text::carets_para(&wrapped, font, *size, lh, text::Align::Left, &text::Para { frame_width: *w, ..para.clone() });
            let framed = text::Para { frame_width: *w, frame_height: height, ..para.clone() }.with_steps(&wrapped, *size);
            let cap = framed.lines_that_fit(carets.last().map_or(1, |c| c.1 + 1), lh, *size);
            let total = text::char_count(&rest);
            let cut = carets.iter().position(|c| c.1 >= cap).unwrap_or(total).min(total);
            para.max_lines = cap;
            let shown = text::slice(&rest, 0..cut);
            number = para.list.as_ref().map(|l| l.start.saturating_add(text::listed(&shown, para) as u32));
            let shown = text::plain(&shown);
            continued = !shown.is_empty() && !shown.ends_with('\n');
            rest = text::slice(&rest, cut..total);
            seen.push(n);
            cur = n;
        }
    }
}

/// Fitted text takes its path's outline (in the text's own space); a link whose path is gone straightens the text.
pub fn update_text_paths(doc: &mut crate::Document) {
    if doc.text_paths.is_empty() {
        return;
    }
    let links = doc.text_paths.clone();
    for (text, path) in links {
        let outline = doc.find(path).map(Shape::to_path);
        let Ok(s) = doc.find_mut(text) else {
            doc.text_paths.retain(|l| l.0 != text);
            continue;
        };
        let inv = s.transform.inverse();
        let Geometry::Text { para, .. } = &mut s.geometry else { continue };
        match outline {
            Some(o) => {
                let local = inv * o;
                if let Some(f) = para.on_path.as_mut().filter(|f| f.path != local) {
                    f.path = local;
                }
            }
            None => {
                para.on_path = None;
                doc.text_paths.retain(|l| l.0 != text);
            }
        }
    }
}

/// Paragraph text on the same page as objects in the wrap list: each such
/// object's box (plus its gap), in the text's own space, kept clear of its lines.
pub fn update_text_wrap(doc: &mut crate::Document) {
    let wraps = doc.text_wraps.clone();
    let had = doc.pages.iter().flat_map(|p| &p.layers).flat_map(|l| &l.shapes).any(|s| matches!(&s.geometry, Geometry::Text { para, .. } if !para.wrap_around.is_empty()));
    if wraps.is_empty() && !had {
        return;
    }
    for page in &mut doc.pages {
        let boxes: Vec<(ShapeId, kurbo::Rect)> = page.layers.iter().flat_map(|l| &l.shapes).filter(|s| !s.hidden).filter_map(|s| wraps.iter().find(|w| w.0 == s.id).map(|w| (s.id, s.bbox().inflate(w.1, w.1)))).collect();
        for s in page.layers.iter_mut().flat_map(|l| &mut l.shapes) {
            let inv = s.transform.inverse();
            let id = s.id;
            let Geometry::Text { wrap: Some(w), para, align, .. } = &mut s.geometry else { continue };
            // From the text's origin to the frame's left edge.
            let left = align.origin(*w);
            let want: Vec<[f64; 4]> = boxes.iter().filter(|b| b.0 != id).map(|b| {
                let r = (inv * b.1.to_path(0.1)).bounding_box();
                [r.x0 + left, r.y0, r.x1 + left, r.y1]
            }).collect();
            if para.wrap_around != want {
                para.wrap_around = want;
            }
        }
    }
}
/// How PowerClip contents are fitted to their frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipFit {
    /// Middle on middle, size kept.
    Center,
    /// As large as fits inside the frame, proportions kept.
    Fit,
    /// As small as covers the frame, proportions kept.
    Fill,
    /// Exactly the frame's box.
    Stretch,
}

/// A PowerClip with its contents moved and scaled to its frame by `how`; None for other objects.
pub fn fit_clip(g: &Geometry, how: ClipFit) -> Option<Geometry> {
    let Geometry::Clip { frame, contents } = g else { return None };
    let f = frame.bbox();
    let c = contents.iter().map(Shape::bbox).reduce(|a, b| a.union(b))?;
    if c.width() < 1e-9 || c.height() < 1e-9 {
        return None;
    }
    let (sx, sy) = (f.width() / c.width(), f.height() / c.height());
    let (sx, sy) = match how {
        ClipFit::Center => (1.0, 1.0),
        ClipFit::Fit => (sx.min(sy), sx.min(sy)),
        ClipFit::Fill => (sx.max(sy), sx.max(sy)),
        ClipFit::Stretch => (sx, sy),
    };
    let m = Affine::translate(f.center().to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-c.center().to_vec2());
    let contents = contents.iter().map(|s| Shape { transform: m * s.transform, ..s.clone() }).collect();
    Some(Geometry::Clip { frame: frame.clone(), contents })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, Fill, Layer};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Shape {
        let mut s = Shape::new(Geometry::Rect { w, h, radius: 0.0 }, Affine::translate((x, y)));
        s.fill = Fill::Solid(Color::BLACK);
        s
    }

    fn page(shapes: Vec<Shape>) -> Page {
        let mut l = Layer::new("L");
        l.shapes = shapes.into_iter().enumerate().map(|(i, mut s)| {
            s.id = i as u64 + 1;
            s
        }).collect();
        Page { width: 500.0, height: 500.0, layers: vec![l], guides: vec![], name: String::new() }
    }

    #[test]
    fn block_shadow_sweeps_the_shape() {
        let sh = block_shadow(&rect(0.0, 0.0, 10.0, 10.0), Vec2::new(20.0, 20.0)).unwrap();
        // A hexagon: the square plus what its sides sweep (s² + s·|dx| + s·|dy|).
        let area = sh.area().abs();
        assert!((area - 500.0).abs() < 1.0, "{area}");
        assert!(sh.contains(Point::new(15.0, 15.0)) && sh.contains(Point::new(25.0, 25.0)) && !sh.contains(Point::new(25.0, 2.0)));
        // A round object's is two half circles and two straight sides, of few nodes.
        let round = Shape::new(crate::Geometry::Ellipse { rx: 50.0, ry: 50.0 }, Affine::IDENTITY);
        let sh = block_shadow(&round, Vec2::new(60.0, 80.0)).unwrap();
        let exact = std::f64::consts::PI * 2500.0 + 100.0 * 100.0;
        assert!((sh.area().abs() - exact).abs() < exact * 0.001 && sh.elements().len() < 24, "{} {exact}, {} elements", sh.area(), sh.elements().len());
    }

    #[test]
    fn smart_fill_takes_the_enclosed_area() {
        // Two overlapping squares: clicking the overlap gives just the overlap.
        let pg = page(vec![rect(0.0, 0.0, 20.0, 20.0), rect(10.0, 10.0, 20.0, 20.0)]);
        let a = smart_fill(&pg, Point::new(15.0, 15.0)).unwrap();
        assert!((a.area().abs() - 100.0).abs() < 1e-6, "{}", a.area());
        let b = smart_fill(&pg, Point::new(5.0, 5.0)).unwrap();
        assert!((b.area().abs() - 300.0).abs() < 1e-6, "the L-shaped rest: {}", b.area());
        assert!(smart_fill(&pg, Point::new(100.0, 100.0)).is_none());
        // A frame: clicking its ring leaves out the hole object inside.
        let ring = page(vec![rect(0.0, 0.0, 100.0, 100.0), rect(40.0, 40.0, 20.0, 20.0)]);
        let r = smart_fill(&ring, Point::new(10.0, 10.0)).unwrap();
        assert!((r.area().abs() - 9600.0).abs() < 1e-3 && !r.contains(Point::new(50.0, 50.0)));
    }

    /// Open lines close areas in too, as in a phase diagram: lines that cross, that stop short of what they meet,
    /// and that end in the middle.
    #[test]
    fn smart_fill_between_open_lines() {
        let line = |d: &str| {
            let mut s = Shape::new(Geometry::Path(BezPath::from_svg(d).unwrap()), Affine::IDENTITY);
            (s.fill, s.stroke) = (crate::Fill::None, Some(crate::Stroke::solid(Color::BLACK, 1.0)));
            s
        };
        // How far down the curve is at `x`.
        let curve = kurbo::CubicBez::new((-5.0, 60.0), (100.0, 60.0), (200.0, 120.0), (305.0, 100.0));
        let y = |x: f64| {
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..40 {
                let m = (lo + hi) / 2.0;
                if kurbo::ParamCurve::eval(&curve, m).x < x { lo = m } else { hi = m }
            }
            kurbo::ParamCurve::eval(&curve, lo).y
        };
        // Two axes, a curve across, a line stopping 0.6 short of it, one that ends inside, and a point.
        let mut shapes = vec![line("M0 0V200H300"), line("M-5 60C100 60 200 120 305 100"), line("M300 90V210"), line(&format!("M150 200V{}", y(150.0) + 0.6)), line("M40 200V150"), rect(100.0, 150.0, 10.0, 10.0)];
        let label = Geometry::Text { text: "Olivine".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() };
        shapes.push(Shape::new(label, Affine::translate((60.0, 130.0))));
        let pg = page(shapes);
        let left = smart_fill(&pg, Point::new(20.0, 120.0)).unwrap();
        let b = left.bounding_box();
        assert!((b.x0 - 0.0).abs() < 0.1 && (b.x1 - 150.0).abs() < 0.2 && (b.y1 - 200.0).abs() < 0.1, "{b:?}");
        assert!(left.contains(Point::new(145.0, 195.0)) && left.contains(Point::new(41.0, 199.0)) && !left.contains(Point::new(155.0, 150.0)) && !left.contains(Point::new(105.0, 155.0)));
        // The curve's area under it, less the point; few nodes, the line that ends inside leaves none.
        let under = (0..15000).map(|i| (200.0 - y((i as f64 + 0.5) / 100.0)) / 100.0).sum::<f64>() - 100.0;
        assert!((left.area().abs() - under).abs() < 10.0, "{} {under}", left.area());
        assert!(left.elements().len() < 24, "{} {}", left.elements().len(), left.to_svg());
        assert!(smart_fill(&pg, Point::new(200.0, 150.0)).is_some());
        assert!(smart_fill(&pg, Point::new(100.0, 20.0)).is_none(), "open at the top");
        // Over what it lies on, under the lines.
        assert_eq!(smart_fill_place(&[rect(0.0, 0.0, 300.0, 200.0), line("M0 0H300")], Point::new(20.0, 120.0)), 1);
    }

    /// A tint goes over the picture and the patches on it that its area takes in, under lines and other patches.
    #[test]
    fn tints_go_over_pictures() {
        let picture = Shape::new(Geometry::Image { w: 100.0, h: 100.0, png: vec![].into() }, Affine::IDENTITY);
        let mut line = rect(0.0, 0.0, 100.0, 100.0);
        (line.fill, line.stroke) = (Fill::None, Some(crate::Stroke::solid(Color::BLACK, 1.0)));
        let pg = page(vec![picture, rect(40.0, 40.0, 10.0, 10.0), line, rect(80.0, 80.0, 10.0, 10.0)]);
        let (seen, _) = picture_at(&pg, Point::new(20.0, 20.0)).unwrap();
        assert_eq!(seen, Rect::new(0.0, 0.0, 100.0, 100.0));
        assert!(picture_at(&pg, Point::new(45.0, 45.0)).is_none(), "on the patch");
        let area = |x: f64| Rect::new(10.0, 10.0, x, x).to_path(0.1);
        assert_eq!([30.0, 60.0, 95.0].map(|x| tint_place(&pg.layers[0].shapes, Point::new(20.0, 20.0), &area(x))), [1, 2, 4]);
    }

    #[test]
    fn effects_copy_to_other_objects() {
        let mut src = rect(0.0, 0.0, 10.0, 10.0);
        src.geometry = Geometry::Distort { base: Box::new(rect(0.0, 0.0, 10.0, 10.0)), distortion: crate::distort::Distortion::Twister { angle: 90.0 }, centre: Point::new(5.0, 5.0) };
        src.transform = Affine::IDENTITY;
        src.shadow = Some(Default::default());
        let target = rect(100.0, 100.0, 40.0, 20.0);
        let out = copy_effect(&src, &target).unwrap();
        let Geometry::Distort { centre, base, .. } = &out.geometry else { panic!() };
        assert_eq!(*centre, Point::new(120.0, 110.0), "the centre lands in the same place on the target");
        assert_eq!(base.bbox(), target.bbox());
        assert!(out.shadow.is_some());
        assert!(copy_effect(&rect(0.0, 0.0, 1.0, 1.0), &target).is_none());
    }

    #[test]
    fn cloned_effects_follow_their_source() {
        use crate::{Command, Document, Engine, contour::Direction};
        let mut e = Engine::new(Document::new(500.0, 500.0));
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(0.0, 0.0, 50.0, 50.0) }).unwrap()[0];
        let b = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(200.0, 200.0, 50.0, 50.0) }).unwrap()[0];
        e.apply(Command::MakeContour { id: a, dir: Direction::Outside, steps: 2, gap: 5.0, fill: None, line: None }).unwrap();
        e.apply(Command::CloneEffect { source: a, ids: vec![b] }).unwrap();
        let steps = |e: &Engine, id| match &e.doc.find(id).unwrap().geometry {
            Geometry::Contour { steps, .. } => *steps,
            _ => 0,
        };
        assert_eq!(steps(&e, b), 2);
        // Changing the source's contour changes the clone's.
        let Geometry::Contour { base, dir, gap, fill, line, opts, .. } = e.doc.find(a).unwrap().geometry.clone() else { panic!() };
        e.apply(Command::SetGeometry { id: a, geometry: Geometry::Contour { base, dir, steps: 6, gap, fill, line, opts } }).unwrap();
        assert_eq!(steps(&e, b), 6);
        // Moving the clone keeps its effect, in its new place.
        e.apply(Command::Transform { id: b, by: Affine::translate((10.0, 0.0)) }).unwrap();
        assert!((effect_base(e.doc.find(b).unwrap()).bbox().x0 - 210.0).abs() < 1e-6);
        assert_eq!(steps(&e, b), 6);
        // The clone losing its effect ends the link; the source keeps going alone.
        e.apply(Command::SetShape { id: b, shape: Shape { id: b, ..rect(200.0, 200.0, 50.0, 50.0) } }).unwrap();
        assert!(e.doc.effect_clones.is_empty());
        assert_eq!(steps(&e, b), 0);
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
    }

    #[test]
    fn simplify_minus_boundary_and_fit() {
        let (a, b) = (rect(0.0, 0.0, 20.0, 20.0), rect(10.0, 10.0, 20.0, 20.0));
        let s = simplify(&[a.clone(), b.clone()]).unwrap();
        assert!((s[0].as_ref().unwrap().area().abs() - 300.0).abs() < 1e-6 && (s[1].as_ref().unwrap().area().abs() - 400.0).abs() < 1e-6);
        assert!((minus(&b, &[a.clone()]).unwrap().area().abs() - 300.0).abs() < 1e-6);
        assert!((boundary(&[a.clone(), b.clone()]).unwrap().area().abs() - 700.0).abs() < 1e-6);
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));
        let objs = vec![rect(0.0, 0.0, 4.0, 4.0); 3];
        let places = fit_to_path(&line, &objs, true);
        let centres: Vec<Point> = places.iter().zip(&objs).map(|(m, o)| *m * o.bbox().center()).collect();
        assert_eq!(centres, [Point::new(0.0, 0.0), Point::new(50.0, 0.0), Point::new(100.0, 0.0)]);
    }

    #[test]
    fn hidden_locked_restack_and_clones() {
        use crate::{Color, Command, Document, Engine, Fill};
        let mut e = Engine::new(Document::new(500.0, 500.0));
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(0.0, 0.0, 50.0, 50.0) }).unwrap()[0];
        let b = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(100.0, 0.0, 50.0, 50.0) }).unwrap()[0];
        e.apply(Command::Restack { id: b, page: 0, layer: 0, index: 0 }).unwrap();
        assert_eq!(stacking(&e.doc.pages[0]).iter().map(|x| x.2).collect::<Vec<_>>(), [b, a]);
        e.apply(Command::SetHidden { id: a, hidden: true }).unwrap();
        assert!(e.doc.pages[0].drawn().iter().all(|(_, s)| s.id != a));
        assert!(e.doc.pages[0].hit(Point::new(25.0, 25.0), 0.0).is_none());
        e.apply(Command::SetHidden { id: a, hidden: false }).unwrap();
        e.apply(Command::SetLocked { id: a, locked: true }).unwrap();
        assert!(e.doc.pages[0].hit(Point::new(25.0, 25.0), 0.0).is_none(), "locked: not picked");
        assert!(e.doc.pages[0].drawn().iter().any(|(_, s)| s.id == a), "but drawn");
        // A clone follows its master's fill, keeping its own place.
        let c = e.apply(Command::CloneObject { id: b, by: Affine::translate((0.0, 200.0)) }).unwrap()[0];
        e.apply(Command::SetFill { id: b, fill: Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)) }).unwrap();
        let cl = e.doc.find(c).unwrap();
        assert_eq!(cl.fill, Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        assert_eq!(cl.bbox().y0, 200.0);
        e.apply(Command::BreakClone { id: c }).unwrap();
        e.apply(Command::SetFill { id: b, fill: Fill::None }).unwrap();
        assert!(matches!(e.doc.find(c).unwrap().fill, Fill::Solid(_)), "link broken");
    }

    #[test]
    fn lasso_and_free_transforms() {
        let pg = page(vec![rect(10.0, 10.0, 10.0, 10.0), rect(100.0, 100.0, 10.0, 10.0)]);
        let track = [Point::new(0.0, 0.0), Point::new(50.0, 0.0), Point::new(50.0, 50.0), Point::new(0.0, 50.0)];
        assert_eq!(lasso(&pg, &track), vec![1]);
        let a = Point::new(10.0, 10.0);
        let r = free_transform(FreeMode::Rotate, a, Vec2::new(10.0, 0.0), Vec2::new(0.0, 10.0));
        assert!(((r * Point::new(20.0, 10.0)) - Point::new(10.0, 20.0)).hypot() < 1e-9);
        let s = free_transform(FreeMode::Scale, a, Vec2::new(10.0, 0.0), Vec2::new(20.0, 0.0));
        assert!(((s * Point::new(20.0, 10.0)) - Point::new(30.0, 10.0)).hypot() < 1e-9);
        let m = free_transform(FreeMode::Mirror, a, Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0));
        assert!(((m * Point::new(15.0, 20.0)) - Point::new(15.0, 0.0)).hypot() < 1e-9, "mirrored across the horizontal line");
        let k = free_transform(FreeMode::Skew, a, Vec2::new(10.0, 0.0), Vec2::new(10.0, 5.0));
        assert!(((k * Point::new(20.0, 10.0)) - Point::new(20.0, 15.0)).hypot() < 1e-9);
    }

    #[test]
    fn paragraph_text_wraps_round_an_object() {
        let mut e = crate::Engine::new(crate::Document::default());
        let words = "word ".repeat(60);
        let mut t = Shape::new(Geometry::Text { text: words, font: "Arial".into(), size: 12.0, spans: vec![], align: crate::text::Align::Left, wrap: Some(200.0), para: Default::default() }, Affine::translate((100.0, 100.0)));
        t.stroke = None;
        let text = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: t }).unwrap()[0];
        // A 60 pt square at the text's top left.
        let sq = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 60.0, h: 60.0, radius: 0.0 }, Affine::translate((100.0, 85.0))) }).unwrap()[0];
        let first_x = |e: &crate::Engine| {
            let (runs, font, size, align, para) = e.doc.find(text).unwrap().geometry.text_runs().unwrap();
            let c = crate::text::carets_para(&runs, font, size, para.line_height(size), align, &para);
            (c[0].0, c.last().unwrap().1)
        };
        let (x0, lines0) = first_x(&e);
        assert!(x0.abs() < 1e-9);
        e.apply(crate::Command::SetTextWrap { id: sq, gap: Some(5.0) }).unwrap();
        let (x1, lines1) = first_x(&e);
        assert!((x1 - 65.0).abs() < 1e-6, "first line starts past the square and its gap: {x1}");
        assert!(lines1 > lines0, "shorter lines, so more of them");
        // Moving the square away frees the text again.
        e.apply(crate::Command::Transform { id: sq, by: Affine::translate((0.0, 500.0)) }).unwrap();
        assert!(first_x(&e).0.abs() < 1e-9);
    }

    #[test]
    fn text_follows_its_path() {
        let mut e = crate::Engine::new(crate::Document::default());
        let t = Shape::new(Geometry::Text { text: "FOLLOW THE LINE".into(), font: "Arial".into(), size: 20.0, spans: vec![], align: crate::text::Align::Left, wrap: None, para: Default::default() }, Affine::translate((50.0, 50.0)));
        let text = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: t }).unwrap()[0];
        let mut line = BezPath::new();
        line.move_to((100.0, 100.0));
        line.line_to((100.0, 600.0));
        let path = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Path(line), Affine::IDENTITY) }).unwrap()[0];
        e.apply(crate::Command::FitTextToPath { text, path: Some(path), offset: 0.0 }).unwrap();
        let b = e.doc.find(text).unwrap().bbox();
        assert!(b.height() > 3.0 * b.width(), "runs down the line: {b:?}");
        assert!(b.x0 > 75.0 && b.x1 < 125.0 && b.y0 > 95.0, "{b:?}");
        e.apply(crate::Command::Transform { id: path, by: Affine::translate((200.0, 0.0)) }).unwrap();
        assert!((e.doc.find(text).unwrap().bbox().x0 - (b.x0 + 200.0)).abs() < 1e-6, "follows the path");
        e.apply(crate::Command::FitTextToPath { text, path: None, offset: 0.0 }).unwrap();
        let s = e.doc.find(text).unwrap().bbox();
        assert!(s.width() > 3.0 * s.height(), "straight again: {s:?}");
    }

    #[test]
    fn text_flows_through_linked_frames() {
        let mut e = crate::Engine::new(crate::Document::default());
        let frame = |text: &str, x: f64| {
            let mut s = Shape::new(Geometry::Text { text: text.into(), font: "Arial".into(), size: 10.0, spans: vec![], align: crate::text::Align::Left, wrap: Some(100.0), para: crate::text::Para { frame_height: 36.0, ..Default::default() } }, Affine::translate((x, 50.0)));
            s.stroke = None;
            s
        };
        let words: String = (0..80).map(|i| format!("w{i} ")).collect();
        let a = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: frame(words.trim_end(), 50.0) }).unwrap()[0];
        let b = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: frame("", 200.0) }).unwrap()[0];
        let c = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: frame("", 350.0) }).unwrap()[0];
        let full_h = e.doc.find(a).unwrap().bbox().height();
        e.apply(crate::Command::LinkTextFrames { from: a, to: Some(b) }).unwrap();
        e.apply(crate::Command::LinkTextFrames { from: b, to: Some(c) }).unwrap();
        let text_of = |e: &crate::Engine, id| match &e.doc.find(id).unwrap().geometry { Geometry::Text { text, .. } => text.clone(), _ => unreachable!() };
        // Three lines per frame (36 pt at 12 pt a line).
        assert!(e.doc.find(a).unwrap().bbox().height() < full_h / 2.0, "the first frame shows only what fits");
        let (tb, tc) = (text_of(&e, b), text_of(&e, c));
        assert!(tb.starts_with('w') && tb.len() < words.len() && tc.len() < tb.len(), "b: {tb:?} c: {tc:?}");
        assert!(tc.ends_with("w79"), "the rest ends up in the last frame");
        // An object across the first frame's middle line leaves two lines there; the rest moves on, no word lost.
        let hole = e.apply(crate::Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 120.0, h: 4.0, radius: 0.0 }, Affine::translate((40.0, 56.0))) }).unwrap()[0];
        e.apply(crate::Command::SetTextWrap { id: hole, gap: Some(0.0) }).unwrap();
        let (runs, .., para) = e.doc.find(a).unwrap().geometry.text_runs().unwrap();
        assert_eq!(para.max_lines, 2);
        let shown: Vec<String> = crate::text::plain(&runs).split(crate::text::SOFT_BREAK).take(2).map(String::from).collect();
        assert_eq!(format!("{} {}", shown.join(" "), text_of(&e, b)), words.trim_end());
        e.apply(crate::Command::SetTextWrap { id: hole, gap: None }).unwrap();
        assert_eq!(text_of(&e, b), tb);
        // A numbered paragraph running into the next frame has its number once, and counting goes on there.
        let mut listed = e.doc.find(a).unwrap().geometry.clone();
        let Geometry::Text { text, para, .. } = &mut listed else { panic!() };
        *text = format!("first\n{words}\nlast");
        para.list = Some(Default::default());
        let mut next = e.doc.find(b).unwrap().geometry.clone();
        let Geometry::Text { para, .. } = &mut next else { panic!() };
        para.list = Some(crate::text::List { numbers: 1, ..Default::default() });
        e.apply(crate::Command::SetGeometry { id: a, geometry: listed }).unwrap();
        e.apply(crate::Command::SetGeometry { id: b, geometry: next }).unwrap();
        let Geometry::Text { para, .. } = &e.doc.find(b).unwrap().geometry else { panic!() };
        assert_eq!((para.continued, para.list.as_ref().unwrap().start), (true, 3));
        // Editing the first frame's text flows on.
        e.apply(crate::Command::SetGeometry { id: a, geometry: Geometry::Text { text: "short".into(), font: "Arial".into(), size: 10.0, spans: vec![], align: crate::text::Align::Left, wrap: Some(100.0), para: crate::text::Para { frame_height: 36.0, ..Default::default() } } }).unwrap();
        assert_eq!((text_of(&e, b), text_of(&e, c)), (String::new(), String::new()));
        // No loops.
        assert!(e.apply(crate::Command::LinkTextFrames { from: c, to: Some(a) }).is_err());
    }

    #[test]
    fn powerclip_contents_fit_their_frame() {
        let frame = Shape::new(Geometry::Rect { w: 100.0, h: 50.0, radius: 0.0 }, Affine::IDENTITY);
        let pic = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((300.0, 300.0)));
        let g = Geometry::Clip { frame: Box::new(frame), contents: vec![pic] };
        let bbox = |g: &Geometry| match g {
            Geometry::Clip { contents, .. } => contents[0].bbox(),
            _ => unreachable!(),
        };
        let b = bbox(&fit_clip(&g, ClipFit::Center).unwrap());
        assert_eq!((b.center().x, b.center().y, b.width()), (50.0, 25.0, 20.0));
        let b = bbox(&fit_clip(&g, ClipFit::Fit).unwrap());
        assert_eq!((b.width(), b.height()), (50.0, 50.0));
        let b = bbox(&fit_clip(&g, ClipFit::Fill).unwrap());
        assert_eq!((b.width(), b.height()), (100.0, 100.0));
        let b = bbox(&fit_clip(&g, ClipFit::Stretch).unwrap());
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (0.0, 0.0, 100.0, 50.0));
    }}

/// Smart Drawing: what a rough stroke (page points) most looks like — a
/// straight line, a triangle, a rectangle (turned if the stroke was), an
/// ellipse — as a clean shape; None if it is none of these (keep the stroke).
/// `tol` is the wobble allowed, in page units.
// Limitation: four-cornered strokes become rectangles only when their corners are near right angles; others stay quadrilaterals.
pub fn recognize(pts: &[Point], tol: f64) -> Option<Shape> {
    if pts.len() < 3 {
        return None;
    }
    let (a, z) = (pts[0], pts[pts.len() - 1]);
    let len: f64 = pts.windows(2).map(|w| (w[1] - w[0]).hypot()).sum();
    if len < tol * 4.0 {
        return None;
    }
    let dist_to_line = |p: Point, s: Point, e: Point| {
        let d = e - s;
        let l = d.hypot();
        if l < 1e-9 { (p - s).hypot() } else { (d.x * (s.y - p.y) - d.y * (s.x - p.x)).abs() / l }
    };
    // Open and nearly straight: a line.
    let closed = (z - a).hypot() < len * 0.15;
    if !closed {
        let dev = pts.iter().map(|&p| dist_to_line(p, a, z)).fold(0.0, f64::max);
        if dev < tol.max((z - a).hypot() * 0.04) && len < (z - a).hypot() * 1.15 {
            let mut p = BezPath::new();
            p.move_to(a);
            p.line_to(z);
            return Some(Shape::new(Geometry::Path(p), Affine::IDENTITY));
        }
        return None;
    }
    // Corners: Ramer-Douglas-Peucker over the loop, split at the point farthest from the start.
    fn rdp(pts: &[Point], eps: f64, out: &mut Vec<Point>) {
        let (s, e) = (pts[0], pts[pts.len() - 1]);
        let d = e - s;
        let l = d.hypot().max(1e-9);
        let (mut i, mut far) = (0, 0.0);
        for (k, p) in pts.iter().enumerate().skip(1).take(pts.len().saturating_sub(2)) {
            let dd = (d.x * (s.y - p.y) - d.y * (s.x - p.x)).abs() / l;
            if dd > far {
                (i, far) = (k, dd);
            }
        }
        if far > eps && i > 0 {
            rdp(&pts[..=i], eps, out);
            out.pop();
            rdp(&pts[i..], eps, out);
        } else {
            out.extend([s, e]);
        }
    }
    let bb = pts.iter().fold(Rect::from_points(a, a), |r, &p| r.union_pt(p));
    let size = bb.width().max(bb.height());
    let far = (0..pts.len()).max_by(|&i, &j| (pts[i] - a).hypot().total_cmp(&(pts[j] - a).hypot())).unwrap();
    let mut corners = vec![];
    rdp(&pts[..=far], size * 0.1, &mut corners);
    corners.pop();
    let mut back = vec![];
    let tail: Vec<Point> = pts[far..].iter().copied().chain([a]).collect();
    rdp(&tail, size * 0.1, &mut back);
    back.pop();
    corners.extend(back);
    // Drop corners too close together (the stroke's start and end meeting).
    let mut c: Vec<Point> = vec![];
    for p in corners {
        if c.last().is_none_or(|q: &Point| (p - *q).hypot() > size * 0.12) {
            c.push(p);
        }
    }
    if c.len() > 2 && (c[0] - c[c.len() - 1]).hypot() < size * 0.12 {
        c.pop();
    }
    let centre = bb.center();
    let poly = |c: &[Point]| {
        let mut p = BezPath::new();
        p.move_to(c[0]);
        c[1..].iter().for_each(|&q| p.line_to(q));
        p.close_path();
        Shape::new(Geometry::Path(p), Affine::IDENTITY)
    };
    // Ellipse: the points sit near the ellipse in their box.
    let (rx, ry) = (bb.width() / 2.0, bb.height() / 2.0);
    let ell_err = pts.iter().map(|p| (((p.x - centre.x) / rx.max(1e-9)).hypot((p.y - centre.y) / ry.max(1e-9)) - 1.0).abs()).sum::<f64>() / pts.len() as f64;
    if c.len() > 4 || (c.len() < 3) || (ell_err < 0.08 && c.len() != 3 && c.len() != 4) {
        return (ell_err < 0.15).then(|| Shape::new(Geometry::Ellipse { rx, ry }, Affine::translate(centre.to_vec2())));
    }
    if c.len() == 3 {
        return Some(poly(&c));
    }
    // Four corners: a rectangle if the angles are near right, straightened to its own direction.
    let right = (0..4).all(|i| {
        let (p, q, r) = (c[(i + 3) % 4], c[i], c[(i + 1) % 4]);
        let (u, v) = (p - q, r - q);
        (u.dot(v) / (u.hypot() * v.hypot()).max(1e-9)).abs() < 0.3
    });
    if !right {
        return Some(poly(&c));
    }
    let side = c[1] - c[0];
    let mut ang = side.y.atan2(side.x);
    // Nearly level? Make it exactly level.
    let snap = (ang / std::f64::consts::FRAC_PI_2).round() * std::f64::consts::FRAC_PI_2;
    if (ang - snap).abs() < 8f64.to_radians() {
        ang = snap;
    }
    let rot = Affine::rotate(ang);
    let local: Vec<Point> = c.iter().map(|&p| rot.inverse() * p).collect();
    let r = local.iter().fold(Rect::from_points(local[0], local[0]), |r, &p| r.union_pt(p));
    Some(Shape::new(Geometry::Rect { w: r.width(), h: r.height(), radius: 0.0 }, rot * Affine::translate(r.origin().to_vec2())))
}

#[cfg(test)]
mod smart_tests {
    use super::*;

    fn wobble(pts: Vec<Point>) -> Vec<Point> {
        pts.into_iter().enumerate().map(|(i, p)| Point::new(p.x + ((i * 7) % 5) as f64 * 0.3, p.y + ((i * 3) % 4) as f64 * 0.3)).collect()
    }

    fn along(corners: &[Point], n: usize) -> Vec<Point> {
        let mut out = vec![];
        for w in corners.windows(2) {
            for k in 0..n {
                out.push(w[0].lerp(w[1], k as f64 / n as f64));
            }
        }
        out.push(*corners.last().unwrap());
        out
    }

    #[test]
    fn rough_strokes_become_shapes() {
        let line = wobble(along(&[Point::new(0.0, 0.0), Point::new(100.0, 3.0)], 30));
        assert!(matches!(recognize(&line, 2.0).unwrap().geometry, Geometry::Path(ref p) if p.elements().len() == 2));
        let sq = [(0.0, 0.0), (100.0, 1.0), (101.0, 60.0), (1.0, 61.0), (0.0, 0.0)].map(|(x, y)| Point::new(x, y));
        let r = recognize(&wobble(along(&sq, 20)), 2.0).unwrap();
        assert!(matches!(r.geometry, Geometry::Rect { w, h, .. } if (w - 100.0).abs() < 5.0 && (h - 60.0).abs() < 5.0), "{:?}", r.geometry);
        let tri = [(0.0, 0.0), (100.0, 0.0), (50.0, 80.0), (0.0, 0.0)].map(|(x, y)| Point::new(x, y));
        assert!(matches!(recognize(&wobble(along(&tri, 20)), 2.0).unwrap().geometry, Geometry::Path(_)));
        let circle: Vec<Point> = (0..=60).map(|i| { let t = i as f64 / 60.0 * std::f64::consts::TAU; Point::new(50.0 + 40.0 * t.cos(), 50.0 + 25.0 * t.sin()) }).collect();
        let e = recognize(&wobble(circle), 2.0).unwrap();
        assert!(matches!(e.geometry, Geometry::Ellipse { rx, ry } if (rx - 40.0).abs() < 3.0 && (ry - 25.0).abs() < 3.0), "{:?}", e.geometry);
        // A scribble is left alone.
        let zig: Vec<Point> = (0..40).map(|i| Point::new(i as f64 * 5.0, if i % 2 == 0 { 0.0 } else { 30.0 })).collect();
        assert!(recognize(&zig, 2.0).is_none());
    }
}

/// B-Spline tool: a smooth curve guided by `ctrl` (a uniform cubic B-spline,
/// clamped so an open curve starts and ends on its first and last points),
/// as Bézier segments.
pub fn bspline(ctrl: &[Point], closed: bool) -> BezPath {
    let mut p = BezPath::new();
    if ctrl.len() < 2 {
        return p;
    }
    if ctrl.len() == 2 {
        p.move_to(ctrl[0]);
        p.line_to(ctrl[1]);
        return p;
    }
    // The control polygon: closed ones wrap round; open ones repeat their ends so the curve reaches them.
    let pts: Vec<Point> = if closed {
        ctrl.iter().chain(ctrl.iter().take(3)).copied().collect()
    } else {
        let (a, z) = (ctrl[0], ctrl[ctrl.len() - 1]);
        [a, a].iter().chain(ctrl).chain([z, z].iter()).copied().collect()
    };
    for (i, w) in pts.windows(4).enumerate() {
        let [p0, p1, p2, p3] = [w[0].to_vec2(), w[1].to_vec2(), w[2].to_vec2(), w[3].to_vec2()];
        let start = ((p0 + p1 * 4.0 + p2) / 6.0).to_point();
        let c1 = ((p1 * 2.0 + p2) / 3.0).to_point();
        let c2 = ((p1 + p2 * 2.0) / 3.0).to_point();
        let end = ((p1 + p2 * 4.0 + p3) / 6.0).to_point();
        if i == 0 {
            p.move_to(start);
        }
        p.curve_to(c1, c2, end);
    }
    if closed {
        p.close_path();
    }
    p
}

/// A half-plane on one side (`left`) of the line through `a` and `b`, as a
/// polygon far bigger than any drawing.
fn half_plane(a: Point, b: Point, left: bool) -> BezPath {
    let d = (b - a).normalize() * 1e6;
    let n = Vec2::new(-d.y, d.x) * if left { 1.0 } else { -1.0 };
    let mut p = BezPath::new();
    p.move_to(a - d);
    p.line_to(a + d);
    p.line_to(a + d + n);
    p.line_to(a - d + n);
    p.close_path();
    p
}

/// Knife: `path` (page space, closed) cut along the line through `a` and `b`
/// into its two sides; None when the line misses it.
pub fn knife(path: &BezPath, a: Point, b: Point) -> Option<(BezPath, BezPath)> {
    if (b - a).hypot() < 1e-9 {
        return None;
    }
    let l = crate::boolean(path, &half_plane(a, b, true), BoolOp::Intersect).ok()?;
    let r = crate::boolean(path, &half_plane(a, b, false), BoolOp::Intersect).ok()?;
    let area = |p: &BezPath| p.area().abs();
    (area(&l) > 1e-6 && area(&r) > 1e-6).then_some((l, r))
}

/// Crop tool: what of `path` lies inside `r`; None if nothing does.
pub fn crop(path: &BezPath, r: Rect) -> Option<BezPath> {
    let c = crate::boolean(path, &r.to_path(0.1), BoolOp::Intersect).ok()?;
    (c.area().abs() > 1e-9).then_some(c)
}

#[cfg(test)]
mod tool_geometry_tests {
    use super::*;

    #[test]
    fn bspline_knife_and_crop() {
        let pts = [Point::new(0.0, 0.0), Point::new(10.0, 10.0), Point::new(20.0, 0.0), Point::new(30.0, 10.0)];
        let s = bspline(&pts, false);
        let segs: Vec<_> = s.segments().collect();
        assert_eq!(kurbo::ParamCurve::start(&segs[0]), pts[0]);
        assert!((kurbo::ParamCurve::end(&segs[segs.len() - 1]) - pts[3]).hypot() < 1e-9);
        assert!(bspline(&pts, true).elements().iter().any(|e| matches!(e, PathEl::ClosePath)));
        let sq = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
        let (a, b) = knife(&sq, Point::new(5.0, -5.0), Point::new(5.0, 15.0)).unwrap();
        assert!((a.area().abs() - 50.0).abs() < 0.1 && (b.area().abs() - 50.0).abs() < 0.1);
        assert!(knife(&sq, Point::new(20.0, -5.0), Point::new(20.0, 15.0)).is_none());
        assert!((crop(&sq, Rect::new(5.0, 5.0, 20.0, 20.0)).unwrap().area().abs() - 25.0).abs() < 0.1);
        assert!(crop(&sq, Rect::new(50.0, 50.0, 60.0, 60.0)).is_none());
    }
}

/// Knife on open curves: `path` (page space, no closed subpaths) cut where the
/// segment `a`-`b` crosses it, as the pieces between the cuts. None when the
/// line crosses nothing.
pub fn knife_open(path: &BezPath, a: Point, b: Point) -> Option<Vec<BezPath>> {
    use kurbo::{ParamCurve, PathSeg};
    let cut = kurbo::Line::new(a, b);
    let mut pieces: Vec<BezPath> = vec![];
    let mut cur = BezPath::new();
    let mut cuts = 0;
    let push_seg = |cur: &mut BezPath, s: PathSeg| {
        if cur.elements().is_empty() {
            cur.move_to(s.start());
        }
        cur.push(s.as_path_el());
    };
    let mut last_move = None;
    for seg in path.segments() {
        // A new subpath starts where the last one did not end.
        if last_move.is_some_and(|p: Point| (seg.start() - p).hypot() > 1e-9) && !cur.elements().is_empty() {
            pieces.push(std::mem::take(&mut cur));
        }
        let mut ts: Vec<f64> = seg.intersect_line(cut).iter().map(|h| h.segment_t).filter(|t| *t > 1e-6 && *t < 1.0 - 1e-6).collect();
        ts.sort_by(|x, y| x.total_cmp(y));
        let mut from = 0.0;
        for t in ts {
            push_seg(&mut cur, seg.subsegment(from..t));
            pieces.push(std::mem::take(&mut cur));
            from = t;
            cuts += 1;
        }
        push_seg(&mut cur, seg.subsegment(from..1.0));
        last_move = Some(seg.end());
    }
    if !cur.elements().is_empty() {
        pieces.push(cur);
    }
    (cuts > 0).then_some(pieces)
}

#[cfg(test)]
mod knife_open_tests {
    use super::*;

    #[test]
    fn an_open_line_is_cut_where_the_knife_crosses() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        p.curve_to((130.0, 0.0), (130.0, 50.0), (100.0, 50.0));
        let pieces = knife_open(&p, Point::new(50.0, -10.0), Point::new(50.0, 10.0)).unwrap();
        assert_eq!(pieces.len(), 2);
        assert!((pieces[0].bounding_box().x1 - 50.0).abs() < 1e-6);
        // Crossing the curve twice (a line through both arms of the bend) gives three pieces.
        let three = knife_open(&p, Point::new(110.0, -10.0), Point::new(110.0, 60.0)).unwrap();
        assert_eq!(three.len(), 3);
        assert!(knife_open(&p, Point::new(-50.0, -10.0), Point::new(-50.0, 10.0)).is_none());
    }
}

#[cfg(test)]
mod builder_tests {
    use super::*;
    use crate::{Fill, Geometry};

    fn square(id: crate::ShapeId, x: f64) -> Shape {
        let mut s = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((x, 0.0)));
        (s.id, s.fill) = (id, Fill::Solid(crate::Color::BLACK));
        s
    }

    #[test]
    fn merges_and_erases_the_areas_dragged_across() {
        // Two squares overlapping from x 10 to 20: areas [0,10], [10,20], [20,30].
        let shapes = [square(1, 0.0), square(2, 10.0)];
        // Across the left square's own part and the overlap: one area 20 wide.
        let b = shape_builder(&shapes, &[Point::new(5.0, 10.0), Point::new(15.0, 10.0)], false).unwrap();
        let m = b.merged.unwrap();
        assert!((m.area().abs() - 400.0).abs() < 1e-6, "{}", m.area());
        // The left square is used up; the right one keeps [20,30].
        let left = b.changed.iter().find(|c| c.0 == 1).unwrap();
        assert!(left.1.is_none());
        let right = b.changed.iter().find(|c| c.0 == 2).unwrap().1.clone().unwrap();
        assert!((right.area().abs() - 200.0).abs() < 1e-6);
        // Erasing just the overlap.
        let e = shape_builder(&shapes, &[Point::new(15.0, 10.0)], true).unwrap();
        assert!(e.merged.is_none() && e.changed.len() == 2);
        assert!(shape_builder(&shapes, &[Point::new(50.0, 50.0)], false).is_none());
    }
}
