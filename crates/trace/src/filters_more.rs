//! The rest of the bitmap filters (3D effects, more art strokes, blurs, camera,
//! colour transforms, contours, creative, distortions, noise, sharpening,
//! textures and tone adjustments). See [`crate::filters`].
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::bitmap::{Bitmap, hsl_rgb, rgb_hsl};
use crate::filters::{Kind, at, box_blur, clamp8, each, edges, hash, lum, voronoi};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

pub(crate) fn range(k: Kind) -> (f64, f64, f64, &'static str) {
    use Kind::*;
    match k {
        Sphere | PinchPunch => (-1.0, 1.0, 0.6, "Strength"),
        Cylinder => (0.0, 1.0, 0.7, "Strength"),
        ZigZag => (1.0, 40.0, 6.0, "Waves (px)"),
        Glass => (1.0, 30.0, 6.0, "Refraction (px)"),
        Crayon | Pastels => (0.0, 1.0, 0.5, "Strength"),
        Impressionist | Diffuse | Scatter => (1.0, 30.0, 4.0, "Spread (px)"),
        SketchPad | Scraperboard | Etching => (0.0, 1.0, 0.5, "Darkness"),
        Cubist => (3.0, 60.0, 10.0, "Square size (px)"),
        GaussianBlur => (0.5, 50.0, 3.0, "Radius (px)"),
        MotionBlur | ZoomBlur => (1.0, 80.0, 12.0, "Length (px)"),
        RadialBlur => (0.5, 30.0, 5.0, "Angle (°)"),
        SmartBlur => (1.0, 10.0, 3.0, "Radius (px)"),
        PhotoFilter | TimeMachine | Frame | SmokedGlass | Vibrance => (0.0, 1.0, 0.5, "Strength"),
        Colorize => (0.0, 360.0, 30.0, "Hue (°)"),
        BitPlanes | TraceContour => (0.05, 0.95, 0.5, "Level"),
        Psychedelic => (0.0, 1.0, 0.6, "Strength"),
        EdgeDetect => (0.2, 4.0, 1.0, "Strength"),
        GlassBlock | Blocks => (4.0, 80.0, 16.0, "Block size (px)"),
        Offset => (0.0, 1.0, 0.5, "Shift (share of the width)"),
        Shear => (-1.0, 1.0, 0.3, "Slant"),
        Tile => (2.0, 10.0, 3.0, "Tiles across"),
        WetPaint => (2.0, 60.0, 12.0, "Drip length (px)"),
        Whirlpool => (-360.0, 360.0, 120.0, "Turn (°)"),
        Median | Minimum | Maximum | RemoveNoise => (1.0, 8.0, 1.0, "Radius (px)"),
        DustScratch => (0.05, 0.6, 0.2, "Threshold"),
        UnsharpMask => (0.5, 10.0, 2.0, "Radius (px)"),
        HighPass => (1.0, 30.0, 6.0, "Radius (px)"),
        BrickWall | Cobblestone | Stone | Plastic => (0.0, 1.0, 0.5, "Relief"),
        ScreenDoor => (2.0, 20.0, 4.0, "Mesh (px)"),
        HistogramEqualize | AutoBalance | DeInterlace => (0.0, 1.0, 1.0, "Strength"),
        LocalEqualize => (2.0, 60.0, 12.0, "Area (px)"),
        Gamma => (0.2, 5.0, 1.5, "Gamma"),
        k => crate::filters_extra::range(k),
    }
}

/// Bilinear sample at a fractional position (edges clamped).
pub(crate) fn sample(b: &Bitmap, x: f64, y: f64) -> [u8; 4] {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let (a, bb, c, d) = (at(b, x0, y0), at(b, x0 + 1, y0), at(b, x0, y0 + 1), at(b, x0 + 1, y0 + 1));
    let mut out = [0u8; 4];
    for i in 0..4 {
        let top = a[i] as f64 * (1.0 - fx) + bb[i] as f64 * fx;
        let bot = c[i] as f64 * (1.0 - fx) + d[i] as f64 * fx;
        out[i] = clamp8(top * (1.0 - fy) + bot * fy);
    }
    out
}

/// Pixels moved: each output pixel takes the input at `f(x, y)`.
pub(crate) fn warp(b: &Bitmap, f: impl Fn(f64, f64) -> (f64, f64)) -> Bitmap {
    each(b, |x, y| {
        let (sx, sy) = f(x as f64, y as f64);
        sample(b, sx, sy)
    })
}

fn scale_rgb(p: [u8; 4], k: f64) -> [u8; 4] {
    [clamp8(p[0] as f64 * k), clamp8(p[1] as f64 * k), clamp8(p[2] as f64 * k), p[3]]
}

fn mix(a: [u8; 4], b: [u8; 4], t: f64) -> [u8; 4] {
    let m = |i: usize| clamp8(a[i] as f64 + (b[i] as f64 - a[i] as f64) * t);
    [m(0), m(1), m(2), a[3]]
}

/// Per-channel rank filter over a square of radius `r`: 0 = minimum, 0.5 = median, 1 = maximum.
fn rank(b: &Bitmap, r: i64, q: f64) -> Bitmap {
    let mut buf: Vec<u8> = Vec::with_capacity(((2 * r + 1) * (2 * r + 1)) as usize);
    each(b, |x, y| {
        let mut out = at(b, x, y);
        for c in 0..3 {
            buf.clear();
            for j in -r..=r {
                for i in -r..=r {
                    buf.push(at(b, x + i, y + j)[c]);
                }
            }
            buf.sort_unstable();
            out[c] = buf[((buf.len() - 1) as f64 * q).round() as usize];
        }
        out
    })
}

fn gaussian(b: &Bitmap, radius: f64) -> Bitmap {
    let img = image::RgbaImage::from_raw(b.w, b.h, b.rgba.clone()).unwrap();
    let o = image::imageops::blur(&img, (radius / 2.0).max(0.1) as f32);
    Bitmap { w: o.width(), h: o.height(), rgba: o.into_raw() }
}

/// Light from the top left on a height field (0..1 per pixel): a shading factor around 1.
fn relief(h: &[f64], w: i64, hh: i64, x: i64, y: i64, depth: f64) -> f64 {
    let g = |x: i64, y: i64| h[(y.clamp(0, hh - 1) * w + x.clamp(0, w - 1)) as usize];
    let (dx, dy) = (g(x + 1, y) - g(x - 1, y), g(x, y + 1) - g(x, y - 1));
    1.0 - (dx + dy) * depth * 2.0
}

pub(crate) fn apply(b: &Bitmap, kind: Kind, amount: f64) -> Bitmap {
    use Kind::*;
    let (w, h) = (b.w as f64, b.h as f64);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (wi, hi) = (b.w as i64, b.h as i64);
    match kind {
        Sphere | PinchPunch => {
            let r = w.min(h) / 2.0;
            warp(b, |x, y| {
                let (dx, dy) = (x - cx, y - cy);
                let t = dx.hypot(dy) / r;
                if t >= 1.0 || t == 0.0 {
                    return (x, y);
                }
                let s = if kind == Sphere {
                    // Bulge out (or in when negative): the middle is enlarged.
                    let bulge = (t.asin() / FRAC_PI_2) / t;
                    1.0 + (bulge - 1.0) * amount - amount.min(0.0) * (1.0 - t)
                } else {
                    t.powf(amount) / t * t
                };
                (cx + dx * s, cy + dy * s)
            })
        }
        Cylinder => warp(b, |x, y| {
            let u = ((x - cx) / cx).clamp(-1.0, 1.0);
            let bent = u.asin() / FRAC_PI_2;
            (cx + (u + (bent - u) * amount) * cx, y)
        }),
        ZigZag => warp(b, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let r = dx.hypot(dy);
            let k = 1.0 + 0.04 * (TAU * r / amount.max(1.0) / 4.0).sin();
            (cx + dx * k, cy + dy * k)
        }),
        Glass => warp(b, |x, y| {
            let n = |x: f64, y: f64, k| hash((x / 6.0) as i64, (y / 6.0) as i64, k) - 0.5;
            (x + n(x, y, 31) * amount * 2.0, y + n(x, y, 37) * amount * 2.0)
        }),
        Crayon => {
            let e = edges(b);
            each(b, |x, y| {
                let p = at(b, x, y);
                let grain = 0.75 + 0.5 * hash(x, y / 3, 41) * amount;
                let line = 1.0 - (e[(y * wi + x) as usize] * 2.0).min(0.6);
                let f = |v: u8| clamp8(((v as f64 / 255.0 * 5.0).round() / 5.0 * 255.0) * line * grain.min(1.2));
                [f(p[0]), f(p[1]), f(p[2]), p[3]]
            })
        }
        Pastels => {
            let soft = box_blur(b, 2);
            each(&soft, |x, y| {
                let p = at(&soft, x, y);
                let chalk = 1.0 + (hash(x / 2, y, 43) - 0.5) * 0.3 * amount;
                let lift = |v: u8| clamp8((v as f64 + (255.0 - v as f64) * 0.35 * amount) * chalk);
                [lift(p[0]), lift(p[1]), lift(p[2]), p[3]]
            })
        }
        Impressionist | Diffuse | Scatter => each(b, |x, y| {
            // A random nearby pixel; Impressionist moves in short dabs (blocks share a move).
            let (bx, by) = if kind == Impressionist { (x / 3, y / 3) } else { (x, y) };
            let dx = ((hash(bx, by, 47) - 0.5) * 2.0 * amount).round() as i64;
            let dy = ((hash(bx, by, 53) - 0.5) * 2.0 * amount).round() as i64;
            let p = at(b, x + dx, y + dy);
            [p[0], p[1], p[2], at(b, x, y)[3]]
        }),
        SketchPad => {
            let e = edges(b);
            each(b, |x, y| {
                let l = lum(at(b, x, y));
                let hatch = l < 0.5 && (x + 2 * y) % 6 == 0;
                let v = (1.0 - e[(y * wi + x) as usize] * 3.0 * (0.5 + amount)).clamp(0.0, 1.0) * if hatch { 1.0 - amount * 0.6 } else { 1.0 };
                let g = clamp8(v * 255.0);
                [g, g, g, at(b, x, y)[3]]
            })
        }
        Cubist => {
            let mut out = each(b, |x, y| [235, 235, 230, at(b, x, y)[3]]);
            let s = amount.max(3.0);
            let n = (w * h / (s * s) * 3.0) as i64;
            for k in 0..n {
                let (px, py) = (hash(k, 1, 61) * w, hash(k, 2, 67) * h);
                let c = at(b, px as i64, py as i64);
                let size = s * (0.6 + hash(k, 3, 71));
                for y in py as i64..(py + size) as i64 {
                    for x in px as i64..(px + size) as i64 {
                        if x < wi && y < hi {
                            let i = ((y * wi + x) * 4) as usize;
                            out.rgba[i..i + 3].copy_from_slice(&c[..3]);
                        }
                    }
                }
            }
            out
        }
        Scraperboard => each(b, |x, y| {
            // White lines scratched out of black where the picture is light.
            let l = lum(at(b, x, y));
            let line = ((x + y) % 4 == 0) || (l > 0.75 && (x - y).rem_euclid(4) == 0);
            let v = if l > 0.6 - amount * 0.4 && line { 255 } else { 0 };
            [v, v, v, at(b, x, y)[3]]
        }),
        GaussianBlur => gaussian(b, amount),
        SmokedGlass => {
            let s = gaussian(b, 1.5);
            each(&s, |x, y| mix(at(&s, x, y), [90, 90, 90, 255], amount * 0.6))
        }
        MotionBlur => {
            let n = amount.max(1.0) as i64;
            each(b, |x, y| {
                let mut s = [0f64; 4];
                for k in -n / 2..=n / 2 {
                    let p = at(b, x + k, y);
                    (0..4).for_each(|c| s[c] += p[c] as f64);
                }
                s.map(|v| clamp8(v / (2 * (n / 2) + 1) as f64))
            })
        }
        RadialBlur | ZoomBlur => each(b, |x, y| {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            let steps = 9;
            let mut s = [0f64; 4];
            for k in 0..steps {
                let t = k as f64 / (steps - 1) as f64 - 0.5;
                let (sx, sy) = if kind == RadialBlur {
                    let a = t * amount.to_radians();
                    (cx + dx * a.cos() - dy * a.sin(), cy + dx * a.sin() + dy * a.cos())
                } else {
                    let k = 1.0 + t * amount / w.max(h) * 2.0;
                    (cx + dx * k, cy + dy * k)
                };
                let p = sample(b, sx, sy);
                (0..4).for_each(|c| s[c] += p[c] as f64);
            }
            s.map(|v| clamp8(v / steps as f64))
        }),
        SmartBlur => {
            // Averages only with neighbours of similar colour, so edges stay sharp.
            let r = amount.max(1.0) as i64;
            each(b, |x, y| {
                let c = at(b, x, y);
                let (mut s, mut n) = ([0f64; 3], 0.0);
                for j in -r..=r {
                    for i in -r..=r {
                        let p = at(b, x + i, y + j);
                        let d = (0..3).map(|k| (p[k] as f64 - c[k] as f64).abs()).sum::<f64>();
                        if d < 60.0 {
                            (0..3).for_each(|k| s[k] += p[k] as f64);
                            n += 1.0;
                        }
                    }
                }
                [clamp8(s[0] / n), clamp8(s[1] / n), clamp8(s[2] / n), c[3]]
            })
        }
        PhotoFilter => each(b, |x, y| {
            let p = at(b, x, y);
            let warm = [p[0] as f64 * 1.0, p[1] as f64 * 0.85, p[2] as f64 * 0.6];
            mix(p, [clamp8(warm[0] + 20.0), clamp8(warm[1] + 8.0), clamp8(warm[2]), p[3]], amount)
        }),
        TimeMachine => each(b, |x, y| {
            let p = at(b, x, y);
            let l = lum(p);
            let old = [clamp8(l * 230.0 + 30.0), clamp8(l * 200.0 + 25.0), clamp8(l * 160.0 + 20.0), p[3]];
            let d = ((x as f64 - cx).hypot(y as f64 - cy) / cx.hypot(cy)).powi(2);
            let grain = 1.0 + (hash(x, y, 73) - 0.5) * 0.15;
            scale_rgb(mix(p, old, amount), (1.0 - d * 0.6 * amount) * grain)
        }),
        Colorize => each(b, |x, y| {
            let p = at(b, x, y);
            let (_, s, l) = rgb_hsl(p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0);
            let (r, g, bb) = hsl_rgb(amount, (s + 0.4).min(0.8), l);
            [clamp8(r * 255.0), clamp8(g * 255.0), clamp8(bb * 255.0), p[3]]
        }),
        BitPlanes => each(b, |x, y| {
            let p = at(b, x, y);
            let f = |v: u8| if v as f64 / 255.0 >= amount { 255 } else { 0 };
            [f(p[0]), f(p[1]), f(p[2]), p[3]]
        }),
        Psychedelic => each(b, |x, y| {
            let p = at(b, x, y);
            let l = lum(p);
            let (r, g, bb) = hsl_rgb(l * 720.0, 1.0, 0.5);
            mix(p, [clamp8(r * 255.0), clamp8(g * 255.0), clamp8(bb * 255.0), p[3]], amount)
        }),
        EdgeDetect => {
            let e = edges(b);
            each(b, |x, y| {
                let k = (e[(y * wi + x) as usize] * amount * 4.0).min(1.0);
                mix([255, 255, 255, at(b, x, y)[3]], at(b, x, y), k)
            })
        }
        TraceContour => each(b, |x, y| {
            // A line where the brightness crosses the level.
            let above = |x, y| lum(at(b, x, y)) >= amount;
            let me = above(x, y);
            let edge = [(1, 0), (0, 1), (-1, 0), (0, -1)].iter().any(|&(i, j)| above(x + i, y + j) != me);
            let v = if edge { 0 } else { 255 };
            [v, v, v, at(b, x, y)[3]]
        }),
        Frame => each(b, |x, y| {
            let (u, v) = ((x as f64 / w - 0.5).abs() * 2.0, (y as f64 / h - 0.5).abs() * 2.0);
            let d = u.max(v);
            let t = ((d - (1.0 - 0.3 * amount)) / (0.3 * amount).max(1e-6)).clamp(0.0, 1.0);
            mix(at(b, x, y), [255, 255, 255, 255], t)
        }),
        GlassBlock => {
            let s = amount.max(4.0);
            warp(b, |x, y| {
                // Each block shows its own patch a little enlarged.
                let (bx, by) = ((x / s).floor() * s + s / 2.0, (y / s).floor() * s + s / 2.0);
                (bx + (x - bx) * 0.7, by + (y - by) * 0.7)
            })
        }
        Blocks => {
            let s = amount.max(4.0) as i64;
            each(b, |x, y| {
                let (bx, by) = (x / s, y / s);
                let (dx, dy) = (((hash(bx, by, 79) - 0.5) * s as f64 * 0.6) as i64, ((hash(bx, by, 83) - 0.5) * s as f64 * 0.6) as i64);
                at(b, x - dx, y - dy)
            })
        }
        Offset => {
            let s = (amount * w) as i64;
            each(b, |x, y| at(b, (x - s).rem_euclid(wi), y))
        }
        Shear => warp(b, |x, y| (x - (y - cy) * amount, y)),
        Tile => {
            let n = amount.round().max(2.0);
            warp(b, |x, y| ((x * n) % w, (y * n) % h))
        }
        WetPaint => {
            let n = amount.max(2.0) as i64;
            each(b, |x, y| {
                // Bright paint runs down: the brightest above within the drip, fading.
                let mut best = at(b, x, y);
                for k in 1..=n {
                    if hash(x, 0, 89) > 0.5 {
                        break;
                    }
                    let q = at(b, x, y - k);
                    let fade = 1.0 - k as f64 / (n + 1) as f64;
                    if lum(q) * fade > lum(best) {
                        best = scale_rgb([q[0], q[1], q[2], best[3]], 0.6 + 0.4 * fade);
                    }
                }
                best
            })
        }
        Whirlpool => {
            let r = w.min(h) / 4.0;
            let centres = [(w * 0.3, h * 0.3), (w * 0.7, h * 0.35), (w * 0.35, h * 0.72), (w * 0.7, h * 0.7)];
            warp(b, |x, y| {
                let (mut sx, mut sy) = (x, y);
                for (i, &(ox, oy)) in centres.iter().enumerate() {
                    let (dx, dy) = (sx - ox, sy - oy);
                    let d = dx.hypot(dy) / r;
                    if d < 1.0 {
                        let a = amount.to_radians() * (1.0 - d).powi(2) * if i % 2 == 0 { 1.0 } else { -1.0 };
                        (sx, sy) = (ox + dx * a.cos() - dy * a.sin(), oy + dx * a.sin() + dy * a.cos());
                    }
                }
                (sx, sy)
            })
        }
        Median | RemoveNoise => rank(b, amount.round().max(1.0) as i64, 0.5),
        Minimum => rank(b, amount.round().max(1.0) as i64, 0.0),
        Maximum => rank(b, amount.round().max(1.0) as i64, 1.0),
        DustScratch => {
            // Only specks that stand out from their surroundings are replaced by the median.
            let med = rank(b, 2, 0.5);
            each(b, |x, y| {
                let (p, m) = (at(b, x, y), at(&med, x, y));
                if (lum(p) - lum(m)).abs() > amount { m } else { p }
            })
        }
        UnsharpMask => {
            let soft = gaussian(b, amount);
            each(b, |x, y| {
                let (p, s) = (at(b, x, y), at(&soft, x, y));
                let f = |i: usize| clamp8(p[i] as f64 + (p[i] as f64 - s[i] as f64) * 1.2);
                [f(0), f(1), f(2), p[3]]
            })
        }
        HighPass => {
            let soft = gaussian(b, amount);
            each(b, |x, y| {
                let (p, s) = (at(b, x, y), at(&soft, x, y));
                let f = |i: usize| clamp8(128.0 + (p[i] as f64 - s[i] as f64) * 2.0);
                [f(0), f(1), f(2), p[3]]
            })
        }
        BrickWall | Cobblestone | Stone | Plastic => {
            // A height field for the texture, lit from the top left.
            let height: Vec<f64> = match kind {
                BrickWall => (0..hi)
                    .flat_map(|y| (0..wi).map(move |x| (x, y)))
                    .map(|(x, y)| {
                        let (bw, bh) = (24, 12);
                        let row = y / bh;
                        let xo = x + if row % 2 == 1 { bw / 2 } else { 0 };
                        if y % bh < 2 || xo % bw < 2 { 0.0 } else { 1.0 }
                    })
                    .collect(),
                Cobblestone => voronoi(b, 18.0).into_iter().map(|(_, gap)| (gap / 4.0).min(1.0)).collect(),
                Stone => (0..hi).flat_map(|y| (0..wi).map(move |x| (x, y))).map(|(x, y)| hash(x / 3, y / 3, 97) * 0.6 + hash(x / 9, y / 9, 101) * 0.4).collect(),
                _ => b.rgba.chunks(4).map(|p| lum([p[0], p[1], p[2], p[3]])).collect(),
            };
            let soft = if kind == Plastic { gaussian(b, 3.0) } else { b.clone() };
            each(&soft, |x, y| {
                let k = relief(&height, wi, hi, x, y, amount * if kind == Plastic { 3.0 } else { 0.8 });
                let mut p = scale_rgb(at(&soft, x, y), k);
                if kind == Plastic && k > 1.15 {
                    p = mix(p, [255, 255, 255, p[3]], ((k - 1.15) * 2.0).min(1.0));
                }
                if matches!(kind, BrickWall | Cobblestone) {
                    p = scale_rgb(p, 0.75 + 0.25 * height[(y * wi + x) as usize]);
                }
                p
            })
        }
        Etching => each(b, |x, y| {
            // Engraved lines, thicker where the picture is darker.
            let l = lum(at(b, x, y));
            let period = 5.0;
            let phase = ((y as f64 + (x as f64 * 0.3).sin() * 1.5) % period) / period;
            let ink = phase < (1.0 - l) * (0.4 + amount * 0.6);
            let v = if ink { 20 } else { 245 };
            [v, v, v, at(b, x, y)[3]]
        }),
        ScreenDoor => {
            let s = amount.max(2.0) as i64;
            each(b, |x, y| if x % s == 0 || y % s == 0 { scale_rgb(at(b, x, y), 0.55) } else { at(b, x, y) })
        }
        HistogramEqualize => {
            let mut hist = [0usize; 256];
            b.rgba.chunks(4).for_each(|p| hist[clamp8(lum([p[0], p[1], p[2], p[3]]) * 255.0) as usize] += 1);
            let total = (b.w * b.h).max(1) as f64;
            let mut cdf = [0f64; 256];
            let mut acc = 0.0;
            for i in 0..256 {
                acc += hist[i] as f64;
                cdf[i] = acc / total;
            }
            each(b, |x, y| {
                let p = at(b, x, y);
                let l = lum(p);
                let target = cdf[clamp8(l * 255.0) as usize];
                let k = if l > 1e-3 { 1.0 + (target / l - 1.0) * amount } else { 1.0 };
                scale_rgb(p, k)
            })
        }
        LocalEqualize => {
            let mean = box_blur(b, amount.max(2.0) as i64);
            each(b, |x, y| {
                let (p, m) = (at(b, x, y), at(&mean, x, y));
                let f = |i: usize| clamp8(128.0 + (p[i] as f64 - m[i] as f64) * 2.0);
                [f(0), f(1), f(2), p[3]]
            })
        }
        AutoBalance => {
            // Each channel stretched from its 0.5% darkest to 0.5% lightest.
            let mut lo = [0f64; 3];
            let mut hi_ = [255f64; 3];
            for c in 0..3 {
                let mut v: Vec<u8> = b.rgba.chunks(4).map(|p| p[c]).collect();
                v.sort_unstable();
                let n = v.len();
                (lo[c], hi_[c]) = (v[n / 200] as f64, v[n - 1 - n / 200] as f64);
            }
            each(b, |x, y| {
                let p = at(b, x, y);
                let f = |c: usize| {
                    let s = (p[c] as f64 - lo[c]) / (hi_[c] - lo[c]).max(1.0) * 255.0;
                    clamp8(p[c] as f64 + (s - p[c] as f64) * amount)
                };
                [f(0), f(1), f(2), p[3]]
            })
        }
        Gamma => each(b, |x, y| {
            let p = at(b, x, y);
            let f = |v: u8| clamp8((v as f64 / 255.0).powf(1.0 / amount.max(0.01)) * 255.0);
            [f(p[0]), f(p[1]), f(p[2]), p[3]]
        }),
        Vibrance => each(b, |x, y| {
            // Saturation raised most where it is low, sparing colours already strong.
            let p = at(b, x, y);
            let (hh, s, l) = rgb_hsl(p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0);
            let s = (s + (1.0 - s) * s.max(0.15) * amount).min(1.0);
            let (r, g, bb) = hsl_rgb(hh, s, l);
            [clamp8(r * 255.0), clamp8(g * 255.0), clamp8(bb * 255.0), p[3]]
        }),
        DeInterlace => each(b, |x, y| if y % 2 == 1 { mix(at(b, x, y), mix(at(b, x, y - 1), at(b, x, y + 1), 0.5), amount) } else { at(b, x, y) }),
        _ => {
            let _ = PI;
            b.clone()
        }
    }
}
