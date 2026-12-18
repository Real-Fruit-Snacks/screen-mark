//! Starting a scrolling capture from the capture overlay: its toolbar
//! button and key, picking its area from the tray or hotkey, and the cases
//! where it refuses to start.

use screen_mark::capture::CapturedScreen;
use screen_mark::config::Config;
use screen_mark::geometry::{Color, Point};
use screen_mark::history::Editable;
use screen_mark::keys::{KeyMap, Mods, Named};
use screen_mark::overlay::input::{KeyInput, Outcome};
use screen_mark::overlay::toolbar::{ButtonAction, BUTTONS};
use screen_mark::state::OverlayState;
use screen_mark::tools::Annotation;
use screen_mark::window_detect::DetectedWindow;

const W: u32 = 800;
const H: u32 = 600;

fn overlay() -> OverlayState {
    let screen = CapturedScreen {
        pixels: vec![128; (W * H * 4) as usize],
        width: W,
        height: H,
        x_offset: 1920,
        y_offset: -200,
        scale_factor: 1.0,
    };
    OverlayState::new(screen, &Config::default())
}

fn drag(o: &mut OverlayState, from: (f32, f32), to: (f32, f32)) -> Outcome {
    o.on_cursor_moved(Point::new(from.0, from.1));
    o.on_mouse_down();
    o.on_cursor_moved(Point::new(to.0, to.1));
    o.on_mouse_up()
}

fn key(o: &mut OverlayState, input: KeyInput) -> Outcome {
    o.on_key(
        &input,
        &KeyMap::from_report(&Config::default().key_report()),
    )
}

fn scroll_button() -> usize {
    BUTTONS
        .iter()
        .position(|b| b.action == ButtonAction::Scroll)
        .expect("a Scrolling capture button")
}

#[test]
fn the_toolbar_has_a_scrolling_capture_button_with_its_key() {
    let i = scroll_button();
    assert_eq!(BUTTONS[i].icon, Some("scroll"));
    let o = overlay();
    assert!(o.tooltips[i].contains("PageDown"), "{}", o.tooltips[i]);
    #[cfg(target_os = "windows")]
    assert!(o.visible_buttons.contains(&i));
}

#[cfg(target_os = "windows")]
#[test]
fn its_button_and_key_start_a_scrolling_capture() {
    let mut o = overlay();
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    let slot = o
        .visible_buttons
        .iter()
        .position(|b| *b == scroll_button())
        .unwrap();
    let (x, y, w, h) = o.toolbar().unwrap().button_rect(slot);
    o.on_cursor_moved(Point::new(x + w / 2.0, y + h / 2.0));
    assert_eq!(o.on_mouse_down(), Outcome::Scroll);
    o.on_mouse_up();
    assert_eq!(
        key(&mut o, KeyInput::named(Named::PageDown)),
        Outcome::Scroll
    );
    // Enter still copies.
    assert_eq!(key(&mut o, KeyInput::named(Named::Enter)), Outcome::Copy);
}

#[test]
fn picking_an_area_starts_it_when_the_drag_ends() {
    let mut o = overlay();
    o.scroll_pick = true;
    let status = o.snapshot().status.unwrap();
    assert!(status.starts_with("Scrolling capture"), "{status}");
    assert_eq!(
        drag(&mut o, (100.0, 100.0), (500.0, 400.0)),
        Outcome::Scroll
    );
    // In virtual-desktop pixels.
    let area = o.selection_on_screen().unwrap();
    assert_eq!((area.x, area.y, area.w, area.h), (2020, -100, 400, 300));
    // A click selects nothing and starts nothing.
    let mut o = overlay();
    o.scroll_pick = true;
    assert_eq!(
        drag(&mut o, (100.0, 100.0), (101.0, 101.0)),
        Outcome::Redraw
    );
}

#[test]
fn picking_an_area_enter_starts_it_with_the_selection() {
    let mut o = overlay();
    o.scroll_pick = true;
    // Ctrl+A selects the whole screen; Enter starts.
    assert_eq!(
        key(&mut o, KeyInput::typed("a").with(Mods::CTRL)),
        Outcome::Redraw
    );
    assert_eq!(key(&mut o, KeyInput::named(Named::Enter)), Outcome::Scroll);
}

/// Picking a window, front to back: a small one over a large one, on a
/// system that can fetch a window's own picture.
fn picking_covered_window(scroll_pick: bool) -> OverlayState {
    let mut o = overlay();
    o.scroll_pick = scroll_pick;
    // Screen pixels: the overlay starts at (1920, -200).
    o.window_pick = Some(vec![
        DetectedWindow {
            rect: (2120, 0, 100, 80),
            handle: 0x10,
            pid: 7,
            caption: true,
        },
        DetectedWindow {
            rect: (1970, -150, 600, 400),
            handle: 0x20,
            pid: 7,
            caption: true,
        },
    ]);
    o.window_frames = true;
    o.on_cursor_moved(Point::new(60.0, 60.0));
    o
}

#[test]
fn picking_a_covered_window_starts_it_without_fetching_the_window() {
    // A capture of the window would fetch its own picture first.
    let mut o = picking_covered_window(false);
    assert_eq!(o.on_mouse_down(), Outcome::FetchWindow);

    // A scrolling capture grabs the live screen once the overlay closes,
    // so the window's picture is no use to it.
    let mut o = picking_covered_window(true);
    assert_eq!(o.on_mouse_down(), Outcome::Scroll);
    assert!(o.fetching.is_none());
    assert!(o.window_pick.is_none());
    assert_eq!(
        o.selection.map(|s| (s.x, s.y, s.width, s.height)),
        Some((50.0, 50.0, 600.0, 400.0))
    );
}

#[test]
fn it_refuses_without_an_area_with_marks_or_on_a_small_area() {
    let mut o = overlay();
    let why = o.scroll_refusal();
    #[cfg(target_os = "windows")]
    assert!(why.unwrap().contains("Draw the part"));
    #[cfg(not(target_os = "windows"))]
    assert!(why.is_some());
    drag(&mut o, (100.0, 100.0), (500.0, 400.0));
    #[cfg(target_os = "windows")]
    assert_eq!(o.scroll_refusal(), None);
    o.annotations.push(Annotation::Text {
        position: Point::new(120.0, 120.0),
        text: "note".to_string(),
        color: Color::red(),
        font_size: 12.0,
    });
    assert!(o.scroll_refusal().is_some());
    #[cfg(target_os = "windows")]
    assert!(o.scroll_refusal().unwrap().contains("undo them"));
    let mut small = overlay();
    drag(&mut small, (100.0, 100.0), (130.0, 400.0));
    assert!(small.scroll_refusal().is_some());
    #[cfg(target_os = "windows")]
    assert!(small.scroll_refusal().unwrap().contains("too small"));
}

#[test]
fn an_image_being_marked_up_has_no_scrolling_capture() {
    let image = Editable {
        pixels: vec![200; 300 * 200 * 4],
        width: 300,
        height: 200,
        annotations: Vec::new(),
        anchors: None,
    };
    let o = screen_mark::editor::open(image, 1920, 1080, (90, 90, 90), &Config::default());
    assert!(!o.visible_buttons.contains(&scroll_button()));
    assert!(o
        .scroll_refusal()
        .unwrap()
        .contains("not on an image being marked up"));
}

#[test]
fn the_command_line_takes_scroll_with_auto_and_the_usual_outputs() {
    use clap::Parser;
    use screen_mark::cli::{Cli, Commands};
    let parse = |args: &[&str]| {
        Cli::try_parse_from(std::iter::once("screen-mark").chain(args.iter().copied()))
    };
    match parse(&[
        "capture", "--scroll", "--auto", "--save", "long.png", "--delay", "3",
    ])
    .unwrap()
    .command
    {
        Some(Commands::Capture {
            scroll,
            auto,
            save,
            delay,
            clipboard,
        }) => {
            assert!(scroll && auto && !clipboard);
            assert_eq!(save.as_deref(), Some("long.png"));
            assert_eq!(delay, 3);
        }
        _ => panic!("not a capture"),
    }
    // --auto is only for --scroll.
    assert!(parse(&["capture", "--auto"]).is_err());
    assert!(parse(&["capture", "--scroll", "--clipboard"]).is_ok());
}
