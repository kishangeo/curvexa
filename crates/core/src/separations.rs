//! Colour separations: each printing plate (cyan, magenta, yellow, black and
//! every spot ink in use) as a page of greys showing where that ink goes and
//! how much; overprinting objects leave the plates they carry no ink on.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::cms::Cms;
use crate::{Color, Document, Fill, Geometry, Page, Shape, map_shape_colors};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Plate {
    Cyan,
    Magenta,
    Yellow,
    Black,
    /// A spot ink, by id.
    Spot(u32),
}

impl Plate {
    pub fn name(self, doc: &Document) -> String {
        match self {
            Plate::Cyan => "Cyan".into(),
            Plate::Magenta => "Magenta".into(),
            Plate::Yellow => "Yellow".into(),
            Plate::Black => "Black".into(),
            Plate::Spot(i) => doc.ink(i).map_or(format!("Spot {i}"), |x| x.name.clone()),
        }
    }

    /// How the ink looks (for the overprint preview): process inks as themselves.
    pub fn ink_cmyk(self, doc: &Document) -> [f64; 4] {
        match self {
            Plate::Cyan => [1.0, 0.0, 0.0, 0.0],
            Plate::Magenta => [0.0, 1.0, 0.0, 0.0],
            Plate::Yellow => [0.0, 0.0, 1.0, 0.0],
            Plate::Black => [0.0, 0.0, 0.0, 1.0],
            Plate::Spot(i) => doc.ink(i).map_or([0.0, 0.0, 0.0, 1.0], |x| x.cmyk),
        }
    }
}

/// The plates a document prints on: the four process inks, then the spot inks it uses.
pub fn plates(doc: &Document) -> Vec<Plate> {
    let used = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let _ = crate::map_colors(&mut doc.clone(), |c| {
        if let Color::Spot { ink, .. } = c {
            used.borrow_mut().insert(ink);
        }
        None
    });
    let used = used.into_inner();
    [Plate::Cyan, Plate::Magenta, Plate::Yellow, Plate::Black].into_iter().chain(used.into_iter().map(Plate::Spot)).collect()
}

/// The CMYK of an RGB colour: through the press profile when given, else the plain formula.
fn rgb_cmyk(r: f64, g: f64, b: f64, cms: Option<&Cms>) -> [f64; 4] {
    match cms {
        Some(c) => c.rgb_to_cmyk([r, g, b]),
        None => {
            let k = 1.0 - r.max(g).max(b);
            let d = (1.0 - k).max(1e-9);
            [(1.0 - r - k) / d, (1.0 - g - k) / d, (1.0 - b - k) / d, k]
        }
    }
}

/// How much of `plate`'s ink colour `c` puts down (0..1).
pub fn amount(c: Color, plate: Plate, cms: Option<&Cms>) -> f64 {
    let cmyk = match (c, plate) {
        (Color::Spot { ink, tint, .. }, Plate::Spot(p)) => return if ink == p { tint } else { 0.0 },
        (Color::Spot { .. }, _) => return 0.0, // a spot ink prints on its own plate only
        (_, Plate::Spot(_)) => return 0.0,
        (Color::Cmyk { c, m, y, k }, _) => [c, m, y, k],
        (Color::Rgb { r, g, b }, _) => rgb_cmyk(r, g, b, cms),
    };
    let i = match plate {
        Plate::Cyan => 0,
        Plate::Magenta => 1,
        Plate::Yellow => 2,
        _ => 3,
    };
    cmyk[i].clamp(0.0, 1.0)
}

/// Grey for an ink amount: full ink black, none white (as film shows a plate).
fn grey(v: f64) -> Color {
    let g = 1.0 - v.clamp(0.0, 1.0);
    Color::Rgb { r: g, g, b: g }
}

/// A bitmap's plate: each pixel's ink amount as grey, alpha kept.
fn image_plate(png: &[u8], amount: &dyn Fn(Color) -> f64) -> Option<Arc<[u8]>> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(png));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let ch = info.color_type.samples();
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for px in buf[..info.buffer_size()].chunks(ch) {
        let (rgb, a) = match ch {
            1 => ([px[0]; 3], 255),
            2 => ([px[0]; 3], px[1]),
            3 => ([px[0], px[1], px[2]], 255),
            _ => ([px[0], px[1], px[2]], px[3]),
        };
        let c = Color::Rgb { r: rgb[0] as f64 / 255.0, g: rgb[1] as f64 / 255.0, b: rgb[2] as f64 / 255.0 };
        let g = ((1.0 - amount(c)) * 255.0).round() as u8;
        out.extend([g, g, g, a]);
    }
    let mut bytes = vec![];
    let mut enc = png::Encoder::new(&mut bytes, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header().ok()?.write_image_data(&out).ok()?;
    Some(bytes.into())
}

/// `shape` as it prints on the plate that takes `amount` of a colour.
fn shape_plate(s: &Shape, amount: &dyn Fn(Color) -> f64) -> Shape {
    let mut p = map_shape_colors(s, |c| Some(grey(amount(c))));
    // A transparency pattern is no ink: how light it is says how much shows.
    (p.mask, p.mask_pieces) = (s.mask.clone(), s.mask_pieces.clone());
    // Overprinting fills and outlines leave a plate they put no ink on (no knock-out).
    if s.overprint_fill && matches!(&s.fill, Fill::Solid(c) if amount(*c) < 1e-6) {
        p.fill = Fill::None;
    }
    if s.overprint_line && s.stroke.as_ref().is_some_and(|st| amount(st.color) < 1e-6) {
        p.stroke = None;
    }
    // From the shape itself: what is inside a group is not to be converted twice.
    match &s.geometry {
        Geometry::Image { w, h, png } => p.geometry = Geometry::Image { w: *w, h: *h, png: image_plate(png, amount).unwrap_or_else(|| png.clone()) },
        Geometry::Group(kids) => p.geometry = Geometry::Group(kids.iter().map(|k| shape_plate(k, amount)).collect()),
        _ => {}
    }
    p
}

/// A drawn piece as it prints on process plate `i` (cyan, magenta, yellow, black), spot inks
/// as their process mixes.
pub fn process_plate(s: &Shape, i: usize) -> Shape {
    shape_plate(s, &|c| amount(c.process(), [Plate::Cyan, Plate::Magenta, Plate::Yellow, Plate::Black][i], None))
}

/// `page` as it prints on process plate `i`, spot inks as their process mixes, in greys.
pub fn process_page(page: &Page, i: usize) -> Page {
    let mut out = page.clone();
    out.layers.iter_mut().flat_map(|l| &mut l.shapes).for_each(|s| *s = process_plate(s, i));
    out
}

/// `page` as it prints on `plate`, in greys.
// Limitation: blend modes and transparency are worked out per plate (as a RIP does for
// knock-out groups), and bitmaps inside effects other than groups keep their colours.
pub fn plate_page(page: &Page, plate: Plate, cms: Option<&Cms>) -> Page {
    let mut out = page.clone();
    for l in &mut out.layers {
        for s in &mut l.shapes {
            *s = shape_plate(s, &|c| amount(c, plate, cms));
        }
    }
    out
}

/// `page` with every colour as the press would print it (soft proof).
pub fn proof_page(page: &Page, cms: &Cms, alarm: Option<Color>) -> Page {
    let mut out = page.clone();
    for l in &mut out.layers {
        for s in &mut l.shapes {
            *s = map_shape_colors(s, |c| Some(cms.proof(c, alarm)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Engine};
    use kurbo::Affine;

    #[test]
    fn plates_and_overprint() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let ink = e.apply(Command::AddInk { name: "Gold".into(), cmyk: [0.0, 0.2, 0.9, 0.1] }).unwrap()[0] as u32;
        let mut cyan = Shape::new(Geometry::Rect { w: 50.0, h: 50.0, radius: 0.0 }, Affine::IDENTITY);
        cyan.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let mut black = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::translate((10.0, 10.0)));
        black.fill = Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        black.overprint_fill = true;
        black.stroke = None;
        let mut gold = black.clone();
        gold.fill = Fill::Solid(e.doc.ink(ink).unwrap().at(0.5));
        gold.overprint_fill = false;
        for s in [cyan, black, gold] {
            e.apply(Command::AddShape { page: 0, layer: 0, shape: s }).unwrap();
        }
        // In a group they print the same.
        let mut grouped = e.doc.pages[0].clone();
        let kids = std::mem::take(&mut grouped.layers[0].shapes);
        grouped.layers[0].shapes = vec![Shape::new(Geometry::Group(kids), Affine::IDENTITY)];
        let Geometry::Group(kids) = &plate_page(&grouped, Plate::Cyan, None).layers[0].shapes[0].geometry else { panic!() };
        assert_eq!(kids[0].fill, Fill::Solid(grey(1.0)));
        let ps = plates(&e.doc);
        assert_eq!(ps, [Plate::Cyan, Plate::Magenta, Plate::Yellow, Plate::Black, Plate::Spot(ink)]);
        let fills = |p: &Page| p.layers[0].shapes.iter().map(|s| s.fill.clone()).collect::<Vec<_>>();
        let c = plate_page(&e.doc.pages[0], Plate::Cyan, None);
        // Cyan plate: the cyan box is solid; the overprinting black leaves it alone; the
        // gold (not overprinting) knocks out white.
        assert_eq!(fills(&c), [Fill::Solid(grey(1.0)), Fill::None, Fill::Solid(grey(0.0))]);
        let k = plate_page(&e.doc.pages[0], Plate::Black, None);
        assert_eq!(fills(&k)[1], Fill::Solid(grey(1.0)));
        let s = plate_page(&e.doc.pages[0], Plate::Spot(ink), None);
        assert_eq!(fills(&s)[2], Fill::Solid(grey(0.5)));
        assert_eq!(amount(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }, Plate::Magenta, None), 1.0);
    }
}
