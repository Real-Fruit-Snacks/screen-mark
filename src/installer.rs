use std::path::PathBuf;

#[cfg(target_os = "windows")]
use windows::Win32::System::Registry::{HKEY, REG_EXPAND_SZ, REG_VALUE_TYPE};

/// Show a Windows message box (no-op on other platforms).
#[cfg(target_os = "windows")]
fn message_box(title: &str, msg: &str, error: bool) {
    use windows::core::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    let wide_title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_msg: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    let flags = if error {
        MB_OK | MB_ICONERROR
    } else {
        MB_OK | MB_ICONINFORMATION
    };
    // SAFETY: both strings end in NUL and live until the box closes.
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(wide_msg.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            flags,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn message_box(_title: &str, _msg: &str, _error: bool) {}

/// Show an error message box (public so main.rs can use it for install/uninstall errors).
pub fn show_error(msg: &str) {
    eprintln!("{msg}");
    message_box("Screen Mark - Error", msg, true);
}

/// Return the install directory: %LocalAppData%\screen-mark
fn install_dir() -> Result<PathBuf, String> {
    dirs::data_local_dir()
        .map(|d| d.join("screen-mark"))
        .ok_or_else(|| "Could not determine LocalAppData directory".into())
}

/// Return the installed exe path
fn installed_exe() -> Result<PathBuf, String> {
    Ok(install_dir()?.join("screen-mark.exe"))
}

/// Return the Start Menu shortcut directory
#[cfg(target_os = "windows")]
fn start_menu_dir() -> Result<PathBuf, String> {
    dirs::data_dir()
        .map(|d| {
            d.join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("screen-mark")
        })
        .ok_or_else(|| "Could not determine Start Menu directory".into())
}

/// Returns true if the current exe is NOT running from the install location.
///
/// Always false on non-Windows platforms and in debug builds, so `cargo run`
/// never triggers the self-installer on a development machine.
pub fn needs_install() -> bool {
    if cfg!(not(target_os = "windows")) || cfg!(debug_assertions) {
        return false;
    }
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    let Ok(dest) = installed_exe() else {
        return false;
    };
    // Compare canonical paths — if they match, we're already installed.
    // Strip \\?\ UNC prefix that canonicalize adds on Windows for consistent comparison.
    let canonical_current = std::fs::canonicalize(&current).unwrap_or(current);
    let canonical_dest = std::fs::canonicalize(&dest).unwrap_or(dest);
    let strip_prefix = |p: PathBuf| -> PathBuf {
        let s = p.to_string_lossy();
        match s.strip_prefix(r"\\?\") {
            Some(stripped) => PathBuf::from(stripped),
            None => p,
        }
    };
    strip_prefix(canonical_current) != strip_prefix(canonical_dest)
}

/// Ask the user whether screen-mark should install itself. Returns true only on
/// an explicit Yes — never installs silently.
#[cfg(target_os = "windows")]
pub fn confirm_install() -> bool {
    use windows::core::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    let msg = "Install Screen Mark?\n\n\
               This copies the app to %LocalAppData%\\screen-mark, adds a Start Menu \
               shortcut, adds it to your PATH, and starts it on login.\n\n\
               Choose No to run it from the current location instead.";
    let wide_title: Vec<u16> = "Screen Mark Setup"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let wide_msg: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: both strings end in NUL and live until the box closes.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wide_msg.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }
}

#[cfg(not(target_os = "windows"))]
pub fn confirm_install() -> bool {
    false
}

/// Terminate any running screen-mark processes so we can overwrite the installed exe.
#[cfg(target_os = "windows")]
fn kill_running_instances() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let current_pid = std::process::id();
    let _ = std::process::Command::new("taskkill")
        .args([
            "/F",
            "/IM",
            "screen-mark.exe",
            "/FI",
            &format!("PID ne {}", current_pid),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    // Give the OS a moment to release file locks
    std::thread::sleep(std::time::Duration::from_millis(500));
}

pub fn install() -> Result<(), String> {
    #[cfg(not(target_os = "windows"))]
    {
        Err(
            "Self-install is only supported on Windows. On Linux, copy the binary \
             somewhere on your PATH (e.g. ~/.local/bin) instead."
                .to_string(),
        )
    }

    #[cfg(target_os = "windows")]
    {
        let source =
            std::env::current_exe().map_err(|e| format!("Failed to find current exe: {e}"))?;
        let dest_dir = install_dir()?;
        let dest_exe = installed_exe()?;

        // Don't re-install over ourselves
        if let Ok(canonical_src) = std::fs::canonicalize(&source) {
            if let Ok(canonical_dst) = std::fs::canonicalize(&dest_exe) {
                if canonical_src == canonical_dst {
                    println!("Screen Mark is already installed at {}", dest_exe.display());
                    return Ok(());
                }
            }
        }

        // Windows may not let PATH be read. Find out before anything is changed.
        let environment = EnvironmentKey::open()?;

        // 1. Copy exe to install dir
        std::fs::create_dir_all(&dest_dir)
            .map_err(|e| format!("Failed to create {}: {e}", dest_dir.display()))?;

        // Kill any running screen-mark so we can overwrite the exe
        kill_running_instances();

        // Try direct copy first; if it fails (exe still locked), rename old and copy
        if std::fs::copy(&source, &dest_exe).is_err() {
            let old = dest_dir.join("screen-mark.old.exe");
            let _ = std::fs::remove_file(&old);
            if dest_exe.exists() {
                std::fs::rename(&dest_exe, &old)
                    .map_err(|e| format!("Failed to replace running exe: {e}"))?;
            }
            std::fs::copy(&source, &dest_exe).map_err(|e| format!("Failed to copy exe: {e}"))?;
            // Clean up old exe (schedule for reboot if still locked)
            if std::fs::remove_file(&old).is_err() {
                schedule_delete_on_reboot(&old);
            }
        }
        println!("Installed to {}", dest_exe.display());

        // 2. Create Start Menu shortcut via PowerShell
        create_shortcut(&dest_exe)?;

        // 3. Add to user PATH via registry
        add_to_path(&environment, &dest_dir)?;

        // 4. Register autostart (use the *installed* path, not current_exe)
        let startup = match crate::autostart::set_enabled_for(true, Some(&dest_exe)) {
            Ok(()) => "Screen Mark will start when you sign in.",
            Err(e) => {
                eprintln!("[!] Could not set autostart: {e}");
                "Automatic start could not be enabled. Try again in Settings."
            }
        };

        let msg = format!(
            "Screen Mark is installed.\n\n\
             Installed in {}\n\n\
             Open Screen Mark from the Start menu or run 'screen-mark' in a new terminal.\n\n\
             {startup}",
            dest_exe.display()
        );
        println!("{msg}");
        message_box("Screen Mark", &msg, false);

        // 5. Launch the installed copy
        let _ = std::process::Command::new(&dest_exe).spawn();

        Ok(())
    }
}

pub fn uninstall() -> Result<(), String> {
    #[cfg(not(target_os = "windows"))]
    {
        Err("Self-uninstall is only supported on Windows.".to_string())
    }

    #[cfg(target_os = "windows")]
    {
        // 1. Remove autostart and the notification app id
        let _ = crate::autostart::set_enabled(false);
        crate::notify::unregister_app_id();

        // 2. Remove from PATH. One that can't be read stays as it is, and the rest still goes.
        let dest_dir = install_dir()?;
        let path_left = remove_from_path(&dest_dir).err().map(|e| {
            eprintln!("[!] {e}");
            format!(
                "\n\n{e}. If {} is in your PATH, remove it by hand.",
                dest_dir.display()
            )
        });

        // 3. Remove Start Menu shortcut
        let sm_dir = start_menu_dir()?;
        if sm_dir.exists() {
            let _ = std::fs::remove_dir_all(&sm_dir);
            println!("Removed Start Menu shortcut");
        }

        // 4. Remove installed exe (schedule deletion since we may be running from it)
        let dest_exe = installed_exe()?;
        if dest_exe.exists() {
            // Try direct removal first; if it fails (file in use), schedule for next reboot
            if std::fs::remove_file(&dest_exe).is_err() {
                schedule_delete_on_reboot(&dest_exe);
                println!("Exe is in use; will be removed on next reboot");
            } else {
                println!("Removed {}", dest_exe.display());
            }
        }

        // Try to remove the install dir if empty
        let _ = std::fs::remove_dir(&dest_dir);

        let msg = format!(
            "Screen Mark has been uninstalled.{}",
            path_left.unwrap_or_default()
        );
        println!("{msg}");
        message_box("Screen Mark", &msg, false);
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn create_shortcut(exe_path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let sm_dir = start_menu_dir()?;
    std::fs::create_dir_all(&sm_dir)
        .map_err(|e| format!("Failed to create Start Menu dir: {e}"))?;

    let lnk_path = sm_dir.join("screen-mark.lnk");
    let exe_str = exe_path.to_string_lossy();
    let lnk_str = lnk_path.to_string_lossy();

    let ps_script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut('{}'); \
         $s.TargetPath = '{}'; \
         $s.Description = 'Screenshot capture and annotation tool'; \
         $s.Save()",
        lnk_str.replace('\'', "''"),
        exe_str.replace('\'', "''"),
    );

    // Use -EncodedCommand to avoid shell metacharacter injection
    let utf16: Vec<u8> = ps_script
        .encode_utf16()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    let encoded = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(&utf16)
    };

    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-EncodedCommand", &encoded])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to run PowerShell: {e}"))?;

    if status.status.success() {
        println!("Created Start Menu shortcut");
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&status.stderr);
        Err(format!("Failed to create shortcut: {stderr}"))
    }
}

/// Tell a window that the user's environment variables have changed. Explorer
/// reads them again then, so a terminal opened afterwards has the new PATH.
///
/// The message carries a pointer to text, so it has to be sent and waited
/// for: Windows refuses to post it (ERROR_MESSAGE_SYNC_ONLY).
#[cfg(target_os = "windows")]
pub fn announce_environment_change(
    window: windows::Win32::Foundation::HWND,
) -> windows::core::Result<()> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;
    let what = windows::core::w!("Environment");
    // SAFETY: `what` is a static string, and the call returns only once the
    // window has handled the message or 5 seconds have passed.
    let answered = unsafe {
        SendMessageTimeoutW(
            window,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(what.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            5000,
            None,
        )
    };
    if answered.0 == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

/// `announce_environment_change` to every window on the desktop.
#[cfg(target_os = "windows")]
fn broadcast_environment_change() {
    use windows::Win32::UI::WindowsAndMessaging::HWND_BROADCAST;
    if let Err(e) = announce_environment_change(HWND_BROADCAST) {
        eprintln!("[!] Could not announce the new PATH: {e}. It applies after you sign in again.");
    }
}

/// Text as the registry keeps it: UTF-16 with a NUL at the end.
#[cfg(target_os = "windows")]
pub fn registry_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The text in a registry value, or `None` when it isn't UTF-16 or has a NUL
/// in the middle, where Windows stops reading. The one at the end can be missing.
#[cfg(target_os = "windows")]
pub fn registry_text(value: &[u8]) -> Option<String> {
    let (units, half) = value.as_chunks::<2>();
    if !half.is_empty() {
        return None;
    }
    let wide: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    let text = String::from_utf16(&wide).ok()?;
    let text = text.trim_end_matches('\0');
    (!text.contains('\0')).then(|| text.to_string())
}

/// The registry key that holds the user's environment variables, with a PATH
/// that can be read or none at all.
#[cfg(target_os = "windows")]
struct EnvironmentKey(HKEY);

#[cfg(target_os = "windows")]
impl EnvironmentKey {
    fn open() -> Result<Self, String> {
        use windows::core::w;
        use windows::Win32::System::Registry::*;

        let mut key = HKEY::default();
        // SAFETY: the name is a literal that ends in NUL, and `key` outlives the call.
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Environment"),
                None,
                KEY_READ | KEY_WRITE,
                &mut key,
            )
        }
        .ok()
        .map_err(|e| format!("Failed to open Environment key: {e}"))?;
        let opened = Self(key);
        read_path(opened.0)?;
        Ok(opened)
    }
}

#[cfg(target_os = "windows")]
impl Drop for EnvironmentKey {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, and closed only here.
        let _ = unsafe { windows::Win32::System::Registry::RegCloseKey(self.0) };
    }
}

/// The PATH kept in `key` and its type, or `None` when there is none yet. Any
/// other reason for not getting it is an error: taken for an empty PATH, it
/// would be replaced by one that holds nothing but Screen Mark.
#[cfg(target_os = "windows")]
fn read_path(key: HKEY) -> Result<Option<(REG_VALUE_TYPE, String)>, String> {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::*;

    let failed = |e: windows::core::Error| format!("Failed to read PATH: {e}");
    let mut size: u32 = 0;
    let mut kind = REG_NONE;
    // SAFETY: the name is a literal that ends in NUL, and both results outlive the call.
    let asked = unsafe {
        RegQueryValueExW(
            key,
            w!("Path"),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    if asked == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    asked.ok().map_err(failed)?;
    let mut value = vec![0u8; size as usize];
    // The type comes with the text it belongs to: another program can change both in between.
    // SAFETY: as above, and `value` has the size Windows is told.
    unsafe {
        RegQueryValueExW(
            key,
            w!("Path"),
            None,
            Some(&mut kind),
            Some(value.as_mut_ptr()),
            Some(&mut size),
        )
    }
    .ok()
    .map_err(failed)?;
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return Err("Failed to read PATH: it is not text".into());
    }
    value.truncate(size as usize);
    let text = registry_text(&value).ok_or("Failed to read PATH: it is not text")?;
    Ok(Some((kind, text)))
}

#[cfg(target_os = "windows")]
fn write_path(key: HKEY, kind: REG_VALUE_TYPE, path: &str) -> Result<(), String> {
    use windows::core::w;
    use windows::Win32::System::Registry::RegSetValueExW;

    let value = registry_bytes(path);
    // SAFETY: the name is a literal that ends in NUL, and `value` outlives the call that copies it.
    unsafe { RegSetValueExW(key, w!("Path"), None, kind, Some(&value)) }
        .ok()
        .map_err(|e| format!("Failed to update PATH: {e}"))
}

/// Put `dir` at the end of the PATH kept in `key`. False when it is there
/// already.
#[cfg(target_os = "windows")]
pub fn add_path_entry(key: HKEY, dir: &str) -> Result<bool, String> {
    let (kind, current) = read_path(key)?.unwrap_or((REG_EXPAND_SZ, String::new()));
    let lower_dir = dir.to_lowercase();
    if current
        .split(';')
        .any(|p| p.trim().to_lowercase() == lower_dir)
    {
        return Ok(false);
    }
    let new_path = if current.is_empty() {
        dir.to_string()
    } else {
        format!("{};{}", current.trim_end_matches(';'), dir)
    };
    write_path(key, kind, &new_path)?;
    Ok(true)
}

/// Take `dir` out of the PATH kept in `key`. False when it isn't there, and
/// then nothing is written.
#[cfg(target_os = "windows")]
pub fn remove_path_entry(key: HKEY, dir: &str) -> Result<bool, String> {
    let Some((kind, current)) = read_path(key)? else {
        return Ok(false);
    };
    let lower_dir = dir.to_lowercase();
    let is_dir = |p: &&str| p.trim().to_lowercase() == lower_dir;
    if !current.split(';').any(|p| is_dir(&p)) {
        return Ok(false);
    }
    let left: Vec<&str> = current
        .split(';')
        .filter(|p| !p.trim().is_empty() && !is_dir(p))
        .collect();
    write_path(key, kind, &left.join(";"))?;
    Ok(true)
}

#[cfg(target_os = "windows")]
fn add_to_path(environment: &EnvironmentKey, dir: &std::path::Path) -> Result<(), String> {
    if add_path_entry(environment.0, &dir.to_string_lossy())? {
        broadcast_environment_change();
        println!("Added to user PATH");
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn remove_from_path(dir: &std::path::Path) -> Result<(), String> {
    let environment = EnvironmentKey::open()?;
    if remove_path_entry(environment.0, &dir.to_string_lossy())? {
        broadcast_environment_change();
        println!("Removed from user PATH");
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn schedule_delete_on_reboot(path: &std::path::Path) {
    use windows::core::*;
    use windows::Win32::Storage::FileSystem::*;

    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` ends in NUL and lives until the call returns.
    unsafe {
        let result = MoveFileExW(
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        );
        if result.is_err() {
            eprintln!(
                "Warning: could not schedule {} for deletion on reboot (requires admin)",
                path.display()
            );
        }
    }
}
