//! Text > Encode: text that arrived in the wrong code page (é shown as Ã©,
//! Cyrillic shown as accented Latin ...) read again in the right one.
//! Windows' own code-page tables do the conversion.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::App;
use curvexa_core::{Command, Geometry};
use eframe::egui;

/// Code pages offered: (Windows code page, name).
pub const PAGES: [(u32, &str); 13] = [
    (65001, "Unicode (UTF-8)"),
    (1250, "Central European (Windows 1250)"),
    (1251, "Cyrillic (Windows 1251)"),
    (1252, "Western European (Windows 1252)"),
    (1253, "Greek (Windows 1253)"),
    (1254, "Turkish (Windows 1254)"),
    (1255, "Hebrew (Windows 1255)"),
    (1256, "Arabic (Windows 1256)"),
    (1257, "Baltic (Windows 1257)"),
    (932, "Japanese (Shift-JIS)"),
    (936, "Chinese Simplified (GBK)"),
    (949, "Korean"),
    (950, "Chinese Traditional (Big5)"),
];

/// The text's characters taken as the bytes they were read from (Western
/// European, as wrongly decoded text usually was), then read as `page`.
/// None when the text was not Western European to begin with.
pub fn reencode(s: &str, page: u32) -> Option<String> {
    let bytes = to_1252(s)?;
    from_page(&bytes, page)
}

/// Windows 1252 bytes of `s` (Latin-1 for the characters 1252 lacks).
fn to_1252(s: &str) -> Option<Vec<u8>> {
    // The 1252 characters in 0x80..0x9F, by byte.
    const HIGH: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ'];
    s.chars()
        .map(|c| match HIGH.iter().position(|&h| h == c) {
            Some(i) => Some(0x80 + i as u8),
            None => u8::try_from(c as u32).ok(),
        })
        .collect()
}

fn from_page(bytes: &[u8], page: u32) -> Option<String> {
    if page == 65001 {
        return String::from_utf8(bytes.to_vec()).ok();
    }
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::{MultiByteToWideChar, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
        if bytes.is_empty() {
            return Some(String::new());
        }
        let n = unsafe { MultiByteToWideChar(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) };
        if n <= 0 {
            return None;
        }
        let mut wide = vec![0u16; n as usize];
        unsafe { MultiByteToWideChar(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide)) };
        String::from_utf16(&wide).ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (bytes, page);
        None
    }
}

impl App {
    pub fn encode_window(&mut self, ctx: &egui::Context) {
        let Some(mut pick) = self.extras.encode else { return };
        let texts: Vec<(curvexa_core::ShapeId, String)> = self
            .sel
            .iter()
            .filter_map(|&id| self.engine.doc.find(id))
            .filter_map(|s| match &s.geometry {
                Geometry::Text { text, .. } => Some((s.id, text.clone())),
                _ => None,
            })
            .collect();
        let (mut open, mut apply) = (true, false);
        crate::ui_style::window("Encode").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label("The text was really written in:");
            egui::ComboBox::from_id_salt("codepage").selected_text(PAGES[pick].1).width(260.0).show_ui(ui, |ui| {
                for (i, (_, name)) in PAGES.iter().enumerate() {
                    ui.selectable_value(&mut pick, i, *name);
                }
            });
            match texts.first() {
                Some((_, t)) => {
                    let short: String = t.chars().take(60).collect();
                    ui.label(format!("Now: {short}"));
                    match reencode(&short, PAGES[pick].0) {
                        Some(r) => drop(ui.label(egui::RichText::new(format!("Becomes: {r}")).strong())),
                        None => drop(ui.weak("This text cannot be read that way.")),
                    }
                }
                None => drop(ui.weak("Select text objects.")),
            }
            apply = ui.add_enabled(!texts.is_empty(), egui::Button::new("Apply")).clicked();
        });
        if apply {
            let page = PAGES[pick].0;
            let doc = &self.engine.doc;
            let cmds: Vec<Command> = texts
                .iter()
                .filter_map(|(id, t)| {
                    reencode(t, page)?;
                    let geometry = curvexa_core::edit::map_runs(&doc.find(*id)?.geometry, |run| reencode(run, page).unwrap_or_else(|| run.to_string()))?;
                    Some(Command::SetGeometry { id: *id, geometry })
                })
                .collect();
            self.status = format!("{} text object(s) read again as {}", cmds.len(), PAGES[pick].1);
            self.apply(Command::Batch(cmds));
        }
        self.extras.encode = open.then_some(pick);
    }
}

#[cfg(test)]
mod tests {
    use super::reencode;

    #[test]
    fn mojibake_reads_back() {
        // "café" saved as UTF-8 and opened as Western European.
        assert_eq!(reencode("cafÃ©", 65001).as_deref(), Some("café"));
        // Russian "Мир" saved in Windows 1251 and opened as Western European.
        #[cfg(windows)]
        assert_eq!(reencode("Ìèð", 1251).as_deref(), Some("Мир"));
        assert!(reencode("Мир", 1251).is_none());
    }
}
