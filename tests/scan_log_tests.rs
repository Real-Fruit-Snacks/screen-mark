//! Nothing a scan reads reaches the log: not the recognised text, not what
//! a hit matched. The log here is written the way `logging::init` writes
//! screen-mark.log (`logging::open_log`, no colour), at every level, while
//! scans run over planted secrets.

mod support;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use screen_mark::ocr::tesseract::MAX_SIDE;
use screen_mark::ocr::{Bounds, Line, Page, Word};
use screen_mark::scan::{scan_with, Kind};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// What the tests plant, and look for in the log. (Not "4012" alone: a
/// log line's timestamp can hold it.) The token is made up, and split so
/// that no key-shaped string sits in the source for secret scanners.
const TOKEN: &str = concat!("gh", "p_wWPw5k4aXcaT4fNP0UcnZwJUVFk6LO0pINUx");

const SECRETS: &[&str] = &[
    "4012 8888 8888 1881",
    "4012888888881881",
    "AKIAIOSFODNN7EXAMPLE",
    TOKEN,
    "hunter2hunter2",
    "jane.doe@example.com",
    "MIIEowIBAAKCAQEAvRk2c9TjpQ0mH7wXcV1aZ3b",
    "BEGIN",
    "PRIVATE",
];

/// The log file every test in this file writes to, set up once.
fn log() -> &'static Path {
    static LOG: OnceLock<PathBuf> = OnceLock::new();
    LOG.get_or_init(|| {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(env!("CARGO_CRATE_NAME"))
            .join("screen-mark.log");
        let _ = std::fs::remove_file(&path);
        let file = screen_mark::logging::open_log(&path).expect("log opens");
        tracing_subscriber::registry()
            .with(Targets::new().with_default(tracing::Level::TRACE))
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(Mutex::new(file)),
            )
            .init();
        path
    })
}

/// The log so far, checked for the planted secrets.
fn check_log() -> String {
    let text = std::fs::read_to_string(log()).unwrap();
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret:?} is in the log:\n{text}");
    }
    text
}

/// A line of words laid out left to right, 10 px a character.
fn line(row: u32, text: &str) -> Line {
    let mut x = 0.0;
    Line::from_words(
        text.split(' ')
            .map(|w| {
                let width = w.len() as f32 * 10.0;
                let word = Word::new(w, Bounds::new(x, row as f32 * 20.0, width, 16.0));
                x += width + 10.0;
                word
            })
            .collect(),
    )
}

#[test]
fn a_scan_logs_counts_and_kinds_never_what_it_read() {
    log();
    let page = Page {
        lines: vec![
            line(0, "Card 4012 8888 8888 1881 exp 12/29"),
            line(1, "AWS_KEY=AKIAIOSFODNN7EXAMPLE"),
            line(2, "DB_PASSWORD=hunter2hunter2"),
            line(3, "Mail jane.doe@example.com"),
            line(4, "-----BEGIN RSA PRIVATE KEY-----"),
            line(5, "MIIEowIBAAKCAQEAvRk2c9TjpQ0mH7wXcV1aZ3b"),
            line(6, "-----END RSA PRIVATE KEY-----"),
        ],
    };
    let pixels = vec![255u8; 8 * 8 * 4];
    let hits = scan_with(|_, _, _| Ok(page.clone()), &pixels, 8, 8).unwrap();
    let kinds: Vec<Kind> = hits.iter().map(|h| h.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::CardNumber,
            Kind::Token,
            Kind::Password,
            Kind::Email,
            Kind::PrivateKey
        ]
    );
    // Hits print their kind and box, not their text.
    tracing::error!("{hits:?} {page:?}");
    let text = check_log();
    assert!(
        text.contains("Scanned 8 x 8 for secrets") && text.contains("5 found"),
        "the scan is logged:\n{text}"
    );
}

#[test]
fn a_scan_through_tesseract_logs_nothing_it_read() {
    log();
    let t = support::tesseract("words", "log");
    support::say(
        &t,
        &[
            ("Card", 0, 0, 40, 16),
            ("4012", 50, 0, 40, 16),
            ("8888", 100, 0, 40, 16),
            ("8888", 150, 0, 40, 16),
            ("1881", 200, 0, 40, 16),
            (TOKEN, 250, 0, 400, 16),
        ],
    );
    let pixels = vec![255u8; 700 * 20 * 4];
    let hits = scan_with(|px, w, h| t.recognize(px, w, h, MAX_SIDE), &pixels, 700, 20).unwrap();
    let kinds: Vec<Kind> = hits.iter().map(|h| h.kind).collect();
    assert_eq!(kinds, [Kind::CardNumber, Kind::Token]);
    let text = check_log();
    assert!(text.contains("Tesseract read 700 x 20"), "{text}");
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "needs a Windows OCR language: cargo test --test scan_log_tests -- --ignored"]
fn a_scan_with_windows_ocr_finds_planted_secrets_and_logs_none() {
    use screen_mark::geometry::{Color, Point};
    use screen_mark::tools::render_text_annotation;
    log();
    let (w, h) = (900u32, 260u32);
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    render_text_annotation(
        &mut pixmap,
        &Point::new(30.0, 30.0),
        "Card 4012 8888 8888 1881\nAWS key AKIAIOSFODNN7EXAMPLE\nMail jane.doe@example.com",
        &Color::new(0.0, 0.0, 0.0, 1.0),
        28.0,
    );
    let hits = screen_mark::scan::scan(pixmap.data(), w, h).expect("OCR runs");
    let kinds: Vec<Kind> = hits.iter().map(|h| h.kind).collect();
    for kind in [Kind::CardNumber, Kind::Token, Kind::Email] {
        assert!(kinds.contains(&kind), "{kind:?} not found: {hits:?}");
    }
    for hit in &hits {
        assert!(
            hit.bounds.x >= 20.0 && hit.bounds.right() <= w as f32,
            "{hit:?}"
        );
        assert!(
            hit.bounds.y >= 25.0 && hit.bounds.bottom() <= h as f32,
            "{hit:?}"
        );
    }
    let text = check_log();
    assert!(text.contains("Scanned 900 x 260 for secrets"), "{text}");
}

#[test]
fn holding_a_capture_for_what_a_scan_found_logs_none_of_it() {
    use screen_mark::config::Config;
    use screen_mark::overlay::hold::{Output, PromptButton, Step, SETTLE};
    use screen_mark::overlay::selection::Selection;
    use screen_mark::state::OverlayState;
    use std::time::Instant;
    log();
    let shot = screen_mark::capture::CapturedScreen {
        pixels: vec![255u8; 640 * 480 * 4],
        width: 640,
        height: 480,
        x_offset: 0,
        y_offset: 0,
        scale_factor: 1.0,
    };
    let mut o = OverlayState::new(shot, &Config::default());
    o.selection = Some(Selection {
        x: 20.0,
        y: 20.0,
        width: 600.0,
        height: 400.0,
    });
    let page = Page {
        lines: vec![
            line(0, "Card 4012 8888 8888 1881 exp 12/29"),
            line(1, "AWS_KEY=AKIAIOSFODNN7EXAMPLE"),
            line(2, &format!("token {TOKEN}")),
            line(3, "DB_PASSWORD=hunter2hunter2"),
            line(4, "Mail jane.doe@example.com"),
        ],
    };
    let t = Instant::now();
    let Step::Scan(job) = o.ask(Output::Upload, t) else {
        panic!("a scan starts")
    };
    let found = scan_with(
        |_, _, _| Ok(page.clone()),
        &job.pixels,
        job.width,
        job.height,
    );
    assert_eq!(o.scanned(job.id, found, t), Step::Wait);
    // Everything the overlay holds about it, formatted as a log line would.
    let status = o.prompt_status().unwrap();
    assert!(status.contains("Found 1 card number"), "{status}");
    tracing::error!("{:?} {:?} {status}", o.hold, o.prompt_layout());
    // Redact all, the check again, then the go-ahead and Upload's own press.
    assert_eq!(
        o.press_prompt(PromptButton::RedactAll),
        screen_mark::overlay::input::Outcome::Redraw
    );
    let job = o.follow_edits().expect("read again");
    let found = scan_with(
        |_, _, _| Ok(page.clone()),
        &job.pixels,
        job.width,
        job.height,
    );
    o.scanned(job.id, found, t);
    let later = t + SETTLE * 2;
    o.ask(Output::Upload, later);
    o.ask(Output::Upload, later + SETTLE * 2);
    tracing::error!("{:?}", o.hold);
    let text = check_log();
    assert!(text.contains("Holding Upload for the check"), "{text}");
    assert!(text.contains("Redacted 5 flagged areas"), "{text}");
}
