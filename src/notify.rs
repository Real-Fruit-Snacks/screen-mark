//! System notifications (Windows notification centre / freedesktop).
//!
//! On Windows a toast needs an AppUserModelID the shell knows about. Without
//! one, notify-rust sends toasts as "Windows PowerShell", which is what 2.0
//! did. An unpackaged app can make its ID known by writing
//! `HKCU\Software\Classes\AppUserModelId\<id>` with a display name and icon;
//! that is what `register_app_id` does (and `unregister_app_id` undoes on
//! uninstall).

/// The AppUserModelID screen-mark uses for its process and its toasts.
pub const APP_ID: &str = "RealFruitSnacks.screen-mark";

fn icon_path() -> Option<std::path::PathBuf> {
    let home = crate::config::home_override()
        .or_else(|| dirs::data_local_dir().map(|d| d.join("screen-mark")))?;
    Some(home.join("notify-icon.png"))
}

/// Both system notification services need a file. Refresh old installs once
/// and let notifications work without artwork on a read-only filesystem.
fn notification_icon() -> Option<std::path::PathBuf> {
    let path = icon_path()?;
    let current = include_bytes!("../assets/icon.png").as_slice();
    if std::fs::read(&path).ok().as_deref() != Some(current) {
        std::fs::create_dir_all(path.parent()?).ok()?;
        std::fs::write(&path, current).ok()?;
    }
    Some(path)
}

/// Show a system notification. Errors are logged, not returned: a missing
/// notification daemon must never break a capture.
pub fn system(title: &str, body: &str) {
    let mut n = notify_rust::Notification::new();
    n.summary(title).body(body).timeout(4000);
    #[cfg(target_os = "windows")]
    {
        if app_id_registered() {
            n.app_id(APP_ID);
        }
    }
    #[cfg(target_os = "linux")]
    {
        n.appname("Screen Mark");
        if let Some(path) = notification_icon() {
            n.icon(&path.to_string_lossy());
        }
    }
    if let Err(e) = n.show() {
        tracing::warn!("System notification failed: {e}");
    }
}

/// Make the app ID known to Windows so toasts show "Screen Mark" and its icon.
/// Safe to call on every start.
pub fn register_app_id() {
    #[cfg(target_os = "windows")]
    win::register();
}

/// Remove what `register_app_id` wrote (uninstall).
pub fn unregister_app_id() {
    #[cfg(target_os = "windows")]
    win::unregister();
}

#[cfg(target_os = "windows")]
fn app_id_registered() -> bool {
    win::is_registered()
}

#[cfg(target_os = "windows")]
mod win {
    use super::APP_ID;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    fn key_path() -> String {
        format!("Software\\Classes\\AppUserModelId\\{APP_ID}")
    }

    fn set_string(key: HKEY, name: &str, value: &str) {
        let value = crate::installer::registry_bytes(value);
        let name = HSTRING::from(name);
        // SAFETY: `key` is open, and the name and the value live until the call returns.
        let _ = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&value)) };
    }

    pub fn register() {
        let icon = super::notification_icon();
        let sub = HSTRING::from(key_path());
        let mut key = HKEY::default();
        // SAFETY: `sub` ends in NUL, and both it and `key` live until the call returns.
        let ok = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut key,
                None,
            )
        };
        if ok.is_err() {
            tracing::warn!("Could not register notification app id: {ok:?}");
            return;
        }
        set_string(key, "DisplayName", "Screen Mark");
        if let Some(path) = icon {
            set_string(key, "IconUri", &path.to_string_lossy());
        }
        // SAFETY: opened above, and not used again.
        let _ = unsafe { RegCloseKey(key) };
    }

    pub fn is_registered() -> bool {
        let sub = HSTRING::from(key_path());
        let mut key = HKEY::default();
        // SAFETY: `sub` ends in NUL, and both it and `key` live until the call returns.
        let ok = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub.as_ptr()),
                None,
                KEY_READ,
                &mut key,
            )
        };
        if ok.is_ok() {
            // SAFETY: opened above, and not used again.
            let _ = unsafe { RegCloseKey(key) };
            true
        } else {
            false
        }
    }

    pub fn unregister() {
        let sub = HSTRING::from(key_path());
        // SAFETY: `sub` ends in NUL and lives until the call returns.
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr())) };
        if let Some(path) = super::icon_path() {
            let _ = std::fs::remove_file(path);
        }
    }
}
