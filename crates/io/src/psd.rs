//! Photoshop (.psd) import: every pixel layer as a bitmap on a layer of its
//! own, in place, with its visibility and opacity; or the flattened image when
//! the file has no layers. Sized by the file's resolution.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Document, Geometry, Layer, Shape};
use kurbo::Affine;

/// Pixels per inch from the ResolutionInfo resource (72 when absent).
fn resolution(b: &[u8]) -> f64 {
    let be32 = |at: usize| b.get(at..at + 4).map_or(0, |s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]));
    let colour_len = be32(26) as usize;
    let start = 30 + colour_len;
    let (len, mut at) = (be32(start) as usize, start + 4);
    let end = (at + len).min(b.len());
    while at + 12 <= end && &b[at..at + 4] == b"8BIM" {
        let id = u16::from_be_bytes([b[at + 4], b[at + 5]]);
        let name_len = b[at + 6] as usize;
        let name_pad = (name_len + 1 + 1) & !1;
        let size_at = at + 6 + name_pad;
        let size = be32(size_at) as usize;
        let data = size_at + 4;
        if id == 0x03ED {
            let ppi = be32(data) as f64 / 65536.0;
            return if ppi > 1.0 { ppi } else { 72.0 };
        }
        at = data + ((size + 1) & !1);
    }
    72.0
}

/// PNG of straight-alpha RGBA pixels.
pub(crate) fn png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut pre = rgba.to_vec();
    for p in pre.chunks_mut(4) {
        let a = p[3] as u16;
        (0..3).for_each(|c| p[c] = ((p[c] as u16 * a + 127) / 255) as u8);
    }
    tiny_skia::Pixmap::from_vec(pre, tiny_skia::IntSize::from_wh(w, h)?)?.encode_png().ok()
}

/// A bitmap object of the canvas-sized `rgba` cut to `x0..x1, y0..y1`, placed at that spot.
fn piece(rgba: &[u8], cw: u32, (x0, y0, x1, y1): (u32, u32, u32, u32), k: f64) -> Option<Shape> {
    let (w, h) = (x1.checked_sub(x0)?.max(1), y1.checked_sub(y0)?.max(1));
    let mut out = Vec::new();
    for y in y0..y0 + h {
        let row = ((y * cw + x0) * 4) as usize;
        out.extend_from_slice(rgba.get(row..row + (w * 4) as usize)?);
    }
    if out.chunks(4).all(|p| p[3] == 0) {
        return None;
    }
    let mut s = Shape::new(Geometry::Image { w: w as f64 * k, h: h as f64 * k, png: png(w, h, &out)?.into() }, Affine::translate((x0 as f64 * k, y0 as f64 * k)));
    s.stroke = None;
    Some(s)
}

/// Reads a .psd into a one-page document the size of the image.
pub fn import(bytes: &[u8]) -> Result<Document, String> {
    crate::guarded(|| read(bytes))
}

fn read(bytes: &[u8]) -> Result<Document, String> {
    let psd = psd::Psd::from_bytes(bytes).map_err(|e| format!("not a readable Photoshop file: {e}"))?;
    let (cw, ch) = (psd.width(), psd.height());
    let k = 72.0 / resolution(bytes);
    let mut doc = Document::new(cw as f64 * k, ch as f64 * k);
    let mut layers: Vec<Layer> = vec![];
    for l in psd.layers() {
        // The psd crate gives the last pixel's row and column, not one past them.
        let rect = (l.layer_left().max(0) as u32, l.layer_top().max(0) as u32, ((l.layer_right() + 1).max(0) as u32).min(cw), ((l.layer_bottom() + 1).max(0) as u32).min(ch));
        let Some(mut s) = piece(&l.rgba(), cw, rect, k) else { continue };
        s.opacity = l.opacity() as f64 / 255.0;
        let mut layer = Layer::new(l.name());
        layer.visible = l.visible();
        layer.shapes.push(s);
        layers.push(layer);
    }
    if layers.is_empty() {
        let s = piece(&psd.rgba(), cw, (0, 0, cw, ch), k).ok_or("the image is empty")?;
        let mut layer = Layer::new("Image");
        layer.shapes.push(s);
        layers.push(layer);
    }
    // Photoshop lists layers bottom first, as Curvexa does.
    let mut id = 1;
    for l in &mut layers {
        for s in &mut l.shapes {
            s.id = id;
            id += 1;
        }
    }
    doc.pages[0].layers = layers;
    doc.next_id = id;
    Ok(doc)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A minimal layered PSD written by hand: 4 × 2 px at 144 ppi, one layer
    /// covering the right half in red.
    pub fn tiny_psd() -> Vec<u8> {
        let mut b = vec![];
        let be16 = |b: &mut Vec<u8>, v: u16| b.extend(v.to_be_bytes());
        let be32 = |b: &mut Vec<u8>, v: u32| b.extend(v.to_be_bytes());
        b.extend(b"8BPS");
        be16(&mut b, 1);
        b.extend([0; 6]);
        be16(&mut b, 4); // channels
        be32(&mut b, 2); // height
        be32(&mut b, 4); // width
        be16(&mut b, 8);
        be16(&mut b, 3); // RGB
        be32(&mut b, 0); // colour mode data
        // Image resources: ResolutionInfo, 144 ppi.
        let mut res = vec![];
        res.extend(b"8BIM");
        res.extend(0x03EDu16.to_be_bytes());
        res.extend([0, 0]);
        res.extend(16u32.to_be_bytes());
        res.extend((144u32 << 16).to_be_bytes());
        res.extend([0, 1, 0, 1]);
        res.extend((144u32 << 16).to_be_bytes());
        res.extend([0, 1, 0, 1]);
        be32(&mut b, res.len() as u32);
        b.extend(&res);
        // Layer and mask information.
        let mut layer = vec![];
        layer.extend(0u32.to_be_bytes()); // top
        layer.extend(2u32.to_be_bytes()); // left
        layer.extend(2u32.to_be_bytes()); // bottom
        layer.extend(4u32.to_be_bytes()); // right
        layer.extend(4u16.to_be_bytes());
        for ch in [0i16, 1, 2, -1] {
            layer.extend(ch.to_be_bytes());
            layer.extend((2u32 + 4).to_be_bytes());
        }
        layer.extend(b"8BIMnorm");
        layer.extend([255, 0, 0, 0]);
        let name = b"\x03Red";
        let extra: Vec<u8> = [0u32.to_be_bytes(), 0u32.to_be_bytes()].concat().into_iter().chain(name.iter().copied()).collect();
        layer.extend((extra.len() as u32).to_be_bytes());
        layer.extend(&extra);
        // Channel data: raw, 4 pixels each.
        for v in [255u8, 0, 0, 255] {
            layer.extend([0, 0]);
            layer.extend([v; 4]);
        }
        let mut info = vec![];
        info.extend(1i16.to_be_bytes());
        info.extend(&layer);
        if info.len() % 2 == 1 {
            info.push(0);
        }
        let mut lmi = vec![];
        lmi.extend((info.len() as u32).to_be_bytes());
        lmi.extend(&info);
        lmi.extend(0u32.to_be_bytes());
        be32(&mut b, lmi.len() as u32);
        b.extend(&lmi);
        // Flattened image: raw.
        be16(&mut b, 0);
        for c in 0..4 {
            for _y in 0..2 {
                for x in 0..4 {
                    b.push(if x >= 2 && (c == 0 || c == 3) { 255 } else if c == 3 { 255 } else { 0 });
                }
            }
        }
        b
    }

    #[test]
    fn reads_layers_in_place_at_the_files_resolution() {
        let doc = import(&tiny_psd()).unwrap();
        assert_eq!((doc.pages[0].width, doc.pages[0].height), (2.0, 1.0), "4 × 2 px at 144 ppi");
        let l = &doc.pages[0].layers[0];
        assert_eq!(l.name, "Red");
        let s = &l.shapes[0];
        assert_eq!(s.bbox(), kurbo::Rect::new(1.0, 0.0, 2.0, 1.0), "the right half");
        assert!(import(b"not a psd").is_err());
    }
}
