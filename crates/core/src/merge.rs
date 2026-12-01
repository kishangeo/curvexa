//! Print merge: one copy of the document per record of a CSV file, with
//! «Field» or {{Field}} in text replaced by the record's value, and {{#}} by
//! the record number (serial numbers).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::{Document, Geometry, Shape};

/// Rows of a CSV text (RFC 4180: quotes, doubled quotes, commas and newlines inside quotes).
/// Semicolon- and tab-separated files are recognised by their first line.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let first = text.lines().next().unwrap_or("");
    let sep = [',', ';', '\t'].into_iter().max_by_key(|c| first.matches(*c).count()).unwrap_or(',');
    let (mut rows, mut row, mut cell, mut quoted) = (vec![], vec![], String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (c, false) if c == sep => row.push(std::mem::take(&mut cell)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            (c, _) => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    rows
}

fn fill_in(text: &str, fields: &[(String, String)], serial: usize) -> String {
    let mut out = text.replace("{{#}}", &serial.to_string()).replace("«#»", &serial.to_string());
    for (k, v) in fields {
        out = out.replace(&format!("{{{{{k}}}}}"), v).replace(&format!("«{k}»"), v);
    }
    out
}

fn merge_shape(s: &mut Shape, fields: &[(String, String)], serial: usize, next: &mut u64) {
    s.id = *next;
    *next += 1;
    match &mut s.geometry {
        Geometry::Text { text, spans, .. } => {
            *text = fill_in(text, fields, serial);
            spans.iter_mut().for_each(|sp| sp.text = fill_in(&sp.text, fields, serial));
            if !spans.is_empty() {
                *text = crate::text::plain(spans);
            }
        }
        Geometry::Group(kids) => kids.iter_mut().for_each(|k| merge_shape(k, fields, serial, next)),
        _ => {}
    }
}

/// The document repeated once per data row of `rows` (the first row names the fields).
// Limitation: fields are replaced in text only (not in images), and a placeholder split across
// two differently styled runs is not found.
pub fn merge(doc: &Document, rows: &[Vec<String>]) -> Result<Document, String> {
    let (head, data) = rows.split_first().ok_or("the data file is empty")?;
    if data.is_empty() {
        return Err("the data file has field names but no records".into());
    }
    let mut out = doc.clone();
    out.pages.clear();
    let mut next = 1;
    for (n, row) in data.iter().enumerate() {
        let fields: Vec<(String, String)> = head.iter().map(|h| h.trim().to_string()).zip(row.iter().cloned().chain(std::iter::repeat(String::new()))).collect();
        for page in &doc.pages {
            let mut p = page.clone();
            for l in &mut p.layers {
                for s in &mut l.shapes {
                    merge_shape(s, &fields, n + 1, &mut next);
                }
            }
            out.pages.push(p);
        }
    }
    out.next_id = next;
    Ok(out)
}

/// The placeholders a document uses (to show which fields it expects).
pub fn placeholders(doc: &Document) -> Vec<String> {
    let mut out = vec![];
    for s in doc.shapes() {
        if let Geometry::Text { text, .. } = &s.geometry {
            for (open, close) in [("{{", "}}"), ("«", "»")] {
                let mut rest = text.as_str();
                while let Some(a) = rest.find(open) {
                    let after = &rest[a + open.len()..];
                    let Some(b) = after.find(close) else { break };
                    let name = after[..b].to_string();
                    if !out.contains(&name) {
                        out.push(name);
                    }
                    rest = &after[b + close.len()..];
                }
            }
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
    fn csv_and_merge() {
        let rows = parse_csv("Name;Sample\n\"Tiwari, K.\";\"Shergotty \"\"A\"\"\"\nRao;Zagami\n");
        assert_eq!(rows, [vec!["Name", "Sample"], vec!["Tiwari, K.", "Shergotty \"A\""], vec!["Rao", "Zagami"]]);
        let mut e = Engine::new(Document::new(200.0, 100.0));
        let t = Shape::new(Geometry::Text { text: "{{#}}. «Name» — {{Sample}}".into(), font: "Arial".into(), size: 12.0, spans: vec![], align: Default::default(), wrap: None, para: Default::default() }, Affine::IDENTITY);
        e.apply(Command::AddShape { page: 0, layer: 0, shape: t }).unwrap();
        assert_eq!(placeholders(&e.doc), ["#", "Sample", "Name"]);
        let m = merge(&e.doc, &rows).unwrap();
        assert_eq!(m.pages.len(), 2);
        let text = |p: usize| match &m.pages[p].layers[0].shapes[0].geometry {
            Geometry::Text { text, .. } => text.clone(),
            _ => unreachable!(),
        };
        assert_eq!(text(0), "1. Tiwari, K. — Shergotty \"A\"");
        assert_eq!(text(1), "2. Rao — Zagami");
        assert!(merge(&e.doc, &rows[..1]).is_err());
    }
}
