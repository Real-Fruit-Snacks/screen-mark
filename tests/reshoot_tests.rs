//! `screen-mark reshoot`: every recording in a folder taken again on a
//! made-up desktop, and written over its image only when nothing needs a
//! person; what it prints, its exit codes, and that nothing private
//! reaches its output or the log.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use screen_mark::anchors::{Node, PendingSnapshot, Private, Rect, Snapshot, WindowIdentity};
use screen_mark::capture::CapturedScreen;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::Editable;
use screen_mark::ocr::{Bounds, Line, OcrError, Page, Word};
use screen_mark::reshoot::{
    run, Hold, Outcome, Report, EXIT_FAILED, EXIT_NEEDS_PERSON, EXIT_NOT_FOUND, EXIT_OK,
};
use screen_mark::retake::{Desktop, Recording, Seen};
use screen_mark::tools::{Annotation, ShapeStyle};
use screen_mark::window_detect::DetectedWindow;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const BUTTON: i32 = 50000;
const WINDOW: i32 = 50032;
const PANE: i32 = 50033;

const PROCESS: &str = "made-up-app.exe";
const CLASS: &str = "MadeUpWindowClass";
const APP_PID: u32 = 4242;
/// Planted in element names and AutomationIds, and in what OCR reads;
/// looked for in what reshoot prints and logs.
const BUTTON_NAME: &str = "Save hunter2 draft";
const BUTTON_ID: &str = "jane.doe@example.com";
const CARD: &str = "4012888888881881";

/// The capture: 300 x 200 at (100, 30) on the desktop.
const W: u32 = 300;
const H: u32 = 200;

/// The log every test in this file writes to, set up once, written the
/// way `logging::init` writes screen-mark.log.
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

fn node(parent: Option<usize>, control_type: i32, (x, y, w, h): (i32, i32, i32, i32)) -> Node {
    Node {
        parent,
        control_type,
        bounds: Rect::new(x, y, w, h),
        offscreen: false,
        name: None,
        automation_id: None,
    }
}

fn identity() -> WindowIdentity {
    WindowIdentity {
        process: PROCESS.into(),
        class: CLASS.into(),
        dpi: 96,
    }
}

/// The app's window at (x, y), 400 x 300, with its button at (20, 20)
/// within it.
fn app_nodes(x: i32, y: i32) -> Vec<Node> {
    let mut button = node(Some(1), BUTTON, (x + 20, y + 20, 60, 20));
    button.name = Some(Private::new(BUTTON_NAME));
    button.automation_id = Some(Private::new(BUTTON_ID));
    vec![
        node(None, WINDOW, (x, y, 400, 300)),
        node(Some(0), PANE, (x, y, 400, 300)),
        button,
    ]
}

fn arrow_to(x: f32, y: f32) -> Annotation {
    Annotation::Arrow {
        start: Point::new(x + 50.0, y + 50.0),
        end: Point::new(x, y),
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    }
}

fn text_at(x: f32, y: f32) -> Annotation {
    Annotation::Text {
        position: Point::new(x, y),
        text: "Click Save".into(),
        color: Color::red(),
        font_size: 16.0,
    }
}

fn pixelate(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Pixelate {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        block_size: 8,
    }
}

fn redact(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Redact {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        color: Color::new(0.0, 0.0, 0.0, 1.0),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("screen-mark-reshoot-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An old picture, `name`, and its recording, in `dir`: a capture of the
/// app's window at (90, 20) marked with `marks`.
fn record(dir: &Path, name: &str, marks: Vec<Annotation>) -> Vec<u8> {
    let mut walked = Snapshot::of_windows([Rect::new(90, 20, 400, 300)]);
    walked.add_tree(0, identity(), app_nodes(90, 20));
    let e = Editable {
        pixels: vec![10; (W * H * 4) as usize],
        width: W,
        height: H,
        annotations: marks,
        anchors: Some(walked.relative_to(100, 30).within(W, H)),
    };
    let image = dir.join(name);
    let old = screen_mark::export::encode_png(&e.pixels, W, H).unwrap();
    std::fs::write(&image, &old).unwrap();
    Recording::of(&e, &image)
        .expect("a recording")
        .save_beside(&image)
        .unwrap();
    old
}

/// A desktop of 1920 x 1080 with the app's window at `at`, and these
/// other windows in front of it, as (frame, process id).
struct Fake {
    seen: Vec<Seen>,
    /// The walk finds nothing (the stand-in for the walker does the same).
    walk_fails: bool,
    grabs: usize,
    walks: Vec<Vec<usize>>,
    /// What was done to the desktop, in order: "raise 2", "grab".
    events: Vec<String>,
    /// How many of the windows in front are always on top: a window
    /// brought forward goes behind them.
    on_top: usize,
    /// Windows won't bring a window forward.
    refuses_raise: bool,
}

impl Fake {
    fn new(at: (i32, i32), in_front: &[(Rect, u32)]) -> Self {
        let mut seen: Vec<Seen> = in_front
            .iter()
            .map(|&(r, pid)| Seen {
                window: DetectedWindow {
                    rect: (r.x, r.y, r.width, r.height),
                    handle: 1,
                    pid,
                    caption: true,
                },
                identity: Some(WindowIdentity {
                    process: "other.exe".into(),
                    class: "Other".into(),
                    dpi: 96,
                }),
            })
            .collect();
        seen.push(Seen {
            window: DetectedWindow {
                rect: (at.0, at.1, 400, 300),
                handle: 2,
                pid: APP_PID,
                caption: true,
            },
            identity: Some(identity()),
        });
        Fake {
            seen,
            walk_fails: false,
            grabs: 0,
            walks: Vec::new(),
            events: Vec::new(),
            on_top: 0,
            refuses_raise: false,
        }
    }
}

/// The desktop's pixels: a gradient, so a crop in the wrong place shows.
fn desktop_pixels() -> CapturedScreen {
    let (w, h) = (1920u32, 1080u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 90, 255]);
        }
    }
    CapturedScreen {
        pixels,
        width: w,
        height: h,
        x_offset: 0,
        y_offset: 0,
        scale_factor: 1.0,
    }
}

impl Desktop for Fake {
    fn area(&mut self) -> Rect {
        Rect::new(0, 0, 1920, 1080)
    }

    fn windows(&mut self) -> Vec<Seen> {
        self.seen.clone()
    }

    fn raise(&mut self, window: &DetectedWindow) -> bool {
        self.events.push(format!("raise {}", window.handle));
        let Some(i) = self
            .seen
            .iter()
            .position(|s| s.window.handle == window.handle)
        else {
            return false;
        };
        if self.refuses_raise {
            return false;
        }
        let raised = self.seen.remove(i);
        self.seen.insert(self.on_top.min(self.seen.len()), raised);
        true
    }

    fn grab(&mut self) -> Result<CapturedScreen, String> {
        self.grabs += 1;
        self.events.push("grab".into());
        Ok(desktop_pixels())
    }

    /// The windows as given, in their order, with the app's elements in
    /// the app's window.
    fn walk(
        &mut self,
        _region: Rect,
        windows: &[DetectedWindow],
        targets: &[usize],
    ) -> PendingSnapshot {
        self.walks.push(targets.to_vec());
        let (tx, pending) = PendingSnapshot::channel(Instant::now() + Duration::from_secs(5));
        let mut walked = Snapshot::of_windows(windows.iter().map(|w| {
            let (x, y, width, height) = w.rect;
            Rect::new(x, y, width, height)
        }));
        let app = windows.iter().position(|w| w.pid == APP_PID);
        if let (Some(app), false) = (app, self.walk_fails) {
            let (x, y, _, _) = windows[app].rect;
            walked.add_tree(app, identity(), app_nodes(x, y));
            tx.send(Some(walked));
        } else {
            tx.send(None);
        }
        pending
    }
}

/// OCR that reads nothing.
fn blank(_: &[u8], _: u32, _: u32) -> Result<Page, OcrError> {
    Ok(Page::default())
}

/// OCR that reads a card number.
fn card(_: &[u8], _: u32, _: u32) -> Result<Page, OcrError> {
    Ok(Page {
        lines: vec![Line::from_words(vec![
            Word::new("card", Bounds::new(0.0, 0.0, 40.0, 16.0)),
            Word::new(CARD, Bounds::new(50.0, 0.0, 160.0, 16.0)),
        ])],
    })
}

fn no_engine(_: &[u8], _: u32, _: u32) -> Result<Page, OcrError> {
    Err(OcrError::NoEngine("Install an OCR language".into()))
}

fn reshoot(
    dir: &Path,
    desktop: &mut Fake,
    recognize: fn(&[u8], u32, u32) -> Result<Page, OcrError>,
) -> Report {
    log();
    let mut read = recognize;
    let report = run(dir, desktop, &mut read).expect("ran");
    check_private(&report);
    report
}

/// Nothing private in what reshoot prints or in the log.
fn check_private(report: &Report) {
    let printed = report.lines().join("\n");
    let logged = std::fs::read_to_string(log()).unwrap_or_default();
    for planted in [BUTTON_NAME, "hunter2", BUTTON_ID, "jane.doe", CARD, "4012"] {
        assert!(!printed.contains(planted), "{planted} printed:\n{printed}");
        assert!(!logged.contains(planted), "{planted} logged:\n{logged}");
    }
}

fn read_png(path: &Path) -> (Vec<u8>, u32, u32) {
    let image = image::open(path).unwrap().to_rgba8();
    let (w, h) = image.dimensions();
    (image.into_raw(), w, h)
}

#[test]
fn a_recording_is_taken_again_with_its_marks_on_their_elements() {
    let dir = scratch("ok");
    let old = record(
        &dir,
        "login.png",
        vec![arrow_to(20.0, 20.0), text_at(150.0, 150.0)],
    );
    // The window moved from (90, 20) to (390, 220).
    let mut desktop = Fake::new((390, 220), &[]);
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(
        report.outcomes,
        vec![Outcome::Retaken {
            image: "login.png".into(),
            followed: 1,
            marks: 2
        }]
    );
    assert_eq!(report.exit_code(true), EXIT_OK);
    assert_eq!(desktop.grabs, 1);
    assert_eq!(
        desktop.walks,
        vec![vec![0]],
        "only the app's window is walked"
    );
    // The picture is the region where the window is now, with the marks
    // drawn where their elements went.
    let written = std::fs::read(dir.join("login.png")).unwrap();
    assert_ne!(written, old);
    let (pixels, w, h) = read_png(&dir.join("login.png"));
    assert_eq!((w, h), (W, H));
    let screen = desktop_pixels();
    let crop = screen_mark::display::crop(&screen, screen_mark::display::Rect::new(400, 230, W, H))
        .unwrap();
    let expected = screen_mark::export::flatten_annotations(
        &crop.pixels,
        W,
        H,
        &[arrow_to(20.0, 20.0), text_at(150.0, 150.0)],
    );
    assert_eq!(pixels, expected);
    // Not signed: signing is for what the user saves.
    assert!(matches!(
        screen_mark::signing::verify_file(&dir.join("login.png"), &[]).unwrap(),
        screen_mark::signing::Verdict::Unsigned(_)
    ));
    assert_eq!(
        report.lines(),
        vec![
            "[ok] login.png: taken again, 1 of 2 marks on their elements",
            "Took 1 of 1 images again.",
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_image_with_a_redact_or_pixelate_box_is_left_for_a_person_untouched() {
    let dir = scratch("boxes");
    let old_a = record(
        &dir,
        "a.png",
        vec![arrow_to(20.0, 20.0), pixelate(150.0, 100.0, 60.0, 20.0)],
    );
    let old_b = record(
        &dir,
        "b.png",
        vec![arrow_to(20.0, 20.0), redact(150.0, 100.0, 60.0, 20.0)],
    );
    let mut desktop = Fake::new((90, 20), &[]);
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(
        report.outcomes,
        vec![
            Outcome::NeedsPerson {
                image: "a.png".into(),
                hold: Hold::Boxes
            },
            Outcome::NeedsPerson {
                image: "b.png".into(),
                hold: Hold::Boxes
            },
        ]
    );
    assert_eq!(desktop.grabs, 0, "nothing was even grabbed");
    assert_eq!(std::fs::read(dir.join("a.png")).unwrap(), old_a);
    assert_eq!(std::fs::read(dir.join("b.png")).unwrap(), old_b);
    assert_eq!(report.exit_code(true), EXIT_NEEDS_PERSON);
    assert_eq!(report.exit_code(false), EXIT_OK);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn anything_the_check_for_secrets_finds_leaves_the_image_for_a_person() {
    let dir = scratch("secrets");
    let old = record(&dir, "card.png", vec![arrow_to(20.0, 20.0)]);
    let mut desktop = Fake::new((90, 20), &[]);
    let report = reshoot(&dir, &mut desktop, card);
    assert!(matches!(
        &report.outcomes[0],
        Outcome::NeedsPerson { hold: Hold::Secrets(found), .. } if found.contains("card number")
    ));
    assert_eq!(std::fs::read(dir.join("card.png")).unwrap(), old);
    assert_eq!(report.exit_code(true), EXIT_NEEDS_PERSON);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_no_ocr_engine_the_image_is_left_for_a_person() {
    let dir = scratch("no-engine");
    let old = record(&dir, "x.png", vec![arrow_to(20.0, 20.0)]);
    let mut desktop = Fake::new((90, 20), &[]);
    let report = reshoot(&dir, &mut desktop, no_engine);
    assert_eq!(
        report.outcomes,
        vec![Outcome::NeedsPerson {
            image: "x.png".into(),
            hold: Hold::NoEngine
        }]
    );
    assert_eq!(std::fs::read(dir.join("x.png")).unwrap(), old);
    assert_eq!(
        report.lines()[0],
        "[person] x.png: there is no OCR engine to check it for secrets with"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_window_of_another_program_over_the_region_goes_behind_the_apps_window_first() {
    let dir = scratch("window-raised");
    let old = record(&dir, "x.png", vec![arrow_to(20.0, 20.0)]);
    // Another program's window in front of the app's, over the region: the
    // one the person used since, or the one History left in front.
    let mut desktop = Fake::new((90, 20), &[(Rect::new(300, 100, 200, 80), 999)]);
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(
        report.outcomes,
        vec![Outcome::Retaken {
            image: "x.png".into(),
            followed: 1,
            marks: 1
        }]
    );
    assert_ne!(std::fs::read(dir.join("x.png")).unwrap(), old);
    // The app's window came forward once, before the screen was grabbed,
    // and it was walked where it is now: first.
    assert_eq!(desktop.events, vec!["raise 2", "grab"]);
    assert_eq!(desktop.walks, vec![vec![0]]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_window_of_another_program_still_over_the_region_leaves_it_for_a_person() {
    let dir = scratch("window-over");
    let old = record(&dir, "x.png", vec![arrow_to(20.0, 20.0)]);
    let held = vec![Outcome::NeedsPerson {
        image: "x.png".into(),
        hold: Hold::WindowOver,
    }];
    // A notification, always on top: the app's window comes forward but
    // stays behind it.
    let mut desktop = Fake::new((90, 20), &[(Rect::new(300, 100, 200, 80), 999)]);
    desktop.on_top = 1;
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(report.outcomes, held);
    assert_eq!(desktop.events, vec!["raise 2", "grab"]);
    // Windows won't bring the app's window forward.
    let mut desktop = Fake::new((90, 20), &[(Rect::new(300, 100, 200, 80), 999)]);
    desktop.refuses_raise = true;
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(report.outcomes, held);
    assert_eq!(std::fs::read(dir.join("x.png")).unwrap(), old);
    // Clear of the region, it doesn't count, and nothing is brought forward.
    let mut desktop = Fake::new((90, 20), &[(Rect::new(1500, 900, 200, 80), 999)]);
    let report = reshoot(&dir, &mut desktop, blank);
    assert!(matches!(report.outcomes[0], Outcome::Retaken { .. }));
    assert_eq!(desktop.events, vec!["grab"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn marks_whose_elements_arent_found_are_listed_and_nothing_is_written() {
    let dir = scratch("not-found");
    let old = record(
        &dir,
        "x.png",
        vec![text_at(150.0, 150.0), arrow_to(20.0, 20.0)],
    );
    let mut desktop = Fake::new((90, 20), &[]);
    desktop.walk_fails = true;
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(
        report.outcomes,
        vec![Outcome::NotFound {
            image: "x.png".into(),
            what: vec!["mark 2 (Arrow on a Button): not found".into()],
        }]
    );
    assert_eq!(std::fs::read(dir.join("x.png")).unwrap(), old);
    assert_eq!(report.exit_code(true), EXIT_NOT_FOUND);
    assert_eq!(report.exit_code(false), EXIT_OK);
    assert_eq!(
        report.lines()[0],
        "[not found] x.png: mark 2 (Arrow on a Button): not found"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_capture_whose_window_isnt_open_or_cant_be_told_apart_is_listed() {
    let dir = scratch("window");
    let old = record(&dir, "x.png", vec![arrow_to(20.0, 20.0)]);
    let mut desktop = Fake::new((90, 20), &[]);
    desktop
        .seen
        .last_mut()
        .unwrap()
        .identity
        .as_mut()
        .unwrap()
        .class = "Other".into();
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(
        report.outcomes,
        vec![Outcome::NotFound {
            image: "x.png".into(),
            what: vec!["the window it was taken from isn't open".into()],
        }]
    );
    assert_eq!(desktop.grabs, 0);
    // Two of them, neither where it was.
    let mut desktop = Fake::new((500, 300), &[]);
    let mut twin = desktop.seen[0].clone();
    twin.window.rect = (0, 0, 400, 300);
    desktop.seen.push(twin);
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(
        report.outcomes,
        vec![Outcome::NotFound {
            image: "x.png".into(),
            what: vec!["several windows could be the one it was taken from".into()],
        }]
    );
    assert_eq!(std::fs::read(dir.join("x.png")).unwrap(), old);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_damaged_recording_fails_the_run_and_the_rest_go_on() {
    let dir = scratch("damaged");
    record(&dir, "good.png", vec![arrow_to(20.0, 20.0)]);
    std::fs::write(dir.join("bad.retake.json"), b"{ not json").unwrap();
    let mut desktop = Fake::new((90, 20), &[]);
    let report = reshoot(&dir, &mut desktop, blank);
    assert_eq!(report.outcomes.len(), 2);
    assert!(
        matches!(&report.outcomes[0], Outcome::Failed { file, .. } if file == "bad.retake.json")
    );
    assert!(matches!(report.outcomes[1], Outcome::Retaken { .. }));
    assert_eq!(report.exit_code(true), EXIT_FAILED);
    assert_eq!(report.exit_code(false), EXIT_FAILED);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_without_recordings_is_an_error() {
    let dir = scratch("empty");
    std::fs::write(dir.join("plain.png"), b"not a recording").unwrap();
    let mut desktop = Fake::new((90, 20), &[]);
    let mut read = blank;
    let why = run(&dir, &mut desktop, &mut read).unwrap_err();
    assert!(why.contains("no recordings"), "{why}");
    assert!(run(&dir.join("missing"), &mut desktop, &mut read).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_exit_code_with_ci_is_the_worst_outcome() {
    let ok = Outcome::Retaken {
        image: "a.png".into(),
        followed: 1,
        marks: 1,
    };
    let person = Outcome::NeedsPerson {
        image: "b.png".into(),
        hold: Hold::WindowOver,
    };
    let missing = Outcome::NotFound {
        image: "c.png".into(),
        what: vec!["mark 1 (Arrow on a Button): not found".into()],
    };
    let failed = Outcome::Failed {
        file: "d.retake.json".into(),
        why: "it is damaged".into(),
    };
    let code = |outcomes: Vec<Outcome>, ci| Report { outcomes }.exit_code(ci);
    assert_eq!(code(vec![ok.clone()], true), EXIT_OK);
    assert_eq!(
        code(vec![ok.clone(), person.clone()], true),
        EXIT_NEEDS_PERSON
    );
    assert_eq!(
        code(vec![person.clone(), missing.clone()], true),
        EXIT_NOT_FOUND
    );
    assert_eq!(
        code(vec![person.clone(), missing.clone(), failed.clone()], true),
        EXIT_FAILED
    );
    assert_eq!(code(vec![person, missing], false), EXIT_OK);
    assert_eq!(code(vec![ok, failed], false), EXIT_FAILED);
}

#[test]
fn a_stale_signature_beside_the_image_goes_with_the_old_picture() {
    let dir = scratch("sidecar");
    let old = record(&dir, "x.png", vec![arrow_to(20.0, 20.0)]);
    let sidecar = screen_mark::signing::sidecar_path(&dir.join("x.png"));
    std::fs::write(&sidecar, b"signature of the old picture").unwrap();
    let mut desktop = Fake::new((90, 20), &[]);
    let report = reshoot(&dir, &mut desktop, blank);
    assert!(matches!(report.outcomes[0], Outcome::Retaken { .. }));
    assert_ne!(std::fs::read(dir.join("x.png")).unwrap(), old);
    assert!(!sidecar.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
