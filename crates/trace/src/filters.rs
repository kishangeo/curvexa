//! Bitmap filters in CorelDRAW's families (Art Strokes, Creative, Distort,
//! Texture, Contour, Colour Transform, Camera), the tone curve and two-ink duotones.
//! Each filter takes one `amount` (its main setting, range in [`Kind::range`]).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::bitmap::Bitmap;
pub use crate::filters_extra::{canvas_texture, displace_map, mesh_grid, mesh_warp};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Charcoal,
    Pointillist,
    Watercolour,
    PenInk,
    Crystallize,
    Mosaic,
    StainedGlass,
    Vignette,
    Ripple,
    Swirl,
    Wind,
    Canvas,
    FindEdges,
    Solarize,
    Halftone,
    Sepia,
    // More, in filters_more.rs.
    Sphere,
    PinchPunch,
    Cylinder,
    ZigZag,
    Glass,
    Crayon,
    Pastels,
    Impressionist,
    SketchPad,
    Cubist,
    Scraperboard,
    GaussianBlur,
    MotionBlur,
    RadialBlur,
    ZoomBlur,
    SmartBlur,
    Diffuse,
    PhotoFilter,
    TimeMachine,
    Colorize,
    BitPlanes,
    Psychedelic,
    EdgeDetect,
    TraceContour,
    Frame,
    Scatter,
    SmokedGlass,
    GlassBlock,
    Blocks,
    Offset,
    Shear,
    Tile,
    WetPaint,
    Whirlpool,
    Median,
    Minimum,
    Maximum,
    RemoveNoise,
    DustScratch,
    UnsharpMask,
    HighPass,
    BrickWall,
    Cobblestone,
    Etching,
    Plastic,
    Stone,
    ScreenDoor,
    HistogramEqualize,
    LocalEqualize,
    AutoBalance,
    Gamma,
    Vibrance,
    DeInterlace,
    // More effects, in filters_extra.rs.
    PageCurl,
    Rotate3D,
    ConteCrayon,
    Dabble,
    PaletteKnife,
    WaterMarker,
    WavePaper,
    DirectionalSmooth,
    JaggyDespeckle,
    LowPass,
    Smooth,
    Soften,
    LensFlare,
    Lighting,
    Crafts,
    Fabric,
    KidsPlay,
    Particles,
    Vortex,
    Weather,
    BandPass,
    BumpMap,
    Displace,
    RemoveMoire,
    Sharpen,
    AdaptiveUnsharp,
    DirectionalSharpen,
    Bubbles,
    ElephantSkin,
    PlasterWall,
    ReliefSculpture,
    Alchemy,
}

/// (family, name, filter) for menus, in CorelDRAW's order.
pub const FILTERS: &[(&str, &str, Kind)] = &[
    ("Art Strokes", "Charcoal", Kind::Charcoal),
    ("Art Strokes", "Pointillist", Kind::Pointillist),
    ("Art Strokes", "Watercolour", Kind::Watercolour),
    ("Art Strokes", "Pen and Ink", Kind::PenInk),
    ("Creative", "Crystallize", Kind::Crystallize),
    ("Creative", "Mosaic", Kind::Mosaic),
    ("Creative", "Stained Glass", Kind::StainedGlass),
    ("Creative", "Vignette", Kind::Vignette),
    ("Distort", "Ripple", Kind::Ripple),
    ("Distort", "Swirl", Kind::Swirl),
    ("Distort", "Wind", Kind::Wind),
    ("Texture", "Canvas", Kind::Canvas),
    ("Contour", "Find Edges", Kind::FindEdges),
    ("Colour Transform", "Solarize", Kind::Solarize),
    ("Colour Transform", "Halftone", Kind::Halftone),
    ("Camera", "Sepia Toning", Kind::Sepia),
    ("3D Effects", "Sphere", Kind::Sphere),
    ("3D Effects", "Pinch/Punch", Kind::PinchPunch),
    ("3D Effects", "Cylinder", Kind::Cylinder),
    ("3D Effects", "Zig Zag", Kind::ZigZag),
    ("3D Effects", "Glass", Kind::Glass),
    ("Art Strokes", "Crayon", Kind::Crayon),
    ("Art Strokes", "Pastels", Kind::Pastels),
    ("Art Strokes", "Impressionist", Kind::Impressionist),
    ("Art Strokes", "Sketch Pad", Kind::SketchPad),
    ("Art Strokes", "Cubist", Kind::Cubist),
    ("Art Strokes", "Scraperboard", Kind::Scraperboard),
    ("Blur", "Gaussian Blur", Kind::GaussianBlur),
    ("Blur", "Motion Blur", Kind::MotionBlur),
    ("Blur", "Radial Blur", Kind::RadialBlur),
    ("Blur", "Zoom", Kind::ZoomBlur),
    ("Blur", "Smart Blur", Kind::SmartBlur),
    ("Camera", "Diffuse", Kind::Diffuse),
    ("Camera", "Photo Filter (warm)", Kind::PhotoFilter),
    ("Camera", "Time Machine", Kind::TimeMachine),
    ("Camera", "Colorize", Kind::Colorize),
    ("Colour Transform", "Bit Planes", Kind::BitPlanes),
    ("Colour Transform", "Psychedelic", Kind::Psychedelic),
    ("Contour", "Edge Detect", Kind::EdgeDetect),
    ("Contour", "Trace Contour", Kind::TraceContour),
    ("Creative", "Frame", Kind::Frame),
    ("Creative", "Scatter", Kind::Scatter),
    ("Creative", "Smoked Glass", Kind::SmokedGlass),
    ("Creative", "Glass Block", Kind::GlassBlock),
    ("Distort", "Blocks", Kind::Blocks),
    ("Distort", "Offset", Kind::Offset),
    ("Distort", "Shear", Kind::Shear),
    ("Distort", "Tile", Kind::Tile),
    ("Distort", "Wet Paint", Kind::WetPaint),
    ("Distort", "Whirlpool", Kind::Whirlpool),
    ("Noise", "Median", Kind::Median),
    ("Noise", "Minimum", Kind::Minimum),
    ("Noise", "Maximum", Kind::Maximum),
    ("Noise", "Remove Noise", Kind::RemoveNoise),
    ("Noise", "Dust and Scratch", Kind::DustScratch),
    ("Sharpen", "Unsharp Mask", Kind::UnsharpMask),
    ("Sharpen", "High Pass", Kind::HighPass),
    ("Texture", "Brick Wall", Kind::BrickWall),
    ("Texture", "Cobblestone", Kind::Cobblestone),
    ("Texture", "Etching", Kind::Etching),
    ("Texture", "Plastic", Kind::Plastic),
    ("Texture", "Stone", Kind::Stone),
    ("Texture", "Screen Door", Kind::ScreenDoor),
    ("Adjust", "Histogram Equalization", Kind::HistogramEqualize),
    ("Adjust", "Local Equalization", Kind::LocalEqualize),
    ("Adjust", "Auto Balance Tone", Kind::AutoBalance),
    ("Adjust", "Gamma", Kind::Gamma),
    ("Adjust", "Vibrance", Kind::Vibrance),
    ("Transform", "De-interlace", Kind::DeInterlace),
    ("3D Effects", "Page Curl", Kind::PageCurl),
    ("3D Effects", "3D Rotate", Kind::Rotate3D),
    ("Art Strokes", "Conte Crayon", Kind::ConteCrayon),
    ("Art Strokes", "Dabble", Kind::Dabble),
    ("Art Strokes", "Palette Knife", Kind::PaletteKnife),
    ("Art Strokes", "Water Marker", Kind::WaterMarker),
    ("Art Strokes", "Wave Paper", Kind::WavePaper),
    ("Blur", "Directional Smooth", Kind::DirectionalSmooth),
    ("Blur", "Jaggy Despeckle", Kind::JaggyDespeckle),
    ("Blur", "Low Pass", Kind::LowPass),
    ("Blur", "Smooth", Kind::Smooth),
    ("Blur", "Soften", Kind::Soften),
    ("Camera", "Lens Flare", Kind::LensFlare),
    ("Camera", "Lighting Effects", Kind::Lighting),
    ("Creative", "Crafts (Puzzle)", Kind::Crafts),
    ("Creative", "Fabric (Needlepoint)", Kind::Fabric),
    ("Creative", "Kid's Play (Lite Pegs)", Kind::KidsPlay),
    ("Creative", "Particles", Kind::Particles),
    ("Creative", "Vortex", Kind::Vortex),
    ("Creative", "Weather (Snow)", Kind::Weather),
    ("Custom", "Band Pass", Kind::BandPass),
    ("Custom", "Bump Map", Kind::BumpMap),
    ("Distort", "Displace", Kind::Displace),
    ("Noise", "Remove Moire", Kind::RemoveMoire),
    ("Sharpen", "Sharpen", Kind::Sharpen),
    ("Sharpen", "Adaptive Unsharp", Kind::AdaptiveUnsharp),
    ("Sharpen", "Directional Sharpen", Kind::DirectionalSharpen),
    ("Texture", "Bubbles", Kind::Bubbles),
    ("Texture", "Elephant Skin", Kind::ElephantSkin),
    ("Texture", "Plaster Wall", Kind::PlasterWall),
    ("Texture", "Relief Sculpture", Kind::ReliefSculpture),
    ("Custom", "Alchemy (brush strokes)", Kind::Alchemy),
];

impl Kind {
    /// The `amount` slider's range, default and what it means.
    pub fn range(self) -> (f64, f64, f64, &'static str) {
        match self {
            Kind::Charcoal => (0.2, 3.0, 1.0, "Strength"),
            Kind::Pointillist => (2.0, 40.0, 6.0, "Dot size (px)"),
            Kind::Watercolour => (1.0, 20.0, 4.0, "Brush size (px)"),
            Kind::PenInk => (0.2, 3.0, 1.0, "Ink"),
            Kind::Crystallize | Kind::StainedGlass => (3.0, 80.0, 14.0, "Cell size (px)"),
            Kind::Mosaic => (3.0, 80.0, 12.0, "Tile size (px)"),
            Kind::Vignette => (0.0, 1.0, 0.6, "Darkness"),
            Kind::Ripple => (1.0, 40.0, 6.0, "Height (px)"),
            Kind::Swirl => (-720.0, 720.0, 180.0, "Turn (°)"),
            Kind::Wind => (2.0, 100.0, 20.0, "Length (px)"),
            Kind::Canvas => (0.0, 1.0, 0.4, "Relief"),
            Kind::FindEdges => (0.2, 4.0, 1.0, "Strength"),
            Kind::Solarize => (0.0, 1.0, 0.5, "Level"),
            Kind::Halftone => (3.0, 40.0, 8.0, "Cell size (px)"),
            Kind::Sepia => (0.0, 1.0, 1.0, "Strength"),
            k => crate::filters_more::range(k),
        }
    }

    /// Whether `amount` is in pixels (so a preview at a smaller size scales it).
    pub fn in_pixels(self) -> bool {
        self.range().3.contains("px")
    }
}

pub(crate) fn clamp8(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

pub(crate) fn at(b: &Bitmap, x: i64, y: i64) -> [u8; 4] {
    let (x, y) = (x.clamp(0, b.w as i64 - 1) as u32, y.clamp(0, b.h as i64 - 1) as u32);
    let i = ((y * b.w + x) * 4) as usize;
    [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2], b.rgba[i + 3]]
}

pub(crate) fn lum(p: [u8; 4]) -> f64 {
    (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) / 255.0
}

/// A new bitmap of the same size, pixel by pixel from (x, y).
pub(crate) fn each(b: &Bitmap, mut f: impl FnMut(i64, i64) -> [u8; 4]) -> Bitmap {
    let mut rgba = Vec::with_capacity(b.rgba.len());
    for y in 0..b.h as i64 {
        for x in 0..b.w as i64 {
            rgba.extend(f(x, y));
        }
    }
    Bitmap { w: b.w, h: b.h, rgba }
}

/// Sobel edge strength of the luminance, 0..~1.4.
pub(crate) fn edges(b: &Bitmap) -> Vec<f64> {
    let l: Vec<f64> = b.rgba.chunks(4).map(|p| lum([p[0], p[1], p[2], p[3]])).collect();
    let (w, h) = (b.w as i64, b.h as i64);
    let g = |x: i64, y: i64| l[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    let mut out = Vec::with_capacity(l.len());
    for y in 0..h {
        for x in 0..w {
            let gx = g(x + 1, y - 1) + 2.0 * g(x + 1, y) + g(x + 1, y + 1) - g(x - 1, y - 1) - 2.0 * g(x - 1, y) - g(x - 1, y + 1);
            let gy = g(x - 1, y + 1) + 2.0 * g(x, y + 1) + g(x + 1, y + 1) - g(x - 1, y - 1) - 2.0 * g(x, y - 1) - g(x + 1, y - 1);
            out.push((gx * gx + gy * gy).sqrt() / 4.0);
        }
    }
    out
}

/// A repeatable 0..1 value for a cell (for jittered seeds).
pub(crate) fn hash(x: i64, y: i64, k: u64) -> f64 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ k.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    (h % 1_000_003) as f64 / 1_000_003.0
}

/// For each pixel, the jittered cell seed nearest it and how much nearer it
/// is than the next one (0 on a cell border).
pub(crate) fn voronoi(b: &Bitmap, size: f64) -> Vec<((i64, i64), f64)> {
    let s = size.max(2.0);
    let seed = |cx: i64, cy: i64| ((cx as f64 + hash(cx, cy, 1)) * s, (cy as f64 + hash(cx, cy, 2)) * s);
    let mut out = Vec::with_capacity((b.w * b.h) as usize);
    for y in 0..b.h as i64 {
        for x in 0..b.w as i64 {
            let (cx, cy) = ((x as f64 / s).floor() as i64, (y as f64 / s).floor() as i64);
            let (mut best, mut d1, mut d2) = ((0, 0), f64::INFINITY, f64::INFINITY);
            for j in -1..=1 {
                for i in -1..=1 {
                    let (sx, sy) = seed(cx + i, cy + j);
                    let d = (sx - x as f64).hypot(sy - y as f64);
                    if d < d1 {
                        (d2, d1, best) = (d1, d, (sx as i64, sy as i64));
                    } else if d < d2 {
                        d2 = d;
                    }
                }
            }
            out.push((best, d2 - d1));
        }
    }
    out
}

/// Box blur of radius `r` (pixels), two passes.
pub(crate) fn box_blur(b: &Bitmap, r: i64) -> Bitmap {
    let pass = |b: &Bitmap, dx: i64, dy: i64| {
        each(b, |x, y| {
            let mut s = [0f64; 4];
            for k in -r..=r {
                let p = at(b, x + k * dx, y + k * dy);
                (0..4).for_each(|c| s[c] += p[c] as f64);
            }
            s.map(|v| clamp8(v / (2 * r + 1) as f64))
        })
    };
    pass(&pass(b, 1, 0), 0, 1)
}

pub fn apply(b: &Bitmap, kind: Kind, amount: f64) -> Bitmap {
    let (w, h) = (b.w as f64, b.h as f64);
    match kind {
        Kind::Charcoal => {
            let e = edges(b);
            each(b, |x, y| {
                let i = (y * b.w as i64 + x) as usize;
                let tone = (lum(at(b, x, y)) * 4.0).round() / 4.0;
                let grain = 0.85 + 0.15 * hash(x, y / 2, 7);
                let v = (tone * grain - e[i] * amount * 1.5).clamp(0.0, 1.0) * 255.0;
                [clamp8(v), clamp8(v), clamp8(v), at(b, x, y)[3]]
            })
        }
        Kind::Pointillist => {
            let s = amount.max(2.0);
            let mut out = each(b, |x, y| [255, 255, 255, at(b, x, y)[3]]);
            let r = s * 0.75;
            let (cols, rows) = ((w / s).ceil() as i64 + 1, (h / s).ceil() as i64 + 1);
            for cy in 0..rows {
                for cx in 0..cols {
                    let (px, py) = ((cx as f64 + hash(cx, cy, 3)) * s, (cy as f64 + hash(cx, cy, 4)) * s);
                    let c = at(b, px as i64, py as i64);
                    for y in (py - r).floor() as i64..=(py + r).ceil() as i64 {
                        for x in (px - r).floor() as i64..=(px + r).ceil() as i64 {
                            if x < 0 || y < 0 || x >= b.w as i64 || y >= b.h as i64 || (x as f64 - px).hypot(y as f64 - py) > r {
                                continue;
                            }
                            let i = ((y as u32 * b.w + x as u32) * 4) as usize;
                            out.rgba[i..i + 3].copy_from_slice(&c[..3]);
                        }
                    }
                }
            }
            out
        }
        Kind::Watercolour => {
            let soft = box_blur(b, amount.round().max(1.0) as i64);
            let e = edges(&soft);
            each(&soft, |x, y| {
                let p = at(&soft, x, y);
                let i = (y * b.w as i64 + x) as usize;
                let dark = 1.0 - (e[i] * 1.2).min(0.4);
                let f = |v: u8| clamp8(((v as f64 / 255.0 * 6.0).round() / 6.0) * 255.0 * dark);
                [f(p[0]), f(p[1]), f(p[2]), p[3]]
            })
        }
        Kind::PenInk => {
            let e = edges(b);
            each(b, |x, y| {
                let i = (y * b.w as i64 + x) as usize;
                let l = lum(at(b, x, y));
                // Lines on edges, hatching in the darks, cross-hatching in the darkest.
                let hatch = (l < 0.55 && (x + y) % 5 == 0) || (l < 0.3 && (x - y).rem_euclid(5) == 0);
                let ink = e[i] * amount > 0.25 || hatch;
                let v = if ink { 0 } else { 255 };
                [v, v, v, at(b, x, y)[3]]
            })
        }
        Kind::Crystallize | Kind::StainedGlass => {
            let v = voronoi(b, amount);
            each(b, |x, y| {
                let ((sx, sy), gap) = v[(y * b.w as i64 + x) as usize];
                if kind == Kind::StainedGlass && gap < 1.5 {
                    return [20, 20, 20, at(b, x, y)[3]];
                }
                let c = at(b, sx, sy);
                [c[0], c[1], c[2], at(b, x, y)[3]]
            })
        }
        Kind::Mosaic => {
            let s = amount.max(3.0) as i64;
            each(b, |x, y| {
                let (cx, cy) = (x / s * s + s / 2, y / s * s + s / 2);
                let c = at(b, cx, cy);
                if x % s == 0 || y % s == 0 {
                    // Grout between the tiles.
                    return [clamp8(c[0] as f64 * 0.45), clamp8(c[1] as f64 * 0.45), clamp8(c[2] as f64 * 0.45), at(b, x, y)[3]];
                }
                [c[0], c[1], c[2], at(b, x, y)[3]]
            })
        }
        Kind::Vignette => {
            let (cx, cy, r) = (w / 2.0, h / 2.0, (w * w + h * h).sqrt() / 2.0);
            each(b, |x, y| {
                let d = ((x as f64 - cx).hypot(y as f64 - cy) / r).clamp(0.0, 1.0);
                let k = 1.0 - amount * d.powf(2.2);
                let p = at(b, x, y);
                [clamp8(p[0] as f64 * k), clamp8(p[1] as f64 * k), clamp8(p[2] as f64 * k), p[3]]
            })
        }
        Kind::Ripple => {
            let wave = (amount * 6.0).max(4.0);
            each(b, |x, y| {
                let dx = amount * (std::f64::consts::TAU * y as f64 / wave).sin();
                let dy = amount * (std::f64::consts::TAU * x as f64 / wave).sin();
                at(b, (x as f64 + dx).round() as i64, (y as f64 + dy).round() as i64)
            })
        }
        Kind::Swirl => {
            let (cx, cy, r) = (w / 2.0, h / 2.0, w.min(h) / 2.0);
            each(b, |x, y| {
                let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                let d = dx.hypot(dy) / r;
                if d >= 1.0 {
                    return at(b, x, y);
                }
                let a = amount.to_radians() * (1.0 - d).powi(2);
                let (sx, sy) = (cx + dx * a.cos() - dy * a.sin(), cy + dx * a.sin() + dy * a.cos());
                at(b, sx.round() as i64, sy.round() as i64)
            })
        }
        Kind::Wind => {
            let len = amount.max(1.0) as i64;
            each(b, |x, y| {
                // Light streaks blown to the right: the brightest of what lies upwind, fading.
                let mut best = at(b, x, y);
                for k in 1..=len {
                    let fade = 1.0 - k as f64 / (len + 1) as f64;
                    let q = at(b, x - k, y);
                    if lum(q) * fade > lum(best) {
                        let k = 0.5 + fade / 2.0;
                        best = [clamp8(q[0] as f64 * k), clamp8(q[1] as f64 * k), clamp8(q[2] as f64 * k), best[3]];
                    }
                }
                best
            })
        }
        Kind::Canvas => each(b, |x, y| {
            // A woven texture: crossing threads every 4 px, lit from the top left.
            let weave = ((x as f64 * 1.57).sin() * (y as f64 * 1.57).cos()) * 0.5 + (hash(x, y, 9) - 0.5) * 0.4;
            let k = 1.0 + weave * amount * 0.35;
            let p = at(b, x, y);
            [clamp8(p[0] as f64 * k), clamp8(p[1] as f64 * k), clamp8(p[2] as f64 * k), p[3]]
        }),
        Kind::FindEdges => {
            let e = edges(b);
            each(b, |x, y| {
                let v = clamp8(255.0 - e[(y * b.w as i64 + x) as usize] * amount * 1000.0);
                [v, v, v, at(b, x, y)[3]]
            })
        }
        Kind::Solarize => each(b, |x, y| {
            let p = at(b, x, y);
            let f = |v: u8| if v as f64 / 255.0 > amount { 255 - v } else { v };
            [f(p[0]), f(p[1]), f(p[2]), p[3]]
        }),
        Kind::Halftone => {
            let s = amount.max(3.0);
            each(b, |x, y| {
                // Dots on a grid turned 45°, as printing screens are.
                let (u, v) = ((x as f64 + y as f64) / std::f64::consts::SQRT_2, (y as f64 - x as f64) / std::f64::consts::SQRT_2);
                let (cu, cv) = (((u / s).floor() + 0.5) * s, ((v / s).floor() + 0.5) * s);
                let (cx, cy) = ((cu - cv) / std::f64::consts::SQRT_2, (cu + cv) / std::f64::consts::SQRT_2);
                let dark = 1.0 - lum(at(b, cx.round() as i64, cy.round() as i64));
                let r = s * 0.5 * dark.sqrt() * std::f64::consts::SQRT_2;
                let ink = (u - cu).hypot(v - cv) <= r;
                let c = if ink { 0 } else { 255 };
                [c, c, c, at(b, x, y)[3]]
            })
        }
        k @ (Kind::Sphere | Kind::PinchPunch | Kind::Cylinder | Kind::ZigZag | Kind::Glass | Kind::Crayon | Kind::Pastels | Kind::Impressionist | Kind::SketchPad | Kind::Cubist | Kind::Scraperboard | Kind::GaussianBlur | Kind::MotionBlur | Kind::RadialBlur | Kind::ZoomBlur | Kind::SmartBlur | Kind::Diffuse | Kind::PhotoFilter | Kind::TimeMachine | Kind::Colorize | Kind::BitPlanes | Kind::Psychedelic | Kind::EdgeDetect | Kind::TraceContour | Kind::Frame | Kind::Scatter | Kind::SmokedGlass | Kind::GlassBlock | Kind::Blocks | Kind::Offset | Kind::Shear | Kind::Tile | Kind::WetPaint | Kind::Whirlpool | Kind::Median | Kind::Minimum | Kind::Maximum | Kind::RemoveNoise | Kind::DustScratch | Kind::UnsharpMask | Kind::HighPass | Kind::BrickWall | Kind::Cobblestone | Kind::Etching | Kind::Plastic | Kind::Stone | Kind::ScreenDoor | Kind::HistogramEqualize | Kind::LocalEqualize | Kind::AutoBalance | Kind::Gamma | Kind::Vibrance | Kind::DeInterlace) => crate::filters_more::apply(b, k, amount),
        Kind::Sepia => each(b, |x, y| {
            let p = at(b, x, y);
            let (r, g, bl) = (p[0] as f64, p[1] as f64, p[2] as f64);
            let s = [0.393 * r + 0.769 * g + 0.189 * bl, 0.349 * r + 0.686 * g + 0.168 * bl, 0.272 * r + 0.534 * g + 0.131 * bl];
            let mix = |a: f64, b: f64| clamp8(a + (b - a) * amount);
            [mix(r, s[0]), mix(g, s[1]), mix(bl, s[2]), p[3]]
        }),
        k => crate::filters_extra::apply(b, k, amount),
    }
}

/// Bitmaps > Custom > User Defined: a 5 x 5 convolution (row by row), each
/// sum divided by `divisor` (0 = the kernel's sum, or 1 if that is 0) and
/// `offset` (0..255) added. Alpha is kept.
pub fn convolve(b: &Bitmap, kernel: &[f64; 25], divisor: f64, offset: f64) -> Bitmap {
    let sum: f64 = kernel.iter().sum();
    let div = if divisor != 0.0 { divisor } else if sum.abs() > 1e-9 { sum } else { 1.0 };
    each(b, |x, y| {
        let mut acc = [0f64; 3];
        for j in 0..5 {
            for i in 0..5 {
                let k = kernel[j * 5 + i];
                if k != 0.0 {
                    let p = at(b, x + i as i64 - 2, y + j as i64 - 2);
                    (0..3).for_each(|c| acc[c] += p[c] as f64 * k);
                }
            }
        }
        [clamp8(acc[0] / div + offset), clamp8(acc[1] / div + offset), clamp8(acc[2] / div + offset), at(b, x, y)[3]]
    })
}

/// Starting kernels for User Defined: (name, kernel).
pub const KERNELS: &[(&str, [f64; 25])] = &[
    ("Identity", [0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.]),
    ("Blur", [0., 0., 0., 0., 0., 0., 1., 1., 1., 0., 0., 1., 1., 1., 0., 0., 1., 1., 1., 0., 0., 0., 0., 0., 0.]),
    ("Sharpen", [0., 0., 0., 0., 0., 0., 0., -1., 0., 0., 0., -1., 5., -1., 0., 0., 0., -1., 0., 0., 0., 0., 0., 0., 0.]),
    ("Edge", [0., 0., 0., 0., 0., 0., -1., -1., -1., 0., 0., -1., 8., -1., 0., 0., -1., -1., -1., 0., 0., 0., 0., 0., 0.]),
    ("Emboss", [0., 0., 0., 0., 0., 0., -2., -1., 0., 0., 0., -1., 1., 1., 0., 0., 0., 1., 2., 0., 0., 0., 0., 0., 0.]),
];

/// A CorelDRAW / PHOTO-PAINT tone curve file (.crv): five blocks after a
/// 64-byte title, each 4 bytes, a big-endian u16 point count, the points
/// (two bytes each) and a 256-entry table. The first table applies to every
/// channel, the next three to red, green and blue (the fifth is not used).
pub fn read_crv(bytes: &[u8]) -> Option<[[u8; 256]; 4]> {
    if !bytes.starts_with(b"COREL") {
        return None;
    }
    let mut out = [[0u8; 256]; 4];
    let mut off = 0x40;
    for t in out.iter_mut() {
        let n = u16::from_be_bytes([*bytes.get(off + 4)?, *bytes.get(off + 5)?]) as usize;
        let at = off + 6 + 2 * n;
        t.copy_from_slice(bytes.get(at..at + 256)?);
        off = at + 256;
    }
    Some(out)
}

/// A tone curve file's tables applied: all channels, then red, green and blue.
pub fn apply_crv(b: &Bitmap, t: &[[u8; 256]; 4]) -> Bitmap {
    each(b, |x, y| {
        let p = at(b, x, y);
        [t[1][t[0][p[0] as usize] as usize], t[2][t[0][p[1] as usize] as usize], t[3][t[0][p[2] as usize] as usize], p[3]]
    })
}

/// The tone curve through `points` (input, output; 0..1, sorted by input), a smooth
/// monotone curve, applied to red, green and blue.
pub fn tone_curve(b: &Bitmap, points: &[(f64, f64)]) -> Bitmap {
    let mut pts: Vec<(f64, f64)> = points.iter().map(|&(x, y)| (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    if pts.first().is_none_or(|p| p.0 > 0.0) {
        pts.insert(0, (0.0, 0.0));
    }
    if pts.last().is_none_or(|p| p.0 < 1.0) {
        pts.push((1.0, 1.0));
    }
    let lut: Vec<u8> = (0..256).map(|i| clamp8(curve_at(&pts, i as f64 / 255.0) * 255.0)).collect();
    let mut out = b.clone();
    for p in out.rgba.chunks_mut(4) {
        (0..3).for_each(|c| p[c] = lut[p[c] as usize]);
    }
    out
}

/// Fritsch–Carlson monotone cubic through `pts` at `x`.
pub fn curve_at(pts: &[(f64, f64)], x: f64) -> f64 {
    let n = pts.len();
    if n < 2 {
        return x;
    }
    let d: Vec<f64> = pts.windows(2).map(|w| (w[1].1 - w[0].1) / (w[1].0 - w[0].0).max(1e-9)).collect();
    let mut m = vec![0.0; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i].abs() < 1e-12 {
            (m[i], m[i + 1]) = (0.0, 0.0);
        } else {
            let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                (m[i], m[i + 1]) = (t * a * d[i], t * b * d[i]);
            }
        }
    }
    let i = pts.windows(2).position(|w| x <= w[1].0).unwrap_or(n - 2);
    let ((x0, y0), (x1, y1)) = (pts[i], pts[i + 1]);
    let hgt = (x1 - x0).max(1e-9);
    let t = ((x - x0) / hgt).clamp(0.0, 1.0);
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0 + (t3 - 2.0 * t2 + t) * hgt * m[i] + (-2.0 * t3 + 3.0 * t2) * y1 + (t3 - t2) * hgt * m[i + 1]
}

/// Duotone in two inks: the shadows in `dark`, the light tones in `light`
/// (white paper showing through the lightest).
pub fn duotone(b: &Bitmap, dark: [u8; 3], light: [u8; 3]) -> Bitmap {
    let mut out = b.clone();
    for p in out.rgba.chunks_mut(4) {
        let l = lum([p[0], p[1], p[2], p[3]]);
        // How much of each ink prints: the light ink from the highlights on, the dark ink in the shadows.
        let t = 1.0 - l;
        let (cl, cd) = ((t * 1.5).min(1.0), ((t - 0.4) / 0.6).clamp(0.0, 1.0));
        for c in 0..3 {
            // Inks multiply over white paper.
            let v = 255.0 * (1.0 - cl * (1.0 - light[c] as f64 / 255.0)) * (1.0 - cd * (1.0 - dark[c] as f64 / 255.0));
            p[c] = clamp8(v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> Bitmap {
        let (w, h) = (64u32, 48u32);
        let mut rgba = vec![];
        for y in 0..h {
            for x in 0..w {
                let v = if (x / 16 + y / 16) % 2 == 0 { 230 } else { 30 };
                // A speck every few pixels, for the noise filters.
                let speck = if x % 9 == 4 && y % 7 == 3 { 120 } else { 0 };
                rgba.extend([v, ((x * 4) as u8).saturating_add(speck), (y * 5) as u8, 255]);
            }
        }
        Bitmap { w, h, rgba }
    }

    #[test]
    fn every_filter_runs_and_changes_the_picture() {
        let b = picture();
        for &(_, name, k) in FILTERS {
            let (lo, hi, def, _) = k.range();
            assert!(lo <= def && def <= hi, "{name}");
            let out = apply(&b, k, def);
            assert_eq!((out.w, out.h, out.rgba.len()), (b.w, b.h, b.rgba.len()), "{name}");
            assert!(out.rgba != b.rgba, "{name} did nothing");
            assert!(out.rgba.chunks(4).all(|p| p[3] == 255), "{name} keeps the alpha");
        }
    }

    #[test]
    fn tone_curve_files() {
        // A made-up file in the .crv layout: an inverting master curve, identity colour curves.
        let mut f = b"COREL PhotoPaint8 Tone Curve File".to_vec();
        f.resize(0x40, 0);
        for k in 0..5 {
            f.extend([0, 100, 0, 0, 0, 2, 0, 0, 255, 255]);
            f.extend((0..=255u8).map(|v| if k == 0 { 255 - v } else { v }));
        }
        let t = read_crv(&f).unwrap();
        let b = picture();
        let inv = apply_crv(&b, &t);
        assert_eq!(inv.rgba[0], 255 - b.rgba[0]);
        assert!(read_crv(b"nope").is_none());
    }

    #[test]
    fn user_defined_kernels() {
        let b = picture();
        assert_eq!(convolve(&b, &KERNELS[0].1, 0.0, 0.0).rgba, b.rgba, "identity");
        let blur = convolve(&b, &KERNELS[1].1, 0.0, 0.0);
        assert!(blur.rgba != b.rgba && blur.rgba.chunks(4).all(|p| p[3] == 255));
        // Edge on a flat area gives the offset only.
        let e = convolve(&b, &KERNELS[3].1, 1.0, 128.0);
        assert_eq!(e.rgba[((5 * b.w + 5) * 4) as usize], 128);
    }

    #[test]
    fn filters_do_what_they_say() {
        let b = picture();
        // Find edges: dark on the checker edges, white in flat areas.
        let e = apply(&b, Kind::FindEdges, 1.0);
        let px = |b: &Bitmap, x: u32, y: u32| b.rgba[((y * b.w + x) * 4) as usize];
        assert!(px(&e, 16, 8) < 128 && px(&e, 8, 8) > 200);
        // Vignette leaves the centre and darkens the corner.
        let v = apply(&b, Kind::Vignette, 1.0);
        assert!(px(&v, 0, 0) < px(&b, 0, 0) && (px(&v, 32, 24) as i32 - px(&b, 32, 24) as i32).abs() <= 2);
        // Halftone is pure black and white.
        assert!(apply(&b, Kind::Halftone, 8.0).rgba.chunks(4).all(|p| p[0] == 0 || p[0] == 255));
    }

    #[test]
    fn tone_curve_and_duotone() {
        let b = picture();
        assert_eq!(tone_curve(&b, &[]).rgba, b.rgba, "no points: unchanged");
        let brighter = tone_curve(&b, &[(0.5, 0.75)]);
        assert!(brighter.rgba.chunks(4).zip(b.rgba.chunks(4)).all(|(n, o)| n[0] >= o[0]));
        // The curve stays monotone even with a steep point.
        let pts = [(0.0, 0.0), (0.3, 0.9), (1.0, 1.0)];
        let ys: Vec<f64> = (0..=100).map(|i| curve_at(&pts, i as f64 / 100.0)).collect();
        assert!(ys.windows(2).all(|w| w[1] >= w[0] - 1e-9));
        let ramp = Bitmap { w: 2, h: 1, rgba: vec![230, 230, 230, 255, 10, 10, 10, 255] };
        let d = duotone(&ramp, [20, 20, 80], [240, 200, 120]);
        assert!(d.rgba[0] > d.rgba[2] && d.rgba[0] > 200, "light tones: paper and the light ink {:?}", &d.rgba[..3]);
        assert!(d.rgba[6] > d.rgba[4] && d.rgba[4] < 60, "shadows: the dark ink {:?}", &d.rgba[4..7]);
    }
}
