/// Check whether screen-mark is configured to start on login.
pub fn is_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        is_enabled_in(windows::Win32::System::Registry::HKEY_CURRENT_USER)
    }
    #[cfg(target_os = "linux")]
    {
        is_enabled_linux()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

/// Enable or disable auto-start on login.
///
/// Uses `current_exe()` to determine which binary to register.
/// If you need to register a *different* path (e.g. during install),
/// use [`set_enabled_for`] instead.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    let exe = if enabled {
        Some(std::env::current_exe().map_err(|e| format!("Failed to find current exe: {e}"))?)
    } else {
        None
    };
    set_enabled_for(enabled, exe.as_deref())
}

/// Enable or disable auto-start, registering a specific exe path.
///
/// When `enabled` is true, `exe_path` must be `Some`.
pub fn set_enabled_for(enabled: bool, exe_path: Option<&std::path::Path>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let user = windows::Win32::System::Registry::HKEY_CURRENT_USER;
        set_enabled_in(user, enabled, exe_path)
    }
    #[cfg(target_os = "linux")]
    {
        set_enabled_linux(enabled, exe_path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (enabled, exe_path);
        Err("Auto-start is not supported on this platform".into())
    }
}

/// [`is_enabled`], in the registry under `root`.
#[cfg(target_os = "windows")]
pub fn is_enabled_in(root: windows::Win32::System::Registry::HKEY) -> bool {
    use windows::core::*;
    use windows::Win32::System::Registry::*;

    // SAFETY: the names are literals that end in NUL, `key` is used only once it is open, and it
    // is closed once.
    unsafe {
        let mut key = HKEY::default();
        let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        if RegOpenKeyExW(root, path, None, KEY_READ, &mut key).is_ok() {
            let new = RegQueryValueExW(key, w!("screen-mark"), None, None, None, None);
            // A 1.x (`HydroShot`) entry also counts; set_enabled replaces it.
            let old = RegQueryValueExW(key, w!("HydroShot"), None, None, None, None);
            let _ = RegCloseKey(key);
            new.is_ok() || old.is_ok()
        } else {
            false
        }
    }
}

/// [`set_enabled_for`], in the registry under `root`.
#[cfg(target_os = "windows")]
pub fn set_enabled_in(
    root: windows::Win32::System::Registry::HKEY,
    enabled: bool,
    exe_path: Option<&std::path::Path>,
) -> Result<(), String> {
    use crate::installer::registry_bytes;
    use windows::core::*;
    use windows::Win32::System::Registry::*;

    // SAFETY: the names are literals that end in NUL, `key` is used only once it is open, and the
    // value outlives the call that copies it.
    unsafe {
        let mut key = HKEY::default();
        let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        // The key isn't always there: Windows Installer deletes it with the last entry in it.
        RegCreateKeyExW(
            root,
            path,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
        .ok()
        .map_err(|e| e.to_string())?;

        if enabled {
            let exe = exe_path.ok_or("exe_path required when enabling autostart")?;
            // Quote the path: unquoted Run values containing spaces are parsed
            // CreateProcess-style (tries "C:\Users\First.exe" first).
            let value = registry_bytes(&format!("\"{}\"", exe.to_string_lossy()));
            RegSetValueExW(key, w!("screen-mark"), None, REG_SZ, Some(&value))
                .ok()
                .map_err(|e| e.to_string())?;
        } else {
            let _ = RegDeleteValueW(key, w!("screen-mark"));
        }
        // Either way, retire the 1.x entry so two copies never start.
        let _ = RegDeleteValueW(key, w!("HydroShot"));

        let _ = RegCloseKey(key);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn is_enabled_linux() -> bool {
    autostart_desktop_path().is_some_and(|p| p.exists())
        || legacy_autostart_desktop_path().is_some_and(|p| p.exists())
}

#[cfg(target_os = "linux")]
fn set_enabled_linux(enabled: bool, exe_path: Option<&std::path::Path>) -> Result<(), String> {
    let path = autostart_desktop_path().ok_or("Could not determine config directory")?;
    // Retire the 1.x entry so two copies never start.
    if let Some(old) = legacy_autostart_desktop_path() {
        let _ = std::fs::remove_file(old);
    }

    if enabled {
        let exe = exe_path.ok_or("exe_path required when enabling autostart")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Quote Exec so paths containing spaces survive desktop-entry parsing.
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=Screen Mark\nExec=\"{}\"\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        std::fs::write(&path, content).map_err(|e| e.to_string())
    } else {
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
fn autostart_desktop_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("autostart").join("screen-mark.desktop"))
}

#[cfg(target_os = "linux")]
fn legacy_autostart_desktop_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("autostart").join("hydroshot.desktop"))
}
