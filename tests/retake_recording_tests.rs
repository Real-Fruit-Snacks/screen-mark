//! The recording `screen-mark reshoot` reads, saved beside an image on
//! request: built from what History keeps, never from the overlay's marks;
//! no pixels; no mark a Redact box covers or the crop cut; no element names
//! with a Redact or Pixelate box; versioned; and it says what it holds.

use std::path::{Path, PathBuf};

use screen_mark::anchors::{Node, Private, Rect, Snapshot, WindowIdentity};
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::Editable;
use screen_mark::retake::{recording_path, Recording, RECORDING_VERSION};
use screen_mark::tools::{Annotation, ShapeStyle};

const W: u32 = 200;
const H: u32 = 120;

/// Planted, and looked for in what is written.
const TEXT_UNDER_REDACT: &str = "hunter2 under the box";
const CROPPED_TEXT: &str = "4012888888881881 cut off";
const ELEMENT_NAME: &str = "jane.doe@example.com";
const ELEMENT_ID: &str = "AKIAIOSFODNN7EXAMPLE";
const PROCESS: &str = "planted-app.exe";
const CLASS: &str = "PlantedClass";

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

/// A window filling the image, at (300, 200) on the desktop: a button at
/// (10, 10) and an edit box named `ELEMENT_NAME` at (100, 60).
fn snapshot() -> Snapshot {
    let mut s = Snapshot::of_windows([Rect::new(300, 200, W as i32, H as i32)]);
    let mut field = node(Some(0), 50004, (400, 260, 90, 24));
    field.name = Some(Private::new(ELEMENT_NAME));
    field.automation_id = Some(Private::new(ELEMENT_ID));
    let mut button = node(Some(0), 50000, (310, 210, 60, 20));
    button.name = Some(Private::new("Save"));
    s.add_tree(
        0,
        WindowIdentity {
            process: PROCESS.into(),
            class: CLASS.into(),
            dpi: 96,
        },
        vec![
            node(None, 50032, (300, 200, W as i32, H as i32)),
            button,
            field,
        ],
    );
    s.relative_to(300, 200).within(W, H)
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

fn pixelate(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Pixelate {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        block_size: 8,
    }
}

/// A capture with these marks and the snapshot, its pixels a pattern
/// that would show if they were kept.
fn editable(annotations: Vec<Annotation>) -> Editable {
    Editable {
        pixels: (0..W * H * 4).map(|i| (i % 251) as u8).collect(),
        width: W,
        height: H,
        annotations,
        anchors: Some(snapshot()),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "screen-mark-recording-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Save the recording of `e` beside `capture.png` in a new folder; the
/// file's bytes.
fn saved(name: &str, e: &Editable) -> (PathBuf, Vec<u8>) {
    let dir = scratch(name);
    let image = dir.join("capture.png");
    let recording = Recording::of(e, &image).expect("a recording");
    let path = recording.save_beside(&image).unwrap();
    assert_eq!(path, dir.join("capture.retake.json"));
    let bytes = std::fs::read(&path).unwrap();
    (dir, bytes)
}

fn holds(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[test]
fn a_recording_sits_beside_its_image_named_after_it() {
    assert_eq!(
        recording_path(Path::new("docs/login.png")),
        Path::new("docs/login.retake.json")
    );
    assert_eq!(
        recording_path(Path::new("a.b.webp")),
        Path::new("a.b.retake.json")
    );
}

#[test]
fn a_recording_keeps_the_marks_and_anchors_and_reads_back_the_same() {
    let e = editable(vec![
        arrow_to(20.0, 20.0),
        rectangle(96.0, 56.0, 98.0, 32.0),
        text(10.0, 90.0, "Click Save"),
    ]);
    let (dir, bytes) = saved("round-trip", &e);
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["version"], RECORDING_VERSION);
    assert_eq!(value["image"], "capture.png");
    assert_eq!(value["annotations"].as_array().unwrap().len(), 3);
    assert_eq!(value["anchors"]["elements"].as_array().unwrap().len(), 2);
    assert_eq!(value["anchors"]["region"]["window"], 0);
    let back = Recording::read(&dir.join("capture.retake.json")).unwrap();
    assert_eq!(back, Recording::of(&e, &dir.join("capture.png")).unwrap());
    assert!(!back.has_boxes());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_recording_says_what_it_holds() {
    let e = editable(vec![
        arrow_to(20.0, 20.0),
        rectangle(96.0, 56.0, 98.0, 32.0),
        text(10.0, 90.0, "Click Save"),
    ]);
    let r = Recording::of(&e, Path::new("capture.png")).unwrap();
    assert_eq!(
        r.holds,
        vec![
            "where the capture was on the screen",
            "the program file name, window class, DPI and place of 1 window",
            "the control type, place and path of 2 UI elements",
            "the names of 2 UI elements, which can hold any text the program shows",
            "the AutomationIds of 1 UI element",
            "the kind, place, size and colour of 3 marks",
            "the words of 1 Text mark",
            "no pixels of the capture",
        ]
    );
    let with_box = editable(vec![arrow_to(20.0, 20.0), pixelate(0.0, 100.0, 10.0, 10.0)]);
    let r = Recording::of(&with_box, Path::new("capture.png")).unwrap();
    assert!(
        !r.holds.iter().any(|h| h.contains("names")),
        "{:?}",
        r.holds
    );
}

#[test]
fn a_recording_holds_no_pixels() {
    let e = editable(vec![arrow_to(20.0, 20.0)]);
    let (dir, bytes) = saved("no-pixels", &e);
    // A PNG in base64 starts so; the pattern of the pixels would show as a
    // run of their values.
    assert!(!holds(&bytes, "iVBORw0KGgo"));
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "anchors",
            "annotations",
            "height",
            "holds",
            "image",
            "version",
            "width"
        ]
    );
    assert_eq!(value["image"], "capture.png", "a file name, not a picture");
    assert!(bytes.len() < 8 * 1024, "{} bytes", bytes.len());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_text_mark_under_a_redact_box_is_not_in_the_recording() {
    let e = editable(vec![
        arrow_to(20.0, 20.0),
        text(100.0, 60.0, TEXT_UNDER_REDACT),
        redact(90.0, 50.0, 110.0, 40.0),
    ]);
    let (dir, bytes) = saved("text-redact", &e);
    for planted in [
        "hunter2",
        TEXT_UNDER_REDACT,
        ELEMENT_NAME,
        ELEMENT_ID,
        PROCESS,
        CLASS,
    ] {
        assert!(!holds(&bytes, planted), "{planted}");
    }
    // Only where it was on the screen, so it can be taken again; the
    // Redact box is in it, for a person to check.
    let r = Recording::read(&dir.join("capture.retake.json")).unwrap();
    assert!(r.has_boxes());
    assert_eq!(r.anchors.region.window, None);
    assert_eq!(
        r.anchors.region.rect,
        Rect::new(300, 200, W as i32, H as i32)
    );
    assert!(r.anchors.snapshot.windows.is_empty());
    assert!(r.anchors.snapshot.elements.is_empty());
    assert_eq!(r.annotations.len(), 2, "the arrow and the box");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_text_mark_the_crop_cut_is_not_in_the_recording() {
    let e = editable(vec![
        arrow_to(20.0, 20.0),
        // Runs past the right edge.
        text(150.0, 100.0, CROPPED_TEXT),
    ]);
    let (dir, bytes) = saved("text-cropped", &e);
    assert!(!holds(&bytes, "4012888888881881"));
    let r = Recording::read(&dir.join("capture.retake.json")).unwrap();
    assert_eq!(r.annotations.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_element_name_under_a_pixelate_box_is_not_in_the_recording() {
    let e = editable(vec![
        rectangle(96.0, 56.0, 98.0, 32.0),
        pixelate(98.0, 58.0, 94.0, 28.0),
    ]);
    let (dir, bytes) = saved("name-pixelate", &e);
    for planted in [ELEMENT_NAME, ELEMENT_ID, "jane.doe", "Save"] {
        assert!(!holds(&bytes, planted), "{planted}");
    }
    // Anchored all the same, by its path and type.
    let r = Recording::read(&dir.join("capture.retake.json")).unwrap();
    assert_eq!(r.anchors.snapshot.elements.len(), 1);
    assert_eq!(r.anchors.snapshot.elements[0].control_type, 50004);
    assert!(r.has_boxes());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_planted_secret_at_once_stays_out() {
    let e = editable(vec![
        arrow_to(20.0, 20.0),
        text(100.0, 60.0, TEXT_UNDER_REDACT),
        redact(90.0, 50.0, 110.0, 40.0),
        text(150.0, 100.0, CROPPED_TEXT),
        pixelate(0.0, 100.0, 20.0, 20.0),
    ]);
    let (dir, bytes) = saved("all", &e);
    for planted in [
        "hunter2",
        "4012888888881881",
        ELEMENT_NAME,
        ELEMENT_ID,
        PROCESS,
        CLASS,
    ] {
        assert!(!holds(&bytes, planted), "{planted}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn it_is_built_from_what_history_keeps_not_from_the_marks_as_drawn() {
    // A Text mark drawn before a Redact box over it is drawn into the
    // picture by History, and so isn't a mark in the recording.
    let e = editable(vec![
        text(100.0, 60.0, TEXT_UNDER_REDACT),
        redact(90.0, 50.0, 110.0, 40.0),
    ]);
    let r = Recording::of(&e, Path::new("capture.png")).unwrap();
    assert_eq!(r.annotations, e.scrubbed().annotations);
    assert_eq!(r.annotations.len(), 1);
}

#[test]
fn a_capture_without_anchors_or_marks_has_no_recording() {
    let mut e = editable(vec![arrow_to(20.0, 20.0)]);
    e.anchors = None;
    assert_eq!(Recording::of(&e, Path::new("capture.png")), None);
    let e = editable(vec![text(150.0, 100.0, CROPPED_TEXT)]);
    assert_eq!(
        Recording::of(&e, Path::new("capture.png")),
        None,
        "every mark drawn in: nothing to put back"
    );
}

#[test]
fn a_recording_of_another_version_or_naming_another_folder_is_refused() {
    let e = editable(vec![arrow_to(20.0, 20.0)]);
    let r = Recording::of(&e, Path::new("capture.png")).unwrap();
    let json = String::from_utf8(r.to_json().unwrap()).unwrap();
    assert!(Recording::from_json(json.as_bytes()).is_ok());

    let newer = json.replace("\"version\": 1", "\"version\": 2");
    let why = Recording::from_json(newer.as_bytes()).unwrap_err();
    assert!(why.contains("newer version of Screen Mark"), "{why}");

    let none = json.replace("\"version\": 1,", "");
    assert!(Recording::from_json(none.as_bytes()).is_err());
    assert!(Recording::from_json(b"{}").is_err());
    assert!(Recording::from_json(b"not json").is_err());

    for outside in ["../capture.png", "sub/capture.png", "C:\\\\x.png", ""] {
        let moved = json.replace("\"capture.png\"", &format!("\"{outside}\""));
        let why = Recording::from_json(moved.as_bytes()).unwrap_err();
        assert!(why.contains("outside its folder"), "{outside}: {why}");
    }
}
