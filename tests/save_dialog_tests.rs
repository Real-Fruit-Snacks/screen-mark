//! Saving through the save dialog, with the dialog stood in for: a write
//! that fails never loses the capture.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use screen_mark::actions::save_as;
use screen_mark::toast::Kind;

static LOCK: Mutex<()> = Mutex::new(());

/// A throwaway `SCREEN_MARK_HOME` and a folder to save into.
struct Scratch {
    root: PathBuf,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("sm-save-as-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("saves")).unwrap();
        std::env::set_var("SCREEN_MARK_HOME", root.join("home"));
        Self {
            root,
            _guard: guard,
        }
    }

    fn save(&self, name: &str) -> PathBuf {
        self.root.join("saves").join(name)
    }

    fn history(&self) -> Vec<PathBuf> {
        screen_mark::history::list_history()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Too wide for WebP (16,383 a side), small in memory.
const W: u32 = 16_384;
const H: u32 = 2;

fn pixels(w: u32, h: u32) -> Vec<u8> {
    (0..w * h)
        .flat_map(|i| [(i % 251) as u8, (i / 3 % 256) as u8, 77, 255])
        .collect()
}

#[test]
fn a_format_that_cant_hold_the_capture_offers_png_again() {
    let s = Scratch::new("png-again");
    let px = pixels(W, H);
    let mut asked: Vec<Option<PathBuf>> = Vec::new();
    let spec = save_as(&px, W, H, false, None, None, |failed: Option<&Path>| {
        asked.push(failed.map(Path::to_path_buf));
        Some(match failed {
            None => s.save("wide.webp"),
            Some(_) => s.save("wide.png"),
        })
    })
    .expect("a popup");
    assert_eq!(asked, vec![None, Some(s.save("wide.webp"))]);
    assert_eq!((spec.kind, spec.title.as_str()), (Kind::Success, "Saved"));
    assert!(!s.save("wide.webp").exists(), "no empty WebP left behind");
    let back = image::open(s.save("wide.png")).unwrap().to_rgba8();
    assert_eq!(back.into_raw(), px);
    assert!(s.history().is_empty(), "History is off");
}

#[test]
fn cancelling_the_png_offer_says_nothing_was_saved_and_why() {
    let s = Scratch::new("cancel");
    let px = pixels(W, H);
    let spec = save_as(&px, W, H, false, None, None, |failed: Option<&Path>| {
        failed.is_none().then(|| s.save("wide.webp"))
    })
    .expect("a popup");
    assert_eq!((spec.kind, spec.title.as_str()), (Kind::Error, "Not saved"));
    assert!(
        spec.detail.contains("WebP holds at most"),
        "{}",
        spec.detail
    );
}

#[test]
fn with_history_on_a_failed_save_keeps_the_capture_there() {
    let s = Scratch::new("kept");
    let px = pixels(W, H);
    let mut calls = 0;
    let spec = save_as(&px, W, H, true, None, None, |_: Option<&Path>| {
        calls += 1;
        Some(s.save("wide.webp"))
    })
    .expect("a popup");
    assert_eq!(calls, 1, "History keeps it; no second dialog");
    assert_eq!(spec.kind, Kind::Error);
    assert!(spec.title.contains("History"), "{}", spec.title);
    let kept = s.history();
    assert_eq!(kept.len(), 1);
    let back = image::open(&kept[0]).unwrap().to_rgba8();
    assert_eq!(back.dimensions(), (W, H));
    assert_eq!(back.into_raw(), px);
}

#[test]
fn a_capture_saved_as_jpeg_is_kept_in_history_as_a_png() {
    let s = Scratch::new("jpeg");
    let (w, h) = (40, 30);
    let px = pixels(w, h);
    let spec = save_as(&px, w, h, true, None, None, |_: Option<&Path>| {
        Some(s.save("shot.jpg"))
    })
    .expect("a popup");
    assert_eq!(spec.kind, Kind::Success);
    assert!(spec.thumb.is_some());
    let kept = s.history();
    assert_eq!(kept.len(), 1);
    let bytes = std::fs::read(&kept[0]).unwrap();
    assert_eq!(
        image::guess_format(&bytes).unwrap(),
        image::ImageFormat::Png
    );
    assert_eq!(
        image::load_from_memory(&bytes)
            .unwrap()
            .to_rgba8()
            .into_raw(),
        px
    );
}

#[test]
fn cancelling_the_dialog_does_nothing() {
    let s = Scratch::new("cancel-first");
    let px = pixels(8, 8);
    assert!(save_as(&px, 8, 8, true, None, None, |_: Option<&Path>| None).is_none());
    assert!(s.history().is_empty());
}

#[test]
fn a_signed_save_is_signed_and_history_keeps_the_signed_file() {
    use screen_mark::signing::{verify_file, Request, Source, Verdict};
    let s = Scratch::new("signed");
    let (w, h) = (40, 30);
    let px = pixels(w, h);
    let request = Request::whole(Source::Screen, w, h);

    let spec = save_as(&px, w, h, true, None, Some(&request), |_: Option<&Path>| {
        Some(s.save("shot.png"))
    })
    .expect("a popup");
    assert_eq!((spec.kind, spec.title.as_str()), (Kind::Success, "Saved"));
    let saved = s.save("shot.png");
    assert!(
        matches!(verify_file(&saved, &[]).unwrap(), Verdict::Valid { .. }),
        "the saved PNG is signed"
    );
    let kept = s.history();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        std::fs::read(&kept[0]).unwrap(),
        std::fs::read(&saved).unwrap(),
        "History keeps the signed file as it is"
    );

    // JPEG is never signed, and the popup says so.
    let spec = save_as(
        &px,
        w,
        h,
        false,
        None,
        Some(&request),
        |_: Option<&Path>| Some(s.save("shot.jpg")),
    )
    .expect("a popup");
    assert_eq!(spec.title, "Saved, not signed");
}
