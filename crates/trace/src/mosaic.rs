//! Pointillizer (a picture remade as coloured dots) and PhotoCocktail (a
//! picture remade from other photos as tiles), as vector objects.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::bitmap::{self, Bitmap};
use curvexa_core::{Color, Fill, Geometry, Shape};
use kurbo::{Affine, Rect};

fn mean(b: &Bitmap, x0: u32, y0: u32, x1: u32, y1: u32) -> Option<[f64; 4]> {
    let mut s = [0f64; 4];
    let mut n = 0.0;
    for y in y0..y1.min(b.h) {
        for x in x0..x1.min(b.w) {
            let i = ((y * b.w + x) * 4) as usize;
            let a = b.rgba[i + 3] as f64 / 255.0;
            for c in 0..3 {
                s[c] += b.rgba[i + c] as f64 * a;
            }
            s[3] += a;
            n += 1.0;
        }
    }
    (n > 0.0 && s[3] > 0.0).then(|| [s[0] / s[3] / 255.0, s[1] / s[3] / 255.0, s[2] / s[3] / 255.0, s[3] / n])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Points {
    /// Dots across the picture.
    pub across: u32,
    /// Dot size as a share of the spacing (1 = touching).
    pub size: f64,
    /// Darker areas get bigger dots.
    pub vary: bool,
    /// Squares instead of circles.
    pub squares: bool,
}

/// Pointillizer: `b` (drawn over `area` of the page) as a group of coloured dots.
pub fn pointillize(b: &Bitmap, area: Rect, o: &Points) -> Shape {
    let n = o.across.clamp(2, 400);
    let cell = b.w as f64 / n as f64;
    let rows = (b.h as f64 / cell).ceil() as u32;
    let k = area.width() / b.w as f64;
    let mut dots = vec![];
    for j in 0..rows {
        for i in 0..n {
            let (x0, y0) = ((i as f64 * cell) as u32, (j as f64 * cell) as u32);
            let (x1, y1) = (((i + 1) as f64 * cell).ceil() as u32, ((j + 1) as f64 * cell).ceil() as u32);
            let Some([r, g, bl, a]) = mean(b, x0, y0, x1, y1) else { continue };
            if a < 0.2 {
                continue;
            }
            let dark = 1.0 - (0.299 * r + 0.587 * g + 0.114 * bl);
            let d = cell * k * o.size * if o.vary { 0.35 + 0.9 * dark } else { 1.0 };
            let centre = (area.x0 + (i as f64 + 0.5) * cell * k, area.y0 + (j as f64 + 0.5) * cell * k);
            let geometry = if o.squares { Geometry::Rect { w: d, h: d, radius: 0.0 } } else { Geometry::Ellipse { rx: d / 2.0, ry: d / 2.0 } };
            let at = if o.squares { Affine::translate((centre.0 - d / 2.0, centre.1 - d / 2.0)) } else { Affine::translate(centre) };
            let mut s = Shape::new(geometry, at);
            (s.fill, s.stroke) = (Fill::Solid(Color::Rgb { r, g, b: bl }), None);
            dots.push(s);
        }
    }
    Shape::new(Geometry::Group(dots), Affine::IDENTITY)
}

/// One tile photo: its picture (as PNG, shared by every cell using it) and average colour.
pub struct Tile {
    pub png: std::sync::Arc<[u8]>,
    pub colour: [f64; 3],
}

/// Prepares tile photos: each cropped square from the middle, made `px` across.
pub fn tiles(photos: &[Bitmap], px: u32) -> Vec<Tile> {
    photos
        .iter()
        .filter(|p| p.w > 0 && p.h > 0)
        .map(|p| {
            let s = p.w.min(p.h);
            let (x0, y0) = ((p.w - s) / 2, (p.h - s) / 2);
            let mut sq = Vec::with_capacity((s * s * 4) as usize);
            for y in y0..y0 + s {
                let row = ((y * p.w + x0) * 4) as usize;
                sq.extend_from_slice(&p.rgba[row..row + (s * 4) as usize]);
            }
            let small = bitmap::resample(&Bitmap { w: s, h: s, rgba: sq }, px, px, true);
            let m = mean(&small, 0, 0, px, px).unwrap_or([0.5, 0.5, 0.5, 1.0]);
            Tile { png: small.png().into(), colour: [m[0], m[1], m[2]] }
        })
        .collect()
}

/// PhotoCocktail: `b` (drawn over `area`) rebuilt from `tiles`, `across` cells
/// wide, each cell the tile whose colour is nearest, with a `tint` (0..1) of
/// the cell's own colour laid over it to bring the picture out.
pub fn photo_cocktail(b: &Bitmap, area: Rect, tiles: &[Tile], across: u32, tint: f64) -> Option<Shape> {
    if tiles.is_empty() {
        return None;
    }
    let n = across.clamp(2, 200);
    let cell = b.w as f64 / n as f64;
    let rows = (b.h as f64 / cell).ceil() as u32;
    let k = area.width() / b.w as f64;
    let size = cell * k;
    let mut kids = vec![];
    let mut used = vec![0usize; tiles.len()];
    for j in 0..rows {
        for i in 0..n {
            let (x0, y0) = ((i as f64 * cell) as u32, (j as f64 * cell) as u32);
            let (x1, y1) = (((i + 1) as f64 * cell).ceil() as u32, ((j + 1) as f64 * cell).ceil() as u32);
            let Some([r, g, bl, a]) = mean(b, x0, y0, x1, y1) else { continue };
            if a < 0.2 {
                continue;
            }
            // Nearest colour, with a little cost for reuse so the tiles vary.
            let best = tiles
                .iter()
                .enumerate()
                .min_by(|x, y| {
                    let d = |t: &(usize, &Tile)| (t.1.colour[0] - r).powi(2) + (t.1.colour[1] - g).powi(2) + (t.1.colour[2] - bl).powi(2) + used[t.0] as f64 * 0.0004;
                    d(x).total_cmp(&d(y))
                })
                .map(|t| t.0)
                .unwrap();
            used[best] += 1;
            let at = Affine::translate((area.x0 + i as f64 * size, area.y0 + j as f64 * size));
            let mut img = Shape::new(Geometry::Image { w: size, h: size, png: tiles[best].png.clone() }, at);
            img.stroke = None;
            kids.push(img);
            if tint > 0.0 {
                let mut t = Shape::new(Geometry::Rect { w: size, h: size, radius: 0.0 }, at);
                (t.fill, t.stroke, t.opacity) = (Fill::Solid(Color::Rgb { r, g, b: bl }), None, tint.clamp(0.0, 1.0));
                kids.push(t);
            }
        }
    }
    Some(Shape::new(Geometry::Group(kids), Affine::IDENTITY))
}

/// Bevel effect: light and shade over a shape whose silhouette is `mask`'s
/// alpha, `width` pixels in from its edge (soft edge), or raised from the page
/// round its edge (emboss). Light comes from `angle` degrees (anticlockwise
/// from the right); `strength` 0..1. Returns white and black shading with alpha.
pub fn bevel(mask: &Bitmap, width: f64, angle: f64, strength: f64, emboss: bool) -> Bitmap {
    let (w, h) = (mask.w as usize, mask.h as usize);
    let inside: Vec<bool> = mask.rgba.chunks(4).map(|p| p[3] >= 128).collect();
    // Distance to the edge (city-block passes, then a little smoothing), inside and out.
    let dist = |want: bool| -> Vec<f64> {
        let big = (w + h) as f64;
        let mut d: Vec<f64> = inside.iter().map(|&i| if i == want { big } else { 0.0 }).collect();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x > 0 {
                    d[i] = d[i].min(d[i - 1] + 1.0);
                }
                if y > 0 {
                    d[i] = d[i].min(d[i - w] + 1.0);
                }
                if x > 0 && y > 0 {
                    d[i] = d[i].min(d[i - w - 1] + std::f64::consts::SQRT_2);
                }
                if x + 1 < w && y > 0 {
                    d[i] = d[i].min(d[i - w + 1] + std::f64::consts::SQRT_2);
                }
            }
        }
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let i = y * w + x;
                if x + 1 < w {
                    d[i] = d[i].min(d[i + 1] + 1.0);
                }
                if y + 1 < h {
                    d[i] = d[i].min(d[i + w] + 1.0);
                }
                if x + 1 < w && y + 1 < h {
                    d[i] = d[i].min(d[i + w + 1] + std::f64::consts::SQRT_2);
                }
                if x > 0 && y + 1 < h {
                    d[i] = d[i].min(d[i + w - 1] + std::f64::consts::SQRT_2);
                }
            }
        }
        d
    };
    let din = dist(true);
    let dout = if emboss { dist(false) } else { vec![0.0; w * h] };
    let wid = width.max(1.0);
    // Height: rising over `width` from the edge (and, embossed, falling away outside it).
    let height: Vec<f64> = (0..w * h)
        .map(|i| {
            if inside[i] {
                let t = (din[i] / wid).min(1.0);
                t * t * (3.0 - 2.0 * t)
            } else if emboss {
                let t = (dout[i] / wid).min(1.0);
                -(1.0 - t) * (1.0 - t) * 0.5
            } else {
                0.0
            }
        })
        .collect();
    let a = angle.to_radians();
    // Light from that side and from above; y down on the bitmap.
    let light = (a.cos(), -a.sin());
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !inside[i] && !(emboss && dout[i] < wid) {
                continue;
            }
            let g = |xx: usize, yy: usize| height[yy.min(h - 1) * w + xx.min(w - 1)];
            let gx = g(x + 1, y) - g(x.saturating_sub(1), y);
            let gy = g(x, y + 1) - g(x, y.saturating_sub(1));
            // Facing the light where the surface rises towards it.
            let shade = -(gx * light.0 + gy * light.1) * wid * 0.5;
            let s = (shade * strength).clamp(-1.0, 1.0);
            let o = i * 4;
            if s > 0.0 {
                out[o..o + 4].copy_from_slice(&[255, 255, 255, (s * 255.0) as u8]);
            } else {
                out[o..o + 4].copy_from_slice(&[0, 0, 0, (-s * 255.0) as u8]);
            }
        }
    }
    Bitmap { w: mask.w, h: mask.h, rgba: out }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn halves() -> Bitmap {
        // Left half black, right half white, 40 × 20 px.
        let mut rgba = vec![];
        for _y in 0..20 {
            for x in 0..40 {
                let v = if x < 20 { 0 } else { 255 };
                rgba.extend([v, v, v, 255]);
            }
        }
        Bitmap { w: 40, h: 20, rgba }
    }

    #[test]
    fn pointillizer_makes_dots_of_the_colours_beneath() {
        let g = pointillize(&halves(), Rect::new(0.0, 0.0, 400.0, 200.0), &Points { across: 10, size: 1.0, vary: true, squares: false });
        let dots = g.leaves();
        assert_eq!(dots.len(), 50, "10 across, 5 down");
        assert_eq!(dots[0].fill, Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 0.0 }));
        assert!(dots[0].bbox().width() > dots[9].bbox().width(), "dark dots are bigger");
        assert!((dots[0].bbox().center().x - 20.0).abs() < 1e-9);
    }

    #[test]
    fn photo_cocktail_picks_matching_tiles() {
        let solid = |v: u8| Bitmap { w: 8, h: 6, rgba: [v, v, v, 255].repeat(48) };
        let t = tiles(&[solid(250), solid(5)], 4);
        assert!(t[0].colour[0] > 0.9 && t[1].colour[0] < 0.1);
        let g = photo_cocktail(&halves(), Rect::new(0.0, 0.0, 400.0, 200.0), &t, 4, 0.0).unwrap();
        let cells = g.leaves();
        assert_eq!(cells.len(), 8);
        let png_of = |s: &Shape| match &s.geometry {
            Geometry::Image { png, .. } => png.clone(),
            _ => panic!(),
        };
        assert_eq!(png_of(&cells[0]), t[1].png, "the black half from the dark photo");
        assert_eq!(png_of(&cells[3]), t[0].png);
        assert!(photo_cocktail(&halves(), Rect::new(0.0, 0.0, 1.0, 1.0), &[], 4, 0.0).is_none());
    }

    #[test]
    fn bevel_lights_one_side_and_shades_the_other() {
        // A filled square in the middle of a 40 × 40 picture.
        let mut rgba = vec![0u8; 40 * 40 * 4];
        for y in 10..30 {
            for x in 10..30 {
                rgba[(y * 40 + x) * 4 + 3] = 255;
            }
        }
        let m = Bitmap { w: 40, h: 40, rgba };
        // Light from the left: the left edge is lit, the right edge in shade, the middle flat.
        let b = bevel(&m, 5.0, 180.0, 1.0, false);
        let px = |x: usize, y: usize| { let o = (y * 40 + x) * 4; (b.rgba[o], b.rgba[o + 3]) };
        assert!(px(11, 20).0 == 255 && px(11, 20).1 > 50, "{:?}", px(11, 20));
        assert!(px(28, 20).0 == 0 && px(28, 20).1 > 50, "{:?}", px(28, 20));
        assert!(px(20, 20).1 < 10, "flat top");
        assert_eq!(px(2, 2).1, 0, "nothing outside");
        let e = bevel(&m, 5.0, 180.0, 1.0, true);
        assert!(e.rgba[((20 * 40 + 8) * 4) + 3] > 0, "emboss shades outside the edge too");
    }
}
