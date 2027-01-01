//! Finishing touches on exported PDFs: a bookmark per page, and password
//! protection (AES-256) with what readers may do without the owner password.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use lopdf::{Bookmark, EncryptionState, EncryptionVersion, Object, Permissions};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Passwords and permissions. An empty user password opens without asking but
/// still enforces the permissions; an empty owner password gets a random one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Security {
    pub user: String,
    pub owner: String,
    pub print: bool,
    pub copy: bool,
    pub modify: bool,
}

/// `pdf` with an outline holding one bookmark per page (`titles`, in page
/// order; none when empty) and, with `security`, encrypted.
pub fn finish(pdf: &[u8], titles: &[String], security: Option<&Security>) -> Result<Vec<u8>, String> {
    let mut doc = lopdf::Document::load_mem(pdf).map_err(|e| e.to_string())?;
    if !titles.is_empty() {
        let pages: Vec<_> = doc.get_pages().into_values().collect();
        for (title, page) in titles.iter().zip(pages) {
            doc.add_bookmark(Bookmark::new(title.clone(), [0.0, 0.0, 0.0], 0, page), None);
        }
        if let Some(outline) = doc.build_outline() {
            let cat = doc.catalog_mut().map_err(|e| e.to_string())?;
            cat.set("Outlines", Object::Reference(outline));
            cat.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
        }
    }
    if let Some(s) = security {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| e.to_string())?;
        let owner = if s.owner.is_empty() {
            let mut r = [0u8; 16];
            getrandom::fill(&mut r).map_err(|e| e.to_string())?;
            r.iter().map(|b| format!("{b:02x}")).collect()
        } else {
            s.owner.clone()
        };
        let mut perms = Permissions::COPYABLE_FOR_ACCESSIBILITY;
        if s.print {
            perms |= Permissions::PRINTABLE | Permissions::PRINTABLE_IN_HIGH_QUALITY;
        }
        if s.copy {
            perms |= Permissions::COPYABLE;
        }
        if s.modify {
            perms |= Permissions::MODIFIABLE | Permissions::ANNOTABLE | Permissions::FILLABLE | Permissions::ASSEMBLABLE;
        }
        let aes: Arc<dyn lopdf::encryption::crypt_filters::CryptFilter> = Arc::new(lopdf::encryption::crypt_filters::Aes256CryptFilter);
        let version = EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), aes)]),
            file_encryption_key: &key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: &owner,
            user_password: &s.user,
            permissions: perms,
        };
        let state = EncryptionState::try_from(version).map_err(|e| e.to_string())?;
        doc.encrypt(&state).map_err(|e| e.to_string())?;
    }
    let mut out = vec![];
    doc.save_to(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder as _;

    #[test]
    #[allow(deprecated)]
    fn bookmarks_and_passwords() {
        let mut d = curvexa_core::sample();
        d.pages.push(curvexa_core::Page { name: "Back".into(), ..d.pages[0].clone() });
        let pdf = crate::to_pdf(&d);
        let sec = Security { user: "open sesame".into(), owner: String::new(), print: true, copy: false, modify: false };
        let out = finish(&pdf, &["Front".into(), "Back".into()], Some(&sec)).unwrap();
        assert!(lopdf::Document::load_mem(&out).unwrap().is_encrypted());
        assert!(lopdf::Document::load_mem_with_password(&out, "wrong").is_err());
        let back = lopdf::Document::load_mem_with_password(&out, "open sesame").unwrap();
        // Opened in Curvexa with its password only, and then as the one without.
        use crate::pdf_import::{LOCKED, Wanted, import, import_as, pages};
        assert_eq!((import(&out).err().as_deref(), pages(&out, "wrong").err().as_deref(), pages(&out, "open sesame")), (Some(LOCKED), Some(LOCKED), Ok(2)));
        let doc = import_as(&out, &Wanted { password: "open sesame".into(), ..Default::default() }).unwrap().0;
        assert_eq!(crate::to_svg(&doc, 1).unwrap(), crate::to_svg(&import(&pdf).unwrap().0, 1).unwrap());
        assert_eq!(back.get_pages().len(), 2);
        let cat = back.catalog().unwrap();
        assert!(cat.get(b"Outlines").is_ok());
        let titles: Vec<String> = back.get_toc().unwrap().toc.into_iter().map(|t| t.title).collect();
        assert_eq!(titles, vec!["Front", "Back"]);
    }

    #[test]
    fn exported_text_can_be_searched() {
        let mut d = curvexa_core::Document::default();
        let mut s = curvexa_core::Shape::new(curvexa_core::Geometry::Text { text: "Chondrule 42\nOlivine – rim".into(), font: "Arial".into(), size: 14.0, spans: vec![], align: curvexa_core::text::Align::Left, wrap: None, para: Default::default() }, kurbo::Affine::translate((72.0, 100.0)));
        s.id = 1;
        d.pages[0].layers[0].shapes.push(s);
        let pdf = crate::to_pdf(&d);
        let back = lopdf::Document::load_mem(&pdf).unwrap();
        let text = back.extract_text(&[1]).unwrap();
        assert!(text.contains("Chondrule 42") && text.contains("Olivine") && text.contains("rim"), "{text:?}");
    }

    #[test]
    fn smaller_pdfs_resample_and_jpeg_bitmaps() {
        let mut d = curvexa_core::Document::default();
        let mut png = vec![];
        // Grainy, as photos are.
        let img = image::RgbaImage::from_fn(1000, 500, |x, y| image::Rgba([(x * x * 31 / 7 + y * 91) as u8, (y * y * 13 / 5 + x * 57) as u8, 90, 255]));
        image::codecs::png::PngEncoder::new(&mut png).write_image(img.as_raw(), 1000, 500, image::ExtendedColorType::Rgba8).unwrap();
        // 1000 px across 72 pt: 1000 dpi.
        let mut s = curvexa_core::Shape::new(curvexa_core::Geometry::Image { w: 72.0, h: 36.0, png: png.into() }, kurbo::Affine::translate((50.0, 50.0)));
        s.id = 1;
        d.pages[0].layers[0].shapes.push(s);
        let full = crate::to_pdf(&d);
        let o = crate::press::PressOptions { max_dpi: 150.0, jpeg_quality: 80, ..Default::default() };
        let small = crate::to_pdf_with(&d, &o);
        let text = String::from_utf8_lossy(&small);
        assert!(text.contains("/Width 150") && text.contains("/Height 75") && text.contains("/DCTDecode"), "resampled to 150 dpi as JPEG");
        assert!(small.len() * 5 < full.len(), "{} vs {}", small.len(), full.len());
    }}
