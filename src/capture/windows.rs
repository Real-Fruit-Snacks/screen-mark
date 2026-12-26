use std::ffi::c_void;

use super::{CaptureError, CapturedScreen, RegionGrabber, ScreenCapture};
use crate::display::Rect;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject,
    GdiFlush, GetDIBits, GetDeviceCaps, MonitorFromRect, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, LOGPIXELSX,
    MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

pub struct WindowsCapturer;

impl WindowsCapturer {
    pub fn new() -> Self {
        Self
    }
}

impl ScreenCapture for WindowsCapturer {
    fn capture_all_screens(&self) -> Result<Vec<CapturedScreen>, CaptureError> {
        capture_virtual_desktop().map(|screen| vec![screen])
    }

    fn region(&self, rect: Rect) -> Result<Box<dyn RegionGrabber>, CaptureError> {
        let desktop = virtual_desktop().ok_or(CaptureError::NoDisplay)?;
        let rect = desktop.intersect(&rect).ok_or(CaptureError::OffDesktop)?;
        Ok(Box::new(WindowsRegion::new(rect)?))
    }
}

fn capture_virtual_desktop() -> Result<CapturedScreen, CaptureError> {
    let desktop = virtual_desktop().ok_or(CaptureError::NoDisplay)?;
    let (x, y) = (desktop.x, desktop.y);
    let (width, height) = (desktop.w as i32, desktop.h as i32);

    // SAFETY: no window means the whole screen. Released on every path below.
    let hdc_screen = unsafe { GetDC(None) };
    if hdc_screen.is_invalid() {
        return Err(CaptureError::PlatformError(
            "Failed to get screen DC".to_string(),
        ));
    }

    // SAFETY: `hdc_screen` was just checked. Deleted on every path below.
    let hdc_mem = unsafe { CreateCompatibleDC(Some(hdc_screen)) };
    if hdc_mem.is_invalid() {
        // SAFETY: got from `GetDC(None)` above, and not used again.
        unsafe { ReleaseDC(None, hdc_screen) };
        return Err(CaptureError::PlatformError(
            "Failed to create compatible DC".to_string(),
        ));
    }

    // SAFETY: `hdc_screen` is live, and the size is above zero.
    let hbm = unsafe { CreateCompatibleBitmap(hdc_screen, width, height) };
    if hbm.is_invalid() {
        // SAFETY: both were made above, and neither is used again.
        unsafe {
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(None, hdc_screen);
        }
        return Err(CaptureError::PlatformError(
            "Failed to create bitmap".to_string(),
        ));
    }

    // SAFETY: both are live, and `old_bm` goes back in before `hbm` is deleted.
    let old_bm = unsafe { SelectObject(hdc_mem, hbm.into()) };

    // SAFETY: both contexts are live, and `hbm`, in `hdc_mem`, is `width` by `height`.
    let blt_result = unsafe {
        BitBlt(
            hdc_mem,
            0,
            0,
            width,
            height,
            Some(hdc_screen),
            x,
            y,
            SRCCOPY,
        )
    };
    if blt_result.is_err() {
        // SAFETY: each was made above, is let go once, and is not used again.
        unsafe {
            SelectObject(hdc_mem, old_bm);
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(None, hdc_screen);
        }
        return Err(CaptureError::PlatformError("BitBlt failed".to_string()));
    }

    // Extract pixel data via GetDIBits
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [Default::default()],
    };

    let buf_size = (width as usize) * (height as usize) * 4;
    let mut bgra_pixels: Vec<u8> = vec![0u8; buf_size];

    // SAFETY: `bgra_pixels` holds the `height` rows of `width` 32-bit pixels that `bmi` asks for,
    // and both live until the call returns.
    let lines = unsafe {
        GetDIBits(
            hdc_mem,
            hbm,
            0,
            height as u32,
            Some(bgra_pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };

    // Query system DPI before releasing the screen DC (96 = 100% scaling)
    // SAFETY: `hdc_screen` is still live.
    let dpi = unsafe { GetDeviceCaps(Some(hdc_screen), LOGPIXELSX) };
    let scale_factor = if dpi > 0 { dpi as f64 / 96.0 } else { 1.0 };

    // Clean up GDI resources
    // SAFETY: each was made above, is let go once, and is not used again.
    unsafe {
        SelectObject(hdc_mem, old_bm);
        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(None, hdc_screen);
    }

    if lines == 0 {
        return Err(CaptureError::PlatformError(
            "GetDIBits returned 0 lines".to_string(),
        ));
    }

    // Convert BGRA -> RGBA. GetDIBits leaves the fourth byte undefined for
    // BI_RGB captures, so force it opaque — downstream code (tiny-skia
    // premultiplied pixmaps, PNG export, clipboard) relies on alpha == 255.
    for chunk in bgra_pixels.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2); // swap B and R
        chunk[3] = 255;
    }

    Ok(CapturedScreen {
        pixels: bgra_pixels,
        width: width as u32,
        height: height as u32,
        x_offset: x,
        y_offset: y,
        scale_factor,
    })
}

/// The virtual desktop, every monitor included.
fn virtual_desktop() -> Option<Rect> {
    // SAFETY: takes and returns plain numbers.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    (w > 0 && h > 0).then(|| Rect::new(x, y, w as u32, h as u32))
}

/// One rectangle of the screen, grabbed again and again into a DIB section
/// made once, so a grab is one `BitBlt` and a copy.
struct WindowsRegion {
    rect: Rect,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    /// The DIB section's pixels: top-down BGRX, `rect.w * rect.h * 4` bytes,
    /// alive as long as `bitmap`.
    bits: *const u8,
    shot: CapturedScreen,
}

impl WindowsRegion {
    fn new(rect: Rect) -> Result<Self, CaptureError> {
        let (w, h) = (rect.w as i32, rect.h as i32);
        // SAFETY: no window means the whole screen. Released on every path below.
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return Err(CaptureError::PlatformError(
                "Failed to get screen DC".to_string(),
            ));
        }
        // SAFETY: `screen` was just checked. Deleted below on failure, and in `drop`.
        let dc = unsafe { CreateCompatibleDC(Some(screen)) };
        if dc.is_invalid() {
            // SAFETY: got from `GetDC(None)` above, and not used again.
            unsafe { ReleaseDC(None, screen) };
            return Err(CaptureError::PlatformError(
                "Failed to create compatible DC".to_string(),
            ));
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default()],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: `screen` is live, and `bmi` and `bits` live until the call returns.
        let bitmap =
            unsafe { CreateDIBSection(Some(screen), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) };
        // SAFETY: got from `GetDC(None)` above, and not used again.
        unsafe { ReleaseDC(None, screen) };
        let bitmap = match bitmap {
            Ok(b) if !bits.is_null() => b,
            other => {
                // SAFETY: both were made above, and neither is used again.
                unsafe {
                    if let Ok(b) = other {
                        let _ = DeleteObject(b.into());
                    }
                    let _ = DeleteDC(dc);
                }
                return Err(CaptureError::PlatformError(format!(
                    "Failed to create a {w}x{h} bitmap"
                )));
            }
        };
        // SAFETY: both are live. `drop` puts `old` back before it deletes `bitmap`.
        let old = unsafe { SelectObject(dc, bitmap.into()) };
        Ok(Self {
            rect,
            dc,
            bitmap,
            old,
            bits: bits as *const u8,
            shot: CapturedScreen {
                pixels: vec![0; rect.w as usize * rect.h as usize * 4],
                width: rect.w,
                height: rect.h,
                x_offset: rect.x,
                y_offset: rect.y,
                scale_factor: monitor_scale(rect),
            },
        })
    }
}

impl RegionGrabber for WindowsRegion {
    fn rect(&self) -> Rect {
        self.rect
    }

    fn grab(&mut self) -> Result<&CapturedScreen, CaptureError> {
        let r = self.rect;
        // SAFETY: no window means the whole screen. Released on every path below.
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return Err(CaptureError::PlatformError(
                "Failed to get screen DC".to_string(),
            ));
        }
        // SAFETY: `screen` was just checked. `dc` lives until `drop`, and holds a bitmap of this size.
        let blt = unsafe {
            BitBlt(
                self.dc,
                0,
                0,
                r.w as i32,
                r.h as i32,
                Some(screen),
                r.x,
                r.y,
                SRCCOPY,
            )
        };
        // SAFETY: got from `GetDC(None)` above, and not used again. The flush takes nothing.
        unsafe {
            ReleaseDC(None, screen);
            // Finish GDI's batched drawing before reading the bits.
            let _ = GdiFlush();
        }
        blt.map_err(|e| CaptureError::PlatformError(format!("BitBlt failed: {e}")))?;

        // SAFETY: `bits` points at the DIB section's `w * h * 4` bytes, which
        // live until `drop` deletes the bitmap, and nothing else writes them
        // now that GDI is flushed.
        let src = unsafe { std::slice::from_raw_parts(self.bits, self.shot.pixels.len()) };
        // BGRX -> RGBA. The fourth byte is undefined for a BI_RGB bitmap:
        // force it opaque, as capture_virtual_desktop does.
        for (d, s) in self
            .shot
            .pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0)
        {
            *d = [s[2], s[1], s[0], 255];
        }
        Ok(&self.shot)
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        // The process is per-monitor DPI aware: the position is in the same
        // physical pixels the grab is.
        let mut p = POINT::default();
        // SAFETY: `p` lives until the call returns.
        unsafe { GetCursorPos(&mut p) }.ok()?;
        Some((p.x, p.y))
    }
}

impl Drop for WindowsRegion {
    fn drop(&mut self) {
        // SAFETY: made in `new` for this value alone, and `grab` can no longer be called.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The scale of the monitor showing most of `r` (1.0 at 96 dpi).
fn monitor_scale(r: Rect) -> f64 {
    let rc = RECT {
        left: r.x,
        top: r.y,
        right: r.x.saturating_add(r.w as i32),
        bottom: r.y.saturating_add(r.h as i32),
    };
    // SAFETY: `rc` lives until the call returns.
    let monitor = unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) };
    let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
    // SAFETY: the monitor was just looked up. If it is gone by now, the call fails.
    match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } {
        Ok(()) if dpi_x > 0 => dpi_x as f64 / 96.0,
        _ => 1.0,
    }
}
