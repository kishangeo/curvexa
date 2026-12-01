//! Outline tracing (PowerTRACE-style): a bitmap turned into filled curves,
//! one colour region at a time, with presets, colour reduction, background
//! removal, merging and grouping by colour. Built on vtracer (MIT).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::bitmap::{Bitmap, border_colour, luminance, nearest, palette};
use curvexa_core::{Color, Fill, Geometry, Shape};
use kurbo::{Affine, BezPath};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    LineArt,
    Logo,
    DetailedLogo,
    Clipart,
    LowQualityImage,
    HighQualityImage,
}

pub const PRESETS: [(Preset, &str); 6] = [
    (Preset::LineArt, "Line art"),
    (Preset::Logo, "Logo"),
    (Preset::DetailedLogo, "Detailed logo"),
    (Preset::Clipart, "Clipart"),
    (Preset::LowQualityImage, "Low quality image"),
    (Preset::HighQualityImage, "High quality image"),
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
}

impl Default for TraceOptions {
    fn default() -> Self {
        preset(Preset::Logo)
    }
}

pub fn preset(p: Preset) -> TraceOptions {
    let base = TraceOptions { colours: 0, mono: false, threshold: 0.5, detail: 0.5, smoothing: 0.5, corners: 0.5, background: Background::Auto, stacked: true, merge: true, group: true };
    match p {
        Preset::LineArt => TraceOptions { mono: true, detail: 0.6, smoothing: 0.6, corners: 0.4, ..base },
        Preset::Logo => TraceOptions { colours: 8, detail: 0.5, smoothing: 0.6, corners: 0.4, ..base },
        Preset::DetailedLogo => TraceOptions { colours: 24, detail: 0.75, smoothing: 0.4, corners: 0.35, ..base },
        Preset::Clipart => TraceOptions { colours: 32, detail: 0.6, smoothing: 0.5, ..base },
        Preset::LowQualityImage => TraceOptions { colours: 16, detail: 0.25, smoothing: 0.85, corners: 0.7, background: Background::Keep, ..base },
        Preset::HighQualityImage => TraceOptions { colours: 64, detail: 0.85, smoothing: 0.3, corners: 0.6, background: Background::Keep, merge: false, ..base },
    }
}

/// A trace: the curves (pixel space, Y down), the colours used, and node count.
pub struct Traced {
    pub shapes: Vec<Shape>,
    pub colours: Vec<[u8; 3]>,
    pub nodes: usize,
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// The bitmap as it goes to the tracer: background, black and white, colour reduction.
/// Each colour channel the median of the (2r+1)² square round it.
// Limitation: plain per-pixel sort, O(r²) a pixel; a histogram median if big scans get slow.
fn median(b: &Bitmap, r: u32) -> Bitmap {
    let (w, h, r) = (b.w as i64, b.h as i64, r as i64);
    let mut out = b.clone();
    let mut win: Vec<u8> = Vec::with_capacity(((2 * r + 1) * (2 * r + 1)) as usize);
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                win.clear();
                for dy in -r..=r {
                    for dx in -r..=r {
                        let (sx, sy) = ((x + dx).clamp(0, w - 1), (y + dy).clamp(0, h - 1));
                        win.push(b.rgba[((sy * w + sx) * 4 + c) as usize]);
                    }
                }
                let mid = win.len() / 2;
                out.rgba[((y * w + x) * 4 + c) as usize] = *win.select_nth_unstable(mid).1;
            }
        }
    }
    out
}

/// Also the palette it was reduced to, if it was.
fn prepare(b: &Bitmap, o: &TraceOptions) -> (Bitmap, Option<Vec<[u8; 3]>>) {
    // Scan noise and JPEG blocks smoothed away first (median: edges stay sharp),
    // or every speck becomes a region edge.
    let r = (lerp(0.0, 2.0, o.smoothing) * (b.w.max(b.h) as f64 / 500.0).clamp(0.5, 2.0)).round() as u32;
    let mut b = if r > 0 { median(b, r) } else { b.clone() };
    // Partly transparent pixels: over white, then either kept or dropped.
    for p in b.rgba.chunks_mut(4) {
        if p[3] < 128 {
            p[3] = 0;
        } else if p[3] < 255 {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 255 * (255 - a)) / 255) as u8;
            }
            p[3] = 255;
        }
    }
    if o.mono {
        for p in b.rgba.chunks_mut(4) {
            let dark = p[3] > 0 && luminance([p[0], p[1], p[2], p[3]]) < o.threshold;
            p.copy_from_slice(if dark { &[0, 0, 0, 255] } else { &[255, 255, 255, 0] });
        }
        return (b, Some(vec![[0, 0, 0]]));
    }
    let bg = match o.background {
        Background::Keep => None,
        Background::Auto => Some(border_colour(&b)),
        Background::Colour(c) => Some(c),
    };
    let mut used = None;
    if o.colours > 0 {
        let pal = palette(&b, o.colours);
        for p in b.rgba.chunks_mut(4) {
            let c = nearest(&pal, [p[0], p[1], p[2]]);
            p[..3].copy_from_slice(&c);
        }
        // The background is the palette colour nearest it: drop that one exactly.
        if let Some(bg) = bg {
            let key = nearest(&pal, bg);
            for p in b.rgba.chunks_mut(4) {
                if p[..3] == key {
                    p[3] = 0;
                }
            }
        }
        used = Some(pal);
    } else if let Some(bg) = bg {
        b = crate::bitmap::colour_mask(&b, bg, 0.12);
    }
    (b, used)
}

/// Traces a bitmap into filled curves.
pub fn trace(b: &Bitmap, o: &TraceOptions) -> Result<Traced, String> {
    let (prep, pal) = prepare(b, o);
    if prep.rgba.chunks(4).all(|p| p[3] == 0) {
        return Ok(Traced { shapes: vec![], colours: vec![], nodes: 0 });
    }
    let quantised = o.mono || o.colours > 0;
    let config = vtracer::Config {
        color_mode: vtracer::ColorMode::Color,
        hierarchical: if o.stacked { vtracer::Hierarchical::Stacked } else { vtracer::Hierarchical::Cutout },
        filter_speckle: lerp(16.0, 1.0, o.detail).round() as usize,
        color_precision: if quantised { 8 } else { lerp(4.0, 8.0, o.detail).round() as i32 },
        layer_difference: if quantised { 1 } else { lerp(48.0, 6.0, o.detail).round() as i32 },
        mode: visioncortex::PathSimplifyMode::Spline,
        corner_threshold: lerp(30.0, 150.0, o.corners).round() as i32,
        length_threshold: lerp(3.5, 10.0, o.smoothing),
        max_iterations: 10,
        splice_threshold: 45,
        path_precision: Some(3),
    };
    let img = vtracer::ColorImage { pixels: prep.rgba.clone(), width: prep.w as usize, height: prep.h as usize };
    let svg = vtracer::convert(img, config)?;
    let mut shapes: Vec<(Shape, [u8; 3])> = vec![];
    for p in &svg.paths {
        let (d, off) = p.path.to_svg_string(true, visioncortex::PointF64::default(), Some(3));
        let Ok(path) = BezPath::from_svg(&d) else { continue };
        // vtracer gives each region its mean colour: back to the palette's.
        let mut colour = [p.color.r, p.color.g, p.color.b];
        if let Some(pal) = &pal {
            colour = nearest(pal, colour);
        }
        let mut s = Shape::new(Geometry::Path(Affine::translate((off.x, off.y)) * path), Affine::IDENTITY);
        (s.fill, s.stroke) = (Fill::Solid(Color::Rgb { r: colour[0] as f64 / 255.0, g: colour[1] as f64 / 255.0, b: colour[2] as f64 / 255.0 }), None);
        shapes.push((s, colour));
    }
    // Same-colour pieces joined into one curve, unless that would move a piece
    // under something of another colour that it lay on top of.
    if o.merge {
        let mut merged: Vec<(Shape, [u8; 3], kurbo::Rect)> = vec![];
        for (s, c) in shapes {
            let bb = s.bbox();
            let k = merged.iter().rposition(|m| m.1 == c).filter(|&k| merged[k + 1..].iter().all(|m| !m.2.overlaps(bb)));
            match k {
                Some(k) => {
                    let m = &mut merged[k];
                    if let (Geometry::Path(a), Geometry::Path(b)) = (&mut m.0.geometry, &s.geometry) {
                        a.extend(b.iter());
                    }
                    m.2 = m.2.union(bb);
                }
                None => merged.push((s, c, bb)),
            }
        }
        shapes = merged.into_iter().map(|m| (m.0, m.1)).collect();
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

/// Traces an image object: a group of curves lying exactly over it.
pub fn trace_image(image: &Shape, o: &TraceOptions) -> Result<(Shape, Traced), String> {
    let Geometry::Image { w, h, .. } = &image.geometry else { return Err("not a bitmap".into()) };
    let b = Bitmap::of(image).ok_or("the bitmap could not be read")?;
    let t = trace(&b, o)?;
    let fit = Affine::scale_non_uniform(w / b.w as f64, h / b.h as f64);
    let mut g = Shape::new(Geometry::Group(t.shapes.clone()), image.transform * fit);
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
}
