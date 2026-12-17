//! Window capture of a window that another one covers in part: when its
//! own picture is fetched, how that picture is cut to the window's frame
//! and laid over the frozen screen, and when the frozen screen is kept
//! instead. No window system needed.

use screen_mark::capture::CapturedScreen;
use screen_mark::covered_window::{
    blend_into, can_capture_windows, crop_offset, refusal_before, Refusal, WindowFrame, WindowState,
};
use screen_mark::window_detect::{covered, window_at_point, DetectedWindow};

fn win(rect: (i32, i32, i32, i32)) -> DetectedWindow {
    DetectedWindow {
        rect,
        handle: 0x1000 + rect.0 as isize,
        pid: 42,
        caption: true,
    }
}

/// A menu, tooltip or drop-down list of process `pid`: no title bar.
fn popup(rect: (i32, i32, i32, i32), pid: u32) -> DetectedWindow {
    DetectedWindow {
        rect,
        handle: 0x2000 + rect.0 as isize,
        pid,
        caption: false,
    }
}

// ───────────── the overlap check ─────────────

#[test]
fn a_window_with_nothing_in_front_of_it_is_not_covered() {
    let list = [win((0, 0, 100, 100)), win((200, 0, 100, 100))];
    assert!(!covered(&list, 0), "the front window");
    assert!(!covered(&list, 1), "the one in front of it is elsewhere");
}

#[test]
fn a_window_in_front_that_overlaps_it_covers_it() {
    // Front to back: the cover first.
    let list = [win((80, 80, 100, 100)), win((0, 0, 100, 100))];
    assert!(covered(&list, 1));
    assert!(!covered(&list, 0), "only windows in front count");
}

#[test]
fn windows_that_only_touch_do_not_cover() {
    // Edge to edge: the right one starts where the left one ends.
    let list = [win((100, 0, 100, 100)), win((0, 0, 100, 100))];
    assert!(!covered(&list, 1));
    // Corner to corner.
    let list = [win((100, 100, 50, 50)), win((0, 0, 100, 100))];
    assert!(!covered(&list, 1));
    // One pixel of overlap is enough.
    let list = [win((99, 99, 50, 50)), win((0, 0, 100, 100))];
    assert!(covered(&list, 1));
}

#[test]
fn a_window_anywhere_in_front_counts_not_only_the_next_one() {
    let list = [
        win((150, 150, 40, 40)),
        win((500, 500, 10, 10)),
        win((0, 0, 200, 200)),
    ];
    assert!(covered(&list, 2));
}

#[test]
fn a_window_on_another_monitor_at_negative_coordinates_is_checked_the_same() {
    let list = [win((-300, 100, 200, 100)), win((-450, 50, 200, 200))];
    assert!(covered(&list, 1));
}

#[test]
fn the_windows_own_menus_and_tooltips_do_not_cover_it() {
    // Its menu is open over it: the frozen screen shows the menu, and the
    // window's own picture would not.
    let app = DetectedWindow {
        pid: 9,
        ..win((0, 0, 400, 300))
    };
    let list = [popup((40, 30, 150, 200), 9), app];
    assert!(!covered(&list, 1));
    // Another app's menu or tooltip over it does.
    let list = [popup((40, 30, 150, 200), 10), app];
    assert!(covered(&list, 1));
    // And so does another window of the same app with a title bar of its
    // own: a second Explorer window, a dialog.
    let other = DetectedWindow {
        pid: 9,
        ..win((100, 100, 300, 200))
    };
    let list = [other, app];
    assert!(covered(&list, 1));
    // Its own menu in front, and another app's window too.
    let list = [popup((40, 30, 150, 200), 9), win((350, 250, 100, 100)), app];
    assert!(covered(&list, 2));
}

#[test]
fn windows_known_only_by_their_rectangle_count_as_covering() {
    let list: [DetectedWindow; 2] = [(50, 50, 100, 100).into(), (0, 0, 100, 100).into()];
    assert!(covered(&list, 1));
}

#[test]
fn an_index_past_the_list_is_not_covered() {
    assert!(!covered(&[win((0, 0, 10, 10))], 3));
}

#[test]
fn screen_marks_own_windows_cover_but_are_never_picked() {
    // A pin of an earlier capture, in front of another app's window.
    let pin = DetectedWindow {
        rect: (50, 50, 80, 60),
        handle: 0x77,
        pid: std::process::id(),
        caption: false,
    };
    let list = [pin, win((0, 0, 400, 300))];
    assert!(pin.is_own());
    assert!(!list[1].is_own());
    assert_eq!(
        window_at_point(&list, 60, 60),
        Some(1),
        "the click goes through the pin to the window under it"
    );
    assert!(covered(&list, 1), "and the pin counts as covering it");
}

#[test]
fn the_picker_finds_the_front_window_under_a_point() {
    let list = [win((200, 200, 100, 80)), win((50, 50, 600, 400))];
    assert_eq!(window_at_point(&list, 230, 230), Some(0));
    assert_eq!(window_at_point(&list, 60, 60), Some(1));
    assert_eq!(window_at_point(&list, 10, 10), None);
    // Right and bottom edges are outside.
    assert_eq!(window_at_point(&list, 650, 100), None);
    assert_eq!(window_at_point(&list, 649, 449), Some(1));
}

#[test]
fn a_rectangle_alone_makes_a_window_without_a_handle() {
    let w: DetectedWindow = (1, 2, 3, 4).into();
    assert_eq!(
        (w.rect, w.handle, w.pid, w.caption),
        ((1, 2, 3, 4), 0, 0, true)
    );
}

// ───────────── which systems ─────────────

#[test]
fn window_pictures_need_capture_and_its_cursor_switch() {
    // `IsCursorCaptureEnabled` came with Windows 10 version 2004.
    assert!(can_capture_windows(true, true));
    assert!(!can_capture_windows(true, false), "Windows 10 1903 or 1909");
    assert!(!can_capture_windows(false, true));
    assert!(!can_capture_windows(false, false));
}

// ───────────── before asking for a picture ─────────────

fn fine() -> WindowState {
    WindowState {
        exists: true,
        same_owner: true,
        minimized: false,
        affinity: Some(0),
    }
}

#[test]
fn a_window_that_is_there_and_allows_capture_is_asked() {
    assert_eq!(refusal_before(&fine()), None);
}

#[test]
fn a_closed_window_is_not_asked() {
    let state = WindowState {
        exists: false,
        ..fine()
    };
    assert_eq!(refusal_before(&state), Some(Refusal::Gone));
    // Its handle now belongs to another program's window.
    let state = WindowState {
        same_owner: false,
        ..fine()
    };
    assert_eq!(refusal_before(&state), Some(Refusal::Gone));
}

#[test]
fn a_minimized_window_is_not_asked() {
    // It would send no picture at all.
    let state = WindowState {
        minimized: true,
        ..fine()
    };
    assert_eq!(refusal_before(&state), Some(Refusal::Minimized));
}

#[test]
fn a_window_that_keeps_itself_out_of_captures_is_not_asked() {
    // WDA_MONITOR: its picture would be black.
    let state = WindowState {
        affinity: Some(0x1),
        ..fine()
    };
    assert_eq!(refusal_before(&state), Some(Refusal::Protected));
    // WDA_EXCLUDEFROMCAPTURE: no picture would come.
    let state = WindowState {
        affinity: Some(0x11),
        ..fine()
    };
    assert_eq!(refusal_before(&state), Some(Refusal::Protected));
    // Not known: it might be either.
    let state = WindowState {
        affinity: None,
        ..fine()
    };
    assert_eq!(refusal_before(&state), Some(Refusal::Protected));
}

#[test]
fn every_refusal_has_a_short_note() {
    for why in [
        Refusal::Gone,
        Refusal::Minimized,
        Refusal::Protected,
        Refusal::Resized,
        Refusal::NoFrame,
        Refusal::OddSize,
        Refusal::Failed("0x80070057".into()),
    ] {
        let note = why.note();
        assert!(note.starts_with("Window not captured on its own"), "{note}");
        assert!(note.len() <= 60, "too long for the overlay: {note}");
        assert!(!note.contains('!'), "{note}");
    }
}

// ───────────── fitting the picture to the frame ─────────────

/// A window as `DWMWA_EXTENDED_FRAME_BOUNDS` and `GetWindowRect` give it:
/// 7 px of invisible resize border left, right and below, none on top.
const BOUNDS: (i32, i32, i32, i32) = (67, 60, 626, 433);
const OUTER: (i32, i32, i32, i32) = (60, 60, 640, 440);

#[test]
fn a_picture_the_size_of_the_frame_is_used_whole() {
    assert_eq!(crop_offset((626, 433), BOUNDS, BOUNDS, OUTER), Ok((0, 0)));
}

#[test]
fn a_picture_the_size_of_the_window_rectangle_is_cut_to_the_frame() {
    assert_eq!(crop_offset((640, 440), BOUNDS, BOUNDS, OUTER), Ok((7, 0)));
}

#[test]
fn a_picture_of_any_other_size_is_not_used() {
    assert_eq!(
        crop_offset((600, 400), BOUNDS, BOUNDS, OUTER),
        Err(Refusal::OddSize)
    );
    assert_eq!(
        crop_offset((0, 0), BOUNDS, BOUNDS, OUTER),
        Err(Refusal::OddSize)
    );
}

#[test]
fn a_window_that_changed_size_since_the_screen_froze_is_not_used() {
    let now = (67, 60, 700, 433);
    assert_eq!(
        crop_offset((700, 433), BOUNDS, now, (60, 60, 714, 440)),
        Err(Refusal::Resized)
    );
}

#[test]
fn a_window_that_only_moved_is_used_where_it_was() {
    // The same size somewhere else: the offset comes from where it is now.
    let now = (167, 160, 626, 433);
    let outer = (160, 160, 640, 440);
    assert_eq!(crop_offset((640, 440), BOUNDS, now, outer), Ok((7, 0)));
}

#[test]
fn a_frame_outside_the_window_rectangle_is_not_cut_from_it() {
    // Sizes match the outer rectangle, but the frame isn't inside it.
    let outer = (100, 100, 640, 440);
    assert_eq!(
        crop_offset((640, 440), BOUNDS, BOUNDS, outer),
        Err(Refusal::OddSize)
    );
}

// ───────────── laying it over the frozen screen ─────────────

fn screen(w: u32, h: u32, rgb: [u8; 3]) -> CapturedScreen {
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
        pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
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

fn frame(w: u32, h: u32, rgba: [u8; 4]) -> WindowFrame {
    WindowFrame {
        width: w,
        height: h,
        pixels: rgba.repeat((w * h) as usize),
    }
}

fn at(shot: &CapturedScreen, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * shot.width + x) * 4) as usize;
    shot.pixels[i..i + 4].try_into().unwrap()
}

#[test]
fn an_opaque_picture_replaces_the_frozen_pixels_under_it() {
    let mut shot = screen(20, 10, [200, 0, 0]);
    blend_into(&mut shot, &frame(4, 3, [10, 20, 30, 255]), (5, 2));
    assert_eq!(at(&shot, 5, 2), [10, 20, 30, 255]);
    assert_eq!(at(&shot, 8, 4), [10, 20, 30, 255]);
    // Around it, nothing changed.
    assert_eq!(at(&shot, 4, 2), [200, 0, 0, 255]);
    assert_eq!(at(&shot, 9, 2), [200, 0, 0, 255]);
    assert_eq!(at(&shot, 5, 5), [200, 0, 0, 255]);
}

#[test]
fn see_through_edges_show_the_frozen_pixels_behind_them() {
    // Premultiplied: a corner pixel of black at 8/255, and white at half.
    let mut shot = screen(4, 1, [200, 100, 50]);
    let picture = WindowFrame {
        width: 3,
        height: 1,
        pixels: vec![0, 0, 0, 8, 128, 128, 128, 128, 0, 0, 0, 0],
    };
    blend_into(&mut shot, &picture, (0, 0));
    // out = src + dst * (255 - a) / 255, rounded.
    assert_eq!(at(&shot, 0, 0), [194, 97, 48, 255]);
    assert_eq!(at(&shot, 1, 0), [228, 178, 153, 255]);
    assert_eq!(at(&shot, 2, 0), [200, 100, 50, 255], "fully see-through");
    assert_eq!(at(&shot, 3, 0), [200, 100, 50, 255]);
}

#[test]
fn a_picture_with_too_much_colour_for_its_alpha_saturates() {
    // Not valid premultiplied data, but it must not wrap around.
    let mut shot = screen(1, 1, [255, 255, 255]);
    blend_into(&mut shot, &frame(1, 1, [250, 0, 0, 100]), (0, 0));
    assert_eq!(at(&shot, 0, 0), [255, 155, 155, 255]);
}

#[test]
fn the_capture_offset_places_it_in_desktop_pixels() {
    // The capture starts at (-100, -50): desktop (-98, -49) is pixel (2, 1).
    let mut shot = screen(10, 10, [0, 0, 0]);
    shot.x_offset = -100;
    shot.y_offset = -50;
    blend_into(&mut shot, &frame(2, 2, [9, 9, 9, 255]), (-98, -49));
    assert_eq!(at(&shot, 2, 1), [9, 9, 9, 255]);
    assert_eq!(at(&shot, 3, 2), [9, 9, 9, 255]);
    assert_eq!(at(&shot, 1, 1), [0, 0, 0, 255]);
}

#[test]
fn a_window_partly_off_the_desktop_is_clipped_to_it() {
    let mut shot = screen(10, 10, [0, 0, 0]);
    // Rows and columns numbered so a pixel says where it came from.
    let mut picture = frame(6, 6, [0, 0, 0, 255]);
    for y in 0..6u32 {
        for x in 0..6u32 {
            let i = ((y * 6 + x) * 4) as usize;
            picture.pixels[i] = x as u8 * 10;
            picture.pixels[i + 1] = y as u8 * 10;
        }
    }
    blend_into(&mut shot, &picture, (-3, -2));
    // Desktop (0, 0) is the picture's (3, 2).
    assert_eq!(at(&shot, 0, 0), [30, 20, 0, 255]);
    assert_eq!(at(&shot, 2, 3), [50, 50, 0, 255]);
    assert_eq!(at(&shot, 3, 0), [0, 0, 0, 255]);
    // And off the right and bottom edges.
    let mut shot = screen(10, 10, [0, 0, 0]);
    blend_into(&mut shot, &picture, (7, 8));
    assert_eq!(at(&shot, 9, 9), [20, 10, 0, 255]);
    assert_eq!(at(&shot, 6, 9), [0, 0, 0, 255]);
}

#[test]
fn a_picture_entirely_off_the_capture_changes_nothing() {
    let mut shot = screen(10, 10, [1, 2, 3]);
    let before = shot.pixels.clone();
    blend_into(&mut shot, &frame(5, 5, [9, 9, 9, 255]), (40, 0));
    blend_into(&mut shot, &frame(5, 5, [9, 9, 9, 255]), (-5, 0));
    blend_into(&mut shot, &frame(5, 5, [9, 9, 9, 255]), (0, -20));
    assert_eq!(shot.pixels, before);
}

#[test]
fn a_short_picture_buffer_is_read_only_as_far_as_it_goes() {
    let mut shot = screen(4, 4, [0, 0, 0]);
    let picture = WindowFrame {
        width: 4,
        height: 4,
        pixels: [50, 50, 50, 255].repeat(5),
    };
    blend_into(&mut shot, &picture, (0, 0));
    assert_eq!(at(&shot, 0, 1), [50, 50, 50, 255]);
    assert_eq!(at(&shot, 1, 1), [0, 0, 0, 255]);
}

// ───────────── what the outputs keep of it ─────────────

/// A window's picture where every pixel differs, seeded, with the part
/// under (20..50, 10..26) taken from `secret`'s seed instead.
fn picture_with_secret(secret: u32, w: u32, h: u32) -> WindowFrame {
    let noise = |seed: u32| {
        let mut state = seed.wrapping_mul(2654435761).max(1);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            out.extend_from_slice(&[state as u8, (state >> 8) as u8, (state >> 16) as u8, 255]);
        }
        out
    };
    let mut pixels = noise(5);
    let hidden = noise(secret);
    for y in 10..26 {
        for x in 20..50 {
            let i = ((y * w + x) * 4) as usize;
            pixels[i..i + 4].copy_from_slice(&hidden[i..i + 4]);
        }
    }
    WindowFrame {
        width: w,
        height: h,
        pixels,
    }
}

/// An overlay that picked a covered 80 x 50 window at (30, 20), whose own
/// picture holds `secret` under a Redact box drawn after it landed.
fn overlay_with_window_secret(secret: u32) -> screen_mark::state::OverlayState {
    use screen_mark::geometry::{Color, Point, Size};
    use screen_mark::overlay::input::Outcome;
    use screen_mark::tools::Annotation;

    let shot = screen(160, 120, [90, 90, 90]);
    let mut o =
        screen_mark::state::OverlayState::new(shot, &screen_mark::config::Config::default());
    o.window_frames = true;
    o.window_pick = Some(vec![win((60, 30, 40, 40)), win((30, 20, 80, 50))]);
    o.on_cursor_moved(Point::new(35.0, 25.0));
    assert_eq!(o.on_mouse_down(), Outcome::FetchWindow);
    assert_eq!(
        o.land_window(Ok(picture_with_secret(secret, 80, 50))),
        Outcome::Redraw
    );
    // The secret is at (50..80, 30..46) on the capture.
    o.annotations.push(Annotation::Text {
        position: Point::new(52.0, 32.0),
        text: "hunter2".into(),
        color: Color::red(),
        font_size: 12.0,
    });
    o.annotations.push(Annotation::Redact {
        top_left: Point::new(50.0, 30.0),
        size: Size::new(30.0, 16.0),
        color: Color::new(0.0, 0.0, 0.0, 1.0),
    });
    o
}

#[test]
fn a_secret_in_a_window_picture_under_a_redact_box_reaches_no_output() {
    let (one, two) = (
        overlay_with_window_secret(11),
        overlay_with_window_secret(12),
    );
    assert_ne!(
        one.screenshot.pixels, two.screenshot.pixels,
        "the two pictures did land, with different secrets"
    );
    // Copy, save, pin, upload, send and History's picture.
    let (a, w, h) = one.flattened_selection().unwrap();
    assert_eq!((w, h), (80, 50));
    assert!(Some((a, w, h)) == two.flattened_selection());
    // What OCR reads.
    assert!(one.redacted_selection() == two.redacted_selection());
    // The markup that keeps History editable.
    let (e1, e2) = (
        one.editable_selection().unwrap().scrubbed(),
        two.editable_selection().unwrap().scrubbed(),
    );
    assert!(e1 == e2);
    assert!(!e1
        .annotations
        .iter()
        .any(|a| matches!(a, screen_mark::tools::Annotation::Text { .. })));
}
