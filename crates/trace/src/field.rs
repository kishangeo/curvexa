//! The area of a picture round a point, up to the lines drawn in it: a field of a scanned or
//! pasted diagram, a grain in a micrograph.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::Bitmap;
use crate::outline::{Preset, TraceOptions, preset, trace};
use kurbo::BezPath;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};

/// The pixels next to `i` in a picture `w` wide of `n` pixels.
fn next(i: usize, w: usize, n: usize) -> impl Iterator<Item = usize> {
    [(i >= w).then(|| i - w), (i + w < n).then(|| i + w), (i % w > 0).then(|| i - 1), (i % w + 1 < w).then(|| i + 1)].into_iter().flatten()
}

/// How far each pixel that is `inside` is from one that is not, in thirds of a pixel; `edge`:
/// from the picture's edge too.
fn far(inside: impl Fn(usize) -> bool, w: usize, h: usize, edge: bool) -> Vec<u16> {
    const NO: u16 = u16::MAX / 2;
    let mut d: Vec<u16> = (0..w * h).map(|i| if inside(i) { NO } else { 0 }).collect();
    let out = if edge { 0 } else { NO };
    let at = |d: &[u16], x: isize, y: isize| if x < 0 || y < 0 || x >= w as isize || y >= h as isize { out } else { d[y as usize * w + x as usize] };
    for back in [false, true] {
        for k in 0..w * h {
            let (i, s) = if back { (w * h - 1 - k, 1) } else { (k, -1) };
            if d[i] > 0 {
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                let near = [(s, 0, 3), (0, s, 3), (s, s, 4), (-s, s, 4)].map(|(dx, dy, c)| at(&d, x + dx, y + dy) + c);
                d[i] = near.into_iter().fold(d[i], u16::min).min(NO);
            }
        }
    }
    d
}

/// Numbers the connected pieces of the pixels that are `inside`, from `first`; `(piece of each pixel or 0, sizes)`.
fn pieces(inside: impl Fn(usize) -> bool, w: usize, n: usize, first: u32) -> (Vec<u32>, Vec<usize>) {
    let (mut of, mut sizes, mut todo) = (vec![0; n], vec![], vec![]);
    for i in 0..n {
        if of[i] > 0 || !inside(i) {
            continue;
        }
        let id = first + sizes.len() as u32;
        let mut size = 0;
        of[i] = id;
        todo.push(i);
        while let Some(i) = todo.pop() {
            size += 1;
            for j in next(i, w, n) {
                if of[j] == 0 && inside(j) {
                    of[j] = id;
                    todo.push(j);
                }
            }
        }
        sizes.push(size);
    }
    (of, sizes)
}

/// The area round `at` (pixels) whose colours are within `tolerance` (0..1) of the one there. Openings in its
/// border narrower than `gap` pixels, as between the dashes of a line, are closed. It goes out to the middle of
/// the lines round it, and over the letters and ticks in it.
pub fn field(b: &Bitmap, at: (f64, f64), tolerance: f64, gap: f64) -> Option<BezPath> {
    let (w, h) = (b.w as usize, b.h as usize);
    let n = w * h;
    let (x, y) = (at.0.floor() as isize, at.1.floor() as isize);
    if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
        return None;
    }
    let rgb = |i: usize| [b.rgba[i * 4], b.rgba[i * 4 + 1], b.rgba[i * 4 + 2]];
    // The most common colour near the point, which may be on a letter.
    let near: Vec<(isize, usize)> = (-6..=6).flat_map(|dy| (-6..=6).map(move |dx| (dx, dy))).filter(|(dx, dy)| (0..w as isize).contains(&(x + dx)) && (0..h as isize).contains(&(y + dy))).map(|(dx, dy)| (dx * dx + dy * dy, (y + dy) as usize * w + (x + dx) as usize)).collect();
    let mut seen: HashMap<[u8; 3], Vec<usize>> = HashMap::new();
    for (_, i) in &near {
        seen.entry(rgb(*i).map(|c| c / 24)).or_default().push(*i);
    }
    let most = seen.into_iter().max_by_key(|(k, v)| (v.len(), *k))?.1;
    let colour = [0, 1, 2].map(|c| most.iter().map(|&i| rgb(i)[c] as i32).sum::<i32>() / most.len() as i32);
    let limit = (tolerance * 255.0) as i32;
    let free: Vec<bool> = (0..n).map(|i| rgb(i).iter().zip(colour).all(|(&a, c)| (a as i32 - c).abs() <= limit)).collect();
    let start = near.iter().filter(|(_, i)| free[*i]).min()?.1;

    // Fields are where there is more room than a gap; narrow parts then go to the field they widen into
    // (a watershed), so a dashed line parts two fields right along its dashes. Specks in letters are no fields.
    let room = far(|i| free[i], w, h, true);
    let closed = (gap * 1.5) as u16;
    // From between letters or in a corner, the way to where it is wide, by the widest way.
    let (mut widest, mut been) = (start, vec![false; n]);
    let (mut todo, mut left) = (BinaryHeap::from([(room[start], start)]), 1000 + (gap * gap * 50.0) as usize);
    been[start] = true;
    while let Some((r, i)) = todo.pop().filter(|_| left > 0 && room[widest] <= closed) {
        left -= 1;
        if r > room[widest] {
            widest = i;
        }
        for j in next(i, w, n).filter(|&j| free[j]) {
            if !std::mem::replace(&mut been[j], true) {
                todo.push((room[j], j));
            }
        }
    }
    let start = widest;
    let half = closed.min(room[start] - 1);
    let square = (half as f64 / 3.0).powi(2);
    let (mut of, sizes) = pieces(|i| room[i] > half, w, n, 1);
    let mine = of[start];
    for p in of.iter_mut().filter(|p| **p > 0 && **p != mine) {
        if (sizes[*p as usize - 1] as f64) < 10.0 * square {
            *p = 0;
        }
    }
    let mut todo = BinaryHeap::new();
    let mut order = 0u32;
    let mut spread = |i: usize, of: &mut [u32], todo: &mut BinaryHeap<(u16, Reverse<u32>, usize)>| {
        for j in next(i, w, n) {
            if of[j] == 0 && free[j] {
                of[j] = of[i];
                order += 1;
                todo.push((room[j], Reverse(order), j));
            }
        }
    };
    for i in 0..n {
        if of[i] > 0 && room[i] > half {
            spread(i, &mut of, &mut todo);
        }
    }
    while let Some((.., i)) = todo.pop() {
        spread(i, &mut of, &mut todo);
    }
    // Closed-in bits: small ones are the holes of letters.
    let (rest, sizes_) = pieces(|i| free[i] && of[i] == 0, w, n, 1);
    for i in 0..n {
        if rest[i] > 0 && sizes_[rest[i] as usize - 1] as f64 >= (16.0 * square).max(16.0) {
            of[i] = u32::MAX;
        }
    }

    // Then all fields grow over the lines and letters between them, and meet in the middle. Not over what is
    // too wide to be a line.
    let wide = (gap * 1.5).max(8.0) as u16 * 3;
    let deep = far(|i| !free[i], w, h, false);
    let reach = far(|i| deep[i] <= wide, w, h, false);
    let thin = |i: usize| free[i] || reach[i] > wide;
    let mut todo: VecDeque<(usize, u16)> = (0..n).filter(|&i| of[i] > 0).map(|i| (i, 0)).collect();
    while let Some((i, steps)) = todo.pop_front() {
        for j in next(i, w, n) {
            // One pixel into wide things: their soft edge.
            if of[j] == 0 && (thin(j) && steps < wide / 3 || steps == 0) {
                of[j] = of[i];
                todo.push_back((j, if thin(j) { steps + 1 } else { u16::MAX }));
            }
        }
    }

    let mask = Bitmap { w: b.w, h: b.h, rgba: of.iter().flat_map(|&p| if p == mine { [0, 0, 0, 255] } else { [255; 4] }).collect() };
    let t = trace(&mask, &TraceOptions { smoothing: 0.1, stacked: false, ..preset(Preset::LineArt) }).ok()?;
    let path: BezPath = t.shapes.iter().flat_map(|s| s.to_path()).collect();
    (!path.is_empty()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Point, Shape as _};

    /// A diagram: a frame, a dashed line down the middle, a word and a box in the left field.
    #[test]
    fn fields_end_at_lines() {
        let (w, h) = (240u32, 160u32);
        let mut b = Bitmap { w, h, rgba: vec![255; (w * h * 4) as usize] };
        let mut bar = |x0: u32, y0: u32, x1: u32, y1: u32| {
            for (y, x) in (y0..y1).flat_map(|y| (x0..x1).map(move |x| (y, x))) {
                b.rgba[((y * w + x) * 4) as usize..][..3].copy_from_slice(&[0, 0, 0]);
            }
        };
        for (x0, y0, x1, y1) in [(20, 20, 220, 23), (20, 137, 220, 140), (20, 20, 23, 140), (217, 20, 220, 140), (40, 40, 80, 42), (40, 68, 80, 70), (40, 40, 42, 70), (78, 40, 80, 70)] {
            bar(x0, y0, x1, y1);
        }
        for k in 0..12 {
            bar(120, 23 + k * 10, 122, 29 + k * 10); // 4 px between dashes
        }
        for k in 0..5 {
            bar(40 + k * 8, 100, 43 + k * 8, 112); // letters
        }
        let left = field(&b, (60.0, 90.0), 0.25, 8.0).unwrap();
        let bb = left.bounding_box();
        assert!((bb.x0 - 21.5).abs() < 1.6 && (bb.x1 - 121.0).abs() < 1.6 && (bb.y0 - 21.5).abs() < 1.6 && (bb.y1 - 138.5).abs() < 1.6, "{bb:?}");
        let boxed = 38.0 * 28.0;
        assert!((left.area().abs() - (99.5 * 117.0 - boxed)).abs() < 250.0, "{}", left.area());
        assert!(left.contains(Point::new(41.5, 105.0)) && !left.contains(Point::new(60.0, 55.0)), "over the letters, not into the box");
        // On a letter: the same field. With no gaps closed it runs on between the dashes.
        assert!((field(&b, (41.0, 105.0), 0.25, 8.0).unwrap().area().abs() - left.area().abs()).abs() < 5.0);
        assert!(field(&b, (60.0, 90.0), 0.25, 0.0).unwrap().bounding_box().x1 > 200.0);
        // A wide dark thing: up to its edge only.
        let dark = field(&b, (60.0, 55.0), 0.25, 8.0).unwrap().bounding_box();
        assert!((dark.x0 - 41.0).abs() < 1.6 && (dark.x1 - 79.0).abs() < 1.6, "{dark:?}");
    }
}
