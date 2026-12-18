//! A capture taken again by Retake with marks is held before it leaves,
//! in the same prompt as the check for secrets: its Redact and Pixelate
//! boxes are outlined, every output waits (Copy text and "Copy as soon as
//! a region is drawn" included), and one press after the prompt shows lets
//! it go. Driven like `secret_check_tests`, with a made-up scanner.

use std::time::{Duration, Instant};

use screen_mark::capture::CapturedScreen;
use screen_mark::config::Config;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::keys::{KeyMap, Mods, Named};
use screen_mark::ocr::{Bounds, OcrError};
use screen_mark::overlay::hold::{
    Output, PromptButton, Reason, RetakeCheck, Stage, Step, SETTLE, UPLOAD_CONFIRM,
};
use screen_mark::overlay::input::{KeyInput, Outcome};
use screen_mark::overlay::selection::Selection;
use screen_mark::scan::{Hit, Kind};
use screen_mark::state::OverlayState;
use screen_mark::tools::Annotation;

const W: u32 = 800;
const H: u32 = 600;

fn capture() -> CapturedScreen {
    CapturedScreen {
        pixels: vec![200u8; (W * H * 4) as usize],
        width: W,
        height: H,
        x_offset: 0,
        y_offset: 0,
        scale_factor: 1.0,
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
        block_size: 10,
    }
}

fn arrow() -> Annotation {
    Annotation::Arrow {
        start: Point::new(150.0, 150.0),
        end: Point::new(250.0, 200.0),
        color: Color::red(),
        thickness: 3.0,
        style: Default::default(),
    }
}

/// An overlay as Retake with marks lands it: the region selected, the
/// marks put back, and the capture held for a look.
fn retaken(config: &Config, marks: Vec<Annotation>, unplaced: Vec<String>) -> OverlayState {
    let mut o = OverlayState::new(capture(), config);
    o.selection = Some(Selection {
        x: 100.0,
        y: 100.0,
        width: 400.0,
        height: 300.0,
    });
    o.annotations = marks;
    o.hold.retake = Some(RetakeCheck {
        unplaced,
        released: false,
    });
    o
}

fn later(t: Instant) -> Instant {
    t + SETTLE + Duration::from_millis(50)
}

fn finish(o: &mut OverlayState, step: Step, found: Result<Vec<Hit>, OcrError>, t: Instant) -> Step {
    match step {
        Step::Scan(job) => o.scanned(job.id, found, t),
        other => other,
    }
}

fn reasons(o: &OverlayState) -> Vec<Reason> {
    match &o.hold.stage {
        Stage::Held { reasons, .. } => reasons.clone(),
        other => panic!("not held: {other:?}"),
    }
}

#[test]
fn a_retaken_capture_is_held_even_when_nothing_is_found() {
    let mut o = retaken(&Config::default(), vec![arrow()], vec![]);
    assert!(o.hold.retake_pending());
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    assert!(matches!(step, Step::Scan(_)), "the scanner still reads it");
    assert_eq!(finish(&mut o, step, Ok(vec![]), t), Step::Wait);
    assert_eq!(
        reasons(&o),
        vec![Reason::Retake {
            boxes: 0,
            unplaced: vec![]
        }]
    );
    let prompt = o.prompt().unwrap();
    assert_eq!(prompt.title, "Check the marks Retake with marks put back");
    assert_eq!(prompt.lines, vec!["Check each mark is where it should be."]);
    // Nothing found, so nothing to go ahead "anyway" over, and nothing to
    // redact.
    assert!(!prompt.keys.contains("anyway"), "{}", prompt.keys);
    assert_eq!(
        prompt.buttons,
        vec![(PromptButton::GoAhead, "Copy".to_string())]
    );
}

#[test]
fn one_press_after_the_prompt_shows_lets_it_go() {
    let mut o = retaken(&Config::default(), vec![arrow()], vec![]);
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    finish(&mut o, step, Ok(vec![]), t);
    // The second click of a double-click is not a press of its own.
    assert_eq!(
        o.ask(Output::Copy, t + Duration::from_millis(100)),
        Step::Wait
    );
    assert!(o.hold.retake_pending());
    assert_eq!(o.ask(Output::Copy, later(t)), Step::Go(Output::Copy));
    assert!(!o.hold.retake_pending());
    assert!(!o.hold.is_up());
}

#[test]
fn once_let_go_an_edit_does_not_hold_it_for_the_marks_again() {
    let mut o = retaken(&Config::default(), vec![arrow()], vec![]);
    let t = Instant::now();
    let step = o.ask(Output::Save, t);
    finish(&mut o, step, Ok(vec![]), t);
    assert_eq!(o.ask(Output::Save, later(t)), Step::Go(Output::Save));
    // The person moves a mark; the capture is read again, and goes ahead
    // when nothing is found.
    o.annotations.push(arrow());
    let t2 = later(later(t));
    let step = o.ask(Output::Save, t2);
    assert!(matches!(step, Step::Scan(_)));
    assert_eq!(finish(&mut o, step, Ok(vec![]), t2), Step::Go(Output::Save));
}

#[test]
fn redact_and_pixelate_boxes_are_outlined_until_it_is_let_go() {
    let marks = vec![
        redact(120.0, 130.0, 80.0, 20.0),
        arrow(),
        pixelate(300.0, 200.0, 50.0, 40.0),
    ];
    let mut o = retaken(&Config::default(), marks, vec![]);
    assert_eq!(
        o.retake_outlines(),
        vec![
            Bounds::new(120.0, 130.0, 80.0, 20.0),
            Bounds::new(300.0, 200.0, 50.0, 40.0)
        ]
    );
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    finish(&mut o, step, Ok(vec![]), t);
    assert_eq!(
        reasons(&o),
        vec![Reason::Retake {
            boxes: 2,
            unplaced: vec![]
        }]
    );
    let lines = o.prompt().unwrap().lines;
    assert_eq!(
        lines,
        vec!["Its 2 Redact and Pixelate boxes stayed where they were, outlined: check they still cover what they should."]
    );
    assert_eq!(o.ask(Output::Copy, later(t)), Step::Go(Output::Copy));
    assert!(o.retake_outlines().is_empty());
}

#[test]
fn an_overlay_that_is_not_a_retake_outlines_nothing() {
    let mut o = retaken(
        &Config::default(),
        vec![redact(120.0, 130.0, 80.0, 20.0)],
        vec![],
    );
    o.hold.retake = None;
    assert!(!o.hold.retake_pending());
    assert!(o.retake_outlines().is_empty());
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    assert_eq!(finish(&mut o, step, Ok(vec![]), t), Step::Go(Output::Copy));
}

#[test]
fn the_prompt_names_the_marks_that_stayed_where_they_were() {
    let unplaced: Vec<String> = (1..=5)
        .map(|n| format!("mark {n} (Rectangle on a Button): not found"))
        .collect();
    let mut o = retaken(
        &Config::default(),
        vec![redact(120.0, 130.0, 80.0, 20.0)],
        unplaced,
    );
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    finish(&mut o, step, Ok(vec![]), t);
    let prompt = o.prompt().unwrap();
    assert_eq!(
        prompt.lines,
        vec![
            "Its Redact or Pixelate box stayed where it was, outlined: check it still covers what it should.",
            "Stayed where it was: mark 1 (Rectangle on a Button): not found.",
            "Stayed where it was: mark 2 (Rectangle on a Button): not found.",
            "Stayed where it was: mark 3 (Rectangle on a Button): not found.",
            "2 more marks stayed where they were.",
        ]
    );
    // A screen reader hears the same.
    let status = o.prompt_status().unwrap();
    assert!(
        status.starts_with("Check the marks Retake with marks put back."),
        "{status}"
    );
    assert!(
        status.contains("mark 3 (Rectangle on a Button)"),
        "{status}"
    );
}

#[test]
fn copy_text_goes_ahead_at_once_unless_a_retake_is_held() {
    let mut o = retaken(&Config::default(), vec![arrow()], vec![]);
    o.hold.retake = None;
    let t = Instant::now();
    assert_eq!(o.ask(Output::Ocr, t), Step::Go(Output::Ocr));
    assert!(!o.hold.is_up());

    let mut o = retaken(&Config::default(), vec![arrow()], vec![]);
    let step = o.ask(Output::Ocr, t);
    assert!(matches!(step, Step::Scan(_)));
    assert_eq!(finish(&mut o, step, Ok(vec![]), t), Step::Wait);
    let prompt = o.prompt().unwrap();
    assert!(
        prompt.keys.contains("Copy text again copies its text"),
        "{}",
        prompt.keys
    );
    assert_eq!(
        prompt.buttons,
        vec![(PromptButton::GoAhead, "Copy text".to_string())]
    );
    // The prompt's button asks for Copy text again, as a click would.
    assert_eq!(o.press_prompt(PromptButton::GoAhead), Outcome::Ocr);
    assert_eq!(o.ask(Output::Ocr, later(t)), Step::Go(Output::Ocr));
}

#[test]
fn copy_text_is_one_of_the_outputs_and_copy_on_release_is_routed_by_the_app() {
    assert_eq!(Output::of(Outcome::Ocr), Some(Output::Ocr));
    assert_eq!(Output::Ocr.outcome(), Outcome::Ocr);
    assert!(Output::ALL.contains(&Output::Ocr));
    // "Copy as soon as a region is drawn" stays its own outcome; the app
    // asks for Copy instead while `retake_pending` (see `main.rs`).
    assert_eq!(Output::of(Outcome::CopyOnRelease), None);
    let mut config = Config::default();
    config.general.finish_on_release = true;
    let mut o = retaken(&config, vec![arrow()], vec![]);
    o.selection = None;
    o.on_cursor_moved(Point::new(100.0, 100.0));
    o.on_mouse_down();
    o.on_cursor_moved(Point::new(300.0, 200.0));
    assert_eq!(o.on_mouse_up(), Outcome::CopyOnRelease);
    assert!(o.hold.retake_pending());
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    finish(&mut o, step, Ok(vec![]), t);
    assert!(matches!(
        o.hold.stage,
        Stage::Held {
            output: Output::Copy,
            ..
        }
    ));
}

#[test]
fn a_held_or_synthetic_copy_text_key_never_sends_the_capture() {
    let mut config = Config::default();
    config.keys.ocr = "Ctrl+T".to_string();
    let km = KeyMap::from_report(&config.key_report());
    let mut o = retaken(&config, vec![arrow()], vec![]);
    let ctrl_t = KeyInput::typed("t").with(Mods::CTRL);
    assert_eq!(o.on_key(&ctrl_t, &km), Outcome::Ocr);
    assert_eq!(o.on_key(&ctrl_t.clone().repeated(), &km), Outcome::Nothing);
    assert_eq!(o.on_key(&ctrl_t.synthesized(), &km), Outcome::Nothing);
}

#[test]
fn with_the_scanner_off_it_is_still_held_and_an_edit_brings_the_prompt_back() {
    let mut config = Config::default();
    config.general.check_for_secrets = false;
    let mut o = retaken(&config, vec![arrow()], vec![]);
    let t = Instant::now();
    assert_eq!(o.ask(Output::Pin, t), Step::Wait);
    assert!(matches!(
        o.hold.stage,
        Stage::Held {
            output: Output::Pin,
            ..
        }
    ));
    // An edit while it is up: the prompt is shown again for the new
    // capture, and a press right after it is not a release.
    o.annotations.push(arrow());
    assert_eq!(o.follow_edits(), None);
    let shown = match o.hold.stage {
        Stage::Held { shown_at, .. } => shown_at,
        ref other => panic!("not held: {other:?}"),
    };
    assert_eq!(o.ask(Output::Pin, shown), Step::Wait);
    assert_eq!(o.ask(Output::Pin, later(shown)), Step::Go(Output::Pin));
}

#[test]
fn secrets_and_the_retake_share_one_prompt_and_one_release() {
    let mut o = retaken(&Config::default(), vec![arrow()], vec![]);
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    let card = Hit {
        kind: Kind::CardNumber,
        bounds: Bounds::new(40.0, 50.0, 160.0, 20.0),
    };
    finish(&mut o, step, Ok(vec![card]), t);
    let r = reasons(&o);
    assert_eq!(r.len(), 2, "{r:?}");
    assert!(matches!(r[0], Reason::Secrets(_)));
    assert!(matches!(r[1], Reason::Retake { .. }));
    let prompt = o.prompt().unwrap();
    assert_eq!(prompt.title, "This may show a secret");
    assert!(prompt
        .lines
        .contains(&"Check the marks Retake with marks put back".to_string()));
    assert_eq!(o.hold.outlines.len(), 1, "the scanner's hit is outlined");
    assert_eq!(o.ask(Output::Copy, later(t)), Step::Go(Output::Copy));
    assert!(!o.hold.retake_pending());
    assert!(o.hold.outlines.is_empty());
}

#[test]
fn uploads_own_confirmation_follows_the_release() {
    let mut config = Config::default();
    config.general.imgur_client_id = "test".to_string();
    let mut o = retaken(&config, vec![arrow()], vec![]);
    let t = Instant::now();
    let step = o.ask(Output::Upload, t);
    finish(&mut o, step, Ok(vec![]), t);
    let t2 = later(t);
    // The release, then Upload's own warning: it is public.
    assert_eq!(o.ask(Output::Upload, t2), Step::Wait);
    assert!(o.upload_confirmed);
    assert_eq!(o.toast_message.as_deref(), Some(UPLOAD_CONFIRM));
    assert_eq!(
        o.ask(Output::Upload, t2 + Duration::from_millis(100)),
        Step::Wait
    );
    assert_eq!(o.ask(Output::Upload, later(t2)), Step::Go(Output::Upload));
}

#[test]
fn escape_withdraws_the_prompt_but_the_capture_stays_held() {
    let km = KeyMap::from_report(&Config::default().key_report());
    let mut o = retaken(&Config::default(), vec![arrow()], vec![]);
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    finish(&mut o, step, Ok(vec![]), t);
    assert!(o.hold.is_up());
    assert_eq!(
        o.on_key(&KeyInput::named(Named::Escape), &km),
        Outcome::Redraw
    );
    assert!(!o.hold.is_up());
    assert!(o.hold.retake_pending());
    // Asked again, it is held again: the go-ahead was never given.
    let t2 = later(t);
    let step = o.ask(Output::Copy, t2);
    assert_eq!(finish(&mut o, step, Ok(vec![]), t2), Step::Wait);
    assert!(o.hold.is_up());
}
