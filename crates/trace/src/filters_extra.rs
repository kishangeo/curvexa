//! More bitmap effects: Page Curl, 3D Rotate,
//! more art strokes, blurs, creative effects, Displace, Band Pass, Bump Map,
//! sharpening, textures, Lens Flare and Lighting. See [`crate::filters`].
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::bitmap::Bitmap;
use crate::filters::{Kind, at, box_blur, clamp8, each, edges, hash, lum};
use crate::filters_more::{sample, warp};
use std::f64::consts::TAU;

pub(crate) fn range(k: Kind) -> (f64, f64, f64, &'static str) {
    use Kind::*;
    match k {
        PageCurl => (0.1, 0.8, 0.35, "Curl size (share of the width)"),
        Rotate3D => (-75.0, 75.0, 30.0, "Turn (°)"),
        Dabble | PaletteKnife | Vortex => (2.0, 30.0, 6.0, "Stroke length (px)"),
        Alchemy => (2.0, 40.0, 8.0, "Brush size (px)"),
        LowPass | Smooth | DirectionalSmooth | RemoveMoire => (1.0, 10.0, 2.0, "Radius (px)"),
        Particles | Weather | Bubbles => (0.05, 1.0, 0.3, "Density"),
        Crafts | Fabric | KidsPlay => (6.0, 60.0, 14.0, "Piece size (px)"),
        Displace => (1.0, 40.0, 8.0, "Scale (px)"),
        BandPass => (1.0, 20.0, 4.0, "Band (px)"),
        LensFlare | Lighting => (0.1, 1.0, 0.6, "Brightness"),
        _ => (0.0, 1.0, 0.5, "Strength"),
    }
}

/// Smooth noise 0..1: hashed values on a `cell`-pixel grid, blended between.
fn noise(x: f64, y: f64, cell: f64, k: u64) -> f64 {
    let (u, v) = (x / cell, y / cell);
    let (i, j) = (u.floor() as i64, v.floor() as i64);
    let (fx, fy) = (u - u.floor(), v - v.floor());
    let s = |t: f64| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (s(fx), s(fy));
    let top = hash(i, j, k) * (1.0 - fx) + hash(i + 1, j, k) * fx;
    let bot = hash(i, j + 1, k) * (1.0 - fx) + hash(i + 1, j + 1, k) * fx;
    top * (1.0 - fy) + bot * fy
}

fn scale(p: [u8; 4], k: f64) -> [u8; 4] {
    [clamp8(p[0] as f64 * k), clamp8(p[1] as f64 * k), clamp8(p[2] as f64 * k), p[3]]
}

fn mix(a: [u8; 4], b: [u8; 4], t: f64) -> [u8; 4] {
    let m = |i: usize| clamp8(a[i] as f64 + (b[i] as f64 - a[i] as f64) * t);
    [m(0), m(1), m(2), a[3]]
}

/// Adds `amt` (-1..1 of full scale) of light to a pixel.
fn light(p: [u8; 4], amt: f64) -> [u8; 4] {
    let f = |v: u8| clamp8(v as f64 + amt * 255.0);
    [f(p[0]), f(p[1]), f(p[2]), p[3]]
}

/// Relief from a height function, lit from the top left: -1..1.
fn relief(h: impl Fn(i64, i64) -> f64, x: i64, y: i64) -> f64 {
    ((h(x - 1, y - 1) - h(x + 1, y + 1)) * 2.0).clamp(-1.0, 1.0)
}

/// Unsharp mask whose strength at each pixel is `weight(x, y)`.
fn sharpen_by(b: &Bitmap, r: i64, weight: impl Fn(i64, i64) -> f64) -> Bitmap {
    let soft = box_blur(b, r);
    each(b, |x, y| {
        let (p, s, k) = (at(b, x, y), at(&soft, x, y), weight(x, y));
        let f = |i: usize| clamp8(p[i] as f64 + (p[i] as f64 - s[i] as f64) * k);
        [f(0), f(1), f(2), p[3]]
    })
}

pub(crate) fn apply(b: &Bitmap, kind: Kind, amount: f64) -> Bitmap {
    use Kind::*;
    let (w, h) = (b.w as f64, b.h as f64);
    let (wi, hi) = (b.w as i64, b.h as i64);
    let idx = |x: i64, y: i64| (y.clamp(0, hi - 1) * wi + x.clamp(0, wi - 1)) as usize;
    match kind {
        PageCurl => {
            // The bottom-right corner folded back over the picture along a diagonal.
            let size = amount * w.min(h) * 1.5;
            let (cx, cy) = (w, h);
            each(b, |x, y| {
                let d = (cx - x as f64) + (cy - y as f64); // distance from the corner along the diagonal
                if d < size {
                    // Under the curl: the bare page, shaded towards the fold.
                    let t = d / size;
                    let v = clamp8(200.0 + 55.0 * t);
                    return [v, v, v, at(b, x, y)[3]];
                }
                if d < size * 2.0 {
                    // The curl's back: the picture mirrored over the fold, greyed and lit as a cylinder.
                    let m = 2.0 * size - d;
                    let (sx, sy) = (x as f64 + m, y as f64 + m);
                    if sx < w && sy < h {
                        let shade = 0.55 + 0.45 * ((d - size) / size * std::f64::consts::PI).sin();
                        let g = (lum(at(b, sx as i64, sy as i64)) * 0.3 + 0.7) * 255.0 * shade;
                        return [clamp8(g), clamp8(g), clamp8(g), at(b, x, y)[3]];
                    }
                }
                at(b, x, y)
            })
        }
        Rotate3D => {
            // Turned about the vertical axis: one side nearer (taller) than the other.
            let a = amount.to_radians();
            let (cx, cy) = (w / 2.0, h / 2.0);
            each(b, |x, y| {
                let u = (x as f64 - cx) / cx; // -1..1 across the output
                // Invert x' = x cos a / (1 + x sin a * k): the far side shrinks.
                let k = 0.5;
                let src_u = u / (a.cos() + u * a.sin() * k).max(1e-3);
                let depth = 1.0 + src_u * a.sin() * k;
                let src_v = (y as f64 - cy) * depth / cy;
                if src_u.abs() > 1.0 || src_v.abs() > 1.0 {
                    return [255, 255, 255, at(b, x, y)[3]];
                }
                let mut p = sample(b, cx + src_u * cx, cy + src_v * cy);
                p[3] = at(b, x, y)[3];
                p
            })
        }
        ConteCrayon => {
            // Two earth tones on a grained paper.
            each(b, |x, y| {
                let l = lum(at(b, x, y));
                let grain = noise(x as f64, y as f64, 2.0, 11) * 0.35 + 0.65;
                let t = (l * grain * (1.0 + amount * 0.3)).clamp(0.0, 1.0);
                mix([92, 48, 30, at(b, x, y)[3]], [242, 232, 214, 255], t)
            })
        }
        Dabble | PaletteKnife | Vortex => {
            // Short strokes: each pixel smeared along a direction (random, flat or circling the centre).
            let len = amount.max(2.0);
            let flat = kind == PaletteKnife;
            each(b, |x, y| {
                let ang = match kind {
                    Vortex => (y as f64 - h / 2.0).atan2(x as f64 - w / 2.0) + TAU / 4.0,
                    _ => noise(x as f64, y as f64, len * 2.0, 21) * TAU,
                };
                let (dx, dy) = (ang.cos(), ang.sin());
                let mut s = [0f64; 3];
                let n = len as i64;
                for k in 0..n {
                    let p = at(b, (x as f64 + dx * k as f64).round() as i64, (y as f64 + dy * k as f64).round() as i64);
                    (0..3).for_each(|c| s[c] += p[c] as f64);
                }
                let q = |v: f64| if flat { ((v / n as f64 / 255.0 * 5.0).round() / 5.0) * 255.0 } else { v / n as f64 };
                [clamp8(q(s[0])), clamp8(q(s[1])), clamp8(q(s[2])), at(b, x, y)[3]]
            })
        }
        WaterMarker => {
            // Wet blots of strong colour with darker rims.
            let soft = box_blur(b, 3);
            let e = edges(&soft);
            each(&soft, |x, y| {
                let p = at(&soft, x, y);
                let f = |v: u8| clamp8(((v as f64 / 255.0 * 3.0).round() / 3.0) * 255.0);
                let rim = 1.0 - (e[idx(x, y)] * amount * 2.0).min(0.5);
                scale([f(p[0]), f(p[1]), f(p[2]), p[3]], rim)
            })
        }
        WavePaper => each(b, |x, y| {
            let wave = ((x as f64 + y as f64 * 0.3) * 0.6).sin() * 0.5 + 0.5;
            let paper = 0.8 + 0.2 * wave * noise(x as f64, y as f64, 3.0, 31);
            mix(at(b, x, y), scale(at(b, x, y), paper), amount.max(0.2))
        }),
        DirectionalSmooth => {
            // Averages only with neighbours of a similar tone, so edges stay.
            let r = amount.max(1.0) as i64;
            each(b, |x, y| {
                let c = at(b, x, y);
                let (mut s, mut n) = ([0f64; 3], 0.0);
                for j in -r..=r {
                    for i in -r..=r {
                        let p = at(b, x + i, y + j);
                        if (lum(p) - lum(c)).abs() < 0.12 {
                            (0..3).for_each(|k| s[k] += p[k] as f64);
                            n += 1.0;
                        }
                    }
                }
                [clamp8(s[0] / n), clamp8(s[1] / n), clamp8(s[2] / n), c[3]]
            })
        }
        JaggyDespeckle => {
            // Softens the stair-steps along edges only.
            let e = edges(b);
            let soft = box_blur(b, 1);
            each(b, |x, y| mix(at(b, x, y), at(&soft, x, y), (e[idx(x, y)] * 3.0 * (0.5 + amount)).min(1.0)))
        }
        LowPass | Smooth => box_blur(b, amount.max(1.0) as i64),
        Soften => {
            let soft = box_blur(b, 1);
            each(b, |x, y| mix(at(b, x, y), at(&soft, x, y), amount.max(0.2)))
        }
        RemoveMoire => {
            // Blur away the fine interference pattern, then win back the edges.
            let soft = box_blur(b, amount.max(1.0) as i64);
            sharpen_by(&soft, 1, |_, _| 0.6)
        }
        Crafts => {
            // Jigsaw pieces: a grid with knobs, each piece's rim lit and shaded.
            let s = amount.max(6.0);
            each(b, |x, y| {
                let (u, v) = (x as f64 / s, y as f64 / s);
                let (fu, fv) = (u - u.floor(), v - v.floor());
                let knob = |a: f64, b: f64| ((a - 0.5).hypot(b) < 0.18) as i32 as f64;
                let edge_d = fu.min(1.0 - fu).min(fv).min(1.0 - fv) * s - knob(fu, fv.min(1.0 - fv)) * 2.0;
                let p = at(b, x, y);
                if edge_d < 1.0 {
                    return scale(p, 0.45);
                }
                if edge_d < 2.5 {
                    return light(p, if fu + fv < 1.0 { 0.18 } else { -0.18 });
                }
                p
            })
        }
        Fabric => {
            // Needlepoint: each cell a stitch slanting across it, in the cell's colour.
            let s = amount.max(4.0) as i64;
            each(b, |x, y| {
                let c = at(b, x / s * s + s / 2, y / s * s + s / 2);
                let (fx, fy) = ((x % s) as f64 / s as f64, (y % s) as f64 / s as f64);
                let thread = 1.0 - ((fx - fy).abs() * 2.0).min(1.0);
                scale(c, 0.55 + 0.6 * thread)
            })
        }
        KidsPlay => {
            // Lite pegs: round glowing pegs on black.
            let s = amount.max(6.0);
            each(b, |x, y| {
                let (cx, cy) = (((x as f64 / s).floor() + 0.5) * s, ((y as f64 / s).floor() + 0.5) * s);
                let d = (x as f64 - cx).hypot(y as f64 - cy) / (s * 0.42);
                let c = at(b, cx as i64, cy as i64);
                if d > 1.0 {
                    return [10, 10, 10, at(b, x, y)[3]];
                }
                light(c, (0.35 - d) * 0.5)
            })
        }
        Particles | Bubbles => {
            // Stars (Particles) or rings (Bubbles) scattered over the picture.
            let s = 18.0;
            each(b, |x, y| {
                let (gx, gy) = ((x as f64 / s).floor() as i64, (y as f64 / s).floor() as i64);
                let mut p = at(b, x, y);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let (cx, cy) = (gx + i, gy + j);
                        if hash(cx, cy, 41) > amount {
                            continue;
                        }
                        let (px, py) = ((cx as f64 + hash(cx, cy, 42)) * s, (cy as f64 + hash(cx, cy, 43)) * s);
                        let r = 3.0 + hash(cx, cy, 44) * s * 0.5;
                        let (dx, dy) = (x as f64 - px, y as f64 - py);
                        let d = dx.hypot(dy) / r;
                        let a = if kind == Particles {
                            // A four-pointed star with a soft core.
                            let core = (1.0 - d).max(0.0).powi(2);
                            let rays = (1.0 - (dx.abs().min(dy.abs()) / 1.2)).max(0.0) * (1.0 - d).max(0.0);
                            (core + rays).min(1.0)
                        } else if d < 1.0 {
                            // A ring with a highlight at the top left.
                            let rim = (d - 0.8).max(0.0) * 4.0;
                            let hi = (1.0 - ((dx + r * 0.4).hypot(dy + r * 0.4) / (r * 0.25))).max(0.0);
                            (rim * 0.6 + hi).min(1.0)
                        } else {
                            0.0
                        };
                        p = mix(p, [255, 255, 255, 255], a);
                    }
                }
                p
            })
        }
        Weather => each(b, |x, y| {
            // Snow: a light haze and flakes.
            let fog = mix(at(b, x, y), [235, 238, 245, 255], amount * 0.35);
            let flake = hash(x / 2, y / 2, 51) < amount * 0.04;
            if flake { [255, 255, 255, fog[3]] } else { fog }
        }),
        Displace => {
            // Each pixel moved by a smooth noise map (Custom Data's maps are bitmaps; this one is made).
            let s = amount;
            warp(b, |x, y| (x + (noise(x, y, 16.0, 61) - 0.5) * 2.0 * s, y + (noise(x, y, 16.0, 62) - 0.5) * 2.0 * s))
        }
        BandPass => {
            // Keeps the detail between two sizes, on mid grey.
            let (a, c) = (box_blur(b, 1), box_blur(b, amount.max(1.0) as i64 + 1));
            each(b, |x, y| {
                let (p, q) = (at(&a, x, y), at(&c, x, y));
                let f = |i: usize| clamp8(128.0 + (p[i] as f64 - q[i] as f64) * 2.0);
                [f(0), f(1), f(2), at(b, x, y)[3]]
            })
        }
        BumpMap => {
            // The picture's own tones as heights, lit from the top left over its colours.
            let l: Vec<f64> = b.rgba.chunks(4).map(|p| lum([p[0], p[1], p[2], p[3]])).collect();
            each(b, |x, y| light(at(b, x, y), relief(|x, y| l[idx(x, y)], x, y) * amount * 0.6))
        }
        Sharpen => sharpen_by(b, 1, |_, _| amount * 2.0 + 0.3),
        AdaptiveUnsharp => {
            let e = edges(b);
            sharpen_by(b, 2, |x, y| (e[idx(x, y)] * 4.0).min(1.0) * (amount * 3.0 + 0.5))
        }
        DirectionalSharpen => {
            // Sharpens across edges only, not along them or in flat areas.
            let e = edges(b);
            sharpen_by(b, 1, |x, y| if e[idx(x, y)] > 0.05 { amount * 2.5 + 0.5 } else { 0.0 })
        }
        ElephantSkin | PlasterWall | ReliefSculpture => {
            let height = |x: i64, y: i64| match kind {
                // Wrinkles: the creases of two noise layers.
                ElephantSkin => 1.0 - ((noise(x as f64, y as f64, 9.0, 71) - 0.5).abs() * 2.0).powf(0.4) * 0.6 - (noise(x as f64, y as f64, 3.0, 72) - 0.5).abs() * 0.4,
                // Plaster: lumpy and grainy.
                PlasterWall => noise(x as f64, y as f64, 7.0, 73) * 0.7 + hash(x, y, 74) * 0.3,
                // Relief: the picture itself carved in stone.
                _ => lum(at(b, x, y)),
            };
            each(b, |x, y| {
                let r = relief(height, x, y);
                if kind == ReliefSculpture {
                    let v = clamp8(170.0 + r * 255.0 * amount);
                    mix([v, v, v, at(b, x, y)[3]], at(b, x, y), 0.15)
                } else {
                    light(at(b, x, y), r * amount * 0.5)
                }
            })
        }
        LensFlare => {
            // A bright source at the top left, a glow, and ghost rings along a line through the centre.
            let (sx, sy) = (w * 0.25, h * 0.25);
            let (cx, cy) = (w / 2.0, h / 2.0);
            let r0 = w.min(h);
            let ghosts = [(1.6, 0.06, [255, 200, 120]), (2.2, 0.03, [140, 200, 255]), (2.8, 0.09, [200, 255, 160])];
            each(b, |x, y| {
                let (x, y2) = (x as f64, y as f64);
                let d = (x - sx).hypot(y2 - sy) / r0;
                let mut p = mix(at(b, x as i64, y), [255, 250, 230, 255], ((0.25 - d) * 4.0).clamp(0.0, 1.0) * amount);
                for (t, r, col) in ghosts {
                    let (gx, gy) = (sx + (cx - sx) * t, sy + (cy - sy) * t);
                    let dd = ((x - gx).hypot(y2 - gy) / (r0 * r) - 1.0).abs();
                    let a = (1.0 - dd * 4.0).max(0.0) * 0.4 * amount;
                    p = mix(p, [col[0], col[1], col[2], 255], a);
                }
                p
            })
        }
        Lighting => {
            // A spotlight from the top left: bright where it falls, darker outside.
            let (lx, ly, r) = (w * 0.35, h * 0.35, w.max(h) * 0.6);
            each(b, |x, y| {
                let d = ((x as f64 - lx).hypot(y as f64 - ly) / r).min(1.5);
                scale(at(b, x, y), (1.0 - d * d * 0.6) * (0.5 + amount))
            })
        }
        Alchemy => {
            // Brush strokes, each the colour under its middle, laid along the picture's
            // contours (across the tone gradient), over a softened copy; jittered so no grid shows.
            let size = amount.max(2.0);
            let mut out = box_blur(b, (size / 2.0) as i64);
            let l: Vec<f64> = b.rgba.chunks(4).map(|p| lum([p[0], p[1], p[2], p[3]])).collect();
            let g = |x: i64, y: i64| l[idx(x, y)];
            let step = (size * 0.6).max(1.5);
            let (cols, rows) = ((w / step).ceil() as i64 + 1, (h / step).ceil() as i64 + 1);
            for cy in 0..rows {
                for cx in 0..cols {
                    let px = (cx as f64 + hash(cx, cy, 81)) * step;
                    let py = (cy as f64 + hash(cx, cy, 82)) * step;
                    let (ix, iy) = (px as i64, py as i64);
                    let (gx, gy) = (g(ix + 1, iy) - g(ix - 1, iy), g(ix, iy + 1) - g(ix, iy - 1));
                    // Along the contour; flat areas get a gentle random slant.
                    let ang = if gx.hypot(gy) > 1e-3 { gy.atan2(gx) + TAU / 4.0 } else { (hash(cx, cy, 83) - 0.5) * 1.2 };
                    let (dx, dy) = (ang.cos(), ang.sin());
                    let c = at(b, ix, iy);
                    let (half_len, half_w) = (size, size * 0.28);
                    let r = (half_len + half_w).ceil() as i64;
                    for y in iy - r..=iy + r {
                        for x in ix - r..=ix + r {
                            if x < 0 || y < 0 || x >= wi || y >= hi {
                                continue;
                            }
                            let (ux, uy) = (x as f64 - px, y as f64 - py);
                            let (along, across) = (ux * dx + uy * dy, -ux * dy + uy * dx);
                            // A rounded stroke tapering at its ends.
                            let t = along / half_len;
                            if t.abs() > 1.0 || across.abs() > half_w * (1.0 - t * t).sqrt() {
                                continue;
                            }
                            let k = ((y * wi + x) * 4) as usize;
                            let shade = 1.0 + 0.12 * (across / half_w);
                            out.rgba[k..k + 3].copy_from_slice(&scale(c, shade)[..3]);
                        }
                    }
                }
            }
            out
        }
        _ => b.clone(),
    }
}

/// The even grid Mesh Warp starts from: `n` cells across and down, nodes as 0..1 positions, row by row.
pub fn mesh_grid(n: usize) -> Vec<(f64, f64)> {
    (0..=n).flat_map(|j| (0..=n).map(move |i| (i as f64 / n as f64, j as f64 / n as f64))).collect()
}

/// Bitmaps > Mesh Warp: the picture bent so the even grid's nodes land at
/// `nodes` (0..1 positions, row by row, (n + 1)^2 of them). Each cell is two
/// triangles mapped linearly; outside the warped grid is left clear.
pub fn mesh_warp(b: &Bitmap, n: usize, nodes: &[(f64, f64)]) -> Bitmap {
    let (w, h) = (b.w as f64, b.h as f64);
    let mut out = Bitmap { w: b.w, h: b.h, rgba: vec![0; b.rgba.len()] };
    if n == 0 || nodes.len() != (n + 1) * (n + 1) {
        return b.clone();
    }
    let even = mesh_grid(n);
    let at = |v: &[(f64, f64)], i: usize, j: usize| {
        let (x, y) = v[j * (n + 1) + i];
        (x * w, y * h)
    };
    for j in 0..n {
        for i in 0..n {
            for tri in [[(i, j), (i + 1, j), (i + 1, j + 1)], [(i, j), (i + 1, j + 1), (i, j + 1)]] {
                let d = tri.map(|(a, c)| at(nodes, a, c));
                let s = tri.map(|(a, c)| at(&even, a, c));
                let det = (d[1].1 - d[2].1) * (d[0].0 - d[2].0) + (d[2].0 - d[1].0) * (d[0].1 - d[2].1);
                if det.abs() < 1e-9 {
                    continue;
                }
                let (x0, x1) = (d.iter().map(|p| p.0).fold(f64::INFINITY, f64::min), d.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max));
                let (y0, y1) = (d.iter().map(|p| p.1).fold(f64::INFINITY, f64::min), d.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max));
                for y in (y0.floor().max(0.0) as u32)..(y1.ceil().min(h) as u32) {
                    for x in (x0.floor().max(0.0) as u32)..(x1.ceil().min(w) as u32) {
                        let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                        let l0 = ((d[1].1 - d[2].1) * (px - d[2].0) + (d[2].0 - d[1].0) * (py - d[2].1)) / det;
                        let l1 = ((d[2].1 - d[0].1) * (px - d[2].0) + (d[0].0 - d[2].0) * (py - d[2].1)) / det;
                        let l2 = 1.0 - l0 - l1;
                        if l0 < -1e-9 || l1 < -1e-9 || l2 < -1e-9 {
                            continue;
                        }
                        let (sx, sy) = (l0 * s[0].0 + l1 * s[1].0 + l2 * s[2].0, l0 * s[0].1 + l1 * s[1].1 + l2 * s[2].1);
                        let p = sample(b, sx - 0.5, sy - 0.5);
                        let k = ((y * b.w + x) * 4) as usize;
                        out.rgba[k..k + 4].copy_from_slice(&p);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod warp_tests {
    use super::*;

    #[test]
    fn mesh_warp_moves_the_picture_with_its_nodes() {
        // Left half black, right half white.
        let (w, h) = (40u32, 40u32);
        let rgba = (0..w * h).flat_map(|i| if i % w < 20 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let b = Bitmap { w, h, rgba };
        let g = mesh_grid(2);
        assert_eq!(mesh_warp(&b, 2, &g).rgba, b.rgba, "the even grid changes nothing");
        // Push the middle column of nodes right: the black reaches further.
        let mut m = g.clone();
        for j in 0..3 {
            m[j * 3 + 1].0 = 0.75;
        }
        let out = mesh_warp(&b, 2, &m);
        let px = |x: u32, y: u32| out.rgba[((y * w + x) * 4) as usize];
        assert_eq!(px(25, 20), 0);
        assert_eq!(px(35, 20), 255);
    }
}

/// Displace by a map (tiled across the picture): the map's red moves pixels
/// across, its green up and down, mid grey not at all, `scale` pixels at most.
pub fn displace_map(b: &Bitmap, map: &Bitmap, scale: f64) -> Bitmap {
    if map.w == 0 || map.h == 0 {
        return b.clone();
    }
    warp(b, |x, y| {
        let m = at(map, (x as i64).rem_euclid(map.w as i64), (y as i64).rem_euclid(map.h as i64));
        (x + (m[0] as f64 - 128.0) / 128.0 * scale, y + (m[1] as f64 - 128.0) / 128.0 * scale)
    })
}

/// Canvas with a texture (tiled): the texture's tones as relief, lit from the top left.
pub fn canvas_texture(b: &Bitmap, tex: &Bitmap, relief_amount: f64) -> Bitmap {
    if tex.w == 0 || tex.h == 0 {
        return b.clone();
    }
    let hgt = |x: i64, y: i64| lum(at(tex, x.rem_euclid(tex.w as i64), y.rem_euclid(tex.h as i64)));
    each(b, |x, y| light(at(b, x, y), relief(hgt, x, y) * relief_amount * 0.5))
}

#[cfg(test)]
mod map_tests {
    use super::*;

    #[test]
    fn maps_move_and_emboss() {
        let b = Bitmap { w: 8, h: 1, rgba: (0..8u8).flat_map(|i| [i * 30, 0, 0, 255]).collect() };
        // Full red: everything shifts right by the scale (reads from the right).
        let red = Bitmap { w: 1, h: 1, rgba: vec![255, 128, 0, 255] };
        let d = displace_map(&b, &red, 2.0);
        assert!(d.rgba[0] > b.rgba[0]);
        let grey = Bitmap { w: 1, h: 1, rgba: vec![128, 128, 128, 255] };
        assert_eq!(displace_map(&b, &grey, 5.0).rgba, b.rgba);
        // A flat texture leaves the picture as it is.
        assert_eq!(canvas_texture(&b, &grey, 1.0).rgba, b.rgba);
    }
}

