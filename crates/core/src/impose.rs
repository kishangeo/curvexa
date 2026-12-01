//! Imposition: pages laid out on press sheets (N-up, step and repeat, and
//! saddle-stitched booklets), each clipped to its trim, with crop marks.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Document, Fill, Geometry, Layer, Page, Shape, Stroke};
use kurbo::{Affine, BezPath, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layout {
    /// `cols` x `rows` pages per sheet, in order.
    NUp { cols: u32, rows: u32 },
    /// Every cell of a sheet holds the same page (labels, business cards).
    StepRepeat { cols: u32, rows: u32 },
    /// Saddle stitch: pages two to a sheet side, ordered so the folded sheets read in sequence.
    Booklet,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Imposition {
    pub layout: Layout,
    /// Sheet size (points); None = just big enough.
    pub sheet: Option<(f64, f64)>,
    /// Space between cells (points).
    pub gap: f64,
    /// Crop marks round each cell.
    pub marks: bool,
}

/// The source page `i`'s artwork, placed with `at`, clipped to its own trim.
fn placed(doc: &Document, i: usize, at: Affine, id: &mut u64) -> Option<Shape> {
    let page = doc.pages.get(i)?;
    let contents: Vec<Shape> = page.layers.iter().filter(|l| l.visible).flat_map(|l| l.shapes.iter().cloned()).collect();
    let mut frame = Shape::new(Geometry::Rect { w: page.width, h: page.height, radius: 0.0 }, Affine::IDENTITY);
    (frame.fill, frame.stroke) = (Fill::None, None);
    let mut clip = Shape::new(Geometry::Clip { frame: Box::new(frame), contents }, at);
    clip.stroke = None;
    *id += 1;
    clip.id = *id;
    Some(clip)
}

/// Crop marks round `cell` (sheet space), outside it by `gap`.
fn crop_marks(cell: Rect, id: &mut u64) -> Shape {
    let (off, len) = (3.0, 12.0);
    let mut p = BezPath::new();
    for (x, sx) in [(cell.x0, -1.0), (cell.x1, 1.0)] {
        for (y, sy) in [(cell.y0, -1.0), (cell.y1, 1.0)] {
            p.move_to((x + sx * off, y));
            p.line_to((x + sx * (off + len), y));
            p.move_to((x, y + sy * off));
            p.line_to((x, y + sy * (off + len)));
        }
    }
    let mut s = Shape::new(Geometry::Path(p), Affine::IDENTITY);
    // Registration: on every plate.
    s.stroke = Some(Stroke::solid(Color::cmyk(1.0, 1.0, 1.0, 1.0), 0.25));
    *id += 1;
    s.id = *id;
    s
}

/// The page order of a saddle-stitched booklet of `n` pages (padded to a
/// multiple of four with blanks = None), as sheet sides of (left, right).
pub fn booklet_order(n: usize) -> Vec<(Option<usize>, Option<usize>)> {
    let total = n.div_ceil(4).max(1) * 4;
    let page = |i: usize| (i < n).then_some(i);
    let mut sides = vec![];
    for s in 0..total / 4 {
        let (lo, hi) = (2 * s, total - 1 - 2 * s);
        sides.push((page(hi), page(lo)));
        sides.push((page(lo + 1), page(hi - 1)));
    }
    sides
}

/// A new document of press sheets with the pages of `doc` laid out.
pub fn impose(doc: &Document, o: &Imposition) -> Document {
    let (pw, ph) = doc.pages.first().map_or((595.0, 842.0), |p| (p.width, p.height));
    let mut out = Document::new(pw, ph);
    out.pages.clear();
    (out.inks, out.patterns) = (doc.inks.clone(), doc.patterns.clone());
    let margin = if o.marks { 24.0 } else { 0.0 };
    let mut id = 0u64;
    // Sheets: each a list of (source page, cell) placements.
    let (cols, rows, sheets): (u32, u32, Vec<Vec<Option<usize>>>) = match o.layout {
        Layout::NUp { cols, rows } => {
            let per = (cols * rows).max(1) as usize;
            let all: Vec<Option<usize>> = (0..doc.pages.len()).map(Some).collect();
            (cols.max(1), rows.max(1), all.chunks(per).map(|c| c.to_vec()).collect())
        }
        Layout::StepRepeat { cols, rows } => {
            let per = (cols * rows).max(1) as usize;
            (cols.max(1), rows.max(1), (0..doc.pages.len()).map(|i| vec![Some(i); per]).collect())
        }
        Layout::Booklet => (2, 1, booklet_order(doc.pages.len()).into_iter().map(|(l, r)| vec![l, r]).collect()),
    };
    let gap = if matches!(o.layout, Layout::Booklet) { 0.0 } else { o.gap };
    let need = (cols as f64 * pw + (cols - 1) as f64 * gap + 2.0 * margin, rows as f64 * ph + (rows - 1) as f64 * gap + 2.0 * margin);
    let (sw, sh) = o.sheet.unwrap_or(need);
    // Pages shrink to fit a smaller sheet (never grow).
    let k = ((sw - 2.0 * margin - (cols - 1) as f64 * gap) / (cols as f64 * pw)).min((sh - 2.0 * margin - (rows - 1) as f64 * gap) / (rows as f64 * ph)).min(1.0).max(0.01);
    let (cw, ch) = (pw * k, ph * k);
    let (x0, y0) = ((sw - (cols as f64 * cw + (cols - 1) as f64 * gap)) / 2.0, (sh - (rows as f64 * ch + (rows - 1) as f64 * gap)) / 2.0);
    for sheet in sheets {
        let mut layer = Layer::new("Imposed");
        for (cell, src) in sheet.iter().enumerate() {
            let (c, r) = (cell as u32 % cols, cell as u32 / cols);
            let at = Rect::new(x0 + c as f64 * (cw + gap), y0 + r as f64 * (ch + gap), 0.0, 0.0);
            let rect = Rect::new(at.x0, at.y0, at.x0 + cw, at.y0 + ch);
            if let Some(s) = src.and_then(|i| placed(doc, i, Affine::translate((at.x0, at.y0)) * Affine::scale(k), &mut id)) {
                layer.shapes.push(s);
            }
            if o.marks && (src.is_some() || matches!(o.layout, Layout::Booklet)) {
                layer.shapes.push(crop_marks(rect, &mut id));
            }
        }
        out.pages.push(Page { width: sw, height: sh, layers: vec![layer], guides: vec![], name: String::new() });
    }
    out.next_id = id + 1;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_of(n: usize) -> Document {
        let mut d = Document::new(100.0, 140.0);
        d.pages = (0..n).map(|i| {
            let mut s = Shape::new(Geometry::Rect { w: 10.0 + i as f64, h: 10.0, radius: 0.0 }, Affine::translate((5.0, 5.0)));
            s.id = i as u64 + 1;
            Page { width: 100.0, height: 140.0, layers: vec![{ let mut l = Layer::new("L"); l.shapes.push(s); l }], guides: vec![], name: String::new() }
        }).collect();
        d
    }

    #[test]
    fn booklets_and_grids() {
        // 8 pages: sheet 1 front 8|1, back 2|7; sheet 2 front 6|3, back 4|5 (1-based).
        let o = booklet_order(8);
        assert_eq!(o, [(Some(7), Some(0)), (Some(1), Some(6)), (Some(5), Some(2)), (Some(3), Some(4))]);
        // 6 pages pad to 8 with blanks.
        assert_eq!(booklet_order(6)[0], (None, Some(0)));
        let d = impose(&doc_of(5), &Imposition { layout: Layout::NUp { cols: 2, rows: 2 }, sheet: None, gap: 10.0, marks: true });
        assert_eq!(d.pages.len(), 2, "5 pages, 4 to a sheet");
        assert_eq!((d.pages[0].width, d.pages[0].height), (2.0 * 100.0 + 10.0 + 48.0, 2.0 * 140.0 + 10.0 + 48.0));
        assert_eq!(d.pages[1].layers[0].shapes.len(), 2, "one page and its marks");
        // Step and repeat on an A4 sheet: pages shrink to fit and every cell repeats page 1.
        let d = impose(&doc_of(1), &Imposition { layout: Layout::StepRepeat { cols: 3, rows: 3 }, sheet: Some((595.0, 842.0)), gap: 0.0, marks: false });
        assert_eq!(d.pages[0].layers[0].shapes.len(), 9);
        let b = d.pages[0].layers[0].shapes[8].bbox();
        assert!(b.x1 <= 595.0 && b.y1 <= 842.0, "{b:?}");
    }
}
