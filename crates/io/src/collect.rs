//! Collect for output: everything a print shop needs in one folder — the
//! drawing, a press PDF, the output profile, the fonts and the bitmaps — and a
//! report listing them with the preflight findings.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::press::{PressOptions, preflight};
use curvexa_core::{Document, Geometry};
use std::fmt::Write as _;
use std::path::Path;

/// Writes the package into `dir` (made if missing); returns the report text.
pub fn collect(doc: &Document, dir: &Path, name: &str, o: &PressOptions) -> Result<String, String> {
    let io = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(dir.join("fonts")).map_err(io)?;
    std::fs::create_dir_all(dir.join("images")).map_err(io)?;
    let mut r = String::new();
    writeln!(r, "Curvexa output package: {name}\n").unwrap();
    std::fs::write(dir.join(format!("{name}.cvx")), crate::save_cvx(doc)).map_err(io)?;
    std::fs::write(dir.join(format!("{name}.pdf")), crate::to_pdf_with(doc, o)).map_err(io)?;
    writeln!(r, "Drawing:  {name}.cvx\nPDF:      {name}.pdf{}", if o.pdfx.is_some() { " (PDF/X-4)" } else { "" }).unwrap();
    if let Some(x) = &o.pdfx {
        std::fs::write(dir.join("output-profile.icc"), &x.icc).map_err(io)?;
        writeln!(r, "Profile:  output-profile.icc ({}, condition {})", x.info, x.condition).unwrap();
    }
    writeln!(r, "Bleed:    {:.1} mm   Marks: {}   Overprint black: {}", o.bleed * 25.4 / 72.0, o.marks, o.overprint_black).unwrap();
    // Fonts in use (the PDF has text as outlines; the fonts are for editing the drawing).
    let mut families = std::collections::BTreeSet::new();
    let mut images = vec![];
    for s in doc.shapes() {
        for l in s.leaves() {
            if let Geometry::Image { png, .. } = &l.geometry {
                if !images.iter().any(|p: &std::sync::Arc<[u8]>| std::sync::Arc::ptr_eq(p, png)) {
                    images.push(png.clone());
                }
            }
        }
        if let Geometry::Text { font, spans, .. } = &s.geometry {
            families.insert(font.clone());
            families.extend(spans.iter().filter_map(|sp| sp.font.clone()));
        }
    }
    writeln!(r, "\nFonts ({}):", families.len()).unwrap();
    for f in &families {
        let files = curvexa_core::text::font_files(f);
        if files.is_empty() {
            writeln!(r, "  {f}: NOT INSTALLED on this computer").unwrap();
        }
        for p in files {
            if let Some(file) = p.file_name() {
                let _ = std::fs::copy(&p, dir.join("fonts").join(file));
                writeln!(r, "  {f}: fonts/{}", file.to_string_lossy()).unwrap();
            }
        }
    }
    writeln!(r, "\nBitmaps ({}):", images.len()).unwrap();
    for (i, png) in images.iter().enumerate() {
        let file = format!("image-{}.png", i + 1);
        std::fs::write(dir.join("images").join(&file), png.as_ref()).map_err(io)?;
        let px = png.get(16..24).map(|b| (u32::from_be_bytes([b[0], b[1], b[2], b[3]]), u32::from_be_bytes([b[4], b[5], b[6], b[7]])));
        writeln!(r, "  images/{file}{}", px.map_or(String::new(), |(w, h)| format!("  {w} x {h} px"))).unwrap();
    }
    writeln!(r, "\nSpot inks ({}):", doc.inks.len()).unwrap();
    for ink in &doc.inks {
        let [c, m, y, k] = ink.cmyk.map(|v| (v * 100.0).round());
        writeln!(r, "  {}  (stand-in C{c} M{m} Y{y} K{k})", ink.name).unwrap();
    }
    let issues = preflight(doc, o);
    writeln!(r, "\nPreflight ({} finding(s)):", issues.len()).unwrap();
    for i in &issues {
        writeln!(r, "  {:?}, page {}: {}", i.severity, i.page + 1, i.message).unwrap();
    }
    std::fs::write(dir.join("report.txt"), &r).map_err(io)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    #[test]
    fn package_has_everything() {
        let dir = std::env::temp_dir().join(format!("curvexa-collect-{}", std::process::id()));
        let report = super::collect(&curvexa_core::sample(), &dir, "sample", &Default::default()).unwrap();
        for f in ["sample.cvx", "sample.pdf", "report.txt"] {
            assert!(dir.join(f).exists(), "{f}");
        }
        assert!(report.contains("Fonts (1)") && report.contains("Arial"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
