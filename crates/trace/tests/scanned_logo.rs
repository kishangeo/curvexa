//! Phase 5 exit test: a scanned logo traces in one click.
//! The Curvexa logo is "scanned" (shrunk, blurred, speckled, saved as a
//! poor JPEG), traced with the Quick Trace settings, and the trace drawn
//! back is compared with the clean logo.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Document, Engine, Command, Geometry, Shape};
use curvexa_trace::bitmap::{self, Bitmap, Effect};
use curvexa_trace::outline::{self, TraceOptions};
use kurbo::Affine;

fn over_white(b: &Bitmap) -> Vec<f64> {
    b.rgba.chunks(4).flat_map(|p| {
        let a = p[3] as f64 / 255.0;
        (0..3).map(move |i| p[i] as f64 * a + 255.0 * (1.0 - a))
    }).collect()
}

#[test]
fn scanned_logo_traces_in_one_click() {
    let clean = Bitmap::decode(include_bytes!("../../../assets/curvexa-logo.png")).unwrap();
    let clean = bitmap::resample(&clean, 400, 400, true);
    // The scan: on white paper, blurred, noisy, JPEG at quality 40.
    let mut paper = clean.clone();
    let flat = over_white(&clean);
    for (i, p) in paper.rgba.chunks_mut(4).enumerate() {
        for c in 0..3 {
            p[c] = flat[i * 3 + c] as u8;
        }
        p[3] = 255;
    }
    let scan = bitmap::effect(&bitmap::effect(&paper, &Effect::Blur { radius: 1.2 }), &Effect::Noise { amount: 0.06 });
    let mut jpeg = vec![];
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 40);
    let rgb: Vec<u8> = scan.rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    image::ImageEncoder::write_image(enc, &rgb, scan.w, scan.h, image::ExtendedColorType::Rgb8).unwrap();
    let scanned = Bitmap::decode(&jpeg).unwrap();

    // One click: Quick Trace with the default options.
    let (w, h) = (scanned.w as f64, scanned.h as f64);
    let mut image = Shape::new(Geometry::Image { w, h, png: scanned.png().into() }, Affine::IDENTITY);
    image.stroke = None;
    let (group, t) = outline::trace_image(&image, &TraceOptions::default()).unwrap();
    eprintln!("{} curves, {} colours, {} nodes", t.shapes.len(), t.colours.len(), t.nodes);
    assert!((2..=12).contains(&t.colours.len()), "{} colours", t.colours.len());
    assert!(t.nodes < 3000, "{} nodes: too fussy for a logo", t.nodes);

    // Drawn back, the trace matches the clean logo.
    let mut e = Engine::new(Document::new(w, h));
    e.apply(Command::AddShape { page: 0, layer: 0, shape: group }).unwrap();
    let pm = curvexa_render::render_page(&e.doc, 0, 72.0).unwrap();
    let back = Bitmap::decode(&pm.encode_png().unwrap()).unwrap();
    let (a, b) = (over_white(&clean), over_white(&back));
    let diff = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).sum::<f64>() / a.len() as f64;
    let bad = a.chunks(3).zip(b.chunks(3)).filter(|(x, y)| x.iter().zip(*y).any(|(p, q)| (p - q).abs() > 60.0)).count() as f64 / (a.len() / 3) as f64;
    eprintln!("mean difference {diff:.2}/255, {:.1}% pixels off", bad * 100.0);
    if std::env::var("CURVEXA_SAVE").is_ok() {
        std::fs::write("scanned_logo_in.jpg", &jpeg).unwrap();
        pm.save_png("scanned_logo_traced.png").unwrap();
    }
    assert!(diff < 8.0, "mean difference {diff}");
    assert!(bad < 0.04, "{bad}");
}
