//! Telling Windows that PATH changed, against a window made for the test.
//! It is message-only: never on screen, and not reached by a broadcast.
//! PATH itself is changed in a registry file of the test's own, never in the
//! user's registry.

#![cfg(target_os = "windows")]

use std::sync::Mutex;

use screen_mark::autostart::{is_enabled_in, set_enabled_in};
use screen_mark::installer::{
    add_path_entry, announce_environment_change, registry_bytes, registry_text, remove_path_entry,
};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Registry::*;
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
        assert_eq!(registry_text(&value).as_deref(), Some(path));
        // Some programs leave out the NUL, and some write more than one.
        let without = registry_text(&value[..value.len() - 2]);
        assert_eq!(without.as_deref(), Some(path));
        let twice = registry_text(&[&value[..], &[0, 0]].concat());
        assert_eq!(twice.as_deref(), Some(path));
    }
    assert_eq!(registry_bytes("a;"), [b'a', 0, b';', 0, 0, 0]);
    // The buffer can start at any address.
    let shifted = [&[0u8][..], &registry_bytes("C:\\bin")].concat();
    assert_eq!(registry_text(&shifted[1..]).as_deref(), Some("C:\\bin"));
    // Half of a surrogate pair has no place in text.
    assert_eq!(registry_text(&[0x3d, 0xd8, 0, 0]), None);
    // Windows would not read past the first NUL, so nothing may be added behind it.
    assert_eq!(registry_text(&registry_bytes("C:\\a\0b")), None);
    // A byte too many or too few would shift or lose a character.
    let whole = registry_bytes("C:\\bin");
    assert_eq!(registry_text(&whole[..whole.len() - 1]), None);
    assert_eq!(registry_text(b"X"), None);
}

/// A registry kept in a file in the temp folder. Only this process sees it.
struct OwnRegistry {
    key: HKEY,
    folder: std::path::PathBuf,
}

impl OwnRegistry {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("sm-path-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let file = HSTRING::from(folder.join("registry").as_os_str());
        let mut key = HKEY::default();
        // SAFETY: the name ends in NUL, and both live until the call returns.
        unsafe { RegLoadAppKeyW(&file, &mut key, KEY_ALL_ACCESS.0, 0, None) }
            .ok()
            .unwrap();
        Self { key, folder }
    }

    fn set(&self, kind: REG_VALUE_TYPE, value: &[u8]) {
        // SAFETY: the key is open, and the value is copied before the call returns.
        unsafe { RegSetValueExW(self.key, w!("Path"), None, kind, Some(value)) }
            .ok()
            .unwrap();
    }

    /// What PATH holds, and as what.
    fn get(&self) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let (mut kind, mut value, mut size) = (REG_NONE, vec![0u8; 4096], 4096u32);
        // SAFETY: the key is open, and `value` has the size Windows is told.
        let read = unsafe {
            RegQueryValueExW(
                self.key,
                w!("Path"),
                None,
                Some(&mut kind),
                Some(value.as_mut_ptr()),
                Some(&mut size),
            )
        };
        value.truncate(size as usize);
        read.is_ok().then_some((kind, value))
    }

    fn holds(&self, path: &str) -> bool {
        self.get() == Some((REG_EXPAND_SZ, registry_bytes(path)))
    }
}

impl Drop for OwnRegistry {
    fn drop(&mut self) {
        // SAFETY: opened by `new`, and closed only here.
        let _ = unsafe { RegCloseKey(self.key) };
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_folder_goes_into_path_once_and_out_again() {
    let r = OwnRegistry::new("entry");
    let dir = r"C:\Users\J\Programs\screen-mark";
    // No PATH yet.
    assert_eq!(remove_path_entry(r.key, dir), Ok(false));
    assert_eq!(r.get(), None);
    assert_eq!(add_path_entry(r.key, dir), Ok(true));
    assert!(r.holds(dir));

    r.set(
        REG_EXPAND_SZ,
        &registry_bytes(r"%USERPROFILE%\bin;D:\Tools;"),
    );
    assert_eq!(add_path_entry(r.key, dir), Ok(true));
    let both = format!(r"%USERPROFILE%\bin;D:\Tools;{dir}");
    assert!(r.holds(&both));
    assert_eq!(add_path_entry(r.key, &dir.to_uppercase()), Ok(false));
    assert!(r.holds(&both));

    assert_eq!(remove_path_entry(r.key, &dir.to_uppercase()), Ok(true));
    assert!(r.holds(r"%USERPROFILE%\bin;D:\Tools"));

    // Not there: nothing is written, not even to tidy up.
    r.set(REG_EXPAND_SZ, &registry_bytes(r"D:\Tools;;E:\bin;"));
    assert_eq!(remove_path_entry(r.key, dir), Ok(false));
    assert!(r.holds(r"D:\Tools;;E:\bin;"));

    // Windows expands no variables in a PATH of the plain type, and it stays that way.
    let plain = |path| Some((REG_SZ, registry_bytes(path)));
    r.set(REG_SZ, &registry_bytes(r"D:\100%\bin"));
    assert_eq!(add_path_entry(r.key, r"C:\new"), Ok(true));
    assert_eq!(r.get(), plain(r"D:\100%\bin;C:\new"));
    assert_eq!(remove_path_entry(r.key, r"C:\new"), Ok(true));
    assert_eq!(r.get(), plain(r"D:\100%\bin"));
}

#[test]
fn start_on_login_works_without_any_startup_entry() {
    // Like a user's registry after the last startup program is gone: no Run key at all.
    let r = OwnRegistry::new("startup");
    let exe = std::path::Path::new(r"C:\Users\J K\screen-mark.exe");
    assert!(!is_enabled_in(r.key));
    assert_eq!(set_enabled_in(r.key, false, None), Ok(()));
    assert!(!is_enabled_in(r.key));
    assert_eq!(set_enabled_in(r.key, true, Some(exe)), Ok(()));
    assert!(is_enabled_in(r.key));
    assert_eq!(set_enabled_in(r.key, false, None), Ok(()));
    assert!(!is_enabled_in(r.key));
}

#[test]
fn a_path_that_cant_be_read_is_never_replaced() {
    let r = OwnRegistry::new("unreadable");
    let before = registry_bytes(r"%USERPROFILE%\bin;D:\Tools");
    r.set(REG_EXPAND_SZ, &before);
    // The same key, opened by someone who may write its values but not read them.
    let mut write_only = HKEY::default();
    // SAFETY: the key is open, and the result outlives the call.
    unsafe { RegOpenKeyExW(r.key, PCWSTR::null(), None, KEY_SET_VALUE, &mut write_only) }
        .ok()
        .unwrap();
    let added = add_path_entry(write_only, r"C:\new");
    let removed = remove_path_entry(write_only, r"D:\Tools");
    // SAFETY: opened above, and not used again.
    let _ = unsafe { RegCloseKey(write_only) };
    assert!(added.unwrap_err().starts_with("Failed to read PATH"));
    assert!(removed.unwrap_err().starts_with("Failed to read PATH"));
    assert_eq!(r.get(), Some((REG_EXPAND_SZ, before)));

    // Nor is something that isn't text.
    let half_a_pair = [&registry_bytes("C:\\")[..6], &[0x3d, 0xd8, 0, 0]].concat();
    let of_another_kind = registry_bytes(r"D:\Tools");
    for (kind, value) in [(REG_BINARY, of_another_kind), (REG_EXPAND_SZ, half_a_pair)] {
        r.set(kind, &value);
        assert!(add_path_entry(r.key, r"C:\new").is_err());
        assert!(remove_path_entry(r.key, r"C:\new").is_err());
        assert_eq!(r.get(), Some((kind, value)));
    }
}
