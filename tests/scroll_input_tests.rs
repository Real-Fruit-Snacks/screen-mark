//! Automatic scrolling's platform layer: what can be checked without a
//! person or another app. The UI Automation and wheel paths themselves are
//! tried by `cargo run --example scroll_probe` on a window of its own.

#[cfg(target_os = "windows")]
use std::time::Duration;

use screen_mark::scroll_input::{
    absolute_coordinate, availability, landed_near, pointer_moved, wheel_delta,
    wheel_reaches_point, x11_point, ScrollError, StepSize, MAX_NOTCHES,
};
use screen_mark::uia::{percent_after, Client, ScrollPosition, UiaError, END_TOLERANCE};

fn at(percent: f64, view_size: f64) -> ScrollPosition {
    ScrollPosition::from_uia(percent, view_size)
}

#[test]
fn a_position_ui_automation_cannot_scroll_has_no_percent() {
    // UIA_ScrollPatternNoScroll is -1: the content fits, nothing to scroll.
    assert_eq!(at(-1.0, 100.0).percent, None);
    assert_eq!(at(f64::NAN, 50.0).percent, None);
    assert_eq!(at(0.0, 20.0).percent, Some(0.0));
    // Providers that overshoot are read as the end, not past it.
    assert_eq!(at(100.0000001, 20.0).percent, Some(100.0));
}

#[test]
fn the_end_is_100_percent_within_the_tolerance() {
    assert!(at(100.0, 10.0).at_end());
    assert!(at(100.0 - END_TOLERANCE, 10.0).at_end());
    assert!(!at(100.0 - END_TOLERANCE * 2.0, 10.0).at_end());
    assert!(!at(0.0, 10.0).at_end());
    // Nothing to scroll is as far as it goes.
    assert!(at(-1.0, 100.0).at_end());
}

#[test]
fn moved_since_says_whether_a_scroll_changed_the_percentage() {
    let before = at(40.0, 10.0);
    assert!(!at(40.0, 10.0).moved_since(&before));
    assert!(at(40.5, 10.0).moved_since(&before));
    assert!(at(39.0, 10.0).moved_since(&before), "up counts as a move");
    // A very long document moves by a tiny percentage per line.
    assert!(at(40.0001, 10.0).moved_since(&before));
    // The content stopped (or started) fitting: that is a change.
    assert!(at(-1.0, 100.0).moved_since(&before));
    assert!(!at(-1.0, 100.0).moved_since(&at(-1.0, 100.0)));
}

#[test]
fn percent_after_moves_by_a_fraction_of_the_view() {
    // A quarter of the content in view: the scrollable range is three
    // views, so half a view is a sixth of it.
    let p = percent_after(&at(0.0, 25.0), 0.5).unwrap();
    assert!((p - 100.0 / 6.0).abs() < 1e-9, "{p}");
    let p = percent_after(&at(50.0, 25.0), 1.0).unwrap();
    assert!((p - (50.0 + 100.0 / 3.0)).abs() < 1e-9, "{p}");
    // Never past either end.
    assert_eq!(percent_after(&at(90.0, 25.0), 1.0), Some(100.0));
    assert_eq!(percent_after(&at(5.0, 25.0), -1.0), Some(0.0));
    // Nothing to scroll, or no sensible fraction: no answer.
    assert_eq!(percent_after(&at(-1.0, 100.0), 0.5), None);
    assert_eq!(percent_after(&at(0.0, 100.0), 0.5), None);
    assert_eq!(percent_after(&at(0.0, 25.0), f64::NAN), None);
    assert_eq!(percent_after(&at(0.0, 0.0), 0.5), None);
}

#[test]
fn the_wheel_scrolls_down_by_whole_notches_and_no_further_than_the_cap() {
    assert_eq!(wheel_delta(0), 0);
    assert_eq!(wheel_delta(1), -120);
    assert_eq!(wheel_delta(3), -360);
    assert_eq!(wheel_delta(MAX_NOTCHES), -120 * MAX_NOTCHES as i32);
    assert_eq!(wheel_delta(MAX_NOTCHES + 1), -120 * MAX_NOTCHES as i32);
    assert_eq!(wheel_delta(u32::MAX), -120 * MAX_NOTCHES as i32);
}

#[test]
fn the_wheel_is_sent_only_where_windows_will_deliver_it_at_the_point() {
    // MOUSEWHEEL_ROUTING_MOUSE_POS: the window under the pointer gets it.
    assert!(wheel_reaches_point(Some(2), false));
    // Focus (0) and hybrid (1, focus for desktop apps) send it to the
    // focused window: only right when that is the one at the point.
    assert!(!wheel_reaches_point(Some(0), false));
    assert!(!wheel_reaches_point(Some(1), false));
    assert!(wheel_reaches_point(Some(0), true));
    assert!(wheel_reaches_point(Some(1), true));
    // Unknown: the same caution as focus.
    assert!(!wheel_reaches_point(None, false));
    assert!(wheel_reaches_point(None, true));
}

/// How Windows turns a normalized absolute coordinate back into a pixel
/// (`dx * extent / 65536`, rounded down).
fn windows_pixel(normalized: i32, origin: i32, extent: i32) -> i32 {
    origin + ((normalized as i64 * extent as i64) >> 16) as i32
}

#[test]
fn absolute_coordinates_land_on_the_pixel_they_name() {
    for &(origin, extent) in &[(0, 1920), (-1920, 4480), (-2560, 2561), (0, 1), (100, 7)] {
        let pixels = [origin, origin + 1, origin + extent / 2, origin + extent - 1];
        for pixel in pixels.into_iter().filter(|p| *p < origin + extent) {
            let n = absolute_coordinate(pixel, origin, extent);
            assert!(
                (0..=65535).contains(&n),
                "{pixel} in {origin}+{extent}: {n}"
            );
            assert_eq!(windows_pixel(n, origin, extent), pixel, "{origin}+{extent}");
        }
    }
    // Off the desktop: its edge pixels.
    assert_eq!(windows_pixel(absolute_coordinate(-10, 0, 100), 0, 100), 0);
    assert_eq!(windows_pixel(absolute_coordinate(500, 0, 100), 0, 100), 99);
    assert_eq!(absolute_coordinate(5, 0, 0), 0);
}

#[test]
fn the_pointer_counts_as_moved_only_when_it_left_where_the_last_step_put_it() {
    assert!(
        !pointer_moved(None, (10, 10)),
        "the first step has no last place"
    );
    assert!(!pointer_moved(Some((10, 10)), (10, 10)));
    assert!(pointer_moved(Some((10, 10)), (11, 10)));
    assert!(pointer_moved(Some((10, 10)), (10, 400)));
}

#[test]
fn the_move_back_is_corrected_only_when_it_landed_beside_the_place() {
    assert!(landed_near((100, 100), (100, 100)));
    assert!(landed_near((100, 100), (101, 99)));
    assert!(!landed_near((100, 100), (130, 100)));
    assert!(!landed_near((100, 100), (100, 60)));
}

#[test]
fn x11_points_are_kept_on_the_root_window() {
    assert_eq!(x11_point((10, 20), (1920, 1080)), (10, 20));
    assert_eq!(x11_point((-5, 20), (1920, 1080)), (0, 20));
    assert_eq!(x11_point((5000, 2000), (1920, 1080)), (1919, 1079));
    assert_eq!(
        x11_point((40_000, 40_000), (u16::MAX, u16::MAX)),
        (32_767, 32_767)
    );
}

#[test]
fn step_sizes_leave_room_for_overlap_by_default() {
    let step = StepSize::default();
    assert!(step.view_fraction > 0.0 && step.view_fraction < 1.0);
    assert!(step.wheel_notches >= 1 && step.wheel_notches <= MAX_NOTCHES);
}

#[test]
fn errors_say_what_happened_without_naming_anything_on_screen() {
    let wayland = ScrollError::Wayland.to_string();
    assert!(wayland.contains("Wayland"), "{wayland}");
    assert!(wayland.contains("crolling capture"), "{wayland}");
    for e in [
        ScrollError::PointerMoved,
        ScrollError::ButtonHeld,
        ScrollError::OwnWindow,
        ScrollError::TargetChanged,
        ScrollError::WheelGoesToFocus,
        ScrollError::NoWindow,
        ScrollError::NoInputDesktop,
        ScrollError::NoXTest,
    ] {
        assert!(!e.to_string().is_empty());
    }
    assert!(UiaError::Gone.to_string().contains("gone"));
}

#[cfg(target_os = "windows")]
#[test]
fn scrolling_is_available_on_windows() {
    assert!(availability().is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn wayland_refuses_scrolling_with_a_reason() {
    // The only test in this file that touches the environment.
    std::env::set_var("SCREEN_MARK_CAPTURE", "portal");
    assert!(matches!(availability(), Err(ScrollError::Wayland)));
    assert!(matches!(
        screen_mark::scroll_input::Wheel::at((10, 10)),
        Err(ScrollError::Wayland)
    ));
    assert!(matches!(
        screen_mark::scroll_input::Scroller::at((10, 10), None, StepSize::default()),
        Err(ScrollError::Wayland)
    ));
    std::env::remove_var("SCREEN_MARK_CAPTURE");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn ui_automation_is_windows_only() {
    assert!(matches!(Client::start(), Err(UiaError::Unsupported)));
}

/// The client starts its COM thread, answers through the channel, and finds
/// nothing where there is no window. The point is far off every monitor, so
/// no app is asked anything.
#[cfg(target_os = "windows")]
#[test]
fn the_client_answers_from_its_own_thread() {
    let client = Client::start().expect("UI Automation starts");
    let found = client
        .find_scrollable((-100_000, -100_000))
        .wait(Duration::from_secs(10))
        .expect("an answer");
    assert!(found.is_none());

    // Polling without blocking: the answer arrives within the time limit.
    let pending = client.find_scrollable((-100_000, -100_000));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let answer = loop {
        if let Some(answer) = pending.try_take() {
            break answer;
        }
        assert!(std::time::Instant::now() < deadline, "no answer in time");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(answer.expect("an answer").is_none());

    // Clones share the thread; it ends when the last one is dropped.
    let other = client.clone();
    drop(client);
    assert!(other
        .find_scrollable((-100_000, -100_000))
        .wait(Duration::from_secs(10))
        .is_ok());
}

#[cfg(target_os = "windows")]
#[test]
fn the_wheel_refuses_a_point_with_no_window() {
    assert!(matches!(
        screen_mark::scroll_input::Wheel::at((-100_000, -100_000)),
        Err(ScrollError::NoWindow)
    ));
}
