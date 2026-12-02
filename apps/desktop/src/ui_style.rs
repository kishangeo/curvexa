//! The look of Curvexa: a refined dark theme, drawn tool icons and the
//! toolbox with CorelDRAW-style flyouts (each slot shows its last-used tool).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::canvas::Tool;
use crate::App;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, Vec2, pos2, vec2};

/// The theme's colours, for code that paints by hand.
pub const BG: Color32 = Color32::from_rgb(0x1B, 0x1D, 0x21);
pub const PANEL: Color32 = Color32::from_rgb(0x23, 0x25, 0x2A);
pub const RAISED: Color32 = Color32::from_rgb(0x2C, 0x2F, 0x35);
pub const HOVER: Color32 = Color32::from_rgb(0x37, 0x3B, 0x42);
pub const LINE: Color32 = Color32::from_rgb(0x34, 0x37, 0x3D);
pub const TEXT: Color32 = Color32::from_rgb(0xDD, 0xE1, 0xE7);
pub const MUTED: Color32 = Color32::from_rgb(0x8B, 0x92, 0x9C);
pub const ACCENT: Color32 = Color32::from_rgb(0x4F, 0x8C, 0xFF);

pub fn apply_theme(ctx: &egui::Context) {
    ctx.set_visuals_of(egui::Theme::Dark, visuals());
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let sp = &mut s.spacing;
        sp.item_spacing = vec2(6.0, 5.0);
        sp.button_padding = vec2(8.0, 4.0);
        sp.menu_margin = egui::Margin::same(6);
        sp.window_margin = egui::Margin::same(12);
        sp.interact_size = vec2(36.0, 24.0);
        sp.combo_width = 90.0;
        sp.slider_width = 120.0;
        sp.icon_spacing = 6.0;
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
        s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
        s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(16.0));
    });
}

fn visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    let r = CornerRadius::same(6);
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.faint_bg_color = RAISED;
    v.extreme_bg_color = BG;
    v.code_bg_color = BG;
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_stroke = Stroke::new(1.0, LINE);
    v.window_shadow = egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(110) };
    v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 16, spread: 0, color: Color32::from_black_alpha(100) };
    v.selection.bg_fill = ACCENT.linear_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = ACCENT;
    v.override_text_color = None;
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = PANEL;
    w.noninteractive.weak_bg_fill = PANEL;
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.noninteractive.corner_radius = r;
    w.inactive.bg_fill = RAISED;
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = HOVER;
    w.hovered.weak_bg_fill = HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x4A, 0x4F, 0x58));
    w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;
    w.active.bg_fill = ACCENT;
    w.active.weak_bg_fill = ACCENT;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;
    w.open.bg_fill = HOVER;
    w.open.weak_bg_fill = HOVER;
    w.open.corner_radius = r;
    v
}

/// A panel frame in the theme: `fill` with even padding.
pub fn bar(fill: Color32, x: i8, y: i8) -> egui::Frame {
    egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(x, y))
}

/// Toolbox slots: each a flyout of related tools, as CorelDRAW groups them.
pub const GROUPS: &[&[Tool]] = &[
    &[Tool::Pick, Tool::Lasso, Tool::FreeTransform],
    &[Tool::Shape, Tool::ShapeBrush],
    &[Tool::Crop, Tool::Knife, Tool::VirtualDelete, Tool::Eraser],
    &[Tool::Zoom, Tool::Pan],
    &[Tool::Freehand, Tool::Line2, Tool::Bezier, Tool::Pen, Tool::BSpline, Tool::Polyline, Tool::Curve3, Tool::SmartDraw, Tool::LiveSketch, Tool::Pressure],
    &[Tool::Rect, Tool::Rect3],
    &[Tool::Ellipse, Tool::Ellipse3],
    &[Tool::Polygon, Tool::Star, Tool::ComplexStar, Tool::Spiral, Tool::GraphPaper, Tool::PerfectShape],
    &[Tool::Text, Tool::Table],
    &[Tool::Dimension, Tool::Connector],
    &[Tool::DropShadow, Tool::ContourTool, Tool::BlendTool, Tool::DistortTool, Tool::EnvelopeTool, Tool::ExtrudeTool],
    &[Tool::Transparency],
    &[Tool::Impact],
    &[Tool::Eyedropper],
    &[Tool::InteractiveFill, Tool::MeshFill],
    &[Tool::SmartFill, Tool::ShapeBuilder],
];

/// The tool's icon, drawn into `r` (about 20 points square) in `c`.
pub fn tool_icon(p: &egui::Painter, r: Rect, tool: Tool, c: Color32) {
    let s = Stroke::new(1.6, c);
    let thin = Stroke::new(1.2, c);
    let k = r.width() / 20.0;
    let at = |x: f32, y: f32| pos2(r.left() + x * k, r.top() + y * k);
    let line = |pts: &[(f32, f32)], st: Stroke| p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), st));
    let closed = |pts: &[(f32, f32)], st: Stroke| p.add(Shape::closed_line(pts.iter().map(|&(x, y)| at(x, y)).collect(), st));
    let filled = |pts: &[(f32, f32)], fill: Color32| p.add(Shape::convex_polygon(pts.iter().map(|&(x, y)| at(x, y)).collect(), fill, Stroke::NONE));
    let dot = |x: f32, y: f32, rad: f32| p.circle_filled(at(x, y), rad * k, c);
    let ring = |x: f32, y: f32, rx: f32, st: Stroke| p.circle_stroke(at(x, y), rx * k, st);
    let curve = |a: (f32, f32), b: (f32, f32), cc: (f32, f32), d: (f32, f32), st: Stroke| {
        p.add(egui::epaint::CubicBezierShape::from_points_stroke([at(a.0, a.1), at(b.0, b.1), at(cc.0, cc.1), at(d.0, d.1)], false, Color32::TRANSPARENT, st));
    };
    let arrow = || filled(&[(5.0, 3.0), (5.0, 16.0), (8.5, 12.5), (11.0, 18.0), (13.0, 17.0), (10.5, 11.5), (15.5, 11.5)], c);
    match tool {
        Tool::Pick => {
            arrow();
        }
        Tool::Lasso => {
            curve((4.0, 9.0), (3.0, 2.0), (17.0, 2.0), (16.0, 9.0), thin);
            curve((16.0, 9.0), (15.0, 14.0), (6.0, 14.0), (8.0, 11.0), thin);
            line(&[(8.0, 11.0), (7.0, 17.0)], s);
        }
        Tool::FreeTransform => {
            closed(&[(4.0, 6.0), (14.0, 4.0), (16.0, 14.0), (6.0, 16.0)], thin);
            curve((10.0, 2.0), (16.0, 2.0), (18.0, 6.0), (18.0, 10.0), s);
            filled(&[(16.5, 9.0), (19.5, 9.0), (18.0, 12.0)], c);
        }
        Tool::Shape => {
            filled(&[(5.0, 3.0), (5.0, 16.0), (8.5, 12.5), (11.0, 18.0), (13.0, 17.0), (10.5, 11.5), (15.5, 11.5)], Color32::TRANSPARENT);
            closed(&[(5.0, 3.0), (5.0, 16.0), (8.5, 12.5), (11.0, 18.0), (13.0, 17.0), (10.5, 11.5), (15.5, 11.5)], thin);
            p.rect_filled(Rect::from_center_size(at(15.5, 4.5), Vec2::splat(3.5 * k)), 0.0, c);
        }
        Tool::ShapeBrush => {
            curve((3.0, 15.0), (7.0, 8.0), (12.0, 18.0), (17.0, 6.0), s);
            ring(15.0, 6.0, 3.5, thin);
        }
        Tool::VirtualDelete => {
            line(&[(3.0, 10.0), (17.0, 10.0)], thin);
            line(&[(7.0, 4.0), (7.0, 16.0)], thin);
            line(&[(13.0, 4.0), (13.0, 16.0)], thin);
            line(&[(8.5, 7.5), (11.5, 12.5)], s);
            line(&[(11.5, 7.5), (8.5, 12.5)], s);
        }
        Tool::Zoom => {
            ring(8.5, 8.5, 5.5, s);
            line(&[(12.5, 12.5), (17.5, 17.5)], Stroke::new(2.2, c));
        }
        Tool::Pan => {
            // An open hand: four fingers and a thumb.
            for (x, top) in [(6.0, 6.0), (9.0, 3.5), (12.0, 3.5), (15.0, 5.5)] {
                line(&[(x, 11.0), (x, top)], s);
            }
            curve((3.5, 10.0), (4.5, 12.0), (5.0, 13.0), (6.0, 14.0), s);
            curve((6.0, 14.0), (8.0, 18.0), (14.0, 18.0), (15.0, 11.0), s);
        }
        Tool::Crop => {
            line(&[(6.0, 2.0), (6.0, 14.0), (18.0, 14.0)], s);
            line(&[(2.0, 6.0), (14.0, 6.0), (14.0, 18.0)], s);
        }
        Tool::Knife => {
            filled(&[(3.0, 17.0), (13.0, 7.0), (15.5, 9.5), (6.0, 18.0)], c);
            line(&[(13.5, 6.5), (17.0, 3.0)], Stroke::new(2.4, c));
        }
        Tool::Line2 => {
            line(&[(3.0, 16.0), (17.0, 4.0)], s);
            dot(3.0, 16.0, 1.6);
            dot(17.0, 4.0, 1.6);
        }
        Tool::Pen => {
            filled(&[(10.0, 2.0), (15.0, 10.0), (12.0, 17.0), (8.0, 17.0), (5.0, 10.0)], c);
            line(&[(10.0, 5.0), (10.0, 11.0)], Stroke::new(1.2, Color32::from_black_alpha(160)));
        }
        Tool::Polyline => {
            line(&[(3.0, 15.0), (7.0, 5.0), (12.0, 13.0), (17.0, 4.0)], s);
        }
        Tool::BSpline => {
            line(&[(3.0, 16.0), (7.0, 4.0), (13.0, 16.0), (17.0, 4.0)], Stroke::new(1.0, c.linear_multiply(0.5)));
            curve((3.0, 16.0), (7.0, 4.0), (13.0, 16.0), (17.0, 4.0), s);
        }
        Tool::DropShadow => {
            p.rect_filled(Rect::from_min_max(at(7.0, 7.0), at(17.0, 17.0)), 1.5, c.linear_multiply(0.35));
            p.rect_stroke(Rect::from_min_max(at(3.0, 3.0), at(13.0, 13.0)), 1.5, s, egui::StrokeKind::Middle);
        }
        Tool::ContourTool => {
            for (k, st) in [(0.0, s), (3.0, thin), (6.0, thin)] {
                p.rect_stroke(Rect::from_min_max(at(4.0 - k / 2.0, 4.0 - k / 2.0), at(16.0 + k / 2.0, 16.0 + k / 2.0)).shrink(k * 0.6 * k / 6.0), 2.0 + k, st, egui::StrokeKind::Middle);
            }
        }
        Tool::BlendTool => {
            ring(5.0, 10.0, 3.0, s);
            ring(10.0, 10.0, 2.2, thin);
            p.rect_stroke(Rect::from_center_size(at(15.5, 10.0), vec2(5.0 * k, 5.0 * k)), 0.5, s, egui::StrokeKind::Middle);
        }
        Tool::DistortTool => {
            let pts: Vec<(f32, f32)> = (0..=16).map(|i| {
                let t = i as f32 / 16.0;
                (3.0 + t * 14.0, 10.0 + 5.0 * (t * std::f32::consts::TAU * 2.0).sin())
            }).collect();
            line(&pts, s);
        }
        Tool::EnvelopeTool => {
            curve((3.0, 4.0), (8.0, 7.0), (12.0, 1.0), (17.0, 4.0), s);
            curve((3.0, 16.0), (8.0, 19.0), (12.0, 13.0), (17.0, 16.0), s);
            line(&[(3.0, 4.0), (3.0, 16.0)], thin);
            line(&[(17.0, 4.0), (17.0, 16.0)], thin);
            dot(10.0, 4.0, 1.4);
        }
        Tool::ExtrudeTool => {
            closed(&[(3.0, 8.0), (11.0, 8.0), (11.0, 17.0), (3.0, 17.0)], s);
            line(&[(3.0, 8.0), (8.0, 3.0), (16.0, 3.0), (16.0, 12.0), (11.0, 17.0)], thin);
            line(&[(11.0, 8.0), (16.0, 3.0)], thin);
        }
        Tool::Transparency => {
            p.rect_filled(Rect::from_min_max(at(3.0, 3.0), at(10.0, 17.0)), 1.0, c);
            p.rect_filled(Rect::from_min_max(at(10.0, 3.0), at(17.0, 17.0)), 1.0, c.linear_multiply(0.3));
        }
        Tool::InteractiveFill => {
            for i in 0..7 {
                let x = 3.0 + i as f32 * 2.0;
                p.rect_filled(Rect::from_min_max(at(x, 4.0), at(x + 2.0, 16.0)), 0.0, c.linear_multiply(1.0 - i as f32 * 0.13));
            }
            p.rect_stroke(Rect::from_min_max(at(3.0, 4.0), at(17.0, 16.0)), 1.0, thin, egui::StrokeKind::Middle);
        }
        Tool::MeshFill => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 3.0), at(17.0, 17.0)), 1.0, s, egui::StrokeKind::Middle);
            curve((10.0, 3.0), (7.0, 8.0), (13.0, 12.0), (10.0, 17.0), thin);
            curve((3.0, 10.0), (8.0, 7.0), (12.0, 13.0), (17.0, 10.0), thin);
            dot(10.0, 10.0, 1.6);
        }
        Tool::Eraser => {
            closed(&[(3.0, 12.0), (10.0, 5.0), (17.0, 12.0), (12.0, 17.0), (8.0, 17.0)], s);
            line(&[(6.5, 8.5), (13.5, 15.5)], thin);
        }
        Tool::Freehand => curve((3.0, 15.0), (6.0, 2.0), (12.0, 20.0), (17.0, 5.0), s),
        Tool::Bezier => {
            curve((3.0, 16.0), (4.0, 5.0), (16.0, 5.0), (17.0, 16.0), s);
            line(&[(3.0, 16.0), (4.0, 5.0)], thin);
            line(&[(17.0, 16.0), (16.0, 5.0)], thin);
            dot(4.0, 5.0, 1.6);
            dot(16.0, 5.0, 1.6);
        }
        Tool::Curve3 => {
            curve((3.0, 16.0), (6.0, 3.0), (14.0, 3.0), (17.0, 16.0), s);
            dot(3.0, 16.0, 1.6);
            dot(17.0, 16.0, 1.6);
            dot(10.0, 6.0, 1.6);
        }
        Tool::LiveSketch => {
            curve((3.0, 14.0), (6.0, 6.0), (10.0, 6.0), (17.0, 12.0), s);
            curve((4.0, 17.0), (8.0, 11.0), (12.0, 11.0), (16.0, 16.0), thin);
        }
        Tool::Pressure => {
            filled(&[(3.0, 15.0), (8.0, 9.0), (14.0, 5.5), (17.0, 4.0), (15.0, 7.0), (9.0, 12.0), (4.0, 16.5)], c);
        }
        Tool::SmartDraw => {
            curve((4.0, 7.0), (5.0, 3.0), (9.0, 6.0), (8.0, 9.0), thin);
            p.rect_stroke(Rect::from_min_max(at(9.0, 9.0), at(17.0, 17.0)), 1.0, s, egui::StrokeKind::Middle);
            filled(&[(5.5, 13.0), (8.5, 13.0), (7.0, 15.5)], c);
        }
        Tool::Rect => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 5.0), at(17.0, 15.0)), 1.5, s, egui::StrokeKind::Middle);
        }
        Tool::Rect3 => {
            closed(&[(3.0, 9.0), (12.0, 3.0), (17.0, 10.0), (8.0, 16.0)], s);
            dot(3.0, 9.0, 1.5);
            dot(12.0, 3.0, 1.5);
            dot(17.0, 10.0, 1.5);
        }
        Tool::Ellipse => {
            p.add(egui::epaint::EllipseShape::stroke(at(10.0, 10.0), vec2(7.5 * k, 5.5 * k), s));
        }
        Tool::Ellipse3 => {
            p.add(egui::epaint::EllipseShape::stroke(at(10.0, 10.0), vec2(7.5 * k, 5.0 * k), s));
            dot(2.5, 10.0, 1.5);
            dot(17.5, 10.0, 1.5);
            dot(10.0, 5.0, 1.5);
        }
        Tool::Polygon => {
            let pts: Vec<(f32, f32)> = (0..6).map(|i| {
                let a = std::f32::consts::TAU * i as f32 / 6.0;
                (10.0 + 7.5 * a.cos(), 10.0 + 7.5 * a.sin())
            }).collect();
            closed(&pts, s);
        }
        Tool::Star | Tool::ComplexStar => {
            let n = if tool == Tool::Star { 10 } else { 5 };
            let pts: Vec<(f32, f32)> = (0..n).map(|i| {
                let (a, rr) = if tool == Tool::Star {
                    (-std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 5.0, if i % 2 == 0 { 8.0 } else { 3.5 })
                } else {
                    (-std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * ((i * 2) % 5) as f32 / 5.0, 8.0)
                };
                (10.0 + rr * a.cos(), 10.5 + rr * a.sin())
            }).collect();
            closed(&pts, s);
        }
        Tool::Spiral => {
            let pts: Vec<(f32, f32)> = (0..60).map(|i| {
                let t = i as f32 / 60.0 * 2.6 * std::f32::consts::TAU;
                let rr = 0.6 + t * 0.42;
                (10.0 + rr * t.cos(), 10.0 + rr * t.sin())
            }).collect();
            line(&pts, thin);
        }
        Tool::GraphPaper => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 3.0), at(17.0, 17.0)), 0.0, s, egui::StrokeKind::Middle);
            line(&[(7.7, 3.0), (7.7, 17.0)], thin);
            line(&[(12.3, 3.0), (12.3, 17.0)], thin);
            line(&[(3.0, 7.7), (17.0, 7.7)], thin);
            line(&[(3.0, 12.3), (17.0, 12.3)], thin);
        }
        Tool::PerfectShape => {
            closed(&[(3.0, 14.0), (9.0, 4.0), (15.0, 14.0)], s);
            ring(14.0, 12.0, 4.0, thin);
        }
        Tool::Text => {
            line(&[(4.0, 4.0), (16.0, 4.0)], Stroke::new(2.2, c));
            line(&[(10.0, 4.0), (10.0, 17.0)], Stroke::new(2.2, c));
            line(&[(7.5, 17.0), (12.5, 17.0)], s);
        }
        Tool::Table => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 4.0), at(17.0, 16.0)), 1.0, s, egui::StrokeKind::Middle);
            line(&[(3.0, 8.0), (17.0, 8.0)], thin);
            line(&[(3.0, 12.0), (17.0, 12.0)], thin);
            line(&[(8.0, 4.0), (8.0, 16.0)], thin);
            line(&[(12.5, 4.0), (12.5, 16.0)], thin);
        }
        Tool::Dimension => {
            line(&[(3.0, 12.0), (17.0, 12.0)], s);
            line(&[(3.0, 7.0), (3.0, 16.0)], thin);
            line(&[(17.0, 7.0), (17.0, 16.0)], thin);
            filled(&[(3.5, 12.0), (6.5, 10.3), (6.5, 13.7)], c);
            filled(&[(16.5, 12.0), (13.5, 10.3), (13.5, 13.7)], c);
        }
        Tool::Connector => {
            p.rect_stroke(Rect::from_min_max(at(2.0, 3.0), at(7.0, 8.0)), 1.0, thin, egui::StrokeKind::Middle);
            p.rect_stroke(Rect::from_min_max(at(13.0, 12.0), at(18.0, 17.0)), 1.0, thin, egui::StrokeKind::Middle);
            line(&[(7.0, 5.5), (10.5, 5.5), (10.5, 14.5), (13.0, 14.5)], s);
        }
        Tool::Impact => {
            for i in 0..8 {
                let a = std::f32::consts::TAU * i as f32 / 8.0;
                line(&[(10.0 + 3.5 * a.cos(), 10.0 + 3.5 * a.sin()), (10.0 + 8.5 * a.cos(), 10.0 + 8.5 * a.sin())], s);
            }
        }
        Tool::SmartFill => {
            closed(&[(4.0, 9.0), (10.0, 3.0), (16.0, 9.0), (10.0, 15.0)], s);
            filled(&[(7.0, 9.0), (10.0, 6.0), (13.0, 9.0), (10.0, 12.0)], c);
            curve((16.0, 11.0), (19.0, 14.0), (17.0, 18.0), (16.0, 15.0), thin);
        }
        Tool::ShapeBuilder => {
            // Two overlapping squares with a stroke sweeping across them.
            p.rect_stroke(Rect::from_min_max(at(3.0, 3.0), at(12.0, 12.0)), 1.0, thin, egui::StrokeKind::Middle);
            p.rect_stroke(Rect::from_min_max(at(8.0, 8.0), at(17.0, 17.0)), 1.0, thin, egui::StrokeKind::Middle);
            curve((4.0, 14.0), (8.0, 9.0), (12.0, 11.0), (16.0, 5.0), s);
        }
        Tool::Eyedropper => {
            line(&[(4.0, 16.0), (12.0, 8.0)], Stroke::new(2.2, c));
            filled(&[(11.0, 5.0), (14.0, 2.5), (17.5, 6.0), (15.0, 9.0)], c);
            dot(3.5, 16.5, 1.4);
        }
    }
}

/// An eye (open, or shut with a slash).
pub fn eye_icon(p: &egui::Painter, r: Rect, open: bool, c: Color32) {
    let (cx, cy, w, h) = (r.center().x, r.center().y, r.width() * 0.42, r.height() * 0.26);
    let s = Stroke::new(1.3, c);
    for dir in [-1.0, 1.0] {
        p.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [pos2(cx - w, cy), pos2(cx - w * 0.4, cy + dir * h * 1.6), pos2(cx + w * 0.4, cy + dir * h * 1.6), pos2(cx + w, cy)],
            false,
            Color32::TRANSPARENT,
            s,
        ));
    }
    if open {
        p.circle_filled(pos2(cx, cy), h * 0.8, c);
    } else {
        p.line_segment([pos2(cx - w, cy + h * 1.4), pos2(cx + w, cy - h * 1.4)], s);
    }
}

/// A padlock, closed or open.
pub fn lock_icon(p: &egui::Painter, r: Rect, locked: bool, c: Color32) {
    let (cx, cy, k) = (r.center().x, r.center().y, r.width() / 14.0);
    let body = Rect::from_center_size(pos2(cx, cy + 2.0 * k), vec2(9.0 * k, 6.5 * k));
    let s = Stroke::new(1.3, c);
    if locked {
        p.rect_filled(body, 1.5, c);
    } else {
        p.rect_stroke(body, 1.5, s, egui::StrokeKind::Middle);
    }
    let shift = if locked { 0.0 } else { 3.0 * k };
    p.add(egui::epaint::CubicBezierShape::from_points_stroke(
        [pos2(cx - 3.0 * k + shift, body.top()), pos2(cx - 3.0 * k + shift, cy - 6.0 * k), pos2(cx + 3.0 * k + shift, cy - 6.0 * k), pos2(cx + 3.0 * k + shift, body.top())],
        false,
        Color32::TRANSPARENT,
        s,
    ));
}

/// An icon for an object type (as `Geometry::kind_name` gives it).
pub fn kind_icon(p: &egui::Painter, r: Rect, kind: &str, c: Color32) {
    let tool = match kind {
        "Rectangle" => Some(Tool::Rect),
        "Ellipse" => Some(Tool::Ellipse),
        "Polygon" => Some(Tool::Polygon),
        "Star" => Some(Tool::Star),
        "Text" => Some(Tool::Text),
        "Dimension" => Some(Tool::Dimension),
        "Connector" => Some(Tool::Connector),
        "Table" => Some(Tool::Table),
        "Curve" | "Path" => Some(Tool::Bezier),
        _ => None,
    };
    match tool {
        Some(t) => tool_icon(p, r, t, c),
        None if kind == "Bitmap" => {
            let b = r.shrink(r.width() * 0.12);
            p.rect_stroke(b, 2.0, Stroke::new(1.2, c), egui::StrokeKind::Middle);
            p.add(Shape::convex_polygon(vec![pos2(b.left() + 1.0, b.bottom() - 1.0), pos2(b.center().x - 1.0, b.center().y), pos2(b.right() - 1.0, b.bottom() - 1.0)], c, Stroke::NONE));
            p.circle_filled(pos2(b.right() - b.width() * 0.28, b.top() + b.height() * 0.3), b.width() * 0.1, c);
        }
        None => {
            // Groups and effect objects: two overlapping squares.
            let b = r.shrink(r.width() * 0.15);
            let a = Rect::from_min_size(b.min, b.size() * 0.62);
            p.rect_stroke(a, 1.5, Stroke::new(1.2, c), egui::StrokeKind::Middle);
            p.rect_stroke(a.translate(b.size() * 0.38), 1.5, Stroke::new(1.2, c), egui::StrokeKind::Middle);
        }
    }
}

/// A full-width list row with hover and selected highlights.
pub fn list_row(ui: &mut egui::Ui, height: f32, selected: bool, sense: Sense) -> (Rect, egui::Response) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    let fill = if selected { ACCENT.linear_multiply(0.35) } else if resp.hovered() { RAISED } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, 5.0, fill);
    (rect, resp)
}

/// A square icon button; true when clicked. `selected` fills it with the accent.
pub fn icon_button(ui: &mut egui::Ui, size: f32, selected: bool, draw: impl FnOnce(&egui::Painter, Rect, Color32)) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let fill = if selected {
        ACCENT
    } else if resp.hovered() {
        HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7.0, fill);
    let c = if selected || resp.hovered() { Color32::WHITE } else { TEXT };
    draw(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(size * 0.6)), c);
    resp
}

impl App {
    /// The toolbox: one button per slot showing that slot's last-used tool; a
    /// small corner mark opens its flyout (also on right-click or a press held a moment).
    pub fn toolbox_ui(&mut self, ui: &mut egui::Ui) {
        let shown = self.view.workspace.toolbox();
        let tip = |t: Tool| shown.iter().find(|s| s.0 == t).map_or("", |s| s.2);
        let label = |t: Tool| crate::TOOLS.iter().find(|s| s.0 == t).map_or("", |s| s.1);
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 3.0);
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            for (gi, group) in GROUPS.iter().enumerate() {
                let tools: Vec<Tool> = group.iter().copied().filter(|t| shown.iter().any(|s| s.0 == *t)).collect();
                if tools.is_empty() {
                    continue;
                }
                let id = egui::Id::unique(("toolslot", gi));
                let last: Tool = ui.ctx().data(|d| d.get_temp::<usize>(id)).and_then(|i| tools.get(i).copied()).unwrap_or(tools[0]);
                // The slot shows the active tool when it belongs here.
                let showing = if tools.contains(&self.tool) { self.tool } else { last };
                let active = tools.contains(&self.tool);
                let resp = ui.horizontal(|ui| {
                    ui.add_space(5.0);
                    icon_button(ui, 34.0, active, |p, r, c| tool_icon(p, r, showing, c))
                }).inner;
                if tools.len() > 1 {
                    // The flyout mark, bottom right.
                    let m = resp.rect.right_bottom() + vec2(-4.0, -4.0);
                    ui.painter().add(Shape::convex_polygon(vec![m, m + vec2(-5.0, 0.0), m + vec2(0.0, -5.0)], if active { Color32::WHITE } else { MUTED }, Stroke::NONE));
                }
                let resp = resp.on_hover_text(if tools.len() > 1 { format!("{}\n(right-click or hold for {} more)", tip(showing), tools.len() - 1) } else { tip(showing).to_string() });
                if resp.clicked() {
                    self.set_tool(showing);
                }
                let held = resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.press_start_time().is_some_and(|t| i.time - t > 0.35));
                let pop = egui::Id::unique(("toolpop", gi));
                if tools.len() > 1 && (resp.secondary_clicked() || held) {
                    ui.ctx().data_mut(|d| d.insert_temp(pop, true));
                }
                if ui.ctx().data(|d| d.get_temp::<bool>(pop)).unwrap_or(false) {
                    let area = egui::Area::new(pop).order(egui::Order::Foreground).fixed_pos(resp.rect.right_top() + vec2(6.0, -4.0));
                    let inner = area.show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                            for (ti, &t) in tools.iter().enumerate() {
                                let r = ui.horizontal(|ui| {
                                    let b = icon_button(ui, 30.0, self.tool == t, |p, r, c| tool_icon(p, r, t, c));
                                    let l = ui.add(egui::Label::new(label(t)).sense(Sense::click()));
                                    ui.add_space(10.0);
                                    b.clicked() || l.clicked()
                                });
                                if r.inner {
                                    self.set_tool(t);
                                    ui.ctx().data_mut(|d| {
                                        d.insert_temp(id, ti);
                                        d.insert_temp(pop, false);
                                    });
                                }
                            }
                        });
                    });
                    let clicked_away = ui.input(|i| i.pointer.any_pressed()) && !inner.response.contains_pointer() && !resp.contains_pointer();
                    if clicked_away || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        ui.ctx().data_mut(|d| d.insert_temp(pop, false));
                    }
                }
                // Groups of different kinds get a hairline between them.
                if matches!(gi, 3 | 7 | 9 | 12) {
                    let y = ui.cursor().top() + 1.0;
                    ui.painter().hline(ui.max_rect().left() + 10.0..=ui.max_rect().left() + 34.0, y, Stroke::new(1.0, LINE));
                    ui.add_space(4.0);
                }
            }
        });
        let _ = Pos2::ZERO;
    }
}

/// The middle of the app window, updated every frame, where dialogs first open.
static CENTRE: std::sync::Mutex<egui::Pos2> = std::sync::Mutex::new(egui::pos2(640.0, 400.0));

/// Notes the middle of the app window (called once a frame).
pub fn set_centre(p: egui::Pos2) {
    if let Ok(mut c) = CENTRE.lock() {
        *c = p;
    }
}

/// A dialog window that first opens centred in the app window instead of in the top-left
/// corner over the menus; after that it stays where the user moves it.
pub fn window(title: impl Into<egui::WidgetText>) -> egui::Window<'static> {
    let c = CENTRE.lock().map(|c| *c).unwrap_or(egui::pos2(640.0, 400.0));
    egui::Window::new(title).pivot(egui::Align2::CENTER_CENTER).default_pos(c)
}
