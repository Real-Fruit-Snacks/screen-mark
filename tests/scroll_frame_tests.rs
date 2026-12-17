//! The controls of a scrolling capture, without a display: what they show,
//! where their buttons are, what a screen reader hears and how often, and
//! where they go on monitors with different scale factors.

use std::time::{Duration, Instant};

use screen_mark::access::Role;
use screen_mark::display::{Monitor, Rect};
use screen_mark::scroll_frame::{
    keys_text, plan, Button, ControlsView, KeyState, BORDER, GAP, H, SPEAK_EVERY, W,
};
use screen_mark::scroll_input::Method;
use screen_mark::scroll_session::{Mode, Note, Progress};

fn progress(mode: Mode, height: u32) -> Progress {
    Progress {
        mode,
        width: 800,
        height,
        note: None,
        method: (mode == Mode::Auto).then_some(Method::Wheel),
    }
}

fn ready() -> (KeyState, KeyState) {
    (
        KeyState::Ready("Ctrl+Alt+Enter".into()),
        KeyState::Ready("Ctrl+Alt+Esc".into()),
    )
}

fn view(mode: Mode, height: u32) -> ControlsView {
    let (f, c) = ready();
    ControlsView::new(progress(mode, height), false, f, c)
}

#[test]
fn the_mode_button_says_what_pressing_it_does() {
    assert_eq!(view(Mode::Manual, 600).label(Button::Mode), "Auto-scroll");
    assert_eq!(view(Mode::Auto, 600).label(Button::Mode), "Scroll myself");
    assert_eq!(view(Mode::Auto, 600).label(Button::Finish), "Finish");
}

#[test]
fn each_button_is_where_it_is_drawn_and_inside_the_controls() {
    let v = view(Mode::Manual, 600);
    for b in Button::ALL {
        let (x, y, w, h) = v.button_rect(b);
        assert!(x >= 0.0 && y >= 0.0 && x + w <= W && y + h <= H, "{b:?}");
        assert_eq!(v.button_at(x + w / 2.0, y + h / 2.0), Some(b));
        assert_eq!(v.button_at(x - 1.0, y + h / 2.0).filter(|o| *o == b), None);
    }
    assert_eq!(v.button_at(20.0, 20.0), None, "the readout");
    assert_eq!(v.button_at(W / 2.0, H - 4.0), None, "the bottom lines");
}

#[test]
fn the_readout_shows_the_height_and_what_to_do() {
    let v = view(Mode::Manual, 12_345);
    assert_eq!(v.title(), "Scrolling capture \u{b7} 12,345 px tall");
    assert!(v.hint().starts_with("Scroll the window"));
    assert_eq!(
        v.keys_line(),
        "Ctrl+Alt+Enter finishes \u{b7} Ctrl+Alt+Esc cancels"
    );
    let auto = view(Mode::Auto, 900);
    assert!(auto.title().starts_with("Scrolling for you"));
    assert!(auto.hint().contains("leave the mouse"));
    // A note takes the hint's place.
    let mut noted = view(Mode::Manual, 900);
    noted.progress.note = Some(Note::TooFar);
    assert_eq!(noted.hint(), Note::TooFar.text());
}

#[test]
fn the_readout_says_when_the_area_was_made_smaller() {
    let (f, c) = ready();
    let v = ControlsView::new(progress(Mode::Manual, 600), true, f, c);
    assert!(v
        .keys_line()
        .starts_with("Area made smaller to fit these controls"));
}

#[test]
fn a_key_that_could_not_be_registered_points_to_its_button() {
    let taken = KeyState::Unavailable {
        key: "Ctrl+Alt+Esc".into(),
        why: "Ctrl+Alt+Esc is taken by another app".into(),
    };
    let finish = KeyState::Ready("Ctrl+Alt+Enter".into());
    assert_eq!(
        keys_text(&finish, &taken, false),
        "Ctrl+Alt+Enter finishes \u{b7} Ctrl+Alt+Esc isn't available: use Cancel"
    );
    // A screen reader hears why.
    assert_eq!(
        keys_text(&finish, &taken, true),
        "Ctrl+Alt+Enter finishes \u{b7} Ctrl+Alt+Esc is taken by another app: use Cancel"
    );
    let (f, _) = ready();
    let mut v = ControlsView::new(progress(Mode::Manual, 600), true, f, taken);
    assert!(v.spoken(Instant::now()).contains("taken by another app"));
    assert!(!v.keys_line().contains("taken by another app"));
    assert_eq!(
        keys_text(&KeyState::Unbound, &KeyState::Unbound, false),
        "Use the buttons to finish or cancel"
    );
    assert_eq!(
        keys_text(&KeyState::Unbound, &KeyState::Ready("F9".into()), false),
        "F9 cancels"
    );
}

#[test]
fn a_screen_reader_hears_the_mode_the_height_and_how_to_finish() {
    let mut v = view(Mode::Manual, 2_400);
    let snap = v.snapshot(Instant::now());
    let said = snap.status.unwrap();
    assert!(said.contains("scroll the window yourself"), "{said}");
    assert!(said.contains("2,400 pixels tall"), "{said}");
    assert!(said.contains("Ctrl+Alt+Enter finishes"), "{said}");
    let labels: Vec<_> = snap.controls.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["Auto-scroll", "Finish", "Cancel"]);
    assert!(snap.controls.iter().all(|c| c.role == Role::Button));
    assert_eq!(snap.focus, None, "it never takes focus");
}

#[test]
fn the_height_is_spoken_at_most_every_few_seconds_but_a_change_of_mode_at_once() {
    let t0 = Instant::now();
    let mut v = view(Mode::Manual, 600);
    let first = v.spoken(t0);
    assert_eq!(v.speak_due(), None);
    v.progress.height = 700;
    assert_eq!(v.spoken(t0 + Duration::from_secs(1)), first, "not yet");
    assert_eq!(v.speak_due(), Some(t0 + SPEAK_EVERY));
    let later = v.spoken(t0 + SPEAK_EVERY);
    assert!(later.contains("700 pixels"), "{later}");
    assert_eq!(v.speak_due(), None);
    // Automatic scrolling starts: said at once.
    v.progress.mode = Mode::Auto;
    v.progress.height = 760;
    let now = v.spoken(t0 + SPEAK_EVERY + Duration::from_millis(100));
    assert!(now.contains("scrolling for you"), "{now}");
    // So is a note.
    v.progress.note = Some(Note::AutoLost);
    let noted = v.spoken(t0 + SPEAK_EVERY + Duration::from_millis(200));
    assert!(noted.contains("lost its place"), "{noted}");
}

#[test]
fn the_controls_draw_at_their_size_with_the_finish_button_lit() {
    for scale in [1.0f32, 1.5, 2.0] {
        let v = view(Mode::Manual, 600);
        let p = v.render(scale);
        assert_eq!(p.width(), (W * scale).round() as u32);
        assert_eq!(p.height(), (H * scale).round() as u32);
        // The middle of Finish's left edge band: the beacon colour.
        let (x, y, _, h) = v.button_rect(Button::Finish);
        let (px, py) = (((x + 3.0) * scale) as u32, ((y + h / 2.0) * scale) as u32);
        let c = p.pixel(px, py).unwrap();
        let beacon = screen_mark::theme::beacon();
        assert_eq!((c.red(), c.green(), c.blue()), beacon, "at {scale}");
    }
}

fn monitor(x: i32, y: i32, w: u32, h: u32) -> Monitor {
    Monitor {
        area: Rect::new(x, y, w, h),
        work: Rect::new(x, y, w, h),
    }
}

#[test]
fn the_controls_are_sized_for_the_monitor_they_land_on() {
    // A full-HD monitor at 100% and a 4K one at 200% to its right. The
    // area fills the first, so the controls go on the second, twice the
    // size.
    let monitors = [monitor(0, 0, 1920, 1080), monitor(1920, 0, 3840, 2160)];
    let scale_of = |m: &Monitor| if m.area.x == 0 { 1.0 } else { 2.0 };
    let p = plan(Rect::new(0, 0, 1920, 1080), &monitors, scale_of).unwrap();
    assert_eq!(p.scale, 2.0);
    assert!(!p.layout.inset);
    assert_eq!(
        (p.layout.controls.w, p.layout.controls.h),
        ((W * 2.0) as u32, (H * 2.0) as u32)
    );
    assert!(p.layout.controls.x >= 1920);
    // On one monitor, its own scale.
    let p = plan(Rect::new(2200, 200, 1200, 1000), &monitors, scale_of).unwrap();
    assert_eq!(p.scale, 2.0);
    assert_eq!(p.layout.frame[0].h, (BORDER * 2.0) as u32);
    assert_eq!(
        p.layout.controls.y,
        200 + 1000 + (BORDER * 2.0) as i32 + (GAP * 2.0) as i32
    );
    let p = plan(Rect::new(200, 200, 800, 500), &monitors, scale_of).unwrap();
    assert_eq!(p.scale, 1.0);
    assert_eq!(p.layout.controls.w, W as u32);
}
