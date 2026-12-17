//! Linux OCR through a system Tesseract: what it is given, how its TSV is
//! read, and how the program is run. There is no Tesseract here, so the
//! process tests run a stand-in (`tests/support/fake_tesseract.rs`), built
//! with the same rustc, on every platform.

mod support;

use std::time::{Duration, Instant};

use screen_mark::ocr::tesseract::{
    arguments, failure, find, language_from, parse_tsv, ppm, run, RunError, NOT_INSTALLED,
};
use screen_mark::ocr::{Bounds, OcrError};
use support::{folder, say, tesseract};

/// A white image with solid rectangles in the stand-in's word colours:
/// `(k, x, y, w, h)` draws `word<k>`.
fn colored(width: u32, height: u32, words: &[(u8, u32, u32, u32, u32)]) -> Vec<u8> {
    let mut px = vec![255u8; (width * height * 4) as usize];
    for &(k, x0, y0, w, h) in words {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let i = ((y * width + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[4 * (k + 1), 0, 100, 255]);
            }
        }
    }
    px
}

const TSV: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\r
1\t1\t0\t0\t0\t0\t0\t0\t640\t120\t-1\t\r
2\t1\t1\t0\t0\t0\t30\t30\t400\t70\t-1\t\r
3\t1\t1\t1\t0\t0\t30\t30\t400\t70\t-1\t\r
4\t1\t1\t1\t1\t0\t30\t30\t380\t28\t-1\t\r
5\t1\t1\t1\t1\t1\t30\t31\t120\t27\t96.418\tInvoice\r
5\t1\t1\t1\t1\t2\t160\t31\t70\t27\t95.1\t2048\r
5\t1\t1\t1\t1\t3\t240\t31\t30\t27\t-1\t \r
5\t1\t1\t1\t1\t4\t280\t31\t130\t27\t91\toverdue\r
4\t1\t1\t1\t2\t0\t30\t70\t300\t28\t-1\t\r
5\t1\t1\t1\t2\t1\t30\t70\t110\t28\t93\tSecond\r
5\t1\t1\t1\t2\t2\tnot-a-number\t70\t50\t28\t93\tbroken\r
5\t1\t1\t1\t2\t3\t150\t70\t60\t28\t93\tline\r
5\t1\t2\t1\t1\t1\t500\t70\t60\t28\t88\tside\r
";

#[test]
fn tsv_words_come_back_line_by_line_with_their_boxes() {
    let lines = parse_tsv(TSV);
    assert_eq!(lines.len(), 3, "{lines:?}");
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    // The empty word and the row that doesn't parse are skipped; a word in
    // another block starts its own line.
    assert_eq!(texts, ["Invoice 2048 overdue", "Second line", "side"]);
    assert_eq!(lines[0].words[0].text, "Invoice");
    assert_eq!(
        lines[0].words[0].bounds,
        Bounds::new(30.0, 31.0, 120.0, 27.0)
    );
    assert_eq!(
        lines[1].words[1].bounds,
        Bounds::new(150.0, 70.0, 60.0, 28.0)
    );
    assert!(parse_tsv("").is_empty());
    assert!(parse_tsv("level\tpage_num\n").is_empty());
}

#[test]
fn the_image_goes_as_a_ppm_laid_over_white() {
    // Red, and half-transparent black.
    let out = ppm(&[255, 0, 0, 255, 0, 0, 0, 128], 2, 1);
    let header = b"P6\n2 1\n255\n";
    assert_eq!(&out[..header.len()], header);
    assert_eq!(&out[header.len()..], &[255, 0, 0, 127, 127, 127]);
}

#[test]
fn settings_go_on_the_command_line_not_through_a_config_file() {
    let args = arguments("deu+eng");
    assert_eq!(&args[..2], ["stdin", "stdout"]);
    let pairs: Vec<(&str, &str)> = args
        .windows(2)
        .map(|w| (w[0].as_str(), w[1].as_str()))
        .collect();
    for setting in [
        "tessedit_create_tsv=1",
        "tessedit_create_txt=0",
        "tessedit_write_images=0",
    ] {
        assert!(pairs.contains(&("-c", setting)), "{args:?}");
    }
    assert!(pairs.contains(&("-l", "deu+eng")), "{args:?}");
    // A bare config name is looked up in the working folder when Tesseract
    // doesn't have it.
    assert!(!args.iter().any(|a| a == "tsv" || a == "txt"), "{args:?}");
}

#[test]
fn only_language_names_are_passed_on() {
    assert_eq!(language_from(None), "eng");
    assert_eq!(language_from(Some("")), "eng");
    assert_eq!(language_from(Some(" deu+eng ")), "deu+eng");
    assert_eq!(language_from(Some("chi_sim")), "chi_sim");
    for bad in [
        "-psm", "eng;rm", "../eng", "eng+", "+eng", "eng deu", "--help",
    ] {
        assert_eq!(language_from(Some(bad)), "eng", "{bad}");
    }
}

#[test]
fn tesseract_is_found_only_where_it_is_installed() {
    let dir = folder("find");
    let missing = dir.join("missing");
    let a_folder = dir.join("a-folder");
    std::fs::create_dir_all(&a_folder).unwrap();
    let program = dir.join("tesseract");
    std::fs::write(&program, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let not_runnable = dir.join("not-runnable");
        std::fs::write(&not_runnable, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find(&[not_runnable.as_path()]), None);
    }
    assert_eq!(find(&[missing.as_path(), a_folder.as_path()]), None);
    assert_eq!(
        find(&[missing.as_path(), a_folder.as_path(), program.as_path()]),
        Some(program.clone())
    );
    assert_eq!(find(&[]), None);
    // Only system folders are searched, never the current folder or PATH.
    for place in screen_mark::ocr::tesseract::PLACES {
        assert!(place.starts_with('/'), "{place}");
    }
}

#[test]
fn it_runs_in_screen_marks_folder_with_the_image_on_stdin() {
    let t = tesseract("echo", "echo");
    let pixels = vec![255u8; 30 * 20 * 4];
    let lines = t.read_image(&pixels, 30, 20).expect("the stand-in runs");
    let words: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    let cwd = words
        .iter()
        .find_map(|w| w.strip_prefix("cwd="))
        .expect("the stand-in says where it ran");
    assert_eq!(
        std::fs::canonicalize(cwd).unwrap(),
        std::fs::canonicalize(&t.dir).unwrap()
    );
    let args: Vec<&str> = words
        .iter()
        .filter_map(|w| w.strip_prefix("arg="))
        .collect();
    assert_eq!(args, arguments("eng"));
    let bytes = ppm(&pixels, 30, 20).len();
    assert!(
        words.contains(&format!("bytes={bytes}").as_str()),
        "{words:?}"
    );
    // Nothing is left on disk.
    assert_eq!(std::fs::read_dir(&t.dir).unwrap().count(), 0);
}

#[test]
fn a_big_image_and_a_chatty_program_do_not_stall_each_other() {
    // 32 MB of image in, 2 MB on stdout and on stderr before the program
    // reads any of it: with stdin written on the waiting thread, both
    // sides would block on full pipes.
    let (w, h) = (3000u32, 2700u32);
    let pixels = colored(w, h, &[(0, 2900, 2600, 50, 40)]);
    let t = tesseract("chatty", "chatty");
    let started = Instant::now();
    let lines = t.read_image(&pixels, w, h).expect("reads");
    assert!(started.elapsed() < Duration::from_secs(50));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].text, "word0");
    assert_eq!(
        lines[0].words[0].bounds,
        Bounds::new(2900.0, 2600.0, 50.0, 40.0)
    );
}

#[test]
fn a_missing_language_is_told_apart_from_a_missing_program() {
    let err = tesseract("no-language", "no-language")
        .read_image(&[255; 4 * 4 * 4], 4, 4)
        .unwrap_err();
    let OcrError::NoEngine(message) = &err else {
        panic!("{err:?}");
    };
    assert!(message.contains("\"xyz\""), "{message}");
    assert!(message.contains("tesseract-ocr-xyz"), "{message}");
    assert_ne!(message, NOT_INSTALLED);

    let mut t = tesseract("colors", "not-installed");
    t.program = t.dir.join("no-such-tesseract");
    assert_eq!(
        t.read_image(&[255; 4 * 4 * 4], 4, 4),
        Err(OcrError::NoEngine(NOT_INSTALLED.to_string()))
    );
    assert!(NOT_INSTALLED.contains("tesseract-ocr"));
}

#[test]
fn a_failure_says_what_tesseract_said_without_its_notices() {
    let err = tesseract("fail", "fail")
        .read_image(&[255; 4 * 4 * 4], 4, 4)
        .unwrap_err();
    assert_eq!(
        err,
        OcrError::Failed(
            "Tesseract failed (exit code 1): Error in pixReadMem: Unknown format: no pix returned"
                .to_string()
        )
    );
    assert_eq!(
        failure("Estimating resolution as 96\n", Some(2), "eng"),
        OcrError::Failed("Tesseract failed (exit code 2)".to_string())
    );
}

#[test]
fn notices_on_a_good_run_are_ignored() {
    // `words` prints a notice on stderr and succeeds.
    let t = tesseract("words", "notices");
    say(&t, &[("hello", 1, 2, 3, 4)]);
    let lines = t
        .read_image(&[255; 4 * 4 * 4], 4, 4)
        .expect("a notice is not a failure");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].text, "hello");
}

#[test]
fn a_tesseract_that_never_finishes_is_stopped() {
    let mut t = tesseract("hang", "hang");
    t.timeout = Duration::from_millis(500);
    let started = Instant::now();
    // It never reads its input either, so a big image fills the pipe: the
    // timeout has to hold while the image is still being written.
    let err = t
        .read_image(&vec![255; 2000 * 2000 * 4], 2000, 2000)
        .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        matches!(&err, OcrError::Failed(m) if m.contains("stopped")),
        "{err:?}"
    );
    assert_eq!(
        run(
            &t.program,
            &[],
            &t.dir,
            Vec::new(),
            Duration::from_millis(200)
        )
        .err(),
        Some(RunError::TimedOut)
    );
}

#[test]
fn a_big_image_is_read_by_tesseract_in_tiles() {
    // 400 x 100 with a 128 px limit: four tiles across, one down... and
    // each word is read whole by some tile and kept once, where it is.
    let words = [
        (0, 10, 10, 30, 20),
        (1, 100, 10, 30, 20),
        (2, 200, 50, 30, 20),
        (3, 290, 50, 30, 20),
        (4, 360, 70, 30, 20),
    ];
    let pixels = colored(400, 100, &words);
    let t = tesseract("colors", "tiles");
    let page = t.recognize(&pixels, 400, 100, 128).expect("reads");
    let mut found: Vec<(String, Bounds)> = page
        .lines
        .iter()
        .flat_map(|l| l.words.iter().map(|w| (w.text.clone(), w.bounds)))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let expected: Vec<(String, Bounds)> = words
        .iter()
        .map(|&(k, x, y, w, h)| {
            (
                format!("word{k}"),
                Bounds::new(x as f32, y as f32, w as f32, h as f32),
            )
        })
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn the_work_folder_is_screen_marks_own() {
    let home = folder("home");
    std::env::set_var("SCREEN_MARK_HOME", &home);
    let dir = screen_mark::ocr::tesseract::work_dir().expect("made");
    std::env::remove_var("SCREEN_MARK_HOME");
    assert_eq!(dir, home.join("ocr"));
    assert!(dir.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
