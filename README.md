<p align="center">
  <a href="https://curvexa.vercel.app/"><img src="assets/curvexa-banner.png" width="520" alt="Curvexa: vector illustration and page layout"></a>
</p>

# Curvexa

[![DOI](https://zenodo.org/badge/DOI/10.5281/zenodo.24713830.svg)](https://doi.org/10.5281/zenodo.24713830)

Author: [Kishan Tiwari](https://kishangeo.github.io/) ([kishantiwari@iitkgp.ac.in](mailto:kishantiwari@iitkgp.ac.in))

A free, open-source vector illustration and page-layout application written in Rust, for Windows, macOS and Linux. Draw logos, posters, diagrams, packaging and multi-page documents; open the `.cdr` and `.cmx` files you already have; and send print-ready PDFs to press. It runs offline: no account, no ads, no tracking.

**Website:** <https://curvexa.vercel.app/> · **Download:** <https://curvexa.vercel.app/download> · **Licence:** [MIT](LICENSE)

<p align="center"><img src="website/img/screens/01-poster.jpg" width="820" alt="Curvexa with a poster being designed"></p>

## Features

- **Drawing and shaping:** rectangles, ellipses, polygons, stars, spirals, freehand, Bézier, pen and B-spline curves, smart drawing, a pressure brush and full node editing; weld, trim, intersect, knife, eraser and the Shape Builder.
- **Live effects:** blend, contour, envelope, distort, extrude, lens, transparency, drop shadow, PowerClip and artistic media, all editable afterwards.
- **Fills and colour:** fountain, pattern, texture and mesh fills edited on the canvas; CMYK, RGB and spot colours, colour proofing and separations preview.
- **Text:** artistic and paragraph text, columns, text on a path, drop caps, tabs, OpenType features, spell check and a thesaurus.
- **Bitmaps:** tracing into vectors, colour adjustments with live previews, more than 30 effects.
- **Microscope pictures:** the true scale is read from Zeiss, FEI/Thermo, JEOL, ImageJ and OME files; scale bars are made to it, and the print check warns when a picture was resized without its bar.
- **Print:** PDF and PDF/X-4 with bleed, crop marks, overprint, trapping and imposition; real, searchable text with subset embedded fonts; live preflight.
- **Files:** opens CDR (.cdr), CMX, SVG, PDF (all or some pages, words as text or curves), AI, EPS, DXF, Visio, Photoshop, EMF/WMF, CGM and common images; exports CDR, CMX, PDF, SVG, EPS, EMF, DXF, PNG, JPEG, TIFF, HPGL and G-code.
- **Copy and paste with other programs:** on Windows, copied objects go to Word, PowerPoint and Inkscape as drawings; drawings, pictures, files and text (with bold, italics, sub- and superscripts) come in as objects.
- **Speed:** a command palette (Ctrl+Shift+P), Rhai scripting, macros and plugins, automatic backups and crash recovery.

## Download

| System | Download |
|---|---|
| Windows 10/11 (64-bit) | [Installer (.exe)](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-Windows-x64-setup.exe) · [Microsoft Store](https://apps.microsoft.com/detail/9P5H33Q976ZT) |
| macOS 11+ (Apple silicon) | [.dmg](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-macOS-AppleSilicon.dmg) |
| macOS 11+ (Intel) | [.dmg](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-macOS-Intel.dmg) |
| Linux (x86_64) | [AppImage](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-Linux-x86_64.AppImage) · [.deb](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-Linux-amd64.deb) |

First-start notes for each system (the installers are not yet signed with paid certificates) are on the [download page](https://curvexa.vercel.app/download). All releases: <https://github.com/kishangeo/curvexa/releases>.

## Build from source

With [Rust](https://rustup.rs) installed (on Linux also the GTK 3, xkbcommon and OpenGL development packages):

```
git clone https://github.com/kishangeo/curvexa
cd curvexa
cargo run --release -p curvexa             # the editor
cargo run --release -p curvexa-cli -- help # command-line render and convert
cargo run --release -p curvexa-cli -- press drawing.cvx out.pdf --bleed 3 --marks --overprint-black --pdfx CoatedFOGRA39.icc
```

Drawings are saved as `.cvx` files: a ZIP holding the document as JSON (`document.json`).

## Layout

- `crates/core` — document model, commands, undo, geometry and every live effect; barcodes and QR codes, dimensions, connectors and symmetry (`technical.rs`), CutContour, box dielines and nesting (`cutting.rs`), perspective (`perspective.rs`), 3D revolve and OBJ export (`revolve.rs`)
- `crates/render` — CPU renderer (tiny-skia) for the canvas and PNG export
- `crates/io` — SVG, PDF, PostScript/EPS, DXF, HPGL and Illustrator export; PDF, PostScript/EPS and CDR import, and CDR export (via TraceDraw's reader and writer)
- `crates/trace` — bitmap tracing (outline and centreline) and bitmap tools (colour modes, dithers, adjustments, effects, resampling, masks)
- `crates/script` — Rhai scripting, macros and plugins; optional AI Draw (`ai.rs`, with your own Anthropic API key: Claude writes a script you review before it runs)
- `apps/desktop` — the editor (egui); `apps/cli` — the command-line renderer and converter
- `plugins` — example plugins
- `assets` — the logo and app icons
- `packaging` — installers: icons, the Microsoft Store package (`msix/`) and the Windows installer script (`nsis/`); `packaging/store/demo` holds the drawings the release checks open
- `website` — the project website (static HTML and CSS)
- `third_party/tracedraw` — TraceDraw's CDR reader and writer, with patches for named spot colours (PANTONE and others), pattern and texture fills, and large pictures

Installers for every system are built, installed and launch-checked by `.github/workflows/release.yml` on each `v*` tag.

## Website

`website/` is a static site with no build step, served by Vercel at <https://curvexa.vercel.app/> (`vercel.json` sets the folder, clean URLs and headers). Every push to `main` redeploys it. To look at it locally:

```
python -m http.server 8765 --directory website
```

## Citing

If Curvexa helps your work, please cite it; the citation details are in [CITATION.cff](CITATION.cff) (GitHub's "Cite this repository" button uses them).

## Licence

Curvexa is released under the [MIT licence](LICENSE). The CDR reader in `third_party/tracedraw` keeps its own licence (MIT or Apache 2.0; see the licence files there).
