//! Reading picture files: every common format as a bitmap in sRGB, the right way up, with the
//! resolution it was made at. TIFFs of all kinds: palettes, 1 to 64 bits, measured values, CMYK, Lab.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::Bitmap;
use curvexa_core::{Geometry, Shape, cms};
use image::{DynamicImage, ImageDecoder, metadata::Orientation};
use std::io::Cursor;

/// Picture files that are read, by extension.
pub const PICTURES: [&str; 17] = ["png", "jpg", "jpeg", "bmp", "gif", "webp", "tif", "tiff", "tga", "ico", "pbm", "pgm", "ppm", "jp2", "j2k", "j2c", "jpf"];

pub struct Read {
    pub bitmap: Bitmap,
    /// Dots per inch across and down, if the file says so.
    pub dpi: Option<(f64, f64)>,
    /// What to tell about it: how measured values are shown, that there are more pages.
    pub note: String,
    /// The pixels are not those of the file (its colours converted, or the picture turned).
    changed: bool,
}

pub fn read(bytes: &[u8]) -> Result<Read, String> {
    let bad = |e: String| format!("not a readable image: {e}");
    let mut dpi = resolution(bytes);
    let (img, turn, changed, note) = if bytes.starts_with(&[0, 0, 0, 12, b'j', b'P', b' ', b' ']) || bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
        (rgba(jpeg2000(bytes)?), Orientation::NoTransforms, false, String::new())
    } else if [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"].iter().any(|m| bytes.starts_with(*m)) {
        let (b, note) = tiff(bytes).map_err(bad)?;
        (rgba(b), Tags::new(bytes).and_then(|t| Orientation::from_exif(t.val(274, 0)? as u8)).unwrap_or(Orientation::NoTransforms), false, note)
    } else {
        let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| bad(e.to_string()))?;
        if reader.format().is_none() {
            // TGA has no signature.
            reader.set_format(image::ImageFormat::Tga);
        }
        reader.no_limits();
        let mut from = reader.into_decoder().map_err(|e| bad(e.to_string()))?;
        let (w, h) = from.dimensions();
        if w as u64 * h as u64 > MOST {
            return Err(bad(format!("{w} × {h} pixels are too many")));
        }
        let (icc, turn) = (from.icc_profile().ok().flatten(), from.orientation().unwrap_or(Orientation::NoTransforms));
        let mut img = DynamicImage::from_decoder(from).map_err(|e| bad(e.to_string()))?;
        let grey = !img.color().has_color();
        let own = icc.and_then(|icc| if grey { cms::to_srgb(&icc, 1, img.to_luma8().as_raw()) } else { cms::to_srgb(&icc, 3, img.to_rgb8().as_raw()) });
        let changed = own.is_some();
        if let Some(own) = own {
            let mut to = img.into_rgba8();
            to.as_chunks_mut::<4>().0.iter_mut().zip(own.as_chunks::<3>().0).for_each(|(p, c)| p[..3].copy_from_slice(c));
            img = DynamicImage::ImageRgba8(to);
        }
        (img, turn, changed, String::new())
    };
    let mut img = img;
    if turn != Orientation::NoTransforms {
        img.apply_orientation(turn);
        if turn.to_exif() > 4 {
            dpi = dpi.map(|(x, y)| (y, x));
        }
    }
    let img = img.into_rgba8();
    let bitmap = Bitmap { w: img.width(), h: img.height(), rgba: img.into_raw() };
    Ok(Read { bitmap, dpi, note, changed: changed || turn != Orientation::NoTransforms })
}

/// The most pixels a picture may have (each takes four bytes, for a while eight).
const MOST: u64 = 500_000_000;

fn rgba(b: Bitmap) -> DynamicImage {
    DynamicImage::ImageRgba8(image::RgbaImage::from_raw(b.w, b.h, b.rgba).unwrap_or_default())
}

/// A picture file as an image object at its own size (96 dpi if it gives none), its corner at the
/// origin, and what to say about it. `beside` is the text file some microscopes put next to it.
pub fn shape(bytes: Vec<u8>, beside: Option<&str>) -> Result<(Shape, String), String> {
    let r = read(&bytes)?;
    let (pw, ph) = (r.bitmap.w, r.bitmap.h);
    if pw == 0 || ph == 0 {
        return Err("not a readable image: it is empty".into());
    }
    let (x, y) = r.dpi.unwrap_or((96.0, 96.0));
    let (w, h) = (pw as f64 * 72.0 / x, ph as f64 * 72.0 / y);
    let micron = micron(&bytes).or_else(|| micron_beside(beside?, pw));
    let png = if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47]) && !r.changed { bytes } else { r.bitmap.png() };
    let mut s = Shape::new(Geometry::Image { w, h, png: png.into() }, kurbo::Affine::IDENTITY);
    s.stroke = None;
    s.micron = micron.map(|m| m * pw as f64 / w);
    let at = if x == y { format!("{x:.0}") } else { format!("{x:.0} × {y:.0}") };
    let mm = 25.4 / 72.0;
    let mut say = format!("{pw} × {ph} pixels, {at} dpi{}: {:.1} × {:.1} mm", if r.dpi.is_some() { "" } else { " (the file gives none)" }, w * mm, h * mm);
    if let Some(m) = micron {
        say = format!("{say}; it shows {} across", curvexa_core::scalebar::say(m * pw as f64));
    }
    if !r.note.is_empty() {
        say = format!("{say}. {}", r.note);
    }
    Ok((s, say))
}

/// Micrometres that a pixel of a TIFF is wide in truth, as Zeiss and FEI/Thermo electron microscopes,
/// ImageJ and OME-TIFF write it.
fn micron(b: &[u8]) -> Option<f64> {
    let tags = Tags::new(b)?;
    // (Old files are in Windows' letters, where µ is one byte.)
    let text = |tag| tags.data(tag).map(|d| String::from_utf8(d.to_vec()).unwrap_or_else(|_| d.iter().map(|c| *c as char).collect()));
    let after = |s: &str, key: &str| s.lines().find_map(|l| Some(l.trim().strip_prefix(key)?.trim_start().strip_prefix('=')?.trim().to_string()));
    let from = || {
        if let Some(zeiss) = text(34118) {
            return curvexa_core::scalebar::parse(&after(&zeiss, "Image Pixel Size").or_else(|| after(&zeiss, "Pixel Size"))?);
        }
        if let Some(fei) = text(34682).or_else(|| text(34680)) {
            return Some(after(&fei, "PixelWidth")?.parse::<f64>().ok()? * 1e6);
        }
        let about = text(270)?;
        if about.starts_with("ImageJ=") {
            // The resolution is in pixels for each unit named here.
            let unit = after(&about, "unit")?.replace("\\u00B5", "µ");
            let (at, _, 8) = tags.place(282)? else { return None };
            return Some(curvexa_core::scalebar::parse(&format!("1 {unit}"))? * tags.u32(at + 4)? as f64 / tags.u32(at)? as f64);
        }
        let ome = |key: &str| Some(about.split_once(key)?.1.split_once('"')?.0.to_string());
        curvexa_core::scalebar::parse(&format!("{} {}", ome(" PhysicalSizeX=\"")?, ome(" PhysicalSizeXUnit=\"").unwrap_or("µm".into())))
    };
    from().filter(|m| m.is_finite() && *m > 0.0)
}

/// The same from the text file JEOL microscopes put beside a picture, which is `wide` pixels wide.
fn micron_beside(text: &str, wide: u32) -> Option<f64> {
    let value = |key: &str| text.lines().find_map(|l| Some(l.trim().strip_prefix(key)?.strip_prefix(' ')?.trim()));
    let num = |key: &str| value(key)?.split(' ').next()?.parse::<f64>().ok().filter(|v| *v > 0.0);
    // Older ones give a pixel in millimetres.
    if let Some(mm) = num("$CM_PIXEL_SIZE") {
        return Some(mm * 1e3);
    }
    let full = num("$CM_FULL_SIZE")?;
    let across = curvexa_core::scalebar::parse(value("$$SM_MICRON_MARKER")?)? * full / num("$$SM_MICRON_BAR")?;
    // The bar is given in whole pixels, up to 2 % off; the magnification, of a print 120 mm wide, is exact.
    let print = num("$CM_MAG").map(|m| 120e3 / m).filter(|p| (across / p - 1.0).abs() < 0.03);
    Some(print.unwrap_or(across) / wide as f64)
}

/// The tags of a TIFF's first page, or of the Exif part of a photo (the same thing).
struct Tags<'a> {
    b: &'a [u8],
    le: bool,
    /// Number -> (type, how many, where the value or its place is).
    tags: std::collections::HashMap<u16, (u16, usize, usize)>,
    next: usize,
}

impl<'a> Tags<'a> {
    fn new(b: &'a [u8]) -> Option<Tags<'a>> {
        let le = b.starts_with(b"II*\0");
        if !le && !b.starts_with(b"MM\0*") {
            return None;
        }
        let mut t = Tags { b, le, tags: Default::default(), next: 0 };
        t.at(t.u32(4)? as usize)?;
        Some(t)
    }

    /// Those of the page at `ifd`.
    fn at(&mut self, ifd: usize) -> Option<()> {
        let n = self.u16(ifd)? as usize;
        self.tags = (0..n).map_while(|i| { let e = ifd + 2 + i * 12; Some((self.u16(e)?, (self.u16(e + 2)?, self.u32(e + 4)? as usize, e + 8))) }).collect();
        self.next = self.u32(ifd + 2 + n * 12).unwrap_or(0) as usize;
        Some(())
    }

    fn u16(&self, o: usize) -> Option<u16> {
        let x = self.b.get(o..o + 2)?.try_into().ok()?;
        Some(if self.le { u16::from_le_bytes(x) } else { u16::from_be_bytes(x) })
    }

    fn u32(&self, o: usize) -> Option<u32> {
        let x = self.b.get(o..o + 4)?.try_into().ok()?;
        Some(if self.le { u32::from_le_bytes(x) } else { u32::from_be_bytes(x) })
    }

    /// Where the values of a tag are, and the size of each.
    fn place(&self, tag: u16) -> Option<(usize, usize, usize)> {
        let &(ty, count, at) = self.tags.get(&tag)?;
        let size = match ty { 1 | 2 | 6 | 7 => 1, 3 | 8 => 2, 4 | 9 | 11 | 13 => 4, 5 | 10 | 12 => 8, _ => return None };
        Some((if count.checked_mul(size)? <= 4 { at } else { self.u32(at)? as usize }, count, size))
    }

    /// The `k`th value of a tag.
    fn val(&self, tag: u16, k: usize) -> Option<usize> {
        let (at, count, size) = self.place(tag)?;
        match size {
            _ if k >= count => None,
            1 => self.b.get(at + k).map(|v| *v as usize),
            2 => self.u16(at + k * 2).map(|v| v as usize),
            4 => self.u32(at + k * 4).map(|v| v as usize),
            _ => None,
        }
    }

    fn data(&self, tag: u16) -> Option<&'a [u8]> {
        let (at, count, size) = self.place(tag)?;
        self.b.get(at..at.checked_add(count * size)?)
    }

    fn dpi(&self) -> Option<(f64, f64)> {
        let per = |tag| {
            let (at, _, size) = self.place(tag)?;
            (size == 8).then_some(())?;
            Some(self.u32(at)? as f64 / self.u32(at + 4)? as f64)
        };
        // (Unit 1 gives the shape of the pixels only, or, from ImageJ, a scale bar's.)
        let k = match self.val(296, 0).unwrap_or(2) { 2 => 1.0, 3 => 2.54, _ => return None };
        let x = per(282)?;
        Some((x * k, per(283).unwrap_or(x) * k))
    }
}

/// The dots per inch a picture file says it has. Values no picture is made at (they come from
/// scales, or stand for nothing) are left out.
fn resolution(b: &[u8]) -> Option<(f64, f64)> {
    let be = |o: usize| Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?));
    let le = |o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?));
    let metre = |x: u32, y: u32| (x as f64 * 0.0254, y as f64 * 0.0254);
    let found = if b.starts_with(&[0x89, 0x50, 0x4e, 0x47]) {
        let mut at = 8;
        loop {
            let kind = b.get(at + 4..at + 8)?;
            if kind == b"pHYs" {
                break (*b.get(at + 16)? == 1).then_some(metre(be(at + 8)?, be(at + 12)?))?;
            }
            if kind == b"IDAT" {
                return None;
            }
            at = at.checked_add(12)?.checked_add(be(at)? as usize)?;
        }
    } else if b.starts_with(b"BM") {
        (le(14)? >= 40).then_some(metre(le(38)?, le(42)?))?
    } else if b.starts_with(&[0xFF, 0xD8]) {
        let (mut at, mut exif) = (2, None);
        loop {
            // (FF, kind, length)
            let part = b.get(at..at + 4).filter(|p| p[0] == 0xFF && p[1] != 0xDA);
            let Some(part) = part else { break exif? };
            let long = u16::from_be_bytes([part[2], part[3]]) as usize;
            let body = b.get(at + 4..at + 2 + long).unwrap_or(&[]);
            if part[1] == 0xE0 && body.starts_with(b"JFIF\0") && body.len() >= 12 && (1..=2).contains(&body[7]) {
                let k = if body[7] == 2 { 2.54 } else { 1.0 };
                break (u16::from_be_bytes([body[8], body[9]]) as f64 * k, u16::from_be_bytes([body[10], body[11]]) as f64 * k);
            }
            if part[1] == 0xE1 && body.starts_with(b"Exif\0\0") {
                exif = exif.or(Tags::new(&body[6..]).and_then(|t| t.dpi()));
            }
            at += 2 + long;
        }
    } else {
        Tags::new(b)?.dpi()?
    };
    // 300 dots an inch are written as 11,811 a metre.
    let round = |v: f64| if (v - v.round()).abs() < 0.05 { v.round() } else { (v * 100.0).round() / 100.0 };
    let ok = |v: f64| (20.0..=5000.0).contains(&v);
    (ok(found.0) && ok(found.1)).then(|| (round(found.0), round(found.1)))
}

/// A TIFF's first page.
fn tiff(bytes: &[u8]) -> Result<(Bitmap, String), String> {
    use tiff::{ColorType, decoder::{Decoder, DecodingResult, Limits}};
    let e = |e: tiff::TiffError| e.to_string();
    let tags = Tags::new(bytes);
    let val = |tag, k| tags.as_ref().and_then(|t| t.val(tag, k));
    // The library knows neither palettes nor the usual kind of Lab: read as greys and as RGB, they
    // are the numbers of the colours and L, a and b.
    let ink = val(262, 0);
    let mut own = vec![];
    if let (Some(t), Some(3 | 8)) = (&tags, ink) {
        let (at, as_) = (t.place(262).unwrap().0, if ink == Some(3) { 1u16 } else { 2 });
        own = bytes.to_vec();
        own[at..at + 2].copy_from_slice(&if t.le { as_.to_le_bytes() } else { as_.to_be_bytes() });
    }
    let mut limits = Limits::default();
    (limits.decoding_buffer_size, limits.intermediate_buffer_size) = (3 << 30, 2 << 30);
    let mut from = Decoder::new(Cursor::new(if own.is_empty() { bytes } else { &own })).map_err(e)?.with_limits(limits);
    let ((w, h), kind) = (from.dimensions().map_err(e)?, from.colortype().map_err(e)?);
    let count = w as usize * h as usize;
    if count as u64 > MOST {
        return Err(format!("{w} × {h} pixels are too many"));
    }
    let mut data = DecodingResult::U8(vec![]);
    let layout = from.read_image_to_buffer(&mut data).map_err(e)?;
    let bits = kind.bit_depth();
    let extra = val(338, 0).unwrap_or(0);
    // Samples of a pixel: those of its colour, and in all.
    let (n, all) = match kind {
        ColorType::Gray(_) => (1, 1),
        ColorType::GrayA(_) => (1, 2),
        ColorType::Multiband { num_samples, .. } => (1, num_samples as usize),
        ColorType::RGB(_) | ColorType::YCbCr(_) | ColorType::Lab(_) => (3, 3),
        ColorType::RGBA(_) => (3, 4),
        ColorType::CMYK(_) => (4, 4),
        ColorType::CMYKA(_) => (4, 5),
        _ => return Err(format!("a TIFF of the kind {kind:?}")),
    };
    // One plane after the other, or the samples of each pixel together.
    let planes = layout.planes > 1;
    let place = |i: usize, k: usize| if planes { k * count + i } else { i * all + k };
    let short = || "the file is damaged or cut off".to_string();
    // The largest value a sample can have, if it says what is white.
    type Value = Box<dyn Fn(usize) -> f64 + Sync + Send>;
    // As they are, when they are bytes already.
    let mut bytes8 = None;
    let row = (w as usize * bits as usize * if planes { 1 } else { all }).div_ceil(8);
    let (long, full, value): (usize, Option<f64>, Value) = match data {
        DecodingResult::U8(v) if bits < 8 => {
            let (b, wide) = (bits as usize, w as usize * if planes { 1 } else { all });
            let most = (1u16 << b) - 1;
            (v.len() / row.max(1) * wide, Some(most as f64), Box::new(move |i| {
                let (y, x) = (i / wide, i % wide);
                ((v[y * row + x * b / 8] >> (8 - b - x * b % 8)) as u16 & most) as f64
            }))
        }
        DecodingResult::U8(v) => {
            let v = std::sync::Arc::new(v);
            bytes8 = Some(v.clone());
            (v.len(), Some(255.0), Box::new(move |i| v[i] as f64))
        }
        DecodingResult::U16(v) => (v.len(), Some(65535.0), Box::new(move |i| v[i] as f64)),
        DecodingResult::U32(v) => (v.len(), Some(u32::MAX as f64), Box::new(move |i| v[i] as f64)),
        DecodingResult::U64(v) => (v.len(), Some(u64::MAX as f64), Box::new(move |i| v[i] as f64)),
        DecodingResult::F16(v) => (v.len(), Some(1.0), Box::new(move |i| v[i].to_f64())),
        DecodingResult::F32(v) => (v.len(), Some(1.0), Box::new(move |i| v[i] as f64)),
        DecodingResult::F64(v) => (v.len(), Some(1.0), Box::new(move |i| v[i])),
        DecodingResult::I8(v) => (v.len(), None, Box::new(move |i| v[i] as f64)),
        DecodingResult::I16(v) => (v.len(), None, Box::new(move |i| v[i] as f64)),
        DecodingResult::I32(v) => (v.len(), None, Box::new(move |i| v[i] as f64)),
        DecodingResult::I64(v) => (v.len(), None, Box::new(move |i| v[i] as f64)),
    };
    if long < count * all {
        return Err(short());
    }
    let mut rgba = vec![255u8; count * 4];
    let px = rgba.as_chunks_mut::<4>().0;
    let mut notes: Vec<String> = vec![];
    let byte = |v: f64, full: f64| (v / full * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    // The samples of the colours, a byte each, on all processors.
    let samples = |f: &(dyn Fn(f64) -> u8 + Sync)| -> Vec<u8> {
        let mut to = vec![0; count * n];
        let step = count.div_ceil(crate::regions::processors()).max(4096);
        std::thread::scope(|s| {
            for (part, to) in to.chunks_mut(step * n).enumerate() {
                let (value, bytes) = (&value, &bytes8);
                s.spawn(move || {
                    for (j, p) in to.chunks_exact_mut(n).enumerate() {
                        let i = part * step + j;
                        p.iter_mut().enumerate().for_each(|(k, p)| *p = match bytes { Some(v) => v[place(i, k)], None => f(value(place(i, k))) });
                    }
                });
            }
        });
        to
    };
    let icc = tags.as_ref().and_then(|t| t.data(34675));
    let set = |px: &mut [[u8; 4]], rgb: &[u8]| px.iter_mut().zip(rgb.as_chunks::<3>().0).for_each(|(p, c)| p[..3].copy_from_slice(c));
    match n {
        1 if ink == Some(3) => {
            let colours = 1usize << bits.min(16);
            // (Some writers forget that these have 16 bits.)
            let raw: Vec<usize> = (0..3 * colours).map(|i| val(320, i)).collect::<Option<_>>().ok_or_else(short)?;
            let shift = if raw.iter().all(|v| *v < 256) { 0 } else { 8 };
            for (i, p) in px.iter_mut().enumerate() {
                let c = value(place(i, 0)) as usize;
                (0..3).for_each(|k| p[k] = (raw[k * colours + c] >> shift) as u8);
            }
        }
        1 if bits <= 8 && full.is_some() => {
            let grey = samples(&|v| byte(v, full.unwrap()));
            match icc.and_then(|icc| cms::to_srgb(icc, 1, &grey)) {
                Some(rgb) => set(px, &rgb),
                None => px.iter_mut().zip(&grey).for_each(|(p, g)| *p = [*g, *g, *g, 255]),
            }
        }
        1 => {
            // Measured values, unless they fill the range that pictures have. (42113: what stands for no value.)
            let none = tags.as_ref().and_then(|t| t.data(42113)).and_then(|d| String::from_utf8_lossy(d).trim_matches([' ', '\0']).parse::<f64>().ok());
            let there = |v: f64| v.is_finite() && none.is_none_or(|n| v != n && v as f32 != n as f32);
            let (lo, hi) = (0..count).map(|i| value(place(i, 0))).filter(|v| there(*v)).fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
            let (from, to) = match full {
                Some(f) if lo >= 0.0 && hi <= f && hi > f / 4.0 => (0.0, f),
                _ => {
                    let show = |v: f64| if v.abs() >= 1e5 || v != 0.0 && v.abs() < 1e-3 { format!("{v:.3e}") } else { format!("{}", (v * 1000.0).round() / 1000.0) };
                    if lo < hi {
                        notes.push(format!("Its values are shown from {} (black) to {} (white)", show(lo), show(hi)));
                    }
                    (lo, hi)
                }
            };
            for (i, p) in px.iter_mut().enumerate() {
                let v = value(place(i, 0));
                let g = if to > from { byte(v - from, to - from) } else { 0 };
                *p = if there(v) { [g, g, g, 255] } else { [0; 4] };
            }
        }
        3 if ink == Some(8) || matches!(kind, ColorType::Lab(_)) => {
            let full = full.ok_or_else(|| "a TIFF in Lab of an unusual kind".to_string())?;
            for (i, p) in px.iter_mut().enumerate() {
                let [l, a, b] = [0, 1, 2].map(|k| value(place(i, k)) / full);
                let ab = |v: f64| if ink == Some(8) { (if v > 0.5 { v - 1.0 } else { v }) * 255.0 } else { v * 255.0 - 128.0 };
                let c = curvexa_core::edit::lab_to_rgb(l * 100.0, ab(a), ab(b)).to_rgb();
                (0..3).for_each(|k| p[k] = byte(c[k], 1.0));
            }
        }
        3 => {
            let full = full.unwrap_or(127.0);
            let mut rgb = samples(&|v| byte(v, full));
            if matches!(kind, ColorType::YCbCr(_)) {
                for c in rgb.as_chunks_mut::<3>().0 {
                    let [y, b, r] = [c[0] as f64, c[1] as f64 - 128.0, c[2] as f64 - 128.0];
                    *c = [y + 1.402 * r, y - 0.344136 * b - 0.714136 * r, y + 1.772 * b].map(|v| byte(v, 255.0));
                }
            }
            set(px, icc.and_then(|icc| cms::to_srgb(icc, 3, &rgb)).as_deref().unwrap_or(&rgb));
        }
        _ => {
            let full = full.unwrap_or(127.0);
            let cmyk = samples(&|v| byte(v, full));
            match icc.and_then(|icc| cms::to_srgb(icc, 4, &cmyk)) {
                Some(rgb) => set(px, &rgb),
                None => px.iter_mut().zip(cmyk.as_chunks::<4>().0).for_each(|(p, c)| (0..3).for_each(|k| p[k] = ((255 - c[k] as u32) * (255 - c[3] as u32) / 255) as u8)),
            }
        }
    }
    // Only what is said to be transparency is (1: its colours are multiplied by it).
    if all == n + 1 && (1..=2).contains(&extra) {
        let full = full.unwrap_or(127.0);
        for (i, p) in px.iter_mut().enumerate() {
            p[3] = byte(value(place(i, n)), full);
            if extra == 1 && (1..255).contains(&p[3]) {
                (0..3).for_each(|k| p[k] = (p[k] as u32 * 255 / p[3] as u32).min(255) as u8);
            }
        }
    }
    // Pages that are not smaller copies of this one or masks.
    let pages = Tags::new(bytes).map_or(1, |mut t| {
        let mut n = 1;
        for _ in 0..10_000 {
            if t.next == 0 || t.at(t.next).is_none() {
                break;
            }
            n += (t.val(254, 0).unwrap_or(0) & 5 == 0) as usize;
        }
        n
    });
    if pages > 1 {
        notes.push(format!("It is the first of the file's {pages} pages"));
    }
    Ok((Bitmap { w, h, rgba }, notes.join(". ")))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A TIFF of one strip: (tag, type, count, value) and what follows the directory.
    fn tif(tags: &[(u16, u16, u32, u32)], rest: &[u8]) -> Vec<u8> {
        let mut b = b"II*\0\x08\0\0\0".to_vec();
        b.extend((tags.len() as u16).to_le_bytes());
        for t in tags {
            b.extend(t.0.to_le_bytes());
            b.extend(t.1.to_le_bytes());
            b.extend(t.2.to_le_bytes());
            b.extend(t.3.to_le_bytes());
        }
        b.extend([0; 4]);
        b.extend(rest);
        b
    }

    /// Size, resolution, turn and measured values as the file gives them.
    #[test]
    fn pictures_keep_their_size_turn_and_values() {
        // 2 × 1 pixels of 32-bit measured values, 600 dpi across and 300 down, stored lying on its side.
        let at = 8 + 2 + 12 * 12 + 4;
        let mut rest = [600u32, 1, 300, 1].map(u32::to_le_bytes).concat();
        rest.extend([10.0f32, 30.0].map(f32::to_le_bytes).concat());
        let tags = [(256, 4, 1, 2), (257, 4, 1, 1), (258, 3, 1, 32), (259, 3, 1, 1), (262, 3, 1, 1), (273, 4, 1, at + 16), (274, 3, 1, 6), (277, 3, 1, 1), (278, 4, 1, 1), (279, 4, 1, 8), (282, 5, 1, at), (339, 3, 1, 3)];
        let r = read(&tif(&tags, &rest)).unwrap();
        assert_eq!((r.bitmap.w, r.bitmap.h, &r.bitmap.rgba[..]), (1, 2, &[0, 0, 0, 255, 255, 255, 255, 255][..]));
        assert!(!r.note.is_empty());
        // The resolution down is missing: the one across counts for both.
        assert_eq!(r.dpi, Some((600.0, 600.0)));

        // A PNG at 11811 dots a metre is 300 dpi: 300 dots are an inch wide.
        let mut b = Bitmap { w: 300, h: 150, rgba: vec![9; 300 * 150 * 4] }.png();
        let mut dots = b"\0\0\0\x09pHYs".to_vec();
        dots.extend([11811u32, 11811].map(u32::to_be_bytes).concat());
        dots.extend([1, 0, 0, 0, 0]);
        b.splice(33..33, dots);
        let (s, note) = shape(b.clone(), None).unwrap();
        assert_eq!((s.bbox().width().round(), s.bbox().height().round()), (72.0, 36.0), "{note}");
        let Geometry::Image { .. } = &s.geometry else { panic!() };
        assert_eq!(resolution(&b), Some((300.0, 300.0)));
        assert_eq!(resolution(b"BM"), None);
        assert!(read(b"nothing").is_err());
    }

    #[test]
    fn microscope_pictures_know_their_scale() {
        // A grey picture 2 pixels wide with one text tag, and a resolution of 5 pixels a unit.
        let with = |tag: u16, text: &[u8]| {
            let at = 8 + 2 + 11 * 12 + 4;
            let mut rest = [5u32, 1].map(u32::to_le_bytes).concat();
            rest.extend([9, 9, 0, 0]);
            rest.extend(text);
            let mut tags = vec![(256, 4, 1, 2), (257, 4, 1, 1), (258, 3, 1, 8), (259, 3, 1, 1), (262, 3, 1, 1), (273, 4, 1, at + 8), (277, 3, 1, 1), (278, 4, 1, 1), (279, 4, 1, 2), (282, 5, 1, at), (tag, 2, text.len() as u32, at + 12)];
            tags.sort();
            tif(&tags, &rest)
        };
        let zeiss = b"0\r\nAP_WIDTH\r\nWidth = 114.3 \xb5m\r\nAP_IMAGE_PIXEL_SIZE\r\nImage Pixel Size = 111.6 nm\r\n";
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a / b - 1.0).abs() < 1e-9);
        assert!(near(micron(&with(34118, zeiss)), 0.1116));
        assert!(near(micron(&with(34682, b"[Scan]\r\nPixelWidth=4.15064e-008\r\n")), 0.0415064));
        assert!(near(micron(&with(270, b"ImageJ=1.53t\nunit=\\u00B5m\nmin=0\n")), 0.2));
        assert!(near(micron(&with(270, b"ImageJ=1.53t\nunit=nm\n")), 0.0002));
        assert!(near(micron(&with(270, b"<OME><Pixels ID=\"0\" PhysicalSizeX=\"65\" PhysicalSizeXUnit=\"nm\"/></OME>")), 0.065));
        for (tag, text) in [(270, &b"a photo"[..]), (34118, b"Pixel Size = 0.0 fm"), (34682, b"PixelWidth=0"), (270, b"ImageJ=1.53t\nunit=inch\n")] {
            assert_eq!(micron(&with(tag, text)), None);
        }
        let (s, note) = shape(with(34118, zeiss), None).unwrap();
        let Geometry::Image { w, .. } = s.geometry else { panic!() };
        assert!(near(s.micron, 0.2232 / w) && note.contains("223.2 nm across"), "{note}");

        let jeol = "$CM_MAG 90\r\n$$SM_MICRON_BAR 192\r\n$$SM_MICRON_MARKER 100um\r\n$CM_FULL_SIZE 2560 1920\r\n";
        assert!(near(micron_beside(jeol, 2560), 120e3 / 90.0 / 2560.0));
        // Another print size: the bar alone counts.
        assert!(near(micron_beside(&jeol.replace("MAG 90", "MAG 70"), 1280), 100.0 / 192.0 * 2.0));
        assert!(near(micron_beside("$CM_PIXEL_SIZE 8.333333E-05\n", 1280), 0.08333333));
        assert_eq!(micron_beside("a note about this picture", 1280), None);
    }
}
