//! Scale bars. A picture from a microscope knows how long the things in it are ([`Shape::micron`]),
//! and a bar made for it says so of itself, so the two can be held against each other later.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Fill, Geometry, Page, Shape, ShapeId, text};
use kurbo::{Affine, Rect};

/// A length as people write it ("20 µm", "0.5mm", "350 nm"; micrometres if no unit), in micrometres.
pub fn parse(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len()));
    let k = match unit.trim() {
        "Å" => 1e-4,
        "nm" => 1e-3,
        "" | "µm" | "μm" | "um" | "micron" => 1.0,
        "mm" => 1e3,
        "cm" => 1e4,
        "m" => 1e6,
        _ => return None,
    };
    n.parse::<f64>().ok().map(|n| n * k).filter(|v| *v > 0.0 && v.is_finite())
}

/// Micrometres in the unit that suits them: "350 nm", "20 µm", "1.5 mm", "2 cm".
pub fn say(um: f64) -> String {
    let (n, unit) = match um {
        v if v < 0.9999 => (v * 1e3, "nm"),
        v if v < 999.9 => (v, "µm"),
        v if v < 9999.0 => (v / 1e3, "mm"),
        v => (v / 1e4, "cm"),
    };
    // Four figures are as many as microscopes give.
    let places = (3.0 - n.abs().max(1e-9).log10().floor()).clamp(0.0, 9.0) as usize;
    let n = format!("{n:.places$}");
    let n = if n.contains('.') { n.trim_end_matches('0').trim_end_matches('.') } else { &n };
    format!("{n} {unit}")
}

/// The longest of 1, 2, 5, 10, 20, 50... that is not longer than `most`.
pub fn round_length(most: f64) -> f64 {
    let ten = 10f64.powf(most.log10().floor());
    [5.0, 2.0, 1.0].iter().map(|k| k * ten).find(|v| *v <= most * 1.0001).unwrap_or(ten)
}

/// A picture of known scale, or a scale bar, as it lies on the page.
pub struct Marked {
    /// The object on the page that it is, or is in.
    pub top: ShapeId,
    pub bar: bool,
    /// Points on the page for each micrometre, measured across the page.
    pub per_um: f64,
    /// What is seen of it: a picture in a PowerClip only as far as its frame.
    pub area: Rect,
}

/// Points across the page for each micrometre, for an object placed by `t` whose units are `micron` long.
fn per_um(micron: f64, t: Affine) -> Option<f64> {
    let across = t.inverse().as_coeffs();
    Some(1.0 / (across[0].hypot(across[1]) * micron)).filter(|v| v.is_finite() && *v > 0.0)
}

/// The pictures of known scale and the scale bars in an object, groups and PowerClips included.
pub fn marked(top: &Shape) -> Vec<Marked> {
    fn walk(s: &Shape, outer: Affine, seen: Rect, top: ShapeId, out: &mut Vec<Marked>) {
        if s.hidden {
            return;
        }
        let t = outer * s.transform;
        if let Some(per_um) = s.micron.and_then(|m| per_um(m, t)) {
            let area = outer.transform_rect_bbox(s.bbox()).intersect(seen);
            if area.area() > 0.0 {
                out.push(Marked { top, bar: !matches!(s.geometry, Geometry::Image { .. }), per_um, area });
            }
            return;
        }
        match &s.geometry {
            Geometry::Group(kids) => kids.iter().for_each(|k| walk(k, t, seen, top, out)),
            Geometry::Clip { frame, contents, .. } => {
                let seen = seen.intersect(t.transform_rect_bbox(frame.bbox()));
                contents.iter().for_each(|k| walk(k, t, seen, top, out));
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(top, Affine::IDENTITY, Rect::new(-1e9, -1e9, 1e9, 1e9), top.id, &mut out);
    out
}

/// The scale bars of a page that no longer say the truth, as one of the two was made larger or
/// smaller without the other: those with another scale than the topmost picture under them, and
/// those beside the pictures that fit none of them.
pub fn wrong(page: &Page) -> Vec<ShapeId> {
    let all: Vec<Marked> = page.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).flat_map(marked).collect();
    let mut out = vec![];
    for (i, m) in all.iter().enumerate().filter(|(_, m)| m.bar) {
        let fits = |p: &Marked| (m.per_um / p.per_um - 1.0).abs() <= 0.01;
        let mut pictures = all.iter().filter(|p| !p.bar).peekable();
        let ok = match all[..i].iter().rev().find(|p| !p.bar && p.area.contains(m.area.center())) {
            Some(p) => fits(p),
            None => pictures.peek().is_none() || pictures.any(fits),
        };
        if !ok && !out.contains(&m.top) {
            out.push(m.top);
        }
    }
    out
}

/// How a scale bar looks. Sizes are in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// Its length in micrometres; `None` = a round one, about a quarter of the picture.
    pub um: Option<f64>,
    pub right: bool,
    pub top: bool,
    pub ink: Color,
    /// A plate behind it.
    pub plate: Option<Color>,
    /// Height of the letters; 0 = no letters.
    pub letters: f64,
    pub thick: f64,
    pub font: String,
}

impl Default for Look {
    fn default() -> Look {
        Look { um: None, right: true, top: false, ink: Color::cmyk(0.0, 0.0, 0.0, 0.0), plate: Some(Color::BLACK), letters: 8.0, thick: 1.5, font: "Arial".into() }
    }
}

/// A scale bar in a corner of the picture `p`: a group that knows its own scale.
pub fn bar(p: &Marked, look: &Look) -> Result<Shape, String> {
    let um = look.um.unwrap_or_else(|| round_length(p.area.width() / p.per_um / 4.0));
    let long = um * p.per_um;
    if long > p.area.width() {
        return Err(format!("{} is longer than the picture, which shows {}", say(um), say(p.area.width() / p.per_um)));
    }
    let solid = |g: Geometry, at: Affine, c: Color| {
        let mut s = Shape::new(g, at);
        (s.fill, s.stroke) = (Fill::Solid(c), None);
        s
    };
    let block = |r: Rect, c: Color| solid(Geometry::Rect { w: r.width(), h: r.height(), radius: 0.0 }, Affine::translate(r.origin().to_vec2()), c);
    let mut kids = vec![block(Rect::new(0.0, 0.0, long, look.thick), look.ink)];
    if look.letters > 0.0 {
        let text = Geometry::Text { text: say(um), font: look.font.clone(), size: look.letters, spans: vec![], align: text::Align::Center, wrap: None, para: Default::default() };
        kids.push(solid(text, Affine::translate((long / 2.0, -look.letters * 0.35)), look.ink));
    }
    let mut all = kids.iter().map(Shape::bbox).reduce(|a, b| a.union(b)).unwrap_or_default();
    if let Some(c) = look.plate {
        let edge = look.letters.max(4.0) * 0.4;
        all = all.inflate(edge, edge);
        kids.insert(0, block(all, c));
    }
    let gap = p.area.width().min(p.area.height()) * 0.04;
    let x = if look.right { p.area.x1 - gap - all.x1 } else { p.area.x0 + gap - all.x0 };
    let y = if look.top { p.area.y0 + gap - all.y0 } else { p.area.y1 - gap - all.y1 };
    let mut s = Shape::new(Geometry::Group(kids), Affine::translate((x, y)));
    (s.stroke, s.micron) = (None, Some(1.0 / p.per_um));
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document, Engine};

    #[test]
    fn lengths_are_read_and_said() {
        for (s, um) in [("20 µm", 20.0), ("20um", 20.0), ("0,5 mm", 500.0), ("350 nm", 0.35), ("7", 7.0), ("2 cm", 2e4)] {
            assert!(parse(s).is_some_and(|v| (v / um - 1.0).abs() < 1e-12), "{s}");
        }
        for s in ["", "µm", "-3 µm", "0", "3 miles", "1.2.3"] {
            assert_eq!(parse(s), None, "{s}");
        }
        for (um, s) in [(0.35, "350 nm"), (20.0, "20 µm"), (114.3296, "114.3 µm"), (1000.0, "1 mm"), (1500.0, "1.5 mm"), (2e4, "2 cm"), (100.0, "100 µm")] {
            assert_eq!(say(um), s);
        }
        for (most, r) in [(28.6, 20.0), (50.0, 50.0), (9.99, 5.0), (0.13, 0.1), (1.0, 1.0)] {
            assert!((round_length(most) - r).abs() < 1e-9, "{most}");
        }
    }

    #[test]
    fn bars_are_as_long_as_they_say_and_notice_a_changed_picture() {
        let mut e = Engine::new(Document::new(400.0, 400.0));
        // 200 units across that show 114.3 µm, drawn at half size, a quarter turn round, at (50, 40).
        let mut s = Shape::new(Geometry::Image { w: 200.0, h: 150.0, png: vec![].into() }, Affine::translate((200.0, 40.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(0.5));
        s.micron = Some(114.3 / 200.0);
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: s }).unwrap()[0];
        let all = marked(e.doc.find(id).unwrap());
        assert_eq!((all.len(), all[0].bar), (1, false));
        let p = &all[0];
        // 100 points are the 114.3 µm.
        assert!((p.per_um - 100.0 / 114.3).abs() < 1e-9 && (p.area.width() - 75.0).abs() < 1e-9, "{:?}", p.area);
        assert!(bar(p, &Look { um: Some(90.0), ..Default::default() }).is_err(), "only 85.7 µm lie across the page");
        let b = bar(p, &Look::default()).unwrap();
        let Geometry::Group(kids) = &b.geometry else { panic!() };
        assert!((kids[1].bbox().width() - 20.0 * p.per_um).abs() < 1e-9);
        assert!(matches!(&kids[2].geometry, Geometry::Text { text, .. } if text == "20 µm"));
        assert!(p.area.contains_rect(b.bbox()), "{:?} {:?}", p.area, b.bbox());
        let bar = e.apply(Command::AddShape { page: 0, layer: 0, shape: b }).unwrap()[0];
        assert!(wrong(&e.doc.pages[0]).is_empty());
        assert_eq!(e.doc.kind_name(e.doc.find(bar).unwrap()), "Scale Bar");

        let grow = |by: f64| Affine::translate((125.0, 90.0)) * Affine::scale(by) * Affine::translate((-125.0, -90.0));
        e.apply(Command::Transform { id, by: grow(1.3) }).unwrap();
        assert_eq!(wrong(&e.doc.pages[0]), [bar], "the picture alone was made larger");
        e.apply(Command::Transform { id: bar, by: grow(1.3) }).unwrap();
        assert!(wrong(&e.doc.pages[0]).is_empty(), "both the same");
        // Beside the picture: still its bar, until the picture alone changes.
        e.apply(Command::Transform { id: bar, by: Affine::translate((150.0, 0.0)) }).unwrap();
        assert!(wrong(&e.doc.pages[0]).is_empty());
        e.apply(Command::Transform { id, by: grow(0.8) }).unwrap();
        assert_eq!(wrong(&e.doc.pages[0]), [bar]);
        e.apply(Command::Transform { id, by: grow(1.25) }).unwrap();
        // In one group, and made smaller together.
        let g = e.apply(Command::Group { ids: vec![id, bar] }).unwrap()[0];
        e.apply(Command::Transform { id: g, by: grow(0.4) }).unwrap();
        assert!(wrong(&e.doc.pages[0]).is_empty());
        assert_eq!(marked(e.doc.find(g).unwrap()).len(), 2);
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
    }
}
