//! Lenses: an object that changes how everything beneath it looks inside its
//! outline (magnify, fish eye, colour changes, wireframe, transparency).
//! Worked out as vectors: each object below is copied, changed and clipped
//! to the lens, so every export format gets the same result.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::envelope::map_points;
use crate::{Color, Fill, Geometry, Shape, Stroke, outline};
use kurbo::{Affine, Point, Shape as _};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Lens {
    /// The lens's own fill, `rate` (0..1) see-through.
    Transparency { rate: f64 },
    /// Everything beneath enlarged `amount` times about the lens's centre.
    Magnify { amount: f64 },
    /// Bulged out from the centre (positive) or pinched in (negative), -10..=10.
    FishEye { rate: f64 },
    /// Lighter (positive) or darker (negative), -1..=1.
    Brighten { rate: f64 },
    /// Colours turned to their opposites.
    Invert,
    /// Shades of one colour: dark becomes `color`, light stays white.
    TintedGrayscale { color: Color },
    /// `color` added to the colours beneath (light mixing).
    ColorAdd { color: Color },
    /// Outlines only, in the given colours (None keeps the object's own).
    Wireframe { outline: Option<Color>, fill: Option<Color> },
}

/// Every lens type with starting settings, for menus.
pub const KINDS: [Lens; 8] = [
    Lens::Transparency { rate: 0.5 },
    Lens::Magnify { amount: 2.0 },
    Lens::FishEye { rate: 1.5 },
    Lens::Brighten { rate: 0.5 },
    Lens::Invert,
    Lens::TintedGrayscale { color: Color::Rgb { r: 0.45, g: 0.25, b: 0.05 } },
    Lens::ColorAdd { color: Color::Rgb { r: 0.5, g: 0.0, b: 0.0 } },
    Lens::Wireframe { outline: Some(Color::Rgb { r: 0.0, g: 0.0, b: 0.0 }), fill: Some(Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }) },
];

impl Lens {
    pub fn name(&self) -> &'static str {
        match self {
            Lens::Transparency { .. } => "Transparency",
            Lens::Magnify { .. } => "Magnify",
            Lens::FishEye { .. } => "Fish Eye",
            Lens::Brighten { .. } => "Brighten",
            Lens::Invert => "Invert",
            Lens::TintedGrayscale { .. } => "Tinted Grayscale",
            Lens::ColorAdd { .. } => "Color Add",
            Lens::Wireframe { .. } => "Wireframe",
        }
    }

    /// The colour seen through the lens, or None when colours pass unchanged.
    // Limitation: colour lenses work in RGB, so CMYK and spot colours seen through them become RGB;
    // bitmaps beneath keep their colours (only Magnify and Fish Eye change them).
    fn recolor(&self, c: Color) -> Option<Color> {
        let [r, g, b] = c.to_rgb();
        let rgb = |f: &dyn Fn(f64, f64) -> f64, o: [f64; 3]| Color::Rgb { r: f(r, o[0]), g: f(g, o[1]), b: f(b, o[2]) };
        Some(match *self {
            Lens::Brighten { rate } => {
                let k = rate.clamp(-1.0, 1.0);
                rgb(&|v, _| if k >= 0.0 { v + k * (1.0 - v) } else { v * (1.0 + k) }, [0.0; 3])
            }
            Lens::Invert => rgb(&|v, _| 1.0 - v, [0.0; 3]),
            Lens::TintedGrayscale { color } => {
                let lum = 0.3 * r + 0.59 * g + 0.11 * b;
                rgb(&|_, t| t + (1.0 - t) * lum, color.to_rgb())
            }
            Lens::ColorAdd { color } => rgb(&|v, a| (v + a).min(1.0), color.to_rgb()),
            _ => return None,
        })
    }
}

fn recolor_fill(lens: &Lens, f: &Fill) -> Fill {
    let c = |c: &Color| lens.recolor(*c).unwrap_or(*c);
    match f {
        Fill::None => Fill::None,
        Fill::Solid(x) => Fill::Solid(c(x)),
        Fill::Linear { start, end, angle } => Fill::Linear { start: c(start), end: c(end), angle: *angle },
        // Patterns are drawn as plain pieces by then.
        Fill::Pattern(p) => Fill::Pattern(p.clone()),
        Fill::Texture(t) => Fill::Texture(*t),
        Fill::Mesh(m) => Fill::Mesh(m.clone()),
        Fill::Fountain(f) => {
            let mut f = f.clone();
            f.stops.iter_mut().for_each(|s| s.color = c(&s.color));
            Fill::Fountain(f)
        }
    }
}

/// The finer settings of a lens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Options {
    /// Colour lenses leave the paper alone (otherwise e.g. Invert turns blank paper black).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remove_face: bool,
    /// Show what lies at this page point instead of what is under the lens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewpoint: Option<Point>,
    /// A frozen lens keeps the view it had, in the lens's own space, wherever it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<Vec<Shape>>,
}

/// Everything lens piece `lens_shape` adds over `below` (page space): the paper as
/// the lens sees it, then a changed, clipped copy of each piece that shows through.
pub fn views(lens: &Lens, lens_shape: &Shape, below: &[&Shape]) -> Vec<Shape> {
    let o = &lens_shape.lens_opts;
    let mut out = vec![];
    // An open curve has no area to see through.
    if outline::closed_only(&lens_shape.to_path()).elements().is_empty() {
        return out;
    }
    let white = Color::Rgb { r: 1.0, g: 1.0, b: 1.0 };
    if let Some(paper) = lens.recolor(white).filter(|c| !o.remove_face && *c != white) {
        let mut p = lens_shape.clone();
        (p.fill, p.stroke, p.lens, p.lens_opts) = (Fill::Solid(paper), None, None, Options::default());
        out.push(p);
    }
    // Only pieces that can show through the lens, or each lens would copy
    // every earlier lens's copies too and the count would double per lens.
    let seen = reach(lens, lens_shape);
    out.extend(below.iter().filter(|b| overlaps(b, seen)).map(|b| view(lens, lens_shape, b)));
    out
}

/// A frozen view piece (stored in the lens's space) put where the lens now is.
pub fn place(piece: &Shape, lens_shape: &Shape) -> Shape {
    let mut p = piece.clone();
    p.transform = lens_shape.transform * p.transform;
    p.clip.iter_mut().for_each(|c| c.0 = lens_shape.transform * c.0.clone());
    p
}

/// Stores views (page space) in `lens_shape`'s own space, for freezing.
pub fn unplace(pieces: Vec<Shape>, lens_shape: &Shape) -> Vec<Shape> {
    let inv = lens_shape.transform.inverse();
    pieces
        .into_iter()
        .map(|mut p| {
            p.transform = inv * p.transform;
            p.clip.iter_mut().for_each(|c| c.0 = inv * c.0.clone());
            p
        })
        .collect()
}

/// A piece `below` as seen through the lens piece `lens_shape` (both page space, flattened).
pub fn view(lens: &Lens, lens_shape: &Shape, below: &Shape) -> Shape {
    let region = outline::closed_only(&lens_shape.to_path());
    let bounds = region.bounding_box();
    let centre = bounds.center();
    let mut b = below.clone();
    if let Some(vp) = lens_shape.lens_opts.viewpoint {
        // Bring what lies at the viewpoint under the lens.
        let shift = Affine::translate(centre - vp);
        b.transform = shift * b.transform;
        b.clip.iter_mut().for_each(|c| c.0 = shift * c.0.clone());
    }
    match *lens {
        Lens::Magnify { amount } => {
            let m = Affine::translate(centre.to_vec2()) * Affine::scale(amount.max(0.01)) * Affine::translate(-centre.to_vec2());
            b.transform = m * b.transform;
            b.clip.iter_mut().for_each(|c| c.0 = m * c.0.clone());
        }
        Lens::FishEye { rate } => {
            // r' = R (r/R)^g: g < 1 bulges the middle out, g > 1 pinches it in.
            let reach = (bounds.width().max(bounds.height()) / 2.0).max(1e-9);
            let g = if rate >= 0.0 { 1.0 / (1.0 + rate) } else { 1.0 - rate };
            let warp = |p: Point| {
                let d = p - centre;
                let r = d.hypot();
                if r < 1e-12 { p } else { centre + d * (reach * (r / reach).powf(g) / r) }
            };
            if !matches!(b.geometry, Geometry::Image { .. }) {
                b.geometry = Geometry::Path(map_points(&b.to_path(), reach / 24.0, warp));
                b.transform = Affine::IDENTITY;
            }
            b.clip.iter_mut().for_each(|c| c.0 = map_points(&c.0, reach / 24.0, warp));
        }
        Lens::Wireframe { outline, fill } => {
            let line = outline.or(b.stroke.as_ref().map(|s| s.color));
            b.stroke = line.map(|c| Stroke::solid(c, 0.5));
            b.fill = fill.map_or(Fill::None, Fill::Solid);
            b.opacity = 1.0;
        }
        Lens::Transparency { .. } => {}
        _ => {
            b.fill = recolor_fill(lens, &b.fill);
            if let Some(s) = &mut b.stroke {
                s.color = lens.recolor(s.color).unwrap_or(s.color);
            }
            if let Some(s) = &mut b.shadow {
                s.color = lens.recolor(s.color).unwrap_or(s.color);
            }
        }
    }
    b.clip.extend(lens_shape.clip.iter().cloned());
    b.clip.push((region, lens_shape.even_odd));
    b
}

/// The page area whose contents can show through `lens_shape`.
pub fn reach(lens: &Lens, lens_shape: &Shape) -> kurbo::Rect {
    let mut b = lens_shape.bbox();
    if let Some(vp) = lens_shape.lens_opts.viewpoint {
        b = b + (vp - b.center());
    }
    match *lens {
        // Magnifying by less than 1 brings in what lies around the lens.
        Lens::Magnify { amount } if amount < 1.0 => {
            let c = b.center();
            let k = 1.0 / amount.max(0.01);
            kurbo::Rect::from_center_size(c, (b.width() * k, b.height() * k))
        }
        _ => b,
    }
}

/// Whether piece `s` (with its outline, shadow and clips) can draw inside `area`.
pub fn overlaps(s: &Shape, area: kurbo::Rect) -> bool {
    let mut grow = s.stroke.as_ref().map_or(0.0, |st| st.width);
    if let Some(sh) = &s.shadow {
        grow += sh.dx.abs() + sh.dy.abs() + 3.0 * sh.blur;
    }
    let r = s.clip.iter().fold(s.bbox().inflate(grow, grow), |r, (c, _)| r.intersect(c.bounding_box()));
    r.x0 <= area.x1 && r.x1 >= area.x0 && r.y0 <= area.y1 && r.y1 >= area.y0 && r.x0 <= r.x1 && r.y0 <= r.y1
}

/// The lens object itself, drawn over what it shows: a transparency lens
/// shows its fill, the others only their outline.
pub fn face(lens: &Lens, lens_shape: &Shape) -> Shape {
    let mut s = lens_shape.clone();
    match lens {
        Lens::Transparency { rate } => s.opacity *= 1.0 - rate.clamp(0.0, 1.0),
        _ => s.fill = Fill::None,
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_viewpoint_and_frozen() {
        let mut lens_shape = Shape::new(Geometry::Ellipse { rx: 20.0, ry: 20.0 }, Affine::translate((50.0, 50.0)));
        lens_shape.fill = Fill::Solid(Color::BLACK);
        let mut dot = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((145.0, 45.0)));
        dot.fill = Fill::Solid(Color::Rgb { r: 0.2, g: 0.4, b: 1.0 });
        // Invert over blank paper: the paper turns black; with the face removed, nothing.
        let v = views(&Lens::Invert, &lens_shape, &[&dot]);
        assert_eq!(v.len(), 1, "the dot is outside the lens");
        assert_eq!(v[0].fill, Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 0.0 }));
        lens_shape.lens_opts.remove_face = true;
        assert!(views(&Lens::Invert, &lens_shape, &[&dot]).is_empty());
        // Looking at (150, 50) brings the dot under the lens.
        lens_shape.lens_opts.viewpoint = Some(Point::new(150.0, 50.0));
        let v = views(&Lens::Invert, &lens_shape, &[&dot]);
        assert_eq!(v.len(), 1);
        assert!((v[0].bbox().center() - Point::new(50.0, 50.0)).hypot() < 1e-9);
        // Frozen views travel with the lens.
        let frozen = unplace(v, &lens_shape);
        lens_shape.transform = Affine::translate((80.0, 50.0));
        assert!((place(&frozen[0], &lens_shape).bbox().center() - Point::new(80.0, 50.0)).hypot() < 1e-9);
    }

    #[test]
    fn lens_views() {
        let mut lens_shape = Shape::new(Geometry::Ellipse { rx: 20.0, ry: 20.0 }, Affine::translate((50.0, 50.0)));
        lens_shape.fill = Fill::Solid(Color::Rgb { r: 1.0, g: 1.0, b: 0.0 });
        let mut dot = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((45.0, 45.0)));
        dot.fill = Fill::Solid(Color::Rgb { r: 0.2, g: 0.4, b: 1.0 });
        let big = view(&Lens::Magnify { amount: 3.0 }, &lens_shape, &dot);
        assert_eq!(big.bbox(), kurbo::Rect::new(35.0, 35.0, 65.0, 65.0));
        assert_eq!(big.clip.len(), 1, "clipped to the lens");
        let inv = view(&Lens::Invert, &lens_shape, &dot);
        assert_eq!(inv.fill, Fill::Solid(Color::Rgb { r: 0.8, g: 0.6, b: 0.0 }));
        let fish = view(&Lens::FishEye { rate: 1.0 }, &lens_shape, &dot).bbox();
        assert!(fish.width() > 12.0 && (fish.center() - Point::new(50.0, 50.0)).hypot() < 1e-6, "{fish:?}");
        let wire = view(&KINDS[7], &lens_shape, &dot);
        assert_eq!((wire.fill.clone(), wire.stroke.unwrap().width), (Fill::Solid(Color::Rgb { r: 1.0, g: 1.0, b: 1.0 }), 0.5));
        assert_eq!(face(&Lens::Transparency { rate: 0.25 }, &lens_shape).opacity, 0.75);
        assert_eq!(face(&Lens::Invert, &lens_shape).fill, Fill::None);
        // Of no area, or next to none, over something large: it must end, and soon.
        let mut page = dot.clone();
        page.geometry = Geometry::Rect { w: 900.0, h: 900.0, radius: 0.0 };
        let eye = Lens::FishEye { rate: 1.5 };
        lens_shape.geometry = Geometry::Ellipse { rx: 1e-7, ry: 1e-7 };
        assert!(view(&eye, &lens_shape, &page).to_path().elements().len() < 30_000);
        lens_shape.geometry = Geometry::Path(kurbo::BezPath::from_svg("M0 0 C40 -60 80 60 120 0").unwrap());
        assert!(views(&eye, &lens_shape, &[&page]).is_empty());
    }
}
