use std::fs;
use std::sync::Mutex;
use std::time::Duration;

/// Skip history tests if no config directory is available (e.g., headless CI).
/// Every test runs against a throwaway SCREEN_MARK_HOME, never the real
/// history (which these tests fill and prune).
fn require_config_dir() -> bool {
    let home = std::env::temp_dir().join(format!("sm-history-tests-{}", std::process::id()));
    std::env::set_var("SCREEN_MARK_HOME", &home);
    screen_mark::history::history_dir().is_some()
}

/// Mutex to serialize history tests that share the same directory.
static HISTORY_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn save_creates_file_in_history_dir() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    if !require_config_dir() {
        eprintln!("Skipping: no config directory available");
        return;
    }
    let pixels: Vec<u8> = vec![255, 0, 0, 255]; // 1x1 red pixel
    let result = screen_mark::history::save_to_history(&pixels, 1, 1);
    assert!(result.is_ok(), "save_to_history should succeed");
    let path = result.unwrap();
    assert!(path.exists(), "Saved file should exist on disk");
    assert_eq!(
        path.extension().and_then(|e| e.to_str()),
        Some("png"),
        "Should be a .png file"
    );
    let _ = fs::remove_file(&path);
}

#[test]
fn list_history_returns_entries_sorted_newest_first() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    if !require_config_dir() {
        eprintln!("Skipping: no config directory available");
        return;
    }
    let pixels: Vec<u8> = vec![0, 0, 255, 255]; // 1x1 blue pixel

    let path1 = screen_mark::history::save_to_history(&pixels, 1, 1).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path2 = screen_mark::history::save_to_history(&pixels, 1, 1).unwrap();

    let entries = screen_mark::history::list_history();
    assert!(entries.len() >= 2, "Should have at least 2 entries");

    assert_eq!(
        entries[0].file_name(),
        path2.file_name(),
        "First entry should be newest"
    );

    let _ = fs::remove_file(&path1);
    let _ = fs::remove_file(&path2);
}

#[test]
fn prune_keeps_only_max_entries() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    if !require_config_dir() {
        eprintln!("Skipping: no config directory available");
        return;
    }
    let pixels: Vec<u8> = vec![0, 255, 0, 255]; // 1x1 green pixel
    let mut paths = vec![];

    for _ in 0..22 {
        if let Ok(p) = screen_mark::history::save_to_history(&pixels, 1, 1) {
            paths.push(p);
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let entries = screen_mark::history::list_history();
    assert!(
        entries.len() <= 20,
        "History should be pruned to at most 20, got {}",
        entries.len()
    );

    for p in &paths {
        let _ = fs::remove_file(p);
    }
    for e in &entries {
        let _ = fs::remove_file(e);
    }
}

#[test]
fn a_capture_saved_in_any_format_goes_into_history_as_a_real_png() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    if !require_config_dir() {
        eprintln!("Skipping: no config directory available");
        return;
    }
    let (w, h) = (12u32, 9u32);
    let pixels: Vec<u8> = (0..w * h)
        .flat_map(|i| [(i * 17 % 256) as u8, (i * 5) as u8, 200 - i as u8, 255])
        .collect();
    let dir = std::env::temp_dir().join(format!("sm-history-formats-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for ext in ["png", "jpg", "webp", "bmp"] {
        let saved = dir.join(format!("shot.{ext}"));
        screen_mark::export::write_image(&saved, &pixels, w, h, None).unwrap();
        let kept = screen_mark::history::save_to_history_from_file(&saved, &pixels, w, h).unwrap();
        let bytes = fs::read(&kept).unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Png,
            "{ext}: History holds a PNG"
        );
        // The pixels themselves, not JPEG's version of them.
        let back = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(back.into_raw(), pixels, "{ext}");
        // It opens to mark up again.
        let editable = screen_mark::history::load_editable(&kept).unwrap();
        assert_eq!((editable.width, editable.height), (w, h), "{ext}");
        if ext == "png" {
            // A PNG is copied as it was saved, not encoded again.
            assert_eq!(bytes, fs::read(&saved).unwrap());
        }
        let _ = fs::remove_file(&kept);
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = fs::remove_dir_all(&dir);
}
