//! Curvexa core: document model, commands and undo.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! Units are points (1/72 in), origin top-left, Y down (same as SVG; PDF export
//! flips). Every edit goes through `Engine::apply(Command)`, so the GUI, CLI and
//! future scripting share one undoable path. Interactive drags use
//! `Engine::preview` + `commit`, which records one undo step per gesture.

use kurbo::{Affine, BezPath, Ellipse, ParamCurveNearest, PathEl, Point, Rect, Shape as _, Vec2};
use serde::{Deserialize, Serialize};

pub mod text;
pub mod blend;
pub mod contour;
pub mod envelope;
pub mod distort;
pub mod extrude;
pub mod lens;
pub mod pattern;
pub mod texture;
pub mod mesh;
pub mod media;
pub mod field;
pub mod fit;
pub mod fountain;
pub mod cms;
pub mod separations;
pub mod impose;
pub mod merge;
pub mod barcode;
pub mod technical;
pub mod cutting;
pub mod perspective;
pub mod revolve;
pub mod edit;
pub mod brush;
pub mod shaping;
pub mod extras;
pub mod nodes;
pub mod perfect;
pub mod library;
pub mod wizards;
pub mod scalebar;
pub mod postscript;

/// Image bytes stored as base64 text in the JSON file.
pub(crate) mod b64 {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer>(v: &Arc<[u8]>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<[u8]>, D::Error> {
        let s = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD.decode(s).map(Into::into).map_err(serde::de::Error::custom)
    }
}

pub const FORMAT: &str = "curvexa";
/// The format tag files had while the app was called OpenDraw; they still open.
pub const OLD_FORMAT: &str = "opendraw";
pub const FORMAT_VERSION: u32 = 1;

pub type ShapeId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Color {
    /// 0..=1 per channel.
    Rgb { r: f64, g: f64, b: f64 },
    /// 0..=1 per channel. Kept as CMYK in the document, never baked to RGB.
    Cmyk { c: f64, m: f64, y: f64, k: f64 },
    /// A spot ink (see [`Document::inks`]) at `tint` (0..=1). `c, m, y, k` are
    /// the ink's process stand-in at full strength, so the colour shows and
    /// converts without the ink list.
    Spot { ink: u32, tint: f64, c: f64, m: f64, y: f64, k: f64 },
}

/// A named spot ink (PANTONE or custom) printed on its own plate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ink {
    pub id: u32,
    pub name: String,
    /// Process stand-in at full strength, 0..=1.
    pub cmyk: [f64; 4],
}

impl Ink {
    pub fn at(&self, tint: f64) -> Color {
        let [c, m, y, k] = self.cmyk;
        Color::Spot { ink: self.id, tint: tint.clamp(0.0, 1.0), c, m, y, k }
    }
}

impl Color {
    pub const BLACK: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 };

    pub fn cmyk(c: f64, m: f64, y: f64, k: f64) -> Color {
        Color::Cmyk { c, m, y, k }
    }

    /// The process colour a spot ink at its tint stands for; other colours as they are.
    pub fn process(self) -> Color {
        match self {
            Color::Spot { tint, c, m, y, k, .. } => {
                let t = tint.clamp(0.0, 1.0);
                Color::Cmyk { c: c * t, m: m * t, y: y * t, k: k * t }
            }
            other => other,
        }
    }

    /// Display RGB.
    pub fn to_rgb(self) -> [f64; 3] {
        match self {
            Color::Rgb { r, g, b } => [r, g, b],
            Color::Cmyk { c, m, y, k } => cms::shown([c, m, y, k]),
            spot @ Color::Spot { .. } => spot.process().to_rgb(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Fill {
    None,
    Solid(Color),
    /// Two-colour linear fountain fill across the object's bounding box.
    /// `angle` in degrees, counter-clockwise from pointing right (CorelDRAW convention).
    Linear { start: Color, end: Color, angle: f64 },
    /// A repeated tile (see [`pattern`]); drawn as pieces by [`Shape::leaves`].
    Pattern(Box<pattern::Pattern>),
    /// A generated bitmap texture (see [`texture`]); drawn like a bitmap pattern.
    Texture(texture::Texture),
    /// A grid of coloured nodes blending into each other (see [`mesh`]).
    Mesh(Box<mesh::Mesh>),
    /// Fountain fill with any number of stops, linear, radial, conical or square (see [`fountain`]).
    Fountain(Box<fountain::Fountain>),
}

/// Start and end points of a linear fill spanning `bbox` at `angle` degrees.
pub fn gradient_line(bbox: Rect, angle: f64) -> (Point, Point) {
    let a = angle.to_radians();
    let d = Vec2::new(a.cos(), -a.sin()); // Y down
    let half = (bbox.width() / 2.0 * d.x).abs() + (bbox.height() / 2.0 * d.y).abs();
    let c = bbox.center();
    (c - d * half, c + d * half)
}

pub mod outline;

/// How an object's colours mix with what lies beneath: the standard blend
/// modes PDF, SVG and the renderer share.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// CorelDRAW's Add: the colours added (lightens).
    Add,
    /// CorelDRAW's Subtract: the colours added, less white (darkens).
    Subtract,
    /// CorelDRAW's Texturize: what is beneath, darkened by the object's greys.
    Texturize,
}

impl Blend {
    pub fn is_normal(&self) -> bool {
        *self == Blend::Normal
    }
}

/// Merge modes with CorelDRAW's names, in its order.
pub const BLENDS: [(Blend, &str); 19] = [
    (Blend::Normal, "Normal"),
    (Blend::Add, "Add"),
    (Blend::Subtract, "Subtract"),
    (Blend::Difference, "Difference"),
    (Blend::Multiply, "Multiply"),
    (Blend::Darken, "If Darker"),
    (Blend::Lighten, "If Lighter"),
    (Blend::Texturize, "Texturize"),
    (Blend::Hue, "Hue"),
    (Blend::Saturation, "Saturation"),
    (Blend::Luminosity, "Lightness"),
    (Blend::Screen, "Screen"),
    (Blend::Overlay, "Overlay"),
    (Blend::SoftLight, "Soft Light"),
    (Blend::HardLight, "Hard Light"),
    (Blend::ColorDodge, "Colour Dodge"),
    (Blend::ColorBurn, "Colour Burn"),
    (Blend::Exclusion, "Exclusion"),
    (Blend::Color, "Colour"),
];

/// A flat drop shadow: the object's silhouette, moved, feathered and tinted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    /// Offset in points, page directions (positive y = down).
    pub dx: f64,
    pub dy: f64,
    /// Feathering radius in points; 0 = a sharp edge.
    pub blur: f64,
    pub color: Color,
    /// 0..=1.
    pub opacity: f64,
    #[serde(default = "multiply")]
    pub blend: Blend,
}

fn multiply() -> Blend {
    Blend::Multiply
}

impl Default for Shadow {
    /// CorelDRAW's default flat shadow (about 2 mm down-right, softly feathered).
    fn default() -> Self {
        Shadow { dx: 5.7, dy: 5.7, blur: 4.3, color: Color::BLACK, opacity: 0.5, blend: Blend::Multiply }
    }
}
pub use outline::{Arrow, Cap, Join, Stroke};

/// Fountain transparency: the object fades from `start` to `end` opacity
/// (0..1) across its box, along `angle` (degrees, as fountain fills) or out from its centre.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fade {
    #[serde(default)]
    pub radial: bool,
    #[serde(default)]
    pub angle: f64,
    pub start: f64,
    pub end: f64,
}

impl Fade {
    /// The fade as a fountain of greys, white where the object is opaque.
    pub fn fountain(&self, bbox: Rect) -> fountain::Fountain {
        let grey = |v: f64| Color::Rgb { r: v, g: v, b: v };
        let kind = if self.radial { fountain::Kind::Radial } else { fountain::Kind::Linear };
        let mut f = fountain::Fountain::two(kind, grey(self.start), grey(self.end), self.angle);
        if self.radial {
            let r = bbox.width().hypot(bbox.height());
            f.frame = Some([r / bbox.width().max(1e-9), 0.0, 0.0, r / bbox.height().max(1e-9), 0.0, 0.0]);
        }
        f
    }

    /// The fade's two ends on the page for an object filling `bbox`: a line, or centre and rim.
    pub fn ends(&self, bbox: Rect) -> (Point, Point) {
        if self.radial {
            let c = bbox.center();
            (c, Point::new(c.x + bbox.width().hypot(bbox.height()) / 2.0, c.y))
        } else {
            gradient_line(bbox, self.angle)
        }
    }

    /// The opacity it averages out to (for formats that take one value).
    pub fn mean(&self) -> f64 {
        (self.start + self.end) / 2.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Geometry {
    /// Local origin at the top-left corner.
    Rect { w: f64, h: f64, radius: f64 },
    /// Local origin at the centre.
    Ellipse { rx: f64, ry: f64 },
    /// Part of an ellipse from `start` to `end` degrees (anticlockwise, 0 = right, as
    /// CorelDRAW measures): a closed wedge, or with `arc` only the curved edge.
    Pie { rx: f64, ry: f64, start: f64, end: f64, arc: bool },
    /// Regular polygon, or a star when `star` is the inner/outer radius ratio. Origin at the centre.
    Polygon { sides: u32, rx: f64, ry: f64, star: Option<f64> },
    Path(BezPath),
    /// Children are in the group's local space.
    Group(Vec<Shape>),
    /// Artistic text. Origin at the first line's baseline, left end. When
    /// `spans` is not empty it holds the content with per-run styles, and
    /// `text` is kept as its plain-text copy.
    Text {
        text: String,
        font: String,
        size: f64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        spans: Vec<text::TextSpan>,
        #[serde(default, skip_serializing_if = "text::Align::is_left")]
        align: text::Align,
        /// Paragraph text: lines wrap to this width (local units).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap: Option<f64>,
        /// Tab stops and drop cap.
        #[serde(default, skip_serializing_if = "text::Para::is_default")]
        para: text::Para,
    },
    /// PowerClip: `contents` drawn only inside `frame`. Both are in this
    /// shape's local space. The frame's fill shows behind the contents and
    /// its outline in front, as in CorelDRAW.
    Clip { frame: Box<Shape>, contents: Vec<Shape> },
    /// Live blend: `steps` in-between objects morphing `start` into `end`
    /// (both in this shape's local space), recomputed whenever drawn.
    /// `accel` and `color_accel` space the steps out (see [`blend::ease`]).
    Blend {
        start: Box<Shape>,
        end: Box<Shape>,
        steps: u32,
        #[serde(default, skip_serializing_if = "text::is_zero")]
        accel: f64,
        #[serde(default, skip_serializing_if = "text::is_zero")]
        color_accel: f64,
        #[serde(default)]
        opts: blend::Options,
    },
    /// Live contour: steps of `base`'s outline `gap` apart, stepping by
    /// `dir`, their colours going to `fill` / `line` (None = unchanged).
    Contour {
        base: Box<Shape>,
        dir: contour::Direction,
        steps: u32,
        gap: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Color>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<Color>,
        #[serde(default)]
        opts: contour::Options,
    },
    /// Live envelope: `base` warped from its bounding box into the shape
    /// bounded by `sides` (see [`envelope`]), both in this shape's local space.
    Envelope {
        base: Box<Shape>,
        sides: envelope::Sides,
        #[serde(default)]
        mapping: envelope::Mapping,
    },
    /// Live distortion of `base` about `centre` (local space).
    Distort { base: Box<Shape>, distortion: distort::Distortion, centre: Point },
    /// Live extrusion of `base` toward vanishing point `vp` (local space),
    /// `depth` the share of the way there (0..1).
    Extrude {
        base: Box<Shape>,
        kind: extrude::Kind,
        vp: Point,
        depth: f64,
        faces: extrude::Faces,
        /// 3D turn about x, y, z, degrees.
        #[serde(default)]
        rotation: [f64; 3],
        #[serde(default)]
        light: extrude::Light,
        /// Width of a bevel round the front face (0 = none).
        #[serde(default, skip_serializing_if = "text::is_zero")]
        bevel: f64,
    },
    /// Artistic media: `path` (local space) drawn as a shaped stroke, a
    /// stretched brush or sprayed objects (see [`media`]).
    Media { path: BezPath, media: media::Media },
    /// A dimension (see [`technical`]); points in the parent space.
    Dimension(Box<technical::Dimension>),
    /// A connector line between two points or objects (see [`technical`]).
    Connector(Box<technical::Connector>),
    /// `base` repeated round `centre` with `mirrors` mirror lines, live.
    Symmetry { base: Box<Shape>, mirrors: u32, centre: Point },
    /// `base` with its bounding box mapped onto `corners` (TL, TR, BR, BL), live.
    Perspective { base: Box<Shape>, corners: [Point; 4] },
    /// A profile spun round a vertical axis into a shaded 3D surface (see [`revolve`]).
    Revolve(Box<revolve::Revolve>),
    /// A PNG image filling the local rectangle (0, 0)-(w, h), top row at y = 0.
    /// `Arc` so undo snapshots share the bytes instead of copying them.
    Image {
        w: f64,
        h: f64,
        #[serde(with = "b64")]
        png: std::sync::Arc<[u8]>,
    },
}

impl Geometry {
    /// For text: its runs as laid out (wrapped for paragraph text), font, size,
    /// alignment and paragraph settings.
    pub fn text_runs(&self) -> Option<(Vec<text::TextSpan>, &str, f64, text::Align, text::Para)> {
        let Geometry::Text { text: t, font, size, spans, align, wrap, para } = self else { return None };
        let runs = text::runs(t, spans);
        let runs = match wrap {
            Some(w) => text::wrap_aligned(&runs, font, *size, *w, para, *align),
            None => runs,
        };
        let para = text::Para { frame_width: wrap.unwrap_or(0.0), ..para.clone() }.with_steps(&runs, *size);
        Some((runs, font, *size, *align, para))
    }

    /// For envelopes and distortions: the object inside, and the function
    /// that bends its outlines (local space).
    pub fn warp(&self) -> Option<(&Shape, Box<dyn Fn(&BezPath) -> BezPath + '_>)> {
        match self {
            Geometry::Envelope { base, sides, mapping } => {
                let frame = base.to_path().bounding_box();
                Some((base, Box::new(move |p: &BezPath| envelope::warp(p, frame, sides, *mapping))))
            }
            Geometry::Distort { base, distortion, centre } => {
                let frame = base.to_path().bounding_box();
                Some((base, Box::new(move |p: &BezPath| distort::apply(p, *centre, distortion, frame))))
            }
            Geometry::Perspective { base, corners } => {
                let frame = base.to_path().bounding_box();
                Some((base, Box::new(move |p: &BezPath| perspective::warp(p, frame, corners))))
            }
            _ => None,
        }
    }

    /// User-facing name of the object type.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Geometry::Rect { .. } => "Rectangle",
            Geometry::Ellipse { .. } => "Ellipse",
            Geometry::Pie { arc: false, .. } => "Pie",
            Geometry::Pie { arc: true, .. } => "Arc",
            Geometry::Polygon { star: Some(_), .. } => "Star",
            Geometry::Polygon { .. } => "Polygon",
            Geometry::Path(_) => "Curve",
            Geometry::Group(_) => "Group",
            Geometry::Text { .. } => "Text",
            Geometry::Image { .. } => "Bitmap",
            Geometry::Clip { .. } => "PowerClip",
            Geometry::Blend { .. } => "Blend",
            Geometry::Contour { .. } => "Contour",
            Geometry::Envelope { .. } => "Envelope",
            Geometry::Distort { distortion, .. } => distortion.name(),
            Geometry::Extrude { .. } => "Extrude",
            Geometry::Media { .. } => "Artistic Media",
            Geometry::Dimension(_) => "Dimension",
            Geometry::Connector(_) => "Connector",
            Geometry::Symmetry { .. } => "Symmetry",
            Geometry::Perspective { .. } => "Perspective",
            Geometry::Revolve(_) => "Revolve",
        }
    }

    pub fn to_local_path(&self) -> BezPath {
        match self {
            Geometry::Rect { w, h, radius } => close_subpaths(&Rect::new(0.0, 0.0, *w, *h).to_rounded_rect(*radius).to_path(0.1)),
            Geometry::Ellipse { rx, ry } => close_subpaths(&Ellipse::new(Point::ORIGIN, (*rx, *ry), 0.0).to_path(0.1)),
            Geometry::Pie { rx, ry, start, end, arc } => perfect::pie(*rx, *ry, *start, *end, if *arc { perfect::ArcKind::Arc } else { perfect::ArcKind::Pie }),
            Geometry::Polygon { sides, rx, ry, star } => {
                let sides = (*sides).max(3);
                let n = if star.is_some() { sides * 2 } else { sides };
                let mut p = BezPath::new();
                for i in 0..n {
                    let r = if i % 2 == 1 { star.unwrap_or(1.0) } else { 1.0 };
                    let a = std::f64::consts::TAU * i as f64 / n as f64 - std::f64::consts::FRAC_PI_2;
                    let pt = Point::new(rx * r * a.cos(), ry * r * a.sin());
                    if i == 0 { p.move_to(pt) } else { p.line_to(pt) }
                }
                p.close_path();
                p
            }
            Geometry::Path(p) => p.clone(),
            Geometry::Group(children) => children.iter().flat_map(|c| c.to_path().into_iter()).collect(),
            Geometry::Text { .. } => {
                let (runs, font, size, align, para) = self.text_runs().unwrap();
                text::layout_para(&runs, font, size, para.line_height(size), align, &para).into_iter().flat_map(|p| p.into_iter()).collect()
            }
            Geometry::Image { w, h, .. } => Rect::new(0.0, 0.0, *w, *h).to_path(0.1),
            Geometry::Clip { frame, .. } => frame.to_path(),
            Geometry::Blend { start, end, steps, accel, color_accel, opts } => {
                blend::layout(start, end, *steps, *accel, *color_accel, opts).iter().map(Shape::to_path).flat_map(|p| p.into_iter()).collect()
            }
            Geometry::Envelope { .. } | Geometry::Distort { .. } | Geometry::Perspective { .. } => {
                let (base, warp) = self.warp().unwrap();
                warp(&base.to_path())
            }
            Geometry::Media { path, media } => media::pieces(path, media, &Fill::None).iter().map(Shape::to_path).flat_map(|p| p.into_iter()).collect(),
            Geometry::Extrude { base, kind, vp, depth, faces, rotation, light, bevel } => {
                // Every face the same way round, so where they overlap they add up rather than cancel out.
                let one_way = |p: BezPath| if p.area() < 0.0 { p.reverse_subpaths() } else { p };
                extrude::faces(base, *kind, *vp, *depth, faces, *rotation, light, *bevel).iter().map(|f| one_way(f.to_path())).flat_map(|p| p.into_iter()).collect()
            }
            Geometry::Contour { base, dir, steps, gap, fill, line, opts } => {
                let rings = contour::steps(base, *dir, *steps, *gap, *fill, *line, *opts);
                std::iter::once(base.to_path()).chain(rings.iter().map(Shape::to_path)).flat_map(|p| p.into_iter()).collect()
            }
            Geometry::Dimension(d) => d.pieces(Color::BLACK, 0.5).iter().map(Shape::to_path).flat_map(|p| p.into_iter()).collect(),
            Geometry::Connector(c) => c.path(),
            Geometry::Revolve(r) => r.faces().iter().map(Shape::to_path).flat_map(|p| p.into_iter()).collect(),
            Geometry::Symmetry { base, mirrors, centre } => technical::symmetry_pieces(base, *mirrors, *centre).iter().map(Shape::to_path).flat_map(|p| p.into_iter()).collect(),
        }
    }
}

/// Makes every subpath that is closed (or ends within 1e-6 of its start) end
/// exactly at its start point, followed by `ClosePath`. Open subpaths are kept.
pub fn close_subpaths(p: &BezPath) -> BezPath {
    // Room for all of it at once: a big PDF has hundreds of thousands of these, and growing
    // each bit by bit wears the system's memory down.
    let mut out = BezPath::with_capacity(p.elements().len() + 1);
    let mut start = Point::ORIGIN;
    let finish = |out: &mut BezPath, start: Point, explicit_close: bool| {
        let els = out.elements_mut();
        let Some(last) = els.last_mut() else { return };
        let end = last.end_point().unwrap_or(start);
        let gap = (end - start).hypot();
        if matches!(last, PathEl::MoveTo(_)) || (!explicit_close && gap > 1e-6) {
            return;
        }
        if gap <= 1e-6 {
            match last {
                PathEl::LineTo(q) | PathEl::QuadTo(_, q) | PathEl::CurveTo(_, _, q) => *q = start,
                _ => {}
            }
        } else {
            out.line_to(start);
        }
        out.close_path();
    };
    for el in p.iter() {
        match el {
            PathEl::MoveTo(q) => {
                finish(&mut out, start, false);
                start = q;
                out.push(el);
            }
            PathEl::ClosePath => finish(&mut out, start, true),
            _ => out.push(el),
        }
    }
    finish(&mut out, start, false);
    out
}

fn is_default_lens(o: &lens::Options) -> bool {
    *o == lens::Options::default()
}

fn one() -> f64 {
    1.0
}

fn is_one(v: &f64) -> bool {
    *v == 1.0
}

pub enum BoolOp {
    Union,
    Intersect,
    Difference,
    Xor,
}

/// A contour without the specks the sweep leaves where outlines touch: far too small to see,
/// and offsetting them gives infinite numbers. Empty if it is nothing but a speck.
fn dusted(p: &BezPath) -> BezPath {
    let mut at = Point::ZERO;
    let mut out = BezPath::new();
    let mut drawn = false;
    for el in p.elements() {
        let speck = |pts: &[Point]| pts.iter().all(|q| (*q - at).hypot() < 1e-7);
        match *el {
            PathEl::MoveTo(q) => at = q,
            PathEl::LineTo(q) if speck(&[q]) => continue,
            PathEl::QuadTo(a, q) if speck(&[a, q]) => continue,
            PathEl::CurveTo(a, b, q) if speck(&[a, b, q]) => continue,
            PathEl::LineTo(q) | PathEl::QuadTo(_, q) | PathEl::CurveTo(_, _, q) => (at, drawn) = (q, true),
            PathEl::ClosePath => {}
        }
        out.push(*el);
    }
    if drawn { out } else { BezPath::new() }
}

/// Combines two closed paths. Outlines the sweep crashes on (it can, where curves nearly touch)
/// are tried again as fine straight lines, then refused.
pub(crate) fn sweep(a: &BezPath, b: &BezPath, fill: linesweeper::FillRule, op: linesweeper::BinaryOp) -> Result<BezPath, String> {
    let run = |a: &BezPath, b: &BezPath| std::panic::catch_unwind(|| linesweeper::binary_op(a, b, fill, op).map(|r| r.contours().flat_map(|c| dusted(&c.path)).collect::<BezPath>()));
    let lines = |p: &BezPath| {
        let mut out = BezPath::new();
        kurbo::flatten(p.iter(), 0.01, |e| out.push(e));
        out
    };
    match run(a, b).or_else(|_| run(&lines(a), &lines(b))) {
        Ok(Ok(p)) => Ok(p),
        Ok(Err(linesweeper::Error::NonClosedPath(_))) => Err("shaping needs closed curves".into()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("these outlines are too tangled to combine".into()),
    }
}

/// Boolean operation on two closed paths (non-zero fill), keeping curves.
pub fn boolean(a: &BezPath, b: &BezPath, op: BoolOp) -> Result<BezPath, String> {
    use linesweeper::BinaryOp as B;
    let op = match op {
        BoolOp::Union => B::Union,
        BoolOp::Intersect => B::Intersection,
        BoolOp::Difference => B::Difference,
        BoolOp::Xor => B::Xor,
    };
    let (a, b) = (&close_subpaths(a), &close_subpaths(b));
    sweep(a, b, linesweeper::FillRule::NonZero, op)
}

/// The area `p` fills under the even-odd rule, as a path filled by the non-zero rule
/// (overlaps cancel into holes; every other operation here reads paths as non-zero).
pub fn untangle_even_odd(p: &BezPath) -> Result<BezPath, String> {
    let p = close_subpaths(p);
    sweep(&p, &BezPath::new(), linesweeper::FillRule::EvenOdd, linesweeper::BinaryOp::Union)
}

/// A shape's cached local path, with the geometry it was built from. Copies carry it
/// along; it never makes two shapes unequal.
#[derive(Default)]
pub struct PathCache(std::sync::Mutex<Option<(Geometry, std::sync::Arc<BezPath>, Rect)>>);

impl Clone for PathCache {
    fn clone(&self) -> Self {
        PathCache(std::sync::Mutex::new(self.0.lock().map(|c| c.clone()).unwrap_or(None)))
    }
}

impl PartialEq for PathCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for PathCache {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("PathCache")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub id: ShapeId,
    pub geometry: Geometry,
    /// Maps the geometry's local space to page space.
    pub transform: Affine,
    pub fill: Fill,
    pub stroke: Option<Stroke>,
    /// 0 = invisible, 1 = opaque (uniform transparency).
    #[serde(default = "one")]
    pub opacity: f64,
    /// Fill by the even-odd rule instead of non-zero winding (CorelDRAW curves use even-odd).
    #[serde(default)]
    pub even_odd: bool,
    #[serde(default, skip_serializing_if = "Blend::is_normal")]
    pub blend: Blend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<Shadow>,
    /// Makes this object a lens over everything beneath it (see [`Page::drawn`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<lens::Lens>,
    #[serde(default, skip_serializing_if = "is_default_lens")]
    pub lens_opts: lens::Options,
    /// Print the fill / outline over what is beneath instead of knocking it out (prepress).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overprint_fill: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overprint_line: bool,
    /// Page-space clip paths (path, even-odd) this shape is drawn inside. Only
    /// set on the leaves of PowerClips; never saved.
    #[serde(skip)]
    pub clip: Vec<(BezPath, bool)>,
    /// Not drawn, printed or picked (Object > Hide).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Can't be picked on the canvas (Object > Lock).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Fountain transparency (on top of `opacity`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<Fade>,
    /// The local path last built from `geometry` (see [`Shape::local_path`]); never saved.
    #[serde(skip)]
    pub path_cache: PathCache,
    /// Pattern or texture transparency: the object shows through the lightness
    /// of this fill laid over it (white opaque, black clear), on top of the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Box<Fill>>,
    /// The mask's drawn pieces in page space, set on leaves by [`Shape::leaves`]; never saved.
    #[serde(skip)]
    pub mask_pieces: Option<std::sync::Arc<Vec<Shape>>>,
    /// A group or PowerClip whose transparency and merge mode work on it as one object, as in
    /// PDF and SVG, rather than on each piece (see [`Shape::pieces`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub together: bool,
    /// Real micrometres in one unit of the object's own space, if known: of pictures from
    /// microscopes, and of the scale bars made for them (see [`scalebar`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub micron: Option<f64>,
}

impl Shape {
    /// No fill, 0.5 pt black outline: CorelDRAW's defaults for new graphics.
    pub fn new(geometry: Geometry, transform: Affine) -> Self {
        Shape { id: 0, geometry, transform, fill: Fill::None, stroke: Some(Stroke::solid(Color::BLACK, 0.5)), opacity: 1.0, even_odd: false, blend: Blend::Normal, shadow: None, lens: None, lens_opts: Default::default(), overprint_fill: false, overprint_line: false, clip: vec![], hidden: false, locked: false, fade: None, path_cache: PathCache::default(), mask: None, mask_pieces: None, together: false, micron: None }
    }

    /// A child of this group or PowerClip, moved into this shape's parent space.
    pub fn adopt(&self, child: &Shape) -> Shape {
        let mut c = child.clone();
        c.transform = self.transform * c.transform;
        c.opacity *= self.opacity;
        if c.blend.is_normal() {
            // Limitation: a group's blend mode is applied to each child, not to the group as one layer.
            c.blend = self.blend;
        }
        c.clip.splice(0..0, self.clip.iter().cloned());
        // Limitation: a group's fade is applied to each piece across its own box, not across the group.
        if c.fade.is_none() {
            c.fade = self.fade;
        }
        if c.lens.is_none() {
            c.lens = self.lens;
            c.lens_opts = self.lens_opts.clone();
        }
        c
    }

    /// For a shadow piece (a leaf with `shadow` set): the shapes whose
    /// silhouette casts the shadow, in page space.
    pub fn silhouette(&self) -> Vec<Shape> {
        let mut s = self.clone();
        s.shadow = None;
        s.leaves()
    }

    /// The drawable pieces, back to front. An object with a shadow first gives
    /// a shadow piece: a copy of itself with `shadow` set, which is drawn as
    /// the shadow of its [`Shape::silhouette`] and not as itself.
    pub fn leaves(&self) -> Vec<Shape> {
        self.parts(true)
    }

    /// As [`Shape::leaves`], but see-through groups that mix as one object ([`Shape::together`])
    /// stay whole: a group, placed on the page, of the pieces drawn in it.
    pub fn pieces(&self) -> Vec<Shape> {
        self.parts(false)
    }

    /// Something of this group or PowerClip is a lens, which looks through to what is beneath.
    pub fn has_lens(&self) -> bool {
        self.lens.is_some()
            || match &self.geometry {
                Geometry::Group(v) => v.iter().any(Shape::has_lens),
                Geometry::Clip { contents, .. } => contents.iter().any(Shape::has_lens),
                _ => false,
            }
    }

    fn parts(&self, flat: bool) -> Vec<Shape> {
        if self.shadow.is_some() {
            let mut rest = self.clone();
            rest.shadow = None;
            return std::iter::once(self.clone()).chain(rest.parts(flat)).collect();
        }
        if let Some(m) = &self.mask {
            // The mask is laid over the whole object once, so its tiles line up across all the pieces.
            let mut plain = self.clone();
            plain.mask = None;
            let mut over = Shape::new(Geometry::Path(self.geometry.to_local_path()), self.transform);
            (over.fill, over.stroke, over.even_odd) = (m.as_ref().clone(), None, self.even_odd);
            let mut pieces = over.leaves();
            for p in &mut pieces {
                match &mut p.fill {
                    Fill::Solid(c) => *c = cms::share(*c),
                    Fill::Linear { start, end, .. } => (*start, *end) = (cms::share(*start), cms::share(*end)),
                    Fill::Fountain(f) => f.stops.iter_mut().for_each(|s| s.color = cms::share(s.color)),
                    _ => {}
                }
                if let Some(s) = &mut p.stroke {
                    s.color = cms::share(s.color);
                }
            }
            let pieces = std::sync::Arc::new(pieces);
            plain.mask_pieces = Some(pieces.clone());
            return plain
                .parts(flat)
                .into_iter()
                .map(|mut l| {
                    l.mask_pieces = Some(pieces.clone());
                    l
                })
                .collect();
        }
        let see_through = self.opacity < 1.0 || !self.blend.is_normal() || self.fade.is_some() || self.mask_pieces.is_some();
        // Limitation: a fade over a PowerClip is still worked out piece by piece, as pieces reach past the frame.
        if !flat && self.together && see_through && matches!((&self.geometry, self.fade), (Geometry::Group(_), _) | (Geometry::Clip { .. }, None)) {
            let mut inside = self.clone();
            (inside.opacity, inside.blend, inside.fade, inside.mask_pieces) = (1.0, Blend::Normal, None, None);
            inside.clip.clear();
            let mut whole = self.clone();
            (whole.geometry, whole.transform, whole.stroke) = (Geometry::Group(inside.parts(false)), Affine::IDENTITY, None);
            whole.path_cache = PathCache::default();
            return vec![whole];
        }
        // An outline behind the fill, or drawn with a flat nib, is a piece of its own.
        let plain = matches!(self.geometry, Geometry::Rect { .. } | Geometry::Ellipse { .. } | Geometry::Pie { .. } | Geometry::Polygon { .. } | Geometry::Path(_) | Geometry::Text { .. });
        if let Some(st) = self.stroke.as_ref().filter(|s| plain && (s.behind || s.nib.is_some())) {
            let (behind, nib) = (st.behind, st.nib);
            let (mut area, mut line) = (self.clone(), self.clone());
            (area.stroke, line.fill) = (None, Fill::None);
            if let Some(s) = line.stroke.as_mut() {
                (s.behind, s.nib) = (false, None);
            }
            if let Some(o) = nib.and_then(|(stretch, angle)| edit::nib_outline(&line, stretch, angle)) {
                line = Shape { id: self.id, clip: self.clip.clone(), ..o };
            }
            let (line, area) = (line.parts(flat), if matches!(self.fill, Fill::None) { vec![] } else { area.parts(flat) });
            return if behind { line.into_iter().chain(area).collect() } else { area.into_iter().chain(line).collect() };
        }
        match &self.geometry {
            Geometry::Group(children) => children.iter().flat_map(|c| self.adopt(c).parts(flat)).collect(),
            // Start object at the back, the steps, the end object in front.
            Geometry::Blend { start, end, steps, accel, color_accel, opts } => blend::layout(start, end, *steps, *accel, *color_accel, opts)
                .into_iter()
                .flat_map(|c| self.adopt(&c).parts(flat))
                .collect(),
            Geometry::Contour { base, dir, steps, gap, fill, line, opts } => {
                let rings = contour::steps(base, *dir, *steps, *gap, *fill, *line, *opts);
                let base = base.as_ref().clone();
                let order: Vec<Shape> = match dir {
                    contour::Direction::Outside => rings.into_iter().chain([base]).collect(),
                    _ => std::iter::once(base).chain(rings).collect(),
                };
                order.iter().flat_map(|c| self.adopt(c).parts(flat)).collect()
            }
            // Each piece warped; bitmaps stay as they are.
            // Limitation: bitmaps inside an envelope or distortion are not distorted.
            Geometry::Envelope { .. } | Geometry::Distort { .. } | Geometry::Perspective { .. } => {
                let (base, warp) = self.geometry.warp().unwrap();
                base.leaves()
                    .into_iter()
                    .map(|mut l| {
                        if !matches!(l.geometry, Geometry::Image { .. }) {
                            l.geometry = Geometry::Path(warp(&l.to_path()));
                            l.transform = Affine::IDENTITY;
                        }
                        for c in &mut l.clip {
                            c.0 = warp(&c.0);
                        }
                        self.adopt(&l)
                    })
                    .collect()
            }
            // Dimensions and connectors draw in their outline colour and width.
            Geometry::Dimension(d) => {
                let (c, w) = self.stroke.as_ref().map_or((Color::BLACK, 0.5), |s| (s.color, s.width));
                d.pieces(c, w).iter().map(|p| self.adopt(p)).collect()
            }
            Geometry::Connector(c) => {
                let mut p = self.clone();
                (p.geometry, p.fill, p.transform) = (Geometry::Path(c.path()), Fill::None, Affine::IDENTITY);
                vec![self.adopt(&p)]
            }
            Geometry::Symmetry { base, mirrors, centre } => technical::symmetry_pieces(base, *mirrors, *centre).iter().flat_map(|c| self.adopt(c).parts(flat)).collect(),
            Geometry::Revolve(r) => r.faces().iter().map(|f| {
                let mut f = self.adopt(f);
                f.blend = self.blend;
                f
            }).collect(),
            Geometry::Media { path, media } => media::pieces(path, media, &self.fill)
                .into_iter()
                .map(|mut p| {
                    // The pieces take the media object's transparency and blend.
                    p.blend = self.blend;
                    p.lens = self.lens;
                    p.lens_opts = self.lens_opts.clone();
                    self.adopt(&p)
                })
                .collect(),
            Geometry::Extrude { base, kind, vp, depth, faces, rotation, light, bevel } => extrude::faces(base, *kind, *vp, *depth, faces, *rotation, light, *bevel)
                .into_iter()
                .flat_map(|c| self.adopt(&c).parts(flat))
                .collect(),
            Geometry::Clip { frame, contents } => {
                let frame = self.adopt(frame);
                let mut inside = frame.clone();
                (inside.fill, inside.stroke) = (Fill::None, None);
                let clip = (outline::closed_only(&frame.to_path()), frame.even_odd);
                // Frame fill, then the clipped contents, then the frame outline.
                let mut back = frame.clone();
                back.stroke = None;
                let mut front = frame;
                front.fill = Fill::None;
                let mut out = back.parts(flat);
                for c in contents {
                    let mut c = self.adopt(c);
                    c.clip.push(clip.clone());
                    out.extend(c.parts(flat));
                }
                out.extend(front.parts(flat));
                out
            }
            // Characters with their own colour become separately filled pieces.
            Geometry::Text { spans, .. } if spans.iter().any(|s| s.color.is_some()) => {
                let (runs, font, size, align, para) = self.geometry.text_runs().unwrap();
                let mut pieces: Vec<(Option<Color>, BezPath)> = vec![];
                for (span, path) in runs.iter().zip(text::layout_para(&runs, font, size, para.line_height(size), align, &para)) {
                    match pieces.iter_mut().find(|(c, _)| *c == span.color) {
                        Some((_, p)) => p.extend(path),
                        None => pieces.push((span.color, path)),
                    }
                }
                pieces
                    .into_iter()
                    .map(|(color, path)| {
                        let mut s = self.clone();
                        s.geometry = Geometry::Path(path);
                        if let Some(c) = color {
                            s.fill = Fill::Solid(c);
                        }
                        s
                    })
                    .collect()
            }
            // A picture has no fill, even if a file gives it one.
            Geometry::Image { .. } => vec![Shape { fill: Fill::None, ..self.clone() }],
            _ => match &self.fill {
                Fill::Pattern(p) => pattern::expand(self, p),
                Fill::Texture(t) => pattern::expand(self, &t.as_pattern()),
                Fill::Mesh(m) => mesh::expand(self, m),
                Fill::Fountain(f) if !f.native(self.bbox()) => fountain::expand(self, f),
                _ => vec![self.clone()],
            },
        }
    }

    /// Outline in page coordinates.
    pub fn to_path(&self) -> BezPath {
        self.transform * self.local_path()
    }

    /// The geometry's own path. Text, effects and groups are slow to build (text is shaped,
    /// contours offset), and hit tests, snapping and bounding boxes ask for it again and
    /// again, so it is kept with the geometry it came from and rebuilt only when that changes.
    pub fn local_path(&self) -> BezPath {
        if Self::cheap(&self.geometry) {
            return self.geometry.to_local_path();
        }
        (*self.cached().0).clone()
    }

    /// Geometry whose path is quicker to build than to look up.
    fn cheap(g: &Geometry) -> bool {
        matches!(g, Geometry::Rect { .. } | Geometry::Ellipse { .. } | Geometry::Pie { .. } | Geometry::Polygon { .. } | Geometry::Path(_) | Geometry::Image { .. })
    }

    /// The cached local path and its bounding box, rebuilt when the geometry has changed.
    // Limitation: the check compares the whole geometry (deep for big groups, and bitmap bytes
    // inside them, compared with memcmp); a revision number
    // on Shape would make it O(1) if group-heavy pages show it.
    fn cached(&self) -> (std::sync::Arc<BezPath>, Rect) {
        let mut cache = self.path_cache.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((g, path, b)) = cache.as_ref() {
            if *g == self.geometry {
                return (path.clone(), *b);
            }
        }
        let path = std::sync::Arc::new(self.geometry.to_local_path());
        let b = path.bounding_box();
        *cache = Some((self.geometry.clone(), path.clone(), b));
        (path, b)
    }

    /// The geometry's own bounding box, without building a path where it can be avoided.
    pub fn local_bbox(&self) -> Rect {
        match &self.geometry {
            Geometry::Rect { w, h, .. } => Rect::new(0.0, 0.0, *w, *h).abs(),
            Geometry::Ellipse { rx, ry } => Rect::new(-rx.abs(), -ry.abs(), rx.abs(), ry.abs()),
            Geometry::Image { w, h, .. } => Rect::new(0.0, 0.0, *w, *h).abs(),
            Geometry::Path(p) => p.bounding_box(),
            g if Self::cheap(g) => g.to_local_path().bounding_box(),
            _ => self.cached().1,
        }
    }

    pub fn bbox(&self) -> Rect {
        // Moved and scaled only (no rotation or skew): the local box's corners, mapped.
        let c = self.transform.as_coeffs();
        if c[1] == 0.0 && c[2] == 0.0 {
            let b = self.local_bbox();
            return Rect::from_points(self.transform * Point::new(b.x0, b.y0), self.transform * Point::new(b.x1, b.y1));
        }
        self.to_path().bounding_box()
    }

    /// Is `pt` (page coords) on the filled area or within `tol` of the outline?
    pub fn hit(&self, pt: Point, tol: f64) -> bool {
        let inside = |(p, eo): &(BezPath, bool)| {
            let w = p.winding(pt);
            if *eo { w % 2 != 0 } else { w != 0 }
        };
        if !self.clip.iter().all(inside) {
            return false;
        }
        match &self.geometry {
            Geometry::Group(_) | Geometry::Clip { .. } | Geometry::Blend { .. } | Geometry::Contour { .. } | Geometry::Envelope { .. } | Geometry::Distort { .. } | Geometry::Extrude { .. } | Geometry::Media { .. } | Geometry::Dimension(_) | Geometry::Connector(_) | Geometry::Symmetry { .. } | Geometry::Perspective { .. } | Geometry::Revolve(_) => {
                // The box first (cached), so effects far from the pointer are not expanded.
                let reach = tol + self.widest_half_stroke() + EFFECT_MARGIN;
                if !self.bbox().inflate(reach, reach).contains(pt) {
                    return false;
                }
                // A drop shadow's piece is the whole object again (with its shadow): hitting it
                // would expand the object forever. The object is hit through its own pieces.
                return self.leaves().iter().filter(|l| l.shadow.is_none()).any(|l| l.hit(pt, tol));
            }
            // Easier to grab than the glyph outlines.
            Geometry::Text { .. } | Geometry::Image { .. } => return self.bbox().inflate(tol, tol).contains(pt),
            _ => {}
        }
        // A thick outline reaches half its width beyond the path: widen first, then test the box.
        let tol = tol.max(self.stroke.as_ref().map_or(0.0, |s| s.width / 2.0));
        if !self.bbox().inflate(tol, tol).contains(pt) {
            return false;
        }
        let path = self.to_path();
        let w = outline::closed_only(&path).winding(pt);
        if self.fill != Fill::None && (if self.even_odd { w % 2 != 0 } else { w != 0 }) {
            return true;
        }
        path.segments().any(|seg| seg.nearest(pt, 0.01).distance_sq <= tol * tol)
    }

    /// Half the widest outline in this object or anything inside a group or PowerClip.
    fn widest_half_stroke(&self) -> f64 {
        let own = self.stroke.as_ref().map_or(0.0, |s| s.width / 2.0);
        let kids = match &self.geometry {
            Geometry::Group(children) => children.iter().map(Shape::widest_half_stroke).fold(0.0, f64::max),
            Geometry::Clip { frame, contents } => contents.iter().map(Shape::widest_half_stroke).fold(frame.widest_half_stroke(), f64::max),
            _ => 0.0,
        };
        own.max(kids)
    }
}

impl Fill {
    /// The fill as a fountain fill, if it is one: a `Linear` fill is the two-stop linear
    /// fountain it draws as (same gradient line), so the Interactive Fill tool can edit it.
    pub fn as_fountain(&self) -> Option<std::borrow::Cow<'_, fountain::Fountain>> {
        match self {
            Fill::Fountain(f) => Some(std::borrow::Cow::Borrowed(f)),
            Fill::Linear { start, end, angle } => Some(std::borrow::Cow::Owned(fountain::Fountain::two(fountain::Kind::Linear, *start, *end, *angle))),
            _ => None,
        }
    }
}

/// How far past an effect's outline its pieces may still reach (arrow heads, extrusion
/// edges, artistic media strokes), for the quick box test in [`Shape::hit`].
const EFFECT_MARGIN: f64 = 24.0;

/// Moves one point of a path. `which` is 2 for the element's end point (the
/// node) or 0/1 for its control points. Dragging a node carries its adjacent
/// control points with it, and the closing node of a closed subpath with it.
pub fn move_path_point(path: &mut BezPath, elem: usize, which: usize, d: Vec2) {
    let els = path.elements_mut();
    let Some(el) = els.get_mut(elem) else { return };
    let mv = |p: &mut Point| *p += d;
    match (el, which) {
        (PathEl::CurveTo(a, _, _), 0) | (PathEl::QuadTo(a, _), 0) => return mv(a),
        (PathEl::CurveTo(_, b, _), 1) => return mv(b),
        (PathEl::MoveTo(p), _) | (PathEl::LineTo(p), _) | (PathEl::QuadTo(_, p), _) => mv(p),
        (PathEl::CurveTo(_, b, p), _) => {
            mv(b);
            mv(p)
        }
        (PathEl::ClosePath, _) => return,
    }
    if let Some(PathEl::CurveTo(a, _, _)) = els.get_mut(elem + 1) {
        mv(a);
    }
    // Node is the start of a subpath whose last segment returns to it: move that end too.
    if let PathEl::MoveTo(start) = els[elem] {
        let old = start - d;
        let end = els[elem + 1..].iter().position(|e| matches!(e, PathEl::MoveTo(_))).map_or(els.len(), |i| elem + 1 + i);
        let last = els[..end].iter().rposition(|e| !matches!(e, PathEl::ClosePath));
        if let Some(i) = last.filter(|&i| i > elem) {
            match &mut els[i] {
                PathEl::LineTo(p) | PathEl::QuadTo(_, p) if (*p - old).hypot() < 1e-6 => mv(p),
                PathEl::CurveTo(_, b, p) if (*p - old).hypot() < 1e-6 => {
                    mv(b);
                    mv(p)
                }
                _ => {}
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    /// Bottom to top.
    pub shapes: Vec<Shape>,
}

impl Layer {
    pub fn new(name: impl Into<String>) -> Self {
        Layer { name: name.into(), visible: true, locked: false, shapes: vec![] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    /// Bottom to top.
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub guides: Vec<Guide>,
    /// The page's name (Layout > Rename Page); empty = "Page n".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    /// A vertical guide sits at x = `pos`, a horizontal one at y = `pos`.
    pub vertical: bool,
    pub pos: f64,
    /// An angled guideline: turned this many degrees about the point `at` along it.
    #[serde(default, skip_serializing_if = "guide_zero")]
    pub angle: f64,
    #[serde(default, skip_serializing_if = "guide_zero")]
    pub at: f64,
    /// A locked guideline cannot be dragged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Its own colour (red, green, blue); None = the usual blue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
}

fn guide_zero(v: &f64) -> bool {
    *v == 0.0
}

impl Guide {
    /// A point on the guideline and its direction (unit length).
    pub fn line(&self) -> (Point, kurbo::Vec2) {
        let (p, base) = if self.vertical { (Point::new(self.pos, self.at), 90.0) } else { (Point::new(self.at, self.pos), 0.0) };
        (p, kurbo::Vec2::from_angle((base + self.angle).to_radians()))
    }

    /// How far `q` is from the guideline.
    pub fn distance(&self, q: Point) -> f64 {
        let (p, d) = self.line();
        d.cross(q - p).abs()
    }

    /// The point of the guideline nearest `q`.
    pub fn nearest(&self, q: Point) -> Point {
        let (p, d) = self.line();
        p + d * d.dot(q - p)
    }
}

impl Page {
    /// Everything drawn on the page's visible layers, back to front, as
    /// (layer index, piece); see-through groups that mix as one object are one piece (a group
    /// of pieces). Lenses are worked out here: each lens adds a
    /// changed, clipped copy of every piece beneath it, then itself.
    // Limitation: each piece of a lens group acts as its own lens.
    pub fn drawn(&self) -> Vec<(usize, Shape)> {
        // Limitation: on a page with a lens such groups come piece by piece, as lenses work on single pieces.
        let lens = self.layers.iter().filter(|l| l.visible).flat_map(|l| &l.shapes).any(Shape::has_lens);
        self.drawn_until(None, lens).0
    }

    /// As [`Page::drawn`], with every group taken apart (for formats without group transparency).
    pub fn drawn_flat(&self) -> Vec<(usize, Shape)> {
        self.drawn_until(None, true).0
    }

    /// As [`Page::drawn`], stopping at top-level object `stop` if given; then
    /// also returns the views that object's first lens piece adds (live, not frozen).
    fn drawn_until(&self, stop: Option<ShapeId>, flat: bool) -> (Vec<(usize, Shape)>, Option<Vec<Shape>>) {
        let mut out: Vec<(usize, Shape)> = vec![];
        for (li, layer) in self.layers.iter().enumerate().filter(|(_, l)| l.visible) {
            for shape in layer.shapes.iter().filter(|s| !s.hidden) {
                let pieces = shape.parts(flat);
                let lensed: Vec<&Shape> = pieces.iter().filter(|p| p.lens.is_some() && p.shadow.is_none()).collect();
                if shape.lens.is_some() && lensed.len() > 1 {
                    // A lens group acts as one lens over the area of all its pieces (not of those clipped to another).
                    let own = lensed.iter().map(|p| p.clip.len()).min().unwrap_or(0);
                    let mut whole = lensed[0].clone();
                    whole.clip.truncate(own);
                    whole.geometry = Geometry::Path(lensed.iter().filter(|p| p.clip.len() == own).flat_map(|p| p.to_path()).collect());
                    (whole.transform, whole.even_odd) = (Affine::IDENTITY, false);
                    let lens = whole.lens.unwrap();
                    // Shadows go first, then the view through the lens, then the pieces' faces.
                    out.extend(pieces.iter().filter(|p| p.shadow.is_some()).map(|p| (li, p.clone())));
                    let below: Vec<&Shape> = out.iter().map(|(_, b)| b).collect();
                    if stop == Some(shape.id) {
                        return (out.clone(), Some(lens::views(&lens, &whole, &below)));
                    }
                    let views = match &shape.lens_opts.frozen {
                        Some(f) => f.iter().map(|v| lens::place(v, shape)).collect(),
                        None => lens::views(&lens, &whole, &below),
                    };
                    out.extend(views.into_iter().map(|v| (li, v)));
                    for p in pieces.iter().filter(|p| p.shadow.is_none()) {
                        out.push((li, if p.lens.is_some() { lens::face(&lens, p) } else { p.clone() }));
                    }
                    continue;
                }
                for piece in pieces {
                    match piece.lens.filter(|_| piece.shadow.is_none()) {
                        Some(lens) => {
                            let below: Vec<&Shape> = out.iter().map(|(_, b)| b).collect();
                            if stop == Some(shape.id) {
                                return (out.clone(), Some(lens::views(&lens, &piece, &below)));
                            }
                            let views = match &piece.lens_opts.frozen {
                                Some(f) => f.iter().map(|v| lens::place(v, &piece)).collect(),
                                None => lens::views(&lens, &piece, &below),
                            };
                            out.extend(views.into_iter().map(|v| (li, v)));
                            out.push((li, lens::face(&lens, &piece)));
                        }
                        None => out.push((li, piece)),
                    }
                }
            }
        }
        (out, None)
    }

    /// Topmost shape under `pt` on a visible, unlocked layer.
    pub fn hit(&self, pt: Point, tol: f64) -> Option<ShapeId> {
        self.layers
            .iter()
            .rev()
            .filter(|l| l.visible && !l.locked)
            .flat_map(|l| l.shapes.iter().rev())
            .filter(|s| !s.hidden && !s.locked)
            .find(|s| s.hit(pt, tol))
            .map(|s| s.id)
    }

    /// Shapes fully inside `r` on visible, unlocked layers.
    pub fn inside(&self, r: Rect) -> Vec<ShapeId> {
        self.layers
            .iter()
            .filter(|l| l.visible && !l.locked)
            .flat_map(|l| &l.shapes)
            .filter(|s| !s.hidden && !s.locked && r.contains_rect(s.bbox()))
            .map(|s| s.id)
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    /// Layout > Page Number Settings: the first page's number and the style (see [`edit::page_number`]).
    #[serde(default, skip_serializing_if = "edit::PageNumbering::is_default")]
    pub page_numbering: edit::PageNumbering,
    pub format: String,
    pub version: u32,
    pub pages: Vec<Page>,
    pub next_id: ShapeId,
    /// Vector patterns made from drawings (Object > Create Pattern), for pattern fills.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<pattern::Pattern>,
    /// Spot inks the document's colours refer to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inks: Vec<Ink>,
    /// Bleed: how far (points) artwork may run past the page edge and still print.
    #[serde(default, skip_serializing_if = "text::is_zero")]
    pub bleed: f64,
    /// Drawing scale for dimensions: one page unit is this many real units (1:n).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub drawing_scale: f64,
    /// Object Styles (see [`edit::ObjectStyle`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub styles: Vec<edit::ObjectStyle>,
    /// Colour Styles: named colours used across the document.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub color_styles: Vec<edit::ColorStyle>,
    /// Page-number fields kept up to date.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub page_fields: Vec<edit::PageField>,
    /// Clone Effect links (source, clone): the clone's effect follows the source's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effect_clones: Vec<(ShapeId, ShapeId)>,
    /// Object Data: named fields per object (Name, Cost, Comments ...).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub object_data: std::collections::BTreeMap<ShapeId, std::collections::BTreeMap<String, String>>,
    /// Clone links (master, clone): a clone takes its master's shape and look, keeping its own place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clones: Vec<(ShapeId, ShapeId)>,
    /// Document properties: Title, Subject, Author, Keywords, Notes ...
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub info: std::collections::BTreeMap<String, String>,
    /// Symbols and where they are used (symbol, instance group).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<library::Symbol>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbol_uses: Vec<(u32, ShapeId)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tables: Vec<library::Table>,
    /// Master layers: drawn beneath every page's own layers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub master: Vec<Layer>,
    /// Objects paragraph text wraps round, with the gap kept (points).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_wraps: Vec<(ShapeId, f64)>,
    /// Text fitted to paths (text, path): the text follows the path as it changes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_paths: Vec<(ShapeId, ShapeId)>,
    /// Linked paragraph text frames (from, to): what doesn't fit in `from` flows on into `to`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_links: Vec<(ShapeId, ShapeId)>,
    /// PowerClips whose contents are not locked to the frame: moving the frame leaves them where they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loose_clips: Vec<ShapeId>,
}

impl Default for Document {
    fn default() -> Self {
        Document::new(595.276, 841.89) // A4
    }
}

impl Document {
    /// One page, one layer.
    pub fn new(width: f64, height: f64) -> Self {
        Document {
            page_numbering: Default::default(),
            format: FORMAT.into(),
            version: FORMAT_VERSION,
            pages: vec![Page { width, height, layers: vec![Layer::new("Layer 1")], guides: vec![], name: String::new() }],
            next_id: 1,
            patterns: vec![],
            inks: vec![],
            bleed: 0.0,
            drawing_scale: 1.0,
            styles: vec![],
            color_styles: vec![],
            page_fields: vec![],
            effect_clones: vec![],
            object_data: Default::default(),
            clones: vec![],
            info: Default::default(),
            symbols: vec![],
            symbol_uses: vec![],
            tables: vec![],
            master: vec![],
            text_wraps: vec![],
            text_paths: vec![],
            text_links: vec![],
            loose_clips: vec![],
        }
    }

    /// Reads the JSON. A number that had gone wrong (infinite or undefined) was saved as `null`:
    /// it is read as 0, so one spoilt object does not cost the whole drawing.
    fn read_json(s: &str) -> Result<Self, String> {
        let mut fixed = std::borrow::Cow::Borrowed(s);
        for _ in 0..5000 {
            let e = match serde_json::from_str(&fixed) {
                Ok(doc) => return Ok(doc),
                Err(e) => e,
            };
            // The error is at the end of the word.
            let line: usize = fixed.split_inclusive('\n').take(e.line().max(1) - 1).map(str::len).sum();
            let end = line + e.column();
            if !e.to_string().contains("null, expected f") || end < 4 || fixed.get(end - 4..end) != Some("null") {
                return Err(match serde_json::from_str::<serde::de::IgnoredAny>(s) {
                    Ok(_) => format!("it holds something this version does not know; a newer Curvexa may open it ({e})"),
                    Err(_) => format!("the file is damaged or incomplete ({e})"),
                });
            }
            fixed.to_mut().replace_range(end - 4..end, "0.0 ");
        }
        Err("the file has too many numbers missing".into())
    }

    pub fn from_json(s: &str) -> Result<Self, String> {
        let mut doc = Self::read_json(s)?;
        if doc.format != FORMAT && doc.format != OLD_FORMAT {
            return Err(format!("not an {FORMAT} file (format = {:?})", doc.format));
        }
        if doc.version > FORMAT_VERSION {
            return Err(format!("file version {} is newer than this build ({FORMAT_VERSION})", doc.version));
        }
        doc.format = FORMAT.into();
        // There is always a page to show and a layer to draw on.
        if doc.pages.is_empty() {
            return Err("the file has no pages".into());
        }
        for p in doc.pages.iter_mut().filter(|p| p.layers.is_empty()) {
            p.layers.push(Layer::new("Layer 1"));
        }
        // Files from versions that measured these areas differently.
        shaping::update_text_wrap(&mut doc);
        shaping::update_text_links(&mut doc);
        Ok(doc)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("document serializes")
    }

    pub fn ink(&self, id: u32) -> Option<&Ink> {
        self.inks.iter().find(|i| i.id == id)
    }

    pub fn shapes(&self) -> impl Iterator<Item = &Shape> {
        self.pages.iter().flat_map(|p| &p.layers).flat_map(|l| &l.shapes)
    }

    /// What `s` is, for lists and the status bar: tables and symbol instances by name,
    /// though they are drawn as groups.
    pub fn kind_name(&self, s: &Shape) -> &'static str {
        if self.tables.iter().any(|t| t.id == s.id) {
            "Table"
        } else if self.symbol_uses.iter().any(|u| u.1 == s.id) {
            "Symbol"
        } else if s.micron.is_some() && matches!(s.geometry, Geometry::Group(_)) {
            "Scale Bar"
        } else {
            s.geometry.kind_name()
        }
    }

    pub fn find(&self, id: ShapeId) -> Option<&Shape> {
        // Objects on master layers too, so they can be edited after Move to Master Layer.
        self.shapes().chain(self.master.iter().flat_map(|l| &l.shapes)).find(|s| s.id == id)
    }

    /// Union of the bounding boxes of `ids` that exist.
    pub fn bbox_of(&self, ids: &[ShapeId]) -> Option<Rect> {
        ids.iter().filter_map(|&id| self.find(id)).map(Shape::bbox).reduce(|a, b| a.union(b))
    }

    /// A shape at the top level or anywhere inside groups, with the transform
    /// from its parent's space to the page, and the top-level object holding it.
    pub fn find_deep(&self, id: ShapeId) -> Option<(&Shape, Affine, ShapeId)> {
        fn walk(s: &Shape, outer: Affine, id: ShapeId) -> Option<(&Shape, Affine)> {
            if s.id == id {
                return Some((s, outer));
            }
            match &s.geometry {
                Geometry::Group(kids) => kids.iter().find_map(|k| walk(k, outer * s.transform, id)),
                _ => None,
            }
        }
        self.shapes().chain(self.master.iter().flat_map(|l| &l.shapes)).find_map(|top| walk(top, Affine::IDENTITY, id).map(|(s, a)| (s, a, top.id)))
    }

    fn find_deep_mut(&mut self, id: ShapeId) -> Option<&mut Shape> {
        fn walk(s: &mut Shape, id: ShapeId) -> Option<&mut Shape> {
            if s.id == id {
                return Some(s);
            }
            match &mut s.geometry {
                Geometry::Group(kids) => kids.iter_mut().find_map(|k| walk(k, id)),
                _ => None,
            }
        }
        self.pages.iter_mut().flat_map(|p| &mut p.layers).chain(self.master.iter_mut()).flat_map(|l| &mut l.shapes).find_map(|s| walk(s, id))
    }

    fn find_mut(&mut self, id: ShapeId) -> Result<&mut Shape, String> {
        self.pages
            .iter_mut()
            .flat_map(|p| &mut p.layers)
            .chain(self.master.iter_mut())
            .flat_map(|l| &mut l.shapes)
            .find(|s| s.id == id)
            .ok_or(format!("no shape {id}"))
    }

    fn layer_mut(&mut self, page: usize, layer: usize) -> Result<&mut Layer, String> {
        self.pages
            .get_mut(page)
            .and_then(|p| p.layers.get_mut(layer))
            .ok_or(format!("no layer {layer} on page {page}"))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    AddPage { width: f64, height: f64 },
    DeletePage { page: usize },
    /// Page Sorter: the page at `from` moved to position `to`.
    MovePage { from: usize, to: usize },
    SetPageSize { page: usize, width: f64, height: f64 },
    AddLayer { page: usize, name: String },
    SetLayer { page: usize, layer: usize, visible: bool, locked: bool },
    /// `id` in the shape is ignored; the engine assigns one.
    AddShape { page: usize, layer: usize, shape: Shape },
    DeleteShape { id: ShapeId },
    /// `with` takes the place of the objects `ids`, where the topmost of them lies; one that carries
    /// the id of an object it replaces keeps it.
    Replace { ids: Vec<ShapeId>, with: Vec<Shape> },
    /// Pre-multiplied onto the shape's current transform.
    Transform { id: ShapeId, by: Affine },
    SetGeometry { id: ShapeId, geometry: Geometry },
    /// Sets the document's drawing scale (1:n) for dimensions.
    SetDrawingScale { scale: f64 },
    SetFill { id: ShapeId, fill: Fill },
    SetStroke { id: ShapeId, stroke: Option<Stroke> },
    /// Move to the top (`to_front`) or bottom of its layer.
    Arrange { id: ShapeId, to_front: bool },
    SetOpacity { id: ShapeId, opacity: f64 },
    SetShadow { id: ShapeId, shadow: Option<Shadow> },
    /// Replace a shape's content, keeping its id and stacking position.
    SetShape { id: ShapeId, shape: Shape },
    /// Group shapes; the group goes where the topmost of them was. Returns the group id.
    Group { ids: Vec<ShapeId> },
    /// Replace a group by its children. Returns the children's ids.
    Ungroup { id: ShapeId },
    SetGuides { page: usize, guides: Vec<Guide> },
    /// Adds a spot ink; its id is returned. Names are unique (case ignored).
    AddInk { name: String, cmyk: [f64; 4] },
    /// PowerClip `contents` inside `frame`; the PowerClip takes the frame's place and id.
    PlaceInside { frame: ShapeId, contents: Vec<ShapeId> },
    /// Replace a PowerClip by its frame (keeping the PowerClip's id) with the contents above it.
    /// Returns the contents' ids.
    ExtractContents { id: ShapeId },
    /// Blends two objects with `steps` in-between objects; the one behind is
    /// the start. Returns the blend's id.
    MakeBlend { a: ShapeId, b: ShapeId, steps: u32 },
    /// Replaces a blend by its start object, a group of the steps, and its end object.
    /// Returns their ids.
    BreakBlend { id: ShapeId },
    /// Splits a blend at its step `at` (1 = the first step): two blends that share that step's object.
    /// Returns their ids.
    SplitBlend { id: ShapeId, at: u32 },
    /// Gives object `id` a contour; the contour keeps its id.
    MakeContour { id: ShapeId, dir: contour::Direction, steps: u32, gap: f64, fill: Option<Color>, line: Option<Color> },
    /// Replaces a contour by its object (keeping the id) and a group of the steps.
    /// Returns both ids.
    BreakContour { id: ShapeId },
    /// Puts object `id` in an envelope of straight sides around it (no visible
    /// change until the envelope is edited); keeps the id.
    MakeEnvelope { id: ShapeId },
    /// Distorts object `id` about its centre; keeps the id.
    MakeDistort { id: ShapeId, distortion: distort::Distortion },
    /// Draws curve `id` with artistic media; a stroke takes the outline's colour as its fill.
    MakeMedia { id: ShapeId, media: media::Media },
    /// Extrudes object `id` up and to the right, shaded; keeps the id.
    MakeExtrude { id: ShapeId },
    /// Takes an envelope, distortion or extrusion off again, restoring the object (keeping the id).
    ClearEffect { id: ShapeId },
    /// Makes an object a lens (or, with None, an ordinary object again).
    SetLens { id: ShapeId, lens: Option<lens::Lens> },
    /// Remove face and viewpoint of a lens (its frozen view is kept as it is).
    SetLensOptions { id: ShapeId, remove_face: bool, viewpoint: Option<Point> },
    /// Freezes a lens's current view (or, with false, makes it live again).
    FreezeLens { id: ShapeId, frozen: bool },
    /// Renames an ink and changes its process stand-in everywhere it is used.
    EditInk { id: u32, name: String, cmyk: [f64; 4] },
    /// Removes an ink; its colours become their process stand-ins.
    DeleteInk { id: u32 },
    /// Sets whether an object's fill and outline overprint.
    SetOverprint { id: ShapeId, fill: bool, line: bool },
    /// Sets whether an object fills by the even-odd rule (holes where a curve overlaps
    /// itself) or by non-zero winding.
    SetFillRule { id: ShapeId, even_odd: bool },
    /// Sets the document's bleed (points).
    SetBleed { bleed: f64 },
    /// Lock Contents to PowerClip: off, the frame moves without its contents.
    SetClipLock { id: ShapeId, locked: bool },
    /// Replaces colours by table (exact matches), in objects `ids` (all when empty):
    /// e.g. RGB converted to a press's CMYK.
    MapColors { ids: Vec<ShapeId>, table: Vec<(Color, Color)> },
    /// Keeps a pattern in the document's pattern list.
    AddPattern { pattern: pattern::Pattern },
    /// Names a page (empty: back to "Page n").
    RenamePage { page: usize, name: String },
    /// Adds or replaces (by name) an object style and restyles the objects using it.
    SetObjectStyle { style: edit::ObjectStyle },
    /// Objects take on a style and follow it from now on.
    ApplyObjectStyle { name: String, ids: Vec<ShapeId> },
    /// Removes a style; its objects keep how they look.
    DeleteObjectStyle { name: String },
    /// Adds a colour style, or changes one: its old colour changes everywhere.
    SetColorStyle { name: String, color: Color },
    DeleteColorStyle { name: String },
    /// Adds text centred on `at` (baseline) showing `template` with `{page}` / `{pages}` kept up to date.
    InsertPageNumber { page: usize, layer: usize, at: Point, template: String, font: String, size: f64 },
    /// Moves a top-level object to layer `layer` of `page`, at stacking position `index` (0 = back).
    Restack { id: ShapeId, page: usize, layer: usize, index: usize },
    SetHidden { id: ShapeId, hidden: bool },
    SetFade { id: ShapeId, fade: Option<Fade> },
    /// Transparency of a group on it as one object, or on each piece (see [`Shape::together`]).
    SetTogether { id: ShapeId, together: bool },
    /// How the object mixes with what is beneath it (transparency merge mode).
    SetMergeMode { id: ShapeId, blend: Blend },
    /// Layout > Page Number Settings.
    SetPageNumbering { numbering: edit::PageNumbering },
    /// Pattern or texture transparency (see [`Shape::mask`]); None removes it.
    SetMask { id: ShapeId, mask: Option<Box<Fill>> },
    SetLocked { id: ShapeId, locked: bool },
    /// Paragraph text wraps round `id` keeping `gap` clear (None: no longer).
    SetTextWrap { id: ShapeId, gap: Option<f64> },
    /// Fit text `text` to the outline of `path`, starting `offset` points along it (None: straighten it again).
    FitTextToPath { text: ShapeId, path: Option<ShapeId>, offset: f64 },
    /// Text that doesn't fit in frame `from` flows on into frame `to` (None: unlinks what follows `from`).
    LinkTextFrames { from: ShapeId, to: Option<ShapeId> },
    /// A linked copy of `id` moved by `by` (Edit > Clone): it follows its master's changes.
    CloneObject { id: ShapeId, by: Affine },
    /// The clone `id` goes its own way.
    BreakClone { id: ShapeId },
    /// Makes `ids` into a new symbol, leaving an instance where they were. Returns the symbol's id and the instance.
    CreateSymbol { name: String, ids: Vec<ShapeId> },
    /// Places an instance of `symbol` with its top-left at `at`.
    InsertSymbol { symbol: u32, page: usize, layer: usize, at: Point },
    /// The symbol's contents become copies of `ids`; every instance changes.
    UpdateSymbol { symbol: u32, ids: Vec<ShapeId> },
    RenameSymbol { symbol: u32, name: String },
    /// Adds symbols from a library (they get new ids).
    ImportSymbols { symbols: Vec<library::Symbol> },
    DeleteSymbol { symbol: u32 },
    /// An instance becomes an ordinary group.
    BreakSymbol { id: ShapeId },
    AddTable { page: usize, layer: usize, at: Point, rows: usize, cols: usize, w: f64, h: f64, font: String },
    /// Replaces a table's definition (matched by its `id`).
    SetTable { table: library::Table },
    /// Adds a ready-made table (its `id` is ignored) with its top left at `at`.
    /// With `instead`, in the place of that object, which goes.
    InsertTable {
        page: usize,
        layer: usize,
        at: Point,
        table: library::Table,
        #[serde(default)]
        instead: Option<ShapeId>,
    },
    /// Moves an object to the master layer (drawn on every page).
    MoveToMaster { id: ShapeId },
    MoveFromMaster { id: ShapeId, page: usize, layer: usize },
    /// Sets (or with an empty value removes) a document property.
    SetDocInfo { key: String, value: String },
    /// Sets (or with None removes) an Object Data field of an object.
    SetObjectData { id: ShapeId, key: String, value: Option<String> },
    /// Gives `ids` the effect of `source`, kept in step with it from now on (Clone Effect).
    CloneEffect { source: ShapeId, ids: Vec<ShapeId> },
    /// Several commands as one undo step; all or nothing.
    Batch(Vec<Command>),
}

impl Command {
    /// A name for this change in the undo history ("Set fill", "Transform" ...).
    pub fn label(&self) -> String {
        let name = |c: &Command| {
            let dbg = format!("{c:?}");
            let head: String = dbg.chars().take_while(|ch| ch.is_alphanumeric()).collect();
            let mut out = String::new();
            for (i, ch) in head.chars().enumerate() {
                if ch.is_uppercase() && i > 0 {
                    out.push(' ');
                    out.extend(ch.to_lowercase());
                } else {
                    out.push(ch);
                }
            }
            out
        };
        match self {
            Command::Batch(v) if v.is_empty() => "Nothing".into(),
            Command::Batch(v) => {
                let first = v[0].label();
                if v.iter().all(|c| c.label() == first) { first } else { "Several changes".into() }
            }
            Command::AddShape { .. } => "Add object".into(),
            Command::DeleteShape { .. } => "Delete".into(),
            Command::Replace { .. } => "Change objects".into(),
            Command::SetGeometry { .. } => "Edit shape".into(),
            Command::SetStroke { .. } => "Set outline".into(),
            other => name(other),
        }
    }
}

/// Gives every object inside `s` a new id.
fn give_ids(s: &mut Shape, next: &mut ShapeId) {
    // Every object added gets ids of its own throughout: a copied group's children,
    // a PowerClip's frame and contents, and the objects inside effects.
    let container = matches!(s.geometry, Geometry::Group(_) | Geometry::Clip { .. });
    let inner: Vec<&mut Shape> = match &mut s.geometry {
        Geometry::Group(kids) => kids.iter_mut().collect(),
        Geometry::Clip { frame, contents } => std::iter::once(&mut **frame).chain(contents.iter_mut()).collect(),
        Geometry::Blend { start, end, .. } => vec![&mut **start, &mut **end],
        Geometry::Contour { base, .. }
        | Geometry::Envelope { base, .. }
        | Geometry::Distort { base, .. }
        | Geometry::Extrude { base, .. }
        | Geometry::Symmetry { base, .. }
        | Geometry::Perspective { base, .. } => vec![&mut **base],
        _ => vec![],
    };
    for k in inner {
        // Effects keep their base at id 0 (it is never looked up on its own).
        if k.id != 0 || container {
            k.id = *next;
            *next += 1;
        }
        give_ids(k, next);
    }
}

/// Undo steps kept (CorelDRAW's default is 20; Curvexa keeps more).
pub const UNDO_LIMIT: usize = 200;

#[derive(Debug)]
pub struct Engine {
    pub doc: Document,
    undo: Vec<Document>,
    redo: Vec<Document>,
    /// What each undo / redo step did, for the undo history (same order as the stacks).
    undo_labels: Vec<String>,
    redo_labels: Vec<String>,
    /// The last change made, for Edit > Repeat.
    last: Option<Command>,
    /// Document state before the current preview gesture.
    preview_base: Option<Document>,
    /// The last command previewed in the current gesture (what a commit records).
    previewed: Option<Command>,
    /// While a macro is being recorded: each command done, with the ids it created.
    pub recording: Option<Vec<(Command, Vec<ShapeId>)>>,
    /// Changes whenever `doc` does (unique across engines), so views can cache.
    rev: u64,
}

static NEXT_REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Default for Engine {
    fn default() -> Self {
        Engine::new(Document::default())
    }
}

/// Replaces every colour `f` gives a new value for, anywhere in `doc`
/// (fills, outlines, text, shadows, effects' inner objects ...).
pub fn map_colors(doc: &mut Document, f: impl Fn(Color) -> Option<Color>) -> Result<(), String> {
    let mut v = serde_json::to_value(&*doc).map_err(|e| e.to_string())?;
    walk_colors(&mut v, &f);
    *doc = serde_json::from_value(v).map_err(|e| e.to_string())?;
    Ok(())
}

/// As [`map_colors`], for one shape.
pub fn map_shape_colors(shape: &Shape, f: impl Fn(Color) -> Option<Color>) -> Shape {
    let Ok(mut v) = serde_json::to_value(shape) else { return shape.clone() };
    walk_colors(&mut v, &f);
    let mut out: Shape = serde_json::from_value(v).unwrap_or_else(|_| shape.clone());
    out.clip = shape.clip.clone();
    out
}

fn walk_colors(v: &mut serde_json::Value, f: &dyn Fn(Color) -> Option<Color>) {
        match v {
            serde_json::Value::Object(m) if m.len() == 1 && (m.contains_key("Spot") || m.contains_key("Cmyk") || m.contains_key("Rgb")) => {
                if let Some(new) = serde_json::from_value::<Color>(v.clone()).ok().and_then(f) {
                    *v = serde_json::to_value(new).unwrap();
                }
            }
            serde_json::Value::Object(m) => m.values_mut().for_each(|x| walk_colors(x, f)),
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk_colors(x, f)),
            _ => {}
        }
}

/// Points the spot colours in `shapes` at other inks (old id -> new id), e.g. when
/// pasting into a document whose inks are numbered differently.
pub fn remap_inks(shapes: &mut [Shape], map: &std::collections::HashMap<u32, u32>) {
    let mut d = Document::new(1.0, 1.0);
    d.pages[0].layers[0].shapes = shapes.to_vec();
    let _ = map_colors(&mut d, |c| match c {
        Color::Spot { ink, tint, c, m, y, k } => map.get(&ink).map(|&n| Color::Spot { ink: n, tint, c, m, y, k }),
        _ => None,
    });
    shapes.clone_from_slice(&d.pages[0].layers[0].shapes);
}

impl Engine {
    pub fn new(doc: Document) -> Self {
        let mut e = Engine { doc, undo: vec![], redo: vec![], undo_labels: vec![], redo_labels: vec![], last: None, preview_base: None, previewed: None, recording: None, rev: 0 };
        e.bump();
        e
    }

    /// The document's revision: equal revisions mean the same document.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    fn bump(&mut self) {
        self.rev = NEXT_REV.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Applies a command as one undo step. Returns ids of shapes it created.
    /// On error the document is unchanged.
    // Limitation: undo keeps whole-document snapshots; switch layers to persistent
    // vectors (im/rpds) when documents reach tens of thousands of objects.
    pub fn apply(&mut self, cmd: Command) -> Result<Vec<ShapeId>, String> {
        self.commit();
        let mut doc = self.doc.clone();
        let mut ids = vec![];
        let kept = self.recording.is_some().then(|| cmd.clone());
        let label = cmd.label();
        let again = cmd.clone();
        Self::run(&mut doc, cmd, &mut ids)?;
        Self::settle(&mut doc);
        let old = std::mem::replace(&mut self.doc, doc);
        self.bump();
        self.push_undo(old, label);
        self.last = Some(again);
        if let (Some(rec), Some(cmd)) = (&mut self.recording, kept) {
            rec.push((cmd, ids.clone()));
        }
        Ok(ids)
    }

    /// Replaces the whole document as one undo step (a script's result).
    pub fn replace(&mut self, doc: Document) {
        self.commit();
        if doc != self.doc {
            let old = std::mem::replace(&mut self.doc, doc);
            self.bump();
            self.push_undo(old, "Script".into());
        }
    }

    /// Shows `cmd` applied to the state before this gesture, without recording
    /// history. Each call replaces the previous preview, so `cmd` is always the
    /// total change since the gesture began.
    pub fn preview(&mut self, cmd: Command) -> Result<(), String> {
        let base = self.preview_base.get_or_insert_with(|| self.doc.clone());
        let mut doc = base.clone();
        let kept = cmd.clone();
        Self::run(&mut doc, cmd, &mut vec![])?;
        Self::settle(&mut doc);
        self.doc = doc;
        self.bump();
        self.previewed = Some(kept);
        Ok(())
    }

    /// Applies `cmd` as part of the last undo step instead of a new one (typing).
    pub fn amend(&mut self, cmd: Command) -> Result<Vec<ShapeId>, String> {
        self.commit();
        let mut doc = self.doc.clone();
        let mut ids = vec![];
        let kept = self.recording.is_some().then(|| cmd.clone());
        Self::run(&mut doc, cmd, &mut ids)?;
        Self::settle(&mut doc);
        if let (Some(rec), Some(cmd)) = (&mut self.recording, kept) {
            rec.push((cmd, ids.clone()));
        }
        if self.undo.is_empty() {
            self.undo.push(self.doc.clone());
            self.undo_labels.push("Typing".into());
        }
        self.doc = doc;
        self.bump();
        self.redo.clear();
        self.redo_labels.clear();
        Ok(ids)
    }

    /// The document as it was before the current preview (or now, if none).
    pub fn base(&self) -> &Document {
        self.preview_base.as_ref().unwrap_or(&self.doc)
    }

    pub fn previewing(&self) -> bool {
        self.preview_base.is_some()
    }

    /// Ends a preview gesture, recording it as one undo step if it changed anything.
    pub fn commit(&mut self) {
        let previewed = self.previewed.take();
        if let Some(base) = self.preview_base.take().filter(|b| *b != self.doc) {
            let label = previewed.as_ref().map_or("Edit".into(), Command::label);
            self.push_undo(base, label);
            self.last = previewed.clone();
            if let (Some(rec), Some(cmd)) = (&mut self.recording, previewed) {
                rec.push((cmd, vec![]));
            }
        }
    }

    pub fn cancel(&mut self) {
        self.previewed = None;
        if let Some(base) = self.preview_base.take() {
            self.doc = base;
            self.bump();
        }
    }

    fn run(doc: &mut Document, cmd: Command, ids: &mut Vec<ShapeId>) -> Result<(), String> {
        match cmd {
            Command::AddPage { width, height } => {
                doc.pages.push(Page { width, height, layers: vec![Layer::new("Layer 1")], guides: vec![], name: String::new() });
            }
            Command::MovePage { from, to } => {
                if from >= doc.pages.len() || to >= doc.pages.len() {
                    return Err(format!("no page {}", from.max(to) + 1));
                }
                let p = doc.pages.remove(from);
                doc.pages.insert(to, p);
            }
            Command::DeletePage { page } => {
                if doc.pages.len() < 2 || page >= doc.pages.len() {
                    return Err("cannot delete the only page".into());
                }
                doc.pages.remove(page);
            }
            Command::SetPageSize { page, width, height } => {
                if !(width > 0.0 && height > 0.0) {
                    return Err("page size must be positive".into());
                }
                let p = doc.pages.get_mut(page).ok_or(format!("no page {page}"))?;
                (p.width, p.height) = (width, height);
            }
            Command::AddLayer { page, name } => {
                doc.pages.get_mut(page).ok_or(format!("no page {page}"))?.layers.push(Layer::new(name));
            }
            Command::SetLayer { page, layer, visible, locked } => {
                let l = doc.layer_mut(page, layer)?;
                (l.visible, l.locked) = (visible, locked);
            }
            Command::AddShape { page, layer, mut shape } => {
                let id = doc.next_id;
                let l = doc.layer_mut(page, layer)?;
                if l.locked {
                    return Err(format!("layer {:?} is locked", l.name));
                }
                shape.id = id;
                let mut next = id + 1;
                give_ids(&mut shape, &mut next);
                l.shapes.push(shape);
                doc.next_id = next;
                ids.push(id);
            }
            Command::DeleteShape { id } => {
                doc.find_mut(id)?;
                for l in doc.pages.iter_mut().flat_map(|p| &mut p.layers).chain(doc.master.iter_mut()) {
                    l.shapes.retain(|s| s.id != id);
                }
            }
            Command::Replace { ids: gone, with } => {
                for &id in &gone {
                    doc.find_mut(id)?;
                }
                let mut at = None;
                for (li, l) in doc.pages.iter_mut().flat_map(|p| &mut p.layers).chain(doc.master.iter_mut()).enumerate() {
                    let Some(top) = l.shapes.iter().rposition(|s| gone.contains(&s.id)) else { continue };
                    if l.locked {
                        return Err(format!("layer {:?} is locked", l.name));
                    }
                    at = Some((li, l.shapes[..top].iter().filter(|s| !gone.contains(&s.id)).count()));
                    l.shapes.retain(|s| !gone.contains(&s.id));
                }
                let (li, i) = at.ok_or("nothing to replace")?;
                let (mut next, mut new) = (doc.next_id, vec![]);
                for mut s in with {
                    if !gone.contains(&s.id) || ids.contains(&s.id) {
                        s.id = next;
                        next += 1;
                        give_ids(&mut s, &mut next);
                    }
                    ids.push(s.id);
                    new.push(s);
                }
                doc.next_id = next;
                let l = doc.pages.iter_mut().flat_map(|p| &mut p.layers).chain(doc.master.iter_mut()).nth(li).unwrap();
                l.shapes.splice(i..i, new);
            }
            Command::Transform { id, by } => {
                let loose = doc.loose_clips.contains(&id);
                let s = doc.find_mut(id)?;
                let old = s.transform;
                s.transform = by * s.transform;
                // Contents not locked to their PowerClip stay where they are on the page.
                let stay = s.transform.inverse() * old;
                if let (true, Geometry::Clip { contents, .. }) = (loose, &mut s.geometry) {
                    contents.iter_mut().for_each(|k| k.transform = stay * k.transform);
                }
                // "Scale with object": the outline grows and shrinks with it.
                // ponytail: the object's own outline only; outlines inside a group keep their width.
                if let Some(st) = s.stroke.as_mut().filter(|st| st.scale) {
                    st.width *= by.determinant().abs().sqrt();
                }
            }
            // Geometry can be changed inside groups too (typing into grouped text).
            Command::SetGeometry { id, geometry } => doc.find_deep_mut(id).ok_or(format!("no shape {id}"))?.geometry = geometry,
            Command::SetFill { id, fill } => doc.find_mut(id)?.fill = fill,
            Command::SetStroke { id, stroke } => doc.find_mut(id)?.stroke = stroke,
            Command::Arrange { id, to_front } => {
                let l = doc
                    .pages
                    .iter_mut()
                    .flat_map(|p| &mut p.layers)
                    .chain(doc.master.iter_mut())
                    .find(|l| l.shapes.iter().any(|s| s.id == id))
                    .ok_or(format!("no shape {id}"))?;
                let i = l.shapes.iter().position(|s| s.id == id).unwrap();
                let s = l.shapes.remove(i);
                if to_front { l.shapes.push(s) } else { l.shapes.insert(0, s) }
            }
            Command::SetOpacity { id, opacity } => doc.find_mut(id)?.opacity = opacity.clamp(0.0, 1.0),
            Command::SetShadow { id, shadow } => doc.find_mut(id)?.shadow = shadow,
            Command::SetShape { id, mut shape } => {
                shape.id = id;
                *doc.find_mut(id)? = shape;
            }
            Command::Group { ids: members } => {
                if members.len() < 2 {
                    return Err("select at least two objects to group".into());
                }
                // Members in z order, and where the topmost one sits.
                let (mut at, mut children) = (None, vec![]);
                for (pi, p) in doc.pages.iter().enumerate() {
                    for (li, l) in p.layers.iter().enumerate() {
                        for (si, s) in l.shapes.iter().enumerate() {
                            if members.contains(&s.id) {
                                at = Some((pi, li, si));
                                children.push(s.clone());
                            }
                        }
                    }
                }
                if children.len() != members.len() {
                    return Err("some objects to group do not exist".into());
                }
                let (pi, li, si) = at.unwrap();
                // Members removed below the insertion point shift it down.
                let below = doc.pages[pi].layers[li].shapes[..si].iter().filter(|s| members.contains(&s.id)).count();
                for l in doc.pages.iter_mut().flat_map(|p| &mut p.layers) {
                    l.shapes.retain(|s| !members.contains(&s.id));
                }
                let id = doc.next_id;
                doc.next_id += 1;
                let mut group = Shape::new(Geometry::Group(children), Affine::IDENTITY);
                (group.id, group.stroke) = (id, None);
                doc.pages[pi].layers[li].shapes.insert(si - below, group);
                ids.push(id);
            }
            Command::Ungroup { id } => {
                let l = doc
                    .pages
                    .iter_mut()
                    .flat_map(|p| &mut p.layers)
                    .chain(doc.master.iter_mut())
                    .find(|l| l.shapes.iter().any(|s| s.id == id))
                    .ok_or(format!("no shape {id}"))?;
                let i = l.shapes.iter().position(|s| s.id == id).unwrap();
                if !matches!(l.shapes[i].geometry, Geometry::Group(_)) {
                    return Err("not a group".into());
                }
                let mut g = l.shapes.remove(i);
                let Geometry::Group(children) = std::mem::replace(&mut g.geometry, Geometry::Group(vec![])) else { unreachable!() };
                for (k, c) in children.into_iter().enumerate() {
                    // Transform, opacity, merge mode, clipping, fade and lens as the group drew them.
                    let mut c = g.adopt(&c);
                    if c.mask.is_none() {
                        c.mask = g.mask.clone();
                    }
                    c.hidden |= g.hidden;
                    c.locked |= g.locked;
                    ids.push(c.id);
                    l.shapes.insert(i + k, c);
                }
            }
            Command::PlaceInside { frame, contents } => {
                // No contents makes an empty frame, to be filled later.
                if contents.contains(&frame) {
                    return Err("select the contents, then the frame last".into());
                }
                let f = doc.find(frame).ok_or(format!("no shape {frame}"))?.clone();
                // Contents in z order, moved into the frame's (unchanged) parent space.
                let kids: Vec<Shape> = doc.shapes().filter(|s| contents.contains(&s.id)).cloned().collect();
                if kids.len() != contents.len() {
                    return Err("some contents do not exist".into());
                }
                for l in doc.pages.iter_mut().flat_map(|p| &mut p.layers) {
                    l.shapes.retain(|s| !contents.contains(&s.id));
                }
                // Into a PowerClip that is already there (an empty frame, say): they join its contents.
                if matches!(f.geometry, Geometry::Clip { .. }) {
                    let s = doc.find_mut(frame)?;
                    let back = s.transform.inverse();
                    if let Geometry::Clip { contents: inside, .. } = &mut s.geometry {
                        inside.extend(kids.into_iter().map(|mut k| {
                            k.transform = back * k.transform;
                            k
                        }));
                    }
                    return Ok(());
                }
                let mut frame_shape = f.clone();
                frame_shape.id = 0;
                let clip = Shape {
                    hidden: false,
                    locked: false,
                    path_cache: PathCache::default(),
                    fade: None,
                    mask: None,
                    mask_pieces: None,
                    together: false,
                    micron: None,
                    id: frame,
                    geometry: Geometry::Clip { frame: Box::new(frame_shape), contents: kids },
                    transform: Affine::IDENTITY,
                    fill: Fill::None,
                    stroke: None,
                    opacity: 1.0,
                    even_odd: false,
                    blend: Blend::Normal,
                    shadow: None,
                    lens: None,
                    lens_opts: Default::default(),
                    overprint_fill: false,
                    overprint_line: false,
                    clip: vec![],
                };
                *doc.find_mut(frame)? = clip;
            }
            Command::ExtractContents { id } => {
                let l = doc
                    .pages
                    .iter_mut()
                    .flat_map(|p| &mut p.layers)
                    .chain(doc.master.iter_mut())
                    .find(|l| l.shapes.iter().any(|s| s.id == id))
                    .ok_or(format!("no shape {id}"))?;
                let i = l.shapes.iter().position(|s| s.id == id).unwrap();
                let Geometry::Clip { frame, contents } = l.shapes[i].geometry.clone() else {
                    return Err("not a PowerClip".into());
                };
                let outer = l.shapes[i].clone();
                let mut f = outer.adopt(&frame);
                f.id = id;
                l.shapes[i] = f;
                for (k, c) in contents.iter().enumerate() {
                    let c = outer.adopt(c);
                    ids.push(c.id);
                    l.shapes.insert(i + 1 + k, c);
                }
            }
            Command::MakeBlend { a, b, steps } => {
                if a == b {
                    return Err("select two objects to blend".into());
                }
                let mut made = vec![];
                Self::run(doc, Command::Group { ids: vec![a, b] }, &mut made)?;
                let g = doc.find_mut(made[0])?;
                let Geometry::Group(kids) = std::mem::replace(&mut g.geometry, Geometry::Group(vec![])) else { unreachable!() };
                let [start, end]: [Shape; 2] = kids.try_into().map_err(|_| "select two objects to blend")?;
                g.geometry = Geometry::Blend { start: Box::new(start), end: Box::new(end), steps: steps.clamp(1, 999), accel: 0.0, color_accel: 0.0, opts: Default::default() };
                ids.extend(made);
            }
            Command::MakeContour { id, dir, steps, gap, fill, line } => {
                let s = doc.find_mut(id)?;
                if matches!(s.geometry, Geometry::Contour { .. }) {
                    return Err("this object already has a contour".into());
                }
                let mut base = s.clone();
                base.id = 0;
                let mut c = Shape::new(Geometry::Contour { base: Box::new(base), dir, steps: steps.max(1), gap: gap.abs().max(0.01), fill, line, opts: Default::default() }, Affine::IDENTITY);
                (c.id, c.stroke) = (id, None);
                *s = c;
                ids.push(id);
            }
            Command::BreakContour { id } => {
                let fresh = doc.next_id;
                let c = doc.find_mut(id)?;
                let Geometry::Contour { base, dir, steps, gap, fill, line, opts } = c.geometry.clone() else {
                    return Err("not a contour".into());
                };
                let mut rings = contour::steps(&base, dir, steps, gap, fill, line, opts);
                for (k, r) in rings.iter_mut().enumerate() {
                    r.id = fresh + 1 + k as ShapeId;
                }
                let next = fresh + 1 + rings.len() as ShapeId;
                let mut group = Shape::new(Geometry::Group(rings), Affine::IDENTITY);
                (group.id, group.stroke) = (fresh, None);
                let mut base = *base;
                base.id = id;
                c.geometry = Geometry::Group(if dir == contour::Direction::Outside { vec![group, base] } else { vec![base, group] });
                c.id = 0; // the group goes; its children take the ids
                doc.next_id = next;
                Self::run(doc, Command::Ungroup { id: 0 }, ids)?;
            }
            Command::MakeEnvelope { id } => {
                let s = doc.find_mut(id)?;
                if matches!(s.geometry, Geometry::Envelope { .. }) {
                    return Err("this object already has an envelope".into());
                }
                let mut base = s.clone();
                base.id = 0;
                let sides = envelope::rect_sides(base.to_path().bounding_box());
                let mut e = Shape::new(Geometry::Envelope { base: Box::new(base), sides, mapping: Default::default() }, Affine::IDENTITY);
                (e.id, e.stroke) = (id, None);
                *s = e;
                ids.push(id);
            }
            Command::SetLens { id, lens } => doc.find_mut(id)?.lens = lens,
            Command::AddPattern { pattern } => doc.patterns.push(pattern),
            Command::MapColors { ids, table } => {
                let swap = |c: Color| table.iter().find(|(a, _)| *a == c).map(|(_, b)| *b);
                for l in doc.pages.iter_mut().flat_map(|p| &mut p.layers).chain(doc.master.iter_mut()) {
                    for s in l.shapes.iter_mut().filter(|s| ids.is_empty() || ids.contains(&s.id)) {
                        *s = map_shape_colors(s, swap);
                    }
                }
            }
            Command::SetOverprint { id, fill, line } => {
                let s = doc.find_mut(id)?;
                (s.overprint_fill, s.overprint_line) = (fill, line);
            }
            Command::SetFillRule { id, even_odd } => doc.find_mut(id)?.even_odd = even_odd,
            Command::SetBleed { bleed } => doc.bleed = bleed.clamp(0.0, 1000.0),
            Command::SetClipLock { id, locked } => {
                doc.loose_clips.retain(|c| *c != id);
                if !locked && matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Clip { .. })) {
                    doc.loose_clips.push(id);
                }
            }
            Command::SetDrawingScale { scale } => {
                if !(scale.is_finite() && scale > 0.0) {
                    return Err("the drawing scale must be above 0".into());
                }
                doc.drawing_scale = scale;
            }
            Command::EditInk { id, name, cmyk } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err("a spot ink needs a name".into());
                }
                if doc.inks.iter().any(|i| i.id != id && i.name.eq_ignore_ascii_case(&name)) {
                    return Err(format!("there is already an ink called {name:?}"));
                }
                let cmyk = cmyk.map(|v| v.clamp(0.0, 1.0));
                let ink = doc.inks.iter_mut().find(|i| i.id == id).ok_or(format!("no ink {id}"))?;
                (ink.name, ink.cmyk) = (name, cmyk);
                map_colors(doc, |c| match c {
                    Color::Spot { ink, tint, .. } if ink == id => Some(Color::Spot { ink, tint, c: cmyk[0], m: cmyk[1], y: cmyk[2], k: cmyk[3] }),
                    _ => None,
                })?;
            }
            Command::DeleteInk { id } => {
                doc.inks.iter().position(|i| i.id == id).map(|k| doc.inks.remove(k)).ok_or(format!("no ink {id}"))?;
                map_colors(doc, |c| matches!(c, Color::Spot { ink, .. } if ink == id).then(|| c.process()))?;
            }
            Command::SetLensOptions { id, remove_face, viewpoint } => {
                let s = doc.find_mut(id)?;
                (s.lens_opts.remove_face, s.lens_opts.viewpoint) = (remove_face, viewpoint);
            }
            Command::FreezeLens { id, frozen } => {
                let frozen = if frozen {
                    let page = doc.pages.iter().find(|p| p.layers.iter().any(|l| l.shapes.iter().any(|s| s.id == id))).ok_or(format!("no shape {id}"))?;
                    let views = page.drawn_until(Some(id), true).1.ok_or("not a lens")?;
                    let s = doc.find(id).unwrap();
                    Some(lens::unplace(views, s))
                } else {
                    None
                };
                doc.find_mut(id)?.lens_opts.frozen = frozen;
            }
            Command::MakeExtrude { id } => {
                let s = doc.find_mut(id)?;
                if matches!(s.geometry, Geometry::Extrude { .. }) {
                    return Err("this object is already extruded".into());
                }
                let mut base = s.clone();
                base.id = 0;
                let b = base.to_path().bounding_box();
                let vp = b.center() + kurbo::Vec2::new(b.width().max(b.height()), -b.width().max(b.height())) * 1.5;
                let faces = extrude::default_faces(&base);
                let mut x = Shape::new(Geometry::Extrude { base: Box::new(base), kind: extrude::Kind::Perspective, vp, depth: 0.25, faces, rotation: [0.0; 3], light: Default::default(), bevel: 0.0 }, Affine::IDENTITY);
                (x.id, x.stroke) = (id, None);
                *s = x;
                ids.push(id);
            }
            Command::MakeDistort { id, distortion } => {
                let s = doc.find_mut(id)?;
                // Distorting a distorted object stacks the new distortion on top.
                let mut base = s.clone();
                base.id = 0;
                let centre = base.to_path().bounding_box().center();
                let mut d = Shape::new(Geometry::Distort { base: Box::new(base), distortion, centre }, Affine::IDENTITY);
                (d.id, d.stroke) = (id, None);
                *s = d;
                ids.push(id);
            }
            Command::MakeMedia { id, media } => {
                let s = doc.find_mut(id)?;
                let path = match &s.geometry {
                    Geometry::Media { path, .. } => path.clone(),
                    g => g.to_local_path(),
                };
                if s.fill == Fill::None {
                    s.fill = Fill::Solid(s.stroke.as_ref().map_or(Color::BLACK, |st| st.color));
                }
                (s.geometry, s.stroke) = (Geometry::Media { path, media }, None);
                ids.push(id);
            }
            Command::ClearEffect { id } if matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Media { .. })) => {
                // Back to a plain curve, outlined in the stroke's colour.
                let s = doc.find_mut(id)?;
                let Geometry::Media { path, .. } = s.geometry.clone() else { unreachable!() };
                let colour = match &s.fill {
                    Fill::Solid(c) => *c,
                    _ => Color::BLACK,
                };
                (s.geometry, s.fill, s.stroke) = (Geometry::Path(path), Fill::None, Some(Stroke::solid(colour, 0.5)));
                ids.push(id);
            }
            Command::ClearEffect { id } => {
                let s = doc.find_mut(id)?;
                let base = match &s.geometry {
                    Geometry::Extrude { base, .. } => base,
                    g => g.warp().ok_or("not an envelope, distortion, perspective or extrusion")?.0,
                };
                let outer = s.clone();
                let mut base = outer.adopt(base);
                base.id = id;
                *s = base;
                ids.push(id);
            }
            Command::BreakBlend { id } => {
                let fresh = doc.next_id;
                let b = doc.find_mut(id)?;
                let Geometry::Blend { start, end, steps, accel, color_accel, opts } = b.geometry.clone() else {
                    return Err("not a blend".into());
                };
                let mut all = blend::layout(&start, &end, steps, accel, color_accel, &opts);
                let (end, start) = (Box::new(all.pop().unwrap()), Box::new(all.remove(0)));
                let mut mid = all;
                for (k, m) in mid.iter_mut().enumerate() {
                    m.id = fresh + 1 + k as ShapeId;
                }
                let mut group = Shape::new(Geometry::Group(mid), Affine::IDENTITY);
                (group.id, group.stroke) = (fresh, None);
                b.geometry = Geometry::Group(vec![*start, group, *end]);
                doc.next_id = fresh + 1 + steps as ShapeId;
                Self::run(doc, Command::Ungroup { id }, ids)?;
            }
            Command::SplitBlend { id, at } => {
                let fresh = doc.next_id;
                let b = doc.find_mut(id)?;
                let Geometry::Blend { start, end, steps, accel, color_accel, opts } = b.geometry.clone() else {
                    return Err("not a blend".into());
                };
                if steps < 1 || opts.path.is_some() {
                    return Err("only a blend with steps, not on a path, can be split".into());
                }
                let k = at.clamp(1, steps);
                let mid = blend::layout(&start, &end, steps, accel, color_accel, &opts).swap_remove(k as usize);
                let piece = |n: ShapeId, start: Box<Shape>, end: Box<Shape>, steps: u32| {
                    let mut s = Shape::new(Geometry::Blend { start, end, steps, accel, color_accel, opts: opts.clone() }, Affine::IDENTITY);
                    (s.id, s.stroke) = (n, None);
                    s
                };
                let (a, z) = (Shape { id: fresh, ..mid.clone() }, Shape { id: fresh + 1, ..mid });
                b.geometry = Geometry::Group(vec![piece(fresh + 2, start, Box::new(a), k - 1), piece(fresh + 3, Box::new(z), end, steps - k)]);
                doc.next_id = fresh + 4;
                Self::run(doc, Command::Ungroup { id }, ids)?;
            }
            Command::AddInk { name, cmyk } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err("a spot ink needs a name".into());
                }
                if doc.inks.iter().any(|i| i.name.eq_ignore_ascii_case(&name)) {
                    return Err(format!("there is already an ink called {name:?}"));
                }
                let id = doc.inks.iter().map(|i| i.id + 1).max().unwrap_or(1);
                doc.inks.push(Ink { id, name, cmyk: cmyk.map(|v| v.clamp(0.0, 1.0)) });
                ids.push(id as u64);
            }
            Command::SetGuides { page, guides } => doc.pages.get_mut(page).ok_or(format!("no page {page}"))?.guides = guides,
            Command::RenamePage { page, name } => doc.pages.get_mut(page).ok_or(format!("no page {page}"))?.name = name.trim().to_string(),
            Command::SetObjectStyle { style } => {
                let name = style.name.trim().to_string();
                if name.is_empty() {
                    return Err("a style needs a name".into());
                }
                let mut style = edit::ObjectStyle { name, ..style };
                match doc.styles.iter_mut().find(|s| s.name.eq_ignore_ascii_case(&style.name)) {
                    Some(old) => {
                        if style.members.is_empty() {
                            style.members = old.members.clone();
                        }
                        *old = style.clone();
                    }
                    None => doc.styles.push(style.clone()),
                }
                for id in &style.members {
                    if let Some(s) = doc.find_deep_mut(*id) {
                        style.apply_to(s);
                    }
                }
            }
            Command::ApplyObjectStyle { name, ids: targets } => {
                let i = doc.styles.iter().position(|s| s.name.eq_ignore_ascii_case(&name)).ok_or(format!("no style {name:?}"))?;
                for st in &mut doc.styles {
                    st.members.retain(|m| !targets.contains(m));
                }
                let style = doc.styles[i].clone();
                for id in &targets {
                    style.apply_to(doc.find_deep_mut(*id).ok_or(format!("no shape {id}"))?);
                }
                doc.styles[i].members.extend(targets);
            }
            Command::DeleteObjectStyle { name } => doc.styles.retain(|s| !s.name.eq_ignore_ascii_case(&name)),
            Command::SetColorStyle { name, color } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err("a colour style needs a name".into());
                }
                match doc.color_styles.iter().position(|s| s.name.eq_ignore_ascii_case(&name)) {
                    Some(i) => {
                        let old = doc.color_styles[i].color;
                        map_colors(doc, |c| edit::same_color(c, old).then_some(color))?;
                        doc.color_styles[i].color = color;
                    }
                    None => doc.color_styles.push(edit::ColorStyle { name, color }),
                }
            }
            Command::DeleteColorStyle { name } => doc.color_styles.retain(|s| !s.name.eq_ignore_ascii_case(&name)),
            Command::InsertPageNumber { page, layer, at, template, font, size } => {
                let geometry = Geometry::Text { text: template.clone(), font, size, spans: vec![], align: text::Align::Center, wrap: None, para: Default::default() };
                let mut shape = Shape::new(geometry, Affine::translate(at.to_vec2()));
                (shape.fill, shape.stroke) = (Fill::Solid(Color::BLACK), None);
                let mut made = vec![];
                Self::run(doc, Command::AddShape { page, layer, shape }, &mut made)?;
                doc.page_fields.push(edit::PageField { id: made[0], template });
                ids.extend(made);
            }
            Command::Restack { id, page, layer, index } => {
                let s = doc.find(id).ok_or(format!("no shape {id}"))?.clone();
                doc.layer_mut(page, layer)?;
                for l in doc.pages.iter_mut().flat_map(|p| &mut p.layers).chain(doc.master.iter_mut()) {
                    l.shapes.retain(|x| x.id != id);
                }
                doc.master.retain(|l| !l.shapes.is_empty());
                let l = doc.layer_mut(page, layer)?;
                let at = index.min(l.shapes.len());
                l.shapes.insert(at, s);
            }
            Command::SetHidden { id, hidden } => doc.find_deep_mut(id).ok_or(format!("no shape {id}"))?.hidden = hidden,
            Command::SetMask { id, mask } => doc.find_deep_mut(id).ok_or(format!("no shape {id}"))?.mask = mask,
            Command::SetTogether { id, together } => doc.find_deep_mut(id).ok_or(format!("no shape {id}"))?.together = together,
            Command::SetPageNumbering { numbering } => doc.page_numbering = numbering,
            Command::SetMergeMode { id, blend } => doc.find_deep_mut(id).ok_or(format!("no shape {id}"))?.blend = blend,
            Command::SetFade { id, fade } => doc.find_deep_mut(id).ok_or(format!("no shape {id}"))?.fade = fade.map(|f| Fade { start: f.start.clamp(0.0, 1.0), end: f.end.clamp(0.0, 1.0), ..f }),
            Command::SetLocked { id, locked } => doc.find_deep_mut(id).ok_or(format!("no shape {id}"))?.locked = locked,
            Command::LinkTextFrames { from, to } => {
                let frame = |doc: &Document, id: ShapeId| matches!(doc.find(id).map(|s| &s.geometry), Some(Geometry::Text { wrap: Some(_), .. }));
                if !frame(doc, from) || to.is_some_and(|t| !frame(doc, t) || t == from) {
                    return Err("Linking needs two paragraph text frames".into());
                }
                doc.text_links.retain(|l| l.0 != from && Some(l.1) != to);
                if let Some(t) = to {
                    // No loops: `to` must not lead back to `from`.
                    let mut at = t;
                    while let Some(n) = doc.text_links.iter().find(|l| l.0 == at).map(|l| l.1) {
                        if n == from {
                            return Err("That link would make a loop".into());
                        }
                        at = n;
                    }
                    doc.text_links.push((from, t));
                } else if let Ok(s) = doc.find_mut(from) {
                    if let Geometry::Text { para, .. } = &mut s.geometry {
                        para.max_lines = 0;
                    }
                }
            }
            Command::FitTextToPath { text, path, offset } => {
                doc.text_paths.retain(|l| l.0 != text);
                let s = doc.find_mut(text)?;
                let Geometry::Text { para, .. } = &mut s.geometry else { return Err("Fit Text to Path needs a text object".into()) };
                para.on_path = None;
                if let Some(p) = path {
                    para.on_path = Some(text::OnPath { path: BezPath::new(), offset });
                    doc.text_paths.push((text, p));
                }
            }
            Command::SetTextWrap { id, gap } => {
                doc.find(id).ok_or(format!("no shape {id}"))?;
                doc.text_wraps.retain(|w| w.0 != id);
                if let Some(g) = gap {
                    doc.text_wraps.push((id, g.max(0.0)));
                }
            }
            Command::CloneObject { id, by } => {
                let mut c = doc.find(id).ok_or(format!("no shape {id}"))?.clone();
                let (page, layer) = doc.pages.iter().enumerate().find_map(|(pi, p)| p.layers.iter().position(|l| l.shapes.iter().any(|s| s.id == id)).map(|li| (pi, li))).ok_or("objects on the master layer cannot be cloned")?;
                c.transform = by * c.transform;
                let mut made = vec![];
                Self::run(doc, Command::AddShape { page, layer, shape: c }, &mut made)?;
                doc.clones.push((id, made[0]));
                ids.extend(made);
            }
            Command::BreakClone { id } => doc.clones.retain(|l| l.1 != id),
            Command::CreateSymbol { name, ids: src } => {
                let shapes: Vec<Shape> = src.iter().map(|id| doc.find(*id).cloned().ok_or(format!("no shape {id}"))).collect::<Result<_, _>>()?;
                if shapes.is_empty() {
                    return Err("select the objects to make a symbol of".into());
                }
                if !doc.pages.iter().flat_map(|p| &p.layers).any(|l| l.shapes.iter().any(|s| s.id == src[0])) {
                    return Err("symbols cannot be made from the master layer".into());
                }
                let (contents, at) = library::symbol_shapes(&shapes);
                let sym = doc.symbols.iter().map(|s| s.id + 1).max().unwrap_or(1);
                let name = if name.trim().is_empty() { format!("Symbol {sym}") } else { name.trim().to_string() };
                doc.symbols.push(library::Symbol { id: sym, name, shapes: contents });
                let mut made = vec![];
                Self::run(doc, Command::Replace { ids: src, with: vec![Shape::new(Geometry::Group(vec![]), Affine::translate(at.to_vec2()))] }, &mut made)?;
                doc.symbol_uses.push((sym, made[0]));
                ids.push(sym as u64);
                ids.extend(made);
            }
            Command::InsertSymbol { symbol, page, layer, at } => {
                if !doc.symbols.iter().any(|s| s.id == symbol) {
                    return Err(format!("no symbol {symbol}"));
                }
                let g = Shape::new(Geometry::Group(vec![]), Affine::translate(at.to_vec2()));
                let mut made = vec![];
                Self::run(doc, Command::AddShape { page, layer, shape: g }, &mut made)?;
                doc.symbol_uses.push((symbol, made[0]));
                ids.extend(made);
            }
            Command::UpdateSymbol { symbol, ids: src } => {
                let shapes: Vec<Shape> = src.iter().filter_map(|id| doc.find(*id).cloned()).collect();
                let (contents, _) = library::symbol_shapes(&shapes);
                doc.symbols.iter_mut().find(|s| s.id == symbol).ok_or(format!("no symbol {symbol}"))?.shapes = contents;
            }
            Command::RenameSymbol { symbol, name } => doc.symbols.iter_mut().find(|s| s.id == symbol).ok_or(format!("no symbol {symbol}"))?.name = name,
            Command::ImportSymbols { symbols } => {
                for mut s in symbols {
                    s.id = doc.symbols.iter().map(|x| x.id + 1).max().unwrap_or(1);
                    ids.push(s.id as u64);
                    doc.symbols.push(s);
                }
            }
            Command::DeleteSymbol { symbol } => {
                if doc.symbol_uses.iter().any(|u| u.0 == symbol) {
                    return Err("the symbol is still used in the drawing".into());
                }
                doc.symbols.retain(|s| s.id != symbol);
            }
            Command::BreakSymbol { id } => doc.symbol_uses.retain(|u| u.1 != id),
            Command::AddTable { page, layer, at, rows, cols, w, h, font } => {
                let g = Shape::new(Geometry::Group(vec![]), Affine::translate(at.to_vec2()));
                let mut made = vec![];
                Self::run(doc, Command::AddShape { page, layer, shape: g }, &mut made)?;
                doc.tables.push(library::Table::new(made[0], rows, cols, w, h, &font));
                ids.extend(made);
            }
            Command::InsertTable { page, layer, at, mut table, instead } => {
                let g = Shape::new(Geometry::Group(vec![]), Affine::translate(at.to_vec2()));
                let mut made = vec![];
                let add = match instead {
                    Some(old) => Command::Replace { ids: vec![old], with: vec![g] },
                    None => Command::AddShape { page, layer, shape: g },
                };
                Self::run(doc, add, &mut made)?;
                table.id = made[0];
                doc.tables.push(table);
                ids.extend(made);
            }
            Command::SetTable { table } => {
                let t = doc.tables.iter_mut().find(|t| t.id == table.id).ok_or("no such table")?;
                *t = table;
            }
            Command::MoveToMaster { id } => {
                if doc.master.iter().any(|l| l.shapes.iter().any(|s| s.id == id)) {
                    return Err("already on the master layer".into());
                }
                let s = doc.find(id).ok_or(format!("no shape {id}"))?.clone();
                for l in doc.pages.iter_mut().flat_map(|p| &mut p.layers) {
                    l.shapes.retain(|x| x.id != id);
                }
                if doc.master.is_empty() {
                    doc.master.push(Layer::new("Master layer"));
                }
                doc.master[0].shapes.push(s);
            }
            Command::MoveFromMaster { id, page, layer } => {
                let s = doc.master.iter().flat_map(|l| &l.shapes).find(|s| s.id == id).cloned().ok_or(format!("no master object {id}"))?;
                doc.layer_mut(page, layer)?.shapes.push(s);
                for l in &mut doc.master {
                    l.shapes.retain(|x| x.id != id);
                }
                doc.master.retain(|l| !l.shapes.is_empty());
            }
            Command::SetDocInfo { key, value } => {
                if value.trim().is_empty() {
                    doc.info.remove(&key);
                } else {
                    doc.info.insert(key, value);
                }
            }
            Command::SetObjectData { id, key, value } => {
                doc.find_deep(id).ok_or(format!("no shape {id}"))?;
                let key = key.trim().to_string();
                if key.is_empty() {
                    return Err("a data field needs a name".into());
                }
                let fields = doc.object_data.entry(id).or_default();
                match value {
                    Some(v) => drop(fields.insert(key, v)),
                    None => drop(fields.remove(&key)),
                }
                if fields.is_empty() {
                    doc.object_data.remove(&id);
                }
            }
            Command::CloneEffect { source, ids: targets } => {
                let src = doc.find(source).ok_or(format!("no shape {source}"))?.clone();
                for t in targets.into_iter().filter(|&t| t != source) {
                    let base = shaping::effect_base(doc.find(t).ok_or(format!("no shape {t}"))?);
                    let cloned = shaping::copy_effect(&src, &base).ok_or("that object has no effect to clone")?;
                    *doc.find_mut(t)? = cloned;
                    doc.effect_clones.retain(|l| l.1 != t);
                    doc.effect_clones.push((source, t));
                }
            }
            Command::Batch(cmds) => {
                for c in cmds {
                    Self::run(doc, c, ids)?;
                }
            }
        }
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.commit();
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.doc, prev));
        self.bump();
        let l = self.undo_labels.pop().unwrap_or_default();
        self.redo_labels.push(l);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.commit();
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.doc, next));
        self.bump();
        let l = self.redo_labels.pop().unwrap_or_default();
        self.undo_labels.push(l);
        true
    }

    fn push_undo(&mut self, old: Document, label: String) {
        self.undo.push(old);
        self.undo_labels.push(label);
        self.redo.clear();
        self.redo_labels.clear();
        // Each step is a whole document: keep the newest UNDO_LIMIT, so memory stays bounded.
        // Limitation: whole-document snapshots; copy-on-write layers (Arc) if documents get very large.
        if self.undo.len() > UNDO_LIMIT {
            let extra = self.undo.len() - UNDO_LIMIT;
            self.undo.drain(..extra);
            self.undo_labels.drain(..extra.min(self.undo_labels.len()));
        }
    }

    /// Work done after every change: connectors and dimensions follow their
    /// objects, page numbers and style links are brought up to date.
    fn settle(doc: &mut Document) {
        technical::reroute(doc);
        edit::update_fields(doc);
        shaping::update_clones(doc);
        shaping::update_object_clones(doc);
        library::update(doc);
        shaping::update_text_wrap(doc);
        shaping::update_text_paths(doc);
        shaping::update_text_links(doc);
    }

    /// The undo history, oldest first, and the steps that can be redone, next first.
    pub fn history(&self) -> (&[String], Vec<&String>) {
        (&self.undo_labels, self.redo_labels.iter().rev().collect())
    }

    /// Undoes or redoes until `n` steps of the history are done.
    pub fn go_to(&mut self, n: usize) {
        while self.undo.len() > n && self.undo() {}
        while self.undo.len() < n && self.redo() {}
    }

    /// Edit > Repeat: the last change again, on `ids` when it changed objects
    /// one by one (a fill, an outline, a move ...), as is otherwise.
    pub fn repeat(&mut self, ids: &[ShapeId]) -> Result<Vec<ShapeId>, String> {
        let last = self.last.clone().ok_or("nothing to repeat")?;
        let cmd = match retarget(&last, ids) {
            Some(c) => c,
            None if ids.is_empty() => last,
            None => return Err("the last change cannot be repeated on the selection".into()),
        };
        self.apply(cmd)
    }
}

/// `cmd` (or the first of a batch) made for each of `ids` instead of the
/// object it was for; None if it is not a per-object change.
fn retarget(cmd: &Command, ids: &[ShapeId]) -> Option<Command> {
    let one = match cmd {
        Command::Batch(v) => v.first()?,
        c => c,
    };
    let v = serde_json::to_value(one).ok()?;
    let (variant, fields) = v.as_object()?.iter().next()?;
    // What was made of one object, or a step of several kinds (joined, cut apart), is not for another.
    let kind = std::mem::discriminant(one);
    if matches!(one, Command::SetShape { .. } | Command::SetGeometry { .. }) || matches!(cmd, Command::Batch(v) if v.iter().any(|c| std::mem::discriminant(c) != kind)) {
        return None;
    }
    if !fields.get("id").is_some_and(|f| f.is_u64()) || ids.is_empty() {
        return None;
    }
    let cmds = ids
        .iter()
        .map(|&id| {
            let mut f = fields.clone();
            f["id"] = id.into();
            serde_json::from_value(serde_json::json!({ variant: f })).ok()
        })
        .collect::<Option<Vec<Command>>>()?;
    Some(Command::Batch(cmds))
}

/// A small demo document used by the CLI and tests.
pub fn sample() -> Document {
    let mut e = Engine::new(Document::new(400.0, 300.0));
    let red = Color::Rgb { r: 0.85, g: 0.15, b: 0.15 };
    let shapes = [
        Shape {
            hidden: false,
            locked: false,
            path_cache: PathCache::default(),
            fade: None,
            mask: None,
            mask_pieces: None,
                    together: false,
                    micron: None,
            id: 0,
            geometry: Geometry::Rect { w: 160.0, h: 100.0, radius: 12.0 },
            transform: Affine::translate((40.0, 40.0)),
            fill: Fill::Linear { start: red, end: Color::cmyk(0.0, 1.0, 0.0, 0.0), angle: 0.0 },
            stroke: Some(Stroke::solid(Color::BLACK, 3.0)),
            opacity: 1.0,
            even_odd: false,
            blend: Blend::Normal,
            shadow: None,
            lens: None,
            lens_opts: Default::default(),
            overprint_fill: false,
            overprint_line: false,
            clip: vec![],
        },
        Shape {
            hidden: false,
            locked: false,
            path_cache: PathCache::default(),
            fade: None,
            mask: None,
            mask_pieces: None,
                    together: false,
                    micron: None,
            id: 0,
            geometry: Geometry::Ellipse { rx: 80.0, ry: 50.0 },
            transform: Affine::translate((260.0, 180.0)) * Affine::rotate(0.4),
            fill: Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)),
            stroke: None,
            opacity: 0.8,
            even_odd: false,
            blend: Blend::Normal,
            shadow: None,
            lens: None,
            lens_opts: Default::default(),
            overprint_fill: false,
            overprint_line: false,
            clip: vec![],
        },
        Shape {
            hidden: false,
            locked: false,
            path_cache: PathCache::default(),
            fade: None,
            mask: None,
            mask_pieces: None,
                    together: false,
                    micron: None,
            id: 0,
            geometry: Geometry::Polygon { sides: 5, rx: 50.0, ry: 50.0, star: Some(0.4) },
            transform: Affine::translate((100.0, 220.0)),
            fill: Fill::Solid(Color::Rgb { r: 1.0, g: 0.8, b: 0.0 }),
            stroke: Some(Stroke::solid(Color::BLACK, 1.5)),
            opacity: 1.0,
            even_odd: false,
            blend: Blend::Normal,
            shadow: None,
            lens: None,
            lens_opts: Default::default(),
            overprint_fill: false,
            overprint_line: false,
            clip: vec![],
        },
    ];
    let mut text = Shape::new(Geometry::Text { text: "Curvexa".into(), font: "Arial".into(), size: 32.0, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() }, Affine::translate((225.0, 70.0)));
    (text.fill, text.stroke) = (Fill::Solid(Color::BLACK), None);
    for shape in shapes.into_iter().chain([text]) {
        e.apply(Command::AddShape { page: 0, layer: 0, shape }).unwrap();
    }
    e.doc
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_number_gone_wrong_does_not_cost_the_drawing() {
        let mut doc = Document::new(100.0, 100.0);
        let ok = Shape::new(Geometry::Rect { w: 9.0, h: 9.0, radius: 0.0 }, Affine::translate((5.0, 5.0)));
        let mut bad = ok.clone();
        bad.transform = Affine::new([1.0, 0.0, 0.0, f64::NAN, f64::INFINITY, 2.0]);
        doc.pages[0].layers[0].shapes = vec![bad, ok.clone()];
        let back = Document::from_json(&doc.to_json()).unwrap();
        assert_eq!(back.pages[0].layers[0].shapes[0].transform.as_coeffs(), [1.0, 0.0, 0.0, 0.0, 0.0, 2.0]);
        assert_eq!(back.pages[0].layers[0].shapes[1], ok);
        assert!(Document::from_json(r#"{"format": null}"#).is_err_and(|e| e.contains("newer")));
        assert!(Document::from_json("not a drawing").is_err_and(|e| e.contains("damaged")));
    }

    #[test]
    fn json_round_trip() {
        let doc = sample();
        assert_eq!(Document::from_json(&doc.to_json()).unwrap(), doc);
        assert!(Document::from_json(r#"{"format":"x","version":1,"pages":[],"next_id":1}"#).is_err());
    }

    #[test]
    fn undo_is_bounded() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 1.0, h: 1.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap()[0];
        for _ in 0..UNDO_LIMIT + 50 {
            e.apply(Command::Transform { id, by: Affine::translate((1.0, 0.0)) }).unwrap();
        }
        assert_eq!(e.history().0.len(), UNDO_LIMIT);
        let mut n = 0;
        while e.undo() {
            n += 1;
        }
        assert_eq!(n, UNDO_LIMIT);
    }

    #[test]
    fn shadowed_groups_and_thick_outlines_hit() {
        let sq = |x: f64| {
            let mut s = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((x, 0.0)));
            s.fill = Fill::Solid(Color::BLACK);
            s
        };
        // A group with a drop shadow: hit-testing used to recurse until the stack overflowed.
        let mut g = Shape::new(Geometry::Group(vec![sq(0.0), sq(20.0)]), Affine::IDENTITY);
        g.shadow = Some(Shadow { dx: 2.0, dy: 2.0, blur: 1.0, color: Color::BLACK, opacity: 0.5, blend: Blend::Multiply });
        assert!(g.hit(Point::new(5.0, 5.0), 0.5));
        assert!(!g.hit(Point::new(15.0, 5.0), 0.5));
        assert!(!g.hit(Point::new(500.0, 500.0), 0.5));
        // A 20-wide outline is grabbed 9 units outside the path.
        let mut line = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY);
        line.stroke = Some(Stroke::solid(Color::BLACK, 20.0));
        assert!(line.hit(Point::new(-9.0, 5.0), 0.5));
    }

    #[test]
    fn quick_bbox_matches_the_path() {
        let text = Geometry::Text { text: "Box me".into(), font: "Arial".into(), size: 18.0, spans: vec![], align: text::Align::Center, wrap: None, para: Default::default() };
        let mut star = BezPath::new();
        star.move_to((0.0, 0.0));
        star.curve_to((30.0, -20.0), (60.0, 40.0), (10.0, 50.0));
        star.close_path();
        for g in [Geometry::Rect { w: 30.0, h: 12.0, radius: 3.0 }, Geometry::Ellipse { rx: 9.0, ry: 4.0 }, Geometry::Path(star), text] {
            for t in [Affine::translate((5.0, 7.0)), Affine::scale_non_uniform(-2.0, 0.5) * Affine::translate((1.0, 1.0)), Affine::rotate(0.3)] {
                let s = Shape::new(g.clone(), t);
                let (a, b) = (s.bbox(), s.to_path().bounding_box());
                assert!((a.x0 - b.x0).abs() < 1e-6 && (a.y0 - b.y0).abs() < 1e-6 && (a.x1 - b.x1).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn outline_options_and_empty_frames() {
        let mut e = Engine::new(Document::new(200.0, 200.0));
        let mut s = Shape::new(Geometry::Rect { w: 40.0, h: 20.0, radius: 0.0 }, Affine::IDENTITY);
        s.fill = Fill::Solid(Color::BLACK);
        let st = s.stroke.as_mut().unwrap();
        (st.width, st.behind, st.scale) = (4.0, true, true);
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: s }).unwrap()[0];
        // Behind fill: the outline is drawn first, the fill over it.
        let l = e.doc.find(a).unwrap().leaves();
        assert!(l.len() == 2 && l[0].stroke.is_some() && l[0].fill == Fill::None && l[1].stroke.is_none());
        // Scale with object: twice the size, twice the width.
        e.apply(Command::Transform { id: a, by: Affine::scale(2.0) }).unwrap();
        let mut st = e.doc.find(a).unwrap().stroke.clone().unwrap();
        assert!((st.width - 8.0).abs() < 1e-9);
        // A flat nib held level: the outline is a filled piece, 8 pt across upright lines and 2 pt across level ones.
        (st.behind, st.nib) = (false, Some((0.25, 0.0)));
        e.apply(Command::SetStroke { id: a, stroke: Some(st) }).unwrap();
        let l = e.doc.find(a).unwrap().leaves();
        let pen = l.last().unwrap();
        assert!(l.len() == 2 && pen.stroke.is_none() && pen.fill != Fill::None);
        let b = kurbo::Shape::bounding_box(&pen.to_path());
        assert!((b.width() - 88.0).abs() < 0.5 && (b.height() - 42.0).abs() < 0.5, "{b:?}");
        // Splitting a table cell: a new column through the table, the other rows merged back.
        let mut t = library::Table::new(1, 2, 2, 100.0, 40.0, "Arial");
        t.split_cell(0, 0, true);
        assert_eq!((t.cols.clone(), t.merges.clone(), t.cells[0].len()), (vec![25.0, 25.0, 50.0], vec![(1, 0, 1, 1)], 3));
        t.split_cell(1, 2, false);
        assert_eq!((t.rows.clone(), t.merges.clone()), (vec![20.0, 10.0, 10.0], vec![(1, 0, 2, 1)]));
        // An empty PowerClip frame; what is placed in it later joins it and stays where it was.
        let r = |x: f64| Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((x, 100.0)));
        let f = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(0.0) }).unwrap()[0];
        let k = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(30.0) }).unwrap()[0];
        // Replaced in place: new ids but for the one that keeps its own, and a locked layer stays as it is.
        let old = e.doc.find(k).unwrap().clone();
        let made = e.apply(Command::Replace { ids: vec![k], with: vec![Shape { id: 0, ..old.clone() }, old.clone(), old.clone()] }).unwrap();
        assert!(made[1] == k && made[0] != k && made[2] != k && made[0] != made[2]);
        let at = |e: &Engine, id| e.doc.pages[0].layers[0].shapes.iter().position(|s| s.id == id).unwrap();
        assert!(at(&e, made[0]) + 1 == at(&e, k) && at(&e, k) + 1 == at(&e, made[2]));
        e.apply(Command::SetLayer { page: 0, layer: 0, visible: true, locked: true }).unwrap();
        assert!(e.apply(Command::Replace { ids: vec![k], with: vec![] }).is_err() && e.doc.find(k).is_some());
        e.undo();
        e.undo();
        e.apply(Command::PlaceInside { frame: f, contents: vec![] }).unwrap();
        e.apply(Command::Transform { id: f, by: Affine::translate((5.0, 0.0)) }).unwrap();
        e.apply(Command::PlaceInside { frame: f, contents: vec![k] }).unwrap();
        let clip = e.doc.find(f).unwrap();
        let Geometry::Clip { frame, contents } = &clip.geometry else { panic!() };
        assert!(contents.len() == 1 && matches!(frame.geometry, Geometry::Rect { .. }));
        assert!(((clip.transform * contents[0].transform).translation() - kurbo::Vec2::new(30.0, 100.0)).hypot() < 1e-9);
        // Contents not locked to the frame stay put when the frame moves; locked again, they follow.
        let place = |e: &Engine| {
            let clip = e.doc.find(f).unwrap();
            let Geometry::Clip { contents, .. } = &clip.geometry else { panic!() };
            (clip.transform * contents[0].transform).translation()
        };
        e.apply(Command::SetClipLock { id: f, locked: false }).unwrap();
        e.apply(Command::Transform { id: f, by: Affine::translate((50.0, 7.0)) }).unwrap();
        assert!((place(&e) - kurbo::Vec2::new(30.0, 100.0)).hypot() < 1e-9);
        e.apply(Command::SetClipLock { id: f, locked: true }).unwrap();
        e.apply(Command::Transform { id: f, by: Affine::translate((1.0, 0.0)) }).unwrap();
        assert!((place(&e) - kurbo::Vec2::new(31.0, 100.0)).hypot() < 1e-9);
    }

    #[test]
    fn blends_split_and_guides_tilt() {
        let mut e = Engine::new(Document::new(400.0, 400.0));
        let r = |x: f64| Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((x, 0.0)));
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(0.0) }).unwrap()[0];
        let b = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(100.0) }).unwrap()[0];
        e.apply(Command::MakeBlend { a, b, steps: 4 }).unwrap();
        let blend = e.doc.pages[0].layers[0].shapes.iter().find(|s| matches!(s.geometry, Geometry::Blend { .. })).unwrap().id;
        let before = e.doc.find(blend).unwrap().bbox();
        let parts = e.apply(Command::SplitBlend { id: blend, at: 2 }).unwrap();
        let steps: Vec<u32> = parts.iter().map(|&p| match &e.doc.find(p).unwrap().geometry { Geometry::Blend { steps, .. } => *steps, _ => panic!() }).collect();
        assert_eq!(steps, vec![1, 2]);
        let after = e.doc.bbox_of(&parts).unwrap();
        assert!((before.x0 - after.x0).abs() < 1e-6 && (before.x1 - after.x1).abs() < 1e-6);
        // The first part ends where the second starts: at step 2 of 4, 40 pt along.
        assert!((e.doc.find(parts[0]).unwrap().bbox().x1 - e.doc.find(parts[1]).unwrap().bbox().x0 - 10.0).abs() < 1.5);
        // A vertical guide at x = 50 tilted 45 degrees about (50, 0) passes through (40, 10).
        let g = Guide { vertical: true, pos: 50.0, angle: 45.0, ..Default::default() };
        let q = g.nearest(Point::new(60.0, 0.0));
        assert!(g.distance(q) < 1e-9 && (q - Point::new(60.0, 0.0)).hypot() > 1.0);
        assert!(g.distance(Point::new(40.0, 10.0)) < 1e-9 && (Guide { vertical: true, pos: 50.0, ..Default::default() }).distance(Point::new(40.0, 10.0)) == 10.0);
    }

    #[test]
    fn cached_path_follows_the_geometry() {
        let text = |t: &str| Geometry::Text { text: t.into(), font: "Arial".into(), size: 12.0, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() };
        let mut s = Shape::new(text("Hi"), Affine::IDENTITY);
        let short = s.bbox();
        assert_eq!(s.bbox(), short);
        s.geometry = text("Hello there");
        assert!(s.bbox().width() > short.width());
        assert_eq!(s.to_path(), s.geometry.to_local_path());
    }

    #[test]
    fn revision_follows_changes() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let r0 = e.rev();
        e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 1.0, h: 1.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap();
        let r1 = e.rev();
        assert_ne!(r0, r1);
        e.undo();
        assert!(e.rev() != r1 && e.rev() != r0);
        assert_ne!(Engine::new(Document::new(1.0, 1.0)).rev(), e.rev());
        assert_ne!(Engine::default().rev(), Engine::default().rev());
    }

    #[test]
    fn master_layer_objects_do_not_panic() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap()[0];
        let b = e.apply(Command::AddShape { page: 0, layer: 0, shape: Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::IDENTITY) }).unwrap()[0];
        let s = e.doc.pages[0].layers[0].shapes.remove(0);
        e.doc.master.push(Layer::new("Master layer"));
        e.doc.master[0].shapes.push(s);
        assert!(e.apply(Command::CloneObject { id: a, by: Affine::IDENTITY }).is_err());
        assert!(e.apply(Command::CreateSymbol { name: String::new(), ids: vec![a] }).is_err());
        e.apply(Command::Arrange { id: a, to_front: false }).unwrap();
        // No second copy on the master layer; restacking takes it off the master layer.
        assert!(e.apply(Command::MoveToMaster { id: a }).is_err());
        e.apply(Command::Restack { id: a, page: 0, layer: 0, index: 0 }).unwrap();
        assert!(e.doc.master.is_empty());
        let count = e.doc.pages[0].layers[0].shapes.iter().filter(|s| s.id == a).count();
        assert_eq!(count, 1);
        let _ = b;
    }

    #[test]
    fn review_regressions() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        let r = |x: f64| {
            let mut s = Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radius: 0.0 }, Affine::translate((x, 0.0)));
            s.fill = Fill::Solid(Color::BLACK);
            s
        };
        // Amending after an undo leaves no stale redo labels.
        let a = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(0.0) }).unwrap()[0];
        e.apply(Command::Transform { id: a, by: Affine::translate((1.0, 0.0)) }).unwrap();
        e.undo();
        assert_eq!(e.history().1.len(), 1);
        e.amend(Command::Transform { id: a, by: Affine::translate((2.0, 0.0)) }).unwrap();
        assert!(e.history().1.is_empty() && !e.can_redo());
        // A pasted PowerClip gets fresh ids inside it, distinct from the original's.
        let b = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(20.0) }).unwrap()[0];
        let c = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(40.0) }).unwrap()[0];
        e.apply(Command::PlaceInside { frame: c, contents: vec![b] }).unwrap();
        let clip = e.doc.find(c).unwrap().clone();
        let copy = e.apply(Command::AddShape { page: 0, layer: 0, shape: clip.clone() }).unwrap()[0];
        let ids = |s: &Shape| -> Vec<ShapeId> {
            let Geometry::Clip { frame, contents } = &s.geometry else { panic!() };
            std::iter::once(frame.id).chain(contents.iter().map(|k| k.id)).collect()
        };
        let (old, new) = (ids(&clip), ids(e.doc.find(copy).unwrap()));
        assert!(new.iter().all(|id| *id != 0 && !old.contains(id)), "{old:?} {new:?}");
        // Ungroup keeps the group's merge mode, fade and lock on its children.
        let g1 = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(60.0) }).unwrap()[0];
        let g2 = e.apply(Command::AddShape { page: 0, layer: 0, shape: r(80.0) }).unwrap()[0];
        let g = e.apply(Command::Group { ids: vec![g1, g2] }).unwrap()[0];
        e.apply(Command::SetMergeMode { id: g, blend: Blend::Multiply }).unwrap();
        e.apply(Command::SetFade { id: g, fade: Some(Fade { radial: false, angle: 0.0, start: 1.0, end: 0.0 }) }).unwrap();
        let kids = e.apply(Command::Ungroup { id: g }).unwrap();
        assert!(kids.iter().all(|&k| { let s = e.doc.find(k).unwrap(); s.blend == Blend::Multiply && s.fade.is_some() }));
    }

    #[test]
    fn pages_reorder() {
        let mut e = Engine::new(Document::new(100.0, 100.0));
        e.apply(Command::AddPage { width: 20.0, height: 20.0 }).unwrap();
        e.apply(Command::AddPage { width: 30.0, height: 30.0 }).unwrap();
        e.apply(Command::MovePage { from: 2, to: 0 }).unwrap();
        assert_eq!(e.doc.pages.iter().map(|p| p.width).collect::<Vec<_>>(), vec![30.0, 100.0, 20.0]);
        assert!(e.apply(Command::MovePage { from: 3, to: 0 }).is_err());
    }

    #[test]
    fn undo_redo() {
        let start = sample();
        let mut e = Engine::new(start.clone());
        e.apply(Command::Transform { id: 1, by: Affine::translate((10.0, 0.0)) }).unwrap();
        e.apply(Command::SetFill { id: 1, fill: Fill::None }).unwrap();
        e.apply(Command::Arrange { id: 1, to_front: true }).unwrap();
        e.apply(Command::DeleteShape { id: 2 }).unwrap();
        let end = e.doc.clone();

        // Failing commands, including a batch that fails halfway, change nothing.
        assert!(e.apply(Command::DeleteShape { id: 99 }).is_err());
        let bad = Command::Batch(vec![Command::DeleteShape { id: 1 }, Command::DeleteShape { id: 99 }]);
        assert!(e.apply(bad).is_err());
        assert_eq!(e.doc, end);

        while e.undo() {}
        assert_eq!(e.doc, start);
        while e.redo() {}
        assert_eq!(e.doc, end);

        // A new edit after undo drops the redo branch.
        e.undo();
        e.apply(Command::AddPage { width: 10.0, height: 10.0 }).unwrap();
        assert!(!e.redo());
    }

    #[test]
    fn preview_is_one_undo_step() {
        let start = sample();
        let mut e = Engine::new(start.clone());
        for dx in 1..=5 {
            e.preview(Command::Transform { id: 1, by: Affine::translate((dx as f64, 0.0)) }).unwrap();
        }
        // Each preview replaces the last: total move is 5, not 15.
        assert_eq!(e.doc.find(1).unwrap().transform, Affine::translate((45.0, 40.0)));
        e.commit();
        assert!(e.undo());
        assert_eq!(e.doc, start);
        assert!(!e.undo());

        e.preview(Command::DeleteShape { id: 1 }).unwrap();
        e.cancel();
        assert_eq!(e.doc, start);
    }

    #[test]
    fn locked_layer_rejects_add_and_hit() {
        let mut e = Engine::new(sample());
        e.apply(Command::SetLayer { page: 0, layer: 0, visible: true, locked: true }).unwrap();
        let shape = e.doc.find(1).unwrap().clone();
        assert!(e.apply(Command::AddShape { page: 0, layer: 0, shape }).is_err());
        assert_eq!(e.doc.pages[0].hit(Point::new(100.0, 90.0), 1.0), None);
    }

    #[test]
    fn hit_testing() {
        let doc = sample();
        let page = &doc.pages[0];
        assert_eq!(page.hit(Point::new(100.0, 90.0), 1.0), Some(1)); // inside filled rect
        assert_eq!(page.hit(Point::new(5.0, 5.0), 1.0), None);
        assert_eq!(page.inside(Rect::new(0.0, 0.0, 210.0, 150.0)), vec![1]);
    }

    #[test]
    fn move_node_keeps_closed_path_closed() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.curve_to((5.0, 0.0), (10.0, 5.0), (10.0, 10.0));
        p.line_to((0.0, 0.0));
        p.close_path();
        move_path_point(&mut p, 0, 2, Vec2::new(1.0, 2.0));
        let els = p.elements();
        assert_eq!(els[0], PathEl::MoveTo(Point::new(1.0, 2.0)));
        assert_eq!(els[1], PathEl::CurveTo(Point::new(6.0, 2.0), Point::new(10.0, 5.0), Point::new(10.0, 10.0)));
        assert_eq!(els[2], PathEl::LineTo(Point::new(1.0, 2.0)));
        // Control point moves alone.
        move_path_point(&mut p, 1, 1, Vec2::new(0.0, 1.0));
        assert_eq!(p.elements()[1], PathEl::CurveTo(Point::new(6.0, 2.0), Point::new(10.0, 6.0), Point::new(10.0, 10.0)));
    }

    #[test]
    fn group_ungroup_round_trip() {
        let start = sample();
        let mut e = Engine::new(start.clone());
        let g = e.apply(Command::Group { ids: vec![1, 3] }).unwrap()[0];
        let layer = &e.doc.pages[0].layers[0].shapes;
        // Group takes the topmost member's place (above the ellipse #2).
        assert_eq!(layer.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2, g, 4]);
        e.apply(Command::Transform { id: g, by: Affine::translate((5.0, 0.0)) }).unwrap();
        assert_eq!(e.doc.pages[0].hit(Point::new(105.0, 90.0), 1.0), Some(g));
        let kids = e.apply(Command::Ungroup { id: g }).unwrap();
        assert_eq!(kids, vec![1, 3]);
        assert_eq!(e.doc.find(1).unwrap().transform, Affine::translate((45.0, 40.0)));
        while e.undo() {}
        assert_eq!(e.doc, start);
    }

    /// The random outlines to check: `SHAPING=<first>,<how many>`, or the first `many`.
    pub(crate) fn seeds(many: u64) -> (u64, u64) {
        std::env::var("SHAPING").ok().and_then(|s| s.split_once(',').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap()))).unwrap_or((0, many))
    }

    /// Numbers from 0 to 1.
    pub(crate) fn random(seed: u64) -> impl FnMut() -> f64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x1234_5678_9ABC_DEF1;
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// An outline as people draw them: often on a grid, often not turned.
    pub(crate) fn drawn(rnd: &mut dyn FnMut() -> f64) -> BezPath {
        use kurbo::{Circle, Ellipse, Rect, Shape as _, Vec2};
        let grid = |v: f64| (v * 10.0).floor() * 10.0;
        let at = if rnd() < 0.5 { Vec2::new(grid(rnd()), grid(rnd())) } else { Vec2::new(rnd() * 90.0, rnd() * 90.0) };
        let size = if rnd() < 0.5 { 10.0 + grid(rnd() * 0.6) } else { 5.0 + 60.0 * rnd() };
        let turn = if rnd() < 0.6 { 0.0 } else { rnd() * 6.3 };
        let p: BezPath = match (rnd() * 6.0) as usize {
            0 => Rect::new(0.0, 0.0, size, size * 0.5).to_path(0.01),
            1 => Circle::new((0.0, 0.0), size / 2.0).to_path(0.001),
            2 => Ellipse::new((0.0, 0.0), (size, size * 0.4), 0.0).to_path(0.001),
            3 => Rect::new(0.0, 0.0, size, size).to_rounded_rect(size * 0.2).to_path(0.001),
            4 => (0..10).map(|i| Vec2::from_angle(i as f64 * 0.62831853) * size * if i % 2 == 0 { 0.5 } else { 0.2 }).enumerate().map(|(i, v)| if i == 0 { PathEl::MoveTo(v.to_point()) } else { PathEl::LineTo(v.to_point()) }).chain([PathEl::ClosePath]).collect(),
            _ => {
                let letter = "aegBQS8&%gthR".chars().nth((rnd() * 13.0) as usize).unwrap();
                Geometry::Text { text: letter.into(), font: "Times New Roman".into(), size, spans: vec![], align: text::Align::Left, wrap: None, para: Default::default() }.to_local_path()
            }
        };
        Affine::translate(at) * Affine::rotate(turn) * p
    }

    /// An outline as fine lines.
    pub(crate) fn lines(p: &BezPath, fine: f64) -> Vec<(Point, Point)> {
        use kurbo::ParamCurve as _;
        let mut out = BezPath::new();
        kurbo::flatten(p.iter(), fine, |e| out.push(e));
        close_subpaths(&out).segments().map(|s| (s.start(), s.end())).collect()
    }

    /// Whether they go round a point (`winding` of curves errs now and then).
    pub(crate) fn inside(l: &[(Point, Point)], p: Point) -> bool {
        let turn = |(a, b): &(Point, Point)| {
            let right = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
            i32::from(a.y <= p.y && b.y > p.y && right > 0.0) - i32::from(a.y > p.y && b.y <= p.y && right < 0.0)
        };
        l.iter().map(turn).sum::<i32>() != 0
    }

    /// Weld, trim, intersect and the rest, checked point by point on outlines as people draw them:
    /// letters, shapes on a grid that share edges and corners, circles that touch, near copies.
    /// `SHAPING=<first>,<how many>` tries others.
    #[test]
    fn shaping_is_right_everywhere() {
        use kurbo::Shape as _;
        let (first, many) = seeds(60);
        let (mut wrong, mut refused) = (vec![], vec![]);
        for seed in first..first + many {
            let mut rnd = random(seed);
            let mut a = drawn(&mut rnd);
            // What an earlier step left.
            for _ in 0..(rnd() * 4.0) as usize {
                let next = drawn(&mut rnd);
                a = boolean(&a, &next, if rnd() < 0.5 { BoolOp::Union } else { BoolOp::Difference }).unwrap();
            }
            let b = match (rnd() * 6.0) as usize {
                // The same again: in its place, a hair away, or a little turned.
                0 => a.clone(),
                1 => Affine::translate((1e-6 * rnd(), 1e-4 * rnd())) * a.clone(),
                2 => Affine::rotate_about(0.02 * rnd(), a.bounding_box().center()) * a.clone(),
                _ => drawn(&mut rnd),
            };
            // From a tenth of a millimetre to a wall.
            let big = [1.0, 1.0, 0.003, 100.0][(rnd() * 4.0) as usize];
            let (a, b) = (close_subpaths(&(Affine::scale(big) * a)), close_subpaths(&(Affine::scale(big) * b)));
            if a.elements().is_empty() || b.elements().is_empty() {
                continue; // no such font on this machine
            }
            let all = a.bounding_box().union(b.bounding_box());
            let edges: Vec<kurbo::PathSeg> = a.segments().chain(b.segments()).collect();
            let near = |p: Point| edges.iter().any(|s| kurbo::ParamCurveNearest::nearest(s, p, 1e-6).distance_sq < (0.02 * big).powi(2));
            let points: Vec<Point> = (0..400).map(|_| Point::new(all.x0 + rnd() * all.width(), all.y0 + rnd() * all.height())).filter(|p| !near(*p)).collect();
            let (la, lb) = (lines(&a, 0.002 * big), lines(&b, 0.002 * big));
            for (k, op) in [BoolOp::Union, BoolOp::Intersect, BoolOp::Difference, BoolOp::Xor].into_iter().enumerate() {
                let want = |p: Point| {
                    let (a, b) = (inside(&la, p), inside(&lb, p));
                    [a || b, a && b, a && !b, a != b][k]
                };
                match boolean(&a, &b, op) {
                    Err(e) => refused.push(format!("{seed}/{k}: {e}")),
                    Ok(r) => {
                        let lr = lines(&r, 0.002 * big);
                        let off = points.iter().filter(|p| inside(&lr, **p) != want(**p)).count();
                        if off > 0 {
                            if let Ok(to) = std::env::var("SHAPING_SVG") {
                                let svg = [(&a, "#00f"), (&b, "#080"), (&r, "#f00")].iter().map(|(p, c)| format!("<path d='{}' fill='{c}' fill-opacity='.25' stroke='{c}' stroke-width='.1'/>", p.to_svg())).collect::<String>();
                                let marks = points.iter().filter(|p| inside(&lr, **p) != want(**p)).map(|p| format!("<circle cx='{}' cy='{}' r='.4'/>", p.x, p.y)).collect::<String>();
                                std::fs::write(format!("{to}/{seed}-{k}.svg"), format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='{} {} {} {}' width='600' height='600'>{svg}{marks}</svg>", all.x0 - 2.0, all.y0 - 2.0, all.width() + 4.0, all.height() + 4.0)).unwrap();
                            }
                            wrong.push(format!("{seed}/{k}: {off} of {} points", points.len()));
                        }
                    }
                }
            }
        }
        println!("{} wrong {:?}\n{} refused {:?}", wrong.len(), &wrong[..wrong.len().min(40)], refused.len(), &refused[..refused.len().min(40)]);
        assert!(wrong.is_empty() && refused.is_empty());
    }

    #[test]
    fn boolean_ops_keep_holes() {
        let big = Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        let small = Ellipse::new((50.0, 50.0), (20.0, 20.0), 0.0).to_path(0.1);
        let ring = boolean(&big, &small, BoolOp::Difference).unwrap();
        assert!(ring.contains(Point::new(5.0, 5.0)) && !ring.contains(Point::new(50.0, 50.0)));
        let both = boolean(&big, &small, BoolOp::Intersect).unwrap();
        assert!((both.area().abs() - std::f64::consts::PI * 400.0).abs() < 2.0);
        let mut open = BezPath::new();
        open.move_to((0.0, 0.0));
        open.line_to((10.0, 10.0));
        assert!(boolean(&big, &open, BoolOp::Union).is_err());
    }

    #[test]
    fn text_outlines_when_a_font_exists() {
        let p = text::outline("Hi", "Arial", 24.0, text::Align::Left);
        if text::fonts().len() > 0 {
            let b = p.bounding_box();
            assert!(b.width() > 5.0 && b.y1 <= 1.0 && b.y0 < -10.0, "{b:?}");
        }
    }

    #[test]
    fn old_files_without_new_fields_load() {
        let mut j: serde_json::Value = serde_json::from_str(&sample().to_json()).unwrap();
        j["pages"][0].as_object_mut().unwrap().remove("guides");
        j["pages"][0]["layers"][0]["shapes"][0].as_object_mut().unwrap().remove("opacity");
        let doc = Document::from_json(&j.to_string()).unwrap();
        assert_eq!(doc.find(1).unwrap().opacity, 1.0);
    }

    #[test]
    fn powerclip_place_hit_extract() {
        let start = sample();
        let mut e = Engine::new(start.clone());
        // Put the star (#3) inside the rectangle frame (#1).
        e.apply(Command::PlaceInside { frame: 1, contents: vec![3] }).unwrap();
        assert!(e.doc.find(3).is_none());
        let pc = e.doc.find(1).unwrap().clone();
        assert_eq!(pc.geometry.kind_name(), "PowerClip");
        let (a, b) = (pc.bbox(), start.find(1).unwrap().bbox());
        assert!((a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1e-9, "{a:?} {b:?}");
        // Leaves: frame fill, the clipped star, frame outline.
        let leaves = pc.leaves();
        assert_eq!(leaves.len(), 3);
        assert!(leaves[0].stroke.is_none() && leaves[2].fill == Fill::None && leaves[1].clip.len() == 1);
        // The star pokes out below the frame: that part cannot be hit any more.
        let star_outside = Point::new(100.0, 200.0);
        assert!(start.find(3).unwrap().hit(star_outside, 0.5));
        assert!(!leaves[1].hit(star_outside, 0.5));
        // Moving the PowerClip moves its contents; extracting gives them back in place.
        e.apply(Command::Transform { id: 1, by: Affine::translate((10.0, 0.0)) }).unwrap();
        let out = e.apply(Command::ExtractContents { id: 1 }).unwrap();
        assert_eq!(out, vec![3]);
        let moved = |id| e.doc.find(id).unwrap().bbox();
        assert_eq!(moved(3), start.find(3).unwrap().bbox() + Vec2::new(10.0, 0.0));
        assert_eq!(moved(1), start.find(1).unwrap().bbox() + Vec2::new(10.0, 0.0));
        while e.undo() {}
        assert_eq!(e.doc, start);
    }

    #[test]
    fn shadow_piece_comes_first() {
        let mut s = sample().find(1).unwrap().clone();
        s.shadow = Some(Shadow::default());
        let leaves = s.leaves();
        assert_eq!(leaves.len(), 2);
        assert!(leaves[0].shadow.is_some() && leaves[1].shadow.is_none());
        assert_eq!(leaves[0].silhouette(), vec![leaves[1].clone()]);
        // Inside a group the shadow piece takes the group's transform too.
        let mut e = Engine::new(sample());
        e.apply(Command::SetShadow { id: 1, shadow: Some(Shadow::default()) }).unwrap();
        let g = e.apply(Command::Group { ids: vec![1, 2] }).unwrap()[0];
        e.apply(Command::Transform { id: g, by: Affine::translate((10.0, 0.0)) }).unwrap();
        let pieces = e.doc.find(g).unwrap().leaves();
        let shadow = pieces.iter().find(|l| l.shadow.is_some()).unwrap();
        assert_eq!(shadow.silhouette()[0].bbox(), sample().find(1).unwrap().bbox() + Vec2::new(10.0, 0.0));
        // Old files without the field load with no shadow.
        assert!(Document::from_json(&sample().to_json()).unwrap().shapes().all(|s| s.shadow.is_none()));
    }

    #[test]
    fn live_blend_and_break_apart() {
        let mut doc = Document::new(400.0, 300.0);
        let mut e = Engine::new(doc.clone());
        let mut a = Shape::new(Geometry::Rect { w: 20.0, h: 20.0, radius: 0.0 }, Affine::IDENTITY);
        a.fill = Fill::Solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let mut b = Shape::new(Geometry::Ellipse { rx: 10.0, ry: 10.0 }, Affine::translate((300.0, 10.0)));
        b.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let ia = e.apply(Command::AddShape { page: 0, layer: 0, shape: a }).unwrap()[0];
        let ib = e.apply(Command::AddShape { page: 0, layer: 0, shape: b }).unwrap()[0];
        let id = e.apply(Command::MakeBlend { a: ib, b: ia, steps: 4 }).unwrap()[0];
        let blend = e.doc.find(id).unwrap();
        assert_eq!(blend.leaves().len(), 6);
        assert_eq!(e.doc.shapes().count(), 1);
        // Live: more steps, and moving the blend moves everything.
        let Geometry::Blend { start, end, .. } = blend.geometry.clone() else { panic!() };
        assert_eq!((start.id, end.id), (ia, ib), "the object behind is the start");
        let geometry = Geometry::Blend { start, end, steps: 9, accel: 0.0, color_accel: 0.0, opts: Default::default() };
        e.apply(Command::SetGeometry { id, geometry }).unwrap();
        e.apply(Command::Transform { id, by: Affine::translate((0.0, 50.0)) }).unwrap();
        let blend = e.doc.find(id).unwrap();
        assert_eq!(blend.leaves().len(), 11);
        assert!((blend.bbox().y0 - 50.0).abs() < 1e-6);
        let back = Document::from_json(&e.doc.to_json()).unwrap();
        assert_eq!(back, e.doc);
        // Break apart: start, group of steps, end; ids stay unique.
        let parts = e.apply(Command::BreakBlend { id }).unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], ia);
        assert_eq!(e.doc.find(parts[1]).unwrap().leaves().len(), 9);
        let mut all: Vec<ShapeId> = e.doc.shapes().map(|s| s.id).collect();
        all.extend(e.apply(Command::Ungroup { id: parts[1] }).unwrap());
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 3 + 9);
        doc = e.doc.clone();
        assert!((doc.find(ia).unwrap().bbox().y0 - 50.0).abs() < 1e-6, "transforms kept");
    }

    #[test]
    fn live_contour_and_break_apart() {
        let mut e = Engine::new(Document::new(400.0, 300.0));
        let mut sq = Shape::new(Geometry::Rect { w: 100.0, h: 100.0, radius: 0.0 }, Affine::translate((50.0, 50.0)));
        sq.fill = Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: sq }).unwrap()[0];
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        e.apply(Command::MakeContour { id, dir: contour::Direction::Outside, steps: 3, gap: 10.0, fill: Some(white), line: None }).unwrap();
        let c = e.doc.find(id).unwrap();
        assert_eq!(c.leaves().len(), 4);
        assert!((c.bbox().x0 - 20.0).abs() < 0.2, "{:?}", c.bbox());
        assert_eq!(c.leaves().last().unwrap().bbox(), kurbo::Rect::new(50.0, 50.0, 150.0, 150.0), "object in front");
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
        let parts = e.apply(Command::BreakContour { id }).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1], id, "the object keeps its id, in front of the steps");
        assert_eq!(e.doc.find(parts[0]).unwrap().leaves().len(), 3);
        assert!(e.doc.find(0).is_none());
    }

    #[test]
    fn live_envelope() {
        let mut e = Engine::new(sample());
        let before = e.doc.find(1).unwrap().clone();
        e.apply(Command::MakeEnvelope { id: 1 }).unwrap();
        let env = e.doc.find(1).unwrap().clone();
        assert!((env.bbox().x0 - before.bbox().x0).abs() < 1e-6 && (env.bbox().y1 - before.bbox().y1).abs() < 1e-6);
        let Geometry::Envelope { base, sides, mapping } = env.geometry.clone() else { panic!() };
        let sides = envelope::drag(&sides, 12 + envelope::TOP, kurbo::Vec2::new(0.0, -30.0), envelope::Mode::SingleArc);
        e.apply(Command::SetGeometry { id: 1, geometry: Geometry::Envelope { base, sides, mapping } }).unwrap();
        let bent = e.doc.find(1).unwrap();
        assert!((bent.bbox().y0 - (before.bbox().y0 - 30.0)).abs() < 1.0, "top bulges up");
        assert!(matches!(bent.leaves()[0].fill, Fill::Linear { .. }), "keeps its fill");
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
        e.apply(Command::Transform { id: 1, by: Affine::translate((5.0, 0.0)) }).unwrap();
        e.apply(Command::ClearEffect { id: 1 }).unwrap();
        assert_eq!(e.doc.find(1).unwrap().transform, Affine::translate((5.0, 0.0)) * before.transform);
    }

    #[test]
    fn live_distortion() {
        let mut e = Engine::new(sample());
        let before = e.doc.find(3).unwrap().clone();
        e.apply(Command::MakeDistort { id: 3, distortion: distort::Distortion::Twister { angle: 120.0 } }).unwrap();
        let d = e.doc.find(3).unwrap().clone();
        assert_eq!(d.geometry.kind_name(), "Twister");
        assert!(d.bbox() != before.bbox() && d.hit(before.bbox().center(), 0.5), "turned about its centre");
        assert_eq!(d.leaves()[0].fill, before.fill);
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
        // A second distortion stacks; clearing takes them off one at a time.
        e.apply(Command::MakeDistort { id: 3, distortion: distort::Distortion::PushPull { amplitude: 50.0 } }).unwrap();
        assert_eq!(e.doc.find(3).unwrap().geometry.kind_name(), "Push and Pull");
        e.apply(Command::ClearEffect { id: 3 }).unwrap();
        assert_eq!(e.doc.find(3).unwrap().geometry.kind_name(), "Twister");
        e.apply(Command::ClearEffect { id: 3 }).unwrap();
        assert_eq!(e.doc.find(3).unwrap(), &before);
    }

    #[test]
    fn live_extrusion() {
        let mut e = Engine::new(sample());
        let before = e.doc.find(1).unwrap().clone();
        e.apply(Command::MakeExtrude { id: 1 }).unwrap();
        let x = e.doc.find(1).unwrap().clone();
        let leaves = x.leaves();
        assert_eq!(Shape { id: 1, ..leaves.last().unwrap().clone() }, before, "the object is drawn in front, unchanged");
        assert!(x.bbox().x1 > before.bbox().x1 && x.bbox().y0 < before.bbox().y0, "depth goes up and right");
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
        e.apply(Command::ClearEffect { id: 1 }).unwrap();
        assert_eq!(e.doc.find(1).unwrap(), &before);
    }

    #[test]
    fn lenses_act_on_what_is_beneath() {
        let mut e = Engine::new(sample());
        // The ellipse (2) becomes an inverting lens over the rectangle (1) beneath it.
        e.apply(Command::SetLens { id: 2, lens: Some(lens::Lens::Invert) }).unwrap();
        let drawn = e.doc.pages[0].drawn();
        let plain = e.doc.pages[0].layers[0].shapes.iter().flat_map(|s| s.leaves()).count();
        assert_eq!(drawn.len(), plain + 2, "the inverted paper, then an inverted copy of the rectangle, clipped to the lens");
        assert_eq!(drawn[1].1.fill, Fill::Solid(Color::Rgb { r: 0.0, g: 0.0, b: 0.0 }), "white paper inverts to black");
        let copy = &drawn[2].1;
        assert_eq!(copy.clip.len(), 1);
        assert!(matches!(copy.fill, Fill::Linear { start: Color::Rgb { r, .. }, .. } if (r - 0.15).abs() < 1e-9));
        assert_eq!(drawn[3].1.fill, Fill::None, "the lens itself shows only its outline");
        // Things above the lens are not affected.
        assert_eq!(drawn.last().unwrap().1.lens, None);
        // Lenses copy only what shows through them: ten lenses side by side off to
        // one side copy nothing of each other (this once doubled per lens).
        for i in 0..10 {
            let mut l = Shape::new(Geometry::Ellipse { rx: 5.0, ry: 5.0 }, Affine::translate((20.0 + i as f64 * 12.0, 290.0)));
            l.lens = Some(lens::Lens::Invert);
            e.apply(Command::AddShape { page: 0, layer: 0, shape: l }).unwrap();
        }
        assert_eq!(e.doc.pages[0].drawn().len(), drawn.len() + 2 * 10, "each lens adds only its black paper");
        // Freeze the inverting lens, then move what was under it: the frozen view stays.
        e.apply(Command::FreezeLens { id: 2, frozen: true }).unwrap();
        e.apply(Command::Transform { id: 1, by: Affine::translate((0.0, 500.0)) }).unwrap();
        let after = e.doc.pages[0].drawn();
        assert!(after.iter().any(|(_, s)| s.clip.len() == 1 && matches!(s.fill, Fill::Linear { .. })), "the frozen copy of the rectangle remains");
        e.apply(Command::FreezeLens { id: 2, frozen: false }).unwrap();
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
    }

    #[test]
    fn artistic_media_on_a_curve() {
        let mut e = Engine::new(Document::new(300.0, 300.0));
        let mut p = BezPath::new();
        p.move_to((10.0, 100.0));
        p.curve_to((80.0, 20.0), (160.0, 180.0), (250.0, 100.0));
        let mut curve = Shape::new(Geometry::Path(p), Affine::IDENTITY);
        curve.stroke = Some(Stroke::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0), 1.0));
        let id = e.apply(Command::AddShape { page: 0, layer: 0, shape: curve }).unwrap()[0];
        let media = media::Media::Preset { width: 12.0, profile: media::Profile::Taper };
        e.apply(Command::MakeMedia { id, media }).unwrap();
        let s = e.doc.find(id).unwrap();
        assert_eq!(s.fill, Fill::Solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), "the outline colour fills the stroke");
        assert_eq!(s.leaves().len(), 1);
        assert!(s.bbox().height() > 50.0 && s.hit(Point::new(130.0, 100.0), 1.0));
        assert_eq!(Document::from_json(&e.doc.to_json()).unwrap(), e.doc);
        e.apply(Command::ClearEffect { id }).unwrap();
        assert!(matches!(e.doc.find(id).unwrap().geometry, Geometry::Path(_)));
    }

    #[test]
    fn a_lens_group_acts_once() {
        let mut e = Engine::new(sample());
        // Two overlapping circles grouped into one inverting lens over the rectangle.
        let mut a = Shape::new(Geometry::Ellipse { rx: 40.0, ry: 40.0 }, Affine::translate((100.0, 90.0)));
        a.fill = Fill::Solid(Color::BLACK);
        let mut b = a.clone();
        b.transform = Affine::translate((140.0, 90.0));
        let ia = e.apply(Command::AddShape { page: 0, layer: 0, shape: a }).unwrap()[0];
        let ib = e.apply(Command::AddShape { page: 0, layer: 0, shape: b }).unwrap()[0];
        let g = e.apply(Command::Group { ids: vec![ia, ib] }).unwrap()[0];
        e.apply(Command::SetLens { id: g, lens: Some(lens::Lens::Invert) }).unwrap();
        let drawn = e.doc.pages[0].drawn();
        let inverted = drawn.iter().filter(|(_, s)| s.clip.len() == 1 && matches!(s.fill, Fill::Linear { .. })).count();
        assert_eq!(inverted, 1, "the rectangle is inverted once, not once per circle");
    }

    #[test]
    fn spot_inks() {
        let mut e = Engine::new(sample());
        let id = e.apply(Command::AddInk { name: "PANTONE 286 C".into(), cmyk: [1.0, 0.75, 0.0, 0.0] }).unwrap()[0] as u32;
        assert!(e.apply(Command::AddInk { name: "pantone 286 c".into(), cmyk: [0.0; 4] }).is_err(), "names are unique");
        assert!(e.apply(Command::AddInk { name: "  ".into(), cmyk: [0.0; 4] }).is_err());
        let half = e.doc.ink(id).unwrap().at(0.5);
        assert_eq!(half.process(), Color::cmyk(0.5, 0.375, 0.0, 0.0));
        assert_eq!(half.to_rgb(), Color::cmyk(0.5, 0.375, 0.0, 0.0).to_rgb());
        e.apply(Command::SetFill { id: 1, fill: Fill::Solid(half) }).unwrap();
        let back = Document::from_json(&e.doc.to_json()).unwrap();
        assert_eq!(back, e.doc);
        // Editing the ink changes its colours everywhere; deleting turns them to process colour.
        e.apply(Command::EditInk { id, name: "Brand Blue".into(), cmyk: [1.0, 0.5, 0.0, 0.0] }).unwrap();
        assert!(matches!(e.doc.find(1).unwrap().fill, Fill::Solid(Color::Spot { m, .. }) if m == 0.5));
        assert_eq!(e.doc.ink(id).unwrap().name, "Brand Blue");
        e.apply(Command::DeleteInk { id }).unwrap();
        assert_eq!(e.doc.find(1).unwrap().fill, Fill::Solid(Color::cmyk(0.5, 0.25, 0.0, 0.0)));
        assert!(e.undo() && e.undo());
        let mut shapes = vec![e.doc.find(1).unwrap().clone()];
        remap_inks(&mut shapes, &[(id, 7)].into_iter().collect());
        assert!(matches!(shapes[0].fill, Fill::Solid(Color::Spot { ink: 7, .. })));
        assert!(e.undo() && e.undo() && e.doc.inks.is_empty());
    }

    #[test]
    fn styled_spans() {
        use text::{Script, TextSpan};
        if text::fonts().len() == 0 {
            return;
        }
        let plain = |t: &str| TextSpan { text: t.into(), ..Default::default() };
        let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
        let spans = vec![
            plain("CO"),
            TextSpan { text: "2".into(), script: Script::Sub, ..Default::default() },
            TextSpan { text: " gas".into(), italic: true, color: Some(red), ..Default::default() },
        ];
        let paths = text::layout(&spans, "Arial", 100.0, 120.0, text::Align::Left);
        let b: Vec<Rect> = paths.iter().map(|p| p.bounding_box()).collect();
        // The subscript is smaller, sits lower, and follows "CO".
        assert!(b[1].height() < b[0].height() * 0.7, "{b:?}");
        assert!(b[1].y1 > b[0].y1 + 5.0 && b[1].x0 > b[0].x1 - 1.0, "{b:?}");
        assert!(b[2].x0 > b[1].x1, "{b:?}");
        // The red span becomes its own leaf.
        let mut s = Shape::new(Geometry::Text { text: "CO2 gas".into(), font: "Arial".into(), size: 100.0, spans, align: text::Align::Left, wrap: None, para: Default::default() }, Affine::IDENTITY);
        s.fill = Fill::Solid(Color::BLACK);
        let leaves = s.leaves();
        assert_eq!(leaves.len(), 2);
        assert_eq!(leaves[1].fill, Fill::Solid(red));
        // A newline in a span starts a new line.
        let two = text::layout(&[plain("A\nB")], "Arial", 100.0, 120.0, text::Align::Left);
        assert!(two[0].bounding_box().height() > 150.0);
        // Alignment: each line placed on the origin by its own width.
        let lines = [plain("Wide line\nab")];
        let centre = text::layout(&lines, "Arial", 100.0, 120.0, text::Align::Center)[0].bounding_box();
        let right = text::layout(&lines, "Arial", 100.0, 120.0, text::Align::Right)[0].bounding_box();
        assert!(centre.x0 < -100.0 && centre.x1 > 100.0 && (centre.x0 + centre.x1).abs() < 20.0, "{centre:?}");
        assert!(right.x1 <= 1.0 && right.x0 < -300.0, "{right:?}");
    }

    #[test]
    fn gradient_line_spans_bbox() {
        let (a, b) = gradient_line(Rect::new(0.0, 0.0, 100.0, 50.0), 0.0);
        assert_eq!((a, b), (Point::new(0.0, 25.0), Point::new(100.0, 25.0)));
        let (a, b) = gradient_line(Rect::new(0.0, 0.0, 100.0, 50.0), 90.0);
        assert!((a - Point::new(50.0, 50.0)).hypot() < 1e-9 && (b - Point::new(50.0, 0.0)).hypot() < 1e-9);
    }
}

/// Per-user folders, the same on every system Curvexa runs on.
pub mod dirs {
    use std::path::PathBuf;

    fn home() -> Option<PathBuf> {
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
    }

    /// Curvexa's settings folder: %APPDATA%\Curvexa, ~/Library/Application Support/Curvexa
    /// or $XDG_CONFIG_HOME/curvexa (~/.config/curvexa).
    pub fn config() -> Option<PathBuf> {
        if cfg!(windows) {
            Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Curvexa"))
        } else if cfg!(target_os = "macos") {
            Some(home()?.join("Library/Application Support/Curvexa"))
        } else {
            let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| Some(home()?.join(".config")))?;
            Some(base.join("curvexa"))
        }
    }

    /// A folder in the user's home ("Desktop", "Documents").
    pub fn user(folder: &str) -> Option<PathBuf> {
        Some(home()?.join(folder))
    }

    /// Whether this is a test run that must touch nothing outside Curvexa: no other programs,
    /// no network, no screen capture, no words for the system's dictionary.
    pub fn fenced() -> bool {
        std::env::var_os("CURVEXA_FENCED").is_some()
    }

    /// Opens a web address in the system's browser.
    pub fn open_url(url: &str) {
        if fenced() {
            return;
        }
        let opener = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(opener).arg(url).spawn();
    }

    /// Shows a folder in the system's file manager.
    pub fn reveal(dir: &std::path::Path) {
        if fenced() {
            return;
        }
        let opener = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(opener).arg(dir).spawn();
    }
}
