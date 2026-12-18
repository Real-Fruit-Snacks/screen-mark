//! Retake with marks from History: which entries can be taken again, the
//! History row and keys for it, the overlay a retake opens (on a made-up
//! desktop), and saving an entry with its recording for reshoot, with a
//! planted secret looked for in what is written.
//!
//! The History row is Windows only in 3.0; elsewhere only its absence is
//! tested, so some helpers go unused there.
#![cfg_attr(not(target_os = "windows"), allow(unused_imports, dead_code))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use screen_mark::access::Role;
use screen_mark::anchors::{
    Anchoring, Node, PendingSnapshot, Private, Rect, Snapshot, WindowIdentity,
};
use screen_mark::capture::CapturedScreen;
use screen_mark::config::Config;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::{self, Editable};
use screen_mark::history_ui::{
    save_with_recording_to, Act, Focus, HistoryView, Outcome, WIN_H, WIN_W,
};
use screen_mark::keys::{Key, KeyPress, Mods, Named};
use screen_mark::retake::{land, recording_path, take_entry, Desktop, Seen};
use screen_mark::tools::{Annotation, ShapeStyle};
use screen_mark::window_detect::DetectedWindow;

const BUTTON: i32 = 50000;
const WINDOW: i32 = 50032;
const PROCESS: &str = "made-up-app.exe";
const CLASS: &str = "MadeUpWindowClass";
/// Planted, and looked for in what is written.
const BUTTON_NAME: &str = "Save hunter2 draft";
const BUTTON_ID: &str = "jane.doe@example.com";
const TEXT_UNDER_REDACT: &str = "4012888888881881 under the box";

/// A capture of 300 x 200, taken at (100, 30) on the desktop, of the app's
/// window at (90, 20).
const W: u32 = 300;
const H: u32 = 200;

static LOCK: Mutex<()> = Mutex::new(());

/// A temp `SCREEN_MARK_HOME` with a History folder.
struct Home {
    root: PathBuf,
    before: Option<std::ffi::OsString>,
    _guard: MutexGuard<'static, ()>,
}

impl Home {
    fn new(tag: &str) -> Self {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("sm-retake-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("history")).unwrap();
        let before = std::env::var_os("SCREEN_MARK_HOME");
        std::env::set_var("SCREEN_MARK_HOME", &root);
        Self {
            root,
            before,
            _guard: guard,
        }
    }

    /// A History entry named by `n` (higher is newer), with `marks` and,
    /// with `anchored`, the UI elements they point at.
    fn entry(&self, n: u64, marks: Vec<Annotation>, anchored: bool) -> PathBuf {
        let png = self
            .root
            .join("history")
            .join(format!("{}.png", 1_800_000_000_000u64 + n * 60_000));
        let pixels = vec![120u8; (W * H * 4) as usize];
        std::fs::write(
            &png,
            screen_mark::export::encode_png(&pixels, W, H).unwrap(),
        )
        .unwrap();
        let e = Editable {
            pixels,
            width: W,
            height: H,
            annotations: marks,
            anchors: anchored.then(|| walked(90, 20).relative_to(100, 30).within(W, H)),
        };
        history::write_markup(&png, &e).unwrap();
        png
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        match self.before.take() {
            Some(old) => std::env::set_var("SCREEN_MARK_HOME", old),
            None => std::env::remove_var("SCREEN_MARK_HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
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

/// The app's window at (x, y), 400 x 300, walked: its button at (20, 20)
/// within it, with a planted name and AutomationId.
fn walked(x: i32, y: i32) -> Snapshot {
    let mut s = Snapshot::of_windows([Rect::new(x, y, 400, 300)]);
    let mut button = node(Some(0), BUTTON, (x + 20, y + 20, 60, 20));
    button.name = Some(Private::new(BUTTON_NAME));
    button.automation_id = Some(Private::new(BUTTON_ID));
    s.add_tree(
        0,
        identity(),
        vec![node(None, WINDOW, (x, y, 400, 300)), button],
    );
    s
}

/// An arrow pointing at the button, in the capture's pixels.
fn arrow_at_button() -> Annotation {
    Annotation::Arrow {
        start: Point::new(80.0, 80.0),
        end: Point::new(20.0, 15.0),
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    }
}

fn text(x: f32, y: f32, words: &str) -> Annotation {
    Annotation::Text {
        position: Point::new(x, y),
        text: words.into(),
        color: Color::red(),
        font_size: 14.0,
    }
}

fn redact(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Redact {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        color: Color::new(0.0, 0.0, 0.0, 1.0),
    }
}

fn press_char(v: &mut HistoryView, c: char) -> Outcome {
    v.key(KeyPress {
        mods: Mods::default(),
        key: Some(Key::Char(c)),
        pressed: true,
    })
}

fn middle((x, y, w, h): (f32, f32, f32, f32)) -> (f32, f32) {
    (x + w / 2.0, y + h / 2.0)
}

/// A desktop of 1600 x 900 at (-100, 0), with the app's window at `at`.
struct Fake {
    seen: Vec<Seen>,
    walked: Snapshot,
}

impl Fake {
    fn new(at: (i32, i32)) -> Self {
        Fake {
            seen: vec![Seen {
                window: DetectedWindow {
                    rect: (at.0, at.1, 400, 300),
                    handle: 2,
                    pid: 4242,
                    caption: true,
                },
                identity: Some(identity()),
            }],
            walked: walked(at.0, at.1),
        }
    }
}

impl Desktop for Fake {
    fn area(&mut self) -> Rect {
        Rect::new(-100, 0, 1600, 900)
    }

    fn windows(&mut self) -> Vec<Seen> {
        self.seen.clone()
    }

    fn raise(&mut self, _: &DetectedWindow) -> bool {
        panic!("nothing is over the app's window, so nothing comes forward")
    }

    fn grab(&mut self) -> Result<CapturedScreen, String> {
        Ok(CapturedScreen {
            pixels: vec![60u8; 1600 * 900 * 4],
            width: 1600,
            height: 900,
            x_offset: -100,
            y_offset: 0,
            scale_factor: 1.0,
        })
    }

    fn walk(&mut self, _: Rect, _: &[DetectedWindow], _: &[usize]) -> PendingSnapshot {
        let (tx, pending) = PendingSnapshot::channel(Instant::now() + Duration::from_secs(5));
        tx.send(Some(self.walked.clone()));
        pending
    }
}

// ───────────── which entries can be taken again ─────────────

#[test]
fn only_an_entry_kept_with_ui_elements_can_be_taken_again() {
    let home = Home::new("has");
    let plain = home.entry(1, vec![arrow_at_button()], false);
    let anchored = home.entry(2, vec![arrow_at_button()], true);
    let newest_plain = home.entry(3, vec![arrow_at_button()], false);
    assert!(!history::has_anchors(&plain));
    assert!(history::has_anchors(&anchored));
    assert!(!history::has_anchors(&newest_plain));
    // The newest that can be, not the newest.
    assert_eq!(history::newest_with_anchors(), Some(anchored));
    // A capture with no markup, or a damaged one, can't.
    let bare = home.root.join("history").join("1800000999999.png");
    std::fs::write(&bare, b"\x89PNG\r\n\x1a\n").unwrap();
    assert!(!history::has_anchors(&bare));
    std::fs::write(history::markup_path(&bare), b"{not json").unwrap();
    assert!(!history::has_anchors(&bare));
}

#[test]
fn with_no_entry_kept_with_ui_elements_there_is_nothing_to_retake() {
    let home = Home::new("none");
    home.entry(1, vec![arrow_at_button()], false);
    assert_eq!(history::newest_with_anchors(), None);
}

// ───────────── the History window ─────────────

#[test]
fn the_retake_row_is_hidden_when_no_entry_has_ui_elements() {
    let home = Home::new("hidden");
    home.entry(1, vec![arrow_at_button()], false);
    let mut v = HistoryView::new();
    v.wait_for_thumbnails();
    assert!(!v.retake_shown());
    v.key(KeyPress {
        mods: Mods::default(),
        key: Some(Key::Named(Named::Home)),
        pressed: true,
    });
    assert_eq!(press_char(&mut v, 'r'), Outcome::Nothing);
    assert_eq!(press_char(&mut v, 'w'), Outcome::Nothing);
    let labels: Vec<String> = v.snapshot().controls.into_iter().map(|c| c.label).collect();
    assert!(
        !labels.iter().any(|l| l.contains("with its marks")),
        "{labels:?}"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn r_takes_the_picked_entry_again_and_w_saves_it_with_a_recording() {
    let home = Home::new("keys");
    let anchored = home.entry(1, vec![arrow_at_button()], true);
    home.entry(2, vec![arrow_at_button()], false);
    let mut v = HistoryView::new();
    v.wait_for_thumbnails();
    assert!(v.retake_shown());
    assert!(!v.can_retake(0));
    assert!(v.can_retake(1));

    // Nothing picked yet: nothing happens.
    assert_eq!(press_char(&mut v, 'r'), Outcome::Nothing);
    // The newest has no recorded UI elements: greyed out, said so.
    v.set_focus(Focus::Capture(0));
    assert_eq!(press_char(&mut v, 'r'), Outcome::Nothing);
    assert_eq!(v.act(Act::SaveRecording), Outcome::Nothing);
    let snap = v.snapshot();
    let retake = snap
        .controls
        .iter()
        .find(|c| c.label.starts_with("Retake with marks"))
        .expect("the Retake button");
    assert_eq!(retake.role, Role::Button);
    assert_eq!(
        retake.label,
        "Retake with marks (capture 1 has no recorded UI elements)"
    );
    assert_eq!(v.current(), Some(0));

    // The older one has.
    v.set_focus(Focus::Capture(1));
    assert_eq!(press_char(&mut v, 'r'), Outcome::Retake(anchored.clone()));
    assert_eq!(
        press_char(&mut v, 'w'),
        Outcome::SaveRecording(anchored.clone())
    );
    let labels: Vec<String> = v.snapshot().controls.into_iter().map(|c| c.label).collect();
    assert!(labels.contains(&"Take capture 2 again with its marks".to_string()));
    assert!(labels.contains(&"Save capture 2 with a recording for screen-mark reshoot".to_string()));
    assert!(
        labels.iter().any(|l| l.starts_with("Capture 2 of 2")
            && l.contains("it can be taken again with its marks")),
        "{labels:?}"
    );

    // Clicking the buttons does the same.
    let (x, y) = middle(Act::Retake.rect());
    assert_eq!(v.click(x, y), Outcome::Retake(anchored.clone()));
    let (x, y) = middle(Act::SaveRecording.rect());
    assert_eq!(v.click(x, y), Outcome::SaveRecording(anchored));
}

#[cfg(target_os = "windows")]
#[test]
fn the_retake_row_sits_above_the_others_and_comes_first_in_reading_order() {
    let home = Home::new("order");
    home.entry(1, vec![arrow_at_button()], true);
    let mut v = HistoryView::new();
    v.wait_for_thumbnails();
    let (rx, ry, rw, _) = Act::Retake.rect();
    let (sx, sy, _, _) = Act::SaveRecording.rect();
    let (cx, cy, _, ch) = Act::Copy.rect();
    assert_eq!(rx, cx);
    assert_eq!(sy, ry);
    assert!(sx > rx + rw);
    assert!(ry + 28.0 < cy, "above the row along the bottom");
    assert!(cy + ch <= WIN_H as f32);
    for act in Act::RETAKE.iter().chain(Act::ALL.iter()) {
        let (x, _, w, _) = act.rect();
        assert!(x + w <= WIN_W as f32 - 16.0, "{act:?} fits");
    }
    // Tab from the last capture reaches the Retake row first.
    v.set_focus(Focus::Capture(0));
    v.key(KeyPress {
        mods: Mods::default(),
        key: Some(Key::Named(Named::Tab)),
        pressed: true,
    });
    assert_eq!(v.focus(), Some(Focus::Action(Act::Retake)));
    v.key(KeyPress {
        mods: Mods::default(),
        key: Some(Key::Named(Named::Tab)),
        pressed: true,
    });
    assert_eq!(v.focus(), Some(Focus::Action(Act::SaveRecording)));
    v.key(KeyPress {
        mods: Mods::default(),
        key: Some(Key::Named(Named::Tab)),
        pressed: true,
    });
    assert_eq!(v.focus(), Some(Focus::Action(Act::Copy)));
    // The window still draws.
    let pixmap = v.render();
    assert_eq!((pixmap.width(), pixmap.height()), (WIN_W, WIN_H));
}

#[cfg(target_os = "windows")]
#[test]
fn deleting_the_last_entry_with_ui_elements_hides_the_row() {
    let home = Home::new("delete");
    home.entry(1, vec![arrow_at_button()], false);
    home.entry(2, vec![arrow_at_button()], true);
    let mut v = HistoryView::new();
    v.wait_for_thumbnails();
    assert!(v.retake_shown());
    v.set_focus(Focus::Capture(0));
    v.set_focus(Focus::Action(Act::Retake));
    assert_eq!(v.act(Act::Delete), Outcome::Redraw);
    assert!(!v.retake_shown());
    assert_eq!(history::newest_with_anchors(), None);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn elsewhere_the_retake_row_never_shows() {
    let home = Home::new("linux");
    home.entry(1, vec![arrow_at_button()], true);
    let mut v = HistoryView::new();
    v.wait_for_thumbnails();
    assert!(!v.retake_shown());
    v.set_focus(Focus::Capture(0));
    assert_eq!(press_char(&mut v, 'r'), Outcome::Nothing);
    assert!(screen_mark::retake::unavailable().is_some());
}

// ───────────── the overlay a retake opens ─────────────

#[test]
fn a_retake_opens_the_overlay_on_the_region_with_its_marks_held() {
    let home = Home::new("land");
    let png = home.entry(
        1,
        vec![arrow_at_button(), text(150.0, 150.0, "Click Save")],
        true,
    );
    // The window moved 200 to the right and 100 down.
    let mut desktop = Fake::new((290, 120));
    let (recording, taken) = take_entry(&png, &mut desktop).expect("taken again");
    assert_eq!(recording.annotations.len(), 2);
    assert_eq!(taken.placement.region, Rect::new(300, 130, 300, 200));
    let o = land(taken, &Config::default());
    // The desktop starts at x = -100: the region is at (400, 130) in the
    // picture.
    let sel = o.selection.unwrap();
    assert_eq!(
        (sel.x, sel.y, sel.width, sel.height),
        (400.0, 130.0, 300.0, 200.0)
    );
    match &o.annotations[1] {
        Annotation::Text { position, .. } => assert_eq!((position.x, position.y), (550.0, 280.0)),
        other => panic!("{other:?}"),
    }
    assert!(o.hold.retake_pending());
    assert!(o.hold.retake.as_ref().unwrap().unplaced.is_empty());
    assert!(!o.finish_on_release);
    assert!(o
        .toast_message
        .as_deref()
        .is_some_and(|m| m.starts_with("Taken again with its marks")));
    // The setting is off: the new History entry keeps no walk.
    assert!(o.anchoring.is_none());
}

#[test]
fn with_the_setting_on_the_retake_keeps_its_walk_for_history() {
    let home = Home::new("walk");
    let png = home.entry(1, vec![arrow_at_button()], true);
    let mut config = Config::default();
    config.general.record_ui_elements = true;
    let (_, taken) = take_entry(&png, &mut Fake::new((90, 20))).unwrap();
    let o = land(taken, &config);
    match &o.anchoring {
        Some(Anchoring::Stored(s)) => {
            // In the picture's pixels: the desktop starts at x = -100.
            assert_eq!(s.windows[0].frame, Rect::new(190, 20, 400, 300));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_mark_whose_element_is_gone_is_named_in_the_prompt() {
    let home = Home::new("lost");
    let png = home.entry(1, vec![arrow_at_button()], true);
    let mut desktop = Fake::new((90, 20));
    // The button is gone: only the window is walked.
    desktop.walked = Snapshot::of_windows([Rect::new(90, 20, 400, 300)]);
    desktop
        .walked
        .add_tree(0, identity(), vec![node(None, WINDOW, (90, 20, 400, 300))]);
    let (_, taken) = take_entry(&png, &mut desktop).unwrap();
    let o = land(taken, &Config::default());
    assert_eq!(
        o.hold.retake.as_ref().unwrap().unplaced,
        vec!["mark 1 (Arrow on a Button): not found".to_string()]
    );
    assert!(o
        .toast_message
        .as_deref()
        .is_some_and(|m| m.starts_with("Taken again: 1 of 1 marks stayed where they were")));
}

#[test]
fn a_capture_with_a_redact_box_comes_back_with_the_box_outlined() {
    let home = Home::new("boxes");
    let png = home.entry(
        1,
        vec![
            text(20.0, 120.0, TEXT_UNDER_REDACT),
            redact(10.0, 110.0, 200.0, 30.0),
        ],
        true,
    );
    // A capture with a Redact box keeps only where it was on the screen,
    // so it comes back at the same place whatever the window did.
    let (_, taken) = take_entry(&png, &mut Fake::new((500, 400))).unwrap();
    assert_eq!(taken.placement.region, Rect::new(100, 30, 300, 200));
    let o = land(taken, &Config::default());
    assert!(o.hold.retake_pending());
    let outlines = o.retake_outlines();
    assert_eq!(outlines.len(), 1);
    assert_eq!((outlines[0].x, outlines[0].y), (210.0, 140.0));
    // The text the box covered was never kept, so it doesn't come back.
    assert!(o
        .annotations
        .iter()
        .all(|a| !matches!(a, Annotation::Text { .. })));
}

#[test]
fn a_window_that_is_not_open_is_said_plainly() {
    let home = Home::new("closed");
    let png = home.entry(1, vec![arrow_at_button()], true);
    let mut desktop = Fake::new((90, 20));
    desktop.seen.clear();
    let err = take_entry(&png, &mut desktop).unwrap_err();
    assert_eq!(err, "the window it was taken from isn't open");
    let plain = home.entry(2, vec![arrow_at_button()], false);
    let err = take_entry(&plain, &mut Fake::new((90, 20))).unwrap_err();
    assert_eq!(
        err,
        "That capture has no recorded UI elements to find again"
    );
}

// ───────────── saving with a recording ─────────────

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sm-retake-save-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn saving_with_a_recording_writes_the_image_and_a_recording_without_secrets() {
    let home = Home::new("save");
    let png = home.entry(
        1,
        vec![
            arrow_at_button(),
            text(20.0, 120.0, TEXT_UNDER_REDACT),
            redact(10.0, 110.0, 200.0, 30.0),
        ],
        true,
    );
    let dir = scratch("ok");
    let target = dir.join("login.png");
    let asked = std::cell::Cell::new(None);
    let spec = save_with_recording_to(&png, false, |w, h| {
        asked.set(Some((w, h)));
        Some(target.clone())
    })
    .expect("a popup");
    assert_eq!(asked.get(), Some((W, H)));
    assert_eq!(spec.title, "Saved", "{spec:?}");
    assert!(spec.detail.contains("login.retake.json"), "{}", spec.detail);
    // The image is the History capture as it was saved.
    assert_eq!(
        std::fs::read(&target).unwrap(),
        std::fs::read(&png).unwrap()
    );
    let recording = std::fs::read(recording_path(&target)).unwrap();
    for planted in [TEXT_UNDER_REDACT, BUTTON_NAME, BUTTON_ID, PROCESS, CLASS] {
        assert!(
            !contains(&recording, planted),
            "{planted} is in the recording"
        );
    }
    let parsed = screen_mark::retake::Recording::read(&recording_path(&target)).unwrap();
    assert_eq!(parsed.image, "login.png");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cancelled_dialog_writes_nothing() {
    let home = Home::new("cancel");
    let png = home.entry(1, vec![arrow_at_button()], true);
    let dir = scratch("cancel");
    assert!(save_with_recording_to(&png, false, |_, _| None).is_none());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_entry_without_ui_elements_is_refused_before_the_dialog() {
    let home = Home::new("refuse");
    let png = home.entry(1, vec![arrow_at_button()], false);
    let spec = save_with_recording_to(&png, false, |_, _| panic!("no dialog")).unwrap();
    assert_eq!(spec.title, "Couldn't save a recording");
    assert_eq!(
        spec.detail,
        "That capture has no recorded UI elements to find again"
    );
}

#[test]
fn the_recording_is_written_beside_a_signed_image_unsigned() {
    let home = Home::new("signed");
    let png = home.entry(1, vec![arrow_at_button()], true);
    let dir = scratch("signed");
    let target = dir.join("shot.png");
    let _ = save_with_recording_to(&png, true, |_, _| Some(target.clone()));
    assert!(target.is_file());
    assert!(recording_path(&target).is_file());
    // Only the image may carry a signature; the recording has none.
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| !n.starts_with("shot.retake.json.")),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
