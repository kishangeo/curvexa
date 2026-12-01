//! Text file import: plain text (UTF-8 or UTF-16 with a byte-order mark,
//! else Windows-1252) and RTF (the text, paragraphs and tabs; formatting is
//! left behind).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

/// The text of a .txt file.
pub fn plain(bytes: &[u8]) -> String {
    let s = if let Some(b) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(b).into_owned()
    } else if let Some(b) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else if let Some(b) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else {
        match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => bytes.iter().map(|&b| cp1252(b)).collect(),
        }
    };
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// Windows-1252 to Unicode (the 0x80-0x9F block differs from Latin-1).
fn cp1252(b: u8) -> char {
    const HI: [u16; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
    ];
    if (0x80..0xA0).contains(&b) { char::from_u32(HI[(b - 0x80) as usize] as u32).unwrap_or('?') } else { b as char }
}

/// The text of an RTF document.
/// The text of a Word document (.docx): paragraphs on lines, tabs and line breaks kept.
pub fn docx(bytes: &[u8]) -> Result<String, String> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a Word document: {e}"))?;
    let mut xml = String::new();
    zip.by_name("word/document.xml").map_err(|e| format!("not a Word document: {e}"))?.read_to_string(&mut xml).map_err(|e| e.to_string())?;
    let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
    let mut out: Vec<String> = vec![];
    for p in doc.descendants().filter(|n| n.tag_name().name() == "p") {
        let mut line = String::new();
        for n in p.descendants() {
            match n.tag_name().name() {
                "t" => line.push_str(n.text().unwrap_or("")),
                "tab" if n.parent().is_some_and(|r| r.tag_name().name() == "r") => line.push('\t'),
                "br" | "cr" => line.push('\n'),
                _ => {}
            }
        }
        out.push(line);
    }
    Ok(out.join("\n").trim_end().to_string())
}

/// The first worksheet of an Excel workbook (.xlsx) as rows of cell text
/// (numbers as stored; formulas give their last computed value).
pub fn xlsx_cells(bytes: &[u8]) -> Result<Vec<Vec<String>>, String> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not an Excel workbook: {e}"))?;
    let mut read = |name: &str| -> Option<String> {
        let mut s = String::new();
        zip.by_name(name).ok()?.read_to_string(&mut s).ok()?;
        Some(s)
    };
    let shared_xml = read("xl/sharedStrings.xml").unwrap_or_default();
    let sheet_xml = read("xl/worksheets/sheet1.xml").ok_or("the workbook has no first worksheet")?;
    let text_of = |n: roxmltree::Node| n.descendants().filter(|d| d.tag_name().name() == "t").filter_map(|d| d.text()).collect::<String>();
    let shared: Vec<String> = if shared_xml.is_empty() {
        vec![]
    } else {
        let d = roxmltree::Document::parse(&shared_xml).map_err(|e| e.to_string())?;
        d.root_element().children().filter(|n| n.tag_name().name() == "si").map(text_of).collect()
    };
    let d = roxmltree::Document::parse(&sheet_xml).map_err(|e| e.to_string())?;
    let mut rows: Vec<Vec<String>> = vec![];
    for row in d.descendants().filter(|n| n.tag_name().name() == "row") {
        let r = row.attribute("r").and_then(|v| v.parse::<usize>().ok()).unwrap_or(rows.len() + 1).max(1) - 1;
        if rows.len() <= r {
            rows.resize(r + 1, vec![]);
        }
        let mut next_col = 0;
        for c in row.children().filter(|n| n.tag_name().name() == "c") {
            // Column from the reference's letters (A = 0, Z = 25, AA = 26 ...).
            let col = c.attribute("r").map(|a| a.chars().take_while(|ch| ch.is_ascii_alphabetic()).fold(0usize, |n, ch| n * 26 + (ch.to_ascii_uppercase() as usize - 'A' as usize + 1)) - 1).unwrap_or(next_col);
            next_col = col + 1;
            let v = c.children().find(|n| n.tag_name().name() == "v").and_then(|n| n.text()).unwrap_or("");
            let value = match c.attribute("t") {
                Some("s") => v.parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
                Some("inlineStr") => c.children().find(|n| n.tag_name().name() == "is").map(text_of).unwrap_or_default(),
                Some("b") => if v == "1" { "TRUE".into() } else { "FALSE".into() },
                _ => v.to_string(),
            };
            let row = &mut rows[r];
            if row.len() <= col {
                row.resize(col + 1, String::new());
            }
            row[col] = value;
        }
    }
    Ok(rows)
}
pub fn rtf(src: &str) -> Result<String, String> {
    if !src.trim_start().starts_with("{\\rtf") {
        return Err("not an RTF file".into());
    }
    let b: Vec<char> = src.chars().collect();
    let mut out = String::new();
    // Groups whose text is not shown (font tables, pictures, ...): skip by depth.
    let mut depth = 0i32;
    let mut skip_from: Option<i32> = None;
    let mut uc_skip = 1usize;
    let mut pending_skip = 0usize;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            '{' => {
                depth += 1;
                i += 1;
            }
            '}' => {
                if skip_from == Some(depth) {
                    skip_from = None;
                }
                depth -= 1;
                i += 1;
            }
            '\\' => {
                i += 1;
                let Some(&n) = b.get(i) else { break };
                if n.is_ascii_alphabetic() {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word: String = b[start..i].iter().collect();
                    let ns = i;
                    if i < b.len() && (b[i] == '-' || b[i].is_ascii_digit()) {
                        i += 1;
                        while i < b.len() && b[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    let arg: Option<i32> = (i > ns).then(|| b[ns..i].iter().collect::<String>().parse().ok()).flatten();
                    if i < b.len() && b[i] == ' ' {
                        i += 1;
                    }
                    if skip_from.is_some() {
                        continue;
                    }
                    match word.as_str() {
                        "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header" | "footer" | "footnote" | "object" | "listtable" | "listoverridetable" | "themedata" | "colorschememapping" | "datastore" | "latentstyles" | "generator" | "rsidtbl" | "xmlnstbl" => skip_from = Some(depth),
                        "par" | "line" | "sect" | "page" => out.push('\n'),
                        "tab" => out.push('\t'),
                        "emdash" => out.push('—'),
                        "endash" => out.push('–'),
                        "bullet" => out.push('•'),
                        "lquote" => out.push('‘'),
                        "rquote" => out.push('’'),
                        "ldblquote" => out.push('“'),
                        "rdblquote" => out.push('”'),
                        "uc" => uc_skip = arg.unwrap_or(1).max(0) as usize,
                        "u" => {
                            let v = arg.unwrap_or(0);
                            let code = if v < 0 { (v + 65536) as u32 } else { v as u32 };
                            out.extend(char::from_u32(code));
                            pending_skip = uc_skip;
                        }
                        _ => {}
                    }
                } else if n == '\'' {
                    // \'hh: a Windows-1252 byte.
                    let hex: String = b.get(i + 1..i + 3).unwrap_or(&[]).iter().collect();
                    i += 3;
                    if skip_from.is_none() {
                        if pending_skip > 0 {
                            pending_skip -= 1;
                        } else if let Ok(v) = u8::from_str_radix(&hex, 16) {
                            out.push(cp1252(v));
                        }
                    }
                } else if n == '*' {
                    // \* marks a group to ignore when its keyword is not known.
                    skip_from = skip_from.or(Some(depth));
                    i += 1;
                } else {
                    if skip_from.is_none() && matches!(n, '\\' | '{' | '}') {
                        out.push(n);
                    } else if skip_from.is_none() && n == '~' {
                        out.push('\u{A0}');
                    }
                    i += 1;
                }
            }
            '\r' | '\n' => i += 1,
            _ => {
                if skip_from.is_none() {
                    if pending_skip > 0 {
                        pending_skip -= 1;
                    } else {
                        out.push(c);
                    }
                }
                i += 1;
            }
        }
    }
    Ok(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_encodings() {
        assert_eq!(plain(b"a\r\nb"), "a\nb");
        assert_eq!(plain(&[0xEF, 0xBB, 0xBF, b'x']), "x");
        assert_eq!(plain(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(plain(&[0x93, b'q', 0x94]), "“q”", "Windows-1252 quotes");
    }

    #[test]
    fn rtf_text() {
        let src = r"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\colortbl;\red0\green0\blue0;}\f0\fs24 Fusion \b crust\b0\par Olivine\tab Pyroxene \'e9t\'e9 \u8212? end\par{\*\generator Word}}";
        assert_eq!(rtf(src).unwrap(), "Fusion crust\nOlivine\tPyroxene été — end");
        assert!(rtf("plain").is_err());
    }

    #[test]
    fn reads_word_paragraphs() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve"> world</w:t></w:r></w:p><w:p><w:r><w:t>Line two</w:t><w:br/><w:t>after break</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
        z.finish().unwrap();
        assert_eq!(docx(buf.get_ref()).unwrap(), "Hello\t world\nLine two\nafter break");
    }

    #[test]
    fn reads_excel_cells() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("xl/sharedStrings.xml", o).unwrap();
        z.write_all(br#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>Sample</t></si><si><r><t>Fe</t></r><r><t>O</t></r></si></sst>"#).unwrap();
        z.start_file("xl/worksheets/sheet1.xml", o).unwrap();
        z.write_all(br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row r="3"><c r="A3"><v>12.5</v></c><c r="B3" t="inlineStr"><is><t>rim</t></is></c><c r="C3" t="b"><v>1</v></c></row></sheetData></worksheet>"#).unwrap();
        z.finish().unwrap();
        let cells = xlsx_cells(buf.get_ref()).unwrap();
        assert_eq!(cells, vec![vec!["Sample".to_string(), String::new(), "FeO".into()], vec![], vec!["12.5".into(), "rim".into(), "TRUE".into()]]);
    }}
