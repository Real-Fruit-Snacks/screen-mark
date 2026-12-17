//! Window capture of a window that another one covers in part.
//!
//! The overlay shows the screen as it froze, so a window with something in
//! front of it shows that something too. On Windows 10 version 2004 and
//! later the picked window's own picture is fetched instead, when the
//! window is clicked (`capture::window_frame`), and laid over the frozen
//! screen where the window is: marks, Redact, History and every output
//! then work on it like on any capture. A window that nothing covers, or
//! only its own menus and tooltips (`window_detect::covered`), keeps the
//! frozen pixels, which are exact and still hold those menus and its
//! active title bar.
//!
//! The decisions here make no system calls, so they are tested on every
//! platform: whether the system can do it, when a window refuses, how the
//! picture is cut to the window's frame and how it is blended over the
//! frozen screen. `fetch` leaves the system's part to
//! `capture::window_frame`.

use crate::capture::CapturedScreen;
use crate::window_detect::{DetectedWindow, WinRect};

/// A window's own picture, the size of its frame on screen.
#[derive(Clone, PartialEq, Eq)]
pub struct WindowFrame {
    pub width: u32,
    pub height: u32,
    /// RGBA8, row-major, with the colour premultiplied by alpha: the edges
    /// of a window (rounded corners, the shadow's start) are see-through.
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for WindowFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WindowFrame({} x {})", self.width, self.height)
    }
}

/// Why a window's own picture isn't used, and the frozen screen is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The window has closed since the screen froze.
    Gone,
    /// It is minimized, and would send no picture.
    Minimized,
    /// It keeps itself out of captures (`SetWindowDisplayAffinity`), or
    /// whether it does couldn't be read.
    Protected,
    /// Its size changed since the screen froze.
    Resized,
    /// No picture came within the time allowed.
    NoFrame,
    /// The picture was neither the size of the window's frame nor of its
    /// window rectangle.
    OddSize,
    /// Windows refused; the message says how.
    Failed(String),
}

impl Refusal {
    /// The note the overlay shows.
    pub fn note(&self) -> String {
        let why = match self {
            Refusal::Gone => "the window has closed",
            Refusal::Minimized => "it is minimized",
            Refusal::Protected => "it blocks capture",
            Refusal::Resized => "it changed size",
            Refusal::NoFrame => "no picture came in time",
            Refusal::OddSize => "its picture didn't fit",
            Refusal::Failed(_) => "Windows refused",
        };
        format!("Window not captured on its own: {why}")
    }
}

/// Whether this system can fetch a window's own picture the way screen-mark
/// asks for it: Windows.Graphics.Capture is supported and its sessions can
/// leave the pointer out (`IsCursorCaptureEnabled`, Windows 10 version 2004
/// and later).
pub fn can_capture_windows(session_supported: bool, has_cursor_switch: bool) -> bool {
    session_supported && has_cursor_switch
}

/// What is known about the picked window just before its picture is asked
/// for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowState {
    /// The handle still names a window.
    pub exists: bool,
    /// That window belongs to the process that owned the picked one: a
    /// handle of a closed window can be given to a new one.
    pub same_owner: bool,
    pub minimized: bool,
    /// `GetWindowDisplayAffinity`: 0 allows capture; `None` when it
    /// couldn't be read.
    pub affinity: Option<u32>,
}

/// Why not to ask for the window's picture at all, if there is a reason.
/// A minimized window, or one excluded from capture, would send none and
/// cost the whole wait; one shown on the monitor only would send black.
pub fn refusal_before(state: &WindowState) -> Option<Refusal> {
    if !state.exists || !state.same_owner {
        Some(Refusal::Gone)
    } else if state.minimized {
        Some(Refusal::Minimized)
    } else if state.affinity != Some(0) {
        Some(Refusal::Protected)
    } else {
        None
    }
}

fn size_of(r: WinRect) -> (i64, i64) {
    (r.2 as i64, r.3 as i64)
}

/// Where the window's frame starts in a picture `frame` pixels in size:
/// `picked` is the frame as the picker saw it when the screen froze,
/// `bounds` the frame now (`DWMWA_EXTENDED_FRAME_BOUNDS`) and `outer` the
/// window rectangle now (`GetWindowRect`, with the invisible resize
/// borders). Windows gives a picture the size of the frame, so it is used
/// whole; one the size of the window rectangle is cut by the borders; any
/// other size, or a window whose size changed since, isn't used.
pub fn crop_offset(
    frame: (u32, u32),
    picked: WinRect,
    bounds: WinRect,
    outer: WinRect,
) -> Result<(u32, u32), Refusal> {
    if size_of(bounds) != size_of(picked) {
        return Err(Refusal::Resized);
    }
    let frame = (frame.0 as i64, frame.1 as i64);
    if frame == size_of(bounds) && frame.0 > 0 && frame.1 > 0 {
        return Ok((0, 0));
    }
    let (dx, dy) = (
        bounds.0 as i64 - outer.0 as i64,
        bounds.1 as i64 - outer.1 as i64,
    );
    let inside = dx >= 0
        && dy >= 0
        && dx + bounds.2 as i64 <= outer.2 as i64
        && dy + bounds.3 as i64 <= outer.3 as i64;
    if frame == size_of(outer) && inside {
        return Ok((dx as u32, dy as u32));
    }
    Err(Refusal::OddSize)
}

/// Lay `frame` over `shot` with its top-left corner at `at` (virtual-desktop
/// pixels), clipped to the capture. The picture is premultiplied, so each
/// colour is the picture's plus what the frozen pixel shows through:
/// `src + dst * (255 - alpha) / 255`. Pixels missing from a short buffer,
/// in either image, are left alone.
pub fn blend_into(shot: &mut CapturedScreen, frame: &WindowFrame, at: (i32, i32)) {
    let (sw, sh) = (shot.width as i64, shot.height as i64);
    // Where the picture's (0, 0) is in the capture.
    let ox = at.0 as i64 - shot.x_offset as i64;
    let oy = at.1 as i64 - shot.y_offset as i64;
    let x0 = ox.max(0);
    let x1 = (ox + frame.width as i64).min(sw);
    let y0 = oy.max(0);
    let y1 = (oy + frame.height as i64).min(sh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let src_i = (((y - oy) * frame.width as i64 + (x - ox)) * 4) as usize;
            let dst_i = ((y * sw + x) * 4) as usize;
            let (Some(src), Some(dst)) = (
                frame.pixels.get(src_i..src_i + 4),
                shot.pixels.get_mut(dst_i..dst_i + 4),
            ) else {
                continue;
            };
            let keep = 255 - src[3] as u32;
            for c in 0..3 {
                let behind = (dst[c] as u32 * keep + 127) / 255;
                dst[c] = (src[c] as u32 + behind).min(255) as u8;
            }
            dst[3] = (src[3] as u32 + (dst[3] as u32 * keep + 127) / 255).min(255) as u8;
        }
    }
}

/// Whether this system can fetch a window's own picture. Asked once, then
/// remembered.
pub fn available() -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::capture::window_frame::available()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Fetch `window`'s own picture, cut to its frame as the picker saw it.
/// Blocks for up to about half a second.
pub fn fetch(window: DetectedWindow) -> Result<WindowFrame, Refusal> {
    #[cfg(target_os = "windows")]
    {
        crate::capture::window_frame::fetch(window)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
        Err(Refusal::Failed("not on this system".into()))
    }
}

/// `fetch` on a new thread, handing the result to `done` there.
pub fn fetch_in_background(
    window: DetectedWindow,
    done: impl FnOnce(Result<WindowFrame, Refusal>) + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name("window-picture".into())
        .spawn(move || done(fetch(window)));
    if let Err(e) = spawned {
        // `done` went with the closure; the app's time limit ends the wait.
        tracing::warn!("Couldn't start fetching the window's picture: {e}");
    }
}
