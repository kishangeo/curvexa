<p align="center"><img src="assets/curvexa-256.png" width="128" alt="Curvexa logo"></p>

# Curvexa

An open-source vector illustration and layout editor written in Rust, aiming at feature parity with CorelDRAW: Bézier drawing and node editing, CMYK and spot colours, live effects (blend, contour, envelope, distort, extrude, lens, drop shadow, PowerClip, artistic media), fountain, pattern, texture and mesh fills, artistic and paragraph text, CorelDRAW (.cdr) import, and SVG, PDF and PNG export.

Author: Kishan Tiwari (kishantiwari@iitkgp.ac.in). Licence: MIT.

## Download

Website: in `website/` (plain HTML and CSS), deployed with Vercel; see "Website" below.

| System | Download |
|---|---|
| Windows 10/11 (64-bit) | [Installer](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-Windows-x64-setup.exe) |
| macOS 11+ (Apple silicon) | [.dmg](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-macOS-AppleSilicon.dmg) |
| macOS 11+ (Intel) | [.dmg](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-macOS-Intel.dmg) |
| Linux (x86_64) | [AppImage](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-Linux-x86_64.AppImage) · [.deb](https://github.com/kishangeo/curvexa/releases/latest/download/Curvexa-Linux-amd64.deb) |

Installers are built by `.github/workflows/release.yml` on every `v*` tag; the website is in `website/`.

## Build and run

```
cargo run --release -p curvexa            # the editor
cargo run --release -p curvexa-cli -- help # command-line render/convert
cargo run --release -p curvexa-cli -- press drawing.cvx out.pdf --bleed 3 --marks --overprint-black --pdfx CoatedFOGRA39.icc
```

Drawings are saved as `.cvx` files: a ZIP holding the document as JSON (`document.json`); plain-JSON `.cvx` files from earlier versions still open. 

## Layout

- `crates/core` — document model, commands, undo, geometry and every live effect; barcodes and QR codes, dimensions/connectors/symmetry (`technical.rs`), CutContour, box dielines and nesting (`cutting.rs`), perspective (`perspective.rs`), 3D revolve and OBJ export (`revolve.rs`)
- `crates/render` — CPU renderer (tiny-skia) for the canvas and PNG export
- `crates/io` — SVG, PDF, PostScript/EPS, DXF (read/write, R12 to 2018), HPGL/PLT and Illustrator (PDF-compatible) export; CorelDRAW import and export (versions 13 and later, via TraceDraw's reader and writer)
- `crates/trace` — bitmap tracing (outline via vtracer, centreline by thinning) and bitmap tools (colour modes, dithers, adjustments, effects, resample, mask, crop)
- `crates/script` — AI Draw (`ai.rs`: optional, your own Anthropic API key; Claude writes a script you review before it runs), scripting (Rhai), macro recording and plugins; `plugins/` holds example plugins (Tools > Plugins lists `plugins` folders and `%APPDATA%\Curvexa\plugins`)
- `apps/desktop` — the editor (egui)
- `apps/cli` — command-line renderer and converter
- `assets` — the Curvexa logo and app icons
- `packaging` — installers: icons, the Microsoft Store package (`msix/`), the Windows installer script (`nsis/`); `packaging/store/demo` holds the drawings the release checks open
- `website` — the project website
- `third_party/tracedraw` — TraceDraw's CorelDRAW reader (MIT OR Apache-2.0), with a patch so named spot colours (PANTONE etc.) in CorelDRAW 2018-era files import as spot inks

## Website

`website/` is a static site (no build step). `vercel.json` at the top of the repository tells Vercel to serve it as is:

1. In Vercel, **Add New > Project** and import `kishangeo/curvexa` from GitHub.
2. Leave the settings as they are (Framework Preset "Other"; `vercel.json` sets the output folder to `website`) and press **Deploy**.
3. Every push to `main` then redeploys the site; pull requests get preview addresses.

Or from a terminal: `npx vercel` (first time, to link the project) and `npx vercel --prod`.
To look at it locally: `python -m http.server 8765 --directory website`.
