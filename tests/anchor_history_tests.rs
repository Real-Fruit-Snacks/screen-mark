//! What History keeps of the UI elements recorded with a capture: the ones
//! its marks anchor to, worked out again at every save, in a field 2.5.x
//! reads past; with a Redact box only where it was on the screen, no names
//! with a Pixelate box or where the crop cuts an element.

use std::time::{Duration, Instant};

use screen_mark::anchors::{
    Anchoring, Node, PendingSnapshot, Private, Rect, Snapshot, Step, WindowIdentity,
};
use screen_mark::config::Config;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::{load_editable, markup_path, write_markup, Editable, Markup};
use screen_mark::overlay::selection::Selection;
use screen_mark::tools::{Annotation, ShapeStyle};

const W: u32 = 200;
const H: u32 = 120;

const BUTTON: i32 = 50000;
const EDIT: i32 = 50004;
const WINDOW: i32 = 50032;

/// Planted in element names and AutomationIds, and looked for in what is
/// written.
const SAVE_NAME: &str = "Save hunter2 draft";
const FIELD_NAME: &str = "card 4012888888881881";
const PROCESS: &str = "made-up-app.exe";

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

fn named(mut n: Node, name: &str) -> Node {
    n.name = Some(Private::new(name));
    n.automation_id = Some(Private::new(format!("{name} id")));
    n
}

/// A window filling a 200 x 120 image, as History holds it: a button at
/// (10, 10) and an edit box at (100, 60).
fn snapshot() -> Snapshot {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 200, 120)]);
    s.add_tree(
        0,
        WindowIdentity {
            process: PROCESS.into(),
            class: "MadeUpWindowClass".into(),
            dpi: 144,
        },
        vec![
            node(None, WINDOW, (0, 0, 200, 120)),
            named(node(Some(0), BUTTON, (10, 10, 60, 20)), SAVE_NAME),
            named(node(Some(0), EDIT, (100, 60, 90, 24)), FIELD_NAME),
        ],
    );
    s
}

fn arrow_to(x: f32, y: f32) -> Annotation {
    Annotation::Arrow {
        start: Point::new(x + 40.0, y + 30.0),
        end: Point::new(x, y),
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    }
}

fn rectangle(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Rectangle {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        color: Color::red(),
        thickness: 2.0,
        style: ShapeStyle::Outline,
    }
}

fn redact(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Redact {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        color: Color::new(0.0, 0.0, 0.0, 1.0),
    }
}

fn pixelate(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Pixelate {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        block_size: 8,
    }
}

fn editable(annotations: Vec<Annotation>, anchors: Option<Snapshot>) -> Editable {
    Editable {
        pixels: vec![200; (W * H * 4) as usize],
        width: W,
        height: H,
        annotations,
        anchors,
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "screen-mark-anchor-history-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write `e` as History's markup in `dir`; the markup's text (empty when
/// none was kept).
fn kept(dir: &std::path::Path, e: &Editable) -> String {
    let png = dir.join("capture.png");
    write_markup(&png, e).unwrap();
    std::fs::read_to_string(markup_path(&png)).unwrap_or_default()
}

/// Every file in `dir`, as bytes.
fn every_file(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| (e.path(), std::fs::read(e.path()).unwrap()))
        .collect()
}

fn holds(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[test]
fn history_keeps_the_elements_the_marks_anchor_to_and_reads_them_back() {
    let dir = scratch("kept");
    let e = editable(
        vec![arrow_to(20.0, 20.0), arrow_to(150.0, 15.0)],
        Some(snapshot()),
    );
    let text = kept(&dir, &e);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["version"], 1, "still version 1");
    let anchors = &value["anchors"];
    assert_eq!(anchors["elements"].as_array().unwrap().len(), 1);
    assert_eq!(anchors["elements"][0]["control_type"], BUTTON);
    // History keeps names on this computer.
    assert_eq!(anchors["elements"][0]["name"], SAVE_NAME);
    assert_eq!(anchors["windows"][0]["identity"]["process"], PROCESS);
    assert_eq!(anchors["windows"][0]["identity"]["dpi"], 144);
    assert_eq!(anchors["region"]["window"], 0);
    // The edit box no mark points at is not kept.
    assert!(!text.contains(FIELD_NAME));

    let back = load_editable(&dir.join("capture.png")).unwrap();
    let snap = back.anchors.expect("read back");
    assert_eq!(snap.elements.len(), 1);
    assert_eq!(
        snap.elements[0].path,
        vec![Step {
            control_type: BUTTON,
            index: 0
        }]
    );
    assert_eq!(snap.elements[0].bounds, Rect::new(10, 10, 60, 20));
    assert_eq!(snap.resolve(&back.annotations), vec![Some(0), None]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_save_resolves_the_marks_again() {
    let dir = scratch("again");
    let e = editable(
        vec![arrow_to(20.0, 20.0), rectangle(96.0, 56.0, 98.0, 32.0)],
        Some(snapshot()),
    );
    kept(&dir, &e);
    let mut back = load_editable(&dir.join("capture.png")).unwrap();
    assert_eq!(back.anchors.as_ref().unwrap().elements.len(), 2);
    // The arrow is deleted: its button goes at the next save.
    back.annotations.remove(0);
    let text = kept(&dir, &back);
    assert!(!text.contains(SAVE_NAME), "{text}");
    assert!(text.contains(FIELD_NAME));
    let again = load_editable(&dir.join("capture.png")).unwrap();
    let snap = again.anchors.unwrap();
    assert_eq!(snap.elements.len(), 1);
    assert_eq!(snap.elements[0].control_type, EDIT);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_capture_with_a_redact_box_keeps_only_where_it_was_on_the_screen() {
    let dir = scratch("redact");
    // The box over the edit box; an arrow at the button, clear of it.
    let mut s = snapshot();
    s.origin = (-1820, 80);
    let e = editable(
        vec![arrow_to(20.0, 20.0), redact(98.0, 58.0, 94.0, 28.0)],
        Some(s),
    );
    let scrubbed = e.scrubbed();
    // No window and no element, so Retake with marks takes the same part
    // of the screen again.
    assert_eq!(
        scrubbed.anchors,
        Some(Snapshot {
            origin: (-1820, 80),
            windows: Vec::new(),
            elements: Vec::new(),
        })
    );
    let text = kept(&dir, &e);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value["anchors"]["region"],
        serde_json::json!({"window": null, "x": -1820, "y": 80, "width": W, "height": H})
    );
    assert_eq!(value["anchors"]["windows"], serde_json::json!([]));
    assert_eq!(value["anchors"]["elements"], serde_json::json!([]));
    for (path, bytes) in every_file(&dir) {
        for planted in [
            SAVE_NAME,
            FIELD_NAME,
            PROCESS,
            "MadeUpWindowClass",
            "identity",
            "dpi",
        ] {
            assert!(!holds(&bytes, planted), "{planted} in {}", path.display());
        }
    }
    let back = load_editable(&dir.join("capture.png")).unwrap();
    assert_eq!(back.anchors, scrubbed.anchors);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_capture_with_a_redact_box_and_no_walk_keeps_no_anchors() {
    let dir = scratch("redact-no-walk");
    let e = editable(
        vec![arrow_to(20.0, 20.0), redact(98.0, 58.0, 94.0, 28.0)],
        None,
    );
    assert_eq!(e.scrubbed().anchors, None);
    assert!(!kept(&dir, &e).contains("anchors"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_capture_with_a_pixelate_box_keeps_no_names() {
    let dir = scratch("pixelate");
    let e = editable(
        vec![
            arrow_to(20.0, 20.0),
            rectangle(96.0, 56.0, 98.0, 32.0),
            pixelate(98.0, 58.0, 94.0, 28.0),
        ],
        Some(snapshot()),
    );
    let text = kept(&dir, &e);
    // Anchored all the same, by type and place.
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["anchors"]["elements"].as_array().unwrap().len(), 2);
    for (path, bytes) in every_file(&dir) {
        for planted in [SAVE_NAME, FIELD_NAME, "hunter2", "4012888888881881"] {
            assert!(!holds(&bytes, planted), "{planted} in {}", path.display());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_element_the_crop_cuts_through_keeps_no_name() {
    let dir = scratch("cut");
    // The image ends at x 150: the edit box (100..190) is cut.
    let mut s = snapshot();
    s.elements[2].bounds = Rect::new(100, 60, 120, 24);
    let e = editable(vec![rectangle(96.0, 56.0, 50.0, 32.0)], Some(s.clone()));
    let e = Editable {
        pixels: vec![200; (150 * H * 4) as usize],
        width: 150,
        ..e
    };
    let text = kept(&dir, &e);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let elements = value["anchors"]["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 1, "{text}");
    assert_eq!(elements[0]["control_type"], EDIT);
    assert!(elements[0].get("name").is_none());
    assert!(!text.contains(FIELD_NAME));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn markup_with_anchors_still_opens_in_2_5_1_which_ignores_them() {
    let dir = scratch("old-reader");
    let e = editable(vec![arrow_to(20.0, 20.0)], Some(snapshot()));
    let text = kept(&dir, &e);
    assert!(text.contains("\"anchors\""));
    // 2.5.1's reader, frozen below: it parses the file, finds version 1,
    // and keeps the marks.
    let old: v2_5_1::MarkupFile = serde_json::from_str(&text).expect("2.5.1 reads it");
    assert_eq!(old.version, 1);
    assert_eq!((old.width, old.height), (W, H));
    assert_eq!(old.annotations.len(), 1);
    assert!(matches!(
        old.annotations[0],
        v2_5_1::Annotation::Arrow { end, .. } if end.x == 20.0 && end.y == 20.0
    ));
    // And what 2.5.1 writes back (no anchors) opens here, without them.
    let png = dir.join("capture.png");
    std::fs::write(markup_path(&png), serde_json::to_vec(&old).unwrap()).unwrap();
    let back = load_editable(&png).unwrap();
    assert_eq!(back.anchors, None);
    assert_eq!(back.annotations.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn markup_without_anchors_is_written_as_before() {
    let dir = scratch("none");
    let text = kept(&dir, &editable(vec![arrow_to(20.0, 20.0)], None));
    assert!(!text.contains("anchors"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_hand_edited_window_index_doesnt_stop_the_entry_opening() {
    let dir = scratch("bad-index");
    let e = editable(vec![arrow_to(20.0, 20.0)], Some(snapshot()));
    let text = kept(&dir, &e);
    let text = text.replace("\"window\":0,\"bounds\"", "\"window\":7,\"bounds\"");
    assert!(text.contains("\"window\":7"), "{text}");
    let png = dir.join("capture.png");
    std::fs::write(markup_path(&png), text).unwrap();
    let back = load_editable(&png).unwrap();
    assert!(back.anchors.is_some());
    // Saving it again works out what is left.
    kept(&dir, &back);
    let again = load_editable(&png).unwrap();
    assert!(again.anchors.unwrap().elements.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn re_editing_a_history_entry_shifts_its_elements_with_the_crop() {
    let e = editable(vec![arrow_to(20.0, 20.0)], Some(snapshot()));
    let mut overlay = screen_mark::editor::open(e, 800, 600, (0, 0, 0), &Config::default());
    assert!(matches!(overlay.anchoring, Some(Anchoring::Stored(_))));
    // Crop to x 5..125, y 5..105: the button whole, the edit box cut.
    overlay.selection = Some(Selection {
        x: 5.0,
        y: 5.0,
        width: 120.0,
        height: 100.0,
    });
    let markup = overlay.take_markup().unwrap();
    assert!(markup.walk.is_none());
    let snap = markup.editable.anchors.clone().unwrap();
    let button = snap
        .elements
        .iter()
        .find(|e| e.control_type == BUTTON)
        .unwrap();
    assert_eq!(button.bounds, Rect::new(5, 5, 60, 20));
    assert_eq!(button.name.as_ref().map(|n| n.expose()), Some(SAVE_NAME));
    let field = snap
        .elements
        .iter()
        .find(|e| e.control_type == EDIT)
        .unwrap();
    assert_eq!(field.bounds, Rect::new(95, 55, 25, 24));
    assert_eq!(field.name, None, "cut by the crop");
    assert_eq!(snap.origin, (5, 5));
    // The arrow moved with the crop and still points at the button.
    assert_eq!(
        snap.resolve(&markup.editable.annotations),
        vec![snap.elements.iter().position(|e| e.control_type == BUTTON)]
    );
    // The overlay keeps its list for a later save.
    assert!(matches!(overlay.anchoring, Some(Anchoring::Stored(_))));
}

#[test]
fn a_captures_walk_is_placed_where_the_selection_was_on_the_desktop() {
    // A capture of a desktop that starts at (-1920, 0), and the selection
    // at (100, 80) of it: at (-1820, 80) on the desktop.
    let shot = screen_mark::capture::CapturedScreen {
        pixels: vec![128; 400 * 300 * 4],
        width: 400,
        height: 300,
        x_offset: -1920,
        y_offset: 0,
        scale_factor: 1.0,
    };
    let mut overlay = screen_mark::state::OverlayState::new(shot, &Config::default());
    let (tx, pending) = PendingSnapshot::channel(Instant::now() + Duration::from_secs(5));
    overlay.anchoring = Some(Anchoring::Walk(pending));
    overlay.selection = Some(Selection {
        x: 100.0,
        y: 80.0,
        width: 200.0,
        height: 120.0,
    });
    // The arrow points at (30, 30) of the selection, on the button.
    overlay.annotations = vec![arrow_to(130.0, 110.0)];
    let markup = overlay.take_markup().unwrap();
    assert!(overlay.anchoring.is_none(), "handed over");
    let (_, at) = markup.walk.as_ref().unwrap();
    assert_eq!(*at, (-1820, 80));
    // The walk lands after the overlay closed, in desktop coordinates.
    let mut walked = Snapshot::of_windows([Rect::new(-1840, 60, 200, 120)]);
    walked.add_tree(
        0,
        WindowIdentity {
            process: PROCESS.into(),
            class: "C".into(),
            dpi: 96,
        },
        vec![
            node(None, WINDOW, (-1840, 60, 200, 120)),
            named(node(Some(0), BUTTON, (-1800, 100, 60, 20)), SAVE_NAME),
        ],
    );
    tx.send(Some(walked));
    let e = markup.finish();
    let snap = e.anchors.unwrap();
    assert_eq!(snap.origin, (-1820, 80));
    assert_eq!(snap.elements[1].bounds, Rect::new(20, 20, 60, 20));
    assert!(snap.elements[1].name.is_some(), "inside the selection");
    assert_eq!(snap.resolve(&e.annotations), vec![Some(1)]);
}

#[test]
fn a_walk_that_never_answers_leaves_the_capture_without_anchors_at_its_limit() {
    let e = editable(vec![arrow_to(20.0, 20.0)], None);
    let (tx, pending) = PendingSnapshot::channel(Instant::now() + Duration::from_millis(100));
    let markup = Markup {
        editable: e,
        walk: Some((pending, (0, 0))),
    };
    let started = Instant::now();
    let done = markup.finish();
    assert!(started.elapsed() >= Duration::from_millis(90));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(done.anchors, None);
    assert!(tx.cancelled(), "the walk is told to stop");
}

#[test]
fn the_popup_doesnt_wait_for_a_walk() {
    // The copy and save that make the popup take no markup: whatever the
    // walk does, they finish on their own.
    let dir = scratch("popup");
    let pixels = vec![90u8; 16 * 16 * 4];
    let started = Instant::now();
    let (spec, kept) =
        screen_mark::actions::finish_capture(&pixels, 16, 16, Some(&dir), false, false, None);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(spec.title, "Saved");
    assert!(kept.is_none(), "History is off");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 2.5.1's markup types, frozen as tag v2.5.1 has them
/// (`src/history.rs`, `src/tools/mod.rs`, `src/geometry.rs`).
mod v2_5_1 {
    #[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct Point {
        pub x: f32,
        pub y: f32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct Size {
        pub width: f32,
        pub height: f32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct Color {
        pub r: f32,
        pub g: f32,
        pub b: f32,
        pub a: f32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum ShapeStyle {
        #[default]
        Outline,
        Dashed,
        Filled,
    }

    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum Annotation {
        Arrow {
            start: Point,
            end: Point,
            color: Color,
            thickness: f32,
            #[serde(default)]
            style: ShapeStyle,
        },
        Rectangle {
            top_left: Point,
            size: Size,
            color: Color,
            thickness: f32,
            #[serde(default)]
            style: ShapeStyle,
        },
        Pencil {
            points: Vec<Point>,
            color: Color,
            thickness: f32,
        },
        Text {
            position: Point,
            text: String,
            color: Color,
            font_size: f32,
        },
        Pixelate {
            top_left: Point,
            size: Size,
            block_size: u8,
        },
        Ellipse {
            center: Point,
            radius_x: f32,
            radius_y: f32,
            color: Color,
            thickness: f32,
            #[serde(default)]
            style: ShapeStyle,
        },
        Line {
            start: Point,
            end: Point,
            color: Color,
            thickness: f32,
            #[serde(default)]
            style: ShapeStyle,
        },
        Highlight {
            top_left: Point,
            size: Size,
            color: Color,
        },
        StepMarker {
            position: Point,
            number: u32,
            color: Color,
            size: f32,
        },
        RoundedRect {
            top_left: Point,
            size: Size,
            color: Color,
            thickness: f32,
            radius: f32,
            #[serde(default)]
            style: ShapeStyle,
        },
        Spotlight {
            top_left: Point,
            size: Size,
        },
        Measurement {
            start: Point,
            end: Point,
            color: Color,
        },
        Redact {
            top_left: Point,
            size: Size,
            color: Color,
        },
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    pub struct MarkupFile {
        pub version: u32,
        pub width: u32,
        pub height: u32,
        pub image: String,
        pub annotations: Vec<Annotation>,
    }
}

#[test]
fn an_entry_gone_by_the_time_its_markup_is_written_keeps_nothing() {
    // The markup is written after the popup, once the walk is in, so
    // History can be cleared or the entry deleted before then. Its clean
    // picture and element names must not be left behind on their own.
    let dir = scratch("gone");
    let png = dir.join("capture.png");
    let e = editable(vec![arrow_to(20.0, 20.0)], Some(snapshot()));
    screen_mark::actions::keep_markup(Ok(png.clone()), Some(Markup::new(e)));
    assert!(!markup_path(&png).exists());
    assert!(every_file(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
