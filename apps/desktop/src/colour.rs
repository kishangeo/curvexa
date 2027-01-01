//! Colour models (CMY, CMYK, RGB, HSB, HLS, Lab, YIQ, greyscale, registration colour) and the
//! palette library: the built-in palettes, the user's own palette folder and, where CorelDRAW
//! is installed, its palettes (only ever read).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::Color;
use std::path::PathBuf;

/// Named colours.
pub type Colours = Vec<(String, Color)>;

/// Hue (0..1), saturation and brightness of an RGB colour.
pub fn rgb_to_hsb([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d <= 1e-12 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if max <= 0.0 { 0.0 } else { d / max }, max]
}

pub fn hsb_to_rgb([h, s, v]: [f64; 3]) -> [f64; 3] {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let f = |n: f64| {
        let k = (n + h6).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

fn rgb_to_hls(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb;
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((max + min) / 2.0, max - min);
    let s = if d <= 1e-12 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-12) };
    [rgb_to_hsb(rgb)[0], l, s.min(1.0)]
}

fn hls_to_rgb([h, l, s]: [f64; 3]) -> [f64; 3] {
    let chroma = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let v = l + chroma / 2.0;
    hsb_to_rgb([h, if v <= 0.0 { 0.0 } else { chroma / v }, v])
}

/// CIE L*a*b* (D50) of an sRGB colour; the reverse of `curvexa_core::edit::lab_to_rgb`.
fn rgb_to_lab(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    let x = (0.4360747 * r + 0.3850649 * g + 0.1430804 * b) / 0.9642;
    let y = 0.2225045 * r + 0.7168786 * g + 0.0606169 * b;
    let z = (0.0139322 * r + 0.0971045 * g + 0.7141733 * b) / 0.8249;
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { t / (3.0 * (6.0f64 / 29.0).powi(2)) + 4.0 / 29.0 };
    [116.0 * f(y) - 16.0, 500.0 * (f(x) - f(y)), 200.0 * (f(y) - f(z))]
}

const YIQ_I: f64 = 0.5959;
const YIQ_Q: f64 = 0.5227;

fn rgb_to_yiq([r, g, b]: [f64; 3]) -> [f64; 3] {
    [0.299 * r + 0.587 * g + 0.114 * b, 0.5959 * r - 0.2746 * g - 0.3213 * b, 0.2115 * r - 0.5227 * g + 0.3112 * b]
}

fn yiq_to_rgb([y, i, q]: [f64; 3]) -> [f64; 3] {
    [y + 0.956 * i + 0.619 * q, y - 0.272 * i - 0.647 * q, y - 1.106 * i + 1.703 * q].map(|v| v.clamp(0.0, 1.0))
}

/// CMYK shares of a colour (spot colours as their process stand-in).
pub fn cmyk_of(c: Color) -> [f64; 4] {
    match c.process() {
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        other => curvexa_core::cms::inks(other.to_rgb()),
    }
}

/// The colour models of the Edit Fill dialog, as CorelDRAW lists them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    Cmy,
    Cmyk,
    Rgb,
    Hsb,
    Hls,
    Lab,
    Yiq,
    Gray,
    Registration,
}

pub const MODELS: [(Model, &str); 9] = [
    (Model::Cmy, "CMY"),
    (Model::Cmyk, "CMYK"),
    (Model::Rgb, "RGB"),
    (Model::Hsb, "HSB"),
    (Model::Hls, "HLS"),
    (Model::Lab, "Lab"),
    (Model::Yiq, "YIQ"),
    (Model::Gray, "Grayscale"),
    (Model::Registration, "Registration Color"),
];

impl Model {
    pub fn name(self) -> &'static str {
        MODELS.iter().find(|m| m.0 == self).map_or("", |m| m.1)
    }

    /// The model a colour is kept in.
    pub fn of(c: Color) -> Model {
        match c {
            Color::Rgb { .. } => Model::Rgb,
            _ => Model::Cmyk,
        }
    }

    /// Each part's letter and range.
    pub fn parts(self) -> &'static [(&'static str, f64, f64)] {
        match self {
            Model::Cmy => &[("C", 0.0, 255.0), ("M", 0.0, 255.0), ("Y", 0.0, 255.0)],
            Model::Cmyk => &[("C", 0.0, 100.0), ("M", 0.0, 100.0), ("Y", 0.0, 100.0), ("K", 0.0, 100.0)],
            Model::Rgb => &[("R", 0.0, 255.0), ("G", 0.0, 255.0), ("B", 0.0, 255.0)],
            Model::Hsb => &[("H", 0.0, 359.0), ("S", 0.0, 100.0), ("B", 0.0, 100.0)],
            Model::Hls => &[("H", 0.0, 359.0), ("L", 0.0, 100.0), ("S", 0.0, 100.0)],
            Model::Lab => &[("L", 0.0, 100.0), ("a", -128.0, 127.0), ("b", -128.0, 127.0)],
            Model::Yiq => &[("Y", 0.0, 255.0), ("I", 0.0, 255.0), ("Q", 0.0, 255.0)],
            Model::Gray => &[("L", 0.0, 255.0)],
            Model::Registration => &[],
        }
    }

    /// A colour's values in this model, in the ranges of [`Model::parts`].
    pub fn values(self, c: Color) -> Vec<f64> {
        let rgb = c.to_rgb();
        match self {
            Model::Cmy => {
                let own = cmyk_of(c);
                let inks = if own[3] > 0.0 { curvexa_core::cms::inks_over(rgb, 0.0) } else { own };
                inks[..3].iter().map(|v| v * 255.0).collect()
            }
            Model::Cmyk => cmyk_of(c).iter().map(|v| v * 100.0).collect(),
            Model::Rgb => rgb.iter().map(|v| v * 255.0).collect(),
            Model::Hsb => {
                let [h, s, b] = rgb_to_hsb(rgb);
                vec![h * 360.0, s * 100.0, b * 100.0]
            }
            Model::Hls => {
                let [h, l, s] = rgb_to_hls(rgb);
                vec![h * 360.0, l * 100.0, s * 100.0]
            }
            Model::Lab => rgb_to_lab(rgb).to_vec(),
            Model::Yiq => {
                let [y, i, q] = rgb_to_yiq(rgb);
                vec![y * 255.0, (i / YIQ_I + 1.0) * 127.5, (q / YIQ_Q + 1.0) * 127.5]
            }
            Model::Gray => vec![rgb_to_yiq(rgb)[0] * 255.0],
            Model::Registration => vec![],
        }
    }

    /// The colour these values name: CMY, CMYK, grey and registration colours stay inks,
    /// the others are RGB.
    pub fn color(self, v: &[f64]) -> Color {
        let rgb = |[r, g, b]: [f64; 3]| Color::Rgb { r: r.clamp(0.0, 1.0), g: g.clamp(0.0, 1.0), b: b.clamp(0.0, 1.0) };
        match (self, v) {
            (Model::Cmy, [c, m, y]) => Color::cmyk(c / 255.0, m / 255.0, y / 255.0, 0.0),
            (Model::Cmyk, [c, m, y, k]) => Color::cmyk(c / 100.0, m / 100.0, y / 100.0, k / 100.0),
            (Model::Rgb, [r, g, b]) => rgb([r / 255.0, g / 255.0, b / 255.0]),
            (Model::Hsb, [h, s, b]) => rgb(hsb_to_rgb([h / 360.0, s / 100.0, b / 100.0])),
            (Model::Hls, [h, l, s]) => rgb(hls_to_rgb([h / 360.0, l / 100.0, s / 100.0])),
            (Model::Lab, [l, a, b]) => curvexa_core::edit::lab_to_rgb(*l, *a, *b),
            (Model::Yiq, [y, i, q]) => rgb(yiq_to_rgb([y / 255.0, (i / 127.5 - 1.0) * YIQ_I, (q / 127.5 - 1.0) * YIQ_Q])),
            (Model::Gray, [l]) => Color::cmyk(0.0, 0.0, 0.0, curvexa_core::cms::black(l / 255.0)),
            (Model::Registration, _) => Color::cmyk(1.0, 1.0, 1.0, 1.0),
            _ => Color::BLACK,
        }
    }

    /// `c` as this model keeps it.
    pub fn keep(self, c: Color) -> Color {
        self.color(&self.values(c))
    }
}

/// "#RRGGBB" of a colour as shown on screen.
pub fn hex_of(c: Color) -> String {
    let [r, g, b] = c.to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// "#RRGGBB", "RRGGBB" or "#RGB" as a colour.
pub fn parse_hex(s: &str) -> Option<Color> {
    let h = s.trim().trim_start_matches('#');
    let h: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok().map(|v| v as f64 / 255.0);
    Some(Color::Rgb { r: v(0)?, g: v(2)?, b: v(4)? })
}

/// A colour's values as the status bar and the swatch hints show them.
pub fn describe(c: Color, doc: &curvexa_core::Document) -> String {
    let p = |v: f64| (v * 100.0).round();
    match c {
        Color::Rgb { r, g, b } => format!("R:{} G:{} B:{} ({})", (r * 255.0).round(), (g * 255.0).round(), (b * 255.0).round(), hex_of(c)),
        Color::Cmyk { c, m, y, k } => format!("C:{} M:{} Y:{} K:{}", p(c), p(m), p(y), p(k)),
        Color::Spot { ink, tint, .. } => format!("{} {}%", doc.ink(ink).map_or("Spot ink", |i| i.name.as_str()), p(tint)),
    }
}

/// The palettes built into Curvexa.
pub const BUILTIN: [&str; 5] = ["Default CMYK", "Default RGB", "Grayscale", "Web safe (216)", "Named colours (SVG)"];

/// The colour names of SVG and CSS with their hex values.
const SVG_NAMES: &str = "aliceblue f0f8ff antiquewhite faebd7 aqua 00ffff aquamarine 7fffd4 azure f0ffff beige f5f5dc bisque ffe4c4 black 000000 blanchedalmond ffebcd blue 0000ff blueviolet 8a2be2 brown a52a2a burlywood deb887 cadetblue 5f9ea0 chartreuse 7fff00 chocolate d2691e coral ff7f50 cornflowerblue 6495ed cornsilk fff8dc crimson dc143c cyan 00ffff darkblue 00008b darkcyan 008b8b darkgoldenrod b8860b darkgray a9a9a9 darkgreen 006400 darkkhaki bdb76b darkmagenta 8b008b darkolivegreen 556b2f darkorange ff8c00 darkorchid 9932cc darkred 8b0000 darksalmon e9967a darkseagreen 8fbc8f darkslateblue 483d8b darkslategray 2f4f4f darkturquoise 00ced1 darkviolet 9400d3 deeppink ff1493 deepskyblue 00bfff dimgray 696969 dodgerblue 1e90ff firebrick b22222 floralwhite fffaf0 forestgreen 228b22 fuchsia ff00ff gainsboro dcdcdc ghostwhite f8f8ff gold ffd700 goldenrod daa520 gray 808080 green 008000 greenyellow adff2f honeydew f0fff0 hotpink ff69b4 indianred cd5c5c indigo 4b0082 ivory fffff0 khaki f0e68c lavender e6e6fa lavenderblush fff0f5 lawngreen 7cfc00 lemonchiffon fffacd lightblue add8e6 lightcoral f08080 lightcyan e0ffff lightgoldenrodyellow fafad2 lightgray d3d3d3 lightgreen 90ee90 lightpink ffb6c1 lightsalmon ffa07a lightseagreen 20b2aa lightskyblue 87cefa lightslategray 778899 lightsteelblue b0c4de lightyellow ffffe0 lime 00ff00 limegreen 32cd32 linen faf0e6 magenta ff00ff maroon 800000 mediumaquamarine 66cdaa mediumblue 0000cd mediumorchid ba55d3 mediumpurple 9370db mediumseagreen 3cb371 mediumslateblue 7b68ee mediumspringgreen 00fa9a mediumturquoise 48d1cc mediumvioletred c71585 midnightblue 191970 mintcream f5fffa mistyrose ffe4e1 moccasin ffe4b5 navajowhite ffdead navy 000080 oldlace fdf5e6 olive 808000 olivedrab 6b8e23 orange ffa500 orangered ff4500 orchid da70d6 palegoldenrod eee8aa palegreen 98fb98 paleturquoise afeeee palevioletred db7093 papayawhip ffefd5 peachpuff ffdab9 peru cd853f pink ffc0cb plum dda0dd powderblue b0e0e6 purple 800080 red ff0000 rosybrown bc8f8f royalblue 4169e1 saddlebrown 8b4513 salmon fa8072 sandybrown f4a460 seagreen 2e8b57 seashell fff5ee sienna a0522d silver c0c0c0 skyblue 87ceeb slateblue 6a5acd slategray 708090 snow fffafa springgreen 00ff7f steelblue 4682b4 tan d2b48c teal 008080 thistle d8bfd8 tomato ff6347 turquoise 40e0d0 violet ee82ee wheat f5deb3 white ffffff whitesmoke f5f5f5 yellow ffff00 yellowgreen 9acd32";

/// One of the [`BUILTIN`] palettes.
pub fn builtin(name: &str) -> Option<Colours> {
    let rgb = |[r, g, b]: [f64; 3]| Color::Rgb { r, g, b };
    let grey = |k: usize, steps: usize| {
        let name = if k == steps { "Black".to_string() } else if k == 0 { "White".into() } else { format!("{}% Black", k * 100 / steps) };
        (name, Color::cmyk(0.0, 0.0, 0.0, k as f64 / steps as f64))
    };
    Some(match name {
        "Default CMYK" => {
            // Black to white, the pure hues, then their tints and their shades.
            const HUES: [(&str, [f64; 3]); 16] = [
                ("Cyan", [1.0, 0.0, 0.0]),
                ("Magenta", [0.0, 1.0, 0.0]),
                ("Yellow", [0.0, 0.0, 1.0]),
                ("Red", [0.0, 1.0, 1.0]),
                ("Green", [1.0, 0.0, 1.0]),
                ("Blue", [1.0, 1.0, 0.0]),
                ("Orange", [0.0, 0.6, 1.0]),
                ("Gold", [0.0, 0.2, 1.0]),
                ("Chartreuse", [0.4, 0.0, 1.0]),
                ("Lime Green", [0.6, 0.0, 1.0]),
                ("Turquoise", [1.0, 0.0, 0.4]),
                ("Sky Blue", [1.0, 0.2, 0.0]),
                ("Azure", [1.0, 0.6, 0.0]),
                ("Violet", [0.6, 1.0, 0.0]),
                ("Purple", [0.2, 1.0, 0.0]),
                ("Crimson", [0.0, 1.0, 0.6]),
            ];
            let mut v: Colours = (0..=10).rev().map(|k| grey(k, 10)).collect();
            v.extend(HUES.iter().map(|(n, [c, m, y])| (n.to_string(), Color::cmyk(*c, *m, *y, 0.0))));
            for t in [0.8, 0.6, 0.4, 0.2] {
                v.extend(HUES.iter().map(|(n, [c, m, y])| (format!("{n} {}%", t * 100.0), Color::cmyk(c * t, m * t, y * t, 0.0))));
            }
            for k in [0.2, 0.4, 0.6] {
                v.extend(HUES.iter().map(|(n, [c, m, y])| (format!("{n} with {}% Black", k * 100.0), Color::cmyk(*c, *m, *y, k))));
            }
            v
        }
        "Default RGB" => {
            const HUES: [&str; 12] = ["Red", "Orange", "Yellow", "Chartreuse", "Green", "Spring Green", "Cyan", "Azure", "Blue", "Violet", "Magenta", "Rose"];
            let mut v: Colours = (0..=10).map(|i| (if i == 0 { "Black".to_string() } else if i == 10 { "White".into() } else { format!("{}% White", i * 10) }, rgb([i as f64 / 10.0; 3]))).collect();
            let hue = |i: usize, s: f64, b: f64| rgb(hsb_to_rgb([i as f64 / 12.0, s, b]));
            v.extend(HUES.iter().enumerate().map(|(i, n)| (n.to_string(), hue(i, 1.0, 1.0))));
            for s in [0.75, 0.5, 0.25] {
                v.extend(HUES.iter().enumerate().map(|(i, n)| (format!("{n} {}%", s * 100.0), hue(i, s, 1.0))));
            }
            for b in [0.75, 0.5, 0.25] {
                v.extend(HUES.iter().enumerate().map(|(i, n)| (format!("Dark {n} {}%", b * 100.0), hue(i, 1.0, b))));
            }
            v
        }
        "Grayscale" => (0..=100).rev().map(|k| grey(k, 100)).collect(),
        "Web safe (216)" => {
            let mut v = vec![];
            for r in 0..6 {
                for g in 0..6 {
                    for b in 0..6 {
                        let c = rgb([r as f64 / 5.0, g as f64 / 5.0, b as f64 / 5.0]);
                        v.push((hex_of(c), c));
                    }
                }
            }
            v
        }
        "Named colours (SVG)" => {
            let words: Vec<&str> = SVG_NAMES.split_whitespace().collect();
            words.chunks(2).filter_map(|w| Some((w[0].to_string(), parse_hex(w.get(1)?)?))).collect()
        }
        _ => return None,
    })
}

/// The folder palettes saved from Curvexa go to.
pub fn user_palettes() -> Option<PathBuf> {
    Some(curvexa_core::dirs::config()?.join("palettes"))
}

/// Palette files on this computer, each under a group name: Curvexa's own palette folder and,
/// where CorelDRAW is installed, its palette library.
pub fn palette_files() -> Vec<(String, PathBuf)> {
    fn walk(dir: &std::path::Path, group: &str, out: &mut Vec<(String, PathBuf)>, depth: usize) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() && depth < 4 {
                walk(&p, &format!("{group} / {}", p.file_name().unwrap_or_default().to_string_lossy()), out, depth + 1);
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml") || e.eq_ignore_ascii_case("gpl")) {
                out.push((group.to_string(), p));
            }
        }
    }
    let mut out = vec![];
    if let Some(mine) = user_palettes() {
        walk(&mine, "My palettes", &mut out, 0);
    }
    // CorelDRAW's library is listed once and kept: it does not change while Curvexa runs.
    static COREL: std::sync::LazyLock<Vec<(String, PathBuf)>> = std::sync::LazyLock::new(|| {
        let mut v = vec![];
        for root in ["C:/Program Files/Corel", "C:/Program Files (x86)/Corel"] {
            for suite in std::fs::read_dir(root).into_iter().flatten().flatten() {
                walk(&suite.path().join("Color").join("Palettes"), "Installed", &mut v, 0);
            }
        }
        v
    });
    out.extend(COREL.iter().cloned());
    out
}

/// A palette by name ([`BUILTIN`]) or file path.
pub fn load_palette(name: &str) -> Result<(String, Colours), String> {
    if let Some(cols) = builtin(name) {
        return Ok((name.to_string(), cols));
    }
    let p = std::path::Path::new(name);
    let bytes = std::fs::read(p).map_err(|e| format!("{name}: {e}"))?;
    let mut cols = curvexa_core::edit::read_palette(&String::from_utf8_lossy(&bytes))?;
    // CorelDRAW's own palettes carry no names in the file: the values name them.
    for (n, c) in &mut cols {
        if n.is_empty() {
            *n = curvexa_core::edit::colour_name(*c);
        }
    }
    Ok((p.file_stem().map_or("Palette".into(), |n| n.to_string_lossy().into_owned()), cols))
}

/// The default palette of the strip.
pub fn default_palette() -> &'static Colours {
    static P: std::sync::LazyLock<Colours> = std::sync::LazyLock::new(|| builtin("Default CMYK").unwrap_or_default());
    &P
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_round_trips_and_palettes_are_full() {
        let samples = [Color::Rgb { r: 0.8, g: 0.3, b: 0.1 }, Color::Rgb { r: 0.1, g: 0.6, b: 0.9 }, Color::Rgb { r: 0.5, g: 0.5, b: 0.5 }, Color::cmyk(0.2, 0.4, 0.6, 0.1)];
        for (m, name) in MODELS {
            if matches!(m, Model::Gray | Model::Registration) {
                continue;
            }
            for c in samples {
                let back = m.color(&m.values(c)).to_rgb();
                let want = c.to_rgb();
                // A press cannot reach every colour; inks come near.
                let most = if matches!(m, Model::Cmy | Model::Cmyk) { 0.08 } else { 0.01 };
                assert!((0..3).all(|i| (back[i] - want[i]).abs() < most), "{name}: {want:?} came back {back:?}");
                for (v, (_, lo, hi)) in m.values(c).iter().zip(m.parts()) {
                    assert!(*v >= lo - 0.5 && *v <= hi + 1.5, "{name}: {v} outside {lo}..{hi}");
                }
            }
        }
        // Pure yellow, as in CorelDRAW's Edit Fill dialog.
        assert_eq!(hex_of(Color::Rgb { r: 1.0, g: 1.0, b: 0.0 }), "#FFFF00");
        assert_eq!(parse_hex("#ff0").map(hex_of).as_deref(), Some("#FFFF00"));
        assert_eq!(Model::Hsb.values(Color::Rgb { r: 1.0, g: 1.0, b: 0.0 }).iter().map(|v| v.round()).collect::<Vec<_>>(), [60.0, 100.0, 100.0]);
        assert_eq!(Model::Registration.color(&[]), Color::cmyk(1.0, 1.0, 1.0, 1.0));
        let sizes: Vec<usize> = BUILTIN.iter().map(|n| builtin(n).unwrap().len()).collect();
        assert_eq!(sizes, [139, 95, 101, 216, 140]);
    }
}
