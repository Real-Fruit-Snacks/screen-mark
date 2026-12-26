//! A covered window's own picture through Windows.Graphics.Capture, taken
//! of windows this test makes: a target, a topmost window over part of it,
//! and windows that refuse. Ignored by default, like the OCR tests: it
//! needs a Windows session with desktop composition (locked or not), which
//! CI runners may not give. Run it by hand on Windows before a merge:
//!
//! cargo test --test window_frame_tests -- --ignored

#![cfg(target_os = "windows")]

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use screen_mark::covered_window::{self, Refusal};
use screen_mark::window_detect::{self, DetectedWindow};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{ClientToScreen, CreateSolidBrush, HBRUSH};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// What the target paints in its client area, and the cover in all of it.
const TEAL: (u8, u8, u8) = (0, 128, 128);
const MAGENTA: (u8, u8, u8) = (255, 0, 255);

struct Windows {
    target: isize,
    cover: isize,
    protected: isize,
    minimized: isize,
    closed: isize,
}

/// Asks a window to open a popup menu over itself, until `WM_CANCELMODE`.
const OPEN_MENU: u32 = WM_APP + 1;

/// # Safety
///
/// Called by Windows, on the thread that made the window.
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == OPEN_MENU {
        let menu = CreatePopupMenu().expect("a menu");
        for (id, label) in [(1, w!("First")), (2, w!("Second")), (3, w!("Third"))] {
            let _ = AppendMenuW(menu, MF_STRING, id, label);
        }
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        // Runs its own message loop until the menu closes.
        let _ = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY,
            r.left + 60,
            r.top + 80,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn colour((r, g, b): (u8, u8, u8)) -> HBRUSH {
    // SAFETY: plain GDI call; the brush lives as long as the process.
    unsafe { CreateSolidBrush(COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)) }
}

/// # Safety
///
/// `name` ends in NUL.
unsafe fn register(name: PCWSTR, fill: (u8, u8, u8)) {
    let class = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: HINSTANCE::default(),
        lpszClassName: name,
        hbrBackground: colour(fill),
        ..Default::default()
    };
    RegisterClassW(&class);
}

/// # Safety
///
/// `class` ends in NUL and is registered.
unsafe fn make(class: PCWSTR, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, r: RECT) -> HWND {
    CreateWindowExW(
        ex,
        class,
        w!("screen-mark window picture test"),
        style,
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        None,
        None,
        None,
        None,
    )
    .expect("a test window")
}

/// Make the windows on a thread that pumps their messages until it is
/// told to quit, and return them with the thread's id.
fn open_windows() -> (Windows, u32, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    // SAFETY: the windows are made, used and destroyed on this thread, and every name is a literal.
    let thread = std::thread::spawn(move || unsafe {
        register(w!("ScreenMarkPictureTarget"), TEAL);
        register(w!("ScreenMarkPictureCover"), MAGENTA);
        let rect = |l, t, w, h| RECT {
            left: l,
            top: t,
            right: l + w,
            bottom: t + h,
        };
        let target = make(
            w!("ScreenMarkPictureTarget"),
            WS_OVERLAPPEDWINDOW,
            WS_EX_NOACTIVATE,
            rect(60, 60, 480, 360),
        );
        let cover = make(
            w!("ScreenMarkPictureCover"),
            WS_POPUP,
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            rect(320, 240, 300, 240),
        );
        let protected = make(
            w!("ScreenMarkPictureTarget"),
            WS_OVERLAPPEDWINDOW,
            WS_EX_NOACTIVATE,
            rect(700, 60, 240, 160),
        );
        let minimized = make(
            w!("ScreenMarkPictureTarget"),
            WS_OVERLAPPEDWINDOW,
            WS_EX_NOACTIVATE,
            rect(700, 300, 240, 160),
        );
        let closed = make(
            w!("ScreenMarkPictureTarget"),
            WS_OVERLAPPEDWINDOW,
            WS_EX_NOACTIVATE,
            rect(700, 500, 240, 160),
        );
        for h in [target, cover, protected] {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        let _ = ShowWindow(minimized, SW_SHOWMINNOACTIVE);
        SetWindowDisplayAffinity(protected, WDA_MONITOR).expect("display affinity");
        let _ = DestroyWindow(closed);
        tx.send((
            Windows {
                target: target.0 as isize,
                cover: cover.0 as isize,
                protected: protected.0 as isize,
                minimized: minimized.0 as isize,
                closed: closed.0 as isize,
            },
            windows::Win32::System::Threading::GetCurrentThreadId(),
        ))
        .unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for h in [target, cover, protected, minimized] {
            let _ = DestroyWindow(h);
        }
    });
    let (windows, id) = rx.recv().unwrap();
    // Let them paint and DWM compose them.
    std::thread::sleep(Duration::from_millis(500));
    (windows, id, thread)
}

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut c_void)
}

fn frame_bounds(h: isize) -> (i32, i32, i32, i32) {
    let mut r = RECT::default();
    // SAFETY: `r` lives until the call returns and is as large as the call is told.
    unsafe {
        DwmGetWindowAttribute(
            hwnd(h),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .expect("frame bounds");
    }
    (r.left, r.top, r.right - r.left, r.bottom - r.top)
}

fn client_on_screen(h: isize) -> RECT {
    let mut r = RECT::default();
    let mut at = POINT::default();
    // SAFETY: `r` and `at` live until the calls return.
    unsafe {
        GetClientRect(hwnd(h), &mut r).unwrap();
        let _ = ClientToScreen(hwnd(h), &mut at);
    }
    RECT {
        left: at.x,
        top: at.y,
        right: at.x + r.right,
        bottom: at.y + r.bottom,
    }
}

fn picked(h: isize) -> DetectedWindow {
    DetectedWindow {
        rect: frame_bounds(h),
        handle: h,
        pid: std::process::id(),
        caption: true,
    }
}

fn near(p: &[u8; 4], (r, g, b): (u8, u8, u8)) -> bool {
    let d = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 8;
    d(p[0], r) && d(p[1], g) && d(p[2], b)
}

#[test]
#[ignore = "needs a Windows desktop session; run by hand"]
fn a_covered_window_is_taken_from_its_own_picture_and_refusals_are_named() {
    // SAFETY: takes a constant.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    assert!(
        covered_window::available(),
        "Windows 10 version 2004 or later is needed"
    );
    let (wins, thread_id, thread) = open_windows();

    // The part of the target's client area the cover hides.
    let client = client_on_screen(wins.target);
    let (cx, cy, cw, ch) = frame_bounds(wins.cover);
    let hidden = RECT {
        left: client.left.max(cx),
        top: client.top.max(cy),
        right: client.right.min(cx + cw),
        bottom: client.bottom.min(cy + ch),
    };
    assert!(
        hidden.right > hidden.left + 20 && hidden.bottom > hidden.top + 20,
        "the cover overlaps the target"
    );

    let target = picked(wins.target);
    let started = Instant::now();
    let frame = covered_window::fetch(target).expect("the target's picture");
    let took = started.elapsed();
    let (tx, ty, tw, th) = target.rect;
    assert_eq!((frame.width, frame.height), (tw as u32, th as u32));
    assert_eq!(frame.pixels.len(), (tw * th * 4) as usize);
    let at = |x: i32, y: i32| {
        let i = (((y - ty) * tw + (x - tx)) * 4) as usize;
        <[u8; 4]>::try_from(&frame.pixels[i..i + 4]).unwrap()
    };
    // The middle of the hidden part, and its corners, are the target's own.
    let mid = (
        (hidden.left + hidden.right) / 2,
        (hidden.top + hidden.bottom) / 2,
    );
    for (x, y) in [
        mid,
        (hidden.left + 2, hidden.top + 2),
        (hidden.right - 3, hidden.bottom - 3),
    ] {
        let p = at(x, y);
        assert!(near(&p, TEAL) && p[3] == 255, "at ({x}, {y}): {p:?}");
    }
    let magenta = frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| near(p, MAGENTA))
        .count();
    assert_eq!(magenta, 0, "nothing of the cover");
    println!("target picture {tw} x {th} in {} ms", took.as_millis());

    // Refusals, each named.
    assert_eq!(
        covered_window::fetch(picked(wins.protected)),
        Err(Refusal::Protected)
    );
    let minimized = DetectedWindow {
        rect: (700, 300, 240, 160),
        handle: wins.minimized,
        pid: std::process::id(),
        caption: true,
    };
    assert_eq!(covered_window::fetch(minimized), Err(Refusal::Minimized));
    let closed = DetectedWindow {
        rect: (700, 500, 240, 160),
        handle: wins.closed,
        pid: std::process::id(),
        caption: true,
    };
    assert_eq!(covered_window::fetch(closed), Err(Refusal::Gone));
    let someone_elses = DetectedWindow {
        pid: std::process::id() + 1,
        ..target
    };
    assert_eq!(covered_window::fetch(someone_elses), Err(Refusal::Gone));
    let other_size = DetectedWindow {
        rect: (tx, ty, tw + 40, th),
        ..target
    };
    assert_eq!(covered_window::fetch(other_size), Err(Refusal::Resized));

    // As the app fetches: each picture on a thread of its own, one after
    // the other. Every thread leaves the COM apartment as it ends, which
    // must not end the apartment for the next.
    for _ in 0..3 {
        let (tx, rx) = mpsc::channel();
        covered_window::fetch_in_background(target, move |picture| {
            let _ = tx.send(picture);
        });
        let picture = rx.recv_timeout(Duration::from_secs(5)).expect("an answer");
        assert_eq!(
            picture.map(|f| (f.width, f.height)),
            Ok((tw as u32, th as u32))
        );
    }

    // The cover's own picture works the same; it covers nothing, but the
    // picture doesn't depend on that.
    let cover = covered_window::fetch(picked(wins.cover)).expect("the cover's picture");
    let opaque_other = cover
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] == 255 && !near(p, MAGENTA))
        .count();
    assert_eq!(opaque_other, 0);

    // The picker's list with the target's menu open: the menu is in front
    // of the target, from the same process, with no title bar, so it
    // doesn't make the target count as covered.
    // SAFETY: posting takes no pointers here.
    unsafe {
        PostMessageW(Some(hwnd(wins.target)), OPEN_MENU, WPARAM(0), LPARAM(0)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(500));
    let list = window_detect::enumerate_windows();
    let at = list
        .iter()
        .position(|w| w.handle == wins.target)
        .expect("the target is listed");
    assert!(list[at].caption, "the target has a title bar");
    let ours: Vec<_> = [wins.target, wins.cover, wins.protected, wins.minimized].into();
    let menu = list[..at]
        .iter()
        .find(|w| w.is_own() && !ours.contains(&w.handle))
        .expect("the open menu is listed in front of the target");
    assert!(!menu.caption, "a menu has no title bar");
    assert!(window_detect::overlaps(menu.rect, list[at].rect));
    // This test's windows as listed, without the cover (which stands in for
    // another app's window): the menu alone doesn't cover the target.
    let own: Vec<DetectedWindow> = list
        .iter()
        .copied()
        .filter(|w| w.is_own() && w.handle != wins.cover)
        .collect();
    let at = own.iter().position(|w| w.handle == wins.target).unwrap();
    assert!(!window_detect::covered(&own, at));

    // SAFETY: posting takes no pointers here.
    unsafe {
        PostMessageW(Some(hwnd(wins.target)), WM_CANCELMODE, WPARAM(0), LPARAM(0)).unwrap();
        PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)).unwrap();
    }
    thread.join().unwrap();
}
