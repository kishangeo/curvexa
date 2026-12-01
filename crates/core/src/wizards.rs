//! Calendar Wizard and Colour Chart Creator (CorelDRAW's GMS macros).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::text::Align;
use crate::{Color, Fill, Geometry, Shape, Stroke};
use kurbo::{Affine, Rect};

pub const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Day of the week, 0 = Sunday (Sakamoto's method; Gregorian calendar).
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    ((y + y / 4 - y / 100 + y / 400 + T[month as usize - 1] + day as i32).rem_euclid(7)) as u32
}

fn text(s: &str, font: &str, size: f64, align: Align, x: f64, baseline: f64, colour: Color) -> Shape {
    let g = Geometry::Text { text: s.into(), font: font.into(), size, spans: vec![], align, wrap: None, para: Default::default() };
    let mut t = Shape::new(g, Affine::translate((x, baseline)));
    (t.fill, t.stroke) = (Fill::Solid(colour), None);
    t
}

/// One month filling `area` (points): its name, the weekday names and a
/// grid of day cells. Weekend days are red. `grid` draws the cell lines.
pub fn month(year: i32, m: u32, area: Rect, font: &str, monday_first: bool, grid: bool) -> Shape {
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let title_h = area.height() * 0.14;
    let head_h = area.height() * 0.07;
    let cell_w = area.width() / 7.0;
    let cell_h = (area.height() - title_h - head_h) / 6.0;
    let mut kids = vec![text(&format!("{} {year}", MONTHS[m as usize - 1]), font, title_h * 0.6, Align::Center, area.center().x, area.y0 + title_h * 0.7, Color::BLACK)];
    let col = |wd: u32| if monday_first { (wd + 6) % 7 } else { wd };
    for wd in 0..7 {
        let x = area.x0 + (col(wd) as f64 + 0.5) * cell_w;
        let c = if wd == 0 || wd == 6 { red } else { Color::BLACK };
        kids.push(text(DAYS[wd as usize], font, head_h * 0.55, Align::Center, x, area.y0 + title_h + head_h * 0.7, c));
    }
    let top = area.y0 + title_h + head_h;
    let first = col(weekday(year, m, 1));
    for d in 1..=days_in_month(year, m) {
        let slot = first + d - 1;
        let (cx, cy) = (area.x0 + (slot % 7) as f64 * cell_w, top + (slot / 7) as f64 * cell_h);
        let wd = weekday(year, m, d);
        let c = if wd == 0 || wd == 6 { red } else { Color::BLACK };
        let size = (cell_h * 0.35).min(cell_w * 0.4);
        kids.push(text(&d.to_string(), font, size, Align::Right, cx + cell_w - size * 0.3, cy + size * 1.1, c));
    }
    if grid {
        let mut p = kurbo::BezPath::new();
        for i in 0..=7 {
            let x = area.x0 + i as f64 * cell_w;
            p.move_to((x, top));
            p.line_to((x, area.y1));
        }
        for j in 0..=6 {
            let y = top + j as f64 * cell_h;
            p.move_to((area.x0, y));
            p.line_to((area.x1, y));
        }
        let mut lines = Shape::new(Geometry::Path(p), Affine::IDENTITY);
        (lines.fill, lines.stroke) = (Fill::None, Some(Stroke::solid(Color::cmyk(0.0, 0.0, 0.0, 0.5), 0.5)));
        kids.insert(0, lines);
    }
    let mut g = Shape::new(Geometry::Group(kids), Affine::IDENTITY);
    g.stroke = None;
    g
}

/// The whole year on one page: twelve small months, `cols` across.
pub fn year(y: i32, area: Rect, font: &str, monday_first: bool, cols: usize) -> Shape {
    let cols = cols.clamp(1, 12);
    let rows = 12usize.div_ceil(cols);
    let title_h = area.height() * 0.08;
    let (w, h) = (area.width() / cols as f64, (area.height() - title_h) / rows as f64);
    let mut kids = vec![text(&y.to_string(), font, title_h * 0.7, Align::Center, area.center().x, area.y0 + title_h * 0.8, Color::BLACK)];
    for m in 0..12 {
        let (c, r) = (m % cols, m / cols);
        let cell = Rect::new(area.x0 + c as f64 * w, area.y0 + title_h + r as f64 * h, area.x0 + (c + 1) as f64 * w, area.y0 + title_h + (r + 1) as f64 * h).inset(-w.min(h) * 0.05);
        kids.push(month(y, m as u32 + 1, cell, font, monday_first, false));
    }
    let mut g = Shape::new(Geometry::Group(kids), Affine::IDENTITY);
    g.stroke = None;
    g
}

/// The colour's values as a label: "C0 M100 Y100 K0" or "R255 G0 B0".
pub fn values(c: &Color) -> String {
    let p = |v: f64| (v * 100.0).round();
    match *c {
        Color::Cmyk { c, m, y, k } => format!("C{} M{} Y{} K{}", p(c), p(m), p(y), p(k)),
        Color::Rgb { r, g, b } => format!("R{} G{} B{}", (r * 255.0).round(), (g * 255.0).round(), (b * 255.0).round()),
        Color::Spot { tint, c, m, y, k, .. } => format!("Spot {}%  (C{} M{} Y{} K{})", p(tint), p(c), p(m), p(y), p(k)),
    }
}

/// Colour Chart Creator: one swatch per colour, `cols` across from the area's
/// top-left, each labelled with its name and values. Rows run on as needed.
pub fn colour_chart(colours: &[(String, Color)], area: Rect, cols: usize, font: &str) -> Shape {
    let cols = cols.max(1);
    let w = area.width() / cols as f64;
    let sw = w * 0.8;
    let label = (w * 0.07).clamp(4.0, 10.0);
    let row_h = sw + label * 3.2;
    let mut kids = vec![];
    for (i, (name, c)) in colours.iter().enumerate() {
        let (x, y) = (area.x0 + (i % cols) as f64 * w + (w - sw) / 2.0, area.y0 + (i / cols) as f64 * row_h);
        let mut s = Shape::new(Geometry::Rect { w: sw, h: sw, radius: 0.0 }, Affine::translate((x, y)));
        (s.fill, s.stroke) = (Fill::Solid(*c), Some(Stroke::solid(Color::cmyk(0.0, 0.0, 0.0, 0.3), 0.25)));
        kids.push(s);
        // A palette name can already carry its values ("Red  C0 M100 ..."): keep only the name.
        let short = name.split("  ").next().unwrap_or(name);
        kids.push(text(short, font, label, Align::Left, x, y + sw + label * 1.2, Color::BLACK));
        kids.push(text(&values(c), font, label * 0.8, Align::Left, x, y + sw + label * 2.3, Color::cmyk(0.0, 0.0, 0.0, 0.7)));
    }
    let mut g = Shape::new(Geometry::Group(kids), Affine::IDENTITY);
    g.stroke = None;
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_dates() {
        assert_eq!(weekday(2026, 11, 30), 1); // a Monday
        assert_eq!(weekday(2000, 1, 1), 6); // a Saturday
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        let Geometry::Group(k) = month(2026, 2, Rect::new(0.0, 0.0, 700.0, 500.0), "Arial", true, true).geometry else { panic!() };
        // grid + title + 7 weekday names + 28 days
        assert_eq!(k.len(), 1 + 1 + 7 + 28);
        let Geometry::Group(k) = year(2026, Rect::new(0.0, 0.0, 600.0, 800.0), "Arial", false, 3).geometry else { panic!() };
        assert_eq!(k.len(), 13);
    }

    #[test]
    fn chart_has_swatch_and_labels() {
        let cols = vec![("Red  C0 M100 Y100 K0".to_string(), Color::cmyk(0.0, 1.0, 1.0, 0.0)), ("Sky".to_string(), Color::Rgb { r: 0.0, g: 0.5, b: 1.0 })];
        let Geometry::Group(k) = colour_chart(&cols, Rect::new(0.0, 0.0, 500.0, 700.0), 5, "Arial").geometry else { panic!() };
        assert_eq!(k.len(), 6);
        let Geometry::Text { text, .. } = &k[1].geometry else { panic!() };
        assert_eq!(text, "Red");
        assert_eq!(values(&cols[1].1), "R0 G128 B255");
    }
}
