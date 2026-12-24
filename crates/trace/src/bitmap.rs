//! Bitmaps: decoding any common format, and the bitmap tools — adjustments,
//! colour modes (greyscale, black-and-white with dithering, paletted,
//! duotone), effects, resampling, colour mask and trimming.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Geometry, Shape};

/// An RGBA image, 8 bits per channel, straight (not premultiplied) alpha.
#[derive(Clone, Debug, PartialEq)]
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Bitmap {
    /// From PNG, JPEG, BMP, GIF, WebP or TIFF bytes.
    pub fn decode(bytes: &[u8]) -> Result<Bitmap, String> {
        if bytes.starts_with(&[0, 0, 0, 12, b'j', b'P', b' ', b' ']) || bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
            return jpeg2000(bytes);
        }
        // TGA has no signature: tried last.
        let img = match image::load_from_memory(bytes) {
            Ok(i) => i,
            // Uncompressed 8-bit palette TIFFs (CorelDRAW's own textures) are not read by the image crate.
            Err(e) if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") => return palette_tiff(bytes).ok_or(format!("not a readable image: {e}")),
            Err(e) => image::load_from_memory_with_format(bytes, image::ImageFormat::Tga).map_err(|_| e).map_err(|e| format!("not a readable image: {e}"))?,
        }
        .to_rgba8();
        Ok(Bitmap { w: img.width(), h: img.height(), rgba: img.into_raw() })
    }

    /// As PNG (how Curvexa stores bitmaps).
    pub fn png(&self) -> Vec<u8> {
        let mut out = vec![];
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        let _ = image::ImageEncoder::write_image(enc, &self.rgba, self.w, self.h, image::ExtendedColorType::Rgba8);
        out
    }

    /// The bitmap of an image object.
    pub fn of(shape: &Shape) -> Option<Bitmap> {
        match &shape.geometry {
            Geometry::Image { png, .. } => Bitmap::decode(png).ok(),
            _ => None,
        }
    }

    pub fn px(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    fn map(&self, mut f: impl FnMut([u8; 4]) -> [u8; 4]) -> Bitmap {
        let mut b = self.clone();
        for p in b.rgba.chunks_mut(4) {
            let n = f([p[0], p[1], p[2], p[3]]);
            p.copy_from_slice(&n);
        }
        b
    }
}

fn clamp8(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

pub fn luminance(p: [u8; 4]) -> f64 {
    (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) / 255.0
}

pub(crate) fn rgb_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = (mx + mn) / 2.0;
    if mx - mn < 1e-12 {
        return (0.0, 0.0, l);
    }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == r { ((g - b) / d).rem_euclid(6.0) } else if mx == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    (h * 60.0, s, l)
}

pub(crate) fn hsl_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    (r + m, g + m, b + m)
}

/// Colour and tone adjustments.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Adjust {
    /// Both -1..=1.
    BrightnessContrast { brightness: f64, contrast: f64 },
    /// Input black and white points (0..1) and gamma (mid-tones; 1 = unchanged).
    Levels { black: f64, white: f64, gamma: f64 },
    /// Hue turn (degrees), saturation and lightness change (-1..=1).
    HueSaturation { hue: f64, saturation: f64, lightness: f64 },
    /// Shift toward red, green, blue (-1..=1 each).
    ColourBalance { r: f64, g: f64, b: f64 },
    Invert,
    Desaturate,
    /// Levels per channel (2..=255).
    Posterise { levels: u32 },
    /// Black below, white above (0..1).
    Threshold { level: f64 },
    /// Selective colour: the pixels of one hue family (0 reds, 1 yellows,
    /// 2 greens, 3 cyans, 4 blues, 5 magentas) made more or less saturated and lighter or darker (-1..=1).
    Selective { family: u8, saturation: f64, lightness: f64 },
    /// Channel mixer (monochrome): grey = r * red + g * green + b * blue.
    ChannelMix { r: f64, g: f64, b: f64 },
    /// Contrast enhancement: the tones stretched so `clip` (0..0.2) of the pixels fall to black and to white.
    ContrastEnhance { clip: f64 },
}

pub fn adjust(b: &Bitmap, a: &Adjust) -> Bitmap {
    match *a {
        Adjust::Selective { family, saturation, lightness } => {
            let centre = family.min(5) as f64 * 60.0;
            b.map(|p| {
                let (h, s, l) = rgb_hsl(p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0);
                // How much the pixel belongs to the family: full within 30 degrees, none past 60.
                let d = ((h - centre + 540.0) % 360.0 - 180.0).abs();
                let w = ((60.0 - d) / 30.0).clamp(0.0, 1.0);
                if w <= 0.0 {
                    return p;
                }
                let s2 = (s * (1.0 + saturation * w)).clamp(0.0, 1.0);
                let l2 = (l + lightness * w * if lightness > 0.0 { 1.0 - l } else { l }).clamp(0.0, 1.0);
                let (r, g, bb) = hsl_rgb(h, s2, l2);
                [clamp8(r * 255.0), clamp8(g * 255.0), clamp8(bb * 255.0), p[3]]
            })
        }
        Adjust::ChannelMix { r, g, b: bl } => b.map(|p| {
            let v = clamp8(p[0] as f64 * r + p[1] as f64 * g + p[2] as f64 * bl);
            [v, v, v, p[3]]
        }),
        Adjust::ContrastEnhance { clip } => {
            let mut hist = [0usize; 256];
            for p in b.rgba.chunks(4) {
                hist[(luminance([p[0], p[1], p[2], p[3]]) * 255.0).round().clamp(0.0, 255.0) as usize] += 1;
            }
            let total: usize = hist.iter().sum();
            let cut = (total as f64 * clip.clamp(0.0, 0.2)) as usize;
            let (mut lo, mut acc) = (0usize, 0usize);
            while lo < 255 && acc + hist[lo] <= cut {
                acc += hist[lo];
                lo += 1;
            }
            let (mut hi, mut acc) = (255usize, 0usize);
            while hi > lo && acc + hist[hi] <= cut {
                acc += hist[hi];
                hi -= 1;
            }
            // The darkest and lightest tones actually present (after clipping) become black and white.
            while lo < hi && hist[lo] == 0 {
                lo += 1;
            }
            while hi > lo && hist[hi] == 0 {
                hi -= 1;
            }
            let span = ((hi - lo) as f64).max(1.0);
            b.map(|p| {
                let f = |v: u8| clamp8((v as f64 - lo as f64) / span * 255.0);
                [f(p[0]), f(p[1]), f(p[2]), p[3]]
            })
        }
        Adjust::BrightnessContrast { brightness, contrast } => {
            let k = (1.0 + contrast.clamp(-1.0, 1.0)).powi(2);
            b.map(|p| {
                let f = |v: u8| clamp8(((v as f64 / 255.0 - 0.5) * k + 0.5 + brightness * 0.5) * 255.0);
                [f(p[0]), f(p[1]), f(p[2]), p[3]]
            })
        }
        Adjust::Levels { black, white, gamma } => {
            let span = (white - black).max(1e-6);
            b.map(|p| {
                let f = |v: u8| clamp8((((v as f64 / 255.0 - black) / span).clamp(0.0, 1.0)).powf(1.0 / gamma.max(0.01)) * 255.0);
                [f(p[0]), f(p[1]), f(p[2]), p[3]]
            })
        }
        Adjust::HueSaturation { hue, saturation, lightness } => b.map(|p| {
            let (h, s, l) = rgb_hsl(p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0);
            let s = (s * (1.0 + saturation)).clamp(0.0, 1.0);
            let l = if lightness >= 0.0 { l + (1.0 - l) * lightness } else { l * (1.0 + lightness) };
            let (r, g, bb) = hsl_rgb(h + hue, s, l.clamp(0.0, 1.0));
            [clamp8(r * 255.0), clamp8(g * 255.0), clamp8(bb * 255.0), p[3]]
        }),
        Adjust::ColourBalance { r, g, b: bl } => b.map(|p| [clamp8(p[0] as f64 + r * 64.0), clamp8(p[1] as f64 + g * 64.0), clamp8(p[2] as f64 + bl * 64.0), p[3]]),
        Adjust::Invert => b.map(|p| [255 - p[0], 255 - p[1], 255 - p[2], p[3]]),
        Adjust::Desaturate => b.map(|p| {
            let g = clamp8(luminance(p) * 255.0);
            [g, g, g, p[3]]
        }),
        Adjust::Posterise { levels } => {
            let n = levels.clamp(2, 255) as f64 - 1.0;
            b.map(|p| {
                let f = |v: u8| clamp8((v as f64 / 255.0 * n).round() / n * 255.0);
                [f(p[0]), f(p[1]), f(p[2]), p[3]]
            })
        }
        Adjust::Threshold { level } => b.map(|p| {
            let v = if luminance(p) < level { 0 } else { 255 };
            [v, v, v, p[3]]
        }),
    }
}

/// How black-and-white conversion places its dots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    /// A hard threshold (line art).
    Threshold,
    /// A Bayer 8 x 8 pattern.
    Ordered,
    FloydSteinberg,
    Jarvis,
    Stucki,
}

pub const DITHERS: [(Dither, &str); 5] = [(Dither::Threshold, "Line art"), (Dither::Ordered, "Ordered"), (Dither::FloydSteinberg, "Floyd-Steinberg"), (Dither::Jarvis, "Jarvis"), (Dither::Stucki, "Stucki")];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Greyscale,
    /// Black and white; `threshold` 0..1.
    BlackWhite { dither: Dither, threshold: f64 },
    /// At most `colours` colours, chosen for this image.
    Paletted { colours: u32 },
    /// Greys printed as shades of one ink colour.
    Duotone { ink: [u8; 3] },
}

/// Error-diffusion kernels: (dx, dy, weight), and the divisor.
fn kernel(d: Dither) -> (&'static [(i32, i32, f64)], f64) {
    match d {
        Dither::FloydSteinberg => (&[(1, 0, 7.0), (-1, 1, 3.0), (0, 1, 5.0), (1, 1, 1.0)], 16.0),
        Dither::Jarvis => (&[(1, 0, 7.0), (2, 0, 5.0), (-2, 1, 3.0), (-1, 1, 5.0), (0, 1, 7.0), (1, 1, 5.0), (2, 1, 3.0), (-2, 2, 1.0), (-1, 2, 3.0), (0, 2, 5.0), (1, 2, 3.0), (2, 2, 1.0)], 48.0),
        _ => (&[(1, 0, 8.0), (2, 0, 4.0), (-2, 1, 2.0), (-1, 1, 4.0), (0, 1, 8.0), (1, 1, 4.0), (2, 1, 2.0), (-2, 2, 1.0), (-1, 2, 2.0), (0, 2, 4.0), (1, 2, 2.0), (2, 2, 1.0)], 42.0),
    }
}

pub fn colour_mode(b: &Bitmap, m: &Mode) -> Bitmap {
    match *m {
        Mode::Greyscale => adjust(b, &Adjust::Desaturate),
        Mode::Duotone { ink } => b.map(|p| {
            let t = 1.0 - luminance(p);
            let f = |c: u8| clamp8(255.0 - t * (255.0 - c as f64));
            [f(ink[0]), f(ink[1]), f(ink[2]), p[3]]
        }),
        Mode::Paletted { colours } => {
            let pal = palette(b, colours.clamp(2, 256));
            b.map(|p| {
                let c = nearest(&pal, [p[0], p[1], p[2]]);
                [c[0], c[1], c[2], p[3]]
            })
        }
        Mode::BlackWhite { dither, threshold } => {
            let (w, h) = (b.w as i32, b.h as i32);
            let mut lum: Vec<f64> = b.rgba.chunks(4).map(|p| luminance([p[0], p[1], p[2], p[3]])).collect();
            let mut out = b.clone();
            const BAYER: [[u8; 8]; 8] = [
                [0, 32, 8, 40, 2, 34, 10, 42],
                [48, 16, 56, 24, 50, 18, 58, 26],
                [12, 44, 4, 36, 14, 46, 6, 38],
                [60, 28, 52, 20, 62, 30, 54, 22],
                [3, 35, 11, 43, 1, 33, 9, 41],
                [51, 19, 59, 27, 49, 17, 57, 25],
                [15, 47, 7, 39, 13, 45, 5, 37],
                [63, 31, 55, 23, 61, 29, 53, 21],
            ];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) as usize;
                    let v = lum[i];
                    let t = match dither {
                        Dither::Ordered => (BAYER[(y % 8) as usize][(x % 8) as usize] as f64 + 0.5) / 64.0 + threshold - 0.5,
                        _ => threshold,
                    };
                    let on = if v < t { 0.0 } else { 1.0 };
                    if !matches!(dither, Dither::Threshold | Dither::Ordered) {
                        let (k, div) = kernel(dither);
                        let err = v - on;
                        for &(dx, dy, wt) in k {
                            let (nx, ny) = (x + dx, y + dy);
                            if nx >= 0 && nx < w && ny < h {
                                lum[(ny * w + nx) as usize] += err * wt / div;
                            }
                        }
                    }
                    let g = (on * 255.0) as u8;
                    out.rgba[i * 4..i * 4 + 3].copy_from_slice(&[g, g, g]);
                }
            }
            out
        }
    }
}

fn dist2(a: [u8; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] as f64 - b[i]).powi(2)).sum()
}

pub fn nearest(pal: &[[u8; 3]], c: [u8; 3]) -> [u8; 3] {
    *pal.iter().min_by(|a, b| dist2(c, a.map(|v| v as f64)).total_cmp(&dist2(c, b.map(|v| v as f64)))).unwrap_or(&c)
}

/// Up to `n` representative colours of the opaque pixels (k-means, deterministic).
// Limitation: k-means on a sample of up to 20 000 pixels, 12 rounds; good for logos and clip art.
pub fn palette(b: &Bitmap, n: u32) -> Vec<[u8; 3]> {
    let px: Vec<[u8; 3]> = b.rgba.chunks(4).filter(|p| p[3] >= 128).map(|p| [p[0], p[1], p[2]]).collect();
    if px.is_empty() {
        return vec![];
    }
    let step = (px.len() / 20_000).max(1);
    let sample: Vec<[u8; 3]> = px.iter().step_by(step).copied().collect();
    // Start from the most different colours (farthest-point), then refine.
    let mut centres: Vec<[f64; 3]> = vec![sample[0].map(|v| v as f64)];
    while centres.len() < n as usize {
        let far = sample.iter().max_by(|a, b| {
            let da = centres.iter().map(|c| dist2(**a, *c)).fold(f64::INFINITY, f64::min);
            let db = centres.iter().map(|c| dist2(**b, *c)).fold(f64::INFINITY, f64::min);
            da.total_cmp(&db)
        });
        match far {
            Some(f) if centres.iter().all(|c| dist2(*f, *c) > 1.0) => centres.push(f.map(|v| v as f64)),
            _ => break,
        }
    }
    for _ in 0..12 {
        let mut sums = vec![[0.0f64; 4]; centres.len()];
        for p in &sample {
            let k = (0..centres.len()).min_by(|&a, &b| dist2(*p, centres[a]).total_cmp(&dist2(*p, centres[b]))).unwrap();
            for i in 0..3 {
                sums[k][i] += p[i] as f64;
            }
            sums[k][3] += 1.0;
        }
        for (c, s) in centres.iter_mut().zip(&sums) {
            if s[3] > 0.0 {
                *c = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
            }
        }
    }
    let mut out: Vec<[u8; 3]> = centres.iter().map(|c| c.map(clamp8)).collect();
    out.dedup();
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// Gaussian blur, radius in pixels.
    Blur { radius: f64 },
    /// Unsharp mask: amount 0..3 over a small blur.
    Sharpen { amount: f64 },
    /// Random grain, 0..1.
    Noise { amount: f64 },
    Emboss,
    /// Blocks of `size` pixels.
    Pixelate { size: u32 },
}

/// Auto Adjust: the darkest and lightest half per cent of the picture become black and white.
pub fn auto_adjust(b: &Bitmap) -> Bitmap {
    let mut hist = [0usize; 256];
    let mut n = 0;
    for p in b.rgba.chunks_exact(4).filter(|p| p[3] > 0) {
        hist[(p[0] as usize * 299 + p[1] as usize * 587 + p[2] as usize * 114) / 1000] += 1;
        n += 1;
    }
    let clip = n / 200;
    let edge = |it: &mut dyn Iterator<Item = usize>| -> Option<usize> {
        let mut seen = 0;
        for v in it {
            seen += hist[v];
            if seen > clip {
                return Some(v);
            }
        }
        None
    };
    let (Some(lo), Some(hi)) = (edge(&mut (0..256)), edge(&mut (0..256).rev())) else { return b.clone() };
    if hi <= lo {
        return b.clone();
    }
    adjust(b, &Adjust::Levels { black: lo as f64 / 255.0, white: hi as f64 / 255.0, gamma: 1.0 })
}

/// Dust and Scratch: each pixel takes the median of its 3 x 3 neighbourhood, per channel.
pub fn dust_and_scratch(b: &Bitmap) -> Bitmap {
    let mut out = b.clone();
    for y in 0..b.h {
        for x in 0..b.w {
            for c in 0..3 {
                let mut v = [0u8; 9];
                for (k, (dx, dy)) in (-1i64..=1).flat_map(|dy| (-1i64..=1).map(move |dx| (dx, dy))).enumerate() {
                    let (sx, sy) = ((x as i64 + dx).clamp(0, b.w as i64 - 1), (y as i64 + dy).clamp(0, b.h as i64 - 1));
                    v[k] = b.rgba[((sy as u32 * b.w + sx as u32) * 4) as usize + c];
                }
                v.sort_unstable();
                out.rgba[((y * b.w + x) * 4) as usize + c] = v[4];
            }
        }
    }
    out
}

/// Prep and Stretch: the picture with an edge `e` pixels wide all round, for wrapping
/// round a canvas frame. The edge mirrors the picture, or repeats its outermost pixels.
pub fn wrap_edges(b: &Bitmap, e: u32, mirror: bool) -> Bitmap {
    let (w, h) = (b.w + 2 * e, b.h + 2 * e);
    let at = |v: i64, n: i64| if !mirror { v.clamp(0, n - 1) } else if v < 0 { (-1 - v).min(n - 1) } else if v >= n { (2 * n - 1 - v).max(0) } else { v };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as i64 {
        let sy = at(y - e as i64, b.h as i64) as u32;
        for x in 0..w as i64 {
            let i = ((sy * b.w + at(x - e as i64, b.w as i64) as u32) * 4) as usize;
            rgba.extend_from_slice(&b.rgba[i..i + 4]);
        }
    }
    Bitmap { w, h, rgba }
}

pub fn effect(b: &Bitmap, e: &Effect) -> Bitmap {
    let img = || image::RgbaImage::from_raw(b.w, b.h, b.rgba.clone()).unwrap();
    let back = |i: image::RgbaImage| Bitmap { w: i.width(), h: i.height(), rgba: i.into_raw() };
    match *e {
        Effect::Blur { radius } => back(image::imageops::blur(&img(), (radius / 2.0).max(0.1) as f32)),
        Effect::Sharpen { amount } => back(image::imageops::unsharpen(&img(), 1.5, (10.0 - amount.clamp(0.0, 3.0) * 3.0) as i32)),
        Effect::Noise { amount } => {
            let mut s = 0x2545_F491u32;
            b.map(|p| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let n = ((s % 1000) as f64 / 999.0 - 0.5) * 255.0 * amount;
                [clamp8(p[0] as f64 + n), clamp8(p[1] as f64 + n), clamp8(p[2] as f64 + n), p[3]]
            })
        }
        Effect::Emboss => back(image::imageops::filter3x3(&img(), &[-2.0, -1.0, 0.0, -1.0, 1.0, 1.0, 0.0, 1.0, 2.0])),
        Effect::Pixelate { size } => {
            let s = size.max(1);
            let mut out = b.clone();
            for by in (0..b.h).step_by(s as usize) {
                for bx in (0..b.w).step_by(s as usize) {
                    let c = b.px((bx + s / 2).min(b.w - 1), (by + s / 2).min(b.h - 1));
                    for y in by..(by + s).min(b.h) {
                        for x in bx..(bx + s).min(b.w) {
                            let i = ((y * b.w + x) * 4) as usize;
                            out.rgba[i..i + 4].copy_from_slice(&c);
                        }
                    }
                }
            }
            out
        }
    }
}

/// Image Adjustment Lab settings, each -1..1 (0 = unchanged).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lab {
    /// Warmer (yellow) or cooler (blue).
    pub temperature: f64,
    /// Toward magenta or green.
    pub tint: f64,
    pub saturation: f64,
    pub brightness: f64,
    pub contrast: f64,
    pub highlights: f64,
    pub shadows: f64,
    pub midtones: f64,
}

/// The Image Adjustment Lab: colour temperature and tint, saturation, and tone
/// (brightness, contrast, highlights, shadows, mid-tones) in one pass.
pub fn lab(b: &Bitmap, s: &Lab) -> Bitmap {
    b.map(|p| {
        let mut c = [p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0];
        // Temperature and tint shift the channels against each other.
        c[0] += s.temperature * 0.12 + s.tint * 0.06;
        c[2] -= s.temperature * 0.12 - s.tint * 0.06;
        c[1] -= s.tint * 0.10;
        // Saturation round the grey of the pixel.
        let grey = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
        for v in &mut c {
            *v = grey + (*v - grey) * (1.0 + s.saturation);
        }
        for v in &mut c {
            let mut x = v.clamp(0.0, 1.0);
            // Shadows lift the dark end, highlights the light end, mid-tones bend the middle.
            x += s.shadows * 0.5 * (1.0 - x).powi(3) * x.sqrt();
            x += s.highlights * 0.5 * x.powi(3) * (1.0 - x).sqrt();
            x = x.clamp(0.0, 1.0).powf(2f64.powf(-s.midtones));
            x = (x - 0.5) * (1.0 + s.contrast).max(0.0) + 0.5 + s.brightness * 0.5;
            *v = x;
        }
        [clamp8(c[0] * 255.0), clamp8(c[1] * 255.0), clamp8(c[2] * 255.0), p[3]]
    })
}

/// The bitmap turned `degrees` (anticlockwise) about its centre; with `crop`,
/// cut to the largest same-shaped area with no empty corners, else enlarged
/// to hold it all (corners transparent).
pub fn rotate(b: &Bitmap, degrees: f64, crop: bool) -> Bitmap {
    let a = degrees.to_radians();
    let (sn, cs) = (a.sin().abs(), a.cos().abs());
    let (w, h) = (b.w as f64, b.h as f64);
    let (ow, oh) = if crop {
        let k = 1.0 / (cs + sn * (w / h).max(h / w));
        ((w * k).floor().max(1.0), (h * k).floor().max(1.0))
    } else {
        ((w * cs + h * sn - 1e-6).ceil(), (w * sn + h * cs - 1e-6).ceil())
    };
    let (ow, oh) = (ow as u32, oh as u32);
    let (cx, cy, ox, oy) = (w / 2.0, h / 2.0, ow as f64 / 2.0, oh as f64 / 2.0);
    let (s, c) = (a.sin(), a.cos());
    let mut rgba = Vec::with_capacity((ow * oh * 4) as usize);
    for y in 0..oh {
        for x in 0..ow {
            // Where this output pixel comes from (y down, so anticlockwise is a negative turn).
            let (dx, dy) = (x as f64 + 0.5 - ox, y as f64 + 0.5 - oy);
            let (sx, sy) = (cx + dx * c - dy * s - 0.5, cy + dx * s + dy * c - 0.5);
            if sx < -0.5 || sy < -0.5 || sx > w - 0.5 || sy > h - 0.5 {
                rgba.extend([0, 0, 0, 0]);
                continue;
            }
            let (x0, y0) = (sx.floor(), sy.floor());
            let (fx, fy) = (sx - x0, sy - y0);
            let get = |x: f64, y: f64| b.px(x.clamp(0.0, w - 1.0) as u32, y.clamp(0.0, h - 1.0) as u32);
            let (p00, p10, p01, p11) = (get(x0, y0), get(x0 + 1.0, y0), get(x0, y0 + 1.0), get(x0 + 1.0, y0 + 1.0));
            for i in 0..4 {
                let top = p00[i] as f64 * (1.0 - fx) + p10[i] as f64 * fx;
                let bot = p01[i] as f64 * (1.0 - fx) + p11[i] as f64 * fx;
                rgba.push(clamp8(top * (1.0 - fy) + bot * fy));
            }
        }
    }
    Bitmap { w: ow, h: oh, rgba }
}

/// The bitmap as an icon: at most 256 pixels, and square, with nothing on the short sides.
pub fn icon(b: &Bitmap) -> Bitmap {
    let k = (256.0 / b.w.max(b.h) as f64).min(1.0);
    let s = if k < 1.0 { resample(b, ((b.w as f64 * k).round() as u32).max(1), ((b.h as f64 * k).round() as u32).max(1), true) } else { b.clone() };
    let n = s.w.max(s.h);
    let (left, top) = (((n - s.w) / 2) as usize, ((n - s.h) / 2) as usize);
    let mut rgba = vec![0; (n * n * 4) as usize];
    for (y, row) in s.rgba.chunks_exact(s.w as usize * 4).enumerate() {
        let at = ((y + top) * n as usize + left) * 4;
        rgba[at..at + row.len()].copy_from_slice(row);
    }
    Bitmap { w: n, h: n, rgba }
}

/// The bitmap as a file: "png", "jpg", "bmp", "gif", "tif", "webp", "tga" or "ico"
/// (an icon at most 256 pixels square, scaled down if need be). JPEG
/// takes `quality` (1..100) and, having no transparency, goes onto white. PNG, JPEG, TIFF
/// and BMP say how many pixels make an inch (`dpi`); PNG, JPEG and TIFF can be in greys.
pub fn encode(b: &Bitmap, format: &str, quality: u8, dpi: f64, grey: bool) -> Result<Vec<u8>, String> {
    use image::ExtendedColorType as T;
    use image::ImageEncoder;
    let mut out = std::io::Cursor::new(Vec::new());
    let (w, h) = (b.w, b.h);
    if b.rgba.len() != w as usize * h as usize * 4 {
        return Err("bad bitmap".into());
    }
    let text = |e: &dyn std::fmt::Display| e.to_string();
    let clear = b.rgba.chunks(4).any(|p| p[3] < 255);
    let luma = |p: &[u8]| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114 + 500) / 1000) as u8;
    // Transparent pixels over white.
    let flat = || -> Vec<u8> {
        b.rgba.chunks(4).flat_map(|p| [0, 1, 2].map(|c| ((p[c] as u32 * p[3] as u32 + 255 * (255 - p[3] as u32)) / 255) as u8)).collect()
    };
    // What the file holds: no transparency channel where nothing is see-through.
    let samples = |clear: bool| -> (Vec<u8>, T) {
        match (grey, clear) {
            (true, true) => (b.rgba.chunks(4).flat_map(|p| [luma(p), p[3]]).collect(), T::La8),
            (true, false) => (flat().chunks(3).map(luma).collect(), T::L8),
            (false, true) => (b.rgba.clone(), T::Rgba8),
            (false, false) => (flat(), T::Rgb8),
        }
    };
    match format {
        "jpg" | "jpeg" => {
            let mut e = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
            e.set_pixel_density(image::codecs::jpeg::PixelDensity::dpi(dpi.round().clamp(1.0, 65535.0) as u16));
            let (data, t) = samples(false);
            e.write_image(&data, w, h, t).map_err(|e| text(&e))?;
        }
        "bmp" => {
            let (data, t) = samples(clear);
            // Windows bitmaps in greys are written in colour, which every program reads.
            let (data, t) = match t {
                T::L8 => (data.iter().flat_map(|&v| [v; 3]).collect(), T::Rgb8),
                T::La8 => (data.chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(), T::Rgba8),
                t => (data, t),
            };
            image::codecs::bmp::BmpEncoder::new(&mut out).write_image(&data, w, h, t).map_err(|e| text(&e))?;
            // Pixels per metre, in the header.
            let per_m = ((dpi / 0.0254).round() as u32).to_le_bytes();
            if let Some(head) = out.get_mut().get_mut(38..46) {
                head[..4].copy_from_slice(&per_m);
                head[4..].copy_from_slice(&per_m);
            }
        }
        "gif" => image::codecs::gif::GifEncoder::new(&mut out).encode(&b.rgba, w, h, T::Rgba8).map_err(|e| text(&e))?,
        "tif" | "tiff" => {
            let (data, t) = samples(clear);
            let (data, t) = if t == T::La8 { (b.rgba.chunks(4).flat_map(|p| [luma(p), luma(p), luma(p), p[3]]).collect(), T::Rgba8) } else { (data, t) };
            return tiff_file(w, h, &data, dpi, t.channel_count());
        }
        // Packed, its runs go over the ends of rows, which many programs cannot read.
        "tga" => image::codecs::tga::TgaEncoder::new(&mut out).disable_rle().write_image(&b.rgba, w, h, T::Rgba8).map_err(|e| text(&e))?,
        "ico" => {
            let s = icon(b);
            image::codecs::ico::IcoEncoder::new(&mut out).write_image(&s.rgba, s.w, s.h, T::Rgba8).map_err(|e| text(&e))?
        }
        "webp" => image::codecs::webp::WebPEncoder::new_lossless(&mut out).write_image(&b.rgba, w, h, T::Rgba8).map_err(|e| text(&e))?,
        _ => {
            let (data, t) = samples(clear);
            let mut e = png::Encoder::new(&mut out, w, h);
            e.set_depth(png::BitDepth::Eight);
            e.set_color(match t {
                T::L8 => png::ColorType::Grayscale,
                T::La8 => png::ColorType::GrayscaleAlpha,
                T::Rgb8 => png::ColorType::Rgb,
                _ => png::ColorType::Rgba,
            });
            e.set_pixel_dims(Some(png_dims(dpi)));
            e.write_header().and_then(|mut wr| wr.write_image_data(&data)).map_err(|e| text(&e))?;
        }
    }
    Ok(out.into_inner())
}

fn png_dims(dpi: f64) -> png::PixelDimensions {
    let n = (dpi / 0.0254).round() as u32;
    png::PixelDimensions { xppu: n, yppu: n, unit: png::Unit::Meter }
}

/// A TIFF (LZW, nothing lost) of 8-bit samples: 1 to a pixel is grey, 3 RGB, 4 RGB with transparency.
fn tiff_file(w: u32, h: u32, data: &[u8], dpi: f64, samples: u8) -> Result<Vec<u8>, String> {
    use tiff::encoder::colortype as c;
    match samples {
        1 => tiff_as::<c::Gray8>(w, h, data, dpi),
        3 => tiff_as::<c::RGB8>(w, h, data, dpi),
        _ => tiff_as::<c::RGBA8>(w, h, data, dpi),
    }
}

/// A TIFF in ink: cyan, magenta, yellow and black of each pixel, 255 being solid.
pub fn cmyk_tiff(w: u32, h: u32, cmyk: &[u8], dpi: f64) -> Result<Vec<u8>, String> {
    tiff_as::<tiff::encoder::colortype::CMYK8>(w, h, cmyk, dpi)
}

fn tiff_as<C: tiff::encoder::colortype::ColorType<Inner = u8>>(w: u32, h: u32, data: &[u8], dpi: f64) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    let write = |out| -> tiff::TiffResult<()> {
        let mut e = tiff::encoder::TiffEncoder::new(out)?.with_compression(tiff::encoder::Compression::Lzw);
        let mut img = e.new_image::<C>(w, h)?;
        img.resolution(tiff::tags::ResolutionUnit::Inch, tiff::encoder::Rational { n: (dpi * 100.0).round() as u32, d: 100 });
        img.write_data(data)
    };
    write(&mut out).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// An uncompressed 8-bit palette TIFF (first image only).
fn palette_tiff(b: &[u8]) -> Option<Bitmap> {
    let le = b.starts_with(b"II");
    let u16_at = |o: usize| b.get(o..o + 2).map(|x| if le { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) });
    let u32_at = |o: usize| b.get(o..o + 4).map(|x| if le { u32::from_le_bytes([x[0], x[1], x[2], x[3]]) } else { u32::from_be_bytes([x[0], x[1], x[2], x[3]]) });
    let ifd = u32_at(4)? as usize;
    let n = u16_at(ifd)? as usize;
    // Tag -> (type, count, value or offset).
    let mut tags = std::collections::HashMap::new();
    for i in 0..n {
        let e = ifd + 2 + i * 12;
        tags.insert(u16_at(e)?, (u16_at(e + 2)?, u32_at(e + 4)? as usize, e + 8));
    }
    // One value (short or long) or the `k`th of several.
    let val = |tag: u16, k: usize| -> Option<usize> {
        let &(ty, count, at) = tags.get(&tag)?;
        let size = if ty == 3 { 2 } else { 4 };
        let base = if count * size <= 4 { at } else { u32_at(at)? as usize };
        if ty == 3 { u16_at(base + k * 2).map(|v| v as usize) } else { u32_at(base + k * 4).map(|v| v as usize) }
    };
    let (w, h) = (val(256, 0)?, val(257, 0)?);
    if val(259, 0).unwrap_or(1) != 1 || val(262, 0)? != 3 || val(258, 0)? != 8 || w == 0 || h == 0 || w * h > 100_000_000 {
        return None;
    }
    let map = |c: usize, i: usize| val(320, c * 256 + i).map(|v| (v >> 8) as u8);
    let rows = val(278, 0).unwrap_or(h).max(1);
    let strips = tags.get(&273)?.1;
    let mut idx = Vec::with_capacity(w * h);
    for k in 0..strips {
        let (off, len) = (val(273, k)?, val(279, k).unwrap_or(w * rows));
        idx.extend_from_slice(b.get(off..off + len.min(w * rows))?);
    }
    idx.truncate(w * h);
    if idx.len() < w * h {
        return None;
    }
    let pal: Vec<[u8; 3]> = (0..256).map(|i| Some([map(0, i)?, map(1, i)?, map(2, i)?])).collect::<Option<_>>()?;
    let rgba = idx.iter().flat_map(|&i| { let c = pal[i as usize]; [c[0], c[1], c[2], 255] }).collect();
    Some(Bitmap { w: w as u32, h: h as u32, rgba })
}

/// JPEG 2000 (.jp2 or a raw .j2k/.j2c codestream) through hayro-jpeg2000.
// Limitation: CMYK and ICC colours are converted naively (no profile), which is close enough to place and trace.
fn jpeg2000(bytes: &[u8]) -> Result<Bitmap, String> {
    use hayro_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image};
    let img = Image::new(bytes, &DecodeSettings::default()).map_err(|e| format!("JPEG 2000: {e:?}"))?;
    let (w, h, alpha) = (img.width(), img.height(), img.has_alpha());
    let n = img.color_space().num_channels() as usize;
    let space = img.color_space().clone();
    let mut ctx = DecoderContext::default();
    let data = img.decode(&mut ctx).map_err(|e| format!("JPEG 2000: {e:?}"))?.data_u8();
    let stride = n + alpha as usize;
    if stride == 0 || data.len() < (w * h) as usize * stride {
        return Err("JPEG 2000: unexpected channel layout".into());
    }
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in data.chunks_exact(stride).take((w * h) as usize) {
        let a = if alpha { px[n] } else { 255 };
        let rgb = match (&space, n) {
            (ColorSpace::CMYK, _) | (_, 4) => {
                let k = 255 - px[3] as u32;
                [0, 1, 2].map(|i| ((255 - px[i] as u32) * k / 255) as u8)
            }
            (_, 1) | (_, 2) => [px[0]; 3],
            _ => [px[0], px[1], px[2]],
        };
        rgba.extend([rgb[0], rgb[1], rgb[2], a]);
    }
    Ok(Bitmap { w, h, rgba })
}

/// At most `colours` colours chosen for this image, optionally dithered
/// (Floyd-Steinberg). Returns the palette and one index per pixel; pixels
/// less than half opaque get index `palette.len()` (transparent).
pub fn reduce(b: &Bitmap, colours: u32, dither: bool) -> (Vec<[u8; 3]>, Vec<u8>) {
    let pal = palette(b, colours.clamp(2, 255));
    let (w, h) = (b.w as usize, b.h as usize);
    let mut err = vec![[0f64; 3]; w * h];
    let mut idx = vec![pal.len() as u8; w * h];
    let (k, div) = kernel(Dither::FloydSteinberg);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let p = &b.rgba[i * 4..i * 4 + 4];
            if p[3] < 128 || pal.is_empty() {
                continue;
            }
            let want = [0, 1, 2].map(|c| (p[c] as f64 + err[i][c]).clamp(0.0, 255.0));
            let n = (0..pal.len()).min_by(|&a, &c| dist2(pal[a], want).total_cmp(&dist2(pal[c], want))).unwrap();
            idx[i] = n as u8;
            if dither {
                let e = [0, 1, 2].map(|c| want[c] - pal[n][c] as f64);
                for &(dx, dy, wt) in k {
                    let (nx, ny) = (x as i64 + dx as i64, y as i64 + dy as i64);
                    if nx >= 0 && (nx as usize) < w && (ny as usize) < h {
                        let j = ny as usize * w + nx as usize;
                        (0..3).for_each(|c| err[j][c] += e[c] * wt / div);
                    }
                }
            }
        }
    }
    (pal, idx)
}

/// An 8-bit (indexed) PNG of at most `colours` colours, transparent where the bitmap is.
pub fn encode_indexed_png(b: &Bitmap, colours: u32, dither: bool, dpi: f64) -> Result<Vec<u8>, String> {
    let (pal, idx) = reduce(b, colours, dither);
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, b.w, b.h);
        e.set_color(png::ColorType::Indexed);
        e.set_pixel_dims(Some(png_dims(dpi)));
        e.set_depth(png::BitDepth::Eight);
        let mut plte: Vec<u8> = pal.iter().flatten().copied().collect();
        plte.extend([255, 255, 255]);
        e.set_palette(plte);
        let mut trns = vec![255u8; pal.len()];
        trns.push(0);
        e.set_trns(trns);
        let mut wr = e.write_header().map_err(|e| e.to_string())?;
        wr.write_image_data(&idx).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// The bitmap with its colours cut to the reduced palette (for GIF, which keeps them exactly).
pub fn reduced(b: &Bitmap, colours: u32, dither: bool) -> Bitmap {
    let (pal, idx) = reduce(b, colours, dither);
    let mut rgba = Vec::with_capacity(b.rgba.len());
    for i in idx {
        match pal.get(i as usize) {
            Some(c) => rgba.extend([c[0], c[1], c[2], 255]),
            None => rgba.extend([0, 0, 0, 0]),
        }
    }
    Bitmap { w: b.w, h: b.h, rgba }
}

/// A new pixel size; `smooth` (Lanczos) or hard pixels (nearest).
pub fn resample(b: &Bitmap, w: u32, h: u32, smooth: bool) -> Bitmap {
    let img = image::RgbaImage::from_raw(b.w, b.h, b.rgba.clone()).unwrap();
    let f = if smooth { image::imageops::FilterType::Lanczos3 } else { image::imageops::FilterType::Nearest };
    let r = image::imageops::resize(&img, w.max(1), h.max(1), f);
    Bitmap { w: r.width(), h: r.height(), rgba: r.into_raw() }
}

/// Removes the background: the region of the edge colour connected to the
/// border (so the same colour inside the subject stays), with a soft edge
/// where colours are part way between background and subject.
pub fn remove_background(b: &Bitmap, tolerance: f64) -> Bitmap {
    let bg = border_colour(b).map(|v| v as f64);
    let tol = tolerance.clamp(0.01, 1.0) * 441.7;
    let near = |i: usize| -> f64 {
        let p = &b.rgba[i * 4..i * 4 + 3];
        dist2([p[0], p[1], p[2]], bg).sqrt()
    };
    let (w, h) = (b.w as usize, b.h as usize);
    let mut seen = vec![false; w * h];
    let mut stack: Vec<usize> = vec![];
    for x in 0..w {
        stack.extend([x, (h - 1) * w + x]);
    }
    for y in 0..h {
        stack.extend([y * w, y * w + w - 1]);
    }
    let mut out = b.clone();
    while let Some(i) = stack.pop() {
        // Soft edge: within 2 x tolerance it keeps part of its alpha but stops the fill.
        if seen[i] || near(i) > 2.0 * tol {
            continue;
        }
        seen[i] = true;
        let d = near(i);
        let a = ((d - tol) / tol).clamp(0.0, 1.0);
        out.rgba[i * 4 + 3] = (b.rgba[i * 4 + 3] as f64 * a).round() as u8;
        if d > tol {
            continue;
        }
        let (x, y) = (i % w, i / w);
        if x > 0 { stack.push(i - 1) }
        if x + 1 < w { stack.push(i + 1) }
        if y > 0 { stack.push(i - w) }
        if y + 1 < h { stack.push(i + w) }
    }
    out
}

/// Enlarges `factor` times with detail kept: Lanczos resampling, then a
/// light sharpen to restore edges.
// Limitation: classic resampling, not a learned super-resolution model (Real-ESRGAN) — add one behind a feature if photos need it.
pub fn upscale(b: &Bitmap, factor: u32) -> Bitmap {
    let f = factor.clamp(1, 8);
    let big = resample(b, b.w * f, b.h * f, true);
    effect(&big, &Effect::Sharpen { amount: 0.4 })
}

/// Pixels within `tolerance` (0..1) of `colour` become transparent.
pub fn colour_mask(b: &Bitmap, colour: [u8; 3], tolerance: f64) -> Bitmap {
    let lim = (tolerance.clamp(0.0, 1.0) * 441.7).powi(2);
    b.map(|p| if dist2([p[0], p[1], p[2]], colour.map(|v| v as f64)) <= lim { [p[0], p[1], p[2], 0] } else { p })
}

/// The bitmap without its fully transparent edges, and where the kept part starts.
pub fn trim(b: &Bitmap) -> (Bitmap, u32, u32) {
    let (mut x0, mut y0, mut x1, mut y1) = (b.w, b.h, 0, 0);
    for y in 0..b.h {
        for x in 0..b.w {
            if b.px(x, y)[3] > 0 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return (b.clone(), 0, 0);
    }
    let mut rgba = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
    for y in y0..y1 {
        let i = ((y * b.w + x0) * 4) as usize;
        rgba.extend_from_slice(&b.rgba[i..i + ((x1 - x0) * 4) as usize]);
    }
    (Bitmap { w: x1 - x0, h: y1 - y0, rgba }, x0, y0)
}

/// The colour most common along the border (the background of scans and logos).
pub fn border_colour(b: &Bitmap) -> [u8; 3] {
    let mut counts: std::collections::HashMap<[u8; 3], usize> = Default::default();
    let mut add = |p: [u8; 4]| {
        if p[3] >= 128 {
            *counts.entry([p[0] & 0xF0, p[1] & 0xF0, p[2] & 0xF0]).or_default() += 1;
        }
    };
    for x in 0..b.w {
        add(b.px(x, 0));
        add(b.px(x, b.h - 1));
    }
    for y in 0..b.h {
        add(b.px(0, y));
        add(b.px(b.w - 1, y));
    }
    let key = counts.into_iter().max_by_key(|e| e.1).map_or([0xF0; 3], |e| e.0);
    // The average of the border pixels in that bucket.
    let (mut s, mut n) = ([0f64; 3], 0.0);
    for p in b.rgba.chunks(4) {
        if [p[0] & 0xF0, p[1] & 0xF0, p[2] & 0xF0] == key {
            for i in 0..3 {
                s[i] += p[i] as f64;
            }
            n += 1.0;
        }
    }
    if n == 0.0 { [255; 3] } else { s.map(|v| clamp8(v / n)) }
}

/// Perspective correction: the four-cornered area `quad` of `b` (pixel
/// coordinates, top-left, top-right, bottom-right, bottom-left) made into a
/// `w` × `h` rectangle (bilinear sampling).
pub fn unwarp(b: &Bitmap, quad: [(f64, f64); 4], w: u32, h: u32) -> Bitmap {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = quad;
    // The unit square to the quad (Heckbert's square-to-quad projective map).
    let (dx1, dx2, dx3) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, dy3) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let den = dx1 * dy2 - dx2 * dy1;
    let (g, hh) = if (dx3.abs() < 1e-9 && dy3.abs() < 1e-9) || den.abs() < 1e-12 { (0.0, 0.0) } else { ((dx3 * dy2 - dx2 * dy3) / den, (dx1 * dy3 - dx3 * dy1) / den) };
    let (a, bb, c) = (x1 - x0 + g * x1, x3 - x0 + hh * x3, x0);
    let (d, e, f) = (y1 - y0 + g * y1, y3 - y0 + hh * y3, y0);
    let (w, h) = (w.max(1), h.max(1));
    let px = |x: i64, y: i64, k: usize| -> f64 {
        let (x, y) = (x.clamp(0, b.w as i64 - 1) as usize, y.clamp(0, b.h as i64 - 1) as usize);
        b.rgba[(y * b.w as usize + x) * 4 + k] as f64
    };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for j in 0..h {
        for i in 0..w {
            let (u, v) = ((i as f64 + 0.5) / w as f64, (j as f64 + 0.5) / h as f64);
            let q = g * u + hh * v + 1.0;
            let (sx, sy) = ((a * u + bb * v + c) / q - 0.5, (d * u + e * v + f) / q - 0.5);
            let (fx, fy) = (sx.floor(), sy.floor());
            let (tx, ty) = (sx - fx, sy - fy);
            let (ix, iy) = (fx as i64, fy as i64);
            for k in 0..4 {
                let top = px(ix, iy, k) * (1.0 - tx) + px(ix + 1, iy, k) * tx;
                let bot = px(ix, iy + 1, k) * (1.0 - tx) + px(ix + 1, iy + 1, k) * tx;
                rgba.push((top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    Bitmap { w, h, rgba }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> Bitmap {
        let (w, h) = (64u32, 16u32);
        let rgba = (0..w * h).flat_map(|i| {
            let v = ((i % w) * 4) as u8;
            [v, v, 255 - v, 255]
        }).collect();
        Bitmap { w, h, rgba }
    }

    #[test]
    fn wrap_edges_mirror_or_repeat() {
        let b = Bitmap { w: 2, h: 1, rgba: vec![10, 0, 0, 255, 20, 0, 0, 255] };
        let m = wrap_edges(&b, 2, true);
        assert_eq!((m.w, m.h), (6, 5));
        assert_eq!(m.rgba.chunks(4).take(6).map(|p| p[0]).collect::<Vec<_>>(), vec![20, 10, 10, 20, 20, 10]);
        let r = wrap_edges(&b, 2, false);
        assert_eq!(r.rgba.chunks(4).take(6).map(|p| p[0]).collect::<Vec<_>>(), vec![10, 10, 10, 20, 20, 20]);
    }

    #[test]
    fn auto_adjust_and_dust_removal() {
        // A flat grey picture between 100 and 150 stretches to the full range.
        let rgba: Vec<u8> = (0..400u32).flat_map(|i| { let v = 100 + (i % 51) as u8; [v, v, v, 255] }).collect();
        let a = auto_adjust(&Bitmap { w: 20, h: 20, rgba });
        let (lo, hi) = (a.rgba.chunks(4).map(|p| p[0]).min().unwrap(), a.rgba.chunks(4).map(|p| p[0]).max().unwrap());
        assert!(lo < 8 && hi > 247, "{lo} {hi}");
        // One white speck on black is gone.
        let mut speck = Bitmap { w: 5, h: 5, rgba: [0, 0, 0, 255].repeat(25) };
        speck.rgba[12 * 4..12 * 4 + 3].copy_from_slice(&[255, 255, 255]);
        assert!(dust_and_scratch(&speck).rgba.chunks(4).all(|p| p[0] == 0));
    }

    #[test]
    fn palette_tiffs_decode() {
        // 2 x 1 little-endian palette TIFF: index 1 (red) then 2 (blue).
        let mut t: Vec<u8> = b"II*\0".to_vec();
        t.extend(8u32.to_le_bytes());
        let entries: [(u16, u16, u32, u32); 9] = [(256, 3, 1, 2), (257, 3, 1, 1), (258, 3, 1, 8), (259, 3, 1, 1), (262, 3, 1, 3), (273, 4, 1, 0), (278, 3, 1, 1), (279, 4, 1, 2), (320, 3, 768, 0)];
        let ifd_len = 2 + entries.len() * 12 + 4;
        let (pixels, cmap) = (8 + ifd_len, 8 + ifd_len + 2);
        t.extend((entries.len() as u16).to_le_bytes());
        for (tag, ty, n, v) in entries {
            let v = match tag { 273 => pixels as u32, 320 => cmap as u32, _ => v };
            t.extend(tag.to_le_bytes());
            t.extend(ty.to_le_bytes());
            t.extend(n.to_le_bytes());
            if ty == 3 && n == 1 { t.extend((v as u16).to_le_bytes()); t.extend([0, 0]); } else { t.extend(v.to_le_bytes()); }
        }
        t.extend(0u32.to_le_bytes());
        t.extend([1u8, 2]);
        for c in 0..3 {
            for i in 0..256u16 {
                let v: u16 = match (c, i) { (0, 1) | (2, 2) => 0xFFFF, _ => 0 };
                t.extend(v.to_le_bytes());
            }
        }
        let b = Bitmap::decode(&t).unwrap();
        assert_eq!((b.w, b.h, b.px(0, 0), b.px(1, 0)), (2, 1, [255, 0, 0, 255], [0, 0, 255, 255]));
    }

    #[test]
    fn jpeg2000_decodes() {
        // 40 x 30, blue left half, red right half (lossless JP2 made with Pillow/OpenJPEG).
        let hex = "0000000c6a5020200d0a870a00000014667479706a703220000000006a7032200000002d6a70326800000016696864720000001e000000280003070700000000000f636f6c72010000000000100000013b6a703263ff4fff51002f0000000000280000001e0000000000000000000000280000001e00000000000000000003070101070101070101ff52000c00000001000404040001ff5c00104040484850484850484850484850ff640025000143726561746564206279204f70656e4a5045472076657273696f6e20322e352e34ff90000a0000000000b70001ff93df804010ff02157b105ca3cfb41c088d0c0b56f23fdf8038122a0f52f7160fc7da0a000cf6acc544c07c21000e06cfc0140e0aefaadec3ea09001cf897ceeb0e5460bfc03a201c4ae90fc7da14001c4da8647c71658d3f23c7da1e00268fb72de395d9223497a35f19ff7fc07c2200273bb92fc7da1a00273bb8d88ca5d92240af789ae8c7da0c004034c53fa35fc07c228040e0c73f9fc7da1c0040e0c72038652c0308717b9cf41fffd9";
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let b = Bitmap::decode(&bytes).unwrap();
        assert_eq!((b.w, b.h), (40, 30));
        assert_eq!(b.px(5, 5), [10, 40, 220, 255]);
        assert_eq!(b.px(30, 20), [200, 30, 10, 255]);
    }

    #[test]
    fn more_adjustments() {
        let b = Bitmap { w: 3, h: 1, rgba: vec![200, 40, 40, 255, 40, 200, 40, 255, 100, 100, 100, 255] };
        // Desaturating reds leaves the green and the grey alone.
        let s = adjust(&b, &Adjust::Selective { family: 0, saturation: -1.0, lightness: 0.0 });
        assert!((s.px(0, 0)[0] as i32 - s.px(0, 0)[1] as i32).abs() < 3);
        assert_eq!((s.px(1, 0), s.px(2, 0)), (b.px(1, 0), b.px(2, 0)));
        assert_eq!(adjust(&b, &Adjust::ChannelMix { r: 1.0, g: 0.0, b: 0.0 }).px(0, 0), [200, 200, 200, 255]);
        let c = adjust(&b, &Adjust::ContrastEnhance { clip: 0.0 });
        assert!(c.rgba.chunks(4).any(|p| p[0] == 255 || p[1] == 255) && c.rgba.chunks(4).any(|p| p[0] == 0 || p[2] == 0));
    }

    #[test]
    fn tools() {
        let b = gradient();
        let back = Bitmap::decode(&b.png()).unwrap();
        assert_eq!(back, b, "PNG round trip");
        assert_eq!(adjust(&b, &Adjust::Invert).px(0, 0), [255, 255, 0, 255]);
        let bw = colour_mode(&b, &Mode::BlackWhite { dither: Dither::FloydSteinberg, threshold: 0.5 });
        assert!(bw.rgba.chunks(4).all(|p| p[0] == 0 || p[0] == 255));
        let dark = bw.rgba.chunks(4).filter(|p| p[0] == 0).count() as f64 / (64.0 * 16.0);
        assert!((0.2..0.8).contains(&dark), "dithering keeps mid-tones as a mix: {dark}");
        // 8-bit PNG: decodes back to at most the asked colours, transparency kept.
        let mut t = b.clone();
        t.rgba[3] = 0;
        let png8 = encode_indexed_png(&t, 16, true, 300.0).unwrap();
        let back = Bitmap::decode(&png8).unwrap();
        assert_eq!((back.w, back.h, back.rgba[3]), (b.w, b.h, 0));
        let mut seen: Vec<[u8; 3]> = back.rgba.chunks(4).filter(|p| p[3] > 0).map(|p| [p[0], p[1], p[2]]).collect();
        seen.sort();
        seen.dedup();
        assert!(seen.len() <= 16 && seen.len() > 2, "{}", seen.len());
        let pal = palette(&b, 4);
        assert_eq!(pal.len(), 4);
        let small = resample(&b, 16, 4, true);
        assert_eq!((small.w, small.h), (16, 4));
        let masked = colour_mask(&b, [0, 0, 255], 0.05);
        assert_eq!(masked.px(0, 0)[3], 0);
        let (t, x0, _) = trim(&masked);
        assert!(x0 > 0 && t.w < b.w);
        assert_eq!(border_colour(&Bitmap { w: 4, h: 4, rgba: [255, 255, 255, 255].repeat(16) }), [255, 255, 255]);
        let p = effect(&b, &Effect::Pixelate { size: 8 });
        assert_eq!(p.px(1, 1), p.px(6, 6));
    }
}

#[cfg(test)]
mod encode_tests {
    use super::*;

    #[test]
    fn every_format_round_trips() {
        let b = Bitmap { w: 3, h: 2, rgba: [255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0].repeat(2) };
        for f in ["png", "jpg", "bmp", "gif", "tif", "webp", "tga", "ico"] {
            let bytes = encode(&b, f, 90, 300.0, false).unwrap();
            let back = Bitmap::decode(&bytes).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!((back.w, back.h), (3, if f == "ico" { 3 } else { 2 }), "{f}");
        }
        let jpg = Bitmap::decode(&encode(&b, "jpg", 95, 72.0, false).unwrap()).unwrap();
        assert!(jpg.rgba[8] > 200 && jpg.rgba[9] > 200, "transparent became white");
        // Greys, and the resolution said in the file.
        let o = Bitmap { w: 2, h: 2, rgba: [200, 30, 10, 255].repeat(4) };
        for f in ["png", "jpg", "bmp", "tif"] {
            let p = Bitmap::decode(&encode(&o, f, 100, 300.0, true).unwrap()).unwrap().px(1, 1);
            assert!(p[0] == p[1] && p[1] == p[2] && p[0].abs_diff(79) < 3 && p[3] == 255, "{f}: {p:?}");
        }
        let png = encode(&o, "png", 90, 300.0, false).unwrap();
        let at = png.windows(4).position(|w| w == b"pHYs").unwrap();
        assert_eq!(png[at + 4..at + 8], 11811u32.to_be_bytes(), "300 dpi in pixels per metre");
        assert_eq!(encode(&o, "jpg", 90, 300.0, false).unwrap()[13..18], [1, 1, 44, 1, 44], "300 dots per inch");
        assert!(cmyk_tiff(1, 1, &[0, 255, 0, 0], 300.0).unwrap().starts_with(b"II*\0"));
    }
}

#[cfg(test)]
mod lab_tests {
    use super::*;

    fn grey(v: u8) -> Bitmap {
        Bitmap { w: 4, h: 2, rgba: [v, v, v, 255].repeat(8) }
    }

    #[test]
    fn adjustment_lab() {
        assert_eq!(lab(&grey(100), &Lab::default()).rgba, grey(100).rgba, "no change at zero");
        let warm = lab(&grey(128), &Lab { temperature: 1.0, ..Default::default() });
        assert!(warm.rgba[0] > warm.rgba[2]);
        assert!(lab(&grey(40), &Lab { shadows: 1.0, ..Default::default() }).rgba[0] > 40);
        assert!(lab(&grey(220), &Lab { highlights: -1.0, ..Default::default() }).rgba[0] < 220);
        assert!(lab(&grey(128), &Lab { brightness: 0.5, ..Default::default() }).rgba[0] > 180);
    }

    #[test]
    fn straighten() {
        let mut b = Bitmap { w: 100, h: 50, rgba: [255, 0, 0, 255].repeat(5000) };
        // A blue pixel right of centre.
        let i = ((25 * 100 + 90) * 4) as usize;
        b.rgba[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
        let r = rotate(&b, 90.0, false);
        assert_eq!((r.w, r.h), (50, 100));
        // Turned anticlockwise: the pixel goes above the centre.
        let at = |x: u32, y: u32| r.rgba[((y * r.w + x) * 4) as usize + 2];
        assert!(at(25, 10) > 100 || at(24, 10) > 100 || at(25, 9) > 100, "blue moved up");
        let c = rotate(&b, 5.0, true);
        assert!(c.w < 100 && c.h < 50 && c.rgba.chunks(4).all(|p| p[3] == 255), "cropped: no empty corners");
        let whole = rotate(&b, 5.0, false);
        assert!(whole.w > 100 && whole.rgba[3] == 0, "enlarged: corners empty");
    }
}

#[cfg(test)]
mod background_tests {
    use super::*;

    #[test]
    fn removes_only_the_connected_background() {
        // White page, a black ring with white inside it.
        let (w, h) = (60u32, 60u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let r = ((x as f64 - 30.0).powi(2) + (y as f64 - 30.0).powi(2)).sqrt();
                if (15.0..20.0).contains(&r) {
                    let i = ((y * w + x) * 4) as usize;
                    rgba[i..i + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        }
        let out = remove_background(&Bitmap { w, h, rgba }, 0.1);
        assert_eq!(out.px(1, 1)[3], 0, "outside is cleared");
        assert_eq!(out.px(30, 30)[3], 255, "the white inside the ring is kept");
        assert_eq!(out.px(30, 12)[3], 255, "the ring is kept");
        let up = upscale(&out, 2);
        assert_eq!((up.w, up.h), (120, 120));
    }

    #[test]
    fn unwarp_straightens_a_skewed_square() {
        // A 100 px white image with a black square drawn as a trapezoid (narrower at the top).
        let mut b = Bitmap { w: 100, h: 100, rgba: vec![255; 100 * 100 * 4] };
        let quad = [(30.0, 20.0), (70.0, 20.0), (90.0, 80.0), (10.0, 80.0)];
        for y in 20..80 {
            let t = (y as f64 - 20.0) / 60.0;
            let (l, r) = (30.0 - 20.0 * t, 70.0 + 20.0 * t);
            for x in (l.ceil() as usize)..(r.floor() as usize) {
                let i = (y * 100 + x) * 4;
                b.rgba[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let out = unwarp(&b, quad, 50, 50);
        assert_eq!((out.w, out.h), (50, 50));
        // Nearly all of it is the black area, straightened (edges may blend a little).
        let dark = out.rgba.chunks(4).filter(|p| p[0] < 128).count();
        assert!(dark > 50 * 50 * 9 / 10, "{dark} of 2500 dark");
    }}
