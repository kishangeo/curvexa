//! A bitmap cut into areas of one colour each, and the lines between the areas found to a small
//! part of a pixel: the soft pixels along an edge tell how much of each colour is in them.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::Bitmap;
use kurbo::{BezPath, PathEl, Point, Vec2};
use std::collections::HashMap;

pub fn processors() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// `f` of 0 to `n`, on `many` processors.
pub fn spread<T: Send>(n: usize, many: usize, f: &(dyn Fn(usize) -> T + Sync)) -> Vec<T> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, T)> = std::thread::scope(|s| {
        let work: Vec<_> = (0..many.max(1))
            .map(|_| {
                s.spawn(|| {
                    let mut mine = vec![];
                    loop {
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if k >= n {
                            return mine;
                        }
                        mine.push((k, f(k)));
                    }
                })
            })
            .collect();
        work.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    out.sort_by_key(|x| x.0);
    out.into_iter().map(|x| x.1).collect()
}

/// `f` of the rows 0 to `h`, some at a time, on all processors: what it adds for them, in order.
fn rows<T: Send>(h: usize, f: impl Fn(std::ops::Range<usize>, &mut Vec<T>) + Sync) -> Vec<T> {
    let many = processors().min(h.div_ceil(64));
    let part = h.div_ceil(many.max(1)).max(1);
    let mut parts = spread(h.div_ceil(part), many, &|k| {
        let mut out = vec![];
        f(k * part..((k + 1) * part).min(h), &mut out);
        out
    });
    let mut out = parts.first_mut().map(std::mem::take).unwrap_or_default();
    parts.into_iter().for_each(|p| out.extend(p));
    out
}

/// A colour with its opacity, the colour already multiplied by it, so that mixes lie on straight lines.
pub type Px = [u8; 4];

/// The picture as the tracer reads it.
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Px>,
}

impl Picture {
    pub fn of(b: &Bitmap) -> Picture {
        let by = |c: u8, a: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
        Picture { w: b.w as usize, h: b.h as usize, px: b.rgba.chunks_exact(4).map(|p| [by(p[0], p[3]), by(p[1], p[3]), by(p[2], p[3]), p[3]]).collect() }
    }

    /// The picture `k` times as large, smoothly (Catmull-Rom), so that what is a pixel wide has a shape.
    pub fn larger(&self, k: usize) -> Picture {
        let taps: Vec<(isize, [f32; 4])> = (0..k)
            .map(|i| {
                let at = (i as f32 + 0.5) / k as f32 - 0.5;
                let t = at - at.floor();
                let w = [((2.0 - t) * t - 1.0) * t, (3.0 * t - 5.0) * t * t + 2.0, ((4.0 - 3.0 * t) * t + 1.0) * t, (t - 1.0) * t * t].map(|v| v / 2.0);
                (at.floor() as isize - 1, w)
            })
            .collect();
        let (w, h) = (self.w * k, self.h * k);
        let mix = |i: usize, n: usize, from: &dyn Fn(usize) -> [f32; 4]| {
            let (o, weights) = &taps[i % k];
            let mut v = [0.0; 4];
            for (j, w) in weights.iter().enumerate() {
                let p = from(((i / k) as isize + o + j as isize).clamp(0, n as isize - 1) as usize);
                (0..4).for_each(|c| v[c] += p[c] * w);
            }
            v
        };
        let wide: Vec<[f32; 4]> = rows(self.h, |ys, out| {
            for y in ys {
                out.extend((0..w).map(|x| mix(x, self.w, &|x| self.px[y * self.w + x].map(f32::from))));
            }
        });
        let px = rows(h, |ys, out| {
            for y in ys {
                out.extend((0..w).map(|x| {
                    let v = mix(y, self.h, &|y| wide[y * w + x]);
                    let a = v[3].round().clamp(0.0, 255.0);
                    [v[0].round().clamp(0.0, a) as u8, v[1].round().clamp(0.0, a) as u8, v[2].round().clamp(0.0, a) as u8, a as u8]
                }));
            }
        });
        Picture { w, h, px }
    }

    /// The pixels of level and upright lines a few pixels thick and all of one colour, such as a grid's: their colour is
    /// one of its own, though no area of it is even.
    fn ruled(&self, even: u8) -> Vec<bool> {
        let mut out = vec![false; self.w * self.h];
        let near = |a: usize, b: usize, by: u8| (0..4).all(|k| self.px[a][k].abs_diff(self.px[b][k]) <= by);
        for (n, m, on, over) in [(self.h, self.w, 1, self.w), (self.w, self.h, self.w, 1)] {
            for y in 0..n {
                let at = |x: usize| y * over + x * on;
                let mut x = 0;
                while x < m {
                    let from = x;
                    while x < m && near(at(x), at(from), 2) {
                        x += 1;
                    }
                    if x - from < LONG {
                        continue;
                    }
                    // What is beside it, on both sides: lighter, or darker, but not one of each.
                    let i = at((from + x) / 2);
                    let up = (1..=4.min(y)).map(|d| i - d * over).find(|&j| !near(i, j, even));
                    let down = (1..=4.min(n - 1 - y)).map(|d| i + d * over).find(|&j| !near(i, j, even));
                    if let (Some(a), Some(b)) = (up, down) {
                        let far = |j: usize, k: usize| self.px[j][k] as i32 - self.px[i][k] as i32;
                        let k = (0..4).max_by_key(|&k| far(a, k).abs()).unwrap();
                        if far(a, k) * far(b, k) > 0 && far(b, k).abs() > even as i32 {
                            (from..x).for_each(|x| out[at(x)] = true);
                        }
                    }
                }
            }
        }
        out
    }

    /// Whether edges are soft, with pixels between the colours on both sides.
    pub fn soft(&self) -> bool {
        let (mut edge, mut mixed) = (0, 0);
        for i in (0..self.w * self.h).step_by((self.w * self.h / 400_000).max(1)) {
            let (x, y) = (i % self.w, i / self.w);
            if x == 0 || y == 0 || x + 1 == self.w || y + 1 == self.h {
                continue;
            }
            for d in [1, self.w] {
                let (a, b) = (self.px[i - d], self.px[i + d]);
                let Some(c) = (0..4).max_by_key(|&c| a[c].abs_diff(b[c])).filter(|&c| a[c].abs_diff(b[c]) > 60) else { continue };
                let t = (self.px[i][c] as f32 - a[c] as f32) / (b[c] as f32 - a[c] as f32);
                edge += 1;
                mixed += (0.1..0.9).contains(&t) as usize;
            }
        }
        mixed * 6 > edge
    }

    /// The greatest difference in any channel to the four pixels round `i`.
    fn step(&self, i: usize) -> u8 {
        let (x, y) = (i % self.w, i / self.w);
        let c = self.px[i];
        let near = [(x > 0).then(|| i - 1), (x + 1 < self.w).then(|| i + 1), (y > 0).then(|| i - self.w), (y + 1 < self.h).then(|| i + self.w)];
        near.into_iter().flatten().map(|j| (0..4).map(|k| c[k].abs_diff(self.px[j][k])).max().unwrap()).max().unwrap_or(0)
    }

    /// The greatest difference in any colour within `r` pixels of (`x`, `y`), which must be that far inside.
    fn range(&self, x: usize, y: usize, r: usize) -> u8 {
        let (mut lo, mut hi) = ([255; 3], [0; 3]);
        for p in (y - r..=y + r).flat_map(|y| &self.px[y * self.w + x - r..=y * self.w + x + r]) {
            (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k])));
        }
        (0..3).map(|k| hi[k] - lo[k]).max().unwrap()
    }

    /// How grainy the picture is, 0 to 255: the spread (standard deviation) of even areas. And how dirty beside its
    /// edges, 0 to 1, as JPEG makes them: how much there is nearly, but not quite, of one colour.
    pub fn noise(&self) -> (f64, f64) {
        if self.w < 5 || self.h < 5 {
            return (0.0, 0.0);
        }
        let mut seen = [0usize; 1024];
        let (mut beside, mut dirty) = (0, 0);
        let every = (self.w * self.h / 200_000).max(1);
        for i in (0..self.w * self.h).step_by(every) {
            let (x, y) = (i % self.w, i / self.w);
            if x < 2 || y < 2 || x + 2 >= self.w || y + 2 >= self.h {
                continue;
            }
            let v = |i: usize| self.px[i][1] as i32;
            let w = self.w;
            // (Immerkær 1996.)
            let l = v(i - w - 1) + v(i - w + 1) + v(i + w - 1) + v(i + w + 1) - 2 * (v(i - 1) + v(i + 1) + v(i - w) + v(i + w)) + 4 * v(i);
            let l = (l.unsigned_abs() as usize).min(1023);
            seen[l] += 1;
            let near = self.range(x, y, 1);
            if near <= 16 && self.range(x, y, 2) > 60 {
                beside += 1;
                dirty += (near > 0) as usize;
            }
        }
        let (mut sum, n) = (0, seen.iter().sum::<usize>());
        let mid = seen.iter().position(|c| { sum += c; sum * 2 > n }).unwrap_or(0) as f64 / (0.6745 * 6.0);
        (mid, if beside > 20 { ((dirty as f64 / beside as f64 - 0.3) / 0.5).clamp(0.0, 1.0) } else { 0.0 })
    }
}

/// Where a colour looks alike: L 0..100, a and b on the same scale (OKLab, its darkest tones drawn together as the eye
/// has them).
pub fn look(c: Px) -> [f32; 3] {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(c[0]), lin(c[1]), lin(c[2]));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let light = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let v = 1.170_873_8 * light - 0.206;
    let light = (v + (v * v + 0.140_504_85 * light).sqrt()) / 2.0;
    [100.0 * light, 100.0 * (1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s), 100.0 * (0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s)]
}

pub fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// How far `c` is on the way from `a` to `b` (0..1), and how far off that way.
fn between(c: Px, a: Px, b: Px) -> (f32, f32) {
    let (mut dot, mut len) = (0.0f32, 0.0f32);
    for k in 0..4 {
        let (v, w) = (c[k] as f32 - a[k] as f32, b[k] as f32 - a[k] as f32);
        dot += v * w;
        len += w * w;
    }
    let t = if len > 0.0 { dot / len } else { 0.0 };
    let off = (0..4).map(|k| (c[k] as f32 - a[k] as f32 - t * (b[k] as f32 - a[k] as f32)).powi(2)).sum::<f32>().sqrt();
    (t, off)
}

/// Is a colour a mix of three, as where three areas meet?
fn among(c: Px, [a, b, d]: [Px; 3]) -> bool {
    let to = |p: Px| [0, 1, 2].map(|k| p[k] as f32 - a[k] as f32);
    let dot = |p: [f32; 3], q: [f32; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let (b, d, c) = (to(b), to(d), to(c));
    let (bb, dd, bd, cb, cd) = (dot(b, b), dot(d, d), dot(b, d), dot(c, b), dot(c, d));
    let det = bb * dd - bd * bd;
    if det < 1.0 {
        return false;
    }
    let (u, v) = ((cb * dd - cd * bd) / det, (cd * bb - cb * bd) / det);
    let off = [0, 1, 2].map(|k| c[k] - b[k] * u - d[k] * v);
    u > -0.02 && v > -0.02 && u + v < 1.02 && dot(off, off) < 20.0 * 20.0
}

/// Up to `n` colours (0: as many as it takes) that the picture is made of. Soft edges between two of them are no
/// colours of their own. With each, whether it is a mix of others that long thin lines have. `fine` (0..1): how small a difference counts when `n` is 0.
pub fn colours(p: &Picture, n: usize, fine: f64, (noise, dirt): (f64, f64), rules: bool) -> Vec<(Px, bool)> {
    let even = (10.0 + 4.0 * noise).min(60.0) as u8;
    // Every colour with how much there is of it in even areas, and at edges.
    let mut bins: HashMap<u32, [f64; 8]> = HashMap::new();
    let every = (p.px.len() / 2_000_000).max(1);
    let steps: Vec<u8> = rows(p.h, |ys, out| out.extend((ys.start * p.w..ys.end * p.w).map(|i| p.step(i))));
    let ruled = if rules { p.ruled(even) } else { vec![false; p.px.len()] };
    let solid = (1.0 + 4.0 * noise).min(even as f64) as u8;
    for i in (0..p.px.len()).step_by(every) {
        let c = p.px[i];
        if c[3] < 250 {
            continue;
        }
        let e = bins.entry((c[0] as u32 >> 2) << 12 | (c[1] as u32 >> 2) << 6 | c[2] as u32 >> 2).or_default();
        let flat = steps[i] <= even || ruled[i];
        let v = if flat { 1.0 } else { 0.01 };
        for k in 0..3 {
            e[k] += c[k] as f64 * v;
        }
        e[3] += v;
        e[4] += flat as u8 as f64;
        e[6] += 1.0;
        // Within a patch all of one colour.
        let (x, y) = (i % p.w, i / p.w);
        let patch = || x > 1 && y > 1 && x + 2 < p.w && y + 2 < p.h && [i, i - 1, i + 1, i - p.w, i + p.w, i - p.w - 1, i - p.w + 1, i + p.w - 1, i + p.w + 1].iter().all(|&j| steps[j] <= solid);
        e[5] += (ruled[i] || flat && patch()) as u8 as f64;
        e[7] += ruled[i] as u8 as f64;
    }
    struct Bin {
        c: Px,
        look: [f32; 3],
        sum: [f64; 4],
        flat: f64,
        solid: f64,
        all: f64,
        ruled: f64,
        far: f32,
    }
    let mut bins: Vec<(u32, [f64; 8])> = bins.into_iter().collect();
    bins.sort_unstable_by_key(|b| b.0);
    let mut bins: Vec<Bin> = bins
        .into_iter()
        .map(|(_, e)| {
            let c = [0, 1, 2].map(|k| (e[k] / e[3]).round() as u8);
            let c = [c[0], c[1], c[2], 255];
            Bin { c, look: look(c), sum: [e[0], e[1], e[2], e[3]], flat: e[4], solid: e[5], all: e[6], ruled: e[7], far: f32::MAX }
        })
        .collect();
    if bins.is_empty() {
        return vec![];
    }
    let most = if n == 0 { 256 } else { n };
    let least = if n == 0 { 14.0 - 11.0 * fine as f32 } else { 2.0 + 3.5 * dirt as f32 } + noise as f32 * 0.3;
    let mut out: Vec<(Px, bool)> = vec![];
    while out.len() < most {
        let next = if out.is_empty() {
            bins.iter().max_by(|a, b| a.sum[3].total_cmp(&b.sum[3])).map(|b| b.c)
        } else {
            // Between two others, and nowhere in a patch of its own. Or nearly all of another, in a line so thin that
            // there is paper in each of its pixels.
            let mixed = |b: &Bin| {
                b.flat < 16.0 + 60.0 * dirt && b.solid < 4.0 && out.iter().enumerate().any(|(i, x)| out[i + 1..].iter().any(|y| { let (t, off) = between(b.c, x.0, y.0); (0.04..0.96).contains(&t) && off < 26.0 }))
                    || b.flat < 2.0 && b.solid < 1.0 && out.len() < 24 && (0..out.len()).any(|i| (0..i).any(|j| (0..j).any(|k| among(b.c, [out[i].0, out[j].0, out[k].0]))))
                    || b.ruled > 0.0 && b.solid - b.ruled < 4.0 && out[1..].iter().any(|y| { let (t, off) = between(b.c, out[0].0, y.0); (0.5..0.98).contains(&t) && off < 12.0 })
            };
            let mut ranked: Vec<(f64, &Bin)> = bins.iter().filter(|b| b.far > least).map(|b| (b.sum[3] * (b.far as f64).powi(2), b)).collect();
            ranked.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
            // A near copy of a colour already found, or a rare one, with no patch of its own, is dirt.
            let stray = |b: &Bin| {
                let like = |r: f32, v: fn(&Bin) -> f64| bins.iter().filter(|c| apart(c.look, b.look) < r).map(v).sum::<f64>();
                like(3.0, |b| b.solid) < 12.0 && (b.far < least + 10.0 * dirt as f32 || like(6.0, |b| b.all) * (every as f64) < 40.0)
            };
            ranked.into_iter().map(|r| r.1).find(|b| !mixed(b) && !(dirt > 0.0 && stray(b))).map(|b| b.c)
        };
        let Some(c) = next else { break };
        let l = look(c);
        out.push((c, bins.iter().any(|b| b.flat >= 4.0 && apart(b.look, l) < 3.0)));
        bins.iter_mut().for_each(|b| b.far = b.far.min(apart(b.look, l)));
    }
    // Each colour in the middle of what goes to it. One seen in thin lines only stays the darkest (or the most
    // different) there is: the rest of the line is mixed with what is beside it.
    for _ in 0..8 {
        let looks: Vec<[f32; 3]> = out.iter().map(|c| look(c.0)).collect();
        let mut sums = vec![[0.0f64; 4]; out.len()];
        for b in bins.iter().filter(|b| b.flat > 0.0) {
            let k = (0..looks.len()).min_by(|&i, &j| apart(b.look, looks[i]).total_cmp(&apart(b.look, looks[j]))).unwrap();
            for (s, v) in sums[k].iter_mut().zip(b.sum) {
                *s += v;
            }
        }
        let mut moved = false;
        for ((c, flat), s) in out.iter_mut().zip(&sums) {
            if *flat && s[3] > 0.0 {
                let m = [0, 1, 2].map(|k| (s[k] / s[3]).round() as u8);
                moved |= m != c[..3];
                *c = [m[0], m[1], m[2], 255];
            }
        }
        if !moved {
            break;
        }
    }
    let mut seen: Vec<(Px, bool)> = vec![];
    let all: Vec<Px> = out.iter().map(|c| c.0).collect();
    for c in all.iter().copied() {
        let mix = all.iter().any(|&a| all.iter().any(|&b| { let (t, off) = between(c, a, b); (0.04..0.96).contains(&t) && off < 26.0 }));
        let l = look(c);
        // (Some have come nearer to each other on the way.)
        if !seen.iter().any(|s| s.0 == c || apart(look(s.0), l) < least * 0.8) {
            let like = |v: fn(&Bin) -> f64| bins.iter().filter(|b| apart(b.look, l) < 3.0).map(v).sum::<f64>();
            seen.push((c, mix && like(|b| b.ruled) > 0.0 && like(|b| b.solid - b.ruled) < 4.0));
        }
    }
    seen
}

/// How long (px) a line has to be for its colour to count as one.
const LONG: usize = 24;

/// The left-out label: what is transparent, or the background.
pub const NONE: u16 = 0;
const OUTSIDE: u16 = u16::MAX;

/// The picture as areas of one label each. Label 0 is left out.
pub struct Regions {
    pub w: usize,
    pub h: usize,
    pub label: Vec<u16>,
    /// The colour each pixel was found to have, before that became a label: an index in `colours`.
    pub tint: Vec<u16>,
    colours: Vec<Px>,
    /// How many times larger than the picture it came from.
    scale: usize,
    /// The area each pixel is in, from 1.
    pub area: Vec<u32>,
    /// Label and size of each area (index 0 unused).
    pub areas: Vec<(u16, usize)>,
}

/// Which pixels of the four round a grid corner hang together across it.
#[derive(Clone, Copy, PartialEq)]
enum Across {
    No,
    /// Top left with bottom right.
    Down,
    /// Top right with bottom left.
    Up,
}

impl Regions {
    /// The nearest of `colours` (index 0: transparent) for each pixel, soft edges parted in their middle, thin
    /// lines kept in one piece. `to` makes labels of them, seeing how many pixels of each there are all round the
    /// picture's rim. Areas under `speck` pixels go.
    pub fn new(p: &Picture, colours: &[(Px, bool)], to: impl FnOnce(&[usize]) -> Vec<u16>, speck: f64, (noise, dirt): (f64, f64), scale: usize) -> Regions {
        let (w, h) = (p.w, p.h);
        let looks: Vec<[f32; 3]> = colours.iter().map(|&c| look(c.0)).collect();
        let mut label: Vec<u16> = rows(h, |ys, out| {
            let mut table = vec![0u16; 1 << 18];
            out.extend(p.px[ys.start * w..ys.end * w].iter().map(|c| {
                if c[3] < 128 {
                    return NONE;
                }
                // Seen as it would be on white, if a little transparent.
                let c = if c[3] == 255 { *c } else { let v = 255 - c[3]; [c[0] + v, c[1] + v, c[2] + v, 255] };
                let k = (c[0] as usize >> 2) << 12 | (c[1] as usize >> 2) << 6 | c[2] as usize >> 2;
                if table[k] == 0 {
                    let l = look(c);
                    table[k] = (1..looks.len()).min_by(|&i, &j| apart(l, looks[i]).total_cmp(&apart(l, looks[j]))).unwrap_or(1) as u16;
                }
                table[k]
            }));
        });
        let even = (10.0 + 4.0 * noise).min(60.0) as u8;
        let cols: Vec<Px> = colours.iter().map(|c| c.0).collect();
        // What a mixed pixel is, and what it is the thin middle of. It is not `not`.
        let mix = |i: usize, first: &[u16], not: Option<u16>| -> Option<(u16, Option<u16>)> {
            let (x, y) = (i % w, i / w);
            let c = p.px[i];
            let own = first[i];
            // Well inside something of its own colour, it is no mix.
            let near = |dx: isize, dy: isize| { let (x, y) = (x as isize + dx, y as isize + dy); (x >= 0 && y >= 0 && x < w as isize && y < h as isize).then(|| y as usize * w + x as usize) };
            let same = |dx, dy| near(dx, dy).is_none_or(|j| first[j] == own && (0..4).all(|k| p.px[j][k].abs_diff(c[k]) <= even));
            if not.is_none() && [(-1, -1), (1, -1), (-1, 1), (1, 1)].iter().any(|&(dx, dy)| same(dx, 0) && same(0, dy) && same(dx, dy)) {
                return None;
            }
            // The colours round it, and the two furthest apart that it can be a mix of.
            let mut round: Vec<u16> = Vec::with_capacity(8);
            for dy in -2..=2 {
                for dx in -2..=2 {
                    if let Some(j) = near(dx, dy).filter(|&j| !round.contains(&first[j]) && Some(first[j]) != not) {
                        round.push(first[j]);
                    }
                }
            }
            let mut best: Option<(f32, u16, u16, f32)> = None;
            for (n, &a) in round.iter().enumerate() {
                for &b in &round[n + 1..] {
                    let (ca, cb) = (cols[a as usize], cols[b as usize]);
                    let long = (0..4).map(|k| (ca[k] as f32 - cb[k] as f32).powi(2)).sum::<f32>().sqrt();
                    let (t, off) = between(c, ca, cb);
                    if (-0.15..=1.15).contains(&t) && off <= (long * 0.12).max(18.0 + 2.0 * noise as f32 + 20.0 * dirt as f32) && best.is_none_or(|m| long > m.0) && long > 24.0 {
                        best = Some((long, a, b, t));
                    }
                }
            }
            // None there is pure, as in small letters: one of those round it with whichever fits best.
            if best.is_none() && (not.is_some() || apart(looks[own as usize], look(c)) > 5.0) {
                let mut least = 18.0 + 2.0 * noise as f32 + 20.0 * dirt as f32;
                for &a in &round {
                    for b in 1..cols.len() as u16 {
                        let (t, off) = between(c, cols[a as usize], cols[b as usize]);
                        if a != b && Some(b) != not && (0.1..=1.1).contains(&t) && off < least {
                            least = off;
                            best = Some((0.0, a, b, t));
                        }
                    }
                }
            }
            let Some((_, a, b, t)) = best else { return not.and_then(|_| Some((*round.first()?, None))) };
            let mine = if t >= 0.5 { b } else { a };
            let mut thin = None;
            // A line thinner than a pixel is nowhere full: its middle counts, where it goes on from a fuller part.
            for (from, to, t) in [(a, b, t), (b, a, 1.0 - t)] {
                if mine != from || t < 0.2 {
                    continue;
                }
                let part = |dx, dy| near(dx, dy).map_or(0.0, |j| { let (t, off) = between(p.px[j], cols[from as usize], cols[to as usize]); if off < 40.0 { t } else { 0.0 } });
                if [(1, 0), (0, 1), (1, 1), (1, -1)].iter().any(|&(dx, dy)| { let (l, r) = (part(-dx, -dy), part(dx, dy)); l < t - 0.1 && (r < t - 0.1 || r <= t && part(2 * dx, 2 * dy) < t - 0.1) }) {
                    thin = Some(to);
                }
            }
            Some((mine, thin))
        };
        let edges: Vec<(u32, (u16, Option<u16>))> = rows(h, |ys, out| out.extend((ys.start * w..ys.end * w).filter(|&i| p.step(i) > even).filter_map(|i| Some((i as u32, mix(i, &label, None)?)))));
        let mut thin: HashMap<u32, u16> = HashMap::new();
        let mut set = |label: &mut [u16], edges: Vec<(u32, (u16, Option<u16>))>| {
            for (i, (mine, over)) in edges {
                label[i as usize] = mine;
                match over { Some(t) => thin.insert(i, t), None => thin.remove(&i) };
            }
        };
        set(&mut label, edges);
        // The colour of a grid's lines is found in long lines only: elsewhere it is a mix of others.
        if colours.iter().any(|c| c.1) {
            let mut r = Regions { w, h, tint: vec![], label, colours: vec![], scale, area: vec![], areas: vec![] };
            r.number();
            let mut size = vec![[usize::MAX, 0, usize::MAX, 0]; r.areas.len()];
            for (i, &a) in r.area.iter().enumerate().filter(|(i, _)| colours[r.label[*i] as usize].1) {
                let (x, y, s) = (i % w, i / w, &mut size[a as usize]);
                *s = [s[0].min(x), s[1].max(x), s[2].min(y), s[3].max(y)];
            }
            let bad = |i: usize| colours[r.label[i] as usize].1 && { let s = size[r.area[i] as usize]; s[1] - s[0] < LONG * scale && s[3] - s[2] < LONG * scale };
            let again: Vec<(u32, (u16, Option<u16>))> = (0..w * h).filter(|&i| bad(i)).filter_map(|i| Some((i as u32, mix(i, &r.label, Some(r.label[i]))?))).collect();
            label = r.label;
            set(&mut label, again);
        }
        let colours = cols.clone();
        let mut thin_at = thin;
        let mut todo: Vec<u32> = thin_at.keys().copied().collect();
        todo.sort_unstable();
        while let Some(i) = todo.pop() {
            let Some(&to) = thin_at.get(&i) else { continue };
            let (x, y) = (i as isize % w as isize, i as isize / w as isize);
            let round = || (-1..=1).flat_map(move |dy| (-1..=1).map(move |dx| (x + dx, y + dy))).filter(|&(x, y)| x >= 0 && y >= 0 && x < w as isize && y < h as isize).map(|(x, y)| y as usize * w + x as usize);
            if round().any(|j| label[j] == to) {
                label[i as usize] = to;
                thin_at.remove(&i);
                todo.extend(round().map(|j| j as u32).filter(|j| thin_at.contains_key(j)));
            }
        }
        let mut rim = vec![0; colours.len()];
        (0..w).flat_map(|x| [x, (h - 1) * w + x]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1])).for_each(|i| rim[label[i] as usize] += 1);
        let to = to(&rim);
        let tint = label;
        let mut r = Regions { w, h, label: tint.iter().map(|&t| to[t as usize]).collect(), tint, colours, scale, area: vec![], areas: vec![] };
        r.number();
        if r.unspeck(speck, &looks) {
            r.number();
        }
        r
    }

    /// Which of the four pixels round corner (`x`, `y`) hang together across it.
    fn across(&self, x: usize, y: usize) -> Across {
        if x == 0 || y == 0 || x == self.w || y == self.h {
            return Across::No;
        }
        let at = |x: usize, y: usize| self.label[y * self.w + x];
        let (a, b, c, d) = (at(x - 1, y - 1), at(x, y - 1), at(x - 1, y), at(x, y));
        match (a == d && a != b && a != c, b == c && b != a && b != d) {
            (false, false) => Across::No,
            (true, false) => Across::Down,
            (false, true) => Across::Up,
            (true, true) => {
                // The one there is less of round here is the line.
                let (mut na, mut nb) = (0, 0);
                for y in y.saturating_sub(3)..(y + 3).min(self.h) {
                    for x in x.saturating_sub(3)..(x + 3).min(self.w) {
                        let l = at(x, y);
                        na += (l == a) as u32;
                        nb += (l == b) as u32;
                    }
                }
                if na < nb || na == nb && a < b { Across::Down } else { Across::Up }
            }
        }
    }

    /// Finds the areas: pixels of one label that hang together.
    fn number(&mut self) {
        let (w, h) = (self.w, self.h);
        let mut up: Vec<u32> = (0..(w * h) as u32).collect();
        fn root(up: &mut [u32], mut i: u32) -> u32 {
            while up[i as usize] != i {
                up[i as usize] = up[up[i as usize] as usize];
                i = up[i as usize];
            }
            i
        }
        let join = |up: &mut Vec<u32>, a: usize, b: usize| {
            let (a, b) = (root(up, a as u32), root(up, b as u32));
            up[a.max(b) as usize] = a.min(b);
        };
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x > 0 && self.label[i] == self.label[i - 1] {
                    join(&mut up, i, i - 1);
                }
                if y > 0 && self.label[i] == self.label[i - w] {
                    join(&mut up, i, i - w);
                }
                match self.across(x, y) {
                    Across::No => {}
                    Across::Down => join(&mut up, i, i - w - 1),
                    Across::Up => join(&mut up, i - 1, i - w),
                }
            }
        }
        self.area = vec![0; w * h];
        self.areas = vec![(NONE, 0)];
        for i in 0..w * h {
            let r = root(&mut up, i as u32) as usize;
            if self.area[r] == 0 {
                self.area[r] = self.areas.len() as u32;
                self.areas.push((self.label[i], 0));
            }
            self.area[i] = self.area[r];
            self.areas[self.area[i] as usize].1 += 1;
        }
    }

    /// Gives areas too small to matter to what they lie in: faint ones sooner. True if there were any.
    fn unspeck(&mut self, speck: f64, looks: &[[f32; 3]]) -> bool {
        let mut small: Vec<(usize, u32)> = self.areas.iter().enumerate().skip(1).filter(|(_, a)| (a.1 as f64) < speck * 25.0).map(|(k, a)| (a.1, k as u32)).collect();
        if small.is_empty() || speck <= 0.0 {
            return false;
        }
        small.sort_unstable();
        let mut of: HashMap<u32, Vec<u32>> = small.iter().map(|s| (s.1, vec![])).collect();
        for (i, a) in self.area.iter().enumerate() {
            if let Some(v) = of.get_mut(a) {
                v.push(i as u32);
            }
        }
        let mut any = false;
        for (size, k) in small {
            let px = &of[&k];
            let mut round: HashMap<u16, (usize, u16)> = HashMap::new();
            for &i in px {
                let (x, y) = (i as usize % self.w, i as usize / self.w);
                let i = i as usize;
                for j in [(x > 0).then(|| i - 1), (x + 1 < self.w).then(|| i + 1), (y > 0).then(|| i - self.w), (y + 1 < self.h).then(|| i + self.w)].into_iter().flatten() {
                    if self.area[j] != k {
                        let e = round.entry(self.label[j]).or_insert((0, self.tint[j]));
                        e.0 += 1;
                    }
                }
            }
            let mine = self.tint[px[0] as usize];
            // The most like it of those round it, unless it hardly touches that.
            let fits = |(l, (n, tint)): (&u16, &(usize, u16))| (*n as f32 * (-apart(looks[mine as usize], looks[*tint as usize]) / 15.0).exp(), *l);
            let Some((&to, &(_, tint))) = round.iter().max_by(|a, b| fits(*a).partial_cmp(&fits(*b)).unwrap()) else { continue };
            // (The dot of a small i counts for more than dirt of its size; not a mix where colours meet.)
            let most = if round.len() == 1 { 1.6 } else { 1.0 };
            let faint = if tint == 0 || mine == 0 { most } else { (apart(looks[mine as usize], looks[tint as usize]) as f64 / 40.0).min(most) };
            if size as f64 * faint * faint < speck {
                for &i in px {
                    (self.label[i as usize], self.tint[i as usize]) = (to, tint);
                }
                any = true;
            }
        }
        any
    }

    fn at(&self, x: isize, y: isize) -> u16 {
        if x < 0 || y < 0 || x >= self.w as isize || y >= self.h as isize { OUTSIDE } else { self.label[y as usize * self.w + x as usize] }
    }

    /// The area at a pixel, 0 outside the picture.
    pub fn area_at(&self, x: isize, y: isize) -> u32 {
        if x < 0 || y < 0 || x >= self.w as isize || y >= self.h as isize { 0 } else { self.area[y as usize * self.w + x as usize] }
    }

    /// Pixels to the left and right of where one stands at a corner, and those ahead, looking `dir`
    /// (0 east, 1 south, 2 west, 3 north).
    fn round(x: usize, y: usize, dir: u8) -> [(isize, isize); 4] {
        let (x, y) = (x as isize, y as isize);
        let (a, b, c, d) = ((x - 1, y - 1), (x, y - 1), (x - 1, y), (x, y));
        match dir {
            0 => [a, c, b, d],
            1 => [b, a, d, c],
            2 => [d, b, c, a],
            _ => [c, d, a, b],
        }
    }

    /// Every line between two areas, from one meeting point of three or more to the next, or closed.
    pub fn borders(&self) -> Vec<Border> {
        let (w, h) = (self.w, self.h);
        // Whether the step from a corner to the east or to the south is a border, and has been taken.
        let mut taken = vec![0u8; (w + 1) * (h + 1)];
        let leads = |x: usize, y: usize, dir: u8| {
            let [_, _, l, r] = Self::round(x, y, dir);
            let (l, r) = (self.at(l.0, l.1), self.at(r.0, r.1));
            l != r
        };
        let node = |x: usize, y: usize| (0..4).filter(|&d| leads(x, y, d)).count() > 2 && self.across(x, y) == Across::No;
        let key = |x: usize, y: usize, dir: u8| match dir {
            0 => (y * (w + 1) + x, 1),
            1 => (y * (w + 1) + x, 2),
            2 => (y * (w + 1) + x - 1, 1),
            _ => ((y - 1) * (w + 1) + x, 2),
        };
        let go = |x: usize, y: usize, dir: u8| match dir {
            0 => (x + 1, y),
            1 => (x, y + 1),
            2 => (x - 1, y),
            _ => (x, y - 1),
        };
        let mut out = vec![];
        let mut walk = |x0: usize, y0: usize, dir: u8, open: bool| {
            let k = key(x0, y0, dir);
            if taken[k.0] & k.1 != 0 {
                return;
            }
            let [_, _, l, r] = Self::round(x0, y0, dir);
            let (left, right) = (self.area_at(l.0, l.1), self.area_at(r.0, r.1));
            let (mut x, mut y, mut dir, mut steps) = (x0, y0, dir, vec![]);
            loop {
                let k = key(x, y, dir);
                taken[k.0] |= k.1;
                steps.push(dir);
                (x, y) = go(x, y, dir);
                if open && node(x, y) {
                    break;
                }
                dir = match self.across(x, y) {
                    Across::No => [dir, (dir + 3) % 4, (dir + 1) % 4].into_iter().find(|&d| leads(x, y, d)).unwrap(),
                    a if (a == Across::Up) == dir.is_multiple_of(2) => (dir + 3) % 4,
                    _ => (dir + 1) % 4,
                };
                if !open && (x, y) == (x0, y0) && dir == steps[0] {
                    break;
                }
            }
            out.push(Border { from: (x0 as u32, y0 as u32), to: (x as u32, y as u32), open, left, right, steps });
        };
        for y in 0..=h {
            for x in 0..=w {
                if node(x, y) {
                    (0..4).filter(|&d| leads(x, y, d)).for_each(|d| walk(x, y, d, true));
                }
            }
        }
        for y in 0..=h {
            for x in 0..=w {
                if leads(x, y, 0) {
                    walk(x, y, 0, false);
                }
            }
        }
        out
    }

    /// Where the edge really is at each step of `b`: points about a pixel apart.
    pub fn edge(&self, p: &Picture, b: &Border) -> Vec<Point> {
        let n = b.steps.len();
        let mut at = Vec::with_capacity(n + 1);
        let (mut x, mut y) = (b.from.0 as f64, b.from.1 as f64);
        at.push((x, y));
        for d in &b.steps {
            (x, y) = [(x + 1.0, y), (x, y + 1.0), (x - 1.0, y), (x, y - 1.0)][*d as usize];
            at.push((x, y));
        }
        let mid = |i: usize| Point::new((at[i].0 + at[i + 1].0) / 2.0, (at[i].1 + at[i + 1].1) / 2.0);
        let rim = b.left == 0 || b.right == 0;
        let mut out: Vec<Point> = Vec::with_capacity(n);
        for i in 0..n {
            let m = mid(i);
            if rim {
                out.push(m);
                continue;
            }
            // A step across the way the line runs says little of where it is.
            let (back, on) = if b.open { (mid(i.saturating_sub(3)), mid((i + 3).min(n - 1))) } else { (mid((i + n - 3 % n) % n), mid((i + 3) % n)) };
            let way = on - back;
            let dir = b.steps[i];
            let flat = dir.is_multiple_of(2);
            if n > 4 && (if flat { way.x.abs() < way.y.abs() } else { way.y.abs() < way.x.abs() }) {
                continue;
            }
            // From the left of the step to its right.
            let to: (isize, isize) = [(0, 1), (-1, 0), (0, -1), (1, 0)][dir as usize];
            let [_, _, l, r] = Self::round(at[i].0 as usize, at[i].1 as usize, dir);
            let off = self.shift(p, l, r, to);
            out.push(m + Vec2::new(to.0 as f64, to.1 as f64) * off);
        }
        out
    }

    /// How far the edge between pixels `l` and `r` is from the middle between them toward `r`, looking along `to`.
    fn shift(&self, p: &Picture, l: (isize, isize), r: (isize, isize), to: (isize, isize)) -> f64 {
        let (la, ra) = (self.at(l.0, l.1), self.at(r.0, r.1));
        let tint = |q: (isize, isize)| self.colours[self.tint[q.1 as usize * self.w + q.0 as usize] as usize];
        let (cl, cr) = (tint(l), tint(r));
        // The share of the right colour, k pixels right of the edge (0 is `r`, -1 is `l`).
        let share = |k: isize| {
            let q = (r.0 + to.0 * k, r.1 + to.1 * k);
            let of = self.at(q.0, q.1);
            (of != OUTSIDE).then(|| (of, between(p.px[q.1 as usize * self.w + q.0 as usize], cl, cr).0.clamp(0.0, 1.0) as f64))
        };
        let reach = 1 + 2 * self.scale as isize;
        // What is thinner than a pixel or two and nowhere full: its whole share, round its middle.
        for (own, other, sign) in [(ra, la, 1isize), (la, ra, -1)] {
            let of = |k: isize| share(if sign > 0 { k } else { -1 - k }).map(|(l, s)| (l, if sign > 0 { s } else { 1.0 - s }));
            let run = (0..reach).take_while(|&k| of(k).is_some_and(|s| s.0 == own)).count() as isize;
            if run == 0 || run >= reach || of(run).is_none_or(|s| s.0 != other) || (0..run).any(|k| of(k).unwrap().1 > 0.9) {
                continue;
            }
            let (mut sum, mut mean) = (0.0, 0.0);
            let mut last = 1.0;
            for k in 0..run {
                let s = of(k).unwrap().1;
                sum += s;
                mean += s * (k as f64 + 0.5);
            }
            for (from, way) in [(-1, -1), (run, 1)] {
                last = f64::min(last, of(from - way).map_or(0.0, |s| s.1));
                let mut k = from;
                while let Some((_, s)) = of(k).filter(|s| s.0 == other && s.1 > 0.03 && s.1 <= last + 0.02 && (k - from).abs() < reach - 1) {
                    sum += s;
                    mean += s * (k as f64 + 0.5);
                    last = s;
                    k += way;
                }
                last = 1.0;
            }
            if sum > 0.0 {
                return ((mean / sum - sum / 2.0) * sign as f64).clamp(-0.4 * reach as f64, 0.4 * reach as f64);
            }
        }
        // Else the shares of both on either side, up to where each is pure.
        let mut off = 0.0;
        for (sign, own) in [(1isize, ra), (-1, la)] {
            let mut last: f64 = 0.0;
            for k in 0..reach {
                let Some((of, s)) = share(if sign > 0 { k } else { -1 - k }) else { break };
                let s = if sign > 0 { s } else { 1.0 - s };
                if of != own || s < last - 0.03 {
                    break;
                }
                off += (1.0 - s) * sign as f64;
                last = s;
                if s > 0.98 {
                    break;
                }
            }
            // A slow change from one to the other: where it is half way.
            if last < 0.85 {
                let (a, b) = (share(-1).unwrap().1, share(0).unwrap().1);
                return if b - a > 0.05 { ((0.5 - a) / (b - a)).clamp(0.0, 1.0) - 0.5 } else { 0.0 };
            }
        }
        off.clamp(-0.4 * reach as f64, 0.4 * reach as f64)
    }
}

/// A line between two areas, as steps along pixel edges (0 east, 1 south, 2 west, 3 north).
pub struct Border {
    pub from: (u32, u32),
    pub to: (u32, u32),
    /// From one meeting point to another (else closed).
    pub open: bool,
    /// The areas on its left and right (0: outside the picture).
    pub left: u32,
    pub right: u32,
    pub steps: Vec<u8>,
}

impl Border {
    /// The area it goes round, in pixels: positive clockwise as seen.
    pub fn turn(&self) -> f64 {
        let (mut x, mut sum) = (self.from.0 as f64, 0.0);
        for d in &self.steps {
            match d {
                0 => x += 1.0,
                1 => sum += x,
                2 => x -= 1.0,
                _ => sum -= x,
            }
        }
        sum
    }

    /// The border as its pixels have it: the picture's rim.
    pub fn square(&self, ends: Option<(Point, Point)>) -> BezPath {
        let mut path = BezPath::new();
        let (mut x, mut y) = (self.from.0 as f64, self.from.1 as f64);
        path.move_to(ends.map_or(Point::new(x, y), |e| e.0));
        for (k, d) in self.steps.iter().enumerate() {
            (x, y) = [(x + 1.0, y), (x, y + 1.0), (x - 1.0, y), (x, y - 1.0)][*d as usize];
            if self.steps.get(k + 1).is_some_and(|n| n != d) {
                path.line_to((x, y));
            }
        }
        match ends {
            Some(e) => path.line_to(e.1),
            None => {
                if self.steps[0] == self.steps[self.steps.len() - 1] {
                    // It began in the middle of a side: from its first corner instead.
                    let mut e = path.elements().to_vec();
                    e.remove(0);
                    if let Some(PathEl::LineTo(p)) = e.first().copied() {
                        e[0] = PathEl::MoveTo(p);
                    }
                    path = BezPath::from_vec(e);
                }
                path.close_path();
            }
        }
        path
    }
}
