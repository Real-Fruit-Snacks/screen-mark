//! Living screenshots: which UI element each mark anchors to, worked out
//! from made-up trees, and what is kept of them.

use screen_mark::anchors::{
    walk_targets, Anchors, Element, Node, PendingSnapshot, Private, Rect, Snapshot, Step,
    WindowIdentity, MATCH_THRESHOLD,
};
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::tools::{Annotation, ShapeStyle};
use screen_mark::window_detect::DetectedWindow;

const BUTTON: i32 = 50000;
const EDIT: i32 = 50004;
const LIST_ITEM: i32 = 50007;
const LIST: i32 = 50008;
const TEXT: i32 = 50020;
const WINDOW: i32 = 50032;
const PANE: i32 = 50033;
const CUSTOM: i32 = 50025;

fn identity(process: &str) -> WindowIdentity {
    WindowIdentity {
        process: process.to_string(),
        class: "MadeUpClass".to_string(),
        dpi: 96,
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
    n.automation_id = Some(Private::new(format!("id-{name}")));
    n
}

/// One window at (0, 0) 400 x 300:
///
/// ```text
/// 0 window
/// ├─ 1 pane (0,0 400x300)
/// │  ├─ 2 button "Save" (10,10 80x24)
/// │  │  └─ 3 text (10,10 80x24)
/// │  └─ 4 list (10,50 200x200)
/// │     ├─ 5 item (10,50 200x20)
/// │     └─ 6 item (10,70 200x20)
/// └─ 7 edit (220,10 150x24)
/// ```
fn tree() -> Vec<Node> {
    vec![
        node(None, WINDOW, (0, 0, 400, 300)),
        node(Some(0), PANE, (0, 0, 400, 300)),
        named(node(Some(1), BUTTON, (10, 10, 80, 24)), "Save"),
        node(Some(2), TEXT, (10, 10, 80, 24)),
        node(Some(1), LIST, (10, 50, 200, 200)),
        named(node(Some(4), LIST_ITEM, (10, 50, 200, 20)), "first"),
        named(node(Some(4), LIST_ITEM, (10, 70, 200, 20)), "second"),
        named(node(Some(0), EDIT, (220, 10, 150, 24)), "query"),
    ]
}

fn snapshot() -> Snapshot {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300)]);
    s.add_tree(0, identity("app.exe"), tree());
    s
}

fn index_of(s: &Snapshot, path: &[(i32, u32)]) -> usize {
    let path: Vec<Step> = path
        .iter()
        .map(|&(control_type, index)| Step {
            control_type,
            index,
        })
        .collect();
    s.elements
        .iter()
        .position(|e| e.path == path)
        .unwrap_or_else(|| panic!("no element at {path:?}"))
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

#[test]
fn a_path_is_control_types_and_places_among_siblings_from_the_window() {
    let s = snapshot();
    assert_eq!(s.elements.len(), 8);
    let item = &s.elements[6];
    assert_eq!(
        item.path,
        vec![
            Step {
                control_type: PANE,
                index: 0
            },
            Step {
                control_type: LIST,
                index: 1
            },
            Step {
                control_type: LIST_ITEM,
                index: 1
            },
        ]
    );
    assert_eq!(item.depth(), 3);
    assert_eq!(s.elements[0].path, vec![], "the window's own element");
    assert_eq!(
        s.elements[7].path,
        vec![Step {
            control_type: EDIT,
            index: 1
        }]
    );
}

#[test]
fn bounds_are_cut_to_the_ancestors_and_the_frame() {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 300, 200)]);
    s.add_tree(
        0,
        identity("app.exe"),
        vec![
            node(None, WINDOW, (-8, -8, 316, 216)),
            node(Some(0), PANE, (0, 0, 100, 100)),
            // Reaches past its pane, and its child past both.
            node(Some(1), BUTTON, (50, 50, 100, 100)),
            node(Some(2), TEXT, (60, 60, 200, 20)),
            // Wholly outside its pane: nothing of it shows.
            node(Some(1), BUTTON, (150, 10, 40, 20)),
            // Its child is gone with it.
            node(Some(4), TEXT, (150, 10, 40, 20)),
        ],
    );
    assert_eq!(s.elements[0].bounds, Rect::new(0, 0, 300, 200));
    assert_eq!(s.elements[2].bounds, Rect::new(50, 50, 50, 50));
    assert_eq!(s.elements[3].bounds, Rect::new(60, 60, 40, 20));
    assert_eq!(
        s.elements.len(),
        4,
        "the hidden button and its text left out"
    );
    // A point in the part cut away is not on the button.
    assert_eq!(s.element_at(120.0, 70.0), None);
    assert_eq!(s.element_at(70.0, 90.0), Some(2));
}

#[test]
fn a_node_without_a_parent_in_the_tree_is_left_out() {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 300, 200)]);
    let kept = s.add_tree(
        0,
        identity("app.exe"),
        vec![
            node(None, WINDOW, (0, 0, 300, 200)),
            node(None, BUTTON, (10, 10, 20, 20)),
            node(Some(9), BUTTON, (40, 10, 20, 20)),
        ],
    );
    assert_eq!(kept, 1);
}

#[test]
fn an_arrow_anchors_at_its_head_to_the_deepest_element_there() {
    let s = snapshot();
    // The head on the button's text: the text, deeper than the button.
    assert_eq!(
        s.anchor_of(&arrow_to(20.0, 20.0)),
        Some(index_of(&s, &[(PANE, 0), (BUTTON, 0), (TEXT, 0)]))
    );
    // The head on the second item; the tail on the first doesn't count.
    let a = Annotation::Arrow {
        start: Point::new(20.0, 55.0),
        end: Point::new(20.0, 75.0),
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    };
    assert_eq!(
        s.anchor_of(&a),
        Some(index_of(&s, &[(PANE, 0), (LIST, 1), (LIST_ITEM, 1)]))
    );
    // In the list but on no item: the list.
    assert_eq!(
        s.anchor_of(&arrow_to(20.0, 200.0)),
        Some(index_of(&s, &[(PANE, 0), (LIST, 1)]))
    );
    // On the pane only: a pane is not an anchor, nor is the window.
    assert_eq!(s.anchor_of(&arrow_to(300.0, 200.0)), None);
    // Outside every window.
    assert_eq!(s.anchor_of(&arrow_to(500.0, 20.0)), None);
}

#[test]
fn a_step_marker_anchors_at_its_centre() {
    let s = snapshot();
    assert_eq!(
        s.anchor_of(&step_at(230.0, 20.0)),
        Some(index_of(&s, &[(EDIT, 1)]))
    );
}

#[test]
fn offscreen_elements_and_types_off_the_list_are_passed_over() {
    let mut nodes = tree();
    nodes[3].offscreen = true; // the button's text
    nodes.push(node(Some(5), CUSTOM, (12, 52, 30, 16))); // in the first item
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300)]);
    s.add_tree(0, identity("app.exe"), nodes);
    assert_eq!(
        s.anchor_of(&arrow_to(20.0, 20.0)),
        Some(index_of(&s, &[(PANE, 0), (BUTTON, 0)]))
    );
    assert_eq!(
        s.anchor_of(&arrow_to(15.0, 55.0)),
        Some(index_of(&s, &[(PANE, 0), (LIST, 1), (LIST_ITEM, 0)]))
    );
}

#[test]
fn two_elements_at_the_same_depth_under_a_point_record_no_anchor() {
    let mut nodes = tree();
    // A second item laid over the first.
    nodes.push(node(Some(4), LIST_ITEM, (10, 50, 100, 20)));
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300)]);
    s.add_tree(0, identity("app.exe"), nodes);
    assert_eq!(s.anchor_of(&arrow_to(20.0, 55.0)), None);
    // Past the overlap, the first item alone is there.
    assert_eq!(
        s.anchor_of(&arrow_to(150.0, 55.0)),
        Some(index_of(&s, &[(PANE, 0), (LIST, 1), (LIST_ITEM, 0)]))
    );
}

#[test]
fn the_front_window_at_a_point_is_the_only_one_asked() {
    // Window 0 in front, over the right half of window 1; window 0 was
    // never walked (its elements unknown), window 1 was.
    let mut s = Snapshot::of_windows([Rect::new(200, 0, 300, 300), Rect::new(0, 0, 400, 300)]);
    s.add_tree(1, identity("back.exe"), tree());
    // The edit box is under the front window: no anchor, though the back
    // window's edit box is there.
    assert_eq!(s.anchor_of(&arrow_to(230.0, 20.0)), None);
    // The button is clear of it.
    assert!(s.anchor_of(&arrow_to(20.0, 20.0)).is_some());
    // A rectangle is asked of the window at its centre.
    assert_eq!(s.anchor_of(&rectangle(215.0, 5.0, 160.0, 34.0)), None);
}

#[test]
fn a_rectangle_anchors_to_the_element_it_matches_best() {
    let s = snapshot();
    // Drawn a little around the edit box.
    assert_eq!(
        s.anchor_of(&rectangle(214.0, 4.0, 162.0, 36.0)),
        Some(index_of(&s, &[(EDIT, 1)]))
    );
    // Drawn from the bottom right corner (a negative size) the same.
    assert_eq!(
        s.anchor_of(&rectangle(376.0, 40.0, -162.0, -36.0)),
        Some(index_of(&s, &[(EDIT, 1)]))
    );
    // Around both items: the list's top half, too little like any one.
    assert_eq!(s.anchor_of(&rectangle(8.0, 48.0, 204.0, 44.0)), None);
    // Around the whole list.
    assert_eq!(
        s.anchor_of(&rectangle(8.0, 48.0, 204.0, 204.0)),
        Some(index_of(&s, &[(PANE, 0), (LIST, 1)]))
    );
}

#[test]
fn the_match_threshold_is_where_an_anchor_starts() {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300)]);
    s.add_tree(
        0,
        identity("app.exe"),
        vec![
            node(None, WINDOW, (0, 0, 400, 300)),
            node(Some(0), BUTTON, (100, 100, 100, 100)),
        ],
    );
    assert_eq!(MATCH_THRESHOLD, 0.5);
    // Twice the button's area around it: exactly half alike.
    let at_threshold = rectangle(100.0, 100.0, 200.0, 100.0);
    assert_eq!(s.anchor_of(&at_threshold), Some(1));
    let below = rectangle(100.0, 100.0, 201.0, 100.0);
    assert_eq!(s.anchor_of(&below), None);
}

#[test]
fn an_element_and_its_child_matching_alike_give_the_child_and_twins_give_none() {
    let s = snapshot();
    // The button and its text share their bounds: the text, deeper.
    assert_eq!(
        s.anchor_of(&rectangle(10.0, 10.0, 80.0, 24.0)),
        Some(index_of(&s, &[(PANE, 0), (BUTTON, 0), (TEXT, 0)]))
    );
    // Two siblings with the same bounds: no anchor.
    let mut nodes = tree();
    nodes.push(node(Some(0), EDIT, (220, 10, 150, 24)));
    let mut twins = Snapshot::of_windows([Rect::new(0, 0, 400, 300)]);
    twins.add_tree(0, identity("app.exe"), nodes);
    assert_eq!(twins.anchor_of(&rectangle(220.0, 10.0, 150.0, 24.0)), None);
}

#[test]
fn an_ellipse_drawn_around_an_element_and_a_highlight_over_it_anchor_to_it() {
    let s = snapshot();
    let edit = index_of(&s, &[(EDIT, 1)]);
    // The ellipse through the edit box's corners.
    let around = Annotation::Ellipse {
        center: Point::new(295.0, 22.0),
        radius_x: 75.0 * std::f32::consts::SQRT_2,
        radius_y: 12.0 * std::f32::consts::SQRT_2,
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    };
    assert_eq!(s.anchor_of(&around), Some(edit));
    let highlight = Annotation::Highlight {
        top_left: Point::new(222.0, 12.0),
        size: Size::new(146.0, 20.0),
        color: Color::yellow(),
    };
    assert_eq!(s.anchor_of(&highlight), Some(edit));
    let rounded = Annotation::RoundedRect {
        top_left: Point::new(218.0, 8.0),
        size: Size::new(154.0, 28.0),
        color: Color::red(),
        thickness: 2.0,
        radius: 6.0,
        style: ShapeStyle::Outline,
    };
    assert_eq!(s.anchor_of(&rounded), Some(edit));
}

#[test]
fn text_pencil_line_measurement_spotlight_pixelate_and_redact_get_no_anchor() {
    let s = snapshot();
    let at = Point::new(230.0, 20.0);
    let marks = [
        Annotation::Text {
            position: at,
            text: "here".into(),
            color: Color::red(),
            font_size: 12.0,
        },
        Annotation::Pencil {
            points: vec![at, Point::new(240.0, 22.0)],
            color: Color::red(),
            thickness: 3.0,
        },
        Annotation::Line {
            start: Point::new(300.0, 100.0),
            end: at,
            color: Color::red(),
            thickness: 3.0,
            style: ShapeStyle::Outline,
        },
        Annotation::Measurement {
            start: Point::new(300.0, 100.0),
            end: at,
            color: Color::red(),
        },
        Annotation::Spotlight {
            top_left: Point::new(220.0, 10.0),
            size: Size::new(150.0, 24.0),
        },
        Annotation::Pixelate {
            top_left: Point::new(220.0, 10.0),
            size: Size::new(150.0, 24.0),
            block_size: 8,
        },
        Annotation::Redact {
            top_left: Point::new(220.0, 10.0),
            size: Size::new(150.0, 24.0),
            color: Color::new(0.0, 0.0, 0.0, 1.0),
        },
    ];
    for mark in &marks {
        assert_eq!(s.anchor_of(mark), None, "{mark:?}");
    }
    assert_eq!(s.resolve(&marks), vec![None; marks.len()]);
}

#[test]
fn moving_to_the_image_and_cutting_to_it_keeps_what_reaches_in() {
    // The window is at (1000, 500) on the desktop; the image starts at
    // (1005, 505) and is 150 x 60: it holds the button whole and cuts
    // through the list, the pane and the window.
    let mut s = Snapshot::of_windows([
        Rect::new(1000, 500, 400, 300),
        Rect::new(3000, 0, 50, 50), // nowhere near
    ]);
    s.add_tree(
        0,
        identity("app.exe"),
        tree()
            .into_iter()
            .map(|mut n| {
                n.bounds = n.bounds.moved(1000, 500);
                n
            })
            .collect(),
    );
    let image = s.relative_to(1005, 505).within(150, 60);
    assert_eq!(image.origin, (1005, 505));
    assert_eq!(image.windows.len(), 1, "the far window is gone");
    assert_eq!(image.windows[0].frame, Rect::new(-5, -5, 400, 300));
    let button = index_of(&image, &[(PANE, 0), (BUTTON, 0)]);
    assert_eq!(image.elements[button].bounds, Rect::new(5, 5, 80, 24));
    assert_eq!(
        image.elements[button].name.as_ref().map(|n| n.expose()),
        Some("Save"),
        "inside the image: kept with its name"
    );
    // The first item is cut by the image's bottom edge: no name.
    let first = index_of(&image, &[(PANE, 0), (LIST, 1), (LIST_ITEM, 0)]);
    assert_eq!(image.elements[first].name, None);
    assert_eq!(image.elements[first].automation_id, None);
    // The second item and the edit box are outside it.
    assert!(image
        .elements
        .iter()
        .all(|e| e.path.last().map(|s| s.index) != Some(1) || e.control_type == LIST));
    assert!(!image.elements.iter().any(|e| e.control_type == EDIT));
    // Moved back, a crop of the image is the same operation.
    let crop = image.clone().relative_to(5, 5).within(80, 24);
    assert_eq!(crop.origin, (1010, 510));
    let button = index_of(&crop, &[(PANE, 0), (BUTTON, 0)]);
    assert_eq!(crop.elements[button].bounds, Rect::new(0, 0, 80, 24));
    assert!(crop.elements[button].name.is_some());
}

#[test]
fn without_names_keeps_everything_else() {
    let s = snapshot().without_names();
    assert_eq!(s.elements.len(), 8);
    assert!(s
        .elements
        .iter()
        .all(|e| e.name.is_none() && e.automation_id.is_none()));
    assert!(s.windows[0].identity.is_some());
}

#[test]
fn a_name_shows_only_its_length_in_debug_output() {
    let name = Private::new("hunter2 is my password");
    assert_eq!(format!("{name:?}"), "Private(22 chars)");
    let s = snapshot();
    let text = format!("{s:?} {:#?}", s.elements[2]);
    for planted in ["Save", "first", "second", "query", "id-Save"] {
        assert!(!text.contains(planted), "{planted} in {text}");
    }
}

#[test]
fn what_history_keeps_is_the_anchored_elements_and_where_the_image_was() {
    // Window 0 (a pin of Screen Mark, never walked) covers the top left
    // corner of window 1, the app; window 2, walked too, is behind it all.
    let mut s = Snapshot::of_windows([
        Rect::new(0, 0, 60, 40),
        Rect::new(0, 0, 400, 300),
        Rect::new(0, 0, 800, 600),
    ]);
    s.add_tree(1, identity("app.exe"), tree());
    s.add_tree(
        2,
        identity("other.exe"),
        vec![
            node(None, WINDOW, (0, 0, 800, 600)),
            node(Some(0), BUTTON, (500, 500, 40, 20)),
        ],
    );
    // The image starts 100 left of and 50 above the windows.
    let s = s.relative_to(-100, -50).within(500, 350);
    let marks = vec![
        arrow_to(130.0, 125.0),              // the second item
        rectangle(314.0, 54.0, 162.0, 36.0), // the edit box
        arrow_to(120.0, 70.0),               // the button, under the pin: nothing
        step_at(480.0, 300.0),               // the pane only: nothing
        rectangle(310.0, 50.0, 2.0, 2.0),    // matches nothing
        arrow_to(131.0, 126.0),              // the second item again
    ];
    let kept: Anchors = s.anchored(&marks, 500, 350);
    let snap = &kept.snapshot;
    assert_eq!(snap.elements.len(), 2, "{snap:?}");
    let types: Vec<i32> = snap.elements.iter().map(|e| e.control_type).collect();
    assert_eq!(types, vec![LIST_ITEM, EDIT]);
    // The pin is kept for where it was, nothing else about it; the window
    // behind it all is gone.
    assert_eq!(snap.windows.len(), 2);
    assert_eq!(snap.windows[0].identity, None);
    assert_eq!(snap.windows[0].frame, Rect::new(100, 50, 60, 40));
    assert_eq!(
        snap.windows[1]
            .identity
            .as_ref()
            .map(|i| i.process.as_str()),
        Some("app.exe")
    );
    assert!(snap.elements.iter().all(|e| e.window == 1));
    // The app's window and the one behind it each hold 400 x 300 of the
    // 500 x 350 image: the front one is taken, and the region is relative
    // to it.
    assert_eq!(kept.region.window, Some(1));
    assert_eq!(kept.region.rect, Rect::new(-100, -50, 500, 350));
    // Resolving against what is kept gives the same elements.
    let full: Vec<Option<i32>> = s
        .resolve(&marks)
        .into_iter()
        .map(|i| i.map(|i| s.elements[i].control_type))
        .collect();
    let again: Vec<Option<i32>> = snap
        .resolve(&marks)
        .into_iter()
        .map(|i| i.map(|i| snap.elements[i].control_type))
        .collect();
    assert_eq!(full, again);
    assert_eq!(
        full,
        vec![
            Some(LIST_ITEM),
            Some(EDIT),
            None,
            None,
            None,
            Some(LIST_ITEM)
        ]
    );
}

#[test]
fn an_image_no_walked_window_holds_most_of_is_placed_on_the_screen() {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300), Rect::new(400, 0, 400, 300)]);
    s.add_tree(0, identity("app.exe"), tree());
    // Half on each window: neither holds more than half.
    let s = s.relative_to(200, 0).within(400, 300);
    let kept = s.anchored(&[], 400, 300);
    assert_eq!(kept.region.window, None);
    assert_eq!(kept.region.rect, Rect::new(200, 0, 400, 300));
    assert!(kept.snapshot.elements.is_empty());
    assert!(kept.snapshot.windows.is_empty(), "{:?}", kept.snapshot);
    // With the app's window holding most of it, it is kept for the region
    // alone, though no mark anchors in it.
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300)]);
    s.add_tree(0, identity("app.exe"), tree());
    let kept = s
        .relative_to(10, 10)
        .within(100, 100)
        .anchored(&[], 100, 100);
    assert_eq!(kept.region.window, Some(0));
    assert_eq!(kept.region.rect, Rect::new(10, 10, 100, 100));
    assert_eq!(kept.snapshot.windows.len(), 1);
    assert!(kept.snapshot.elements.is_empty());
}

#[test]
fn a_window_that_changed_loses_its_elements_only() {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300), Rect::new(500, 0, 400, 300)]);
    s.add_tree(0, identity("a.exe"), tree());
    s.add_tree(
        1,
        identity("b.exe"),
        tree()
            .into_iter()
            .map(|mut n| {
                n.bounds = n.bounds.moved(500, 0);
                n
            })
            .collect(),
    );
    assert_eq!(s.elements.len(), 16);
    s.drop_window(0);
    assert_eq!(s.elements.len(), 8);
    assert!(s.elements.iter().all(|e: &Element| e.window == 1));
    assert_eq!(s.windows.len(), 2);
    assert_eq!(s.anchor_of(&arrow_to(20.0, 20.0)), None);
    assert!(s.anchor_of(&arrow_to(520.0, 20.0)).is_some());
}

#[test]
fn a_snapshot_stops_at_its_element_limit() {
    let mut s = Snapshot::of_windows([Rect::new(0, 0, 400, 300)]);
    let mut nodes = vec![node(None, WINDOW, (0, 0, 400, 300))];
    for _ in 0..screen_mark::anchors::MAX_ELEMENTS + 10 {
        nodes.push(node(Some(0), BUTTON, (1, 1, 2, 2)));
    }
    let kept = s.add_tree(0, identity("app.exe"), nodes);
    assert_eq!(kept, screen_mark::anchors::MAX_ELEMENTS);
    assert_eq!(s.elements.len(), screen_mark::anchors::MAX_ELEMENTS);
}

#[test]
fn the_stored_form_reads_back_the_same() {
    let s = snapshot().relative_to(5, 5).within(300, 200);
    let kept = s.anchored(
        &[arrow_to(20.0, 20.0), rectangle(209.0, -1.0, 162.0, 36.0)],
        300,
        200,
    );
    let json = serde_json::to_string(&kept).unwrap();
    let back: Anchors = serde_json::from_str(&json).unwrap();
    assert_eq!(back, kept);
    // Top-level fields a reader can find without Screen Mark.
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    for field in ["region", "origin", "windows", "elements"] {
        assert!(value.get(field).is_some(), "{field} in {json}");
    }
    assert_eq!(value["region"]["window"], 0);
    assert_eq!(value["region"]["width"], 300);
}

fn detected(rect: (i32, i32, i32, i32), handle: isize, pid: u32) -> DetectedWindow {
    DetectedWindow {
        rect,
        handle,
        pid,
        caption: true,
    }
}

#[test]
fn the_walk_takes_the_window_under_the_pointer_and_the_foreground_one_never_ours() {
    let ours = std::process::id();
    let windows = [
        detected((0, 0, 100, 100), 1, ours), // a pin
        detected((0, 0, 500, 500), 2, 4321),
        detected((600, 0, 500, 500), 3, 8765),
        detected((0, 0, 2000, 1000), 4, 999),
    ];
    // Pointer on the second window, the third in the foreground.
    assert_eq!(walk_targets(&windows, Some((300, 300)), 3), vec![1, 2]);
    // The same window both ways: walked once.
    assert_eq!(walk_targets(&windows, Some((700, 10)), 3), vec![2]);
    // The pointer over the pin: the window under it, not the pin.
    assert_eq!(walk_targets(&windows, Some((10, 10)), 0), vec![1]);
    // Screen Mark in the foreground (Settings): not walked.
    assert_eq!(walk_targets(&windows, None, 1), Vec::<usize>::new());
    // Behind everything, in front of nothing: front to back all the same.
    assert_eq!(walk_targets(&windows, Some((1500, 900)), 2), vec![1, 3]);
}

#[test]
fn a_pending_snapshot_waits_until_its_deadline_and_no_longer() {
    use std::time::{Duration, Instant};
    // Never sent: given up on at the deadline.
    let (tx, pending) = PendingSnapshot::channel(Instant::now() + Duration::from_millis(80));
    let started = Instant::now();
    assert_eq!(pending.wait(), None);
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(70), "{waited:?}");
    assert!(waited < Duration::from_secs(2), "{waited:?}");
    // The walk sees that nobody waits any more.
    assert!(tx.cancelled());
    // Sent in time.
    let (tx, pending) = PendingSnapshot::channel(Instant::now() + Duration::from_secs(5));
    assert!(!tx.cancelled());
    tx.send(Some(snapshot()));
    assert_eq!(pending.wait(), Some(snapshot()));
    // Past its deadline already: not waited for at all.
    let (_tx, pending) = PendingSnapshot::channel(Instant::now() - Duration::from_secs(1));
    let started = Instant::now();
    assert_eq!(pending.wait(), None);
    assert!(started.elapsed() < Duration::from_millis(50));
}
