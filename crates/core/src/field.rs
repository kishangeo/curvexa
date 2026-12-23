//! Offsetting an outline by measuring: every node of a fine grid gets its distance to the
//! outline, and the line at the wanted distance is followed and fitted with curves. Slightly
//! rounder than the exact way, but as quick for a tangle of ten thousand edges as for ten.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use kurbo::{BezPath, PathEl, Point, Shape as _};

/// Most grid nodes along the longer side.
const NODES: f64 = 1600.0;

/// The area `path` fills, grown by `d` (shrunk when negative), with round corners. None when
/// the offset is too fine for the grid.
pub fn offset(path: &BezPath, d: f64, even_odd: bool) -> Option<BezPath> {
    let margin = d.max(0.0);
    let b = path.bounding_box().inflate(margin, margin);
    let cell = (b.width().max(b.height()) / NODES).max(d.abs() / 24.0);
    if !b.is_finite() || !cell.is_finite() || cell <= 0.0 || d.abs() < cell * 1.5 {
        return None;
    }
    let (w, h) = ((b.width() / cell) as usize + 6, (b.height() / cell) as usize + 6);
    let origin = Point::new(b.x0 - 2.5 * cell, b.y0 - 2.5 * cell);
    // In grid units from here on.
    let reach = d / cell;
    let mut edges: Vec<(Point, Point)> = vec![];
    let (mut first, mut at) = (Point::ZERO, Point::ZERO);
    kurbo::flatten(path.iter(), cell * 0.05, |el| {
        let to = |p: Point| ((p - origin) / cell).to_point();
        let next = match el {
            PathEl::MoveTo(p) => {
                (first, at) = (to(p), to(p));
                return;
            }
            PathEl::LineTo(p) => to(p),
            _ => first,
        };
        edges.push((at, next));
        at = next;
    });

    // Which nodes are inside, row by row.
    let mut crossings: Vec<Vec<(f64, i32)>> = vec![vec![]; h];
    for &(p, q) in edges.iter().filter(|(p, q)| p.y != q.y) {
        let (lo, hi, dir) = if p.y < q.y { (p, q, 1) } else { (q, p, -1) };
        for (y, row) in crossings.iter_mut().enumerate().take((hi.y.ceil() as usize).min(h)).skip(lo.y.ceil() as usize) {
            row.push((lo.x + (hi.x - lo.x) * (y as f64 - lo.y) / (hi.y - lo.y), dir));
        }
    }
    let mut inside = vec![false; w * h];
    for (y, row) in crossings.iter_mut().enumerate() {
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut n, mut k) = (0, 0);
        for x in 0..w {
            while k < row.len() && row[k].0 <= x as f64 {
                n += row[k].1;
                k += 1;
            }
            // Each crossing is one way or the other, so the count is odd just when their number is.
            inside[y * w + x] = if even_odd { n % 2 != 0 } else { n != 0 };
        }
    }

    // The nearest point of the outline to each node: first round the outline, then spread
    // (Danielsson's 8SSED, 1980).
    let far = [f32::MAX / 4.0; 2];
    let mut near = vec![far; w * h];
    let dist2 = |q: [f32; 2], x: usize, y: usize| {
        let (dx, dy) = (q[0] - x as f32, q[1] - y as f32);
        dx * dx + dy * dy
    };
    for &(p, q) in &edges {
        let n = ((q - p).hypot() / 0.35).ceil().max(1.0) as usize;
        for k in 0..=n {
            let s = p.lerp(q, k as f64 / n as f64);
            let (x, y) = (s.x as usize, s.y as usize);
            let round = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
            // An edge with the area on both sides is not on its outline.
            if round.iter().all(|&(x, y)| inside[y * w + x]) {
                continue;
            }
            let s = [s.x as f32, s.y as f32];
            for (x, y) in round {
                if dist2(s, x, y) < dist2(near[y * w + x], x, y) {
                    near[y * w + x] = s;
                }
            }
        }
    }
    let mut take = |x: usize, y: usize, from: usize| {
        let q = near[from];
        if dist2(q, x, y) < dist2(near[y * w + x], x, y) {
            near[y * w + x] = q;
        }
    };
    for down in [true, false] {
        for row in 1..h {
            let (y, prev) = if down { (row, row - 1) } else { (h - 1 - row, h - row) };
            for x in 0..w {
                take(x, y, prev * w + x);
                if x > 0 {
                    take(x, y, prev * w + x - 1);
                    take(x, y, y * w + x - 1);
                }
                if x + 1 < w {
                    take(x, y, prev * w + x + 1);
                }
            }
            for x in (0..w - 1).rev() {
                take(x, y, y * w + x + 1);
            }
        }
    }
    // Above zero in the area wanted.
    let value = |x: usize, y: usize| {
        let far = dist2(near[y * w + x], x, y).sqrt() as f64;
        reach - if inside[y * w + x] { -far } else { far }
    };

    // The line where that is zero, cell by cell (marching squares), the area on its left.
    let g: Vec<f64> = (0..w * h).map(|i| value(i % w, i / w)).collect();
    let mut next = std::collections::HashMap::new();
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            // Corners in order round the cell, and the grid line leading from each to the next.
            let c = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)].map(|(x, y)| g[y * w + x] > 0.0);
            if c == [c[0]; 4] {
                continue;
            }
            let side = [(y * w + x) * 2, (y * w + x + 1) * 2 + 1, ((y + 1) * w + x) * 2, (y * w + x) * 2 + 1];
            let on: Vec<usize> = (0..4).filter(|&i| c[i] && !c[(i + 1) % 4]).collect();
            let off: Vec<usize> = (0..4).filter(|&i| !c[i] && c[(i + 1) % 4]).collect();
            for &i in &on {
                // Each corner by itself where two opposite ones are in.
                let j = if off.len() == 1 { off[0] } else { (i + 3) % 4 };
                next.insert(side[i], side[j]);
            }
        }
    }
    let point = |s: usize| {
        let (i, up) = (s / 2, s % 2);
        let (x, y) = (i % w, i / w);
        let (a, b) = (g[i], g[if up == 1 { i + w } else { i + 1 }]);
        let t = a / (a - b);
        origin + kurbo::Vec2::new(x as f64 + if up == 0 { t } else { 0.0 }, y as f64 + if up == 1 { t } else { 0.0 }) * cell
    };
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut line = BezPath::new();
    for s in starts {
        let mut at = s;
        while let Some(to) = next.remove(&at) {
            if at == s {
                line.move_to(point(s));
            } else {
                line.line_to(point(at));
            }
            at = to;
        }
        if at == s && !matches!(line.elements().last(), None | Some(PathEl::ClosePath)) {
            line.close_path();
        }
    }
    Some(crate::fit::curves(line, (d.abs() * 0.003).max(cell * 0.1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{ParamCurve as _, ParamCurveNearest as _, Rect};

    /// How far the points of `line` are, at worst, from lying `d` away from `path`.
    fn error(line: &BezPath, path: &BezPath, d: f64) -> f64 {
        let far = |p: Point| path.segments().map(|s| s.nearest(p, 1e-6).distance_sq).fold(f64::MAX, f64::min).sqrt();
        line.segments().flat_map(|s| (0..8).map(move |k| s.eval(k as f64 / 8.0))).map(|p| (far(p) - d).abs()).fold(0.0, f64::max)
    }

    #[test]
    fn measured_offsets_match_exact_ones() {
        // A ring: a square with a square hole.
        let mut ring = Rect::new(0.0, 0.0, 200.0, 100.0).to_path(0.1);
        ring.extend(Rect::new(60.0, 20.0, 140.0, 80.0).to_path(0.1).reverse_subpaths());
        let pi = std::f64::consts::PI;
        for even_odd in [false, true] {
            let out = offset(&ring, 10.0, even_odd).unwrap();
            let exact = 220.0 * 120.0 - (4.0 - pi) * 100.0 - 60.0 * 40.0;
            assert!((out.area().abs() / exact - 1.0).abs() < 0.002, "{} {exact}", out.area());
            let e = error(&out, &ring, 10.0);
            // Half a grid cell: the tips of sharp inside corners are clipped by that much at most.
            assert!(e < 10.0 / 24.0 / 2.0 && out.elements().len() < 60, "off by {e}, {} elements", out.elements().len());
            let inn = offset(&ring, -5.0, even_odd).unwrap();
            let exact = 190.0 * 90.0 - (90.0 * 70.0 - (4.0 - pi) * 25.0);
            assert!((inn.area().abs() / exact - 1.0).abs() < 0.002, "{} {exact}", inn.area());
        }
        // Shrunk to nothing; overlapping pieces are one area; too fine for the grid.
        assert!(offset(&ring, -40.0, true).unwrap().elements().is_empty());
        let mut two = Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        two.extend(Rect::new(60.0, 0.0, 160.0, 100.0).to_path(0.1));
        assert!((offset(&two, -30.0, false).unwrap().area().abs() - 4000.0).abs() < 10.0);
        assert!(offset(&two, 0.01, false).is_none());
    }
}
