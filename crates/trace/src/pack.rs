//! PNG files packed on all processors: the rows in strips, each packed by itself, which together
//! make one stream as any program reads it. Large pictures take a fraction of the time.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::regions::{processors, spread};
use flate2::{Compress, Compression, Crc, FlushCompress, Status};

/// About how many bytes make a strip: fewer pack worse, as each strip starts knowing nothing.
const STRIP: usize = 1_000_000;

fn chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut crc = Crc::new();
    crc.update(name);
    crc.update(data);
    [&(data.len() as u32).to_be_bytes()[..], name, data, &crc.sum().to_be_bytes()].concat()
}

const ADLER: u64 = 65521;

/// The two sums the stream ends with.
fn sums(data: &[u8]) -> (u64, u64) {
    data.chunks(4096).fold((1, 0), |(mut a, mut b), part| {
        for v in part {
            a += *v as u64;
            b += a;
        }
        (a % ADLER, b % ADLER)
    })
}

/// `to` as what `row` differs by from its neighbours (`n` bytes to the left, and in `up`), in the
/// PNG way `how`.
fn differ(how: u8, n: usize, row: &[u8], up: &[u8], to: &mut [u8]) {
    let (first, rest) = to.split_at_mut(n);
    let near = row.iter().zip(up).zip(&up[n..]).zip(&row[n..]).map(|(((a, c), b), x)| (*x, *a, *b, *c));
    for (i, t) in first.iter_mut().enumerate() {
        *t = row[i].wrapping_sub(match how {
            2 | 4 => up[i],
            3 => up[i] / 2,
            _ => 0,
        });
    }
    let to = rest.iter_mut().zip(near);
    match how {
        0 => rest.copy_from_slice(&row[n..]),
        1 => to.for_each(|(t, (x, a, ..))| *t = x.wrapping_sub(a)),
        2 => to.for_each(|(t, (x, _, b, _))| *t = x.wrapping_sub(b)),
        3 => to.for_each(|(t, (x, a, b, _))| *t = x.wrapping_sub(((a as u16 + b as u16) / 2) as u8)),
        _ => to.for_each(|(t, (x, a, b, c))| {
            let (pa, pb) = (b as i16 - c as i16, a as i16 - c as i16);
            let (pa, pb, pc) = (pa.abs(), pb.abs(), (pa + pb).abs());
            *t = x.wrapping_sub(if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c });
        }),
    }
}

/// `data` packed; more can follow it, unless it is the `last`.
fn deflate(data: &[u8], last: bool) -> Vec<u8> {
    let (mut out, mut pack) = (vec![], Compress::new(Compression::default(), false));
    loop {
        out.reserve(data.len() / 3 + 1024);
        let s = pack.compress_vec(&data[pack.total_in() as usize..], &mut out, if last { FlushCompress::Finish } else { FlushCompress::Sync });
        // It is through when it leaves room unused.
        if !matches!(s, Ok(Status::Ok | Status::BufError)) || !last && pack.total_in() as usize == data.len() && out.len() < out.capacity() {
            return out;
        }
    }
}

/// A PNG of 8-bit samples, `n` to a pixel (1 grey, 2 grey and opacity, 3 RGB, 4 RGB and opacity).
/// `row` fills in the samples of a row.
pub fn png(w: u32, h: u32, n: usize, dpi: Option<f64>, row: &(dyn Fn(usize, &mut [u8]) + Sync)) -> Vec<u8> {
    let (wide, high) = (w as usize * n, h as usize);
    let rows = (STRIP / wide.max(1)).max(1);
    let strip = |k: usize| {
        let (from, to) = (k * rows, ((k + 1) * rows).min(high));
        let (mut up, mut now) = (vec![0; wide], vec![0; wide]);
        if from > 0 {
            row(from - 1, &mut up);
        }
        let mut plain = Vec::with_capacity((wide + 1) * (to - from));
        let mut bare = plain.clone();
        let (mut best, mut other) = (vec![0; wide], vec![0; wide]);
        for y in from..to {
            row(y, &mut now);
            // The way that leaves the smallest numbers packs best.
            let mut least = (u64::MAX, 0);
            for how in [4, 1, 2, 3, 0] {
                differ(how, n, &now, &up, &mut other);
                let size = other.iter().map(|v| (*v as i8).unsigned_abs() as u64).sum();
                if size < least.0 {
                    least = (size, how);
                    std::mem::swap(&mut best, &mut other);
                }
            }
            plain.push(least.1);
            plain.extend(&best);
            bare.push(0);
            bare.extend(&now);
            std::mem::swap(&mut up, &mut now);
        }
        // Flat drawings pack better as they are: the start of the strip tells.
        let start = plain.len().min(100_000);
        if deflate(&bare[..start], true).len() < deflate(&plain[..start], true).len() {
            plain = bare;
        }
        // (The stream's own two bytes come before the first strip.)
        let mut out = if k == 0 { vec![0x78, 1] } else { vec![] };
        out.extend(deflate(&plain, to == high));
        (chunk(b"IDAT", &out), sums(&plain), plain.len() as u64)
    };
    let count = high.div_ceil(rows);
    let strips = spread(count, processors().min(count), &strip);
    let kind = [0, 0, 4, 2, 6][n];
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(chunk(b"IHDR", &[&w.to_be_bytes()[..], &h.to_be_bytes(), &[8, kind, 0, 0, 0]].concat()));
    if let Some(dpi) = dpi {
        let n = ((dpi / 0.0254).round() as u32).to_be_bytes();
        out.extend(chunk(b"pHYs", &[&n[..], &n, &[1]].concat()));
    }
    let (mut a, mut b) = (1, 0);
    for (data, (a2, b2), len) in strips {
        out.extend(data);
        (a, b) = ((a + a2 + ADLER - 1) % ADLER, (b + b2 + len % ADLER * (a + ADLER - 1)) % ADLER);
    }
    out.extend(chunk(b"IDAT", &((b << 16 | a) as u32).to_be_bytes()));
    out.extend(chunk(b"IEND", &[]));
    out
}

/// The rows of a PNG as they are packed in it, which PDF and PostScript take as they are
/// (FlateDecode with predictor 15): width, height, 8-bit samples to a pixel, and the stream.
/// None for the kinds they do not take: other depths, palettes, interlaced, a colour left out.
pub fn rows(png: &[u8]) -> Option<(u32, u32, usize, Vec<u8>)> {
    let mut rest = png.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (mut head, mut data) = (None, vec![]);
    loop {
        let len = u32::from_be_bytes(*rest.first_chunk()?) as usize;
        let (name, body) = (rest.get(4..8)?, rest.get(8..8 + len)?);
        match name {
            b"IHDR" => {
                let &[a, b, c, d, e, f, g, h, 8, kind, 0, 0, 0] = body else { return None };
                let parts = [1, 0, 3, 0, 2, 0, 4].get(kind as usize).copied().filter(|n| *n > 0)?;
                head = Some((u32::from_be_bytes([a, b, c, d]), u32::from_be_bytes([e, f, g, h]), parts));
            }
            b"tRNS" => return None,
            b"IDAT" => data.extend_from_slice(body),
            b"IEND" => return head.map(|(w, h, n)| (w, h, n, data)),
            _ => {}
        }
        rest = rest.get(12 + len..)?;
    }
}

/// `data`, `n` samples to a pixel, packed as [`rows`] gives it.
pub fn packed(w: u32, h: u32, n: usize, data: &[u8]) -> Vec<u8> {
    let file = png(w, h, n, None, &|y, to| to.copy_from_slice(&data[y * to.len()..][..to.len()]));
    rows(&file).map_or(vec![], |r| r.3)
}

#[cfg(test)]
mod tests {
    #[test]
    fn strips_make_one_picture() {
        // Several strips, of noise, a slope and flat colour, in every kind.
        for n in 1..=4 {
            let (w, h) = (1200, 4_000_000 / 1200 / n);
            let mut seed = 7u32;
            let px: Vec<u8> = (0..w * h * n)
                .map(|i| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    match i / (w * n) % 90 {
                        0..30 => (seed >> 24) as u8,
                        30..60 => (i / 7) as u8,
                        _ => 200,
                    }
                })
                .collect();
            let file = super::png(w as u32, h as u32, n, Some(300.0), &|y, to| to.copy_from_slice(&px[y * w * n..][..w * n]));
            let mut r = png::Decoder::new(std::io::Cursor::new(&file)).read_info().unwrap();
            let mut back = vec![0; r.output_buffer_size().unwrap()];
            r.next_frame(&mut back).unwrap();
            r.finish().unwrap();
            assert!(back == px, "{n}");
            let (rw, rh, rn, _) = super::rows(&file).unwrap();
            assert_eq!((rw, rh, rn), (w as u32, h as u32, n));
            assert!(file.len() < px.len() * 6 / 10, "{n}: {} of {}", file.len(), px.len());
        }
    }
}
