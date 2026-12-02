//! Symbols (Symbol Manager, libraries), master layers, and tables (the Table
//! tool and the table editor).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{App, MM};
use curvexa_core::library::{Symbol, Table};
use curvexa_core::{Color, Command, Geometry, Shape, ShapeId};
use eframe::egui::{self, DragValue};
use kurbo::{Point, Rect};

pub struct LibraryState {
    pub symbols: bool,
    new_name: String,
    /// The table editor's merge range (rows and columns).
    merge: (usize, usize, usize, usize),
    /// The colour for Fill in the table editor.
    cell_fill: Color,
}

impl Default for LibraryState {
    fn default() -> Self {
        LibraryState { symbols: false, new_name: String::new(), merge: (1, 1, 1, 1), cell_fill: Color::cmyk(0.0, 0.0, 0.2, 0.0) }
    }
}

impl App {
    fn table_of_selection(&self) -> Option<Table> {
        let id = *self.sel.first()?;
        self.engine.doc.tables.iter().find(|t| t.id == id).cloned()
    }

    pub fn library_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Symbol", |ui| {
            if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("New Symbol")).on_hover_text("The selected objects become a symbol, used here and wherever you insert it").clicked() {
                let made = self.apply(Command::CreateSymbol { name: String::new(), ids: self.sel.clone() });
                if let Some(&inst) = made.get(1) {
                    self.sel = vec![inst];
                }
            }
            let is_inst = self.sel.iter().any(|id| self.engine.doc.symbol_uses.iter().any(|u| u.1 == *id));
            if ui.add_enabled(is_inst, egui::Button::new("Revert to Objects")).on_hover_text("The instance becomes an ordinary group").clicked() {
                let cmd = self.each(|id| Command::BreakSymbol { id });
                self.apply(cmd);
            }
            if ui.button("Symbol Manager...").clicked() {
                self.library.symbols = true;
            }
        });
        ui.menu_button("Table", |ui| self.table_menu(ui));
        if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Move to Master Layer")).on_hover_text("Shown on every page, beneath its own layers (headers, logos, page numbers)").clicked() {
            let cmd = self.each(|id| Command::MoveToMaster { id });
            self.apply(cmd);
            self.sel.clear();
        }
    }

    fn table_menu(&mut self, ui: &mut egui::Ui) {
        let doc = &self.engine.doc;
        let text = self.sel.first().and_then(|&id| match &doc.find(id)?.geometry {
            Geometry::Text { text, .. } => Some((id, text.clone())),
            _ => None,
        });
        if ui.add_enabled(text.is_some(), egui::Button::new("Convert Text to Table")).on_hover_text("Lines become rows; tabs (or else commas) part the cells").clicked() {
            let (id, s) = text.unwrap();
            let s = s.replace(['\u{0085}', '\u{2028}'], "\n");
            let cells = if s.contains('\t') { s.lines().map(|l| l.split('\t').map(str::to_string).collect()).collect() } else { curvexa_core::merge::parse_csv(&s) };
            self.replace_with_table(Some(id), cells);
        }
        let table = self.table_of_selection();
        if ui.add_enabled(table.is_some(), egui::Button::new("Convert Table to Text")).on_hover_text("One line per row, cells parted by tabs").clicked() {
            let t = table.unwrap();
            if let (Some(b), Some((page, layer))) = (self.engine.doc.find(t.id).map(|s| s.bbox()), self.locate(t.id)) {
                let mut s = Shape::new(Geometry::Text { text: t.to_text('\t'), font: t.font.clone(), size: t.size, spans: vec![], align: curvexa_core::text::Align::Left, wrap: None, para: Default::default() }, kurbo::Affine::translate((b.x0, b.y0 + t.size)));
                s.stroke = None;
                let made = self.apply(Command::Batch(vec![Command::DeleteShape { id: t.id }, Command::AddShape { page, layer, shape: s }]));
                self.sel = made;
            }
        }
        if ui.button("Import Table...").on_hover_text("From a CSV or tab-separated file, or the first sheet of an Excel workbook").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("Tables", &["csv", "tsv", "txt", "xlsx"]).pick_file() {
                let excel = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx"));
                match std::fs::read(&p) {
                    Ok(b) if excel => match curvexa_io::text_import::xlsx_cells(&b) {
                        Ok(cells) => self.replace_with_table(None, cells),
                        Err(e) => self.status = e,
                    },
                    Ok(b) => {
                        let s = curvexa_io::text_import::plain(&b);
                        let cells = if s.contains('\t') { s.lines().map(|l| l.split('\t').map(str::to_string).collect()).collect() } else { curvexa_core::merge::parse_csv(&s) };
                        self.replace_with_table(None, cells);
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
        }
    }

    /// A table of `cells` where `old` was (it goes), or at the page's top left.
    fn replace_with_table(&mut self, old: Option<ShapeId>, cells: Vec<Vec<String>>) {
        let size = old.and_then(|id| match self.engine.doc.find(id)?.geometry {
            Geometry::Text { size, .. } => Some(size),
            _ => None,
        }).unwrap_or(10.0);
        let at = old.and_then(|id| self.engine.doc.find(id)).map_or(Point::new(36.0, 36.0), |s| s.bbox().origin());
        let (page, layer) = old.and_then(|id| self.locate(id)).unwrap_or((self.page, self.layer));
        let table = Table::from_cells(0, cells, &self.font, size);
        let mut cmds: Vec<Command> = old.map(|id| Command::DeleteShape { id }).into_iter().collect();
        cmds.push(Command::InsertTable { page, layer, at, table });
        let made = self.apply(Command::Batch(cmds));
        if let Some(&id) = made.first() {
            self.sel = vec![id];
        }
    }

    /// The Objects docker's master-layer section.
    pub fn master_docker(&mut self, ui: &mut egui::Ui) {
        if self.engine.doc.master.is_empty() {
            return;
        }
        ui.separator();
        ui.label(egui::RichText::new("Master layer (every page)").strong());
        let items: Vec<(ShapeId, &'static str)> = self.engine.doc.master.iter().flat_map(|l| &l.shapes).map(|s| (s.id, s.geometry.kind_name())).collect();
        for (id, kind) in items {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(format!("{kind} #{id}"));
                if ui.small_button("To this page").clicked() {
                    self.apply(Command::MoveFromMaster { id, page: self.page, layer: self.layer });
                }
            });
        }
    }

    pub fn library_windows(&mut self, ctx: &egui::Context) {
        self.symbols_window(ctx);
        self.table_window(ctx);
    }

    fn symbols_window(&mut self, ctx: &egui::Context) {
        let mut open = self.library.symbols;
        let mut cmds = vec![];
        crate::ui_style::window("Symbol Manager").open(&mut open).default_width(320.0).show(ctx, |ui| {
            let doc = &self.engine.doc;
            if doc.symbols.is_empty() {
                ui.weak("No symbols yet: select objects and use Object > Symbol > New Symbol.");
            }
            for s in &doc.symbols {
                let uses = doc.symbol_uses.iter().filter(|u| u.0 == s.id).count();
                ui.horizontal(|ui| {
                    let mut name = s.name.clone();
                    if ui.add(egui::TextEdit::singleline(&mut name).desired_width(110.0)).lost_focus() && name != s.name {
                        cmds.push(Command::RenameSymbol { symbol: s.id, name });
                    }
                    ui.weak(format!("{uses} in use"));
                    if ui.small_button("Insert").on_hover_text("In the middle of the page").clicked() {
                        let pg = &doc.pages[self.page];
                        let (w, h) = s.shapes.iter().map(|x| x.bbox()).reduce(|a, b| a.union(b)).map_or((0.0, 0.0), |b| (b.width(), b.height()));
                        cmds.push(Command::InsertSymbol { symbol: s.id, page: self.page, layer: self.layer, at: Point::new((pg.width - w) / 2.0, (pg.height - h) / 2.0) });
                    }
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Update").small()).on_hover_text("Its contents become copies of the selected objects; every instance changes").clicked() {
                        cmds.push(Command::UpdateSymbol { symbol: s.id, ids: self.sel.clone() });
                    }
                    if ui.add_enabled(uses == 0, egui::Button::new("Delete").small()).clicked() {
                        cmds.push(Command::DeleteSymbol { symbol: s.id });
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.library.new_name).on_hover_text("Name for a new symbol");
                if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("New from Selection")).clicked() {
                    cmds.push(Command::CreateSymbol { name: std::mem::take(&mut self.library.new_name), ids: self.sel.clone() });
                }
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(!doc.symbols.is_empty(), egui::Button::new("Export Library...")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa symbols", &["cvxsym"]).set_file_name("symbols.cvxsym").save_file() {
                        let _ = std::fs::write(p, serde_json::to_string_pretty(&doc.symbols).unwrap());
                    }
                }
                if ui.button("Import Library...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Curvexa symbols", &["cvxsym"]).pick_file() {
                        match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str::<Vec<Symbol>>(&s).map_err(|e| e.to_string())) {
                            Ok(symbols) => cmds.push(Command::ImportSymbols { symbols }),
                            Err(e) => self.status = e,
                        }
                    }
                }
            });
        });
        if !cmds.is_empty() {
            let made = self.apply(Command::Batch(cmds));
            if let Some(&last) = made.last().filter(|_| made.len() >= 1) {
                if self.engine.doc.find(last).is_some() {
                    self.sel = vec![last];
                }
            }
        }
        self.library.symbols = open;
    }

    /// The Table tool's table for a drag over `r`.
    pub fn add_table(&mut self, r: Rect) {
        if r.width() < 5.0 || r.height() < 5.0 {
            return;
        }
        let made = self.apply(Command::AddTable { page: self.page, layer: self.layer, at: r.origin(), rows: 3, cols: 3, w: r.width(), h: r.height(), font: self.font.clone() });
        if !made.is_empty() {
            self.sel = made;
        }
    }

    fn table_window(&mut self, ctx: &egui::Context) {
        let Some(mut t) = self.table_of_selection() else { return };
        let before = t.clone();
        let mut open = true;
        crate::ui_style::window("Table").default_width(420.0).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{} rows × {} columns", t.rows.len(), t.cols.len()));
                if ui.button("+ Row").clicked() {
                    let n = t.rows.len();
                    t.insert_row(n);
                }
                if ui.button("− Row").clicked() {
                    let n = t.rows.len() - 1;
                    t.delete_row(n);
                }
                if ui.button("+ Column").clicked() {
                    let n = t.cols.len();
                    t.insert_col(n);
                }
                if ui.button("− Column").clicked() {
                    let n = t.cols.len() - 1;
                    t.delete_col(n);
                }
            });
            egui::ScrollArea::both().max_height(260.0).show(ui, |ui| {
                egui::Grid::new("cells").striped(true).show(ui, |ui| {
                    for r in 0..t.rows.len() {
                        for c in 0..t.cols.len() {
                            ui.add(egui::TextEdit::singleline(&mut t.cells[r][c]).desired_width(80.0));
                        }
                        ui.end_row();
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Text size");
                ui.add(DragValue::new(&mut t.size).range(4.0..=72.0).suffix(" pt"));
                ui.label("Border");
                ui.add(DragValue::new(&mut t.border_width).range(0.0..=10.0).speed(0.05).suffix(" pt"));
                let mut head = t.header.is_some();
                if ui.checkbox(&mut head, "Header row").changed() {
                    t.header = head.then_some(Color::cmyk(0.0, 0.0, 0.0, 0.15));
                }
            });
            ui.horizontal(|ui| {
                let m = &mut self.library.merge;
                ui.label("Merge rows");
                ui.add(DragValue::new(&mut m.0).range(1..=t.rows.len()));
                ui.label("to");
                ui.add(DragValue::new(&mut m.2).range(1..=t.rows.len()));
                ui.label("columns");
                ui.add(DragValue::new(&mut m.1).range(1..=t.cols.len()));
                ui.label("to");
                ui.add(DragValue::new(&mut m.3).range(1..=t.cols.len()));
                if ui.button("Merge").clicked() {
                    t.merge(m.0.max(1) - 1, m.1.max(1) - 1, m.2.max(1) - 1, m.3.max(1) - 1);
                }
                if ui.button("Unmerge All").clicked() {
                    t.merges.clear();
                }
            });
            ui.horizontal(|ui| {
                let m = self.library.merge;
                ui.label("Those cells' background");
                crate::edit_ui::cmyk_edit(ui, &mut self.library.cell_fill);
                let cells = (m.0.max(1) - 1..m.2.max(1)).flat_map(|r| (m.1.max(1) - 1..m.3.max(1)).map(move |c| (r, c)));
                let cells: Vec<(usize, usize)> = cells.filter(|&(r, c)| r < t.rows.len() && c < t.cols.len()).collect();
                if ui.button("Fill").clicked() {
                    t.fills.retain(|f| !cells.contains(&(f.0, f.1)));
                    t.fills.extend(cells.iter().map(|&(r, c)| (r, c, self.library.cell_fill)));
                }
                if ui.button("Clear").clicked() {
                    t.fills.retain(|f| !cells.contains(&(f.0, f.1)));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Even sizes:");
                let (w, h) = t.size();
                if ui.button("Columns").clicked() {
                    let n = t.cols.len() as f64;
                    t.cols.iter_mut().for_each(|c| *c = w / n);
                }
                if ui.button("Rows").clicked() {
                    let n = t.rows.len() as f64;
                    t.rows.iter_mut().for_each(|r| *r = h / n);
                }
                ui.weak(format!("{:.1} × {:.1} mm", w / MM, h / MM));
            });
        });
        if t != before {
            // Typing in a cell: one undo step for a run of changes to the same table.
            let typing = ctx.memory(|m| m.focused().is_some());
            let cmd = Command::SetTable { table: t };
            let r = if typing && self.engine.history().0.last().is_some_and(|l| l == "Set table") { self.engine.amend(cmd) } else { self.engine.apply(cmd) };
            if let Err(e) = r {
                self.status = e;
            }
        }
        if !open {
            self.sel.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Tool;

    #[test]
    fn table_tool_and_symbol_menu() {
        let mut app = App::default();
        app.tool = Tool::Table;
        app.add_table(Rect::new(10.0, 10.0, 310.0, 100.0));
        assert_eq!(app.engine.doc.tables.len(), 1);
        let t = app.table_of_selection().unwrap();
        assert_eq!((t.rows.len(), t.cols.len()), (3, 3));
        // The table as a symbol? No: but any objects can be.
        app.apply(Command::CreateSymbol { name: "Box".into(), ids: app.sel.clone() });
        assert_eq!(app.engine.doc.symbols.len(), 1);
    }
}
