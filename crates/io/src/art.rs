//! Page art as SVG and PDF describe it (gradients along any line, clip paths, soft masks,
//! repeated tiles) made into Curvexa's own fountain fills, transparencies and PowerClips.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::fountain::{Fountain, Kind, Stop};
use curvexa_core::pattern::{Pattern, Tile};
use curvexa_core::{Color, Fade, Fill, Geometry, Layer, Page, Shape, gradient_line};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _, Vec2};

/// Straight red, green, blue and alpha, 0..1.
pub type Rgba = [f64; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Spread {
    #[default]
    Pad,
    Reflect,
    Repeat,
}

/// A gradient with its place on the page.
#[derive(Clone, Debug)]
pub struct Grad {
    /// Gradient space to the page.
    pub place: Affine,
    pub line: Line,
    /// Position and colour, in order.
    pub stops: Vec<(f64, Rgba)>,
    pub spread: Spread,
}

#[derive(Clone, Copy, Debug)]
pub enum Line {
    Linear(Point, Point),
    /// Centre, and the radii the first and last stops lie at.
    Radial(Point, f64, f64),
}

fn mix(a: Rgba, b: Rgba, t: f64) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn rgb(c: Rgba) -> Color {
    Color::Rgb { r: c[0], g: c[1], b: c[2] }
}

fn grey(v: f64) -> Color {
    Color::Rgb { r: v, g: v, b: v }
}

fn luma(c: Rgba) -> f64 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

impl Grad {
    fn at(&self, t: f64) -> Rgba {
        let t = match self.spread {
            Spread::Pad => t.clamp(0.0, 1.0),
            Spread::Repeat => t.rem_euclid(1.0),
            Spread::Reflect => 1.0 - (t.rem_euclid(2.0) - 1.0).abs(),
        };
        let Some(&(mut p0, mut c0)) = self.stops.first() else { return [0.0; 4] };
        for &(p, c) in &self.stops {
            if t <= p {
                return if p > p0 { mix(c0, c, (t - p0) / (p - p0)) } else { c };
            }
            (p0, c0) = (p, c);
        }
        c0
    }

    /// The colour at a page point.
    fn colour(&self, back: Affine, p: Point) -> Rgba {
        let q = back * p;
        self.at(match self.line {
            Line::Linear(a, b) => (q - a).dot(b - a) / (b - a).hypot2().max(1e-12),
            Line::Radial(c, r0, r1) => ((q - c).hypot() - r0) / (r1 - r0).max(1e-9),
        })
    }

    /// The gradient as a fountain across an object filling `b`, and its opacity along the
    /// same way; None when a fountain cannot show it (an oval, or one that repeats).
    fn fountain(&self, b: Rect) -> Option<(Fountain, Vec<(f64, f64)>)> {
        let det = self.place.determinant();
        if self.stops.is_empty() || det.abs() < 1e-12 || b.width().max(b.height()) <= 0.0 {
            return None;
        }
        // t (gradient) = t0 + k * s, s being the way along the fountain, 0..1.
        let (kind, angle, offset, t0, k) = match self.line {
            Line::Linear(p, q) => {
                let v = (q - p) / (q - p).hypot2().max(1e-12);
                let [a, b2, c, d, ..] = self.place.inverse().as_coeffs();
                // Colours run across the page along this normal, at |n| gradient lengths a point.
                let n = Vec2::new(a * v.x + b2 * v.y, c * v.x + d * v.y);
                let angle = (-n.y).atan2(n.x).to_degrees();
                let (from, to) = gradient_line(b, angle);
                let t = |z: Point| (self.place.inverse() * z - p).dot(v);
                (Kind::Linear, angle, [0.0; 2], t(from), t(to) - t(from))
            }
            Line::Radial(c, r0, r1) => {
                let [a, b2, c2, d, ..] = self.place.as_coeffs();
                let (x, y) = (Vec2::new(a, b2), Vec2::new(c2, d));
                let size = det.abs().sqrt();
                if (x.hypot() - y.hypot()).abs() > 0.02 * size || x.dot(y).abs() > 0.02 * size * size || r1 <= r0 || b.width() <= 0.0 || b.height() <= 0.0 {
                    return None;
                }
                let at = self.place * c - b.center();
                let f = Fountain::two(Kind::Radial, Color::BLACK, Color::BLACK, 0.0);
                (Kind::Radial, 0.0, [at.x / (b.width() / 2.0), at.y / (b.height() / 2.0)], -r0 / (r1 - r0), f.radius(b) / size / (r1 - r0))
            }
        };
        if self.spread != Spread::Pad && (t0 < -1e-6 || t0 + k > 1.0 + 1e-6) {
            return None;
        }
        // Just inside the ends: a gradient that stops at the object's edge is nothing beyond it.
        const IN: f64 = 1e-3;
        let mut stops = vec![(0.0, self.at(t0 + IN * k))];
        stops.extend(self.stops.iter().map(|&(p, c)| ((p - t0) / k.max(1e-12), c)).filter(|s| s.0 > IN && s.0 < 1.0 - IN));
        stops.push((1.0, self.at(t0 + (1.0 - IN) * k)));
        let fountain = Fountain { kind, stops: stops.iter().map(|&(pos, c)| Stop { pos, color: rgb(c) }).collect(), angle, offset, edge_pad: 0.0, hue: Default::default(), frame: None, full_turn: false };
        Some((fountain, stops.iter().map(|&(p, c)| (p, c[3])).collect()))
    }

    /// A shape for `path` painted with the gradient.
    pub fn paint(&self, path: &BezPath, even_odd: bool) -> Vec<Shape> {
        let path = force_closed(path);
        let b = path.bounding_box();
        let mut s = Shape::new(Geometry::Path(path.clone()), Affine::IDENTITY);
        (s.stroke, s.even_odd) = (None, even_odd);
        let Some((f, alpha)) = self.fountain(b) else {
            let Some(mut img) = self.picture(b) else { return vec![] };
            img.stroke = None;
            return clip(&path, even_odd, vec![img]);
        };
        see_through(&mut s, &f, &alpha);
        s.fill = match (f.stops.as_slice(), f.kind) {
            ([a, b], Kind::Linear) => Fill::Linear { start: a.color, end: b.color, angle: f.angle },
            _ => Fill::Fountain(Box::new(f)),
        };
        vec![s]
    }

    /// The gradient drawn as a picture over `b`.
    fn picture(&self, b: Rect) -> Option<Shape> {
        let k = (1000.0 / b.width().max(b.height())).min(2.0);
        let (w, h) = ((b.width() * k).ceil().max(1.0) as u32, (b.height() * k).ceil().max(1.0) as u32);
        if !(b.width() > 0.0 && b.height() > 0.0) || self.place.determinant().abs() < 1e-12 {
            return None;
        }
        let back = self.place.inverse();
        let px: Vec<u8> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| self.colour(back, Point::new(b.x0 + (x as f64 + 0.5) * b.width() / w as f64, b.y0 + (y as f64 + 0.5) * b.height() / h as f64)).map(|v| (v * 255.0).round() as u8))
            .collect();
        picture(w, h, &px, Affine::translate(b.origin().to_vec2()) * Affine::scale_non_uniform(b.width(), b.height()))
    }
}

/// Gives `s` the opacity `alpha` runs through along `f`: plain, a fade, or a mask of greys.
fn see_through(s: &mut Shape, f: &Fountain, alpha: &[(f64, f64)]) {
    let (a, b) = (alpha[0].1, alpha[alpha.len() - 1].1);
    if alpha.iter().all(|x| (x.1 - a).abs() < 0.004) {
        s.opacity *= a;
    } else if f.kind == Kind::Linear && s.fade.is_none() && !matches!(s.geometry, Geometry::Group(_) | Geometry::Clip { .. }) && alpha.iter().all(|x| (x.1 - (a + (b - a) * x.0)).abs() < 0.02) {
        s.fade = Some(Fade { radial: false, angle: f.angle, start: a, end: b });
    } else {
        s.mask = Some(Box::new(Fill::Fountain(Box::new(Fountain { stops: alpha.iter().map(|&(pos, v)| Stop { pos, color: grey(v) }).collect(), ..f.clone() }))));
    }
}

/// Fills close every part of a path by themselves; Curvexa fills only closed ones.
pub(crate) use crate::cdr::force_closed;

/// RGBA pixels as a picture; `place` puts the unit square (top left at 0, 0) on the page.
pub fn picture(w: u32, h: u32, rgba: &[u8], place: Affine) -> Option<Shape> {
    Some(placed(crate::psd::png(w, h, rgba)?, place))
}

/// The PNG `png` over the unit square of `place`.
pub fn placed(png: Vec<u8>, place: Affine) -> Shape {
    let [a, b, c, d, ..] = place.as_coeffs();
    // Sized in points, so what is left of the placing is a turn, a flip or a slant.
    let (iw, ih) = (a.hypot(b).max(1e-6), c.hypot(d).max(1e-6));
    let mut s = Shape::new(Geometry::Image { w: iw, h: ih, png: png.into() }, place * Affine::scale_non_uniform(1.0 / iw, 1.0 / ih));
    s.stroke = None;
    s
}

/// A picture that may be a piece of a larger one: how its pixels lie on the page, how many there are,
/// what of the page it is seen in.
struct Piece<'a> {
    place: Affine,
    size: (f64, f64),
    frame: Option<Rect>,
    png: &'a [u8],
}

fn piece(s: &Shape) -> Option<Piece<'_>> {
    // Nothing but the picture: no outline, transparency, shadow and the like.
    let bare = |s: &Shape| Shape { id: 0, geometry: Geometry::Group(vec![]), transform: Affine::IDENTITY, fill: Fill::None, stroke: None, together: false, ..s.clone() };
    let plain = |s: &Shape| s.stroke.is_none() && bare(s) == bare(&Shape::new(Geometry::Group(vec![]), Affine::IDENTITY));
    let (s, frame) = match &s.geometry {
        Geometry::Clip { frame, contents } if contents.len() == 1 && s.transform == Affine::IDENTITY && plain(s) => match &frame.geometry {
            Geometry::Path(p) if frame.transform == Affine::IDENTITY => (&contents[0], Some(as_rect(p)?)),
            _ => return None,
        },
        _ => (s, None),
    };
    let Geometry::Image { w, h, png } = &s.geometry else { return None };
    let px = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?) as f64).filter(|n| *n > 0.0);
    let size = (px(16)?, px(20)?);
    let place = s.transform * Affine::scale_non_uniform(w / size.0, h / size.1);
    let [a, b, c, d, ..] = place.as_coeffs();
    // A frame only cuts whole rows and columns off a picture that lies straight.
    let straight = b.abs() + c.abs() < 1e-6 * (a.abs() + d.abs()) || a.abs() + d.abs() < 1e-6 * (b.abs() + c.abs());
    (place.determinant().abs() > 1e-12 && (straight || frame.is_none()) && plain(s)).then_some(Piece { place, size, frame, png })
}

/// `a` without what it shares with `b`.
fn without(a: Rect, b: Rect) -> impl Iterator<Item = Rect> {
    let m = a.intersect(b);
    let parts = if m.width() <= 0.0 || m.height() <= 0.0 {
        [a, Rect::ZERO, Rect::ZERO, Rect::ZERO]
    } else {
        [Rect::new(a.x0, a.y0, a.x1, m.y0), Rect::new(a.x0, m.y1, a.x1, a.y1), Rect::new(a.x0, m.y0, m.x0, m.y1), Rect::new(m.x1, m.y0, a.x1, m.y1)]
    };
    parts.into_iter().filter(|r| r.width() > 0.0 && r.height() > 0.0)
}

/// The picture the first of `shapes` are pieces of, and how many they are. `left` is how much looking is still allowed.
fn joined(shapes: &[Shape], left: &mut usize) -> Option<(usize, Shape)> {
    let first = piece(shapes.first()?)?;
    let back = first.place.inverse();
    // What is seen of each piece and where it lies, in pixels of the first; whether it lies over another.
    let mut cells: Vec<(Piece, Rect, (f64, f64), bool)> = vec![];
    let (mut all, mut area, mut best) = (Rect::ZERO, 0.0, (1, Rect::ZERO));
    for p in shapes.iter().map_while(piece) {
        let ([a, b, c, d, x, y], (w, h)) = ((back * p.place).as_coeffs(), p.size);
        let off = |v: f64| (v - v.round()).abs();
        if (a - 1.0).abs() * w + c.abs() * h + off(x) > 0.4 || (d - 1.0).abs() * h + b.abs() * w + off(y) > 0.4 {
            break;
        }
        let whole = Rect::from_origin_size((x.round(), y.round()), p.size);
        let seen = p.frame.map_or(whole, |f| {
            let f = back.transform_rect_bbox(f);
            Rect::new(f.x0.round(), f.y0.round(), f.x1.round(), f.y1.round()).intersect(whole)
        });
        // A frame that takes more than an edge off was put there on purpose.
        let touch = all.inflate(1.0, 1.0).intersect(seen);
        if whole.width() - seen.width() > 8.0 || whole.height() - seen.height() > 8.0 || !cells.is_empty() && (touch.width() <= 0.0 || touch.height() <= 0.0) || *left < cells.len() {
            break;
        }
        *left -= cells.len();
        let fresh: f64 = cells.iter().fold(vec![seen], |rest, c| rest.into_iter().flat_map(|r| without(r, c.1)).collect()).iter().map(|r| r.area()).sum();
        // Pieces share an edge at most.
        if fresh + 8.0 * (seen.width() + seen.height()) < seen.area() {
            break;
        }
        (area, all) = (area + fresh, if cells.is_empty() { seen } else { all.union(seen) });
        cells.push((p, seen, (whole.x0, whole.y0), fresh < seen.area()));
        if area == all.area() {
            best = (cells.len(), all);
        }
    }
    let (n, all) = best;
    let (w, h) = (all.width() as usize, all.height() as usize);
    if n < 2 || w.max(h) > 65_500 {
        return None;
    }
    let mut px = vec![[0u8; 4]; w * h];
    for (p, seen, at, over) in &cells[..n] {
        let b = curvexa_trace::Bitmap::decode(p.png).ok().filter(|b| (b.w as f64, b.h as f64) == p.size)?;
        let from = b.rgba.as_chunks::<4>().0;
        if *over && from.iter().any(|p| p[3] < 255) {
            return None;
        }
        let (left, wide) = ((seen.x0 - at.0) as usize, seen.width() as usize);
        for y in 0..seen.height() as usize {
            let (i, o) = ((y + (seen.y0 - at.1) as usize) * b.w as usize + left, (y + (seen.y0 - all.y0) as usize) * w + (seen.x0 - all.x0) as usize);
            px[o..o + wide].copy_from_slice(&from[i..i + wide]);
        }
    }
    // Pictures of their own that only stand side by side differ more there than within themselves.
    let (mut across, mut beside, mut count) = (0, 0, 0);
    let differ = |a: usize, b: usize| (0..4).map(|k| px[a][k].abs_diff(px[b][k]) as u64).sum::<u64>();
    for c in &cells[..n] {
        let r = c.1 - all.origin().to_vec2();
        let (x0, y0, x1, y1) = (r.x0 as usize, r.y0 as usize, r.x1 as usize, r.y1 as usize);
        let edges = [(x0, w, 1, y0..y1, w), (y0, h, w, x0..x1, 1)];
        for (at, end, step, along, next) in edges {
            if at >= 2 && at + 1 < end {
                for i in along.map(|i| i * next + at * step) {
                    across += 2 * differ(i - step, i);
                    beside += differ(i - 2 * step, i - step) + differ(i, i + step);
                    count += 1;
                }
            }
        }
    }
    if across > 3 * beside + 48 * count {
        return None;
    }
    let place = first.place * Affine::translate(all.origin().to_vec2()) * Affine::scale_non_uniform(all.width(), all.height());
    let mut whole = picture(w as u32, h as u32, px.as_flattened(), place)?;
    whole.together = shapes[0].together;
    Some((n, whole))
}

/// Pictures cut into strips or tiles by the program that wrote the file become one again: the page
/// shines through where pieces meet, and nobody wants to move them one by one.
pub fn join_pictures(shapes: &mut Vec<Shape>) {
    let mut left = 20_000_000;
    let mut old = std::mem::take(shapes).into_iter();
    while !old.as_slice().is_empty() {
        if let Some((n, s)) = joined(old.as_slice(), &mut left) {
            shapes.push(s);
            old.nth(n - 1);
        } else if let Some(mut s) = old.next() {
            if let Geometry::Clip { contents, .. } | Geometry::Group(contents) = &mut s.geometry {
                join_pictures(contents);
            }
            shapes.push(s);
        }
    }
}

/// Where `shapes` can leave marks on the page.
fn extent(shapes: &[Shape]) -> Option<Rect> {
    shapes
        .iter()
        .flat_map(|s| s.leaves())
        .map(|l| {
            let w = l.stroke.as_ref().map_or(0.0, |st| st.width / 2.0 * if st.join == curvexa_core::Join::Miter { st.miter_ratio().min(4.0) } else { 1.0 });
            l.bbox().inflate(w, w)
        })
        .reduce(|a, b| a.union(b))
}

pub(crate) fn covers(a: Rect, b: Rect) -> bool {
    let a = a.inflate(0.01, 0.01);
    a.x0 <= b.x0 && a.y0 <= b.y0 && a.x1 >= b.x1 && a.y1 >= b.y1
}

/// `path` when it is an upright rectangle.
pub(crate) fn as_rect(path: &BezPath) -> Option<Rect> {
    let b = path.bounding_box();
    let corner = |p: Point| ((p.x - b.x0).abs() < 1e-3 || (p.x - b.x1).abs() < 1e-3) && ((p.y - b.y0).abs() < 1e-3 || (p.y - b.y1).abs() < 1e-3);
    let straight = path.elements().iter().all(|e| match e {
        kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => corner(*p),
        kurbo::PathEl::ClosePath => true,
        _ => false,
    });
    (straight && (path.area().abs() - b.area()).abs() < 1e-3 * b.area().max(1.0)).then_some(b)
}

/// `contents` seen only inside `frame`: a PowerClip, or just the contents when nothing is cut off.
pub fn clip(frame: &BezPath, even_odd: bool, contents: Vec<Shape>) -> Vec<Shape> {
    let Some(seen) = extent(&contents) else { return vec![] };
    let frame = force_closed(frame);
    if as_rect(&frame).is_some_and(|r| covers(r, seen)) || matches!(contents.as_slice(), [s] if s.stroke.is_none() && s.transform == Affine::IDENTITY && matches!(&s.geometry, Geometry::Path(p) if *p == frame)) {
        return contents;
    }
    let mut f = Shape::new(Geometry::Path(frame), Affine::IDENTITY);
    (f.stroke, f.even_odd) = (None, even_odd);
    let mut s = Shape::new(Geometry::Clip { frame: Box::new(f), contents }, Affine::IDENTITY);
    s.stroke = None;
    vec![s]
}

/// One object of `contents`, in page space.
pub fn group(mut contents: Vec<Shape>) -> Option<Shape> {
    match contents.len() {
        0 => None,
        1 => contents.pop(),
        _ => {
            let mut g = Shape::new(Geometry::Group(contents), Affine::IDENTITY);
            g.stroke = None;
            Some(g)
        }
    }
}

/// What a soft mask draws.
pub struct Mask {
    pub shapes: Vec<Shape>,
    /// The gradient, when that is all there is, and where it is painted.
    pub grad: Option<(Rect, Grad)>,
    /// The mask is how light it is (else how opaque).
    pub luminance: bool,
    /// How light the page behind a light mask is.
    pub backdrop: f64,
    /// What each lightness 0..=255 becomes, where that is changed.
    pub curve: Option<Vec<u8>>,
}

/// `contents` seen through `mask`.
pub fn mask(contents: Vec<Shape>, mask: &Mask) -> Vec<Shape> {
    let Some(mut s) = group(contents) else { return vec![] };
    if s.mask.is_some() || (s.fade.is_some() && mask.grad.is_some()) {
        s = Shape { stroke: None, ..Shape::new(Geometry::Group(vec![s]), Affine::IDENTITY) };
    }
    s.together = true;
    // As the mask is laid over: the object's own outline, on the page.
    let b = s.transform.transform_rect_bbox(s.geometry.to_local_path().bounding_box());
    if let (Some((area, g)), None) = (&mask.grad, &mask.curve) {
        if covers(area.inflate(1.0, 1.0), b) {
            let level = |c: Rgba| if mask.luminance { luma(c) * c[3] + mask.backdrop * (1.0 - c[3]) } else { c[3] };
            let g = Grad { stops: g.stops.iter().map(|&(p, c)| (p, [0.0, 0.0, 0.0, level(c)])).collect(), ..g.clone() };
            if let Some((f, alpha)) = g.fountain(b) {
                see_through(&mut s, &f, &alpha);
                return vec![s];
            }
        }
    }
    let k = (1600.0 / b.width().max(b.height())).min(2.0);
    let (w, h) = ((b.width() * k).ceil().max(1.0) as u32, (b.height() * k).ceil().max(1.0) as u32);
    let Some(mut pm) = tiny_skia::Pixmap::new(w, h).filter(|_| b.width() > 0.0 && b.height() > 0.0) else { return vec![s] };
    if mask.luminance {
        let v = (mask.backdrop * 255.0).round() as u8;
        pm.fill(tiny_skia::Color::from_rgba8(v, v, v, 255));
    }
    curvexa_render::draw_page(&mut pm, &page(&mask.shapes, b), Affine::scale_non_uniform(w as f64 / b.width(), h as f64 / b.height()) * Affine::translate(-b.origin().to_vec2()));
    let levels: Vec<u8> = pm.pixels().iter().map(|p| if mask.luminance { (luma([p.red() as f64, p.green() as f64, p.blue() as f64, 0.0])).round() as u8 } else { p.alpha() }).collect();
    let levels: Vec<u8> = levels.iter().map(|&v| mask.curve.as_ref().map_or(v, |c| c[v as usize])).collect();
    let first = levels[0];
    if levels.iter().all(|&v| v == first) {
        s.opacity *= first as f64 / 255.0;
        return if first == 0 { vec![] } else { vec![s] };
    }
    let rgba: Vec<u8> = levels.iter().flat_map(|&v| [v, v, v, 255]).collect();
    let Some(png) = crate::psd::png(w, h, &rgba) else { return vec![s] };
    // Tiles are laid from the object's own origin: a group whose origin is the box's corner.
    let at = b.origin().to_vec2();
    s.transform = Affine::translate(-at) * s.transform;
    s = Shape { stroke: None, together: true, ..Shape::new(Geometry::Group(vec![s]), Affine::translate(at)) };
    s.mask = Some(Box::new(Fill::Pattern(Box::new(Pattern::new(Tile::Bitmap { png: png.into() }, b.width(), b.height())))));
    vec![s]
}

fn page(shapes: &[Shape], b: Rect) -> Page {
    let mut layer = Layer::new("Layer 1");
    layer.shapes = shapes.to_vec();
    Page { width: b.x1.max(1.0), height: b.y1.max(1.0), layers: vec![layer], guides: vec![], name: String::new() }
}

/// `path` filled with copies of `tile` (drawn in tile space) every `step`; `place` is tile
/// space to the page. None when there would be too many.
pub fn tiled(path: &BezPath, even_odd: bool, tile: &[Shape], cell: Rect, step: (f64, f64), place: Affine) -> Option<Vec<Shape>> {
    const MOST: f64 = 4000.0;
    let (dx, dy) = (step.0.abs(), step.1.abs());
    if place.determinant().abs() < 1e-12 || dx < 1e-9 || dy < 1e-9 {
        return None;
    }
    let area = place.inverse().transform_rect_bbox(path.bounding_box());
    let span = |lo: f64, hi: f64, c0: f64, c1: f64, d: f64| (((lo - c1) / d).floor() + 1.0, ((hi - c0) / d).ceil() - 1.0);
    let (x0, x1) = span(area.x0, area.x1, cell.x0, cell.x1, dx);
    let (y0, y1) = span(area.y0, area.y1, cell.y0, cell.y1, dy);
    let count = (x1 - x0 + 1.0).max(0.0) * (y1 - y0 + 1.0).max(0.0);
    let pieces: usize = tile.iter().map(|s| s.leaves().len()).sum();
    if !(count * pieces as f64 <= MOST) {
        return None;
    }
    let mut out = vec![];
    for j in 0..=(y1 - y0) as i64 {
        for i in 0..=(x1 - x0) as i64 {
            let at = place * Affine::translate(((x0 + i as f64) * dx, (y0 + j as f64) * dy));
            out.extend(tile.iter().map(|s| resized(s, at)));
        }
    }
    Some(clip(path, even_odd, group(out).into_iter().collect()))
}

/// `s` moved by `m`, its line widths with it.
fn resized(s: &Shape, m: Affine) -> Shape {
    fn widths(s: &mut Shape, k: f64) {
        if let Some(st) = &mut s.stroke {
            st.width *= k;
        }
        match &mut s.geometry {
            Geometry::Group(v) => v.iter_mut().for_each(|c| widths(c, k)),
            Geometry::Clip { contents, .. } => contents.iter_mut().for_each(|c| widths(c, k)),
            _ => {}
        }
    }
    let mut s = s.clone();
    s.transform = m * s.transform;
    widths(&mut s, m.determinant().abs().sqrt());
    s
}

/// Ids for objects and all inside them.
pub fn number(shapes: &mut [Shape], next: &mut u64) {
    for s in shapes {
        s.id = *next;
        *next += 1;
        match &mut s.geometry {
            Geometry::Group(v) => number(v, next),
            Geometry::Clip { frame, contents } => {
                number(std::slice::from_mut(frame), next);
                number(contents, next);
            }
            _ => {}
        }
    }
}

/// A path's fill and outline as Curvexa draws them: open parts are filled too.
pub fn filled_and_stroked(path: BezPath, even_odd: bool, mut fill: Vec<Shape>, stroke: Option<curvexa_core::Stroke>) -> Vec<Shape> {
    let Some(st) = stroke else { return fill };
    // One object when the fill's own outline is the one to draw.
    let closed = curvexa_core::outline::closed_only(&path) == path;
    if let [s] = fill.as_mut_slice() {
        if closed && s.opacity == 1.0 && s.fade.is_none() && s.mask.is_none() && matches!(&s.geometry, Geometry::Path(p) if *p == force_closed(&path)) {
            s.stroke = Some(st);
            return fill;
        }
    }
    let mut line = Shape::new(Geometry::Path(path), Affine::IDENTITY);
    (line.stroke, line.even_odd) = (Some(st), even_odd);
    fill.push(line);
    fill
}

/// The area a line along `path` covers (for lines of many colours).
pub fn line_area(path: BezPath, st: curvexa_core::Stroke) -> BezPath {
    let mut line = Shape::new(Geometry::Path(path), Affine::IDENTITY);
    line.stroke = Some(st);
    curvexa_core::edit::outline_to_object(&line).map(|s| s.to_path()).unwrap_or_default()
}

/// A plain-coloured fill of `path`.
pub fn solid(path: &BezPath, even_odd: bool, c: Color, opacity: f64) -> Shape {
    let mut s = Shape::new(Geometry::Path(force_closed(path)), Affine::IDENTITY);
    (s.fill, s.stroke, s.even_odd, s.opacity) = (Fill::Solid(c), None, even_odd, opacity);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_in_pieces_become_one() {
        // A soft gradient, 90 x 60 pixels, 0.5 pt each, turned a quarter; cut into three tiles that share two columns.
        let colour = |x: u32, y: u32| [(x * 2) as u8, (y * 3) as u8, 90, 255];
        let place = Affine::new([0.0, 0.5, -0.5, 0.0, 200.0, 100.0]);
        let tile = |x: u32, y: u32, w: u32, h: u32, shade: &dyn Fn(u32, u32) -> [u8; 4]| {
            let px: Vec<u8> = (0..h).flat_map(|j| (0..w).map(move |i| (i, j))).flat_map(|(i, j)| shade(x + i, y + j)).collect();
            picture(w, h, &px, place * Affine::translate((x as f64, y as f64)) * Affine::scale_non_uniform(w as f64, h as f64)).unwrap()
        };
        let tiles = || {
            let edge = |x, y| if x == 89 { [255; 4] } else { colour(x, y) };
            // The second one's frame takes off a white edge.
            let frame = place.transform_rect_bbox(Rect::new(48.0, 0.0, 89.0, 60.0)).to_path(0.1);
            let mut v = vec![tile(0, 0, 50, 30, &colour)];
            v.extend(clip(&frame, false, vec![tile(48, 0, 42, 60, &edge)]));
            v.push(tile(0, 30, 49, 30, &colour));
            v.iter_mut().for_each(|s| s.together = true);
            v
        };
        let mut shapes = tiles();
        shapes.push(solid(&Rect::new(0.0, 0.0, 5.0, 5.0).to_path(0.1), false, Color::BLACK, 1.0));
        join_pictures(&mut shapes);
        assert_eq!(shapes.len(), 2);
        let (b, px) = (shapes[0].bbox(), curvexa_trace::Bitmap::of(&shapes[0]).unwrap());
        assert_eq!((px.w, px.h), (89, 60));
        assert!((0..60).all(|y| (0..89).all(|x| px.px(x, y) == colour(x, y))));
        let all = place.transform_rect_bbox(Rect::new(0.0, 0.0, 89.0, 60.0));
        assert!((b.x0 - all.x0).abs() + (b.y0 - all.y0).abs() + (b.x1 - all.x1).abs() + (b.y1 - all.y1).abs() < 1e-6, "{b:?}");
        // One is missing; one is see-through; two photographs side by side; something lies between.
        let mut two = tiles();
        two.pop();
        let mut faint = tiles();
        faint[2].opacity = 0.5;
        let mut photos = vec![tile(0, 0, 45, 60, &|x, y| colour(x, y)), tile(45, 0, 45, 60, &|x, y| [250 - (x - 45) as u8, 255 - y as u8, 200, 255])];
        let mut parted = tiles();
        parted.insert(1, shapes[1].clone());
        for (v, n) in [(&mut two, 2), (&mut faint, 3), (&mut photos, 2), (&mut parted, 4)] {
            join_pictures(v);
            assert_eq!(v.len(), n);
        }
    }

    /// Whatever way a gradient lies, the object made of it has its colours point for point.
    #[test]
    fn gradients_keep_their_place() {
        let path = Rect::new(20.0, 30.0, 120.0, 90.0).to_path(0.1);
        let stops = vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (0.4, [0.0, 1.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])];
        let slant = Affine::new([1.4, 0.3, -0.5, 0.8, 7.0, -4.0]);
        for (place, line) in [
            (slant, Line::Linear(Point::new(30.0, 40.0), Point::new(80.0, 70.0))),
            (Affine::rotate(0.7), Line::Linear(Point::new(200.0, 0.0), Point::new(60.0, 10.0))),
            (Affine::scale(2.0), Line::Radial(Point::new(30.0, 25.0), 5.0, 40.0)),
        ] {
            let g = Grad { place, line, stops: stops.clone(), spread: Spread::Pad };
            let s = g.paint(&path, false).pop().unwrap();
            let b = path.bounding_box();
            for (x, y) in [(25.0, 35.0), (70.0, 60.0), (110.0, 40.0), (45.0, 85.0)] {
                let want = g.colour(place.inverse(), Point::new(x, y));
                let got = match &s.fill {
                    Fill::Fountain(f) => f.color_at(b, Point::new(x, y)),
                    Fill::Linear { start, end, angle } => Fountain::two(Kind::Linear, *start, *end, *angle).color_at(b, Point::new(x, y)),
                    f => panic!("{f:?}"),
                }
                .to_rgb();
                assert!((0..3).all(|i| (want[i] - got[i]).abs() < 0.01), "{line:?} at {x},{y}: {want:?} {got:?}");
            }
        }
        // An oval has no fountain of its own: a picture of it, cut to the shape.
        let oval = Grad { place: Affine::scale_non_uniform(2.0, 1.0), line: Line::Radial(Point::new(35.0, 60.0), 0.0, 30.0), stops, spread: Spread::Pad };
        assert!(matches!(oval.paint(&path, false)[0].geometry, Geometry::Image { .. }));
    }

    #[test]
    fn a_clip_that_cuts_nothing_is_left_out() {
        let dot = solid(&Rect::new(10.0, 10.0, 20.0, 20.0).to_path(0.1), false, Color::BLACK, 1.0);
        assert!(matches!(clip(&Rect::new(0.0, 0.0, 50.0, 50.0).to_path(0.1), false, vec![dot.clone()])[0].geometry, Geometry::Path(_)));
        assert!(matches!(clip(&Rect::new(0.0, 0.0, 15.0, 50.0).to_path(0.1), false, vec![dot])[0].geometry, Geometry::Clip { .. }));
    }
}
