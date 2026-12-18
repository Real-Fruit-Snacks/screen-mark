//! Retake with marks: finding a capture's window and elements again on a
//! screen that has changed, and where its marks go, from made-up trees.

use screen_mark::anchors::{Node, Private, Rect, Snapshot, WindowIdentity};
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::retake::{
    control_type_name, find_element, find_window, place, window_over, Lost, Placement, Refusal,
    Unplaced, WindowProblem,
};
use screen_mark::tools::{Annotation, ShapeStyle};

const BUTTON: i32 = 50000;
const EDIT: i32 = 50004;
const LIST_ITEM: i32 = 50007;
const LIST: i32 = 50008;
const WINDOW: i32 = 50032;
const PANE: i32 = 50033;

const PROCESS: &str = "made-up-app.exe";
const CLASS: &str = "MadeUpWindowClass";
/// Planted in an element name, and looked for in what is reported.
const SECRET_NAME: &str = "second hunter2";

/// The screens: one 1920 x 1080.
const DESKTOP: Rect = Rect::new(0, 0, 1920, 1080);
/// The capture: 300 x 200 at (100, 30) on the desktop.
const W: u32 = 300;
const H: u32 = 200;

fn identity(dpi: u32) -> WindowIdentity {
    WindowIdentity {
        process: PROCESS.into(),
        class: CLASS.into(),
        dpi,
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

fn named(mut n: Node, name: &str) -> Node {
    n.name = Some(Private::new(name));
    n
}

/// The app's window with its top left corner at (x, y), at `scale` times
/// its size at 96 DPI, and its button `nudge` pixels further right:
///
/// ```text
/// 0 window (0,0 400x300)
/// ├─ 1 pane
/// │  ├─ 2 button "Save" (20,20 60x20)
/// │  └─ 3 list (20,60 200x100)
/// │     ├─ 4 item "first" (20,60 200x20)
/// │     └─ 5 item "second hunter2" (20,80 200x20)
/// └─ 6 edit "query" (190,20 100x24)
/// ```
fn app_tree(x: i32, y: i32, scale: f32, nudge: i32) -> Vec<Node> {
    let s = |v: i32| (v as f32 * scale).round() as i32;
    let at = |(bx, by, bw, bh): (i32, i32, i32, i32)| (x + s(bx), y + s(by), s(bw), s(bh));
    vec![
        node(None, WINDOW, at((0, 0, 400, 300))),
        node(Some(0), PANE, at((0, 0, 400, 300))),
        named(node(Some(1), BUTTON, at((20 + nudge, 20, 60, 20))), "Save"),
        node(Some(1), LIST, at((20, 60, 200, 100))),
        named(node(Some(3), LIST_ITEM, at((20, 60, 200, 20))), "first"),
        named(node(Some(3), LIST_ITEM, at((20, 80, 200, 20))), SECRET_NAME),
        named(node(Some(0), EDIT, at((190, 20, 100, 24))), "query"),
    ]
}

/// A walk of the screen with the app's window at (x, y).
fn screen_with_app(x: i32, y: i32, dpi: u32, nudge: i32) -> Snapshot {
    let scale = dpi as f32 / 96.0;
    let size = |v: i32| (v as f32 * scale).round() as i32;
    let mut s = Snapshot::of_windows([Rect::new(x, y, size(400), size(300))]);
    s.add_tree(0, identity(dpi), app_tree(x, y, scale, nudge));
    s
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

fn step_at(x: f32, y: f32) -> Annotation {
    Annotation::StepMarker {
        position: Point::new(x, y),
        number: 1,
        color: Color::red(),
        size: 28.0,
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

fn text_at(x: f32, y: f32) -> Annotation {
    Annotation::Text {
        position: Point::new(x, y),
        text: "Click here".into(),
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

/// The capture's marks, in its pixels: an arrow at the button, a Text
/// mark, a rectangle around the second list item and a step marker on
/// the edit box.
fn marks() -> Vec<Annotation> {
    vec![
        arrow_to(20.0, 20.0),
        text_at(150.0, 150.0),
        rectangle(8.0, 68.0, 204.0, 24.0),
        step_at(230.0, 22.0),
    ]
}

/// What History keeps of a capture of 300 x 200 at (100, 30), with the
/// app's window at (90, 20) at 96 DPI.
fn stored(annotations: &[Annotation]) -> Snapshot {
    screen_with_app(90, 20, 96, 0)
        .relative_to(100, 30)
        .within(W, H)
        .anchored(annotations, W, H)
        .snapshot
}

fn placed(fresh: &Snapshot) -> Placement {
    let m = marks();
    place(W, H, &m, &stored(&m), fresh, DESKTOP).expect("placed")
}

fn head(a: &Annotation) -> (f32, f32) {
    match a {
        Annotation::Arrow { end, .. } => (end.x, end.y),
        _ => panic!("not an arrow"),
    }
}

#[test]
fn the_stored_capture_anchors_three_of_its_four_marks() {
    let m = marks();
    let s = stored(&m);
    let anchored = s.resolve(&m);
    assert!(anchored[0].is_some(), "arrow on the button");
    assert!(anchored[1].is_none(), "Text moves with the region");
    assert!(anchored[2].is_some(), "rectangle around the item");
    assert!(anchored[3].is_some(), "step marker on the edit box");
    assert_eq!(s.origin, (100, 30));
}

#[test]
fn marks_follow_their_elements_to_where_the_window_went() {
    // The window moved from (90, 20) to (390, 220), and the button 20
    // pixels to the right within it.
    let p = placed(&screen_with_app(390, 220, 96, 20));
    assert_eq!(p.region, Rect::new(400, 230, W as i32, H as i32));
    assert_eq!(p.scale, 1.0);
    assert!(p.unplaced.is_empty(), "{:?}", p.unplaced);
    assert_eq!(p.followed, 3);
    // The arrow's head is on the same spot of the button, 20 further right.
    assert_eq!(head(&p.annotations[0]), (40.0, 20.0));
    match &p.annotations[0] {
        Annotation::Arrow { start, .. } => assert_eq!((start.x, start.y), (90.0, 70.0)),
        _ => unreachable!(),
    }
    // The Text mark stays where it was in the region.
    assert_eq!(p.annotations[1], text_at(150.0, 150.0));
    // The rectangle and step marker are where they were: their elements
    // moved with the window.
    assert_eq!(p.annotations[2], rectangle(8.0, 68.0, 204.0, 24.0));
    assert_eq!(p.annotations[3], step_at(230.0, 22.0));
}

#[test]
fn a_window_that_hasnt_moved_gives_the_same_marks() {
    let p = placed(&screen_with_app(90, 20, 96, 0));
    assert_eq!(p.region, Rect::new(100, 30, W as i32, H as i32));
    assert_eq!(p.annotations, marks());
}

/// A fresh screen with these windows of the app (or `other` programs),
/// front to back, none walked.
fn windows(frames: &[(i32, i32, &str, &str)]) -> Snapshot {
    let mut s = Snapshot::of_windows(frames.iter().map(|&(x, y, _, _)| Rect::new(x, y, 400, 300)));
    for (w, &(_, _, process, class)) in s.windows.iter_mut().zip(frames) {
        w.identity = Some(WindowIdentity {
            process: process.into(),
            class: class.into(),
            dpi: 96,
        });
    }
    s
}

#[test]
fn the_window_is_the_one_where_it_was_or_the_only_one() {
    let s = stored(&marks());
    let region = s.region(W, H).window.expect("placed by its window");
    // The only one of its program and class, wherever it is now.
    let fresh = windows(&[(0, 0, "other.exe", CLASS), (500, 400, PROCESS, CLASS)]);
    assert_eq!(find_window(&s, region, &fresh), Ok(1));
    // The program's file name is compared without regard to case.
    let fresh = windows(&[(500, 400, "MADE-UP-APP.EXE", CLASS)]);
    assert_eq!(find_window(&s, region, &fresh), Ok(0));
    // Of two, the one where it was.
    let fresh = windows(&[(500, 400, PROCESS, CLASS), (90, 20, PROCESS, CLASS)]);
    assert_eq!(find_window(&s, region, &fresh), Ok(1));
    // Of two, neither where it was: not guessed.
    let fresh = windows(&[(500, 400, PROCESS, CLASS), (0, 0, PROCESS, CLASS)]);
    assert_eq!(find_window(&s, region, &fresh), Err(WindowProblem::Several));
    // Two where it was: not guessed either.
    let fresh = windows(&[(90, 20, PROCESS, CLASS), (90, 20, PROCESS, CLASS)]);
    assert_eq!(find_window(&s, region, &fresh), Err(WindowProblem::Several));
    // Another class of the same program is another window.
    let fresh = windows(&[(90, 20, PROCESS, "Dialog")]);
    assert_eq!(
        find_window(&s, region, &fresh),
        Err(WindowProblem::NotFound)
    );
    // A window known only by where it is can't be it.
    let fresh = Snapshot::of_windows([Rect::new(90, 20, 400, 300)]);
    assert_eq!(
        find_window(&s, region, &fresh),
        Err(WindowProblem::NotFound)
    );
}

#[test]
fn a_capture_whose_window_cant_be_told_apart_or_found_is_refused() {
    let m = marks();
    let s = stored(&m);
    let several = windows(&[(500, 400, PROCESS, CLASS), (0, 0, PROCESS, CLASS)]);
    assert_eq!(
        place(W, H, &m, &s, &several, DESKTOP),
        Err(Refusal::Window(WindowProblem::Several))
    );
    let none = windows(&[(0, 0, "other.exe", CLASS)]);
    assert_eq!(
        place(W, H, &m, &s, &none, DESKTOP),
        Err(Refusal::Window(WindowProblem::NotFound))
    );
}

#[test]
fn a_region_partly_off_the_screens_is_refused() {
    let m = marks();
    let fresh = screen_with_app(1700, 20, 96, 0);
    assert_eq!(
        place(W, H, &m, &stored(&m), &fresh, DESKTOP),
        Err(Refusal::OffScreen)
    );
}

#[test]
fn a_dpi_change_scales_the_region_and_the_marks_by_the_ratio() {
    // The window went to a 150% screen: 144 DPI where it was 96.
    let p = placed(&screen_with_app(90, 20, 144, 0));
    assert_eq!(p.scale, 1.5);
    // The capture's corner was (10, 10) into the window: 15 at 150%.
    assert_eq!(p.region, Rect::new(105, 35, 450, 300));
    assert!(p.unplaced.is_empty(), "{:?}", p.unplaced);
    // The arrow's head is on the same spot of the button; the arrow is
    // half as long again, and as thick.
    match &p.annotations[0] {
        Annotation::Arrow {
            start,
            end,
            thickness,
            ..
        } => {
            assert_eq!((end.x, end.y), (30.0, 30.0));
            assert_eq!((start.x, start.y), (105.0, 105.0));
            assert_eq!(*thickness, 4.5);
        }
        _ => unreachable!(),
    }
    // The Text mark moves and grows with the region.
    match &p.annotations[1] {
        Annotation::Text {
            position,
            font_size,
            ..
        } => {
            assert_eq!((position.x, position.y), (225.0, 225.0));
            assert_eq!(*font_size, 24.0);
        }
        _ => unreachable!(),
    }
    // The rectangle fits the item as it did.
    match &p.annotations[2] {
        Annotation::Rectangle { top_left, size, .. } => {
            assert_eq!((top_left.x, top_left.y), (12.0, 102.0));
            assert_eq!((size.width, size.height), (306.0, 36.0));
        }
        _ => unreachable!(),
    }
}

#[test]
fn a_rectangle_is_fitted_to_its_elements_new_bounds() {
    let m = marks();
    let mut fresh = screen_with_app(90, 20, 96, 0);
    // The second item is twice as tall now.
    let item = fresh
        .elements
        .iter()
        .position(|e| e.name.as_ref().map(|n| n.expose()) == Some(SECRET_NAME))
        .unwrap();
    fresh.elements[item].bounds.height = 40;
    let p = place(W, H, &m, &stored(&m), &fresh, DESKTOP).unwrap();
    match &p.annotations[2] {
        Annotation::Rectangle { top_left, size, .. } => {
            assert_eq!((top_left.x, top_left.y), (8.0, 66.0));
            assert_eq!((size.width, size.height), (204.0, 48.0));
        }
        _ => unreachable!(),
    }
}

/// The stored element the rectangle around the second item anchors to.
fn second_item(s: &Snapshot) -> &screen_mark::anchors::Element {
    s.elements
        .iter()
        .find(|e| e.control_type == LIST_ITEM)
        .expect("kept")
}

/// The app's window at (90, 20), its list holding these items.
fn with_items(items: &[(&str, bool)]) -> Snapshot {
    let mut nodes = app_tree(90, 20, 1.0, 0);
    nodes.truncate(4); // the window, the pane, the button and the list
    for (i, &(name, offscreen)) in items.iter().enumerate() {
        let mut n = named(
            node(Some(3), LIST_ITEM, (110, 80 + 20 * i as i32, 200, 20)),
            name,
        );
        n.offscreen = offscreen;
        nodes.push(n);
    }
    let mut s = Snapshot::of_windows([Rect::new(90, 20, 400, 300)]);
    s.add_tree(0, identity(96), nodes);
    s
}

#[test]
fn an_element_is_found_by_its_path_type_and_name() {
    let s = stored(&marks());
    let item = second_item(&s);
    // Where it was.
    let fresh = with_items(&[("first", false), (SECRET_NAME, false)]);
    let found = find_element(item, &fresh, 0).unwrap();
    assert_eq!(
        fresh.elements[found].name.as_ref().unwrap().expose(),
        SECRET_NAME
    );
    // A row added above it: its path changed, its name finds it.
    let fresh = with_items(&[("new", false), ("first", false), (SECRET_NAME, false)]);
    let found = find_element(item, &fresh, 0).unwrap();
    assert_eq!(fresh.elements[found].bounds.y, 120);
    // Something else at its path is not it.
    let fresh = with_items(&[("first", false), ("another", false)]);
    assert_eq!(find_element(item, &fresh, 0), Err(Lost::Missing));
    // Two with its name, neither at its path: not guessed.
    let fresh = with_items(&[
        ("new", false),
        ("first", false),
        (SECRET_NAME, false),
        (SECRET_NAME, false),
    ]);
    assert_eq!(find_element(item, &fresh, 0), Err(Lost::Twice));
    // Offscreen now (scrolled out of view): not it.
    let fresh = with_items(&[("first", false), (SECRET_NAME, true)]);
    assert_eq!(find_element(item, &fresh, 0), Err(Lost::Missing));
}

#[test]
fn without_names_an_element_is_found_only_at_its_path() {
    // A capture with a Pixelate box keeps no names.
    let m = marks();
    let s = stored(&m).without_names();
    let item = second_item(&s);
    let fresh = with_items(&[("first", false), ("renamed", false)]);
    assert!(find_element(item, &fresh, 0).is_ok(), "same path and type");
    let fresh = with_items(&[("new", false), ("first", false), (SECRET_NAME, false)]);
    let found = find_element(item, &fresh, 0).unwrap();
    // The path alone finds what is there now: the row that took its place.
    assert_eq!(fresh.elements[found].bounds.y, 100);
    let fresh = with_items(&[("first", false)]);
    assert_eq!(find_element(item, &fresh, 0), Err(Lost::Missing));
}

#[test]
fn marks_whose_elements_are_gone_are_listed_and_move_with_the_region() {
    let m = marks();
    // The list holds only its first item now.
    let fresh = with_items(&[("first", false)]);
    let p = place(W, H, &m, &stored(&m), &fresh, DESKTOP).unwrap();
    assert_eq!(
        p.unplaced,
        vec![
            Unplaced {
                mark: 3,
                kind: "Rectangle",
                control_type: LIST_ITEM,
                why: Lost::Missing,
            },
            // The edit box isn't in this tree.
            Unplaced {
                mark: 4,
                kind: "Step marker",
                control_type: EDIT,
                why: Lost::Missing,
            },
        ]
    );
    assert_eq!(p.followed, 1);
    // Left where they were in the region.
    assert_eq!(p.annotations[2], m[2]);
    assert_eq!(p.annotations[3], m[3]);
    let said: Vec<String> = p.unplaced.iter().map(Unplaced::describe).collect();
    assert_eq!(
        said,
        vec![
            "mark 3 (Rectangle on a ListItem): not found",
            "mark 4 (Step marker on an Edit): not found",
        ]
    );
    for line in &said {
        assert!(!line.contains("hunter2") && !line.contains("query"));
    }
}

#[test]
fn a_mark_whose_window_is_gone_is_listed_with_why() {
    // The arrow points at a button in a second window, in front.
    let mut front =
        Snapshot::of_windows([Rect::new(150, 50, 100, 60), Rect::new(90, 20, 400, 300)]);
    front.add_tree(
        0,
        WindowIdentity {
            process: "dialog.exe".into(),
            class: "Dialog".into(),
            dpi: 96,
        },
        vec![
            node(None, WINDOW, (150, 50, 100, 60)),
            named(node(Some(0), BUTTON, (160, 60, 50, 20)), "OK"),
        ],
    );
    front.add_tree(1, identity(96), app_tree(90, 20, 1.0, 0));
    let m = vec![arrow_to(70.0, 40.0), text_at(10.0, 150.0)];
    let s = front
        .relative_to(100, 30)
        .within(W, H)
        .anchored(&m, W, H)
        .snapshot;
    assert!(s.resolve(&m)[0].is_some());
    // Only the app is open now.
    let fresh = screen_with_app(90, 20, 96, 0);
    let p = place(W, H, &m, &s, &fresh, DESKTOP).unwrap();
    assert_eq!(p.unplaced.len(), 1);
    assert_eq!(p.unplaced[0].why, Lost::Window(WindowProblem::NotFound));
    assert_eq!(
        p.unplaced[0].describe(),
        "mark 1 (Arrow on a Button): its window isn't open"
    );
}

#[test]
fn a_capture_placed_on_the_screen_is_taken_from_the_same_place() {
    // What History keeps of a capture with a Redact box: where it was on
    // the screen and nothing else.
    let s = Snapshot {
        origin: (100, 30),
        windows: Vec::new(),
        elements: Vec::new(),
    };
    let m = vec![
        arrow_to(20.0, 20.0),
        pixelate(150.0, 60.0, 80.0, 20.0),
        text_at(150.0, 150.0),
    ];
    let p = place(W, H, &m, &s, &screen_with_app(390, 220, 96, 20), DESKTOP).unwrap();
    assert_eq!(p.region, Rect::new(100, 30, W as i32, H as i32));
    assert_eq!(p.annotations, m, "every mark stays where it was");
    assert_eq!(p.region_window, None);
    assert!(p.unplaced.is_empty());
}

#[test]
fn pixelate_and_redact_boxes_stay_where_they_were_in_the_region() {
    let mut m = marks();
    m.push(pixelate(180.0, 8.0, 104.0, 28.0));
    let s = stored(&m).without_names();
    let p = place(W, H, &m, &s, &screen_with_app(390, 220, 96, 20), DESKTOP).unwrap();
    assert_eq!(p.annotations[4], pixelate(180.0, 8.0, 104.0, 28.0));
    // The arrow still followed its button, by its path.
    assert_eq!(head(&p.annotations[0]), (40.0, 20.0));
}

#[test]
fn control_types_are_named_as_ui_automation_names_them() {
    assert_eq!(control_type_name(50000), "Button");
    assert_eq!(control_type_name(50004), "Edit");
    assert_eq!(control_type_name(50040), "AppBar");
    assert_eq!(control_type_name(49999), "control type 49999");
    assert_eq!(control_type_name(60000), "control type 60000");
}

#[test]
fn a_window_of_another_program_over_the_region_is_noticed() {
    let m = marks();
    // A notification of another program in front of the app's window,
    // over the region; the app's own window behind it.
    let mut fresh = Snapshot::of_windows([
        Rect::new(390, 220, 400, 300),
        Rect::new(150, 50, 100, 60),
        Rect::new(90, 20, 400, 300),
    ]);
    fresh.windows[0].identity = Some(identity(96));
    fresh.windows[0].identity.as_mut().unwrap().class = "Other".into();
    fresh.add_tree(2, identity(96), app_tree(90, 20, 1.0, 0));
    let p = place(W, H, &m, &stored(&m), &fresh, DESKTOP).unwrap();
    assert_eq!(p.region_window, Some(2));
    let frames: Vec<(Rect, u32)> = vec![
        (Rect::new(390, 220, 400, 300), 7),
        (Rect::new(150, 50, 100, 60), 8),
        (Rect::new(90, 20, 400, 300), 7),
    ];
    assert!(window_over(&p, &frames), "the notification is over it");
    // A window of the app's own program in front doesn't count (its menu).
    let mut own = frames.clone();
    own[1].1 = 7;
    assert!(!window_over(&p, &own));
    // Nor does one in front that is clear of the region.
    let mut clear = frames.clone();
    clear[1].0 = Rect::new(1000, 600, 100, 60);
    assert!(!window_over(&p, &clear));
    // Nor one behind the app's window.
    let behind = vec![
        (Rect::new(90, 20, 400, 300), 7),
        (Rect::new(150, 50, 100, 60), 8),
    ];
    let mut p2 = p.clone();
    p2.region_window = Some(0);
    p2.windows = vec![Some(0)];
    assert!(!window_over(&p2, &behind));
}
