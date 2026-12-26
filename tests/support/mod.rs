//! Shared by the test files that run a stand-in Tesseract
//! (`fake_tesseract.rs`, beside this file). Each test file that says
//! `mod support;` builds its own copy.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use screen_mark::ocr::tesseract::{Tesseract, DEFAULT_LANGUAGE};

/// This test file's own folder under `target/tmp`.
fn scratch() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(env!("CARGO_CRATE_NAME"))
}

/// The stand-in Tesseract, compiled once for this test run with the rustc
/// beside the cargo running the tests.
pub fn fake_tesseract() -> &'static Path {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| {
        let dir = scratch().join("fake-tesseract");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(format!("tesseract{}", std::env::consts::EXE_SUFFIX));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_tesseract.rs");
        let beside_cargo = Path::new(env!("CARGO"))
            .with_file_name(format!("rustc{}", std::env::consts::EXE_SUFFIX));
        let rustc = if beside_cargo.exists() {
            beside_cargo
        } else {
            PathBuf::from("rustc")
        };
        let out = Command::new(&rustc)
            .args(["--edition", "2021", "-C", "opt-level=1", "-o"])
            .arg(&exe)
            .arg(&source)
            .output()
            .expect("rustc runs");
        assert!(
            out.status.success(),
            "the stand-in builds:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        exe
    })
}

/// A new, empty folder for one test.
pub fn folder(tag: &str) -> PathBuf {
    let dir = scratch().join("folders").join(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The stand-in in mode `mode` (see `fake_tesseract.rs`), run in a new,
/// empty folder.
pub fn tesseract(mode: &str, tag: &str) -> Tesseract {
    let dir = folder(tag);
    Tesseract {
        program: with_mode(mode, tag),
        dir,
        language: DEFAULT_LANGUAGE.to_string(),
        timeout: Duration::from_secs(60),
    }
}

/// A copy of the stand-in that runs in `mode`. Tests run at once, so the
/// mode can't be one environment variable for the whole process: it goes
/// in `mode.txt` beside the copy, which reads it from there.
fn with_mode(mode: &str, tag: &str) -> PathBuf {
    let dir = scratch().join("programs").join(tag);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(format!("tesseract{}", std::env::consts::EXE_SUFFIX));
    // A link where the file system has them. Linux won't start a file that is
    // open for writing, and a program that another test starts at this moment
    // would hold a fresh copy open.
    let _ = std::fs::remove_file(&exe);
    if std::fs::hard_link(fake_tesseract(), &exe).is_err() {
        std::fs::copy(fake_tesseract(), &exe).unwrap();
    }
    std::fs::write(dir.join("mode.txt"), mode).unwrap();
    exe
}

/// Give a stand-in in `words` mode the words it prints:
/// `(text, left, top, width, height)`, all on one line.
pub fn say(t: &Tesseract, words: &[(&str, u32, u32, u32, u32)]) {
    let spec: Vec<String> = words
        .iter()
        .map(|(text, x, y, w, h)| format!("{text},{x},{y},{w},{h}"))
        .collect();
    std::fs::write(t.program.with_file_name("words.txt"), spec.join(";")).unwrap();
}
