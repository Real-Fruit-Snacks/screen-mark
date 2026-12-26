//! Nothing a walk reads reaches the log: not an element's name or
//! AutomationId. The log here is written the way `logging::init` writes
//! screen-mark.log (`logging::open_log`, no colour), at every level, while
//! a walk reads planted names and History keeps them.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use screen_mark::anchors::{Node, PendingSnapshot, Private, Rect, WindowIdentity};
use screen_mark::geometry::{Color, Point};
use screen_mark::history::{Editable, Markup};
use screen_mark::tools::{Annotation, ShapeStyle};
use screen_mark::uia::UiaError;
use screen_mark::walker::{Reader, WalkRequest, Walker, Watch};
use screen_mark::window_detect::{DetectedWindow, WinRect};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// What the tests plant as element names and AutomationIds, and look for
/// in the log.
const SECRETS: &[&str] = &["hunter2-in-a-button", "acct-7731-field"];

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

fn check_log() -> String {
    let text = std::fs::read_to_string(log()).unwrap();
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret:?} is in the log:\n{text}");
    }
    text
}

/// Reads a window as a button named with a planted secret.
struct Planted;

struct Quiet;

impl Watch for Quiet {
    fn changed(&self) -> bool {
        false
    }
    fn stop(self: Box<Self>) {}
}

impl Reader for Planted {
    fn walkable(&mut self, _: &DetectedWindow) -> bool {
        true
    }
    fn watch(&mut self, _: &DetectedWindow, _: Duration) -> Result<Box<dyn Watch>, UiaError> {
        Ok(Box::new(Quiet))
    }
    fn read(
        &mut self,
        window: &DetectedWindow,
        _: Duration,
    ) -> Result<(WindowIdentity, Vec<Node>), UiaError> {
        let (x, y, w, h) = window.rect;
        let node = |parent, control_type, bounds| Node {
            parent,
            control_type,
            bounds,
            offscreen: false,
            name: None,
            automation_id: None,
        };
        let mut button = node(Some(0), 50000, Rect::new(x + 10, y + 10, 80, 24));
        button.name = Some(Private::new(SECRETS[0]));
        button.automation_id = Some(Private::new(SECRETS[1]));
        let identity = WindowIdentity {
            process: "app.exe".into(),
            class: "MadeUpClass".into(),
            dpi: 96,
        };
        Ok((
            identity,
            vec![node(None, 50032, Rect::new(x, y, w, h)), button],
        ))
    }
    fn frame(&mut self, window: &DetectedWindow) -> Option<WinRect> {
        Some(window.rect)
    }
}

/// Counts as grabbed a little later than now, so that a busy PC which takes long to run the
/// walker's thread doesn't have the walk skipped.
fn request() -> WalkRequest {
    WalkRequest {
        grabbed_at: Instant::now() + Duration::from_secs(5),
        windows: vec![DetectedWindow {
            rect: (0, 0, 300, 200),
            handle: 7,
            pid: 4321,
            caption: true,
        }],
        targets: vec![0],
    }
}

#[test]
fn a_walk_and_history_keeping_its_names_log_neither() {
    log();
    let walker = Walker::spawn(|| Ok(Planted)).unwrap();
    let pending = walker.walk(request());
    // An arrow to the button: History keeps it, names and all.
    let arrow = Annotation::Arrow {
        start: Point::new(150.0, 150.0),
        end: Point::new(20.0, 20.0),
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    };
    let markup = Markup {
        editable: Editable {
            pixels: vec![255; 300 * 200 * 4],
            width: 300,
            height: 200,
            annotations: vec![arrow],
            anchors: None,
        },
        walk: Some((pending, (0, 0))),
    };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("anchor-log");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("capture.png");
    std::fs::write(&png, b"not read").unwrap();
    let editable = markup.finish();
    let snapshot = editable.anchors.clone().expect("the walk came back");
    assert!(snapshot.elements.iter().any(|e| e.name.is_some()));
    screen_mark::history::write_markup(&png, &editable).unwrap();
    // History keeps the name on this computer...
    let kept = std::fs::read_to_string(screen_mark::history::markup_path(&png)).unwrap();
    assert!(kept.contains(SECRETS[0]));
    // ...and anything that prints what was read prints lengths.
    tracing::error!("{snapshot:?} {editable:?}");
    let text = check_log();
    assert!(
        text.contains("UI elements: window 0, 2 read and 2 kept"),
        "the walk is logged:\n{text}"
    );
}

#[test]
fn a_walk_given_up_on_logs_nothing_it_read() {
    log();
    // A walk asked for long after its grab is skipped; one whose capture
    // closed is dropped.
    let walker = Walker::spawn(|| Ok(Planted)).unwrap();
    let mut late = request();
    late.grabbed_at = Instant::now() - Duration::from_secs(1);
    assert!(walker.walk(late).wait().is_none());
    drop(walker.walk(request()));
    let (_tx, pending) = PendingSnapshot::channel(Instant::now());
    assert!(pending.wait().is_none());
    check_log();
}
