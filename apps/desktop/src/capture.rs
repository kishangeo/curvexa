//! Screen capture (Tools > Capture Screen): the whole desktop, all monitors, as a PNG.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

#[cfg(windows)]
pub fn screen() -> Result<Vec<u8>, String> {
    use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        if w <= 0 || h <= 0 {
            return Err("no screen".into());
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let copied = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let rows = GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        copied.map_err(|e| e.to_string())?;
        if rows == 0 {
            return Err("could not read the screen".into());
        }
        // BGRA to RGBA, opaque.
        for p in px.chunks_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        let pm = tiny_skia::Pixmap::from_vec(px, tiny_skia::IntSize::from_wh(w as u32, h as u32).ok_or("bad size")?).ok_or("bad size")?;
        pm.encode_png().map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
pub fn screen() -> Result<Vec<u8>, String> {
    // The system's own screenshot program; on Linux the first of the usual ones that works.
    let file = std::env::temp_dir().join(format!("curvexa-screen-{}.png", std::process::id()));
    let tools: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("screencapture", &["-x", "-t", "png"])]
    } else {
        &[("gnome-screenshot", &["-f"]), ("spectacle", &["-b", "-n", "-f", "-o"]), ("grim", &[]), ("scrot", &["-o"]), ("import", &["-window", "root"])]
    };
    for (tool, args) in tools {
        let done = std::process::Command::new(tool).args(*args).arg(&file).output().is_ok_and(|o| o.status.success());
        let png = std::fs::read(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        if done && !png.is_empty() {
            return Ok(png);
        }
    }
    Err(if cfg!(target_os = "macos") { "allow Curvexa under System Settings > Privacy & Security > Screen Recording" } else { "install gnome-screenshot, spectacle, grim or scrot" }.into())
}

/// Where the mouse is on the screen, in pixels.
#[cfg(windows)]
pub fn cursor() -> Option<(i32, i32)> {
    let mut p = windows::Win32::Foundation::POINT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p).ok()? };
    Some((p.x, p.y))
}

/// The colour of the screen pixel under the mouse, wherever it is (Edit Fill's eyedropper).
#[cfg(windows)]
pub fn pixel_under_cursor() -> Option<[u8; 3]> {
    use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
    let (x, y) = cursor()?;
    unsafe {
        let dc = GetDC(None);
        let c = GetPixel(dc, x, y).0;
        ReleaseDC(None, dc);
        (c != 0xFFFF_FFFF).then_some([c as u8, (c >> 8) as u8, (c >> 16) as u8])
    }
}

#[cfg(not(windows))]
pub fn pixel_under_cursor() -> Option<[u8; 3]> {
    None
}

/// The default printer's paper and printable area, in points: paper width and height, the
/// printable part's left and top offsets, its width and height. None without a printer.
#[cfg(windows)]
pub fn printable() -> Option<[f64; 6]> {
    use windows::Win32::Graphics::Gdi::{CreateDCW, DeleteDC, GetDeviceCaps, HORZRES, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, VERTRES};
    use windows::Win32::Graphics::Printing::GetDefaultPrinterW;
    use windows::core::{PCWSTR, PWSTR, w};
    unsafe {
        let mut name = [0u16; 512];
        let mut len = name.len() as u32;
        if !GetDefaultPrinterW(Some(PWSTR(name.as_mut_ptr())), &mut len).as_bool() {
            return None;
        }
        let dc = CreateDCW(w!("WINSPOOL"), PCWSTR(name.as_ptr()), PCWSTR::null(), None);
        if dc.is_invalid() {
            return None;
        }
        let cap = |i| GetDeviceCaps(Some(dc), i) as f64;
        let (kx, ky) = (72.0 / cap(LOGPIXELSX).max(1.0), 72.0 / cap(LOGPIXELSY).max(1.0));
        let out = [cap(PHYSICALWIDTH) * kx, cap(PHYSICALHEIGHT) * ky, cap(PHYSICALOFFSETX) * kx, cap(PHYSICALOFFSETY) * ky, cap(HORZRES) * kx, cap(VERTRES) * ky];
        let _ = DeleteDC(dc);
        (out[0] > 0.0 && out[1] > 0.0).then_some(out)
    }
}

#[cfg(not(windows))]
pub fn printable() -> Option<[f64; 6]> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn printer_and_pixel_queries_answer() {
        // With a default printer: the printable part lies inside the paper.
        let p = super::printable();
        eprintln!("printable area: {p:?}");
        assert!(p.is_none_or(|p| p[2] + p[4] <= p[0] + 1.0 && p[3] + p[5] <= p[1] + 1.0), "{p:?}");
        let _ = super::pixel_under_cursor();
    }

    #[test]
    fn captures_the_desktop() {
        let png = super::screen().unwrap();
        let pm = tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert!(pm.width() >= 640 && pm.height() >= 480);
    }
}
