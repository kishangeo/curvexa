//! Output for cutters, plotters, lasers and CNC routers: HPGL / PLT and
//! G-code, from every drawn outline (or only the CutContour lines), with
//! overcut, drag-knife offset and a weeding box.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::{Document, Geometry};
use kurbo::{Affine, Point, Vec2};
use std::fmt::Write;

const MM: f64 = 72.0 / 25.4;
/// Plotter units a millimetre.
const PLU: f64 = 40.0;

#[derive(Clone, Debug, PartialEq)]
pub struct CutOptions {
    /// Closed shapes are cut this far past where they started, so they come free.
    pub overcut_mm: f64,
    /// Drag-knife blade offset: corners get a swivel loop so the trailing tip turns sharply.
    pub knife_offset_mm: f64,
    /// A rectangle round everything, this far out, to weed the waste (None: no box).
    pub weed_box_mm: Option<f64>,
    /// Only outlines in the spot ink with this name (e.g. "CutContour"); None: every outline.
    pub only_ink: Option<String>,
}

impl Default for CutOptions {
    fn default() -> Self {
        CutOptions { overcut_mm: 0.0, knife_offset_mm: 0.0, weed_box_mm: None, only_ink: None }
    }
}

/// The paths to cut, in millimetres from the page's bottom-left (Y up), in drawing order.
pub fn cut_paths(doc: &Document, page: usize, o: &CutOptions) -> Result<Vec<Vec<Point>>, String> {
    let composed = (page < doc.pages.len()).then(|| curvexa_core::library::composed(doc, page)).ok_or(format!("no page {page}"))?;
    let pg = &composed;
    let to_mm = Affine::new([1.0 / MM, 0.0, 0.0, -1.0 / MM, 0.0, pg.height / MM]);
    let mut out: Vec<Vec<Point>> = vec![];
    for (_, piece) in crate::export_pieces(pg) {
        if matches!(piece.geometry, Geometry::Image { .. }) || piece.shadow.is_some() {
            continue;
        }
        if let Some(ink) = &o.only_ink {
            if !curvexa_core::cutting::is_role(doc, piece.stroke.as_ref(), ink) {
                continue;
            }
        }
        for (mut pts, closed) in crate::dxf::polylines(&(to_mm * piece.to_path()), 0.01) {
            if closed {
                pts.push(pts[0]);
                overcut(&mut pts, o.overcut_mm);
            }
            out.push(pts);
        }
    }
    if let Some(m) = o.weed_box_mm {
        let all = out.iter().flatten().fold(None::<kurbo::Rect>, |r, p| Some(r.map_or(kurbo::Rect::from_points(*p, *p), |r| r.union_pt(*p))));
        if let Some(r) = all.map(|r| r.inflate(m, m)) {
            let mut b = vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1), Point::new(r.x0, r.y0)];
            overcut(&mut b, o.overcut_mm);
            out.push(b);
        }
    }
    if o.knife_offset_mm > 0.0 {
        out = out.iter().map(|p| knife(p, o.knife_offset_mm)).collect();
    }
    Ok(out)
}

/// A closed run (first point repeated at the end) carried on round its start by `d`.
fn overcut(pts: &mut Vec<Point>, d: f64) {
    let mut left = d;
    let start = pts.clone();
    for w in start.windows(2) {
        if left <= 0.0 {
            break;
        }
        let len = (w[1] - w[0]).hypot();
        if len >= left {
            pts.push(w[0] + (w[1] - w[0]) * (left / len));
            break;
        }
        pts.push(w[1]);
        left -= len;
    }
}

/// The path the knife holder must follow so a drag blade trailing it by `off`
/// cuts `pts`: ahead by `off` along each run, swivelling round each corner.
fn knife(pts: &[Point], off: f64) -> Vec<Point> {
    let mut out = vec![];
    for i in 0..pts.len().saturating_sub(1) {
        let (a, b) = (pts[i], pts[i + 1]);
        let d = b - a;
        if d.hypot() < 1e-9 {
            continue;
        }
        let u = d.normalize();
        if out.is_empty() {
            out.push(a + u * off);
        }
        out.push(b + u * off);
        // Swivel round the corner at b to face the next run.
        if let Some(&c) = pts.get(i + 2) {
            let v = (c - b).normalize();
            if v.x.is_finite() {
                let turn = v.atan2() - u.atan2();
                let turn = (turn + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
                if turn.abs() > 10f64.to_radians() {
                    let steps = (turn.abs() / 15f64.to_radians()).ceil() as usize;
                    for k in 1..=steps {
                        let a = u.atan2() + turn * k as f64 / steps as f64;
                        out.push(b + Vec2::from_angle(a) * off);
                    }
                }
            }
        }
    }
    out
}

/// HPGL with every outline cut (plain options).
pub fn to_hpgl(doc: &Document, page: usize) -> Result<String, String> {
    to_hpgl_with(doc, page, &CutOptions::default())
}

/// HPGL for cutting plotters and vinyl cutters (40 units a millimetre).
// Limitation: one pen, drawing order; add inner-before-outer ordering and travel optimisation for big jobs.
pub fn to_hpgl_with(doc: &Document, page: usize, o: &CutOptions) -> Result<String, String> {
    let mut out = String::from("IN;SP1;\n");
    for pts in cut_paths(doc, page, o)? {
        let xy = |p: &Point| format!("{},{}", (p.x * PLU).round(), (p.y * PLU).round());
        let down: Vec<String> = pts[1..].iter().map(xy).collect();
        writeln!(out, "PU{};PD{};", xy(&pts[0]), down.join(",")).unwrap();
    }
    out.push_str("PU;SP0;\n");
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct GcodeOptions {
    /// Cutting feed, mm/min.
    pub feed: f64,
    /// Laser power (S value, 0..1000 on GRBL); used when `depth_mm` is None.
    pub power: f64,
    /// Router: cut this deep (positive mm), lifting to `safe_z_mm` between paths.
    pub depth_mm: Option<f64>,
    pub safe_z_mm: f64,
    pub passes: u32,
}

impl Default for GcodeOptions {
    fn default() -> Self {
        GcodeOptions { feed: 1000.0, power: 800.0, depth_mm: None, safe_z_mm: 5.0, passes: 1 }
    }
}

/// G-code (GRBL dialect, millimetres, absolute) for a laser (M4 dynamic power)
/// or, with a cut depth, a router.
pub fn to_gcode(doc: &Document, page: usize, cut: &CutOptions, g: &GcodeOptions) -> Result<String, String> {
    let paths = cut_paths(doc, page, cut)?;
    let mut out = String::from("; Curvexa G-code\nG21 ; millimetres\nG90 ; absolute\n");
    let n = |v: f64| format!("{:.3}", v).trim_end_matches('0').trim_end_matches('.').to_string();
    match g.depth_mm {
        None => out.push_str(&format!("M5\nG0 F{}\n", n(g.feed))),
        Some(_) => out.push_str(&format!("G0 Z{}\nM3 S10000\n", n(g.safe_z_mm))),
    }
    for pts in &paths {
        for pass in 1..=g.passes.max(1) {
            writeln!(out, "G0 X{} Y{}", n(pts[0].x), n(pts[0].y)).unwrap();
            match g.depth_mm {
                None => writeln!(out, "M4 S{}", n(g.power)).unwrap(),
                Some(depth) => writeln!(out, "G1 Z{} F{}", n(-depth * pass as f64 / g.passes.max(1) as f64), n(g.feed / 3.0)).unwrap(),
            }
            for (i, p) in pts[1..].iter().enumerate() {
                if i == 0 {
                    writeln!(out, "G1 X{} Y{} F{}", n(p.x), n(p.y), n(g.feed)).unwrap();
                } else {
                    writeln!(out, "G1 X{} Y{}", n(p.x), n(p.y)).unwrap();
                }
            }
            match g.depth_mm {
                None => out.push_str("M5\n"),
                Some(_) => writeln!(out, "G0 Z{}", n(g.safe_z_mm)).unwrap(),
            }
        }
    }
    out.push_str(if g.depth_mm.is_some() { "M5\nG0 X0 Y0\nM2\n" } else { "G0 X0 Y0\nM2\n" });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use curvexa_core::{Command, Engine, Shape};

    fn square_doc() -> (Engine, u64) {
        let mut e = Engine::new(Document::new(100.0 * MM, 100.0 * MM));
        let s = Shape::new(Geometry::Rect { w: 20.0 * MM, h: 20.0 * MM, radius: 0.0 }, Affine::translate((10.0 * MM, 10.0 * MM)));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: s }).unwrap()[0];
        (e, id)
    }

    #[test]
    fn outlines_in_plotter_units() {
        let doc = curvexa_core::sample();
        let h = to_hpgl(&doc, 0).unwrap();
        assert!(h.starts_with("IN;SP1;") && h.trim_end().ends_with("SP0;"));
        let (w, hh) = (doc.pages[0].width / MM * PLU, doc.pages[0].height / MM * PLU);
        let mut moves = 0;
        for cmd in h.split(';').map(str::trim) {
            let Some(args) = cmd.strip_prefix("PU").or_else(|| cmd.strip_prefix("PD")) else { continue };
            if args.is_empty() {
                assert!(cmd == "PU", "every pen-down has coordinates");
                continue;
            }
            let v: Vec<f64> = args.split(',').map(|n| n.parse().unwrap()).collect();
            assert_eq!(v.len() % 2, 0, "{cmd}");
            for xy in v.chunks(2) {
                assert!((-1.0..=w + 1.0).contains(&xy[0]) && (-1.0..=hh + 1.0).contains(&xy[1]), "{xy:?}");
            }
            moves += 1;
        }
        assert!(moves > 8);
    }

    #[test]
    fn overcut_weed_box_and_cut_contour_only() {
        let (mut e, id) = square_doc();
        // A second square, not a cut line.
        e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((200.0, 200.0))) }).unwrap();
        let all = cut_paths(&e.doc, 0, &CutOptions::default()).unwrap();
        assert_eq!(all.len(), 2);
        e.apply(curvexa_core::cutting::make_cut_contour(&e.doc, &[id])).unwrap();
        let o = CutOptions { overcut_mm: 2.0, weed_box_mm: Some(5.0), only_ink: Some("CutContour".into()), ..Default::default() };
        let p = cut_paths(&e.doc, 0, &o).unwrap();
        assert_eq!(p.len(), 2, "the CutContour square and the weeding box");
        // The square (Y up: 70..90 mm) closes, then runs 2 mm on along its first side.
        let sq = &p[0];
        let first_len = (sq[1] - sq[0]).hypot();
        assert!(first_len > 2.0);
        assert!((sq.last().unwrap().distance(sq[0]) - 2.0).abs() < 1e-6);
        let weed = &p[1];
        let xs: Vec<f64> = weed.iter().map(|q| q.x).collect();
        assert!((xs.iter().cloned().fold(f64::MAX, f64::min) - 5.0).abs() < 1e-6, "{xs:?}");
        // Knife offset: corners get swivel points, all within the offset of the square.
        let k = cut_paths(&e.doc, 0, &CutOptions { knife_offset_mm: 0.25, only_ink: Some("CutContour".into()), ..Default::default() }).unwrap();
        assert!(k[0].len() > sq.len());
    }

    #[test]
    fn gcode_laser_and_router() {
        let (e, _) = square_doc();
        let laser = to_gcode(&e.doc, 0, &CutOptions::default(), &GcodeOptions::default()).unwrap();
        assert!(laser.contains("G21") && laser.contains("M4 S800") && laser.contains("G0 X10 Y90"), "{laser}");
        assert_eq!(laser.matches("M4").count(), 1);
        let router = to_gcode(&e.doc, 0, &CutOptions::default(), &GcodeOptions { depth_mm: Some(3.0), passes: 3, ..Default::default() }).unwrap();
        assert!(router.contains("G1 Z-1 ") && router.contains("G1 Z-3 ") && !router.contains("M4"), "{router}");
    }
}
