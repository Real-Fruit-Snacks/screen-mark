//! Telling Windows that PATH changed, against a window made for the test.
//! It is message-only: never on screen, and not reached by a broadcast.

#![cfg(target_os = "windows")]

use std::sync::Mutex;

use screen_mark::installer::announce_environment_change;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, HWND_MESSAGE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_SETTINGCHANGE, WNDCLASSW,
};

/// What each WM_SETTINGCHANGE said had changed.
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "system" fn listen(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_SETTINGCHANGE {
        let what = unsafe { PCWSTR(l.0 as *const u16).to_string() };
        HEARD.lock().unwrap().push(what.unwrap());
    }
    unsafe { DefWindowProcW(window, msg, w, l) }
}

#[test]
fn a_window_hears_that_the_environment_changed() {
    let class = w!("screen-mark-test-listener");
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
    unsafe { DestroyWindow(window).unwrap() };
    told.unwrap();
    assert_eq!(*HEARD.lock().unwrap(), ["Environment"]);
}
