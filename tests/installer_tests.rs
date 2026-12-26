//! Telling Windows that PATH changed, against a window made for the test.
//! It is message-only: never on screen, and not reached by a broadcast.

#![cfg(target_os = "windows")]

use std::sync::Mutex;

use screen_mark::installer::{announce_environment_change, registry_bytes, registry_text};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, HWND_MESSAGE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_SETTINGCHANGE, WNDCLASSW,
};

/// What each WM_SETTINGCHANGE said had changed.
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// # Safety
///
/// Called by Windows. The text in a WM_SETTINGCHANGE ends in NUL.
unsafe extern "system" fn listen(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_SETTINGCHANGE {
        // SAFETY: the message carries a string that lives until it is answered.
        let what = unsafe { PCWSTR(l.0 as *const u16).to_string() };
        HEARD.lock().unwrap().push(what.unwrap());
    }
    // SAFETY: passes on what Windows sent.
    unsafe { DefWindowProcW(window, msg, w, l) }
}

#[test]
fn a_window_hears_that_the_environment_changed() {
    let class = w!("screen-mark-test-listener");
    // SAFETY: the class name is a literal that ends in NUL, and `listen` has the right signature.
    let window = unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(listen),
            lpszClassName: class,
            ..Default::default()
        });
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .unwrap()
    };
    HEARD.lock().unwrap().clear();
    let told = announce_environment_change(window);
    // SAFETY: made above, on this thread, and not used again.
    unsafe { DestroyWindow(window).unwrap() };
    told.unwrap();
    assert_eq!(*HEARD.lock().unwrap(), ["Environment"]);
}

/// PATH is read, changed and written back, so not one character may get lost on the way.
#[test]
fn a_path_survives_the_registry() {
    for path in [
        "",
        r"%USERPROFILE%\bin;C:\Tools",
        "C:\\Users\\J\u{f6}rg \u{6f22}\u{1f600}\\bin",
    ] {
        let value = registry_bytes(path);
        assert_eq!(value.len(), (path.encode_utf16().count() + 1) * 2);
        assert_eq!(registry_text(&value), path);
        // Some programs leave out the NUL, and some write more than one.
        assert_eq!(registry_text(&value[..value.len() - 2]), path);
        assert_eq!(registry_text(&[&value[..], &[0, 0]].concat()), path);
    }
    assert_eq!(registry_bytes("a;"), [b'a', 0, b';', 0, 0, 0]);
    // The buffer can start at any address.
    let shifted = [&[0u8][..], &registry_bytes("C:\\bin")].concat();
    assert_eq!(registry_text(&shifted[1..]), "C:\\bin");
}
