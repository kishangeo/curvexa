//! Tracing: a bitmap turned into filled curves, one colour region at a time, with presets, colour reduction,
//! background removal, merging and grouping by colour. The areas and their exact edges are found in `regions`, the
//! curves along them in `smooth`; for a centreline trace the strokes come from `centreline`.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::bitmap::{Bitmap, luminance, nearest};
use crate::centreline;
use crate::regions::{self, Border, Picture, Px, Regions, processors, spread};
use crate::smooth::{Chain, Line, Smooth};
use curvexa_core::{Cap, Color, Fill, Geometry, Join, Shape, Stroke};
use kurbo::{Affine, BezPath, ParamCurve, PathEl, Point, Vec2};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    LineArt,
    Logo,
    DetailedLogo,
    Clipart,
    LowQualityImage,
    HighQualityImage,
    /// Down the middle of each line: diagrams and charts in colour.
    Technical,
    /// Down the middle of each line: pen drawings and handwriting in black.
    LineDrawing,
}

pub const PRESETS: [(Preset, &str); 8] = [
    (Preset::LineArt, "Line art"),
    (Preset::Logo, "Logo"),
    (Preset::DetailedLogo, "Detailed logo"),
    (Preset::Clipart, "Clipart"),
    (Preset::LowQualityImage, "Low quality image"),
    (Preset::HighQualityImage, "High quality image"),
    (Preset::Technical, "Technical illustration (centreline)"),
    (Preset::LineDrawing, "Line drawing (centreline)"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Background {
    Keep,
    /// The colour round the border is left out.
    Auto,
    /// This colour is left out.
    Colour([u8; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TraceOptions {
    /// At most this many colours (0 = as many as the detail setting finds).
    pub colours: u32,
    /// Black and white only: pixels darker than `threshold` (0..1) are traced.
    pub mono: bool,
    pub threshold: f64,
    /// 0..1: higher keeps smaller specks and finer colour steps.
    pub detail: f64,
    /// 0..1: higher gives smoother, simpler curves.
    pub smoothing: f64,
    /// 0..1: higher rounds more corners off.
    pub corners: f64,
    pub background: Background,
    /// Stacked (shapes lie on top of each other) rather than cut out (no overlap).
    pub stacked: bool,
    /// One curve per colour.
    pub merge: bool,
    /// A group per colour.
    pub group: bool,
    /// Lines down the middle of each stroke; only dots and solid parts as filled shapes.
    pub centreline: bool,
}

impl Default for TraceOptions {
    fn default() -> Self {
        preset(Preset::Logo)
    }
}

pub fn preset(p: Preset) -> TraceOptions {
    let base = TraceOptions { colours: 0, mono: false, threshold: 0.5, detail: 0.5, smoothing: 0.5, corners: 0.5, background: Background::Auto, stacked: true, merge: true, group: true, centreline: false };
    match p {
        Preset::LineArt => TraceOptions { mono: true, detail: 0.6, smoothing: 0.6, corners: 0.4, ..base },
        Preset::Logo => TraceOptions { colours: 8, detail: 0.5, smoothing: 0.6, corners: 0.4, ..base },
        Preset::DetailedLogo => TraceOptions { colours: 24, detail: 0.75, smoothing: 0.4, corners: 0.35, ..base },
        Preset::Clipart => TraceOptions { colours: 32, detail: 0.6, smoothing: 0.5, ..base },
        Preset::LowQualityImage => TraceOptions { colours: 16, detail: 0.25, smoothing: 0.85, corners: 0.7, background: Background::Keep, ..base },
        Preset::HighQualityImage => TraceOptions { colours: 64, detail: 0.85, smoothing: 0.3, corners: 0.6, background: Background::Keep, merge: false, ..base },
        Preset::Technical => TraceOptions { colours: 16, detail: 0.6, smoothing: 0.5, corners: 0.3, merge: false, centreline: true, ..base },
        Preset::LineDrawing => TraceOptions { mono: true, detail: 0.5, smoothing: 0.6, corners: 0.4, merge: false, centreline: true, ..base },
    }
}

/// A trace: the curves (pixel space, Y down), the colours used, and node count.
pub struct Traced {
    pub shapes: Vec<Shape>,
    pub colours: Vec<[u8; 3]>,
    pub nodes: usize,
}

impl Traced {
    /// Its numbers, for the status line.
    pub fn note(&self) -> String {
        let many = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        format!("{}, {}, {}", many(self.shapes.len(), "curve"), many(self.colours.len(), "colour"), many(self.nodes, "node"))
    }
}

/// A rough grain smoothed away: each pixel the mean of those round it that are much like it, so that edges stay.
fn degrain(b: &Bitmap, noise: f64) -> Bitmap {
    let (w, h) = (b.w as i64, b.h as i64);
    let mut out = b.clone();
    let near = (3.0 * noise * 1.7) as i32;
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let c = &b.rgba[i..i + 4];
            let (mut sum, mut n) = ([0u32; 3], 0);
            for v in (y - 2).max(0)..=(y + 2).min(h - 1) {
                for u in (x - 2).max(0)..=(x + 2).min(w - 1) {
                    let q = &b.rgba[((v * w + u) * 4) as usize..][..4];
                    if q[3] == c[3] && (0..3).map(|k| (q[k] as i32 - c[k] as i32).abs()).sum::<i32>() < near * 2 {
                        (0..3).for_each(|k| sum[k] += q[k] as u32);
                        n += 1;
                    }
                }
            }
            (0..3).for_each(|k| out.rgba[i + k] = ((sum[k] + n / 2) / n) as u8);
        }
    }
    out
}

/// An area's outer edge and the edges of its holes, each a chain of borders with the area on their left.
struct Ring {
    parts: Vec<(usize, bool)>,
    /// What it encloses, in pixels.
    size: f64,
    hole: bool,
}

/// The edges of area `a`, from its borders.
fn rings(a: u32, of: &[u32], borders: &[Border]) -> Vec<Ring> {
    let mut from: HashMap<(u32, u32), Vec<(usize, bool)>> = HashMap::new();
    let mut out = vec![];
    let ring = |parts: Vec<(usize, bool)>| {
        // With the area on the left, and y down, its outside runs backward.
        let turn: f64 = parts.iter().map(|&(k, on)| borders[k].turn() * if on { 1.0 } else { -1.0 }).sum();
        Ring { parts, size: turn.abs(), hole: turn > 0.0 }
    };
    for &k in of {
        let k = k as usize;
        let on = borders[k].left == a;
        if borders[k].open {
            from.entry(if on { borders[k].from } else { borders[k].to }).or_default().push((k, on));
        } else {
            out.push(ring(vec![(k, on)]));
        }
    }
    let mut starts: Vec<(u32, u32)> = from.keys().copied().collect();
    starts.sort_unstable();
    for s in starts {
        while let Some(first) = from.get_mut(&s).and_then(|v| v.pop()) {
            let mut parts = vec![first];
            loop {
                let (k, on) = parts[parts.len() - 1];
                let b = &borders[k];
                let at = if on { b.to } else { b.from };
                if at == s {
                    break;
                }
                let way = if on { b.steps[b.steps.len() - 1] } else { (b.steps[0] + 2) % 4 };
                // Round the area's own corner: left first.
                let leaves = |&(k, on): &(usize, bool)| { let b = &borders[k]; if on { b.steps[0] } else { (b.steps[b.steps.len() - 1] + 2) % 4 } };
                let Some(next) = from.get_mut(&at).and_then(|v| {
                    let i = (0..v.len()).min_by_key(|&i| (leaves(&v[i]) + 5 - way) % 4)?;
                    Some(v.swap_remove(i))
                }) else { break };
                parts.push(next);
            }
            out.push(ring(parts));
        }
    }
    out
}

/// `path` moved a little to its right, where another shape lies over it, so that nothing shows between them.
/// Its ends stay.
fn under(path: &BezPath, by: f64, room: impl Fn(Point) -> bool) -> BezPath {
    let closed = matches!(path.elements().last(), Some(PathEl::ClosePath));
    let mut segs: Vec<kurbo::CubicBez> = path.segments().map(|s| s.to_cubic()).filter(|c| (c.p3 - c.p0).hypot() + (c.p1 - c.p0).hypot() > 1e-9).collect();
    if segs.is_empty() {
        return path.clone();
    }
    if !closed {
        // Up to the full way in over the first and last bit.
        for last in [false, true] {
            let k = if last { segs.len() - 1 } else { 0 };
            let c = segs[k];
            let len = (c.p3 - c.p0).hypot();
            if len > 6.0 {
                let t = 1.5 / len;
                let t = if last { 1.0 - t } else { t };
                segs[k] = c.subsegment(0.0..t);
                segs.insert(k + 1, c.subsegment(t..1.0));
            }
        }
    }
    let n = segs.len();
    let unit = |v: Vec2| if v.hypot() > 1e-9 { v / v.hypot() } else { Vec2::ZERO };
    let way = |c: &kurbo::CubicBez, end: bool| {
        let (a, b, c, d) = if end { (c.p3, c.p2, c.p1, c.p0) } else { (c.p0, c.p1, c.p2, c.p3) };
        let v = [b - a, c - a, d - a].into_iter().find(|v| v.hypot() > 1e-6).unwrap_or_default();
        unit(if end { -v } else { v })
    };
    // Knot k is before piece k.
    let moves: Vec<Vec2> = (0..=n)
        .map(|k| {
            if !closed && (k == 0 || k == n) {
                return Vec2::ZERO;
            }
            let (a, b) = (way(&segs[(k + n - 1) % n], true), way(&segs[k % n], false));
            let side = |v: Vec2| Vec2::new(-v.y, v.x);
            let m = unit(side(a) + side(b));
            let m = m / m.dot(side(b)).max(0.5);
            let p = segs[k % n].p0;
            let p = if k == n { segs[n - 1].p3 } else { p };
            m * [by, by * 0.5].into_iter().find(|d| room(p + m * (d + 0.6))).unwrap_or(by * 0.25)
        })
        .collect();
    let mut out = BezPath::new();
    out.move_to(segs[0].p0 + moves[0]);
    for (k, c) in segs.iter().enumerate() {
        let (a, b) = (moves[k], moves[k + 1]);
        let line = (c.p1 - c.p0).cross(c.p3 - c.p0).abs() + (c.p2 - c.p0).cross(c.p3 - c.p0).abs() < 1e-6;
        if line { out.line_to(c.p3 + b) } else { out.curve_to(c.p1 + a, c.p2 + b, c.p3 + b) }
    }
    if closed {
        out.close_path();
    }
    out
}

/// Traces a bitmap into filled curves.
pub fn trace(b: &Bitmap, o: &TraceOptions) -> Result<Traced, String> {
    let none = Traced { shapes: vec![], colours: vec![], nodes: 0 };
    if b.w == 0 || b.h == 0 {
        return Ok(none);
    }
    let mut pic = Picture::of(b);
    let mut noise = pic.noise();
    if noise.0 > 5.0 {
        pic = Picture::of(&degrain(b, noise.0));
        noise = pic.noise();
    }
    let mut found: Vec<(Px, bool)> = vec![([0; 4], false)];
    found.extend(regions::colours(&pic, if o.mono { 48 } else { o.colours as usize }, if o.mono { 1.0 } else { o.detail }, noise, !o.mono));
    let cols: Vec<Px> = found.iter().map(|c| c.0).collect();
    let rgb = |c: Px| [c[0], c[1], c[2]];
    let speck = 30.0 * (1.0 - o.detail).max(0.0).powf(2.6) * (1.0 + noise.0 / 6.0 + noise.1);
    let to = |rim: &[usize]| -> Vec<u16> {
        if o.mono {
            return cols.iter().map(|c| (c[3] > 0 && luminance(*c) < o.threshold) as u16).collect();
        }
        let drop = match o.background {
            Background::Keep => None,
            // Paper goes round the drawing; a picture that runs to its edges has none.
            Background::Auto => (0..cols.len()).max_by_key(|&k| rim[k]).filter(|&k| rim[k] * 3 >= rim.iter().sum::<usize>() * 2),
            Background::Colour(c) => {
                let c = nearest(&cols[1..].iter().map(|&c| rgb(c)).collect::<Vec<_>>(), c);
                cols.iter().position(|&k| k[3] > 0 && rgb(k) == c)
            }
        };
        (0..cols.len()).map(|k| if Some(k) == drop { regions::NONE } else { k as u16 }).collect()
    };
    // Limitation: pictures over 4 million pixels as they are; their lines are seldom a pixel wide.
    let soft = pic.soft();
    let scale = if soft && b.w as usize * b.h as usize <= 4_000_000 { 2 } else { 1 };
    if scale > 1 {
        pic = pic.larger(scale);
    }
    let k = scale as f64;
    let r = Regions::new(&pic, &found, to, speck * k * k, noise, scale);
    let borders = r.borders();
    let fit = Smooth { tol: (0.1 + 1.2 * o.smoothing.clamp(0.0, 1.0).powi(3)) * (1.0 + 0.4 * noise.1) * k, corners: o.corners, steps: !soft, blur: 0.55 * k * (1.0 + 0.5 * noise.1) };
    let fill = if o.centreline { centreline::fills(&r, k) } else { vec![] };
    let stroke = |k: u32| o.centreline && r.areas[k as usize].0 != regions::NONE && !fill[k as usize];
    let seen = |k: u32| r.areas[k as usize].0 != regions::NONE && !stroke(k);
    let wanted = |b: &Border| seen(b.left) || seen(b.right);

    // Each border as points sorted into stretches, on all processors.
    let many = processors().min(borders.len().div_ceil(16));
    let chains: Vec<Option<Chain>> = spread(borders.len(), many, &|k| {
        let b = &borders[k];
        (wanted(b) && b.left != 0 && b.right != 0).then(|| Chain::new(r.edge(&pic, b), !b.open, &fit))
    });
    // Where three or more areas meet: where their edges, drawn on, come together.
    let mut meet: HashMap<(u32, u32), Vec<Line>> = HashMap::new();
    for (b, c) in borders.iter().zip(&chains).filter(|b| b.0.open) {
        for (at, last) in [(b.from, false), (b.to, true)] {
            meet.entry(at).or_default().extend(c.as_ref().and_then(|c| c.end(last)));
        }
    }
    let (w, h) = (r.w as f64, r.h as f64);
    let nodes: HashMap<(u32, u32), Point> = meet
        .into_iter()
        .map(|(at, lines)| {
            let o = Point::new(at.0 as f64, at.1 as f64);
            // The picture's rim holds what is on it.
            let rim = [(o.x == 0.0 || o.x == w, Vec2::new(0.0, 1.0)), (o.y == 0.0 || o.y == h, Vec2::new(1.0, 0.0))];
            let rims = rim.iter().filter(|r| r.0).map(|r| (Line { at: o, way: r.1 }, 1e4));
            // The least sum of squares of the distances from the lines, and a little from where the pixels meet.
            let (mut a, mut b, mut c, mut v) = (0.03, 0.0, 0.03, Vec2::ZERO);
            for (l, m) in lines.iter().map(|l| (*l, 1.0)).chain(rims) {
                let n = Vec2::new(-l.way.y, l.way.x);
                let d = n.dot(l.at - o) * m;
                (a, b, c) = (a + n.x * n.x * m, b + n.x * n.y * m, c + n.y * n.y * m);
                v += n * d;
            }
            let det = a * c - b * b;
            let v = Vec2::new((v.x * c - v.y * b) / det, (v.y * a - v.x * b) / det);
            let p = if v.hypot() < 1.6 { o + v } else { o };
            // On the rim exactly.
            (at, Point::new(if rim[0].0 { o.x } else { p.x }, if rim[1].0 { o.y } else { p.y }))
        })
        .collect();
    let paths = spread(borders.len(), many, &|k| {
        let b = &borders[k];
        let ends = b.open.then(|| (nodes[&b.from], nodes[&b.to]));
        match &chains[k] {
            Some(c) => c.path(ends),
            None if wanted(b) => b.square(ends),
            None => BezPath::new(),
        }
    });

    let mut of: Vec<Vec<u32>> = vec![vec![]; r.areas.len()];
    for (k, b) in borders.iter().enumerate() {
        of[b.left as usize].push(k as u32);
        of[b.right as usize].push(k as u32);
    }
    // A curve or a group for each colour, one over the other: what lies in a hole of a colour may be below it.
    let by_colour = o.group || o.merge;
    let mut parts: Vec<(u32, Vec<Ring>, f64)> = (1..r.areas.len() as u32)
        .filter(|&a| seen(a))
        .map(|a| {
            let mut rings = rings(a, &of[a as usize], &borders);
            if o.stacked && !by_colour {
                // A hole goes if all of it is filled by what lies over this.
                rings.retain(|ring| !(ring.hole && filled(a, ring, &of, &borders, &seen)));
            }
            let size = rings.iter().map(|r| if r.hole { -r.size } else { r.size }).sum();
            (a, rings, size)
        })
        .collect();
    // The largest lowest.
    let label = |a: u32| r.areas[a as usize].0;
    let mut most = vec![0.0; cols.len()];
    if by_colour {
        parts.iter().for_each(|p| most[label(p.0) as usize] += p.2);
    }
    parts.sort_by(|a, b| {
        let of = |p: u32| if by_colour { (most[label(p) as usize], label(p)) } else { (0.0, 0) };
        of(b.0).partial_cmp(&of(a.0)).unwrap().then(b.2.total_cmp(&a.2)).then(a.0.cmp(&b.0))
    });

    let mut rank = vec![0; r.areas.len()];
    parts.iter().enumerate().for_each(|(k, p)| rank[p.0 as usize] = k);
    let shapes: Vec<BezPath> = spread(parts.len(), many, &|n| {
        let (a, rings, _) = &parts[n];
        let mut path = BezPath::new();
        for ring in rings {
            for (n, &(at, on)) in ring.parts.iter().enumerate() {
                let b = &borders[at];
                let other = if on { b.right } else { b.left };
                let mut line = if on { paths[at].clone() } else { paths[at].reverse_subpaths() };
                if other != 0 && (stroke(other) || o.stacked && seen(other) && rank[other as usize] > rank[*a as usize]) {
                    line = under(&line, 0.7 * k, |p| r.area_at(p.x.floor() as isize, p.y.floor() as isize) == other);
                }
                path.extend(line.iter().skip((n > 0) as usize));
            }
            if ring.parts.len() > 1 || borders[ring.parts[0].0].open {
                path.close_path();
            }
        }
        Affine::scale(1.0 / k) * path
    });
    let mut shapes: Vec<(Shape, [u8; 3])> = parts
        .iter()
        .zip(shapes)
        .map(|(p, path)| {
            let colour = if o.mono { [0, 0, 0] } else { rgb(cols[r.areas[p.0 as usize].0 as usize]) };
            let mut s = Shape::new(Geometry::Path(path), Affine::IDENTITY);
            (s.fill, s.stroke) = (Fill::Solid(Color::Rgb { r: colour[0] as f64 / 255.0, g: colour[1] as f64 / 255.0, b: colour[2] as f64 / 255.0 }), None);
            (s, colour)
        })
        .collect();
    if o.merge {
        shapes.dedup_by(|b, a| {
            let (Geometry::Path(p), Geometry::Path(q)) = (&mut a.0.geometry, &b.0.geometry) else { return false };
            let same = a.1 == b.1;
            if same {
                p.extend(q.iter());
            }
            same
        });
    }
    if o.centreline {
        // The lines over the filled shapes.
        for l in centreline::lines(&pic, &r, &cols, &fill, o.mono, k, &fit) {
            let colour = if o.mono { [0, 0, 0] } else { rgb(l.colour) };
            let path = Affine::scale(1.0 / k) * l.path;
            let mut st = Stroke::solid(Color::Rgb { r: colour[0] as f64 / 255.0, g: colour[1] as f64 / 255.0, b: colour[2] as f64 / 255.0 }, l.width / k);
            (st.cap, st.join) = if l.square { (Cap::Butt, Join::Miter) } else { (Cap::Round, Join::Round) };
            if let Some((Shape { geometry: Geometry::Path(p), stroke: Some(before), .. }, c)) = shapes.last_mut().filter(|_| o.merge) {
                if *c == colour && (before.width, before.cap) == (st.width, st.cap) {
                    p.extend(path.iter());
                    continue;
                }
            }
            let mut s = Shape::new(Geometry::Path(path), Affine::IDENTITY);
            (s.fill, s.stroke) = (Fill::None, Some(st));
            shapes.push((s, colour));
        }
    }
    let mut colours: Vec<[u8; 3]> = vec![];
    for (_, c) in &shapes {
        if !colours.contains(c) {
            colours.push(*c);
        }
    }
    let nodes = shapes.iter().map(|(s, _)| if let Geometry::Path(p) = &s.geometry { p.elements().len() } else { 0 }).sum();
    let shapes: Vec<Shape> = if o.group && !o.merge {
        colours
            .iter()
            .map(|c| {
                let kids: Vec<Shape> = shapes.iter().filter(|s| s.1 == *c).map(|s| s.0.clone()).collect();
                let mut g = Shape::new(Geometry::Group(kids), Affine::IDENTITY);
                g.stroke = None;
                g
            })
            .collect()
    } else {
        shapes.into_iter().map(|s| s.0).collect()
    };
    Ok(Traced { shapes, colours, nodes })
}

/// Whether everything in this hole of area `a` is drawn: nothing left out.
fn filled(a: u32, hole: &Ring, of: &[Vec<u32>], borders: &[Border], seen: &dyn Fn(u32) -> bool) -> bool {
    let other = |k: usize, a: u32| if borders[k].left == a { borders[k].right } else { borders[k].left };
    let mut todo: Vec<u32> = hole.parts.iter().map(|p| other(p.0, a)).collect();
    let mut been: std::collections::HashSet<u32> = [a].into();
    while let Some(x) = todo.pop() {
        if !been.insert(x) {
            continue;
        }
        // Limitation: a hole with more than 2000 areas in it stays one; what lies under them only hides seams.
        if x == 0 || !seen(x) || been.len() > 2000 {
            return false;
        }
        todo.extend(of[x as usize].iter().map(|&k| other(k as usize, x)));
    }
    true
}

/// Traces an image object: a group of curves lying exactly over it.
pub fn trace_image(image: &Shape, o: &TraceOptions) -> Result<(Shape, Traced), String> {
    let Geometry::Image { w, h, .. } = &image.geometry else { return Err("not a bitmap".into()) };
    let b = Bitmap::of(image).ok_or("the bitmap could not be read")?;
    let t = trace(&b, o)?;
    if t.shapes.is_empty() {
        return Err("nothing stands out from the background".into());
    }
    let fit = Affine::scale_non_uniform(w / b.w as f64, h / b.h as f64);
    // (The widths of lines are the page's, not the picture's.)
    let c = (image.transform * fit).as_coeffs();
    let scale = (c[0] * c[3] - c[1] * c[2]).abs().sqrt();
    fn widths(s: &mut Shape, scale: f64) {
        match (&mut s.geometry, &mut s.stroke) {
            (Geometry::Group(kids), _) => kids.iter_mut().for_each(|k| widths(k, scale)),
            (_, Some(st)) => st.width *= scale,
            _ => {}
        }
    }
    let mut shapes = t.shapes.clone();
    shapes.iter_mut().for_each(|s| widths(s, scale));
    let mut g = Shape::new(Geometry::Group(shapes), image.transform * fit);
    g.stroke = None;
    Ok((g, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    /// A white image with a red disc and a blue square.
    fn picture() -> Bitmap {
        let (w, h) = (120u32, 80u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let (dx, dy) = (x as f64 - 35.0, y as f64 - 40.0);
                if dx * dx + dy * dy < 25.0 * 25.0 {
                    rgba[i..i + 3].copy_from_slice(&[220, 30, 30]);
                }
                if (70..110).contains(&x) && (20..60).contains(&y) {
                    rgba[i..i + 3].copy_from_slice(&[30, 60, 200]);
                }
            }
        }
        Bitmap { w, h, rgba }
    }

    #[test]
    fn logo_trace() {
        let t = trace(&picture(), &preset(Preset::Logo)).unwrap();
        // White background left out; one curve each for red and blue.
        assert_eq!(t.shapes.len(), 2, "{:?}", t.colours);
        let disc = t.shapes.iter().find(|s| matches!(s.fill, Fill::Solid(Color::Rgb { r, .. }) if r > 0.6)).unwrap();
        let b = disc.bbox();
        assert!((b.center().x - 35.0).abs() < 2.0 && (b.width() - 50.0).abs() < 3.0, "{b:?}");
        let area = disc.to_path().area().abs();
        assert!((area - std::f64::consts::PI * 625.0).abs() < 120.0, "{area}");
        // Line art: black and white only.
        let mono = trace(&picture(), &preset(Preset::LineArt)).unwrap();
        assert!(mono.colours.iter().all(|c| *c == [0, 0, 0]));
    }

    /// A picture as a scanner or an export makes it: each pixel the mean of what is in it.
    fn drawn(w: u32, h: u32, colour: impl Fn(Point) -> [u8; 3]) -> Bitmap {
        let mut rgba = vec![];
        for i in 0..w * h {
            let mut sum = [0u32; 3];
            for s in 0..64 {
                let c = colour(Point::new((i % w) as f64 + (s % 8) as f64 / 8.0 + 0.0625, (i / w) as f64 + (s / 8) as f64 / 8.0 + 0.0625));
                (0..3).for_each(|k| sum[k] += c[k] as u32);
            }
            rgba.extend([(sum[0] / 64) as u8, (sum[1] / 64) as u8, (sum[2] / 64) as u8, 255]);
        }
        Bitmap { w, h, rgba }
    }

    fn off(p: Point, a: (f64, f64), b: (f64, f64)) -> f64 {
        kurbo::ParamCurveNearest::nearest(&kurbo::Line::new(a, b), p, 1e-9).distance_sq.sqrt()
    }

    #[test]
    fn edges_are_finer_than_a_pixel_and_small_things_stay() {
        // A disc half on a square, a thin slanting line and a dot of two pixels.
        let p = drawn(160, 100, |p| {
            if p.distance(Point::new(40.3, 45.6)) < 21.4 {
                [220, 30, 30]
            } else if (45.4..90.7).contains(&p.x) && (20.2..70.6).contains(&p.y) {
                [30, 60, 200]
            } else if off(p, (100.0, 90.0), (150.0, 12.0)) < 0.7 || p.distance(Point::new(110.5, 20.5)) < 1.1 {
                [0; 3]
            } else {
                [255; 3]
            }
        });
        let t = trace(&p, &preset(Preset::Logo)).unwrap();
        assert_eq!(t.shapes.len(), 3, "{:?}", t.colours);
        let of = |red: f64, blue: f64| t.shapes.iter().find(|s| matches!(s.fill, Fill::Solid(Color::Rgb { r, b, .. }) if (r - red).abs() < 0.1 && (b - blue).abs() < 0.1)).unwrap().to_path();
        let disc = of(0.86, 0.12);
        assert!((disc.area().abs() - std::f64::consts::PI * 21.4 * 21.4).abs() < 12.0, "{}", disc.area());
        // A little less sure where three colours meet.
        for p in disc.segments().flat_map(|s| (0..8).map(move |k| s.eval(k as f64 / 8.0))) {
            let far = (p.distance(Point::new(40.3, 45.6)) - 21.4).abs();
            let meets = [24.8, 66.4].iter().any(|y| p.distance(Point::new(45.4, *y)) < 3.0);
            assert!(far < if meets { 0.9 } else { 0.25 }, "{p:?} {far}");
        }
        assert!(disc.elements().len() < 16, "{}", disc.elements().len());
        let square = of(0.12, 0.78).bounding_box();
        assert!((square.x1 - 90.7).abs() < 0.1 && (square.y0 - 20.2).abs() < 0.1 && (square.y1 - 70.6).abs() < 0.1, "{square:?}");
        // The line in one piece from end to end, and the dot.
        let thin = of(0.0, 0.0);
        let parts: Vec<_> = thin.elements().split(|e| matches!(e, PathEl::ClosePath)).filter(|e| !e.is_empty()).map(|e| BezPath::from_vec(e.to_vec()).bounding_box()).collect();
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts.iter().any(|b| b.height() > 77.0) && parts.iter().any(|b| b.center().distance(Point::new(110.5, 20.5)) < 0.3), "{parts:?}");
    }

    #[test]
    fn a_plain_picture_is_not_traced_away() {
        let b = Bitmap { w: 30, h: 20, rgba: [20, 120, 90, 255].repeat(600) };
        let image = Shape::new(Geometry::Image { w: 30.0, h: 20.0, png: b.png().into() }, Affine::IDENTITY);
        assert!(trace_image(&image, &TraceOptions::default()).is_err());
    }

    #[test]
    fn strokes_are_traced_down_the_middle() {
        // A blue line over a black frame's corner, a thin red one across it, and a dot.
        let lines = [((20.3, 80.0), (20.3, 15.6)), ((20.3, 15.6), (130.0, 15.6))];
        let p = drawn(150, 100, |p| {
            if off(p, (8.0, 60.0), (140.0, 30.0)) < 1.5 {
                [30, 60, 200]
            } else if off(p, (60.0, 90.0), (90.0, 5.0)) < 0.6 {
                [220, 30, 30]
            } else if lines.iter().any(|l| off(p, l.0, l.1) < 2.0) || p.distance(Point::new(120.0, 75.0)) < 4.0 {
                [0; 3]
            } else {
                [255; 3]
            }
        });
        let t = trace(&p, &preset(Preset::Technical)).unwrap();
        fn all(s: &[Shape]) -> Vec<Shape> {
            s.iter().flat_map(|s| if let Geometry::Group(k) = &s.geometry { all(k) } else { vec![s.clone()] }).collect()
        }
        let shapes = all(&t.shapes);
        let (strokes, dots): (Vec<_>, Vec<_>) = shapes.iter().partition(|s| s.stroke.is_some());
        assert_eq!((strokes.len(), dots.len()), (3, 1), "{:?}", strokes.iter().map(|s| s.to_path().to_svg()).collect::<Vec<_>>());
        assert!(dots[0].bbox().center().distance(Point::new(120.0, 75.0)) < 0.1);
        let check = |width: f64, of: &[((f64, f64), (f64, f64))]| {
            let s = strokes.iter().min_by(|a, b| (a.stroke.as_ref().unwrap().width - width).abs().total_cmp(&(b.stroke.as_ref().unwrap().width - width).abs())).unwrap();
            assert!((s.stroke.as_ref().unwrap().width - width).abs() < 0.2, "{width} {}", s.stroke.as_ref().unwrap().width);
            let path = s.to_path();
            for p in path.segments().flat_map(|s| (0..=4).map(move |k| s.eval(k as f64 / 4.0))) {
                assert!(of.iter().any(|l| off(p, l.0, l.1) < 0.3), "{width} {p:?} {}", path.to_svg());
            }
            for end in of.iter().flat_map(|l| [l.0, l.1]) {
                assert!(kurbo::Shape::path_segments(&path, 0.1).any(|s| kurbo::ParamCurveNearest::nearest(&s, end.into(), 1e-6).distance_sq < 2.25), "{width} {end:?} {}", path.to_svg());
            }
        };
        check(4.0, &lines);
        check(3.0, &[((8.0, 60.0), (140.0, 30.0))]);
        check(1.2, &[((60.0, 90.0), (90.0, 5.0))]);
    }
}
