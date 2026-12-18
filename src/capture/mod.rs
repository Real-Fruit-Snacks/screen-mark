#[cfg(target_os = "windows")]
mod windows;

/// A covered window's own picture (see `covered_window`).
#[cfg(target_os = "windows")]
pub(crate) mod window_frame;

#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
pub(crate) mod wayland;

use crate::display::Rect;

/// A captured screen's pixel data and metadata.
#[derive(Debug, Clone)]
pub struct CapturedScreen {
    /// RGBA8 pixels, row-major order.
    pub pixels: Vec<u8>,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// X offset of this screen in virtual-desktop coordinates.
    pub x_offset: i32,
    /// Y offset of this screen in virtual-desktop coordinates.
    pub y_offset: i32,
    /// Display scale factor (e.g. 1.0, 1.25, 1.5, 2.0).
    pub scale_factor: f64,
}

/// Errors that can occur during screen capture.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("Permission denied")]
    PermissionDenied,
    #[error("No display available")]
    NoDisplay,
    #[error("The area is not on the desktop")]
    OffDesktop,
    #[error("{0}")]
    Unsupported(String),
    #[error("Platform error: {0}")]
    PlatformError(String),
}

/// Trait for platform-specific screen capture implementations.
pub trait ScreenCapture {
    /// Capture all connected screens and return their pixel data.
    fn capture_all_screens(&self) -> Result<Vec<CapturedScreen>, CaptureError>;

    /// Start grabbing `rect` (virtual-desktop pixels) over and over, for
    /// scrolling capture. The part of it off the desktop is left out;
    /// `OffDesktop` when none of it is on. On Wayland, `Unsupported`: no
    /// program may read the screen itself there.
    fn region(&self, rect: Rect) -> Result<Box<dyn RegionGrabber>, CaptureError>;
}

/// Grabs one rectangle of the desktop again and again, 10 to 20 times a
/// second while a scrolling capture runs. It keeps what a grab needs (a
/// bitmap, a connection) and one pixel buffer, so a grab costs only the
/// copy. Not `Send`: grab on the thread that made it.
pub trait RegionGrabber {
    /// The rectangle grabbed, in virtual-desktop pixels: the one asked for,
    /// clamped to the desktop.
    fn rect(&self) -> Rect;

    /// Grab the rectangle now: opaque RGBA8, `rect()`'s size, at its
    /// position. The buffer is overwritten by the next grab.
    fn grab(&mut self) -> Result<&CapturedScreen, CaptureError>;

    /// Where the pointer is, in virtual-desktop pixels, when that can be
    /// told. Many lists light up the line under it, and the stitcher keeps
    /// that line out of the image.
    fn pointer(&self) -> Option<(i32, i32)> {
        None
    }
}

/// Create a platform-appropriate screen capturer.
pub fn create_capturer() -> Result<Box<dyn ScreenCapture>, CaptureError> {
    #[cfg(target_os = "windows")]
    {
        Ok(Box::new(windows::WindowsCapturer::new()))
    }

    #[cfg(target_os = "linux")]
    {
        // On a Wayland session no program can read the screen itself; the
        // desktop's screenshot portal takes the picture (capture/wayland.rs).
        if wayland::wanted() {
            return Ok(Box::new(wayland::PortalCapturer::new()));
        }
        Ok(Box::new(x11::X11Capturer::new()?))
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Err(CaptureError::PlatformError(
            "Unsupported platform".to_string(),
        ))
    }
}
