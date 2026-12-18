// X11 screen capture (Linux only).
//
// Captures the root window of the default screen via GetImage, which covers
// the whole virtual desktop (all monitors) just like the Windows backend.
// Under a pure Wayland session this only works through XWayland and will
// usually return the compositor's X11 clients only — native Wayland capture
// (xdg-desktop-portal screencopy) is a separate future backend.

use super::{CaptureError, CapturedScreen, RegionGrabber, ScreenCapture};
use crate::display::Rect;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt, Format, ImageFormat, ImageOrder, Window};
use x11rb::rust_connection::RustConnection;

pub struct X11Capturer;

impl X11Capturer {
    pub fn new() -> Result<Self, CaptureError> {
        Ok(Self)
    }
}

impl ScreenCapture for X11Capturer {
    fn capture_all_screens(&self) -> Result<Vec<CapturedScreen>, CaptureError> {
        capture_root().map(|screen| vec![screen])
    }

    fn region(&self, rect: Rect) -> Result<Box<dyn RegionGrabber>, CaptureError> {
        Ok(Box::new(X11Region::new(rect)?))
    }
}

fn connect() -> Result<(RustConnection, usize), CaptureError> {
    x11rb::connect(None).map_err(|e| {
        CaptureError::PlatformError(format!(
            "Failed to connect to X11 display: {e} \
             (Wayland-native capture is not supported yet — a DISPLAY/XWayland session is required)"
        ))
    })
}

fn capture_root() -> Result<CapturedScreen, CaptureError> {
    let (conn, screen_num) = connect()?;

    let setup = conn.setup();
    let screen = &setup.roots[screen_num];
    let width = screen.width_in_pixels;
    let height = screen.height_in_pixels;
    if width == 0 || height == 0 {
        return Err(CaptureError::NoDisplay);
    }

    let reply = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            screen.root,
            0,
            0,
            width,
            height,
            !0u32,
        )
        .map_err(|e| CaptureError::PlatformError(format!("GetImage request failed: {e}")))?
        .reply()
        .map_err(|e| CaptureError::PlatformError(format!("GetImage failed: {e}")))?;

    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    to_rgba(
        &reply.data,
        reply.depth,
        &setup.pixmap_formats,
        setup.image_byte_order,
        width as usize,
        height as usize,
        &mut pixels,
    )?;

    Ok(CapturedScreen {
        pixels,
        width: width as u32,
        height: height as u32,
        x_offset: 0,
        y_offset: 0,
        scale_factor: 1.0,
    })
}

/// A ZPixmap GetImage reply, `w` x `h`, into opaque RGBA8 in `out`.
fn to_rgba(
    data: &[u8],
    depth: u8,
    formats: &[Format],
    order: ImageOrder,
    w: usize,
    h: usize,
    out: &mut [u8],
) -> Result<(), CaptureError> {
    let bits_per_pixel = formats
        .iter()
        .find(|f| f.depth == depth)
        .map(|f| f.bits_per_pixel)
        .ok_or_else(|| {
            CaptureError::PlatformError(format!("No pixmap format for depth {depth}"))
        })?;

    if bits_per_pixel != 32 {
        return Err(CaptureError::PlatformError(format!(
            "Unsupported X11 pixel format: depth {depth} at {bits_per_pixel} bpp (expected 32 bpp)"
        )));
    }

    // Rows are padded to the server's scanline pad. At 32 bpp the stride is
    // normally exactly w*4, but derive it from the buffer to be safe.
    let stride = data.len().checked_div(h).unwrap_or(0);
    if stride < w * 4 || out.len() != w * h * 4 {
        return Err(CaptureError::PlatformError(
            "GetImage returned an undersized buffer".to_string(),
        ));
    }

    let lsb_first = order == ImageOrder::LSB_FIRST;
    for y in 0..h {
        let src_row = &data[y * stride..y * stride + w * 4];
        let dst_row = &mut out[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let s = &src_row[x * 4..x * 4 + 4];
            let d = &mut dst_row[x * 4..x * 4 + 4];
            // ZPixmap depth-24/32 stores BGRX in LSB-first byte order (the
            // common case for x86 servers); byte-wise XRGB when MSB-first.
            let (r, g, b) = if lsb_first {
                (s[2], s[1], s[0])
            } else {
                (s[1], s[2], s[3])
            };
            d[0] = r;
            d[1] = g;
            d[2] = b;
            d[3] = 255; // force opaque — the X byte is undefined padding
        }
    }
    Ok(())
}

/// One rectangle of the root window, grabbed again and again over one
/// connection. The rectangle is clamped to the root window when it is made:
/// GetImage fails with `BadMatch` for any part past its edge.
struct X11Region {
    conn: RustConnection,
    root: Window,
    rect: Rect,
    shot: CapturedScreen,
}

impl X11Region {
    fn new(rect: Rect) -> Result<Self, CaptureError> {
        let (conn, screen_num) = connect()?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        // GetImage takes 16-bit signed positions: nothing past 32767 can be
        // asked for, and no X server makes a screen that big.
        let desktop = Rect::new(
            0,
            0,
            (screen.width_in_pixels as u32).min(i16::MAX as u32),
            (screen.height_in_pixels as u32).min(i16::MAX as u32),
        );
        if desktop.w == 0 || desktop.h == 0 {
            return Err(CaptureError::NoDisplay);
        }
        let rect = desktop.intersect(&rect).ok_or(CaptureError::OffDesktop)?;
        Ok(Self {
            conn,
            root,
            rect,
            shot: CapturedScreen {
                pixels: vec![0; rect.w as usize * rect.h as usize * 4],
                width: rect.w,
                height: rect.h,
                x_offset: rect.x,
                y_offset: rect.y,
                scale_factor: 1.0,
            },
        })
    }
}

impl RegionGrabber for X11Region {
    fn rect(&self) -> Rect {
        self.rect
    }

    fn grab(&mut self) -> Result<&CapturedScreen, CaptureError> {
        // Clamped to at most 32767 px a side when made, so the casts can't
        // wrap.
        let r = self.rect;
        let reply = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                r.x as i16,
                r.y as i16,
                r.w as u16,
                r.h as u16,
                !0u32,
            )
            .map_err(|e| CaptureError::PlatformError(format!("GetImage request failed: {e}")))?
            .reply()
            .map_err(|e| CaptureError::PlatformError(format!("GetImage failed: {e}")))?;
        let setup = self.conn.setup();
        to_rgba(
            &reply.data,
            reply.depth,
            &setup.pixmap_formats,
            setup.image_byte_order,
            r.w as usize,
            r.h as usize,
            &mut self.shot.pixels,
        )?;
        Ok(&self.shot)
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        let reply = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        reply
            .same_screen
            .then_some((reply.root_x as i32, reply.root_y as i32))
    }
}
