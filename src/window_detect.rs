//! Window detection for "Capture Window" mode.
//!
//! Enumerates all visible, non-minimised windows and returns them in
//! front-to-back Z-order: where each one is, its handle, the process that
//! owns it and whether it has a title bar. screen-mark's own windows
//! (pins, Settings, History) are in the list, so a pin in front of a
//! window counts as covering it, but the picker never selects them.

/// A screen-space rectangle: (x, y, width, height).
pub type WinRect = (i32, i32, i32, i32);

/// A window on screen when the overlay opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedWindow {
    /// Its visible frame in virtual-desktop pixels: the DWM extended frame
    /// bounds, or the window rectangle where DWM gives none.
    pub rect: WinRect,
    /// Its handle (an `HWND` on Windows); 0 when there is none.
    pub handle: isize,
    /// The process that owns it.
    pub pid: u32,
    /// It has a title bar (`WS_CAPTION`): a window of its own, not a menu,
    /// tooltip or drop-down list.
    pub caption: bool,
}

impl DetectedWindow {
    /// One of screen-mark's own windows.
    pub fn is_own(&self) -> bool {
        self.pid == std::process::id()
    }
}

/// A window known only by where it is.
impl From<WinRect> for DetectedWindow {
    fn from(rect: WinRect) -> Self {
        Self {
            rect,
            handle: 0,
            pid: 0,
            caption: true,
        }
    }
}

/// The visible windows, front to back.
#[cfg(target_os = "windows")]
pub fn enumerate_windows() -> Vec<DetectedWindow> {
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn enum_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: EnumWindows invokes this callback synchronously on the calling
        // thread, so the mutable reference is unique for the duration of the call.
        // The pointer originates from a live `&mut Vec<DetectedWindow>` in
        // `enumerate_windows`.
        let found = &mut *(lparam.0 as *mut Vec<DetectedWindow>);

        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }

            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));

            // Skip cloaked windows: UWP apps keep invisible "visible" windows
            // around that would otherwise be selectable but show nothing.
            let mut cloaked: u32 = 0;
            let cloak_ok = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            );
            if cloak_ok.is_ok() && cloaked != 0 {
                return BOOL(1);
            }

            // Prefer the DWM extended frame bounds: GetWindowRect includes the
            // invisible resize border / drop shadow (~7px per side on Win10+).
            let mut rect = RECT::default();
            let dwm_ok = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rect as *mut RECT as *mut _,
                std::mem::size_of::<RECT>() as u32,
            );
            if dwm_ok.is_err() && GetWindowRect(hwnd, &mut rect).is_err() {
                return BOOL(1);
            }

            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            // Skip tiny/invisible windows
            if w > 1 && h > 1 {
                let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
                found.push(DetectedWindow {
                    rect: (rect.left, rect.top, w, h),
                    handle: hwnd.0 as isize,
                    pid,
                    caption: style & WS_CAPTION.0 == WS_CAPTION.0,
                });
            }
        }

        BOOL(1) // continue enumeration
    }

    let mut found: Vec<DetectedWindow> = Vec::new();

    unsafe {
        let _ = EnumWindows(
            Some(enum_callback),
            LPARAM(&mut found as *mut Vec<DetectedWindow> as isize),
        );
    }

    found
}

#[cfg(not(target_os = "windows"))]
pub fn enumerate_windows() -> Vec<DetectedWindow> {
    Vec::new()
}

/// A window's visible frame now, measured as `enumerate_windows` does:
/// `None` when it is gone, hidden or minimised.
#[cfg(target_os = "windows")]
pub fn frame_of(handle: isize) -> Option<WinRect> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, IsWindow, IsWindowVisible,
    };
    let hwnd = HWND(handle as *mut core::ffi::c_void);
    // SAFETY: plain Win32 calls; the RECT is ours and outlives them.
    unsafe {
        if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool()
        {
            return None;
        }
        let mut rect = RECT::default();
        let dwm = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        );
        if dwm.is_err() && GetWindowRect(hwnd, &mut rect).is_err() {
            return None;
        }
        Some((
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ))
    }
}

#[cfg(not(target_os = "windows"))]
pub fn frame_of(_handle: isize) -> Option<WinRect> {
    None
}

/// The window that has the keyboard focus, as a handle; 0 when there is
/// none or it can't be known here.
pub fn foreground() -> isize {
    #[cfg(target_os = "windows")]
    {
        // SAFETY: a plain getter.
        let hwnd = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        hwnd.0 as isize
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

/// The front-most window under the given screen-space point, as an index
/// into `windows`. screen-mark's own windows are passed over.
pub fn window_at_point(windows: &[DetectedWindow], screen_x: i32, screen_y: i32) -> Option<usize> {
    windows.iter().position(|w| {
        let (wx, wy, ww, wh) = w.rect;
        !w.is_own() && screen_x >= wx && screen_x < wx + ww && screen_y >= wy && screen_y < wy + wh
    })
}

/// Whether two rectangles share at least one pixel.
pub fn overlaps(a: WinRect, b: WinRect) -> bool {
    let (ax, ay, aw, ah) = a;
    let (bx, by, bw, bh) = b;
    ax < bx.saturating_add(bw)
        && bx < ax.saturating_add(aw)
        && ay < by.saturating_add(bh)
        && by < ay.saturating_add(ah)
}

/// Whether a window in front of `windows[index]` overlaps it, so the frozen
/// screen shows something else over part of it. Its own menus, tooltips
/// and drop-down lists don't count: they are windows of the same process
/// without a title bar, and the frozen screen is the only picture that
/// has them.
pub fn covered(windows: &[DetectedWindow], index: usize) -> bool {
    let Some(picked) = windows.get(index) else {
        return false;
    };
    windows[..index].iter().any(|front| {
        let its_own_popup = !front.caption && front.pid == picked.pid && front.pid != 0;
        !its_own_popup && overlaps(front.rect, picked.rect)
    })
}
