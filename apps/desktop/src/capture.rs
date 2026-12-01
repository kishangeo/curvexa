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
    Err("screen capture is only built for Windows so far".into())
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn captures_the_desktop() {
        let png = super::screen().unwrap();
        let pm = tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert!(pm.width() >= 640 && pm.height() >= 480);
    }
}
