//! curvexa-cli: headless conversion and inspection.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Document, sample};
use curvexa_io::pdf_import::{self, Wanted, Words};
use std::{fs, process::ExitCode};

const USAGE: &str = "usage:
  curvexa-cli sample <out.cvx>                         write a demo document
  curvexa-cli render <in> <out.png|svg|pdf|eps|ps|emf|dxf|plt|ai|cdr|cmx|obj|cvx> [dpi] [page|all] [--text]   (--text: SVG text stays text; all: a file for every page)
  curvexa-cli convert <folder> <out-folder> <png|svg|pdf|...> [dpi]   every drawing in a folder (page 1 for one-page formats)
                                                         export (PDF, PS, AI and CDR all pages; the rest one page). Inputs: .cvx, .cdr, .cmx, .dxf, .svg, .emf, .wmf, .psd, .vsdx, .cgm, .pdf, .ai, .eps, .ps
  curvexa-cli info <in.cvx|cdr>                          list pages, layers and shapes
  curvexa-cli press <in.cvx|cdr> <out.pdf> [--bleed mm] [--marks] [--overprint-black] [--trap pt] [--pdfx profile.icc] [--max-dpi n] [--jpeg q] [--bookmarks] [--password p] [--text-as-fonts]
                                                         press-ready PDF (PDF/X-4 with --pdfx), after a preflight report
  curvexa-cli profiles                                   list the CMYK output profiles on this system
  curvexa-cli separations <in> <out-folder> [dpi] [--profile p.icc] [--negative] [--mirror]
                                                         one greyscale PNG per printing plate
  curvexa-cli impose <in> <out.pdf> nup <cols> <rows> | repeat <cols> <rows> | booklet  [--sheet WxH] [--gap mm] [--marks]
  curvexa-cli merge <in> <data.csv> <out.pdf>            one copy per record, «Field»/{{Field}} filled in
  curvexa-cli ps <in> <out.ps>                           PostScript level 3
  curvexa-cli proof <in> <out.png> <profile.icc> [dpi]   soft proof: the page as that press prints it
  curvexa-cli collect <in> <out-folder> [--pdfx p.icc]   package: drawing, PDF, profile, fonts, bitmaps, report
  curvexa-cli cdr <in> <out.cdr> [version]              CDR file (version 7 to 27; default 14)
  curvexa-cli script <in.cvx|cdr|new> <script.rhai> <out.cvx|png|svg|pdf|cdr> [--select all]
                                                         run a script (\"new\": an empty A4 page); --select all starts with every object selected
  curvexa-cli trace <image> <out.cvx|svg|pdf|png> [--preset logo|lineart|detailed|clipart|low|high|technical|drawing] [--colours n] [--centreline] [--keep]
                                                         trace a bitmap (PNG, JPEG, BMP, GIF, WebP, TIFF) into curves
  of a PDF as input:  [--pdf-pages 1-3,5] [--pdf-password p] [--pdf-text alike|always|curves]
                                                         alike: text where a font here looks like the page's, else outlines";

/// Writes `doc` as the kind of file `out` ends with; one-page formats take `page` (from 1).
fn export(doc: &Document, out: &str, page: usize, dpi: f64) -> Result<(), String> {
    let ext = out.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => curvexa_render::render_page(doc, page - 1, dpi)?.save_png(out).map_err(|e| e.to_string()),
        "svg" => fs::write(out, curvexa_io::to_svg(doc, page - 1)?).map_err(|e| e.to_string()),
        "pdf" => fs::write(out, curvexa_io::to_pdf(doc)).map_err(|e| e.to_string()),
        // Illustrator opens PDF-compatible .ai files.
        "ai" => fs::write(out, curvexa_io::to_pdf(doc)).map_err(|e| e.to_string()),
        "ps" => fs::write(out, curvexa_io::ps::to_ps(doc, "Curvexa")).map_err(|e| e.to_string()),
        "eps" => fs::write(out, curvexa_io::ps::to_eps(doc, page - 1, "Curvexa")?).map_err(|e| e.to_string()),
        "emf" => fs::write(out, curvexa_io::emf_write::to_emf(doc, page - 1, 300.0)?).map_err(|e| e.to_string()),
        "dxf" => fs::write(out, curvexa_io::dxf::to_dxf(doc, page - 1, curvexa_io::dxf::DEFAULT_VERSION)?).map_err(|e| e.to_string()),
        "plt" | "hpgl" => fs::write(out, curvexa_io::hpgl::to_hpgl(doc, page - 1)?).map_err(|e| e.to_string()),
        "cdr" => fs::write(out, curvexa_io::cdr_write::export(doc, curvexa_io::cdr_write::DEFAULT_VERSION).0).map_err(|e| e.to_string()),
        "cmx" => {
            let (bytes, report) = curvexa_io::cmx_write::export(doc);
            eprintln!("{}", report.summary());
            fs::write(out, bytes).map_err(|e| e.to_string())
        }
        "obj" => fs::write(out, curvexa_core::revolve::to_obj(&doc.pages[page - 1]).ok_or("this page has no 3D objects (revolves or extrusions)")?).map_err(|e| e.to_string()),
        "cvx" | "odraw" => fs::write(out, curvexa_io::save_cvx(doc)).map_err(|e| e.to_string()),
        _ => Err(format!("unknown output type {ext:?}")),
    }
}

/// Takes the options for reading a PDF out of `args`.
fn wanted(args: &mut Vec<String>) -> Result<Wanted, String> {
    let mut w = Wanted::default();
    for name in ["--pdf-pages", "--pdf-text", "--pdf-password"] {
        let Some(i) = args.iter().position(|a| a == name) else { continue };
        let v = args.drain(i..(i + 2).min(args.len())).nth(1).ok_or(format!("{name} needs a value"))?;
        match name {
            "--pdf-pages" => w.pages = Some(pdf_import::page_list(&v, 100_000).ok_or("--pdf-pages is a list such as 1-3,5")?),
            "--pdf-password" => w.password = v,
            _ => w.words = match v.as_str() {
                "always" => Words::Text,
                "curves" => Words::Curves,
                "alike" => Words::Alike,
                _ => return Err("--pdf-text is alike, always or curves".into()),
            },
        }
    }
    Ok(w)
}

fn run(args: &[String], wanted: &Wanted) -> Result<(), String> {
    let load = |p: &str| -> Result<Document, String> {
        let (doc, notes) = curvexa_io::load_as(std::path::Path::new(p), wanted)?;
        for n in notes {
            eprintln!("{n}");
        }
        Ok(doc)
    };
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["sample", out] => fs::write(out, curvexa_io::save_cvx(&sample())).map_err(|e| e.to_string()),
        ["render", input, out, ref rest @ .., "--text"] if rest.len() <= 2 && out.ends_with(".svg") => {
            let page: usize = rest.get(1).map_or(Ok(1), |s| s.parse()).map_err(|_| "page must be a number")?;
            fs::write(out, curvexa_io::to_svg_with(&load(input)?, page.max(1) - 1, true)?).map_err(|e| e.to_string())
        }
        ["render", input, out, ref rest @ ..] if rest.len() <= 2 => {
            let dpi: f64 = rest.first().map_or(Ok(96.0), |s| s.parse()).map_err(|_| "dpi must be a number")?;
            let doc = load(input)?;
            if rest.get(1) == Some(&"all") {
                let (name, ext) = out.rsplit_once('.').ok_or("the output needs an ending")?;
                return (1..=doc.pages.len()).try_for_each(|n| export(&doc, &format!("{name}-{n}.{ext}"), n, dpi));
            }
            let page: usize = rest.get(1).map_or(Ok(1), |s| s.parse()).map_err(|_| "page must be a number, or all")?;
            if page == 0 || page > doc.pages.len() {
                return Err(format!("page {page} out of range (document has {})", doc.pages.len()));
            }
            export(&doc, out, page, dpi)
        }
        ["press", input, out, ref rest @ ..] => {
            let doc = load(input)?;
            let mut o = curvexa_io::press::PressOptions { bleed: doc.bleed, ..Default::default() };
            o.title = std::path::Path::new(input).file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
            let mut it = rest.iter();
            let (mut bookmarks, mut security) = (false, None::<curvexa_io::pdf_secure::Security>);
            while let Some(&flag) = it.next() {
                match flag {
                    "--max-dpi" => o.max_dpi = it.next().and_then(|v| v.parse::<f64>().ok()).ok_or("--max-dpi needs a resolution")?,
                    "--jpeg" => o.jpeg_quality = it.next().and_then(|v| v.parse::<u8>().ok()).ok_or("--jpeg needs a quality, 1 to 100")?,
                    "--bookmarks" => bookmarks = true,
                    "--password" => security = Some(curvexa_io::pdf_secure::Security { user: it.next().ok_or("--password needs a password")?.to_string(), print: true, ..Default::default() }),
                    "--bleed" => o.bleed = it.next().and_then(|v| v.parse::<f64>().ok()).ok_or("--bleed needs millimetres")? * 72.0 / 25.4,
                    "--marks" => o.marks = true,
                    "--text-as-fonts" => o.text_as_fonts = true,
                    "--overprint-black" => o.overprint_black = true,
                    "--trap" => o.trap = it.next().and_then(|v| v.parse::<f64>().ok()).ok_or("--trap needs points")?,
                    "--pdfx" => o.pdfx = Some(curvexa_io::press::PdfX::from_profile(std::path::Path::new(it.next().ok_or("--pdfx needs an ICC profile")?))?),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            for i in curvexa_io::press::preflight(&doc, &o) {
                eprintln!("{:?} (page {}): {}", i.severity, i.page + 1, i.message);
            }
            if security.is_some() && o.pdfx.is_some() {
                return Err("PDF/X files can't be password protected".into());
            }
            let pdf = curvexa_io::to_pdf_with(&doc, &o);
            let titles: Vec<String> = if bookmarks { doc.pages.iter().enumerate().map(|(i, p)| if p.name.is_empty() { format!("Page {}", i + 1) } else { p.name.clone() }).collect() } else { vec![] };
            let pdf = if titles.is_empty() && security.is_none() { pdf } else { curvexa_io::pdf_secure::finish(&pdf, &titles, security.as_ref())? };
            fs::write(out, pdf).map_err(|e| e.to_string())
        }
        ["separations", input, dir, ref rest @ ..] => {
            let doc = load(input)?;
            let mut it = rest.iter().peekable();
            let dpi: f64 = match it.peek() {
                Some(v) if !v.starts_with("--") => it.next().unwrap().parse().map_err(|_| "dpi must be a number")?,
                _ => 300.0,
            };
            let (mut cms, mut negative, mut mirror) = (None, false, false);
            while let Some(&f) = it.next() {
                match f {
                    "--profile" => cms = Some(curvexa_core::cms::Cms::new(&fs::read(it.next().ok_or("--profile needs a file")?).map_err(|e| e.to_string())?, Default::default())?),
                    "--negative" => negative = true,
                    "--mirror" => mirror = true,
                    other => return Err(format!("unknown option {other}")),
                }
            }
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let title = std::path::Path::new(input).file_stem().map_or("page".into(), |s| s.to_string_lossy().into_owned());
            for (pi, page) in doc.pages.iter().enumerate() {
                for plate in curvexa_core::separations::plates(&doc) {
                    let mut d = doc.clone();
                    d.pages = vec![curvexa_core::separations::plate_page(page, plate, cms.as_ref())];
                    let mut pm = curvexa_render::render_page(&d, 0, dpi)?;
                    curvexa_render::film(&mut pm, negative, mirror);
                    let out = std::path::Path::new(dir).join(format!("{title} p{} {}.png", pi + 1, plate.name(&doc)));
                    pm.save_png(&out).map_err(|e| e.to_string())?;
                    println!("{}", out.display());
                }
            }
            Ok(())
        }
        ["impose", input, out, ref rest @ ..] => {
            use curvexa_core::impose::{Imposition, Layout, impose};
            let doc = load(input)?;
            let num = |s: Option<&&str>| -> Result<u32, String> { s.ok_or("missing number")?.parse().map_err(|_| "not a number".to_string()) };
            let (layout, used) = match rest.first().copied() {
                Some("nup") => (Layout::NUp { cols: num(rest.get(1))?, rows: num(rest.get(2))? }, 3),
                Some("repeat") => (Layout::StepRepeat { cols: num(rest.get(1))?, rows: num(rest.get(2))? }, 3),
                Some("booklet") => (Layout::Booklet, 1),
                _ => return Err(USAGE.into()),
            };
            let mut o = Imposition { layout, sheet: None, gap: 0.0, marks: false };
            let mm = 72.0 / 25.4;
            let mut it = rest[used..].iter();
            while let Some(&f) = it.next() {
                match f {
                    "--marks" => o.marks = true,
                    "--gap" => o.gap = it.next().and_then(|v| v.parse::<f64>().ok()).ok_or("--gap needs mm")? * mm,
                    "--sheet" => {
                        let v = it.next().ok_or("--sheet needs WxH")?;
                        let (w, h) = v.split_once('x').ok_or("--sheet is WxH in mm")?;
                        o.sheet = Some((w.parse::<f64>().map_err(|_| "bad sheet width")? * mm, h.parse::<f64>().map_err(|_| "bad sheet height")? * mm));
                    }
                    other => return Err(format!("unknown option {other}")),
                }
            }
            let sheets = impose(&doc, &o);
            println!("{} sheet side(s)", sheets.pages.len());
            fs::write(out, curvexa_io::to_pdf(&sheets)).map_err(|e| e.to_string())
        }
        ["merge", input, data, out] => {
            let doc = load(input)?;
            let rows = curvexa_core::merge::parse_csv(&fs::read_to_string(data).map_err(|e| format!("{data}: {e}"))?);
            let merged = curvexa_core::merge::merge(&doc, &rows)?;
            println!("{} record(s), {} page(s)", rows.len() - 1, merged.pages.len());
            fs::write(out, curvexa_io::to_pdf(&merged)).map_err(|e| e.to_string())
        }
        ["ps", input, out] => {
            let doc = load(input)?;
            let title = std::path::Path::new(input).file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
            fs::write(out, curvexa_io::ps::to_ps(&doc, &title)).map_err(|e| e.to_string())
        }
        ["proof", input, out, profile, ref rest @ ..] if rest.len() <= 1 => {
            let doc = load(input)?;
            let dpi: f64 = rest.first().map_or(Ok(96.0), |s| s.parse()).map_err(|_| "dpi must be a number")?;
            let cms = curvexa_core::cms::Cms::new(&fs::read(profile).map_err(|e| e.to_string())?, Default::default())?;
            let mut d = doc.clone();
            d.pages = vec![curvexa_core::separations::proof_page(&doc.pages[0], &cms, None)];
            curvexa_render::render_page(&d, 0, dpi)?.save_png(out).map_err(|e| e.to_string())
        }
        ["cdr", input, out, ref rest @ ..] if rest.len() <= 1 => {
            let version: u16 = rest.first().map_or(Ok(curvexa_io::cdr_write::DEFAULT_VERSION), |s| s.parse()).map_err(|_| "version must be a number")?;
            if !curvexa_io::cdr_write::versions().contains(&version) {
                return Err(format!("CDR version {version} can't be written (use {:?})", curvexa_io::cdr_write::versions()));
            }
            let (bytes, report) = curvexa_io::cdr_write::export(&load(input)?, version);
            eprintln!("{}", report.summary());
            fs::write(out, bytes).map_err(|e| e.to_string())
        }
        ["script", input, script, out, ref rest @ ..] => {
            let doc = if input == "new" { Document::new(595.276, 841.89) } else { load(input)? };
            let src = fs::read_to_string(script).map_err(|e| format!("{script}: {e}"))?;
            let sel: Vec<u64> = match rest {
                [] => vec![],
                ["--select", "all"] => doc.pages[0].layers.iter().flat_map(|l| l.shapes.iter().map(|s| s.id)).collect(),
                _ => return Err(USAGE.into()),
            };
            let out_doc = curvexa_script::run(&doc, 0, 0, &sel, &src)?;
            for line in &out_doc.log {
                println!("{line}");
            }
            let doc = out_doc.doc;
            let ext = out.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            match ext.as_str() {
                "png" => curvexa_render::render_page(&doc, out_doc.page, 96.0)?.save_png(out).map_err(|e| e.to_string()),
                "svg" => fs::write(out, curvexa_io::to_svg(&doc, out_doc.page)?).map_err(|e| e.to_string()),
                "pdf" => fs::write(out, curvexa_io::to_pdf(&doc)).map_err(|e| e.to_string()),
                "cdr" => fs::write(out, curvexa_io::cdr_write::export(&doc, curvexa_io::cdr_write::DEFAULT_VERSION).0).map_err(|e| e.to_string()),
                "cvx" => fs::write(out, curvexa_io::save_cvx(&doc)).map_err(|e| e.to_string()),
                _ => Err(format!("unknown output type {ext:?}")),
            }
        }
        ["trace", input, out, ref rest @ ..] => {
            use curvexa_trace::outline::{self, Preset};
            let bytes = fs::read(input).map_err(|e| format!("{input}: {e}"))?;
            let b = curvexa_trace::Bitmap::decode(&bytes)?;
            let mut o = outline::preset(Preset::Logo);
            let mut keep = false;
            let mut it = rest.iter();
            while let Some(&flag) = it.next() {
                match flag {
                    "--preset" => {
                        o = outline::preset(match it.next().copied() {
                            Some("logo") => Preset::Logo,
                            Some("lineart") => Preset::LineArt,
                            Some("detailed") => Preset::DetailedLogo,
                            Some("clipart") => Preset::Clipart,
                            Some("low") => Preset::LowQualityImage,
                            Some("high") => Preset::HighQualityImage,
                            Some("technical") => Preset::Technical,
                            Some("drawing") => Preset::LineDrawing,
                            p => return Err(format!("unknown preset {p:?}")),
                        })
                    }
                    "--colours" => o.colours = it.next().and_then(|s| s.parse().ok()).ok_or("--colours needs a number")?,
                    "--centreline" => (o.centreline, o.merge) = (true, false),
                    "--keep" => keep = true,
                    _ => return Err(format!("unknown option {flag}")),
                }
            }
            // A page the size of the image at 96 dpi, the bitmap filling it.
            let (w, h) = (b.w as f64 * 0.75, b.h as f64 * 0.75);
            let doc = Document::new(w, h);
            let mut image = curvexa_core::Shape::new(curvexa_core::Geometry::Image { w, h, png: b.png().into() }, kurbo::Affine::IDENTITY);
            image.stroke = None;
            let (traced, t) = outline::trace_image(&image, &o)?;
            eprintln!("{}", t.note());
            let mut add = vec![traced];
            if keep {
                add.insert(0, image);
            }
            let mut engine = curvexa_core::Engine::new(doc);
            engine.apply(curvexa_core::Command::Batch(add.into_iter().map(|shape| curvexa_core::Command::AddShape { page: 0, layer: 0, shape }).collect()))?;
            let doc = engine.doc;
            let ext = out.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            match ext.as_str() {
                "png" => curvexa_render::render_page(&doc, 0, 96.0)?.save_png(out).map_err(|e| e.to_string()),
                "svg" => fs::write(out, curvexa_io::to_svg(&doc, 0)?).map_err(|e| e.to_string()),
                "pdf" => fs::write(out, curvexa_io::to_pdf(&doc)).map_err(|e| e.to_string()),
                "cvx" => fs::write(out, curvexa_io::save_cvx(&doc)).map_err(|e| e.to_string()),
                _ => Err(format!("unknown output type {ext:?} (use .cvx, .svg, .pdf or .png)")),
            }
        }
        ["collect", input, dir, ref rest @ ..] => {
            let doc = load(input)?;
            let name = std::path::Path::new(input).file_stem().map_or("drawing".into(), |s| s.to_string_lossy().into_owned());
            let mut o = curvexa_io::press::PressOptions { bleed: doc.bleed, marks: true, overprint_black: true, title: name.clone(), ..Default::default() };
            if let ["--pdfx", p] = rest {
                o.pdfx = Some(curvexa_io::press::PdfX::from_profile(std::path::Path::new(p))?);
            }
            print!("{}", curvexa_io::collect::collect(&doc, std::path::Path::new(dir), &name, &o)?);
            Ok(())
        }
        // File Converter: every drawing in a folder to one format.
        ["convert", dir, out_dir, ext, ref rest @ ..] if rest.len() <= 1 => {
            fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
            let (mut done, mut failed) = (0, 0);
            for entry in fs::read_dir(dir).map_err(|e| format!("{dir}: {e}"))? {
                let p = entry.map_err(|e| e.to_string())?.path();
                let Some(e) = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()) else { continue };
                if !curvexa_io::LOADABLE.contains(&e.as_str()) {
                    continue;
                }
                // (Not with_extension: "fig 1.2.svg" is "fig 1.2.pdf" then.)
                let out = std::path::Path::new(out_dir).join(format!("{}.{ext}", p.file_stem().unwrap_or_default().to_string_lossy()));
                let mut a = vec!["render".to_string(), p.to_string_lossy().into_owned(), out.to_string_lossy().into_owned()];
                a.extend(rest.iter().map(|s| s.to_string()));
                match run(&a, wanted) {
                    Ok(()) => done += 1,
                    Err(e) => {
                        failed += 1;
                        eprintln!("{}: {e}", p.display());
                    }
                }
            }
            println!("{done} converted, {failed} failed");
            Ok(())
        }
        ["profiles"] => {
            for (name, path) in curvexa_io::press::find_cmyk_profiles() {
                println!("{name}	{}", path.display());
            }
            Ok(())
        }
        ["info", input] => {
            let doc = load(input)?;
            for (i, p) in doc.pages.iter().enumerate() {
                println!("page {} ({} x {} pt)", i + 1, p.width, p.height);
                for l in &p.layers {
                    println!("  layer {:?}{}{}", l.name, if l.visible { "" } else { " hidden" }, if l.locked { " locked" } else { "" });
                    for s in &l.shapes {
                        let b = kurbo::Shape::bounding_box(&s.to_path());
                        let kind = s.geometry.kind_name();
                        println!("    #{} {kind} bbox ({:.1},{:.1})-({:.1},{:.1})", s.id, b.x0, b.y0, b.x1, b.y1);
                    }
                }
            }
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    match wanted(&mut args).and_then(|w| run(&args, &w)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
