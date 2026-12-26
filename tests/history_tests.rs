use std::fs;
use std::sync::Mutex;
use std::time::Duration;

use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::{self, Editable};
use screen_mark::tools::{Annotation, ShapeStyle};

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

/// Start from an empty history folder.
fn empty_history() -> std::path::PathBuf {
    assert!(require_config_dir());
    let dir = screen_mark::history::history_dir().unwrap();
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 6x4 capture with one box on it.
fn marked_up() -> Editable {
    Editable {
        pixels: (0..6 * 4u8)
            .flat_map(|i| [i * 9, 200 - i, i, 255])
            .collect(),
        width: 6,
        height: 4,
        annotations: vec![Annotation::Rectangle {
            top_left: Point::new(2.0, 1.0),
            size: Size::new(2.0, 2.0),
            color: Color::red(),
            thickness: 1.0,
            style: ShapeStyle::Outline,
        }],
        anchors: None,
    }
}

#[test]
fn damaged_markup_opens_the_saved_picture_instead() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    empty_history();
    let kept = marked_up();
    // The saved picture differs from the clean one the markup holds.
    let saved: Vec<u8> = kept.pixels.iter().map(|p| p / 2 + 100).collect();
    let png = history::save_to_history(&saved, 6, 4).unwrap();
    history::write_markup(&png, &kept).unwrap();
    assert_eq!(history::load_editable(&png).unwrap(), kept);

    let markup = history::markup_path(&png);
    let good = fs::read_to_string(&markup).unwrap();
    let json: serde_json::Value = serde_json::from_str(&good).unwrap();
    let with = |key: &str, value: serde_json::Value| {
        let mut changed = json.clone();
        changed[key] = value;
        changed.to_string()
    };
    for (what, text) in [
        ("empty", String::new()),
        ("cut short", good[..good.len() / 2].to_string()),
        ("not markup", "[1, 2, 3]".to_string()),
        ("from a later version", with("version", 2.into())),
        ("an image that isn't base64", with("image", "*".into())),
        ("an image that isn't a PNG", with("image", "AAAA".into())),
        ("the wrong size", with("width", 7.into())),
        ("an unknown mark", with("annotations", "Sparkles".into())),
    ] {
        fs::write(&markup, &text).unwrap();
        let opened = history::load_editable(&png).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(opened.pixels, saved, "{what}");
        assert_eq!((opened.width, opened.height), (6, 4), "{what}");
        assert!(opened.annotations.is_empty(), "{what}");
        // Left as it is: a later version may still read it.
        assert_eq!(fs::read_to_string(&markup).unwrap(), text, "{what}");
    }

    // Without the picture there is nothing to open, and that is said.
    fs::remove_file(&png).unwrap();
    let error = history::load_editable(&png).unwrap_err();
    assert!(error.starts_with("Couldn't open "), "{error}");
}

#[test]
fn an_image_that_doesnt_match_its_size_is_refused() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    let dir = empty_history();
    for (pixels, w, h) in [(vec![0u8; 15], 2, 2), (vec![], 0, 5), (vec![0; 64], 4, 0)] {
        assert!(history::save_to_history(&pixels, w, h).is_err());
    }
    assert_eq!(
        fs::read_dir(dir).unwrap().count(),
        0,
        "nothing half written"
    );
}

#[test]
fn deleting_a_capture_takes_its_markup_and_reports_a_failure() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    let dir = empty_history();
    let kept = marked_up();
    let png = history::save_to_history(&kept.pixels, 6, 4).unwrap();
    history::write_markup(&png, &kept).unwrap();
    history::delete_entry(&png).unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    // Already gone is what was asked for.
    history::delete_entry(&png).unwrap();

    // A folder of that name can't be deleted as a file.
    fs::create_dir(&png).unwrap();
    let error = history::delete_entry(&png).unwrap_err();
    assert!(error.starts_with("Couldn't delete "), "{error}");
    // The next test may save under the same name, the time.
    fs::remove_dir(&png).unwrap();
}

#[test]
fn clearing_history_leaves_other_files_alone() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    let dir = empty_history();
    let kept = marked_up();
    for name in ["1.png", "2.png"] {
        let png = dir.join(name);
        fs::write(&png, b"a capture").unwrap();
        history::write_markup(&png, &kept).unwrap();
    }
    fs::write(dir.join("notes.txt"), "mine").unwrap();
    assert_eq!(history::clear_history(), 2);
    let left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["notes.txt"]);
}

#[test]
fn a_new_capture_drops_the_oldest_and_markup_without_a_capture() {
    let _lock = HISTORY_LOCK.lock().unwrap();
    let dir = empty_history();
    let kept = marked_up();
    // Twenty captures from long ago, 1000 the oldest, all with markup.
    for n in 1000..1020 {
        let png = dir.join(format!("{n}.png"));
        fs::write(&png, b"a capture").unwrap();
        history::write_markup(&png, &kept).unwrap();
    }
    let orphan = history::markup_path(&dir.join("999.png"));
    fs::write(&orphan, "{}").unwrap();

    let new = history::save_to_history(&kept.pixels, 6, 4).unwrap();
    let listed = history::list_history();
    assert_eq!(listed.len(), 20);
    assert_eq!(listed[0], new);
    assert_eq!(listed[19], dir.join("1001.png"));
    assert!(!dir.join("1000.png").exists());
    assert!(!history::markup_path(&dir.join("1000.png")).exists());
    assert!(history::has_markup(&dir.join("1001.png")));
    assert!(!orphan.exists());
}
