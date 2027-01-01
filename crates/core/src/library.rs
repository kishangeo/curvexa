//! Document-level definitions drawn as ordinary groups: symbols (one
//! definition, many live instances), tables (rows, columns, cell text,
//! merged cells), and master layers (on every page).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Color, Document, Fill, Geometry, Layer, Page, Shape, ShapeId, Stroke, text};
use kurbo::{Affine, Point, Rect};
use serde::{Deserialize, Serialize};

/// A symbol: objects defined once and drawn wherever it is used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Symbol {
    pub id: u32,
    pub name: String,
    /// The objects, with the top-left of their box at the origin.
    pub shapes: Vec<Shape>,
}

/// A table: column widths, row heights and cell text, drawn as a group of
/// cell frames and text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Table {
    /// The group object that shows the table.
    pub id: ShapeId,
    pub cols: Vec<f64>,
    pub rows: Vec<f64>,
    /// Row by row.
    pub cells: Vec<Vec<String>>,
    /// Merged ranges: (first row, first column, last row, last column).
    #[serde(default)]
    pub merges: Vec<(usize, usize, usize, usize)>,
    pub font: String,
    pub size: f64,
    pub border: Color,
    pub border_width: f64,
    /// The first row filled in this colour.
    #[serde(default)]
    pub header: Option<Color>,
    /// Cell backgrounds (row, column, colour), over the header colour.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fills: Vec<(usize, usize, Color)>,
    /// Cell margins: the room between a cell's border and its text (None = from the text size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
    /// Pictures in cells, each fitted inside its cell's margins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<CellImage>,
}

/// A picture in a table cell: its size in pixels (for the proportions) and the PNG.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CellImage {
    pub row: usize,
    pub col: usize,
    pub w: f64,
    pub h: f64,
    #[serde(with = "crate::b64")]
    pub png: std::sync::Arc<[u8]>,
}

impl Table {
    /// A table holding `cells` (rows of fields; short rows padded), columns sized to their text.
    pub fn from_cells(id: ShapeId, mut cells: Vec<Vec<String>>, font: &str, size: f64) -> Table {
        cells.retain(|r| !r.iter().all(|c| c.trim().is_empty()));
        if cells.is_empty() {
            cells.push(vec![String::new()]);
        }
        let n = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
        cells.iter_mut().for_each(|r| r.resize(n, String::new()));
        // Limitation: widths from character counts (0.6 em each), not measured glyphs.
        let cols = (0..n).map(|c| cells.iter().map(|r| r[c].chars().count()).max().unwrap_or(0).max(3) as f64 * size * 0.6 + size).collect();
        let mut t = Table::new(id, cells.len(), n, 1.0, 1.0, font);
        (t.cols, t.rows, t.cells, t.size) = (cols, vec![size * 2.0; cells.len()], cells, size);
        t
    }

    /// The cells as text: rows on lines, fields `sep` apart (commas quote fields as CSV does).
    pub fn to_text(&self, sep: char) -> String {
        let field = |c: &String| if sep == ',' && (c.contains([',', '"', '\n'])) { format!("\"{}\"", c.replace('"', "\"\"")) } else { c.replace('\n', " ") };
        self.cells.iter().map(|r| r.iter().map(field).collect::<Vec<_>>().join(&sep.to_string())).collect::<Vec<_>>().join("\n")
    }

    pub fn new(id: ShapeId, rows: usize, cols: usize, w: f64, h: f64, font: &str) -> Table {
        let (rows, cols) = (rows.max(1), cols.max(1));
        Table {
            id,
            cols: vec![w / cols as f64; cols],
            rows: vec![h / rows as f64; rows],
            cells: vec![vec![String::new(); cols]; rows],
            merges: vec![],
            font: font.into(),
            size: (h / rows as f64 * 0.4).clamp(6.0, 14.0),
            border: Color::BLACK,
            border_width: 0.5,
            header: None,
            fills: vec![],
            margin: None,
            images: vec![],
        }
    }

    /// Keeps the cell grid the size of the rows and columns.
    fn fit(&mut self) {
        let c = self.cols.len();
        self.cells.resize(self.rows.len(), vec![String::new(); c]);
        for r in &mut self.cells {
            r.resize(c, String::new());
        }
        self.merges.retain(|m| m.2 < self.rows.len() && m.3 < c && m.0 <= m.2 && m.1 <= m.3);
        let r = self.rows.len();
        self.images.retain(|i| i.row < r && i.col < c);
    }

    pub fn insert_row(&mut self, at: usize) {
        let h = self.rows.get(at.min(self.rows.len().saturating_sub(1))).copied().unwrap_or(20.0);
        let at = at.min(self.rows.len());
        self.rows.insert(at, h);
        self.cells.insert(at, vec![String::new(); self.cols.len()]);
        for m in &mut self.merges {
            if m.0 >= at {
                m.0 += 1;
            }
            if m.2 >= at {
                m.2 += 1;
            }
        }
        self.fit();
    }

    pub fn insert_col(&mut self, at: usize) {
        let w = self.cols.get(at.min(self.cols.len().saturating_sub(1))).copied().unwrap_or(40.0);
        let at = at.min(self.cols.len());
        self.cols.insert(at, w);
        for r in &mut self.cells {
            r.insert(at, String::new());
        }
        for m in &mut self.merges {
            if m.1 >= at {
                m.1 += 1;
            }
            if m.3 >= at {
                m.3 += 1;
            }
        }
        self.fit();
    }

    pub fn delete_row(&mut self, at: usize) {
        if self.rows.len() > 1 && at < self.rows.len() {
            self.rows.remove(at);
            self.cells.remove(at);
            self.merges.retain(|m| !(m.0 <= at && at <= m.2));
            for m in &mut self.merges {
                if m.0 > at {
                    (m.0, m.2) = (m.0 - 1, m.2 - 1);
                }
            }
        }
        self.fit();
    }

    pub fn delete_col(&mut self, at: usize) {
        if self.cols.len() > 1 && at < self.cols.len() {
            self.cols.remove(at);
            for r in &mut self.cells {
                r.remove(at);
            }
            self.merges.retain(|m| !(m.1 <= at && at <= m.3));
            for m in &mut self.merges {
                if m.1 > at {
                    (m.1, m.3) = (m.1 - 1, m.3 - 1);
                }
            }
        }
        self.fit();
    }

    /// Merges the cells from (r0, c0) to (r1, c1); the text of the first cell stays.
    pub fn merge(&mut self, r0: usize, c0: usize, r1: usize, c1: usize) {
        let (r0, r1, c0, c1) = (r0.min(r1), r0.max(r1), c0.min(c1), c0.max(c1));
        self.merges.retain(|m| m.2 < r0 || m.0 > r1 || m.3 < c0 || m.1 > c1);
        if (r0, c0) != (r1, c1) {
            self.merges.push((r0, c0, r1, c1));
        }
        self.fit();
    }

    /// Splits cell (`r`, `c`) in two, side by side (`columns`) or one above the other: a new
    /// column (or row) runs through the table, and every other cell on it is merged back to one.
    pub fn split_cell(&mut self, r: usize, c: usize, columns: bool) {
        let inside = |m: &(usize, usize, usize, usize), r: usize, c: usize| m.0 <= r && r <= m.2 && m.1 <= c && c <= m.3;
        if r >= self.rows.len() || c >= self.cols.len() || self.merges.iter().any(|m| inside(m, r, c)) {
            return;
        }
        if columns {
            self.cols[c] /= 2.0;
            self.insert_col(c + 1);
            self.cols[c + 1] = self.cols[c];
            for other in (0..self.rows.len()).filter(|&o| o != r) {
                match self.merges.iter_mut().find(|m| inside(m, other, c)) {
                    Some(m) => m.3 = m.3.max(c + 1),
                    None => self.merges.push((other, c, other, c + 1)),
                }
            }
        } else {
            self.rows[r] /= 2.0;
            self.insert_row(r + 1);
            self.rows[r + 1] = self.rows[r];
            for other in (0..self.cols.len()).filter(|&o| o != c) {
                match self.merges.iter_mut().find(|m| inside(m, r, other)) {
                    Some(m) => m.2 = m.2.max(r + 1),
                    None => self.merges.push((r, other, r + 1, other)),
                }
            }
        }
    }

    /// The cell frames (merged cells as one) and their text, in the table's own space.
    pub fn draw(&self) -> Vec<Shape> {
        let x: Vec<f64> = std::iter::once(0.0).chain(self.cols.iter().scan(0.0, |a, w| { *a += w; Some(*a) })).collect();
        let y: Vec<f64> = std::iter::once(0.0).chain(self.rows.iter().scan(0.0, |a, h| { *a += h; Some(*a) })).collect();
        let covered = |r: usize, c: usize| self.merges.iter().any(|m| m.0 <= r && r <= m.2 && m.1 <= c && c <= m.3 && (r, c) != (m.0, m.1));
        let mut out = vec![];
        let mut texts = vec![];
        for r in 0..self.rows.len() {
            for c in 0..self.cols.len() {
                if covered(r, c) {
                    continue;
                }
                let m = self.merges.iter().find(|m| (m.0, m.1) == (r, c)).copied().unwrap_or((r, c, r, c));
                let cell = Rect::new(x[m.1], y[m.0], x[m.3 + 1], y[m.2 + 1]);
                let mut frame = Shape::new(Geometry::Rect { w: cell.width(), h: cell.height(), radius: 0.0 }, Affine::translate(cell.origin().to_vec2()));
                frame.fill = match (self.fills.iter().rev().find(|f| (f.0, f.1) == (r, c)), r, self.header) {
                    (Some(f), _, _) => Fill::Solid(f.2),
                    (None, 0, Some(h)) => Fill::Solid(h),
                    _ => Fill::None,
                };
                frame.stroke = (self.border_width > 0.0).then(|| Stroke::solid(self.border, self.border_width));
                out.push(frame);
                let pad = self.margin.unwrap_or((self.size * 0.3).max(2.0));
                if let Some(i) = self.images.iter().find(|i| (i.row, i.col) == (r, c)) {
                    // As large as fits inside the margins, keeping its proportions, centred.
                    let room = cell.inset(-pad);
                    let k = (room.width() / i.w).min(room.height() / i.h).max(0.0);
                    let (w, h) = (i.w * k, i.h * k);
                    if w > 0.0 && h > 0.0 {
                        let at = (room.center().x - w / 2.0, room.center().y - h / 2.0);
                        let mut s = Shape::new(Geometry::Image { w, h, png: i.png.clone() }, Affine::translate(at));
                        s.stroke = None;
                        out.push(s);
                    }
                }
                let t = &self.cells[r][c];
                if !t.is_empty() {
                    let geometry = Geometry::Text { text: t.clone(), font: self.font.clone(), size: self.size, spans: vec![], align: text::Align::Left, wrap: Some((cell.width() - 2.0 * pad).max(1.0)), para: Default::default() };
                    let mut s = Shape::new(geometry, Affine::translate((cell.x0 + pad, cell.y0 + pad + self.size * 0.85)));
                    (s.fill, s.stroke) = (Fill::Solid(Color::BLACK), None);
                    texts.push(s);
                }
            }
        }
        out.extend(texts);
        out
    }

    /// Size of the whole table.
    pub fn size(&self) -> (f64, f64) {
        (self.cols.iter().sum(), self.rows.iter().sum())
    }
}

/// The top-level object `id` on a page or a master layer.
fn top_mut(doc: &mut Document, id: ShapeId) -> Option<&mut Shape> {
    doc.pages.iter_mut().flat_map(|p| &mut p.layers).chain(doc.master.iter_mut()).flat_map(|l| &mut l.shapes).find(|s| s.id == id)
}

/// Gives group `id` the children `kids`: the old children's ids when there
/// are as many (so redrawing is no change), else new ones.
fn set_children(doc: &mut Document, id: ShapeId, mut kids: Vec<Shape>) {
    let old: Vec<ShapeId> = match top_mut(doc, id).map(|g| &g.geometry) {
        Some(Geometry::Group(k)) => k.iter().map(|s| s.id).collect(),
        _ => return,
    };
    if old.len() == kids.len() {
        kids.iter_mut().zip(&old).for_each(|(k, o)| k.id = *o);
    } else {
        for k in &mut kids {
            k.id = doc.next_id;
            doc.next_id += 1;
        }
    }
    let new = Geometry::Group(kids);
    if let Some(g) = top_mut(doc, id) {
        if g.geometry != new {
            g.geometry = new;
        }
    }
}
/// Redraws every symbol instance and table from its definition; drops
/// definitions' links to deleted objects. Run after every change.
pub fn update(doc: &mut Document) {
    let alive = |doc: &Document, id: ShapeId| doc.find(id).is_some() || doc.master.iter().flat_map(|l| &l.shapes).any(|s| s.id == id);
    let uses = std::mem::take(&mut doc.symbol_uses);
    let uses: Vec<(u32, ShapeId)> = uses.into_iter().filter(|(s, id)| doc.symbols.iter().any(|x| x.id == *s) && alive(doc, *id)).collect();
    for &(sym, id) in &uses {
        let shapes = doc.symbols.iter().find(|s| s.id == sym).map(|s| s.shapes.clone()).unwrap_or_default();
        set_children(doc, id, shapes);
    }
    doc.symbol_uses = uses;
    let tables = std::mem::take(&mut doc.tables);
    let tables: Vec<Table> = tables.into_iter().filter(|t| alive(doc, t.id)).collect();
    for t in &tables {
        set_children(doc, t.id, t.draw());
    }
    doc.tables = tables;
}

/// Objects `shapes` (page space) as a symbol's contents: moved so their box starts at the origin.
pub fn symbol_shapes(shapes: &[Shape]) -> (Vec<Shape>, Point) {
    let bb = shapes.iter().map(Shape::bbox).reduce(|a, b| a.union(b)).unwrap_or_default();
    let back = Affine::translate(-bb.origin().to_vec2());
    let mut out: Vec<Shape> = shapes.iter().cloned().map(|mut s| {
        s.transform = back * s.transform;
        s
    }).collect();
    for s in &mut out {
        s.id = 0;
    }
    (out, bb.origin())
}

/// Page `i` as drawn: its layers with the master layers beneath them, page
/// numbers on the master layers filled in for this page.
pub fn composed(doc: &Document, i: usize) -> Page {
    let mut p = doc.pages[i].clone();
    if doc.master.is_empty() {
        return p;
    }
    let count = doc.pages.len().to_string();
    let master: Vec<Layer> = doc
        .master
        .iter()
        .map(|l| {
            let mut l = l.clone();
            for s in &mut l.shapes {
                if let Some(f) = doc.page_fields.iter().find(|f| f.id == s.id) {
                    if let Geometry::Text { text, spans, .. } = &mut s.geometry {
                        *text = f.template.replace("{page}", &(i + 1).to_string()).replace("{pages}", &count);
                        spans.clear();
                    }
                }
            }
            l
        })
        .collect();
    p.layers.splice(0..0, master);
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Engine};

    fn rect(x: f64) -> Shape {
        let mut s = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((x, 0.0)));
        s.fill = Fill::Solid(Color::BLACK);
        s
    }

    #[test]
    fn symbols_update_every_instance() {
        let mut e = Engine::new(Document::new(500.0, 500.0));
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(100.0) }).unwrap()[0];
        let made = e.apply(Command::CreateSymbol { name: "Grain".into(), ids: vec![a] }).unwrap();
        let (sym, first) = (made[0] as u32, made[1]);
        assert!(e.doc.find(a).is_none(), "the objects became the symbol");
        assert_eq!(e.doc.find(first).unwrap().bbox().x0, 100.0, "the instance sits where they were");
        let second = e.apply(Command::InsertSymbol { symbol: sym, page: 0, layer: 0, at: Point::new(300.0, 300.0) }).unwrap()[0];
        // Change the definition: both instances change.
        let mut big = rect(0.0);
        big.geometry = Geometry::Rect { w: 30.0, h: 30.0, radius: 0.0 };
        let bid = e.apply(Command::AddShape { page: 0, layer: 0, shape: big }).unwrap()[0];
        e.apply(Command::UpdateSymbol { symbol: sym, ids: vec![bid] }).unwrap();
        assert_eq!(e.doc.find(first).unwrap().bbox().width(), 30.0);
        assert_eq!(e.doc.find(second).unwrap().bbox().width(), 30.0);
        assert!(e.apply(Command::DeleteSymbol { symbol: sym }).is_err(), "still in use");
        e.apply(Command::BreakSymbol { id: second }).unwrap();
        e.apply(Command::DeleteShape { id: first }).unwrap();
        e.apply(Command::DeleteSymbol { symbol: sym }).unwrap();
        assert!(e.doc.symbols.is_empty());
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
    }

    #[test]
    fn tables_draw_and_edit() {
        let mut e = Engine::new(Document::new(500.0, 500.0));
        let id = e.apply(Command::AddTable { page: 0, layer: 0, at: Point::new(50.0, 50.0), rows: 2, cols: 3, w: 300.0, h: 60.0, font: "Arial".into() }).unwrap()[0];
        let t = e.doc.tables[0].clone();
        assert_eq!(e.doc.find(id).unwrap().bbox().width().round(), 300.0);
        assert_eq!(e.doc.find(id).unwrap().leaves().len(), 6, "six cell frames");
        let mut t2 = t.clone();
        t2.cells[0][0] = "Sample".into();
        t2.merge(1, 0, 1, 2);
        t2.insert_col(3);
        e.apply(Command::SetTable { table: t2 }).unwrap();
        let leaves = e.doc.find(id).unwrap().leaves();
        // Row 0: 4 frames; row 1: one merged frame spanning 3 columns, plus the 4th; and the text.
        assert_eq!(leaves.len(), 4 + 2 + 1);
        assert!(leaves.iter().any(|l| matches!(&l.geometry, Geometry::Text { text, .. } if text == "Sample")));
        // Moving the table moves everything; redrawing keeps the ids.
        let before: Vec<_> = leaves.iter().map(|l| l.id).collect();
        e.apply(Command::Transform { id, by: Affine::translate((10.0, 0.0)) }).unwrap();
        let after: Vec<_> = e.doc.find(id).unwrap().leaves().iter().map(|l| l.id).collect();
        assert_eq!(before, after);
        let mut t3 = e.doc.tables[0].clone();
        t3.delete_row(0);
        t3.delete_col(0);
        assert_eq!((t3.rows.len(), t3.cols.len(), t3.cells[0].len()), (1, 3, 3));
        assert!(t3.merges.is_empty(), "the merge lost its first column");
    }

    #[test]
    fn master_layers_show_on_every_page() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        e.apply(Command::AddPage { width: 100.0, height: 100.0 }).unwrap();
        let logo = e.apply(Command::AddShape { page: 0, layer: 0, shape: rect(5.0) }).unwrap()[0];
        e.apply(Command::MoveToMaster { id: logo }).unwrap();
        assert!(e.doc.shapes().all(|s| s.id != logo) && e.doc.master[0].shapes.len() == 1);
        // Still editable on the master layer.
        assert!(e.doc.find(logo).is_some());
        e.apply(Command::SetFill { id: logo, fill: Fill::Solid(Color::BLACK) }).unwrap();
        e.apply(Command::DeleteShape { id: logo }).unwrap();
        assert!(e.doc.master[0].shapes.is_empty());
        e.undo();
        e.undo();
        assert!(composed(&e.doc, 1).drawn().iter().any(|(_, s)| s.id == logo), "on page 2 too");
        // A page number on the master layer reads right on each page.
        let n = e.apply(Command::InsertPageNumber { page: 0, layer: 0, at: Point::new(50.0, 90.0), template: "{page}/{pages}".into(), font: "Arial".into(), size: 8.0 }).unwrap()[0];
        e.apply(Command::MoveToMaster { id: n }).unwrap();
        let text_on = |p: usize| composed(&e.doc, p).layers.iter().flat_map(|l| &l.shapes).find_map(|s| match &s.geometry {
            Geometry::Text { text, .. } if s.id == n => Some(text.clone()),
            _ => None,
        });
        assert_eq!((text_on(0).as_deref(), text_on(1).as_deref()), (Some("1/2"), Some("2/2")));
        e.apply(Command::MoveFromMaster { id: logo, page: 1, layer: 0 }).unwrap();
        assert!(e.doc.pages[1].layers[0].shapes.iter().any(|s| s.id == logo));
    }

    #[test]
    fn tables_from_and_to_text() {
        let cells = crate::merge::parse_csv("Name,Qty\nBolt,\"1,200\"\nNut,40\n");
        let t = Table::from_cells(0, cells, "Arial", 10.0);
        assert_eq!((t.rows.len(), t.cols.len()), (3, 2));
        assert_eq!(t.cells[1][1], "1,200");
        assert_eq!(t.to_text(','), "Name,Qty\nBolt,\"1,200\"\nNut,40");
        assert_eq!(t.to_text('\t'), "Name\tQty\nBolt\t1,200\nNut\t40");
        let mut e = crate::Engine::new(crate::Document::default());
        let id = e.apply(Command::InsertTable { page: 0, layer: 0, at: Point::new(20.0, 20.0), table: t, instead: None }).unwrap()[0];
        assert_eq!(e.doc.tables[0].id, id);
        assert!(e.doc.find(id).unwrap().bbox().width() > 40.0);
    }

    #[test]
    fn pictures_fit_their_cells() {
        // A 2 x 1 table, 100 x 40: each cell 50 x 40; a 4:1 picture in cell (0, 1), margins 5.
        let mut t = Table::new(1, 1, 2, 100.0, 40.0, "Arial");
        t.margin = Some(5.0);
        t.images.push(CellImage { row: 0, col: 1, w: 400.0, h: 100.0, png: std::sync::Arc::from(&[0u8][..]) });
        let pic = t.draw().into_iter().find(|s| matches!(s.geometry, Geometry::Image { .. })).unwrap();
        let b = pic.bbox();
        assert!((b.width() - 40.0).abs() < 1e-9 && (b.height() - 10.0).abs() < 1e-9 && (b.center().x - 75.0).abs() < 1e-9);
        t.delete_col(1);
        assert!(t.images.is_empty());
    }

    #[test]
    fn cell_fills_over_the_header() {
        let mut t = Table::new(1, 2, 2, 100.0, 40.0, "Arial");
        let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        t.header = Some(Color::cmyk(0.0, 0.0, 0.0, 0.2));
        t.fills.push((0, 1, red));
        let frames: Vec<Fill> = t.draw().into_iter().filter(|s| matches!(s.geometry, Geometry::Rect { .. })).map(|s| s.fill).collect();
        assert_eq!(frames, vec![Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 0.2)), Fill::Solid(red), Fill::None, Fill::None]);
    }}
