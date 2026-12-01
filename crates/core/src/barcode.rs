//! Barcodes and QR codes as vector objects: the bars (or modules) as one
//! black curve, with the human-readable text under linear codes.
//! Encoding by `barcoders` and `qrcode` (both MIT/Apache).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Fill, Geometry, Shape, text};
use kurbo::{Affine, BezPath, Rect, Shape as _};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbology {
    Ean13,
    Ean8,
    UpcA,
    Code128,
    Code39,
    Code93,
    Itf,
    Codabar,
}

pub const SYMBOLOGIES: [(Symbology, &str, &str); 8] = [
    (Symbology::Ean13, "EAN-13", "5901234123457"),
    (Symbology::Ean8, "EAN-8", "96385074"),
    (Symbology::UpcA, "UPC-A", "036000291452"),
    (Symbology::Code128, "Code 128", "Curvexa-128"),
    (Symbology::Code39, "Code 39", "CURVEXA39"),
    (Symbology::Code93, "Code 93", "CURVEXA93"),
    (Symbology::Itf, "Interleaved 2 of 5 (ITF)", "12345670"),
    (Symbology::Codabar, "Codabar", "A40156B"),
];

/// Standard check digit of the EAN/UPC family (weights 3,1 from the right).
fn ean_check(digits: &str) -> u32 {
    let sum: u32 = digits.chars().rev().filter_map(|c| c.to_digit(10)).enumerate().map(|(i, d)| if i % 2 == 0 { d * 3 } else { d }).sum();
    (10 - sum % 10) % 10
}

/// Bars and human-readable text for `data`. `module` is the narrowest bar's
/// width and `height` the bars' height, both in points.
pub fn modules(kind: Symbology, data: &str) -> Result<(Vec<u8>, String), String> {
    use barcoders::sym::*;
    let e = |e: barcoders::error::Error| format!("{e}");
    let digits = |n: usize| -> Result<String, String> {
        let d: String = data.chars().filter(|c| !c.is_whitespace()).collect();
        if !d.chars().all(|c| c.is_ascii_digit()) {
            return Err("only digits are allowed".into());
        }
        match d.len() {
            l if l == n - 1 => Ok(format!("{d}{}", ean_check(&d))),
            l if l == n => {
                if ean_check(&d[..n - 1]) != d[n - 1..].parse::<u32>().unwrap_or(99) {
                    return Err(format!("the check digit should be {}", ean_check(&d[..n - 1])));
                }
                Ok(d)
            }
            _ => Err(format!("{} or {} digits are needed", n - 1, n)),
        }
    };
    Ok(match kind {
        Symbology::Ean13 => {
            let d = digits(13)?;
            (ean13::EAN13::new(&d).map_err(e)?.encode(), d)
        }
        Symbology::Ean8 => {
            let d = digits(8)?;
            (ean8::EAN8::new(&d).map_err(e)?.encode(), d)
        }
        // UPC-A is EAN-13 with a leading zero.
        Symbology::UpcA => {
            let d = digits(12)?;
            (ean13::EAN13::new(format!("0{d}")).map_err(e)?.encode(), d)
        }
        Symbology::Code128 => {
            // Character set C for even runs of digits (denser), B for printable ASCII.
            let set = if data.len() % 2 == 0 && data.len() >= 4 && data.chars().all(|c| c.is_ascii_digit()) { 'Ć' } else { 'Ɓ' };
            if !data.chars().all(|c| (' '..='~').contains(&c)) {
                return Err("Code 128 takes printable ASCII characters".into());
            }
            (code128::Code128::new(format!("{set}{data}")).map_err(e)?.encode(), data.to_string())
        }
        Symbology::Code39 => (code39::Code39::new(data.to_uppercase()).map_err(e)?.encode(), format!("*{}*", data.to_uppercase())),
        Symbology::Code93 => (code93::Code93::new(data.to_uppercase()).map_err(e)?.encode(), data.to_uppercase()),
        Symbology::Itf => {
            let t = tf::TF::interleaved(data).map_err(e)?;
            let shown = match &t {
                tf::TF::Interleaved(d) | tf::TF::Standard(d) => d.iter().map(|v| char::from(b'0' + v)).collect(),
            };
            (t.encode(), shown)
        }
        // barcoders 2.0 has the B and C start/stop patterns the wrong way round
        // (ZXing and the published table agree): swap them going in.
        Symbology::Codabar => {
            let swapped: String = data.to_uppercase().chars().map(|c| match c {
                'B' => 'C',
                'C' => 'B',
                c => c,
            }).collect();
            (codabar::Codabar::new(swapped).map_err(e)?.encode(), data.to_uppercase())
        }
    })
}

/// Runs of dark modules in one row as rectangles.
fn runs(row: impl Iterator<Item = bool>, y: f64, h: f64, module: f64, path: &mut BezPath, tall: impl Fn(usize) -> f64) {
    let mut start = None;
    let cells: Vec<bool> = row.chain(std::iter::once(false)).collect();
    for (i, dark) in cells.iter().enumerate() {
        match (dark, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                let extra = (s..i).map(&tall).fold(0.0, f64::max);
                path.extend(Rect::new(s as f64 * module, y, i as f64 * module, y + h + extra).path_elements(0.1));
                start = None;
            }
            _ => {}
        }
    }
}

fn black(geometry: Geometry) -> Shape {
    let mut s = Shape::new(geometry, Affine::IDENTITY);
    (s.fill, s.stroke) = (Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), None);
    s
}

/// A linear barcode as a group at the origin (bars, then text below).
pub fn barcode(kind: Symbology, data: &str, module: f64, height: f64, text: bool) -> Result<Shape, String> {
    let (bits, shown) = modules(kind, data)?;
    let size = (module * 9.0).max(6.0);
    // EAN/UPC guard bars run down into the text line.
    let guards: Vec<usize> = match kind {
        Symbology::Ean13 | Symbology::UpcA => [0, 1, 2, 45, 46, 47, 48, 49, 92, 93, 94].to_vec(),
        Symbology::Ean8 => [0, 1, 2, 32, 33, 34, 35, 36, 64, 65, 66].to_vec(),
        _ => vec![],
    };
    let drop = if text { size * 0.5 } else { 0.0 };
    let mut bars = BezPath::new();
    runs(bits.iter().map(|b| *b == 1), 0.0, height, module, &mut bars, |i| if guards.contains(&i) { drop } else { 0.0 });
    let mut kids = vec![black(Geometry::Path(bars))];
    if text {
        let width = bits.len() as f64 * module;
        let g = Geometry::Text { text: shown, font: "Arial".into(), size, spans: vec![], align: text::Align::Center, wrap: None, para: Default::default() };
        let mut t = black(g);
        t.transform = Affine::translate((width / 2.0, height + drop + size * 0.95));
        kids.push(t);
    }
    let mut g = Shape::new(Geometry::Group(kids), Affine::IDENTITY);
    g.stroke = None;
    Ok(g)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Correction {
    L,
    M,
    Q,
    H,
}

/// A QR code as one black curve at the origin, with the 4-module quiet zone
/// left clear around it.
pub fn qr(data: &str, correction: Correction, module: f64) -> Result<Shape, String> {
    use qrcode::{EcLevel, QrCode};
    let ec = match correction {
        Correction::L => EcLevel::L,
        Correction::M => EcLevel::M,
        Correction::Q => EcLevel::Q,
        Correction::H => EcLevel::H,
    };
    let code = QrCode::with_error_correction_level(data.as_bytes(), ec).map_err(|e| format!("{e}"))?;
    let w = code.width();
    let cells = code.to_colors();
    let quiet = 4.0 * module;
    let mut p = BezPath::new();
    for y in 0..w {
        runs((0..w).map(|x| cells[y * w + x] == qrcode::Color::Dark), y as f64 * module, module, module, &mut p, |_| 0.0);
    }
    let mut s = black(Geometry::Path(Affine::translate((quiet, quiet)) * p));
    // Touching squares join cleanly with non-zero filling.
    s.even_odd = false;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ean13_layout_and_check_digit() {
        let (bits, shown) = modules(Symbology::Ean13, "590123412345").unwrap();
        assert_eq!(shown, "5901234123457");
        assert_eq!(bits.len(), 95);
        assert_eq!(&bits[..3], &[1, 0, 1], "start guard");
        assert!(modules(Symbology::Ean13, "5901234123450").is_err(), "wrong check digit");
        let g = barcode(Symbology::Ean13, "5901234123457", 0.936, 64.8, true).unwrap();
        let b = g.bbox();
        assert!((b.width() - 95.0 * 0.936).abs() < 3.0, "{b:?}");
        for (k, _, sample) in SYMBOLOGIES {
            barcode(k, sample, 1.0, 40.0, true).unwrap_or_else(|e| panic!("{k:?}: {e}"));
        }
    }

    #[test]
    fn codabar_stop_b_is_standard() {
        let (bits, _) = modules(Symbology::Codabar, "A1B").unwrap();
        // Codabar B: bar, wide space, bar, wide space, bar, space, wide bar.
        assert_eq!(&bits[bits.len() - 10..], &[1, 0, 0, 1, 0, 0, 1, 0, 1, 1]);
    }

    #[test]
    fn qr_has_finder_squares() {
        let s = qr("https://example.org/curvexa", Correction::M, 2.0).unwrap();
        let b = s.bbox();
        // Version 2 or 3 (25 or 29 modules), offset by the quiet zone.
        assert!((b.x0 - 8.0).abs() < 1e-6 && (b.y0 - 8.0).abs() < 1e-6);
        assert!(b.width() == 50.0 || b.width() == 58.0, "{b:?}");
        // The top-left finder: dark corner, light ring inside it.
        assert!(s.hit(kurbo::Point::new(9.0, 9.0), 0.0));
        assert!(!s.hit(kurbo::Point::new(8.0 + 3.0, 8.0 + 3.0), 0.0));
        assert!(s.hit(kurbo::Point::new(8.0 + 7.0, 8.0 + 7.0), 0.0), "finder centre");
    }
}
