//! Node editing on curves (the Shape tool's property bar): node types, adding
//! and deleting nodes, breaking and joining, segments to lines or curves,
//! reversing, extracting subpaths, reducing nodes, aligning nodes; and corner
//! rounding (fillet, scallop, chamfer). Nodes are named by element index.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use kurbo::{Arc, BezPath, CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathEl, PathSeg, Point, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Cusp,
    Smooth,
    Symmetric,
}

/// The element indices of `p`'s on-curve nodes.
pub fn nodes(p: &BezPath) -> Vec<usize> {
    p.elements().iter().enumerate().filter(|(_, e)| e.end_point().is_some()).map(|(i, _)| i).collect()
}

/// Start of the element at `i` (the previous element's end).
fn start_of(els: &[PathEl], i: usize) -> Option<Point> {
    els[..i].iter().rev().find_map(|e| e.end_point())
}

/// The subpath (element range) holding element `i`.
fn subpath_of(els: &[PathEl], i: usize) -> std::ops::Range<usize> {
    let start = (0..=i.min(els.len() - 1)).rev().find(|&k| matches!(els[k], PathEl::MoveTo(_))).unwrap_or(0);
    let end = (start + 1..els.len()).find(|&k| matches!(els[k], PathEl::MoveTo(_))).unwrap_or(els.len());
    start..end
}

fn closed(els: &[PathEl], r: &std::ops::Range<usize>) -> bool {
    matches!(els[r.end - 1], PathEl::ClosePath)
}

/// Element index of the node before / after node `i` in its subpath (wrapping round closed ones).
fn neighbour(els: &[PathEl], i: usize, after: bool) -> Option<usize> {
    let r = subpath_of(els, i);
    let ns: Vec<usize> = r.clone().filter(|&k| els[k].end_point().is_some()).collect();
    let pos = ns.iter().position(|&k| k == i)?;
    if after {
        ns.get(pos + 1).copied().or_else(|| closed(els, &r).then(|| ns[0]))
    } else if pos > 0 {
        Some(ns[pos - 1])
    } else {
        closed(els, &r).then(|| *ns.last().unwrap())
    }
}

/// What kind node `i` is now: cusp unless both its handles exist and lie in
/// line (smooth), and are also the same length (symmetric).
pub fn kind_of(p: &BezPath, i: usize) -> NodeKind {
    let els = p.elements();
    let Some(at) = els.get(i).and_then(|e| e.end_point()) else { return NodeKind::Cusp };
    let incoming = match els[i] {
        PathEl::CurveTo(_, b, _) => Some(b),
        _ => None,
    };
    let outgoing = neighbour(els, i, true).filter(|&n| n != i).and_then(|n| match els[n] {
        PathEl::CurveTo(a, _, _) => Some(a),
        _ => None,
    });
    let (Some(b), Some(a)) = (incoming, outgoing) else { return NodeKind::Cusp };
    let (u, v) = (at - b, a - at);
    let (lu, lv) = (u.hypot(), v.hypot());
    if lu < 1e-9 || lv < 1e-9 || u.cross(v).abs() > 0.01 * lu * lv || u.dot(v) < 0.0 {
        NodeKind::Cusp
    } else if (lu - lv).abs() < 0.01 * lu.max(lv) {
        NodeKind::Symmetric
    } else {
        NodeKind::Smooth
    }
}

/// Makes node `i` cusp (handles independent), smooth (handles in line) or
/// symmetric (in line and the same length).
pub fn set_kind(p: &BezPath, i: usize, kind: NodeKind) -> BezPath {
    let mut els = p.elements().to_vec();
    let Some(at) = els.get(i).and_then(|e| e.end_point()) else { return p.clone() };
    // The handle coming in (this curve's second control) and going out (the next curve's first).
    let next = neighbour(&els, i, true).filter(|&n| n != i);
    let incoming = match els[i] {
        PathEl::CurveTo(_, b, _) => Some(b),
        _ => None,
    };
    // For the first node of a closed subpath the incoming handle is on its last curve.
    let in_idx = if matches!(els[i], PathEl::MoveTo(_)) { neighbour(&els, i, false) } else { Some(i) };
    let incoming = incoming.or_else(|| match in_idx.map(|k| els[k]) {
        Some(PathEl::CurveTo(_, b, e)) if (e - at).hypot() < 1e-9 => Some(b),
        _ => None,
    });
    let out_idx = next.map(|n| if matches!(els[i], PathEl::MoveTo(_)) || n > i { (i + 1..=n).find(|&k| matches!(els[k], PathEl::CurveTo(..))).unwrap_or(n) } else { n });
    let outgoing = match out_idx.map(|k| els[k]) {
        Some(PathEl::CurveTo(a, ..)) => Some(a),
        _ => None,
    };
    let (Some(h_in), Some(h_out)) = (incoming, outgoing) else { return p.clone() };
    if kind == NodeKind::Cusp {
        return p.clone();
    }
    let (vi, vo) = (at - h_in, h_out - at);
    let dir = (vi.normalize() + vo.normalize()).normalize();
    if !dir.x.is_finite() {
        return p.clone();
    }
    let (li, lo) = if kind == NodeKind::Symmetric { let m = (vi.hypot() + vo.hypot()) / 2.0; (m, m) } else { (vi.hypot(), vo.hypot()) };
    let (new_in, new_out) = (at - dir * li, at + dir * lo);
    let in_k = in_idx.unwrap();
    if let PathEl::CurveTo(a, _, e) = els[in_k] {
        els[in_k] = PathEl::CurveTo(a, new_in, e);
    }
    let out_k = out_idx.unwrap();
    if let PathEl::CurveTo(_, b, e) = els[out_k] {
        els[out_k] = PathEl::CurveTo(new_out, b, e);
    }
    BezPath::from_vec(els)
}

/// The segment ending at node `i` as a straight line.
pub fn to_line(p: &BezPath, i: usize) -> BezPath {
    let mut els = p.elements().to_vec();
    if let Some(e @ (PathEl::CurveTo(..) | PathEl::QuadTo(..))) = els.get(i).copied() {
        els[i] = PathEl::LineTo(e.end_point().unwrap());
    }
    BezPath::from_vec(els)
}

/// The segment ending at node `i` as a curve (with handles a third of the way along).
pub fn to_curve(p: &BezPath, i: usize) -> BezPath {
    let mut els = p.elements().to_vec();
    match els.get(i).copied() {
        Some(PathEl::LineTo(e)) => {
            let s = start_of(&els, i).unwrap_or(e);
            els[i] = PathEl::CurveTo(s.lerp(e, 1.0 / 3.0), s.lerp(e, 2.0 / 3.0), e);
        }
        Some(PathEl::QuadTo(c, e)) => {
            let s = start_of(&els, i).unwrap_or(e);
            let q = kurbo::QuadBez::new(s, c, e).raise();
            els[i] = PathEl::CurveTo(q.p1, q.p2, e);
        }
        _ => {}
    }
    BezPath::from_vec(els)
}

/// A new node halfway along the segment ending at node `i`.
pub fn add_node(p: &BezPath, i: usize) -> BezPath {
    split_at(p, i, 0.5)
}

/// A new node at `t` (0..1) along the segment ending at node `i`; the curve keeps its shape.
pub fn split_at(p: &BezPath, i: usize, t: f64) -> BezPath {
    let mut els = p.elements().to_vec();
    let Some(s) = (i > 0 && i < els.len()).then(|| start_of(&els, i)).flatten() else { return p.clone() };
    let t = t.clamp(0.01, 0.99);
    let (a, b) = match els[i] {
        PathEl::LineTo(e) => (PathEl::LineTo(s.lerp(e, t)), PathEl::LineTo(e)),
        PathEl::QuadTo(c, e) => {
            let q = kurbo::QuadBez::new(s, c, e);
            let (l, r) = (q.subsegment(0.0..t), q.subsegment(t..1.0));
            (PathEl::QuadTo(l.p1, l.p2), PathEl::QuadTo(r.p1, r.p2))
        }
        PathEl::CurveTo(c1, c2, e) => {
            let c = CubicBez::new(s, c1, c2, e);
            let (l, r) = (c.subsegment(0.0..t), c.subsegment(t..1.0));
            (PathEl::CurveTo(l.p1, l.p2, l.p3), PathEl::CurveTo(r.p1, r.p2, r.p3))
        }
        _ => return p.clone(),
    };
    els.splice(i..=i, [a, b]);
    BezPath::from_vec(els)
}

/// The segment of `p` nearest to `at`: the element it ends at, where along it (0..1), and
/// how far away it is. Closing lines are not segments of their own here.
pub fn nearest_segment(p: &BezPath, at: Point) -> Option<(usize, f64, f64)> {
    use kurbo::ParamCurveNearest;
    let els = p.elements();
    let mut best: Option<(usize, f64, f64)> = None;
    for i in 1..els.len() {
        let Some(s) = start_of(els, i) else { continue };
        let seg = match els[i] {
            PathEl::LineTo(e) => kurbo::PathSeg::Line(kurbo::Line::new(s, e)),
            PathEl::QuadTo(c, e) => kurbo::PathSeg::Quad(kurbo::QuadBez::new(s, c, e)),
            PathEl::CurveTo(c1, c2, e) => kurbo::PathSeg::Cubic(CubicBez::new(s, c1, c2, e)),
            _ => continue,
        };
        let n = seg.nearest(at, 1e-3);
        let d = n.distance_sq.sqrt();
        if best.is_none_or(|b| d < b.2) {
            best = Some((i, n.t, d));
        }
    }
    best
}

/// The curved segment ending at node `i`, pulled so that its point at `t` moves by `d`
/// (its end nodes stay): what dragging a curve between two nodes does. Lines stay lines.
pub fn drag_segment(p: &BezPath, i: usize, t: f64, d: kurbo::Vec2) -> BezPath {
    let mut els = p.elements().to_vec();
    if let Some(PathEl::CurveTo(c1, c2, _)) = els.get_mut(i) {
        let t = t.clamp(0.1, 0.9);
        // Both handles move, the nearer one more, by just enough to carry the point along.
        let k = 1.0 / (3.0 * t * (1.0 - t) * ((1.0 - t).powi(2) + t * t));
        *c1 += d * ((1.0 - t) * k);
        *c2 += d * (t * k);
    }
    BezPath::from_vec(els)
}

/// Removes node `i`, the segments either side becoming one.
pub fn delete_node(p: &BezPath, i: usize) -> BezPath {
    let mut els = p.elements().to_vec();
    let r = subpath_of(&els, i);
    let count = r.clone().filter(|&k| els[k].end_point().is_some()).count();
    if count <= 2 {
        // Nothing left worth keeping: the whole subpath goes.
        els.drain(r);
        return BezPath::from_vec(els);
    }
    match els[i] {
        PathEl::MoveTo(_) => {
            // The next node becomes the start.
            if let Some(n) = els.get(i + 1).and_then(|e| e.end_point()) {
                els.splice(i..=i + 1, [PathEl::MoveTo(n)]);
            }
        }
        cur => {
            let next = els.get(i + 1).copied();
            let merged = match (cur, next) {
                (PathEl::CurveTo(a, ..), Some(PathEl::CurveTo(_, b, e))) => Some(PathEl::CurveTo(a, b, e)),
                (_, Some(PathEl::LineTo(e))) | (PathEl::LineTo(_), Some(PathEl::CurveTo(_, _, e))) => Some(PathEl::LineTo(e)),
                (_, Some(PathEl::QuadTo(_, e))) | (PathEl::QuadTo(..), Some(PathEl::CurveTo(_, _, e))) => Some(PathEl::LineTo(e)),
                _ => None,
            };
            match merged {
                Some(m) => drop(els.splice(i..=i + 1, [m])),
                // The last node of a subpath: drop its segment.
                None => drop(els.remove(i)),
            }
        }
    }
    BezPath::from_vec(els)
}

/// Splits the path at node `i`: a closed subpath opens there, an open one becomes two.
pub fn break_at(p: &BezPath, i: usize) -> BezPath {
    let els = p.elements().to_vec();
    let Some(at) = els.get(i).and_then(|e| e.end_point()) else { return p.clone() };
    let r = subpath_of(&els, i);
    let mut out: Vec<PathEl> = els[..r.start].to_vec();
    if closed(&els, &r) {
        // Start the loop at the node, and do not close it.
        let mut body: Vec<PathEl> = els[r.start + 1..r.end - 1].to_vec();
        let first = match els[r.start] {
            PathEl::MoveTo(q) => q,
            _ => at,
        };
        let last = body.iter().rev().find_map(|e| e.end_point()).unwrap_or(first);
        if (last - first).hypot() > 1e-9 {
            body.push(PathEl::LineTo(first));
        }
        let k = body.iter().position(|e| e.end_point() == Some(at) && !matches!(e, PathEl::MoveTo(_))).map_or(body.len(), |k| k + 1);
        out.push(PathEl::MoveTo(at));
        out.extend(body[k..].iter().copied());
        out.extend(body[..k].iter().copied());
    } else if i > r.start && i + 1 < r.end {
        out.extend(els[r.start..=i].iter().copied());
        out.push(PathEl::MoveTo(at));
        out.extend(els[i + 1..r.end].iter().copied());
    } else {
        out.extend(els[r.clone()].iter().copied());
    }
    out.extend(els[r.end..].iter().copied());
    BezPath::from_vec(out)
}

/// Joins the open ends at nodes `a` and `b` (meeting halfway): the same
/// subpath closes; two subpaths become one.
pub fn join(p: &BezPath, a: usize, b: usize) -> BezPath {
    let els = p.elements().to_vec();
    let (Some(pa), Some(pb)) = (els.get(a).and_then(|e| e.end_point()), els.get(b).and_then(|e| e.end_point())) else { return p.clone() };
    let (ra, rb) = (subpath_of(&els, a), subpath_of(&els, b));
    if closed(&els, &ra) || closed(&els, &rb) {
        return p.clone();
    }
    let is_end = |r: &std::ops::Range<usize>, k: usize| k == r.start || k == r.end - 1;
    if !is_end(&ra, a) || !is_end(&rb, b) {
        return p.clone();
    }
    let mid = pa.midpoint(pb);
    let sub = |r: &std::ops::Range<usize>| BezPath::from_vec(els[r.clone()].to_vec());
    let set_end = |q: &mut BezPath, at_start: bool| {
        let mut v = q.elements().to_vec();
        let k = if at_start { 0 } else { v.len() - 1 };
        v[k] = match v[k] {
            PathEl::MoveTo(_) => PathEl::MoveTo(mid),
            PathEl::LineTo(_) => PathEl::LineTo(mid),
            PathEl::QuadTo(c, _) => PathEl::QuadTo(c, mid),
            PathEl::CurveTo(c1, c2, _) => PathEl::CurveTo(c1, c2, mid),
            e => e,
        };
        *q = BezPath::from_vec(v);
    };
    if ra == rb {
        let mut s = sub(&ra);
        set_end(&mut s, true);
        set_end(&mut s, false);
        s.close_path();
        let mut out: Vec<PathEl> = els[..ra.start].to_vec();
        out.extend(s.iter());
        out.extend(els[ra.end..].iter().copied());
        return BezPath::from_vec(out);
    }
    // First piece runs to `a`, second runs from `b`.
    let mut first = if a == ra.end - 1 { sub(&ra) } else { sub(&ra).reverse_subpaths() };
    let mut second = if b == rb.start { sub(&rb) } else { sub(&rb).reverse_subpaths() };
    set_end(&mut first, false);
    set_end(&mut second, true);
    let mut joined: Vec<PathEl> = first.elements().to_vec();
    joined.extend(second.elements()[1..].iter().copied());
    let mut out = vec![];
    for (k, e) in els.iter().enumerate() {
        if k == ra.start.min(rb.start) {
            out.extend(joined.iter().copied());
        }
        if !ra.contains(&k) && !rb.contains(&k) {
            out.push(*e);
        }
    }
    BezPath::from_vec(out)
}

/// The subpath holding element `i` taken out: (the rest, the subpath).
pub fn extract(p: &BezPath, i: usize) -> (BezPath, BezPath) {
    let els = p.elements().to_vec();
    if els.is_empty() {
        return (p.clone(), BezPath::new());
    }
    let r = subpath_of(&els, i);
    let rest: Vec<PathEl> = els[..r.start].iter().chain(&els[r.end..]).copied().collect();
    (BezPath::from_vec(rest), BezPath::from_vec(els[r].to_vec()))
}

/// Closes the open subpath holding element `i` (Extend Curve to Close).
pub fn close(p: &BezPath, i: usize) -> BezPath {
    let mut els = p.elements().to_vec();
    let r = subpath_of(&els, i);
    if !closed(&els, &r) {
        els.insert(r.end, PathEl::ClosePath);
    }
    BezPath::from_vec(els)
}

/// Fewer nodes, the curve staying within `tol` of where it was (Reduce Nodes).
pub fn reduce(p: &BezPath, tol: f64) -> BezPath {
    let out = kurbo::simplify::simplify_bezpath(p.iter(), tol.max(1e-3), &Default::default());
    if out.elements().len() < p.elements().len() { out } else { p.clone() }
}

/// Nodes `idx` lined up horizontally (same y) or vertically (same x), at their average.
pub fn align(p: &BezPath, idx: &[usize], horizontal: bool) -> BezPath {
    let mut els = p.elements().to_vec();
    let pts: Vec<Point> = idx.iter().filter_map(|&i| els.get(i)?.end_point()).collect();
    if pts.len() < 2 {
        return p.clone();
    }
    let avg = pts.iter().map(|q| if horizontal { q.y } else { q.x }).sum::<f64>() / pts.len() as f64;
    for &i in idx {
        let f = |q: Point| if horizontal { Point::new(q.x, avg) } else { Point::new(avg, q.y) };
        els[i] = match els[i] {
            PathEl::MoveTo(q) => PathEl::MoveTo(f(q)),
            PathEl::LineTo(q) => PathEl::LineTo(f(q)),
            PathEl::QuadTo(c, q) => PathEl::QuadTo(c, f(q)),
            PathEl::CurveTo(a, b, q) => PathEl::CurveTo(a, b, f(q)),
            e => e,
        };
    }
    BezPath::from_vec(els)
}

/// The stretch of curve between the first and the last of the picked nodes `idx`, as a curve
/// of its own (Copy Segment); None when they are not two nodes of one subpath.
pub fn segment(p: &BezPath, idx: &[usize]) -> Option<BezPath> {
    let els = p.elements();
    let (a, z) = (*idx.iter().min()?, *idx.iter().max()?);
    if a == z || z >= els.len() || els[a + 1..=z].iter().any(|e| matches!(e, PathEl::MoveTo(_) | PathEl::ClosePath)) {
        return None;
    }
    let mut out = BezPath::new();
    out.move_to(els[a].end_point()?);
    els[a + 1..=z].iter().for_each(|e| out.push(*e));
    Some(out)
}

/// Cut Segment: `p` without the stretch between the first and last of nodes `idx`
/// (see [`segment`]). An open curve keeps what lies on either side of it (a stretch at
/// an end just trims the curve); a closed one opens there, keeping the rest as one curve.
pub fn cut_segment(p: &BezPath, idx: &[usize]) -> Option<BezPath> {
    segment(p, idx)?;
    let els = p.elements();
    let (a, z) = (*idx.iter().min()?, *idx.iter().max()?);
    // The subpath holding the stretch: its MoveTo at `s`, its last drawing element at `e`.
    let s = (0..=a).rev().find(|&i| matches!(els[i], PathEl::MoveTo(_)))?;
    let e = (z..els.len()).take_while(|&i| i == z || !matches!(els[i], PathEl::MoveTo(_) | PathEl::ClosePath)).last()?;
    let closed = matches!(els.get(e + 1), Some(PathEl::ClosePath));
    let next = if closed { e + 2 } else { e + 1 };
    let mut out = BezPath::new();
    els[..s].iter().for_each(|el| out.push(*el));
    let start = els[s].end_point()?;
    if closed {
        // From the stretch's end round past the start (closing it with a line if needed) to its beginning.
        out.move_to(els[z].end_point()?);
        els[z + 1..=e].iter().for_each(|el| out.push(*el));
        if els[e].end_point()? != start {
            out.line_to(start);
        }
        els[s + 1..=a].iter().for_each(|el| out.push(*el));
    } else {
        if a > s {
            els[s..=a].iter().for_each(|el| out.push(*el));
        }
        if z < e {
            out.move_to(els[z].end_point()?);
            els[z + 1..=e].iter().for_each(|el| out.push(*el));
        }
    }
    els[next.min(els.len())..].iter().for_each(|el| out.push(*el));
    Some(out)
}

/// Nodes `idx` spaced evenly between the outermost two, across (`horizontal`) or down.
pub fn distribute(p: &BezPath, idx: &[usize], horizontal: bool) -> BezPath {
    let mut els = p.elements().to_vec();
    let at = |q: Point| if horizontal { q.x } else { q.y };
    let mut order: Vec<(usize, f64)> = idx.iter().filter_map(|&i| Some((i, at(els.get(i)?.end_point()?)))).collect();
    if order.len() < 3 {
        return p.clone();
    }
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (lo, hi) = (order[0].1, order[order.len() - 1].1);
    for (n, &(i, _)) in order.iter().enumerate() {
        let v = lo + (hi - lo) * n as f64 / (order.len() - 1) as f64;
        let f = |q: Point| if horizontal { Point::new(v, q.y) } else { Point::new(q.x, v) };
        els[i] = match els[i] {
            PathEl::MoveTo(q) => PathEl::MoveTo(f(q)),
            PathEl::LineTo(q) => PathEl::LineTo(f(q)),
            PathEl::QuadTo(c, q) => PathEl::QuadTo(c, f(q)),
            PathEl::CurveTo(a, b, q) => PathEl::CurveTo(a, b, f(q)),
            e => e,
        };
    }
    BezPath::from_vec(els)
}

/// Stretch, rotate or skew the picked nodes: `by` (built about the nodes'
/// centre, see [`nodes_centre`]) moves them with the handles next to them.
pub fn transform_nodes(p: &BezPath, idx: &[usize], by: kurbo::Affine) -> BezPath {
    let mut els = p.elements().to_vec();
    for &i in idx {
        if i >= els.len() {
            continue;
        }
        // The node and its incoming handle.
        els[i] = match els[i] {
            PathEl::MoveTo(q) => PathEl::MoveTo(by * q),
            PathEl::LineTo(q) => PathEl::LineTo(by * q),
            PathEl::QuadTo(c, q) => PathEl::QuadTo(by * c, by * q),
            PathEl::CurveTo(a, b, q) => PathEl::CurveTo(a, by * b, by * q),
            e => e,
        };
        // Its outgoing handle, on the next segment.
        if let Some(PathEl::CurveTo(a, b, q)) = els.get(i + 1).copied() {
            els[i + 1] = PathEl::CurveTo(by * a, b, q);
        }
    }
    BezPath::from_vec(els)
}

/// The middle of the picked nodes' box.
pub fn nodes_centre(p: &BezPath, idx: &[usize]) -> Option<Point> {
    let pts: Vec<Point> = idx.iter().filter_map(|&i| p.elements().get(i)?.end_point()).collect();
    let first = *pts.first()?;
    Some(pts.iter().fold(kurbo::Rect::from_points(first, first), |r, &q| r.union_pt(q)).center())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    Fillet,
    Scallop,
    Chamfer,
}

/// Rounds (fillet), scoops (scallop) or bevels (chamfer) every sharp corner of
/// `p`, cutting `r` back along each side.
pub fn corners(p: &BezPath, r: f64, kind: Corner) -> BezPath {
    let mut out = BezPath::new();
    for sub in crate::edit::subpaths(p) {
        let is_closed = matches!(sub.elements().last(), Some(PathEl::ClosePath));
        let mut segs: Vec<PathSeg> = sub.segments().collect();
        if is_closed {
            // kurbo adds the closing line; drop a zero-length one.
            if segs.last().is_some_and(|s| (s.end() - s.start()).hypot() < 1e-9) {
                segs.pop();
            }
        }
        let n = segs.len();
        if n == 0 {
            continue;
        }
        let tangent = |s: &PathSeg, t: f64| -> Vec2 {
            let d = match s {
                PathSeg::Line(l) => l.p1 - l.p0,
                PathSeg::Quad(q) => q.deriv().eval(t).to_vec2(),
                PathSeg::Cubic(c) => c.deriv().eval(t).to_vec2(),
            };
            if d.hypot() < 1e-12 { s.end() - s.start() } else { d }
        };
        // Joints between segment k and k+1 (and the last and first, when closed) that are sharp.
        let joints = if is_closed { n } else { n - 1 };
        let mut cut_start = vec![0.0; n];
        let mut cut_end = vec![1.0; n];
        let mut sharp = vec![false; n];
        for k in 0..joints {
            let (a, b) = (&segs[k], &segs[(k + 1) % n]);
            let (ta, tb) = (tangent(a, 1.0).normalize(), tangent(b, 0.0).normalize());
            if ta.dot(tb) > 0.9995 {
                continue;
            }
            let (la, lb) = (a.arclen(1e-4), b.arclen(1e-4));
            let d = r.min(la * 0.49).min(lb * 0.49);
            if d <= 1e-9 {
                continue;
            }
            sharp[k] = true;
            cut_end[k] = a.inv_arclen(la - d, 1e-6);
            cut_start[(k + 1) % n] = b.inv_arclen(d, 1e-6);
        }
        let piece = |k: usize| segs[k].subsegment(cut_start[k]..cut_end[k]);
        out.move_to(piece(0).start());
        for k in 0..n {
            let s = piece(k);
            out.push(match s {
                PathSeg::Line(l) => PathEl::LineTo(l.p1),
                PathSeg::Quad(q) => PathEl::QuadTo(q.p1, q.p2),
                PathSeg::Cubic(c) => PathEl::CurveTo(c.p1, c.p2, c.p3),
            });
            if k < joints && sharp[k] {
                let next = piece((k + 1) % n);
                let (a, b) = (s.end(), next.start());
                let apex = segs[k].end();
                match kind {
                    Corner::Chamfer => out.line_to(b),
                    Corner::Fillet => {
                        let (ta, tb) = (tangent(&segs[k], 1.0).normalize(), tangent(&segs[(k + 1) % n], 0.0).normalize());
                        let turn = ta.dot(tb).clamp(-1.0, 1.0).acos();
                        let arc_r = (a - apex).hypot() / (turn / 2.0).tan().max(1e-9);
                        let h = 4.0 / 3.0 * (turn / 4.0).tan() * arc_r;
                        out.curve_to(a + ta * h, b - tb * h, b);
                    }
                    Corner::Scallop => {
                        // An arc round the corner point, curving in.
                        let (a0, a1) = ((a - apex).atan2(), (b - apex).atan2());
                        let mut sweep = a1 - a0;
                        while sweep > std::f64::consts::PI {
                            sweep -= std::f64::consts::TAU;
                        }
                        while sweep < -std::f64::consts::PI {
                            sweep += std::f64::consts::TAU;
                        }
                        let rr = (a - apex).hypot();
                        Arc::new(apex, (rr, rr), a0, sweep, 0.0).append_iter(0.01).for_each(|e| out.push(e));
                    }
                }
            }
        }
        if is_closed {
            out.close_path();
        }
    }
    out
}

/// Virtual Segment Delete: the stretch of `path` nearest `at` (within `tol`),
/// between the nearest crossings with itself or `others` (or the segment's
/// own nodes), taken out. A closed subpath opens there; an open one splits.
/// None when nothing is near.
pub fn virtual_delete(path: &BezPath, others: &[BezPath], at: Point, tol: f64) -> Option<BezPath> {
    use kurbo::{Line, ParamCurveNearest};
    // Subpaths as segment lists, with whether each is closed.
    let mut subs: Vec<(Vec<PathSeg>, bool)> = vec![];
    let mut start = Point::ZERO;
    let mut last = Point::ZERO;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                subs.push((vec![], false));
                (start, last) = (p, p);
            }
            PathEl::LineTo(p) => {
                subs.last_mut()?.0.push(PathSeg::Line(Line::new(last, p)));
                last = p;
            }
            PathEl::QuadTo(a, p) => {
                subs.last_mut()?.0.push(PathSeg::Quad(kurbo::QuadBez::new(last, a, p)));
                last = p;
            }
            PathEl::CurveTo(a, b, p) => {
                subs.last_mut()?.0.push(PathSeg::Cubic(CubicBez::new(last, a, b, p)));
                last = p;
            }
            PathEl::ClosePath => {
                let s = subs.last_mut()?;
                if (last - start).hypot() > 1e-9 {
                    s.0.push(PathSeg::Line(Line::new(last, start)));
                }
                s.1 = true;
                last = start;
            }
        }
    }
    // The nearest segment and where on it.
    let (mut best, mut best_d) = (None, tol * tol);
    for (si, (segs, _)) in subs.iter().enumerate() {
        for (k, seg) in segs.iter().enumerate() {
            let n = seg.nearest(at, 1e-6);
            if n.distance_sq <= best_d {
                (best, best_d) = (Some((si, k, n.t)), n.distance_sq);
            }
        }
    }
    let (si, k, tc) = best?;
    let seg = subs[si].0[k];
    // Crossings on that segment: against every other segment, flattened into lines.
    let mut ts: Vec<f64> = vec![];
    let mut cut = |other: &BezPath| {
        let mut prev = None;
        kurbo::flatten(other.iter(), 0.05, |el| match el {
            PathEl::MoveTo(p) => prev = Some(p),
            PathEl::LineTo(p) => {
                if let Some(q) = prev {
                    ts.extend(seg.intersect_line(Line::new(q, p)).iter().map(|i| i.segment_t));
                }
                prev = Some(p);
            }
            _ => {}
        });
    };
    for (sj, (segs, _)) in subs.iter().enumerate() {
        for (j, s) in segs.iter().enumerate() {
            // Neighbouring segments meet this one at its nodes; those are ends anyway.
            if sj == si && j == k {
                continue;
            }
            cut(&BezPath::from_path_segments(std::iter::once(*s)));
        }
    }
    for o in others {
        cut(o);
    }
    let eps = 1e-6;
    let t0 = ts.iter().copied().filter(|&t| t < tc - eps && t > eps).fold(0.0, f64::max);
    let t1 = ts.iter().copied().filter(|&t| t > tc + eps && t < 1.0 - eps).fold(1.0, f64::min);
    // The pieces left: open paths as lists of segments.
    let (segs, closed) = subs[si].clone();
    let before: Vec<PathSeg> = segs[..k].iter().copied().chain((t0 > eps).then(|| seg.subsegment(0.0..t0))).collect();
    let after: Vec<PathSeg> = (t1 < 1.0 - eps).then(|| seg.subsegment(t1..1.0)).into_iter().chain(segs[k + 1..].iter().copied()).collect();
    let pieces: Vec<Vec<PathSeg>> = if closed { vec![after.into_iter().chain(before).collect()] } else { vec![before, after] };
    let mut out = BezPath::new();
    for (j, (s, c)) in subs.iter().enumerate() {
        if j == si {
            for p in pieces.iter().filter(|p| !p.is_empty()) {
                out.extend(BezPath::from_path_segments(p.iter().copied()));
            }
        } else {
            let mut b = BezPath::from_path_segments(s.iter().copied());
            if *c {
                b.close_path();
            }
            out.extend(b);
        }
    }
    Some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    fn square() -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        p.line_to((100.0, 100.0));
        p.line_to((0.0, 100.0));
        p.close_path();
        p
    }

    fn open_line() -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((50.0, 0.0));
        p.line_to((100.0, 0.0));
        p
    }

    #[test]
    fn add_delete_and_segment_types() {
        let p = add_node(&square(), 1);
        assert_eq!(nodes(&p).len(), 5);
        assert_eq!(p.elements()[1], PathEl::LineTo(Point::new(50.0, 0.0)));
        assert!((p.area() - square().area()).abs() < 1e-9);
        let back = delete_node(&p, 1);
        assert_eq!(back.elements(), square().elements());
        let c = to_curve(&square(), 1);
        assert!(matches!(c.elements()[1], PathEl::CurveTo(..)));
        assert_eq!(to_line(&c, 1).elements(), square().elements());
        // Deleting the start node: the next one takes over.
        let d = delete_node(&square(), 0);
        assert_eq!(d.elements()[0], PathEl::MoveTo(Point::new(100.0, 0.0)));
    }

    #[test]
    fn smooth_and_symmetric_nodes() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.curve_to((10.0, 10.0), (40.0, 30.0), (50.0, 0.0));
        p.curve_to((70.0, 30.0), (90.0, 10.0), (100.0, 0.0));
        let s = set_kind(&p, 1, NodeKind::Symmetric);
        let (PathEl::CurveTo(_, h_in, at), PathEl::CurveTo(h_out, ..)) = (s.elements()[1], s.elements()[2]) else { panic!() };
        assert!(((at - h_in) - (h_out - at)).hypot() < 1e-9, "same direction and length");
        let sm = set_kind(&p, 1, NodeKind::Smooth);
        let (PathEl::CurveTo(_, h_in, at), PathEl::CurveTo(h_out, ..)) = (sm.elements()[1], sm.elements()[2]) else { panic!() };
        assert!((at - h_in).cross(h_out - at).abs() < 1e-6, "in line");
        assert_eq!(set_kind(&p, 1, NodeKind::Cusp), p);
    }

    #[test]
    fn break_join_extract_close() {
        let b = break_at(&square(), 2);
        assert!(!matches!(b.elements().last(), Some(PathEl::ClosePath)));
        assert_eq!(b.elements()[0], PathEl::MoveTo(Point::new(100.0, 100.0)));
        assert_eq!(nodes(&b).len(), 5, "opened there: the node appears at both ends");
        let two = break_at(&open_line(), 1);
        assert_eq!(crate::edit::subpaths(&two).len(), 2);
        // Joining the two pieces back: one subpath.
        let j = join(&two, 1, 2);
        assert_eq!(crate::edit::subpaths(&j).len(), 1);
        // Joining an open curve's own ends closes it.
        let closed_line = join(&open_line(), 0, 2);
        assert!(matches!(closed_line.elements().last(), Some(PathEl::ClosePath)));
        let (rest, out) = extract(&two, 3);
        assert_eq!((crate::edit::subpaths(&rest).len(), crate::edit::subpaths(&out).len()), (1, 1));
        assert!(matches!(close(&open_line(), 1).elements().last(), Some(PathEl::ClosePath)));
    }

    #[test]
    fn reduce_and_align() {
        let mut wobbly = BezPath::new();
        wobbly.move_to((0.0, 0.0));
        for i in 1..=50 {
            wobbly.line_to((i as f64 * 2.0, (i as f64 * 0.3).sin() * 0.01));
        }
        assert!(reduce(&wobbly, 0.5).elements().len() < 10);
        let a = align(&square(), &[1, 2], false);
        assert_eq!(a.elements()[1].end_point(), Some(Point::new(100.0, 0.0)));
        let h = align(&square(), &[0, 2], true);
        assert_eq!(h.elements()[0].end_point().unwrap().y, 50.0);
        let mut uneven = BezPath::new();
        uneven.move_to((0.0, 0.0));
        [(10.0, 5.0), (70.0, 9.0), (100.0, 0.0)].iter().for_each(|&q| uneven.line_to(q));
        let d = distribute(&uneven, &[0, 1, 2, 3], true);
        let xs: Vec<f64> = d.elements().iter().map(|e| e.end_point().unwrap().x).collect();
        assert!(xs.iter().zip([0.0, 100.0 / 3.0, 200.0 / 3.0, 100.0]).all(|(a, b)| (a - b).abs() < 1e-9), "{xs:?}");
        assert_eq!(d.elements()[2].end_point().unwrap().y, 9.0);
        let s = segment(&uneven, &[1, 2]).unwrap();
        assert_eq!(s.elements(), &[PathEl::MoveTo(Point::new(10.0, 5.0)), PathEl::LineTo(Point::new(70.0, 9.0))]);
        assert!(segment(&uneven, &[2]).is_none());
        // Cut Segment: a stretch at the start trims it; one in the middle leaves two pieces.
        let ends = |q: &BezPath| q.elements().iter().map(|e| e.end_point().map(|p| (p.x, p.y))).collect::<Vec<_>>();
        assert_eq!(ends(&cut_segment(&uneven, &[0, 1]).unwrap()), vec![Some((10.0, 5.0)), Some((70.0, 9.0)), Some((100.0, 0.0))]);
        let mid = cut_segment(&uneven, &[1, 2]).unwrap();
        assert_eq!(mid.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count(), 2);
        assert!(cut_segment(&uneven, &[0, 3]).unwrap().elements().is_empty());
        // A closed square cut on its top side opens into one curve round the other three.
        let mut sq = BezPath::new();
        sq.move_to((0.0, 0.0));
        [(10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].iter().for_each(|&q| sq.line_to(q));
        sq.close_path();
        let open = cut_segment(&sq, &[0, 1]).unwrap();
        assert_eq!(ends(&open), vec![Some((10.0, 0.0)), Some((10.0, 10.0)), Some((0.0, 10.0)), Some((0.0, 0.0))]);
    }

    #[test]
    fn corner_rounding() {
        let f = corners(&square(), 10.0, Corner::Fillet);
        let lost = square().area() - f.area();
        // A quarter-circle fillet takes (1 - π/4) r² from each corner.
        assert!((lost - 4.0 * (1.0 - std::f64::consts::FRAC_PI_4) * 100.0).abs() < 1.0, "{lost}");
        let c = corners(&square(), 10.0, Corner::Chamfer);
        assert!((square().area() - c.area() - 4.0 * 50.0).abs() < 1e-6);
        let s = corners(&square(), 10.0, Corner::Scallop);
        assert!((square().area() - s.area() - 4.0 * std::f64::consts::FRAC_PI_4 * 100.0).abs() < 1.0);
        assert!(!f.contains(Point::new(0.5, 0.5)) && f.contains(Point::new(50.0, 50.0)));
        // An open line keeps its ends.
        let mut l = BezPath::new();
        l.move_to((0.0, 0.0));
        l.line_to((50.0, 0.0));
        l.line_to((50.0, 50.0));
        let lf = corners(&l, 10.0, Corner::Chamfer);
        assert_eq!(lf.elements().last().unwrap().end_point(), Some(Point::new(50.0, 50.0)));
        assert_eq!(nodes(&lf).len(), 4);
    }

    #[test]
    fn virtual_delete_cuts_between_crossings() {
        // A square crossed by a vertical line at x = 50: clicking the top edge left of
        // the line removes the top edge from the corner to the crossing.
        let sq = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 Z").unwrap();
        let line = BezPath::from_svg("M50 -20 L50 120").unwrap();
        let out = virtual_delete(&sq, &[line], Point::new(20.0, 0.5), 3.0).unwrap();
        let b = kurbo::Shape::bounding_box(&out);
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (0.0, 0.0, 100.0, 100.0));
        // Now open: starts at the crossing, ends at the top-left corner.
        let els = out.elements();
        assert_eq!(els[0], PathEl::MoveTo(Point::new(50.0, 0.0)));
        assert!(!els.iter().any(|e| *e == PathEl::ClosePath));
        assert_eq!(els.last(), Some(&PathEl::LineTo(Point::new(0.0, 0.0))));
        // Nothing near: nothing done.
        assert!(virtual_delete(&sq, &[], Point::new(50.0, 50.0), 3.0).is_none());
        // An open line with no crossings: clicking its middle removes it all.
        let l = BezPath::from_svg("M0 0 L10 0 L20 0").unwrap();
        let cut = virtual_delete(&l, &[], Point::new(5.0, 0.0), 1.0).unwrap();
        assert_eq!(cut.elements().len(), 2, "only the second segment is left: {cut:?}");
    }}

#[cfg(test)]
mod transform_tests {
    use super::*;

    #[test]
    fn picked_nodes_stretch_about_their_centre() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((10.0, 0.0));
        p.line_to((20.0, 0.0));
        p.line_to((30.0, 5.0));
        let c = nodes_centre(&p, &[1, 2]).unwrap();
        assert_eq!(c, Point::new(15.0, 0.0));
        let by = kurbo::Affine::translate(c.to_vec2()) * kurbo::Affine::scale(2.0) * kurbo::Affine::translate(-c.to_vec2());
        let q = transform_nodes(&p, &[1, 2], by);
        let pts: Vec<Point> = q.elements().iter().filter_map(|e| e.end_point()).collect();
        assert_eq!(pts, vec![Point::new(0.0, 0.0), Point::new(5.0, 0.0), Point::new(25.0, 0.0), Point::new(30.0, 5.0)]);
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;
    #[test]
    fn kind_reads_back() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.curve_to((10.0, 10.0), (20.0, 10.0), (30.0, 0.0));
        p.curve_to((40.0, 20.0), (50.0, 20.0), (60.0, 0.0));
        assert_eq!(kind_of(&p, 1), NodeKind::Cusp);
        for k in [NodeKind::Smooth, NodeKind::Symmetric] {
            assert_eq!(kind_of(&set_kind(&p, 1, k), 1), k);
        }
    }
}
