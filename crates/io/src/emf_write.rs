//! Windows metafile export (EMF): the vector format Word, PowerPoint and other Windows programs
//! take, as a file or through the clipboard. Text goes in as curves. What is see-through is mixed
//! with what is beneath it, as in PostScript ([`crate::ps`]), since metafiles are opaque.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::ps::{FLAT_PIXELS, Flat, flatten, laid};
use curvexa_core::{Cap, Color, Document, Fill, Geometry, Join, Shape, Stroke, fountain};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape as _};

/// The device the metafile is measured on (dots per inch), and logical units to a dot: a hundredth of a point.
const DPI: f64 = 600.0;
const FINE: i32 = 12;
const UNIT: f64 = DPI / 72.0 * FINE as f64;
const PAPER: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 };

struct Emf {
    b: Vec<u8>,
    records: u32,
    /// The whole page, in device dots.
    bounds: [i32; 4],
}

impl Emf {
    fn rec(&mut self, kind: u32, words: &[i32]) {
        self.b.extend(kind.to_le_bytes());
        self.b.extend((8 + 4 * words.len() as u32).to_le_bytes());
        words.iter().for_each(|w| self.b.extend(w.to_le_bytes()));
        self.records += 1;
    }

    /// `p` as the current path.
    fn path(&mut self, p: &BezPath) {
        let to = |q: Point| [(q.x * UNIT).round() as i32, (q.y * UNIT).round() as i32];
        self.rec(59, &[]); // BeginPath
        let (mut run, mut curves, mut last) = (vec![], false, Point::ORIGIN);
        for el in p.elements() {
            let (pts, curve) = match *el {
                PathEl::LineTo(q) => (vec![q], false),
                PathEl::QuadTo(a, q) => (vec![last + (a - last) * (2.0 / 3.0), q + (a - q) * (2.0 / 3.0), q], true),
                PathEl::CurveTo(a, b, q) => (vec![a, b, q], true),
                PathEl::MoveTo(_) | PathEl::ClosePath => (vec![], false),
            };
            if pts.is_empty() || curve != curves {
                self.run(&mut run, curves);
                curves = curve;
            }
            run.extend(pts.into_iter().flat_map(to));
            match *el {
                PathEl::MoveTo(q) => self.rec(27, &to(q)),
                PathEl::ClosePath => self.rec(61, &[]),
                _ => {}
            }
            last = el.end_point().unwrap_or(last);
        }
        self.run(&mut run, curves);
        self.rec(60, &[]); // EndPath
    }

    /// Lines or curves on from the current point.
    fn run(&mut self, xy: &mut Vec<i32>, curves: bool) {
        if !xy.is_empty() {
            let mut w = self.bounds.to_vec();
            w.push(xy.len() as i32 / 2);
            w.append(xy);
            self.rec(if curves { 5 } else { 6 }, &w);
        }
    }

    fn clip(&mut self, p: &BezPath, even_odd: bool) {
        self.winding(even_odd);
        self.path(p);
        self.rec(67, &[1]); // SelectClipPath, within the clip so far
    }

    fn winding(&mut self, even_odd: bool) {
        self.rec(19, &[if even_odd { 1 } else { 2 }]);
    }

    fn fill(&mut self, p: &BezPath, even_odd: bool, c: Color) {
        self.winding(even_odd);
        self.rec(39, &[1, 0, rgb(c), 0]);
        self.rec(37, &[1]);
        self.path(p);
        let b = self.bounds;
        self.rec(62, &b);
        self.rec(37, &[0x8000_0005u32 as i32]); // no brush
        self.rec(40, &[1]);
    }

    fn stroke(&mut self, p: &BezPath, st: &Stroke) {
        let dash = st.dash_lengths();
        // Cut into its dashes here: players differ in how they dash. (kurbo ends a closed line's
        // last dash with a stray "close".)
        let p = if dash.is_empty() { p.clone() } else { kurbo::dash(p.iter(), st.dash_offset(), &dash).filter(|e| *e != PathEl::ClosePath).collect() };
        let cap = match st.cap {
            Cap::Round => 0,
            Cap::Square => 0x100,
            Cap::Butt => 0x200,
        };
        let join = match st.join {
            Join::Round => 0,
            Join::Bevel => 0x1000,
            Join::Miter => 0x2000,
        };
        // (Windows leaves out the whole line where the record lacks its last, unused number.)
        self.rec(95, &[1, 56, 0, 56, 0, 0x1_0000 | cap | join, ((st.width * UNIT).round() as i32).max(1), 0, rgb(st.color), 0, 0, 0]);
        self.rec(37, &[1]);
        if st.join == Join::Miter {
            self.rec(58, &[st.miter_ratio().round() as i32]);
        }
        self.path(&p);
        let b = self.bounds;
        self.rec(64, &b);
        self.rec(37, &[0x8000_0008u32 as i32]); // no pen
        self.rec(40, &[1]);
    }

    /// Opaque rows of RGB, top row first, over `to` (points).
    fn picture(&mut self, to: Rect, w: u32, h: u32, rgb: &[u8]) {
        let bits = dib(w, h, rgb);
        let head = 40 + 4 * u32::from_le_bytes([bits[32], bits[33], bits[34], bits[35]]);
        let body = bits.len() as u32 - head;
        let dot = |v: f64| (v * UNIT).round() as i32;
        let (x, y) = (dot(to.x0), dot(to.y0));
        self.b.extend(81u32.to_le_bytes()); // StretchDIBits
        self.b.extend((80 + head + body).to_le_bytes());
        for v in self.bounds.into_iter().chain([x, y, 0, 0, w as i32, h as i32, 80, head as i32, 80 + head as i32, body as i32, 0, 0x00CC_0020, dot(to.x1) - x, dot(to.y1) - y]) {
            self.b.extend(v.to_le_bytes());
        }
        self.b.extend(bits);
        self.records += 1;
    }

    /// A fountain fill as steps of plain colour, each laid over the one before so that no seams
    /// show. `line`: from the first colour to the last; or the centre and the rim (`round`).
    fn steps(&mut self, area: &BezPath, even_odd: bool, stops: &[(f64, Color)], line: (Point, Point), round: bool) {
        let [first, .., last] = stops else { return };
        let at = |t: f64| {
            let i = stops.windows(2).position(|w| t < w[1].0).unwrap_or(stops.len() - 2);
            let ((a, c), (b, d)) = (stops[i], stops[i + 1]);
            let k = if b > a { ((t - a) / (b - a)).clamp(0.0, 1.0) } else { 1.0 };
            let (c, d) = (c.to_rgb(), d.to_rgb());
            Color::Rgb { r: c[0] + (d[0] - c[0]) * k, g: c[1] + (d[1] - c[1]) * k, b: c[2] + (d[2] - c[2]) * k }
        };
        let change: f64 = stops.windows(2).map(|w| w[0].1.to_rgb().iter().zip(w[1].1.to_rgb()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)).sum();
        let n = (change * 255.0).ceil().clamp(1.0, 256.0);
        self.fill(area, even_odd, if round { last.1 } else { first.1 });
        self.rec(33, &[]);
        self.clip(area, even_odd);
        let (a, along) = (line.0, line.1 - line.0);
        // Far enough to reach across the area whatever the direction.
        let b = area.bounding_box();
        let far = b.width() + b.height() + (b.center() - a).hypot() + along.hypot();
        let dir = along / along.hypot().max(1e-9);
        let side = dir.turn_90() * far;
        for i in 0..n as usize {
            let (t, c) = (i as f64 / n, at((i as f64 + 0.5) / n));
            let p = if round {
                // From the rim inwards.
                let t = 1.0 - t;
                self.fill(&kurbo::Circle::new(a, along.hypot() * t).to_path(0.01), false, at(t - 0.5 / n));
                continue;
            } else {
                let (from, to) = (a + along * t, a + dir * 2.0 * far);
                [from - side, from + side, to + side, to - side]
            };
            self.fill(&BezPath::from_vec(vec![PathEl::MoveTo(p[0]), PathEl::LineTo(p[1]), PathEl::LineTo(p[2]), PathEl::LineTo(p[3]), PathEl::ClosePath]), false, c);
        }
        self.rec(34, &[-1]);
    }
}

/// Rows of RGB, top row first, as a Windows bitmap without its file header: 8 bits a pixel where all is grey.
pub fn dib(w: u32, h: u32, rgb: &[u8]) -> Vec<u8> {
    let grey = rgb.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]);
    let (colours, bits) = if grey { (256u32, 8u32) } else { (0, 24) };
    let pitch = (w * bits / 8).next_multiple_of(4) as usize;
    let mut out = Vec::with_capacity(40 + 4 * colours as usize + pitch * h as usize);
    [40, w, h, 1 | bits << 16, 0, (pitch * h as usize) as u32, 0, 0, colours, 0].iter().for_each(|v| out.extend(v.to_le_bytes()));
    (0..colours).for_each(|g| out.extend((g * 0x1_0101).to_le_bytes()));
    for row in rgb.chunks_exact(w as usize * 3).rev() {
        let from = out.len();
        if grey {
            out.extend(row.iter().step_by(3));
        } else {
            out.extend(row.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0]]));
        }
        out.resize(from + pitch, 0);
    }
    out
}

fn rgb(c: Color) -> i32 {
    let [r, g, b] = c.to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    r | g << 8 | b << 16
}

/// One page as an EMF file; see-through parts, and pictures that are turned, become pictures of `dpi`.
pub fn to_emf(doc: &Document, page: usize, dpi: f64) -> Result<Vec<u8>, String> {
    let page = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let whole = Rect::new(0.0, 0.0, page.width, page.height);
    let dots = |v: f64| (v * DPI / 72.0).ceil() as i32;
    let mut e = Emf { b: vec![0; 108], records: 1, bounds: [0, 0, dots(page.width) - 1, dots(page.height) - 1] };
    e.rec(17, &[8]); // its own units
    e.rec(10, &[0, 0]);
    e.rec(9, &[FINE * 1000, FINE * 1000]);
    e.rec(12, &[0, 0]);
    e.rec(11, &[1000, 1000]);
    e.rec(21, &[4]); // pictures are averaged when made smaller
    e.rec(37, &[0x8000_0005u32 as i32]);
    e.rec(37, &[0x8000_0008u32 as i32]);
    let drawn: Vec<Shape> = page.drawn().into_iter().map(|d| d.1).collect();
    for (i, flat) in flatten(&drawn, whole).into_iter().enumerate() {
        let (s, under) = match flat {
            Flat::Gone => continue,
            Flat::Whole(s) => (s, PAPER),
            Flat::Mixed(s, under) => (s, under),
            Flat::Picture(area, clip) => {
                part(&mut e, &drawn[..=i], area, &clip, dpi);
                continue;
            }
        };
        e.rec(33, &[]); // SaveDC
        for (clip, eo) in &s.clip {
            e.clip(clip, *eo);
        }
        let shape_path = s.to_path();
        let area = curvexa_core::outline::closed_only(&shape_path);
        let b = shape_path.bounding_box();
        if let Geometry::Image { w, h, png } = &s.geometry {
            let place = s.transform * Affine::new([*w, 0.0, 0.0, *h, 0.0, 0.0]);
            let [xx, yx, xy, yy, x, y] = place.as_coeffs();
            if let Some(pm) = tiny_skia::Pixmap::decode_png(png).ok().filter(|_| (yx.abs() + xy.abs()) < 1e-3 * (xx.abs() + yy.abs())) {
                let (pw, ph) = (pm.width() as usize, pm.height() as usize);
                let mut data = laid(&pm, s.opacity, under);
                if xx < 0.0 {
                    data.chunks_exact_mut(pw * 3).for_each(|r| {
                        r.reverse();
                        r.chunks_exact_mut(3).for_each(|p| p.reverse());
                    });
                }
                if yy < 0.0 {
                    data = data.chunks_exact(pw * 3).rev().flatten().copied().collect();
                }
                e.picture(Rect::new(x, y, x + xx, y + yy).abs(), pw as u32, ph as u32, &data);
            } else {
                // Turned: drawn straight, and cut out along its edge.
                let fine = crate::png_size(png).map_or(dpi, |p| p.0 as f64 / xx.hypot(yx) * 72.0).max(dpi.min(300.0));
                let edge = place * Rect::new(0.0, 0.0, 1.0, 1.0).to_path(0.1);
                part(&mut e, &drawn[..=i], edge.bounding_box().intersect(whole), &[(edge, false)], fine);
            }
            e.rec(34, &[-1]);
            continue;
        }
        match &s.fill {
            Fill::None => {}
            Fill::Solid(c) => e.fill(&area, s.even_odd, *c),
            Fill::Linear { start, end, angle } => e.steps(&area, s.even_odd, &[(0.0, *start), (1.0, *end)], curvexa_core::gradient_line(b, *angle), false),
            Fill::Fountain(f) => {
                let stops: Vec<(f64, Color)> = f.render_stops().iter().map(|st| (st.pos, st.color)).collect();
                let round = f.kind == fountain::Kind::Radial;
                let line = if round { (f.centre(b), f.centre(b) + kurbo::Vec2::new(f.radius(b), 0.0)) } else { f.line(b) };
                e.steps(&area, s.even_odd, &stops, line, round);
            }
            // Patterns, textures and meshes arrive as images and paths (Shape::leaves).
            Fill::Pattern(p) => e.fill(&area, s.even_odd, p.average()),
            Fill::Texture(t) => e.fill(&area, s.even_odd, t.average()),
            Fill::Mesh(m) => e.fill(&area, s.even_odd, m.average()),
        }
        if let Some(st) = &s.stroke {
            let (line, heads) = curvexa_core::outline::arrows(&shape_path, st);
            e.stroke(&line, st);
            for h in &heads {
                e.fill(h, false, st.color);
            }
        }
        e.rec(34, &[-1]);
    }
    e.rec(14, &[0, 16, 20]);
    let mm = |v: f64| (v * 2540.0 / 72.0).round() as i32;
    let size = e.b.len() as u32;
    let mut head: Vec<u8> = vec![];
    for v in [1, 108].into_iter().chain(e.bounds).chain([0, 0, mm(page.width), mm(page.height), 0x464D_4520, 0x1_0000, size as i32, e.records as i32, 2, 0, 0, 0, 6000, 6000, 254, 254, 0, 0, 0, 254_000, 254_000]) {
        head.extend(v.to_le_bytes());
    }
    e.b[..108].copy_from_slice(&head);
    if e.b.len() > i32::MAX as usize { Err("the pictures in it are too large for an EMF file; choose fewer dots per inch for them".into()) } else { Ok(e.b) }
}

/// The part `area` of the page as a picture, cut out along `clip`.
fn part(e: &mut Emf, drawn: &[Shape], area: Rect, clip: &[(BezPath, bool)], dpi: f64) {
    if area.width() <= 0.0 || area.height() <= 0.0 {
        return;
    }
    let dpi = dpi.min(72.0 * (FLAT_PIXELS / area.area()).sqrt());
    let near = drawn.iter().filter(|s| curvexa_render::marked(s).overlaps(area));
    let Some(pm) = curvexa_render::render_part(near, area, dpi) else { return };
    e.rec(33, &[]);
    for (p, eo) in clip {
        e.clip(p, *eo);
    }
    let px = 72.0 / dpi;
    e.picture(Rect::new(area.x0, area.y0, area.x0 + pm.width() as f64 * px, area.y0 + pm.height() as f64 * px), pm.width(), pm.height(), &laid(&pm, 1.0, PAPER));
    e.rec(34, &[-1]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with everything a metafile can hold reads back looking the same.
    #[test]
    fn reads_back_as_it_was() {
        let mut d = Document::new(216.0, 108.0);
        let square = |x: f64, y: f64, w: f64, fill: Fill| {
            let mut s = Shape::new(Geometry::Rect { w, h: 30.0, radius: 0.0 }, Affine::translate((x, y)));
            (s.fill, s.stroke) = (fill, None);
            s
        };
        let (red, blue) = (Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 });
        let mut clear = square(50.0, 15.0, 30.0, Fill::Solid(red));
        clear.opacity = 0.5;
        let mut line = square(10.0, 60.0, 30.0, Fill::None);
        line.stroke = Some(Stroke { dash: vec![2.0, 1.0], ..Stroke::solid(blue, 3.0) });
        let picture = |t: Affine| {
            let mut pm = tiny_skia::Pixmap::new(2, 1).unwrap();
            pm.pixels_mut()[0] = tiny_skia::PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
            pm.pixels_mut()[1] = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
            let mut s = Shape::new(Geometry::Image { w: 40.0, h: 20.0, png: pm.encode_png().unwrap().into() }, t);
            s.stroke = None;
            s
        };
        d.pages[0].layers[0].shapes = vec![
            square(10.0, 10.0, 60.0, Fill::Solid(blue)),
            clear,
            square(100.0, 10.0, 80.0, Fill::Linear { start: red, end: blue, angle: 0.0 }),
            line,
            picture(Affine::translate((60.0, 60.0))),
            picture(Affine::translate((150.0, 60.0)) * Affine::FLIP_X),
            picture(Affine::translate((170.0, 60.0)) * Affine::rotate(0.5)),
        ];
        let b = to_emf(&d, 0, 300.0).unwrap();
        assert_eq!(u32::from_le_bytes(b[48..52].try_into().unwrap()) as usize, b.len());
        assert!(b.windows(8).any(|w| w == [95, 0, 0, 0, 56, 0, 0, 0]), "a pen Windows draws with");
        let (back, report) = crate::emf::import(&b).unwrap();
        assert!(report.skipped.is_empty(), "{report:?}");
        let p = &back.pages[0];
        assert!((p.width - 216.0).abs() < 0.1 && (p.height - 108.0).abs() < 0.1, "{} {}", p.width, p.height);
        let (x, y) = (curvexa_render::render_page(&d, 0, 72.0).unwrap(), curvexa_render::render_page(&back, 0, 72.0).unwrap());
        let off = |i: u32, j: u32| {
            let (a, b) = (x.pixel(i, j).unwrap(), y.pixel(i, j).unwrap());
            (a.red().abs_diff(b.red()) as f64 + a.green().abs_diff(b.green()) as f64 + a.blue().abs_diff(b.blue()) as f64) / 3.0
        };
        let off = (0..108).flat_map(|j| (0..216).map(move |i| (i, j))).map(|(i, j)| off(i, j)).sum::<f64>() / (216.0 * 108.0);
        assert!(off < 1.0, "{off}");
    }
}
