//! Centreline tracing: line art, technical drawings and handwriting traced
//! down the middle of each stroke (open curves with an outline), not round
//! its edges. Thinning (Zhang-Suen), then walking the skeleton, then fitting
//! curves.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::bitmap::{Bitmap, luminance};
use curvexa_core::{Color, Fill, Geometry, Shape, Stroke};
use kurbo::{Affine, BezPath};

/// Skeleton of the dark pixels: one pixel wide, same topology.
fn thin(mask: &mut [bool], w: usize, h: usize) {
    let at = |m: &[bool], x: isize, y: isize| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && m[y as usize * w + x as usize];
    loop {
        let mut changed = false;
        for pass in 0..2 {
            let mut gone = vec![];
            for y in 0..h as isize {
                for x in 0..w as isize {
                    if !mask[y as usize * w + x as usize] {
                        continue;
                    }
                    // Neighbours P2..P9 clockwise from north.
                    let n = [at(mask, x, y - 1), at(mask, x + 1, y - 1), at(mask, x + 1, y), at(mask, x + 1, y + 1), at(mask, x, y + 1), at(mask, x - 1, y + 1), at(mask, x - 1, y), at(mask, x - 1, y - 1)];
                    let b = n.iter().filter(|v| **v).count();
                    let a = (0..8).filter(|&i| !n[i] && n[(i + 1) % 8]).count();
                    let (c1, c2) = if pass == 0 { (n[0] && n[2] && n[4], n[2] && n[4] && n[6]) } else { (n[0] && n[2] && n[6], n[0] && n[4] && n[6]) };
                    if (2..=6).contains(&b) && a == 1 && !c1 && !c2 {
                        gone.push(y as usize * w + x as usize);
                    }
                }
            }
            changed |= !gone.is_empty();
            for i in gone {
                mask[i] = false;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Chains of skeleton pixels between ends and junctions (and closed loops).
fn chains(mask: &[bool], w: usize, h: usize) -> Vec<Vec<(usize, usize)>> {
    let on = |x: isize, y: isize| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && mask[y as usize * w + x as usize];
    let nbrs = |x: usize, y: usize| -> Vec<(usize, usize)> {
        let mut v = vec![];
        for (dx, dy) in [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)] {
            let (nx, ny) = (x as isize + dx, y as isize + dy);
            if on(nx, ny) {
                v.push((nx as usize, ny as usize));
            }
        }
        v
    };
    let key = |a: (usize, usize), b: (usize, usize)| if a < b { (a, b) } else { (b, a) };
    let mut used: std::collections::HashSet<((usize, usize), (usize, usize))> = Default::default();
    let mut out = vec![];
    let nodes: Vec<(usize, usize)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| mask[y * w + x]).collect();
    let degree = |p: (usize, usize)| nbrs(p.0, p.1).len();
    // Walk from every end and junction, then whatever is left (loops).
    let mut starts: Vec<(usize, usize)> = nodes.iter().copied().filter(|&p| degree(p) != 2).collect();
    starts.extend(nodes.iter().copied().filter(|&p| degree(p) == 2));
    for s in starts {
        for first in nbrs(s.0, s.1) {
            if used.contains(&key(s, first)) {
                continue;
            }
            let mut chain = vec![s, first];
            used.insert(key(s, first));
            let mut cur = first;
            while degree(cur) == 2 {
                let Some(next) = nbrs(cur.0, cur.1).into_iter().find(|&n| !used.contains(&key(cur, n))) else { break };
                used.insert(key(cur, next));
                chain.push(next);
                cur = next;
                if cur == s {
                    break;
                }
            }
            out.push(chain);
        }
    }
    out
}

/// Centreline trace of the dark strokes (darker than `threshold`, 0..1).
/// `smoothing` (0..1) trades closeness for fewer nodes. Curves in pixel space.
// Limitation: stroke width is one average for the whole drawing (from ink area / skeleton length).
pub fn centreline(b: &Bitmap, threshold: f64, smoothing: f64) -> (Vec<BezPath>, f64) {
    let (w, h) = (b.w as usize, b.h as usize);
    let mut mask: Vec<bool> = b.rgba.chunks(4).map(|p| p[3] >= 128 && luminance([p[0], p[1], p[2], p[3]]) < threshold).collect();
    let ink = mask.iter().filter(|v| **v).count();
    thin(&mut mask, w, h);
    let skeleton = mask.iter().filter(|v| **v).count().max(1);
    let width = (ink as f64 / skeleton as f64).max(1.0);
    let accuracy = 0.4 + smoothing.clamp(0.0, 1.0) * 2.0;
    let mut paths = vec![];
    for chain in chains(&mask, w, h) {
        if chain.len() < 3 {
            continue;
        }
        let mut poly = BezPath::new();
        poly.move_to((chain[0].0 as f64 + 0.5, chain[0].1 as f64 + 0.5));
        for p in &chain[1..] {
            poly.line_to((p.0 as f64 + 0.5, p.1 as f64 + 0.5));
        }
        let closed = chain.first() == chain.last();
        let mut fit = kurbo::simplify::simplify_bezpath(poly, accuracy, &Default::default());
        if closed {
            fit.close_path();
        }
        paths.push(fit);
    }
    (paths, width)
}

/// Centreline trace of an image object: a group of stroked curves over it.
pub fn centreline_image(image: &Shape, threshold: f64, smoothing: f64) -> Result<Shape, String> {
    let Geometry::Image { w, h, .. } = &image.geometry else { return Err("not a bitmap".into()) };
    let b = Bitmap::of(image).ok_or("the bitmap could not be read")?;
    let (paths, width) = centreline(&b, threshold, smoothing);
    let (sx, sy) = (w / b.w as f64, h / b.h as f64);
    // Stroke width in page units: the transform's scale times the pixel size.
    let c = image.transform.as_coeffs();
    let scale = (c[0] * c[3] - c[1] * c[2]).abs().sqrt() * (sx * sy).sqrt();
    let kids: Vec<Shape> = paths
        .into_iter()
        .map(|p| {
            let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
            s.fill = Fill::None;
            let mut st = Stroke::solid(Color::BLACK, width * scale);
            (st.cap, st.join) = (curvexa_core::Cap::Round, curvexa_core::Join::Round);
            s.stroke = Some(st);
            s
        })
        .collect();
    let mut g = Shape::new(Geometry::Group(kids), image.transform * Affine::scale_non_uniform(sx, sy));
    g.stroke = None;
    Ok(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    #[test]
    fn a_thick_cross_becomes_two_lines() {
        // A plus sign drawn 5 px thick on white.
        let (w, h) = (60u32, 60u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                if ((28..33).contains(&x) && (10..50).contains(&y)) || ((28..33).contains(&y) && (10..50).contains(&x)) {
                    let i = ((y * w + x) * 4) as usize;
                    rgba[i..i + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        }
        let (paths, width) = centreline(&Bitmap { w, h, rgba }, 0.5, 0.3);
        assert!((3.5..7.0).contains(&width), "{width}");
        // Four arms from the middle (or two lines), together spanning the cross.
        assert!((2..=6).contains(&paths.len()), "{}", paths.len());
        let all = paths.iter().fold(kurbo::Rect::new(30.0, 30.0, 30.0, 30.0), |r, p| r.union(p.bounding_box()));
        assert!(all.width() > 32.0 && all.height() > 32.0, "{all:?}");
    }
}
