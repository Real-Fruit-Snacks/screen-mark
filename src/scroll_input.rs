//! Scrolling another app's content for scrolling capture, one step at a
//! time, at a point on screen.
//!
//! Two ways, picked by [`Scroller::at`]:
//!
//! - UI Automation's `ScrollPattern` (Windows, `uia.rs`), when the element
//!   at the point or one of its parents has one: most Win32 lists and
//!   editors, and many WinUI and WPF views. It reports a position, so each
//!   step says whether the content moved and whether it reached the end.
//! - The mouse wheel ([`Wheel`]): `SendInput` on Windows, XTest on X11. Page
//!   content in browsers and Electron apps seldom has a `ScrollPattern`, so
//!   for web pages this is the main path. It reports nothing; the stitcher
//!   measures the movement from the frames.
//!
//! The wheel goes where the pointer is, so it has to move the user's pointer.
//! It moves it to the point, sends the wheel there and puts it back where it
//! was, in one go, and only when nothing says the user is using it: a step
//! refuses if the pointer isn't where the last step left it (the user took
//! the mouse back) or a button is held (a drag). Putting it back keeps hover
//! effects (a highlighted row, an underlined link, a tooltip) out of the
//! next frame when the pointer started outside the region, and leaves the
//! pointer where the user expects it when the session ends.
//!
//! A step also refuses when a different window is at the point than when it
//! started (the app closed, a popup came up), so the wheel never lands in
//! some other app. On Windows it refuses at Screen Mark's own windows; on
//! X11 it can't tell them apart, so the session must keep them off the point.
//!
//! On Wayland no app may send input to another or read the pointer, so
//! scrolling capture isn't available there ([`availability`]).
//!
//! Every call here can block (UI Automation answers, the X server's round
//! trip, waiting for Windows to deliver the wheel): never on the UI thread.

use std::time::Duration;

use crate::uia::{self, ScrollPosition, ScrollStep, ScrollTarget, UiaError};

/// The most wheel notches one step sends. Frames need overlap to stitch, and
/// a step this big would leave none on most screens.
pub const MAX_NOTCHES: u32 = 10;

/// One wheel notch, in Windows' units (`WHEEL_DELTA`).
const NOTCH: i32 = 120;

/// How far from where it was the move back may land and still be corrected
/// to the exact pixel. Further than this, the user moved the mouse.
const SNAP_DISTANCE: i32 = 4;

/// How long a step waits for a UI Automation answer.
const UIA_WAIT: Duration = Duration::from_secs(5);

/// Why a scroll step didn't happen. None of these name a window or an
/// element.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScrollError {
    #[error(
        "Scrolling capture isn't available on Wayland, which doesn't let one app scroll \
         another. Log in to an X11 session to use it."
    )]
    Wayland,
    #[error("Scrolling needs the X server's XTEST extension, and this display doesn't have it")]
    NoXTest,
    #[error("The pointer moved, so automatic scrolling stopped")]
    PointerMoved,
    #[error("A mouse button is held down, so automatic scrolling didn't move the pointer")]
    ButtonHeld,
    #[error("One of Screen Mark's own windows is at that point")]
    OwnWindow,
    #[error("No window is at that point")]
    NoWindow,
    #[error("A different window is now at that point, so automatic scrolling stopped")]
    TargetChanged,
    #[error(
        "Windows sends the mouse wheel to the focused window, which isn't the one being \
         captured. Turn on \"Scroll inactive windows\" in Windows' mouse settings, or click \
         into the window first."
    )]
    WheelGoesToFocus,
    #[error(
        "Windows won't let Screen Mark use the pointer while the screen is locked or a \
         secure prompt is showing"
    )]
    NoInputDesktop,
    #[error("{0}")]
    Uia(#[from] UiaError),
    #[error("Scrolling failed: {0}")]
    Platform(String),
    #[error("Scrolling capture isn't available on this system")]
    Unsupported,
}

/// Whether scrolling capture can work in this session. On Linux, X11 can
/// (if the server has XTEST, which [`Wheel::at`] finds out) and Wayland
/// can't; the session's buttons, tray item and hotkey check this first.
pub fn availability() -> Result<(), ScrollError> {
    #[cfg(target_os = "windows")]
    {
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        // The same test capture uses to pick the screenshot portal.
        if crate::capture::wayland::wanted() {
            Err(ScrollError::Wayland)
        } else {
            Ok(())
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Err(ScrollError::Unsupported)
    }
}

/// The wheel data for `notches` notches down (toward the end of the
/// content), at most [`MAX_NOTCHES`]. Negative is down, as Windows has it.
pub fn wheel_delta(notches: u32) -> i32 {
    -(notches.min(MAX_NOTCHES) as i32) * NOTCH
}

/// Whether Windows delivers the wheel to the window at the pointer, given
/// its wheel routing (`SPI_GETMOUSEWHEELROUTING`, `None` when unknown) and
/// whether the foreground window is the one at the point. Routing 2 sends it
/// to the window under the pointer; 0 (focus) and 1 (hybrid, which is focus
/// for desktop apps) send it to the focused window, right only when that is
/// the one at the point.
pub fn wheel_reaches_point(routing: Option<u32>, foreground_is_target: bool) -> bool {
    routing == Some(2) || foreground_is_target
}

/// `pixel`, on a desktop axis starting at `origin` and `extent` pixels long,
/// as a normalized absolute coordinate for `SendInput` (0 to 65535). It
/// names the centre of the pixel, so Windows' rounding down lands on it.
/// Pixels off the desktop are moved to its edge.
pub fn absolute_coordinate(pixel: i32, origin: i32, extent: i32) -> i32 {
    if extent <= 0 {
        return 0;
    }
    let offset = (pixel as i64 - origin as i64).clamp(0, extent as i64 - 1);
    (((2 * offset + 1) * 32_768) / extent as i64).min(65_535) as i32
}

/// Whether the pointer is no longer where the last step left it: the user
/// took the mouse back. The first step has no last place.
pub fn pointer_moved(left_at: Option<(i32, i32)>, now: (i32, i32)) -> bool {
    left_at.is_some_and(|left| left != now)
}

/// Whether the pointer `landed` close enough to where it was `intended` to
/// be put to the exact pixel, rather than left where the user moved it.
pub fn landed_near(intended: (i32, i32), landed: (i32, i32)) -> bool {
    (intended.0 - landed.0).abs() <= SNAP_DISTANCE && (intended.1 - landed.1).abs() <= SNAP_DISTANCE
}

/// `point` as X11 root coordinates, kept on a root window `size` big.
pub fn x11_point(point: (i32, i32), size: (u16, u16)) -> (i16, i16) {
    let axis = |v: i32, extent: u16| {
        let last = (extent as i32 - 1).clamp(0, i16::MAX as i32);
        v.clamp(0, last) as i16
    };
    (axis(point.0, size.0), axis(point.1, size.1))
}

/// Mouse-wheel input at one point on screen, for apps without a
/// `ScrollPattern`. Made for one session: it remembers the window at the
/// point and where it left the pointer.
pub struct Wheel {
    inner: imp::Wheel,
}

impl Wheel {
    /// Wheel input at `point` (screen coordinates, physical pixels), into
    /// the window there now.
    pub fn at(point: (i32, i32)) -> Result<Wheel, ScrollError> {
        availability()?;
        Ok(Wheel {
            inner: imp::Wheel::at(point)?,
        })
    }

    /// Scroll down by `notches` wheel notches (at most [`MAX_NOTCHES`]).
    /// See the module's notes for when it refuses.
    pub fn scroll(&mut self, notches: u32) -> Result<(), ScrollError> {
        let notches = notches.min(MAX_NOTCHES);
        if notches == 0 {
            return Ok(());
        }
        self.inner.scroll(notches)
    }
}

/// How far each automatic scroll step goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepSize {
    /// Through UI Automation: this fraction of the height in view.
    pub view_fraction: f64,
    /// With the wheel: this many notches. What a notch moves is up to the
    /// app (three lines in most, about 100 pixels in Chromium at 100%).
    pub wheel_notches: u32,
}

impl Default for StepSize {
    /// Little more than half a view, which leaves the stitcher plenty of
    /// overlap.
    fn default() -> Self {
        Self {
            view_fraction: 0.6,
            wheel_notches: 3,
        }
    }
}

/// How a [`Scroller`] scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    ScrollPattern,
    Wheel,
}

/// What one step did, as far as it can tell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    /// Whether the content moved: known through UI Automation, `None` with
    /// the wheel (the frames will tell).
    pub moved: Option<bool>,
    /// UI Automation reports the end (100%). Always false with the wheel.
    pub at_end: bool,
    /// The position after the step, through UI Automation.
    pub position: Option<ScrollPosition>,
}

/// One session's way of scrolling the content at a point.
pub struct Scroller {
    how: How,
    size: StepSize,
}

enum How {
    Pattern {
        client: uia::Client,
        target: ScrollTarget,
        last: ScrollPosition,
    },
    // Boxed: an X11 connection is large.
    Wheel(Box<Wheel>),
}

impl Scroller {
    /// Scroll the content at `point`: through UI Automation when `client`
    /// is given and finds a scrollable element there, otherwise with the
    /// mouse wheel. Blocks while UI Automation is asked.
    pub fn at(
        point: (i32, i32),
        client: Option<&uia::Client>,
        size: StepSize,
    ) -> Result<Scroller, ScrollError> {
        availability()?;
        if let Some(client) = client {
            match client.find_scrollable(point).wait(UIA_WAIT) {
                Ok(Some(target)) => {
                    let last = target.info().position;
                    tracing::debug!("Automatic scrolling through UI Automation");
                    return Ok(Scroller {
                        how: How::Pattern {
                            client: client.clone(),
                            target,
                            last,
                        },
                        size,
                    });
                }
                Ok(None) => {}
                Err(UiaError::OwnWindow) => return Err(ScrollError::OwnWindow),
                Err(e) => tracing::debug!("UI Automation can't scroll there ({e})"),
            }
        }
        Self::with_wheel(point, size)
    }

    /// Scroll the content at `point` with the mouse wheel, for an app whose
    /// `ScrollPattern` doesn't move what is on screen.
    pub fn with_wheel(point: (i32, i32), size: StepSize) -> Result<Scroller, ScrollError> {
        let wheel = Wheel::at(point)?;
        tracing::debug!("Automatic scrolling with the mouse wheel");
        Ok(Scroller {
            how: How::Wheel(Box::new(wheel)),
            size,
        })
    }

    pub fn method(&self) -> Method {
        match self.how {
            How::Pattern { .. } => Method::ScrollPattern,
            How::Wheel(_) => Method::Wheel,
        }
    }

    /// How far each step goes.
    pub fn step_size(&self) -> StepSize {
        self.size
    }

    /// Change how far the next steps go: a session sizes them to the area
    /// it grabs, and to what the first step moved.
    pub fn set_step_size(&mut self, size: StepSize) {
        self.size = size;
    }

    /// The scrolled element's height on screen in physical pixels, through
    /// UI Automation. `None` with the wheel.
    pub fn view_height(&self) -> Option<u32> {
        match &self.how {
            How::Pattern { target, .. } => u32::try_from(target.info().bounds.3).ok(),
            How::Wheel(_) => None,
        }
    }

    /// Where the content is, through UI Automation: before the first step,
    /// whether there is anything to scroll at all.
    pub fn position(&self) -> Option<ScrollPosition> {
        match &self.how {
            How::Pattern { last, .. } => Some(*last),
            How::Wheel(_) => None,
        }
    }

    /// Scroll one step down.
    pub fn step(&mut self) -> Result<Step, ScrollError> {
        match &mut self.how {
            How::Pattern {
                client,
                target,
                last,
            } => {
                let step = ScrollStep::View(self.size.view_fraction);
                let now = client.scroll(target, step).wait(UIA_WAIT)?;
                let moved = now.moved_since(last);
                *last = now;
                Ok(Step {
                    moved: Some(moved),
                    at_end: now.at_end(),
                    position: Some(now),
                })
            }
            How::Wheel(wheel) => {
                wheel.scroll(self.size.wheel_notches)?;
                Ok(Step {
                    moved: None,
                    at_end: false,
                    position: None,
                })
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{E_ACCESSDENIED, HWND, POINT};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE,
        MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY,
        VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId,
        SetCursorPos, SystemParametersInfoW, WindowFromPoint, GA_ROOT, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETMOUSEWHEELROUTING,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    use super::{
        absolute_coordinate, landed_near, pointer_moved, wheel_delta, wheel_reaches_point,
        ScrollError,
    };

    /// How long to wait for Windows to deliver the wheel and the move back.
    /// It takes a millisecond or two; input sent while an app running as
    /// administrator has the focus is dropped, and then it never comes.
    const DELIVERY: Duration = Duration::from_secs(1);

    pub struct Wheel {
        at: (i32, i32),
        /// The top-level window at the point when the session began.
        window: isize,
        left_at: Option<(i32, i32)>,
    }

    impl Wheel {
        pub fn at(at: (i32, i32)) -> Result<Self, ScrollError> {
            let window = top_level_at(at).ok_or(ScrollError::NoWindow)?;
            if owned_by_us(window) {
                return Err(ScrollError::OwnWindow);
            }
            Ok(Self {
                at,
                window: window.0 as isize,
                left_at: None,
            })
        }

        pub fn scroll(&mut self, notches: u32) -> Result<(), ScrollError> {
            if button_held() {
                return Err(ScrollError::ButtonHeld);
            }
            let start = cursor()?;
            if pointer_moved(self.left_at, start) {
                return Err(ScrollError::PointerMoved);
            }
            match top_level_at(self.at) {
                Some(w) if w.0 as isize == self.window => {}
                _ => return Err(ScrollError::TargetChanged),
            }
            // SAFETY: no arguments; the result is only compared.
            let foreground = unsafe { GetForegroundWindow() };
            let foreground_is_target =
                !foreground.is_invalid() && root(foreground).0 as isize == self.window;
            if !wheel_reaches_point(wheel_routing(), foreground_is_target) {
                return Err(ScrollError::WheelGoesToFocus);
            }

            // The wheel goes where the pointer is when Windows handles it.
            // SetCursorPos moves the pointer at once; the wheel and the move
            // back go in one SendInput, which Windows handles in order. A
            // pointer a few pixels from the point stays put: the move back
            // could land on the point itself, and then nothing would show
            // that Windows had handled it.
            let away = !landed_near(self.at, start);
            if !away && top_level_at(start).map(|w| w.0 as isize) != Some(self.window) {
                return Err(ScrollError::TargetChanged);
            }
            if away {
                // SAFETY: plain Win32 call.
                unsafe { SetCursorPos(self.at.0, self.at.1) }.map_err(platform)?;
            }
            let mut inputs = vec![wheel_input(notches)];
            if away {
                inputs.push(move_input(start));
            }
            // SAFETY: a slice of initialised INPUTs and their size.
            let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
            if sent as usize != inputs.len() {
                if away && sent == 0 {
                    // Nothing went: put the pointer back.
                    // SAFETY: plain Win32 call.
                    let _ = unsafe { SetCursorPos(start.0, start.1) };
                }
                return Err(ScrollError::Platform(
                    "Windows refused the scroll input".to_string(),
                ));
            }
            if away {
                // The move back comes after the wheel: once the pointer has
                // left the point, the wheel was delivered there.
                let deadline = Instant::now() + DELIVERY;
                while cursor()? == self.at {
                    if Instant::now() >= deadline {
                        // SAFETY: plain Win32 call.
                        let _ = unsafe { SetCursorPos(start.0, start.1) };
                        return Err(ScrollError::Platform(
                            "Windows didn't deliver the scroll input. An app running as \
                             administrator may have the focus."
                                .to_string(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                // An absolute move can land a pixel off; put it exactly back,
                // unless the user has moved it since.
                let landed = cursor()?;
                if landed != start && landed_near(start, landed) {
                    // SAFETY: plain Win32 call.
                    let _ = unsafe { SetCursorPos(start.0, start.1) };
                }
            }
            self.left_at = Some(start);
            Ok(())
        }
    }

    fn platform(e: windows::core::Error) -> ScrollError {
        // The pointer can only be read or moved from the desktop that has
        // the input: not while the lock screen or a UAC prompt is up.
        if e.code() == E_ACCESSDENIED {
            return ScrollError::NoInputDesktop;
        }
        ScrollError::Platform(e.message().to_string())
    }

    fn cursor() -> Result<(i32, i32), ScrollError> {
        let mut p = POINT::default();
        // SAFETY: writes one POINT we own.
        unsafe { GetCursorPos(&mut p) }.map_err(platform)?;
        Ok((p.x, p.y))
    }

    fn root(window: HWND) -> HWND {
        // SAFETY: plain Win32 call; a stale handle gives a null result.
        unsafe { GetAncestor(window, GA_ROOT) }
    }

    fn top_level_at(at: (i32, i32)) -> Option<HWND> {
        // SAFETY: plain Win32 call.
        let window = unsafe { WindowFromPoint(POINT { x: at.0, y: at.1 }) };
        if window.is_invalid() {
            return None;
        }
        let top = root(window);
        Some(if top.is_invalid() { window } else { top })
    }

    fn owned_by_us(window: HWND) -> bool {
        let mut pid = 0u32;
        // SAFETY: writes one u32 we own.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        pid == std::process::id()
    }

    fn button_held() -> bool {
        let down = |key: VIRTUAL_KEY| {
            // SAFETY: plain Win32 call. The high bit is "down now".
            (unsafe { GetAsyncKeyState(key.0 as i32) } as u16) & 0x8000 != 0
        };
        [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .into_iter()
            .any(down)
    }

    /// `SPI_GETMOUSEWHEELROUTING`, where Windows sends the wheel. `None`
    /// before Windows 10, which has no such setting.
    fn wheel_routing() -> Option<u32> {
        let mut routing = 0u32;
        // SAFETY: SPI_GETMOUSEWHEELROUTING writes one u32 we own.
        unsafe {
            SystemParametersInfoW(
                SPI_GETMOUSEWHEELROUTING,
                0,
                Some(&mut routing as *mut u32 as *mut core::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .ok()
        .map(|_| routing)
    }

    fn wheel_input(notches: u32) -> INPUT {
        mouse_input(MOUSEINPUT {
            mouseData: wheel_delta(notches) as u32,
            dwFlags: MOUSEEVENTF_WHEEL,
            ..Default::default()
        })
    }

    fn move_input(to: (i32, i32)) -> INPUT {
        // SAFETY: plain Win32 calls.
        let (left, top, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        mouse_input(MOUSEINPUT {
            dx: absolute_coordinate(to.0, left, width),
            dy: absolute_coordinate(to.1, top, height),
            dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            ..Default::default()
        })
    }

    fn mouse_input(mi: MOUSEINPUT) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi },
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use x11rb::connection::{Connection as _, RequestConnection as _};
    use x11rb::protocol::xproto::{
        ConnectionExt as _, KeyButMask, Window, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT,
        MOTION_NOTIFY_EVENT,
    };
    use x11rb::protocol::xtest::{self, ConnectionExt as _};
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    use super::{pointer_moved, x11_point, ScrollError};

    /// X11's "scroll down" button.
    const WHEEL_DOWN: u8 = 5;

    pub struct Wheel {
        conn: RustConnection,
        root: Window,
        size: (u16, u16),
        at: (i32, i32),
        /// The top-level window at the point when the session began.
        window: Window,
        left_at: Option<(i32, i32)>,
    }

    fn platform(e: impl std::fmt::Display) -> ScrollError {
        ScrollError::Platform(e.to_string())
    }

    impl Wheel {
        pub fn at(at: (i32, i32)) -> Result<Self, ScrollError> {
            let (conn, screen) = x11rb::connect(None)
                .map_err(|e| platform(format!("couldn't connect to the X display: {e}")))?;
            let (root, size) = {
                let screen = conn
                    .setup()
                    .roots
                    .get(screen)
                    .ok_or_else(|| platform("the X display has no screen"))?;
                (
                    screen.root,
                    (screen.width_in_pixels, screen.height_in_pixels),
                )
            };
            if conn
                .extension_information(xtest::X11_EXTENSION_NAME)
                .map_err(platform)?
                .is_none()
            {
                return Err(ScrollError::NoXTest);
            }
            conn.xtest_get_version(2, 2)
                .map_err(platform)?
                .reply()
                .map_err(platform)?;
            let window = window_at(&conn, root, size, at)?;
            Ok(Self {
                conn,
                root,
                size,
                at,
                window,
                left_at: None,
            })
        }

        pub fn scroll(&mut self, notches: u32) -> Result<(), ScrollError> {
            let pointer = self
                .conn
                .query_pointer(self.root)
                .map_err(platform)?
                .reply()
                .map_err(platform)?;
            if !pointer.same_screen {
                return Err(ScrollError::PointerMoved);
            }
            let held = u16::from(KeyButMask::BUTTON1)
                | u16::from(KeyButMask::BUTTON2)
                | u16::from(KeyButMask::BUTTON3);
            if u16::from(pointer.mask) & held != 0 {
                return Err(ScrollError::ButtonHeld);
            }
            let start = (pointer.root_x as i32, pointer.root_y as i32);
            if pointer_moved(self.left_at, start) {
                return Err(ScrollError::PointerMoved);
            }
            if window_at(&self.conn, self.root, self.size, self.at)? != self.window {
                return Err(ScrollError::TargetChanged);
            }

            // The server handles one connection's requests in order, and
            // sends the wheel to the window under the pointer.
            let (x, y) = x11_point(self.at, self.size);
            let away = start != (x as i32, y as i32);
            if away {
                self.fake(MOTION_NOTIFY_EVENT, 0, x, y)?;
            }
            for _ in 0..notches {
                self.fake(BUTTON_PRESS_EVENT, WHEEL_DOWN, 0, 0)?;
                self.fake(BUTTON_RELEASE_EVENT, WHEEL_DOWN, 0, 0)?;
            }
            if away {
                self.fake(MOTION_NOTIFY_EVENT, 0, start.0 as i16, start.1 as i16)?;
            }
            // A round trip: the server has handled all of it.
            self.conn.sync().map_err(platform)?;
            self.left_at = Some(start);
            Ok(())
        }

        /// One XTest event. For a motion, `detail` 0 means absolute
        /// coordinates on the root window.
        fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<(), ScrollError> {
            self.conn
                .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0)
                .map_err(platform)?;
            Ok(())
        }
    }

    /// The top-level window at `at`: the root's child there.
    fn window_at(
        conn: &RustConnection,
        root: Window,
        size: (u16, u16),
        at: (i32, i32),
    ) -> Result<Window, ScrollError> {
        let (x, y) = x11_point(at, size);
        let reply = conn
            .translate_coordinates(root, root, x, y)
            .map_err(platform)?
            .reply()
            .map_err(platform)?;
        if reply.child == x11rb::NONE {
            return Err(ScrollError::NoWindow);
        }
        Ok(reply.child)
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod imp {
    use super::ScrollError;

    pub enum Wheel {}

    impl Wheel {
        pub fn at(_at: (i32, i32)) -> Result<Self, ScrollError> {
            Err(ScrollError::Unsupported)
        }
        pub fn scroll(&mut self, _notches: u32) -> Result<(), ScrollError> {
            match *self {}
        }
    }
}
