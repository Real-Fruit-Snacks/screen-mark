//! The check for secrets before a capture leaves the overlay, driven like
//! the app drives it (`main.rs`): an output is asked for, the scan it
//! starts is run here with a made-up scanner instead of on a worker thread
//! with OCR, and the result is handed back. No window, display or OCR
//! engine needed.

use std::time::{Duration, Instant};

use screen_mark::access::Request;
use screen_mark::capture::CapturedScreen;
use screen_mark::config::Config;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::keys::{KeyMap, Mods, Named};
use screen_mark::ocr::{Bounds, Line, OcrError, Page, Word};
use screen_mark::overlay::hold::{
    self, found_phrase, Flag, Output, PromptButton, Reason, Stage, Step, SETTLE,
};
use screen_mark::overlay::input::{KeyInput, Outcome};
use screen_mark::overlay::selection::Selection;
use screen_mark::scan::{scan_with, Hit, Kind};
use screen_mark::state::OverlayState;
use screen_mark::tools::{Annotation, ToolKind};

const W: u32 = 800;
const H: u32 = 600;
/// The region every test selects.
const SEL: (f32, f32, f32, f32) = (100.0, 100.0, 400.0, 300.0);

fn capture() -> CapturedScreen {
    let mut pixels = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let i = ((y * W + x) * 4) as usize;
            pixels[i] = 200;
            pixels[i + 1] = 210;
            pixels[i + 2] = 220;
            pixels[i + 3] = 255;
        }
    }
    CapturedScreen {
        pixels,
        width: W,
        height: H,
        x_offset: 0,
        y_offset: 0,
        scale_factor: 1.0,
    }
}

fn overlay_with(config: &Config) -> OverlayState {
    let mut o = OverlayState::new(capture(), config);
    o.selection = Some(Selection {
        x: SEL.0,
        y: SEL.1,
        width: SEL.2,
        height: SEL.3,
    });
    o
}

fn overlay() -> OverlayState {
    overlay_with(&Config::default())
}

fn keymap() -> KeyMap {
    KeyMap::from_report(&Config::default().key_report())
}

/// A card number at (40, 50) in the selection, 160 x 20.
fn card() -> Hit {
    Hit {
        kind: Kind::CardNumber,
        bounds: Bounds::new(40.0, 50.0, 160.0, 20.0),
    }
}

fn email() -> Hit {
    Hit {
        kind: Kind::Email,
        bounds: Bounds::new(40.0, 120.0, 200.0, 18.0),
    }
}

/// Run the scan `step` asks for, if any, with `found` as what the scanner
/// finds, and hand the result back as the app does.
fn finish(
    o: &mut OverlayState,
    step: Step,
    found: Result<Vec<Hit>, OcrError>,
    now: Instant,
) -> Step {
    match step {
        Step::Scan(job) => o.scanned(job.id, found, now),
        other => other,
    }
}

/// Ask for `output` and run the scan it starts.
fn ask_and_scan(
    o: &mut OverlayState,
    output: Output,
    found: Result<Vec<Hit>, OcrError>,
    now: Instant,
) -> Step {
    let step = o.ask(output, now);
    assert!(matches!(step, Step::Scan(_)), "a scan starts: {step:?}");
    finish(o, step, found, now)
}

fn held(o: &OverlayState) -> Option<(Output, Vec<Reason>)> {
    match &o.hold.stage {
        Stage::Held {
            output, reasons, ..
        } => Some((*output, reasons.clone())),
        _ => None,
    }
}

fn later(t: Instant) -> Instant {
    t + SETTLE + Duration::from_millis(50)
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Rectangle {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        color: Color::red(),
        thickness: 3.0,
        style: Default::default(),
    }
}

// ───────────── nothing found ─────────────

#[test]
fn a_clean_capture_goes_ahead_after_one_scan() {
    let mut o = overlay();
    let t = Instant::now();
    assert_eq!(
        ask_and_scan(&mut o, Output::Copy, Ok(vec![]), t),
        Step::Go(Output::Copy)
    );
    assert_eq!(o.hold.stage, Stage::Idle);
    // Asked again for the same capture: no second scan.
    assert_eq!(o.ask(Output::Save, t), Step::Go(Output::Save));
}

#[test]
fn the_overlay_says_it_is_checking_and_escape_cancels_the_waiting_action() {
    let mut o = overlay();
    let t = Instant::now();
    let step = o.ask(Output::Copy, t);
    let Step::Scan(job) = step else {
        panic!("{step:?}")
    };
    assert!(o.hold.is_up());
    let prompt = o.prompt().unwrap();
    assert!(prompt.title.contains("Checking for secrets before copying"));
    assert!(o.prompt_status().unwrap().contains("Escape cancels"));
    // A second press while it reads is the same request.
    assert_eq!(o.ask(Output::Copy, t), Step::Wait);
    // Escape cancels, and leaves the overlay open.
    assert_eq!(
        o.on_key(&KeyInput::named(Named::Escape), &keymap()),
        Outcome::Redraw
    );
    assert_eq!(o.hold.stage, Stage::Idle);
    // The result still arrives, and nothing goes.
    assert_eq!(o.scanned(job.id, Ok(vec![]), t), Step::Wait);
    // It is kept: the next press goes at once.
    assert_eq!(o.ask(Output::Copy, t), Step::Go(Output::Copy));
}

#[test]
fn the_scan_reads_the_flattened_selection() {
    let mut o = overlay();
    o.annotations.push(rect(150.0, 150.0, 50.0, 50.0));
    let Step::Scan(job) = o.ask(Output::Copy, Instant::now()) else {
        panic!()
    };
    let (pixels, w, h) = o.flattened_selection().unwrap();
    assert_eq!((job.width, job.height), (w, h));
    assert_eq!(job.pixels, pixels);
}

#[test]
fn a_tiny_capture_is_not_scanned() {
    let mut o = overlay();
    o.selection = Some(Selection {
        x: 10.0,
        y: 10.0,
        width: 5.0,
        height: 40.0,
    });
    assert_eq!(o.ask(Output::Copy, Instant::now()), Step::Go(Output::Copy));
}

#[test]
fn without_a_selection_nothing_is_asked() {
    let mut o = overlay();
    o.selection = None;
    assert_eq!(o.ask(Output::Copy, Instant::now()), Step::Wait);
    assert!(!o.hold.is_up());
}

#[test]
fn with_the_check_off_outputs_go_at_once() {
    let mut config = Config::default();
    config.general.check_for_secrets = false;
    let mut o = overlay_with(&config);
    assert_eq!(o.ask(Output::Copy, Instant::now()), Step::Go(Output::Copy));
    assert!(o.prompt().is_none());
}

// ───────────── something found ─────────────

#[test]
fn a_hit_holds_the_action_and_outlines_it_in_image_pixels() {
    let mut o = overlay();
    let t = Instant::now();
    assert_eq!(
        ask_and_scan(&mut o, Output::Copy, Ok(vec![card(), email()]), t),
        Step::Wait
    );
    let (output, reasons) = held(&o).expect("held");
    assert_eq!(output, Output::Copy);
    assert_eq!(reasons.len(), 1);
    // The outline is the area a Redact box needs, moved from the crop to
    // the image.
    let area = card().redact_area(400, 300).moved(100.0, 100.0);
    assert_eq!(o.hold.outlines.len(), 2);
    assert_eq!(
        o.hold.outlines[0],
        Flag {
            kind: Kind::CardNumber,
            area
        }
    );
    let prompt = o.prompt().unwrap();
    assert_eq!(prompt.title, "This may show a secret");
    assert_eq!(prompt.lines, ["Found 1 card number and 1 email address."]);
    assert_eq!(
        prompt.keys,
        "X redacts them all, Ctrl+C copies anyway, Esc goes back"
    );
    let buttons: Vec<_> = prompt
        .buttons
        .iter()
        .map(|(b, l)| (*b, l.as_str()))
        .collect();
    assert_eq!(
        buttons,
        [
            (PromptButton::RedactAll, "Redact all"),
            (PromptButton::GoAhead, "Copy anyway")
        ]
    );
}

#[test]
fn pressing_again_after_a_moment_goes_ahead_without_redacting() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    // Too soon: the second click of a double-click.
    assert_eq!(
        o.ask(Output::Copy, t + Duration::from_millis(200)),
        Step::Wait
    );
    assert!(held(&o).is_some());
    assert_eq!(o.ask(Output::Copy, later(t)), Step::Go(Output::Copy));
    assert_eq!(o.hold.stage, Stage::Idle);
    assert!(o.hold.outlines.is_empty());
    assert!(
        o.annotations.is_empty(),
        "going ahead doesn't redact anything"
    );
    // The go-ahead lasts while the capture is the same.
    assert_eq!(o.ask(Output::Save, later(t)), Step::Go(Output::Save));
}

#[test]
fn key_repeats_and_synthetic_presses_never_send_the_capture() {
    let mut o = overlay();
    let km = keymap();
    let ctrl_c = KeyInput::typed("c").with(Mods::CTRL);
    assert_eq!(o.on_key(&ctrl_c, &km), Outcome::Copy);
    assert_eq!(o.on_key(&ctrl_c.clone().repeated(), &km), Outcome::Nothing);
    assert_eq!(
        o.on_key(&ctrl_c.clone().synthesized(), &km),
        Outcome::Nothing
    );
    let enter = KeyInput::named(Named::Enter);
    assert_eq!(o.on_key(&enter, &km), Outcome::Copy);
    assert_eq!(o.on_key(&enter.clone().repeated(), &km), Outcome::Nothing);
    assert_eq!(o.on_key(&enter.synthesized(), &km), Outcome::Nothing);
    let ctrl_s = KeyInput::typed("s").with(Mods::CTRL);
    assert_eq!(o.on_key(&ctrl_s, &km), Outcome::Save);
    assert_eq!(o.on_key(&ctrl_s.clone().repeated(), &km), Outcome::Nothing);
    // Other keys still repeat: holding Ctrl+Z undoes step after step.
    o.annotations.push(rect(150.0, 150.0, 10.0, 10.0));
    o.undo_stack.push(screen_mark::tools::UndoAction::Add(0));
    let ctrl_z = KeyInput::typed("z").with(Mods::CTRL).repeated();
    assert_eq!(o.on_key(&ctrl_z, &km), Outcome::Redraw);
}

#[test]
fn a_press_is_a_repeat_only_for_a_key_that_went_down_in_this_overlay() {
    // On X11 the last overlay can close before Enter comes up; the next
    // Enter then arrives marked as a repeat. It is a new press.
    let mut o = overlay();
    let km = keymap();
    let enter = KeyInput::named(Named::Enter);
    assert_eq!(o.on_key(&enter.clone().repeated(), &km), Outcome::Copy);
    assert_eq!(o.on_key(&enter.clone().repeated(), &km), Outcome::Nothing);
    // Up, then down again: a new press, whatever it is marked.
    o.on_key_up(&enter);
    assert_eq!(o.on_key(&enter.clone().repeated(), &km), Outcome::Copy);
    // A key held while the overlay lost the keyboard never comes up here.
    o.on_focus_lost();
    assert_eq!(o.on_key(&enter.repeated(), &km), Outcome::Copy);
}

#[test]
fn another_action_takes_the_prompt_over_and_needs_its_own_press() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    let t2 = later(t);
    // Save after the warning showed for Copy: the prompt now waits for
    // Save, shown again from now.
    assert_eq!(o.ask(Output::Save, t2), Step::Wait);
    assert_eq!(held(&o).unwrap().0, Output::Save);
    assert!(o.prompt().unwrap().keys.contains("Ctrl+S saves anyway"));
    assert_eq!(
        o.ask(Output::Save, t2 + Duration::from_millis(100)),
        Step::Wait
    );
    assert_eq!(o.ask(Output::Save, later(t2)), Step::Go(Output::Save));
}

#[test]
fn losing_focus_withdraws_a_waiting_prompt() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    assert_eq!(o.on_focus_lost(), Outcome::Redraw);
    assert_eq!(o.hold.stage, Stage::Idle);
    assert!(o.hold.outlines.is_empty());
    // Back in focus, a press brings the warning back (no new scan), and
    // that press doesn't release it.
    let t2 = later(t);
    assert_eq!(o.ask(Output::Copy, t2), Step::Wait);
    assert!(held(&o).is_some());
    assert_eq!(o.ask(Output::Copy, later(t2)), Step::Go(Output::Copy));
}

#[test]
fn losing_focus_while_checking_cancels_the_waiting_action() {
    let mut o = overlay();
    let t = Instant::now();
    let Step::Scan(job) = o.ask(Output::Copy, t) else {
        panic!()
    };
    o.on_focus_lost();
    assert_eq!(o.hold.stage, Stage::Idle);
    assert_eq!(o.scanned(job.id, Ok(vec![]), t), Step::Wait);
}

#[test]
fn escape_withdraws_the_prompt_and_then_closes_the_overlay() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    let esc = KeyInput::named(Named::Escape);
    assert_eq!(o.on_key(&esc, &keymap()), Outcome::Redraw);
    assert!(o.prompt().is_none());
    assert!(o.selection.is_some());
    assert_eq!(o.on_key(&esc, &keymap()), Outcome::Close);
}

#[test]
fn an_edit_withdraws_the_go_ahead() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    o.on_focus_lost();
    let t2 = later(t);
    o.ask(Output::Copy, t2);
    assert_eq!(o.ask(Output::Copy, later(t2)), Step::Go(Output::Copy));
    // Pin is held back now that the capture changed: it is read again.
    o.annotations.push(rect(150.0, 150.0, 20.0, 20.0));
    let step = o.ask(Output::Pin, later(t2));
    assert!(matches!(step, Step::Scan(_)), "{step:?}");
}

#[test]
fn an_edit_while_the_prompt_is_up_reads_the_capture_again() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card(), email()]), t);
    // Nothing changed: nothing to read again.
    assert!(o.follow_edits().is_none());
    // The user covers the card number with their own Redact box.
    let area = o.hold.outlines[0].area;
    o.annotations.push(Annotation::Redact {
        top_left: Point::new(area.x - 1.0, area.y - 1.0),
        size: Size::new(area.width + 2.0, area.height + 2.0),
        color: Color::new(0.0, 0.0, 0.0, 1.0),
    });
    let job = o.follow_edits().expect("read again");
    // Only the email address is still outlined while it reads.
    assert_eq!(o.hold.outlines.len(), 1);
    assert_eq!(o.hold.outlines[0].kind, Kind::Email);
    assert!(matches!(
        o.hold.stage,
        Stage::Checking {
            output: Output::Copy,
            pressed: false
        }
    ));
    // The email address is still there: the prompt is back, shown anew.
    let t2 = t + Duration::from_millis(900);
    assert_eq!(o.scanned(job.id, Ok(vec![email()]), t2), Step::Wait);
    assert_eq!(o.prompt().unwrap().lines, ["Found 1 email address."]);
    assert_eq!(
        o.ask(Output::Copy, t2 + Duration::from_millis(100)),
        Step::Wait,
        "the new warning needs a moment too"
    );
}

#[test]
fn a_check_after_an_edit_that_finds_nothing_says_so_and_sends_nothing() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    o.annotations.push(rect(150.0, 150.0, 20.0, 20.0));
    let job = o.follow_edits().unwrap();
    assert_eq!(o.scanned(job.id, Ok(vec![]), t), Step::Wait);
    assert_eq!(o.hold.stage, Stage::Idle);
    assert_eq!(
        o.toast_message.as_deref(),
        Some("Nothing found now. Ctrl+C copies")
    );
    // Known clean: the press goes at once.
    assert_eq!(o.ask(Output::Copy, t), Step::Go(Output::Copy));
}

#[test]
fn nothing_is_read_while_a_drag_is_under_way() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    // Dragging a new rectangle out (clear of the prompt): in progress,
    // nothing read yet.
    assert!(o.prompt_hit(Point::new(150.0, 150.0)).is_none());
    o.active_tool = ToolKind::Rectangle;
    o.on_cursor_moved(Point::new(150.0, 150.0));
    o.on_mouse_down();
    o.on_cursor_moved(Point::new(210.0, 190.0));
    assert!(o.follow_edits().is_none());
    o.on_mouse_up();
    assert!(o.follow_edits().is_some(), "read once the drag is done");
}

#[test]
fn a_result_for_an_older_capture_is_dropped() {
    let mut o = overlay();
    let t = Instant::now();
    let Step::Scan(old) = o.ask(Output::Copy, t) else {
        panic!()
    };
    // The capture changes while it is read: the old result can't let
    // the new capture go.
    o.annotations.push(rect(150.0, 150.0, 20.0, 20.0));
    let new = o.follow_edits().expect("the new capture is read");
    assert_eq!(o.scanned(old.id, Ok(vec![]), t), Step::Wait);
    assert!(o.hold.is_up());
    assert_eq!(o.scanned(new.id, Ok(vec![card()]), t), Step::Wait);
    assert!(held(&o).is_some());
}

// ───────────── redact all ─────────────

#[test]
fn the_redact_key_covers_everything_found_as_one_undo_step() {
    let mut o = overlay();
    let km = keymap();
    // X went down before the prompt and is still held.
    o.on_key(&KeyInput::typed("x"), &km);
    o.active_tool = ToolKind::Arrow;
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card(), email()]), t);
    let areas: Vec<Bounds> = o.hold.outlines.iter().map(|f| f.area).collect();
    // A repeat of the key does nothing.
    assert_eq!(
        o.on_key(&KeyInput::typed("x").repeated(), &km),
        Outcome::Nothing
    );
    o.on_key_up(&KeyInput::typed("x"));
    assert_eq!(o.on_key(&KeyInput::typed("x"), &km), Outcome::Redraw);
    assert_eq!(o.active_tool, ToolKind::Arrow, "the key didn't pick a tool");
    assert_eq!(o.annotations.len(), 2);
    for (a, area) in o.annotations.iter().zip(&areas) {
        let Annotation::Redact { top_left, size, .. } = a else {
            panic!("{a:?}")
        };
        assert_eq!(
            (top_left.x, top_left.y, size.width, size.height),
            (area.x, area.y, area.width, area.height)
        );
    }
    // What leaves is black there now.
    let (pixels, w, _) = o.flattened_selection().unwrap();
    let a = areas[0];
    let (cx, cy) = (
        (a.x + a.width / 2.0) as u32 - 100,
        (a.y + a.height / 2.0) as u32 - 100,
    );
    let i = ((cy * w + cx) * 4) as usize;
    assert_eq!(&pixels[i..i + 4], &[0, 0, 0, 255]);
    // It is read again; with nothing left, the action doesn't go by itself.
    let job = o.follow_edits().expect("read again");
    assert_eq!(o.scanned(job.id, Ok(vec![]), t), Step::Wait);
    assert_eq!(o.hold.stage, Stage::Idle);
    // One undo takes both boxes away, one redo puts both back.
    assert_eq!(
        o.on_key(&KeyInput::typed("z").with(Mods::CTRL), &km),
        Outcome::Redraw
    );
    assert!(o.annotations.is_empty());
    assert_eq!(
        o.on_key(&KeyInput::typed("z").with(Mods::CTRL | Mods::SHIFT), &km),
        Outcome::Redraw
    );
    assert_eq!(o.annotations.len(), 2);
}

#[test]
fn the_redact_key_follows_its_binding_and_picks_the_tool_otherwise() {
    let mut config = Config::default();
    config.shortcuts.redact = "k".to_string();
    let km = KeyMap::from_report(&config.key_report());
    let mut o = overlay_with(&config);
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    assert!(o.prompt().unwrap().keys.starts_with("K redacts them all"));
    assert_eq!(o.on_key(&KeyInput::typed("k"), &km), Outcome::Redraw);
    assert_eq!(o.annotations.len(), 1);
    // With no prompt up, the key picks the Redact tool as it always has.
    o.withdraw();
    assert_eq!(o.on_key(&KeyInput::typed("k"), &km), Outcome::Redraw);
    assert_eq!(o.active_tool, ToolKind::Redact);
}

// ───────────── Upload's own confirmation ─────────────

#[test]
fn upload_asks_for_its_own_press_after_the_go_ahead() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Upload, Ok(vec![card()]), t);
    assert!(held(&o).is_some());
    // The go-ahead: Upload's own confirmation comes next.
    let t2 = later(t);
    assert_eq!(o.ask(Output::Upload, t2), Step::Wait);
    assert!(o.upload_confirmed);
    assert_eq!(o.toast_message.as_deref(), Some(hold::UPLOAD_CONFIRM));
    assert!(held(&o).is_none(), "the warning doesn't come back");
    // Too soon after the confirmation showed.
    assert_eq!(
        o.ask(Output::Upload, t2 + Duration::from_millis(100)),
        Step::Wait
    );
    assert_eq!(o.ask(Output::Upload, later(t2)), Step::Go(Output::Upload));
    assert!(!o.upload_confirmed);
}

#[test]
fn a_clean_upload_still_asks_for_its_confirmation() {
    let mut o = overlay();
    let t = Instant::now();
    assert_eq!(
        ask_and_scan(&mut o, Output::Upload, Ok(vec![]), t),
        Step::Wait
    );
    assert!(o.upload_confirmed);
    assert_eq!(o.ask(Output::Upload, later(t)), Step::Go(Output::Upload));
}

#[test]
fn an_edit_withdraws_the_go_ahead_and_uploads_confirmation() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Upload, Ok(vec![card()]), t);
    let t2 = later(t);
    o.ask(Output::Upload, t2);
    assert!(o.upload_confirmed);
    // An edit: both are gone, and the confirmation's message with them.
    o.annotations.push(rect(150.0, 150.0, 20.0, 20.0));
    assert!(o.follow_edits().is_none(), "no prompt was up");
    assert!(!o.upload_confirmed);
    assert_eq!(o.toast_message, None);
    // Upload starts over: read, warn.
    let t3 = later(t2);
    ask_and_scan(&mut o, Output::Upload, Ok(vec![card()]), t3);
    assert_eq!(held(&o).unwrap().0, Output::Upload);
}

#[test]
fn another_button_or_escape_withdraws_uploads_confirmation() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Upload, Ok(vec![]), t);
    assert!(o.upload_confirmed);
    assert_eq!(
        o.on_key(&KeyInput::named(Named::Escape), &keymap()),
        Outcome::Redraw
    );
    assert!(!o.upload_confirmed);
    // Asked again: confirmation again, then Copy withdraws it.
    o.ask(Output::Upload, t);
    assert!(o.upload_confirmed);
    assert_eq!(o.ask(Output::Copy, t), Step::Go(Output::Copy));
    assert!(!o.upload_confirmed);
}

// ───────────── no engine, or a failed read ─────────────

#[test]
fn with_no_ocr_engine_it_says_so_once() {
    let why = "Windows has no text recognition for your languages.";
    let mut o = overlay();
    assert!(!o.hold.notice_given);
    let t = Instant::now();
    let step = ask_and_scan(
        &mut o,
        Output::Copy,
        Err(OcrError::NoEngine(why.to_string())),
        t,
    );
    assert_eq!(step, Step::Wait);
    assert_eq!(held(&o).unwrap().1, [Reason::NoEngine(why.to_string())]);
    assert!(o.hold.notice_given);
    let prompt = o.prompt().unwrap();
    assert_eq!(prompt.title, "Captures can't be checked for secrets");
    assert_eq!(prompt.lines[0], why);
    assert!(prompt.keys.starts_with("Ctrl+C copies, Esc"));
    assert_eq!(
        prompt.buttons,
        [(PromptButton::GoAhead, "Copy".to_string())]
    );
    assert_eq!(o.ask(Output::Copy, later(t)), Step::Go(Output::Copy));

    // The next overlay, told already: no scan possible, no prompt.
    let mut next = overlay();
    next.hold.notice_given = true;
    assert_eq!(
        ask_and_scan(
            &mut next,
            Output::Save,
            Err(OcrError::NoEngine(why.to_string())),
            t
        ),
        Step::Go(Output::Save)
    );
    // An engine again: if it goes, it is said again.
    let mut back = overlay();
    back.hold.notice_given = true;
    ask_and_scan(&mut back, Output::Copy, Ok(vec![]), t);
    assert!(!back.hold.notice_given);
}

#[test]
fn a_failed_read_holds_the_capture_and_says_why() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(
        &mut o,
        Output::Pin,
        Err(OcrError::Failed("Tesseract was stopped".to_string())),
        t,
    );
    let prompt = o.prompt().unwrap();
    assert_eq!(prompt.title, "Couldn't check this capture for secrets");
    assert_eq!(prompt.lines, ["Tesseract was stopped"]);
    assert!(prompt.keys.contains("pins anyway"), "{}", prompt.keys);
    assert_eq!(o.ask(Output::Pin, later(t)), Step::Go(Output::Pin));
}

#[test]
fn the_notice_is_kept_between_runs() {
    let dir = std::env::temp_dir().join(format!("sm-notice-{}", std::process::id()));
    let path = dir.join("screen-mark").join("secret-check-notice.txt");
    assert!(!hold::load_notice_from(&path));
    hold::save_notice_to(&path, true).unwrap();
    assert!(hold::load_notice_from(&path));
    hold::save_notice_to(&path, false).unwrap();
    assert!(!hold::load_notice_from(&path));
    // Forgetting it twice is fine.
    hold::save_notice_to(&path, false).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

// ───────────── the real scanner over made-up words ─────────────

/// A line of words, 10 px a character, at `y` in the selection.
fn line(y: f32, text: &str) -> Line {
    let mut x = 20.0;
    Line::from_words(
        text.split(' ')
            .map(|w| {
                let width = w.len() as f32 * 10.0;
                let word = Word::new(w, Bounds::new(x, y, width, 16.0));
                x += width + 10.0;
                word
            })
            .collect(),
    )
}

#[test]
fn what_the_scanner_finds_in_made_up_words_is_held_with_kinds_and_counts() {
    let page = Page {
        lines: vec![
            line(20.0, "Card 4012 8888 8888 1881 exp 12/29"),
            line(60.0, "Mail jane.doe@example.com or john@example.org"),
        ],
    };
    let mut o = overlay();
    let t = Instant::now();
    let Step::Scan(job) = o.ask(Output::Send, t) else {
        panic!()
    };
    let found = scan_with(
        |_, _, _| Ok(page.clone()),
        &job.pixels,
        job.width,
        job.height,
    );
    o.scanned(job.id, found, t);
    assert_eq!(held(&o).unwrap().0, Output::Send);
    assert_eq!(
        o.prompt().unwrap().lines,
        ["Found 1 card number and 2 email addresses."]
    );
    // The card number's four words are one box, from the first to the last.
    let card = o.hold.outlines[0].area;
    assert!(
        card.x < 100.0 + 70.0 && card.right() > 100.0 + 230.0,
        "{card:?}"
    );
    let status = o.prompt_status().unwrap();
    for secret in ["4012", "8888", "1881", "jane.doe", "example"] {
        assert!(!status.contains(secret), "{secret} in {status}");
        assert!(!format!("{:?}", o.hold).contains(secret));
    }
}

#[test]
fn found_phrase_names_kinds_and_counts() {
    let flag = |kind| Flag {
        kind,
        area: Bounds::new(0.0, 0.0, 1.0, 1.0),
    };
    assert_eq!(found_phrase(&[flag(Kind::Token)]), "1 API key or token");
    assert_eq!(
        found_phrase(&[
            flag(Kind::Email),
            flag(Kind::PrivateKey),
            flag(Kind::Password),
            flag(Kind::Password)
        ]),
        "1 private key, 2 passwords or secrets and 1 email address"
    );
}

// ───────────── nothing under a Redact box reaches the scanner ─────────────

/// A pattern no plain capture or black box holds: what the tests plant.
fn secret_at(pixels: &mut [u8], w: u32, (x0, y0, x1, y1): (u32, u32, u32, u32)) {
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * w + x) * 4) as usize;
            pixels[i] = 0x5e;
            pixels[i + 1] = 0xc4;
            pixels[i + 2] = (x * 7 + y * 13) as u8;
            pixels[i + 3] = 255;
        }
    }
}

fn holds_secret(pixels: &[u8]) -> bool {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] == 0x5e && px[1] == 0xc4)
}

#[test]
fn the_scanner_never_reads_what_a_redact_box_covers() {
    let mut shot = capture();
    secret_at(&mut shot.pixels, W, (200, 200, 300, 230));
    let mut o = OverlayState::new(shot, &Config::default());
    o.selection = Some(Selection {
        x: SEL.0,
        y: SEL.1,
        width: SEL.2,
        height: SEL.3,
    });
    // Without a box the scanner would see it.
    let Step::Scan(open) = o.ask(Output::Copy, Instant::now()) else {
        panic!()
    };
    assert!(holds_secret(&open.pixels));
    o.withdraw();
    o.annotations.push(Annotation::Redact {
        top_left: Point::new(195.0, 195.0),
        size: Size::new(110.0, 40.0),
        color: Color::new(0.0, 0.0, 0.0, 1.0),
    });
    let Step::Scan(job) = o.ask(Output::Copy, Instant::now()) else {
        panic!()
    };
    assert!(
        !holds_secret(&job.pixels),
        "the scanner was given redacted text"
    );
}

#[test]
fn redact_all_leaves_nothing_flagged_in_any_output() {
    let mut shot = capture();
    secret_at(&mut shot.pixels, W, (140, 150, 300, 170));
    let mut o = OverlayState::new(shot, &Config::default());
    o.selection = Some(Selection {
        x: SEL.0,
        y: SEL.1,
        width: SEL.2,
        height: SEL.3,
    });
    let t = Instant::now();
    // The scanner finds the planted text where it is in the crop.
    let hit = Hit {
        kind: Kind::Token,
        bounds: Bounds::new(40.0, 50.0, 160.0, 20.0),
    };
    ask_and_scan(&mut o, Output::Copy, Ok(vec![hit]), t);
    assert_eq!(o.press_prompt(PromptButton::RedactAll), Outcome::Redraw);
    let (flat, _, _) = o.flattened_selection().unwrap();
    assert!(!holds_secret(&flat), "the copy holds the secret");
    let (redacted, _, _) = o.redacted_selection().unwrap();
    assert!(!holds_secret(&redacted), "OCR would read the secret");
    let kept = o.editable_selection().unwrap().scrubbed();
    assert!(!holds_secret(&kept.pixels), "History keeps the secret");
    let job = o.follow_edits().expect("read again");
    assert!(!holds_secret(&job.pixels), "the scanner reads the secret");
}

// ───────────── the prompt on screen, by mouse and screen reader ─────────────

#[test]
fn the_prompt_sits_beside_the_toolbar_and_its_buttons_work() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    let layout = o.prompt_layout().unwrap();
    let (x, y, w, h) = layout.rect;
    assert!(x >= 0.0 && y >= 0.0 && x + w <= W as f32 && y + h <= H as f32);
    let bar = o.toolbar().unwrap();
    assert!(
        y >= bar.y + bar.height || y + h <= bar.y,
        "clear of the toolbar: {:?} {bar:?}",
        layout.rect
    );
    // A click on the card but not a button does nothing, and keeps the
    // selection.
    o.on_cursor_moved(Point::new(x + w - 4.0, y + 4.0));
    assert_eq!(o.on_mouse_down(), Outcome::Nothing);
    o.on_mouse_up();
    assert!(o.selection.is_some());
    // "Copy anyway" asks for Copy; the overlay's rules decide.
    let (_, _, (bx, by, bw, bh)) = layout.buttons[1].clone();
    o.on_cursor_moved(Point::new(bx + bw / 2.0, by + bh / 2.0));
    assert_eq!(o.on_mouse_down(), Outcome::Copy);
    o.on_mouse_up();
    // "Redact all" covers the card number.
    let (_, _, (bx, by, bw, bh)) = layout.buttons[0].clone();
    o.on_cursor_moved(Point::new(bx + bw / 2.0, by + bh / 2.0));
    assert_eq!(o.on_mouse_down(), Outcome::Redraw);
    assert_eq!(o.annotations.len(), 1);
}

#[test]
fn a_screen_reader_hears_the_warning_kinds_counts_and_keys() {
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card(), card(), email()]), t);
    let snapshot = o.snapshot();
    let status = snapshot.status.unwrap();
    assert!(
        status.starts_with(
            "This may show a secret. Found 2 card numbers and 1 email address. \
             X redacts them all, Ctrl+C copies anyway, Escape goes back."
        ),
        "{status}"
    );
    let labels: Vec<&str> = snapshot.controls.iter().map(|c| c.label.as_str()).collect();
    let redact = labels
        .iter()
        .position(|l| *l == "Redact all")
        .expect("{labels:?}");
    let anyway = labels
        .iter()
        .position(|l| *l == "Copy anyway")
        .expect("{labels:?}");
    assert!(snapshot.controls[redact].rect.is_some());
    // Pressing them does what clicking does.
    assert_eq!(o.request(Request::Press(anyway)), Outcome::Copy);
    assert_eq!(o.request(Request::Press(redact)), Outcome::Redraw);
    assert_eq!(o.annotations.len(), 3);
}

#[test]
fn copy_as_soon_as_a_region_is_drawn_is_its_own_outcome() {
    let mut config = Config::default();
    config.general.finish_on_release = true;
    let mut o = OverlayState::new(capture(), &config);
    o.on_cursor_moved(Point::new(100.0, 100.0));
    o.on_mouse_down();
    o.on_cursor_moved(Point::new(300.0, 200.0));
    assert_eq!(o.on_mouse_up(), Outcome::CopyOnRelease);
    // It is not one of the checked outputs; Ctrl+C is.
    assert_eq!(Output::of(Outcome::CopyOnRelease), None);
    assert_eq!(Output::of(Outcome::Copy), Some(Output::Copy));
    assert!(!o.hold.is_up());
}

#[test]
fn the_check_is_on_by_default_and_follows_the_config() {
    assert!(Config::default().general.check_for_secrets);
    assert!(overlay().hold.enabled);
    let old: Config = toml::from_str("[general]\ntheme = \"dark\"\n").unwrap();
    assert!(old.general.check_for_secrets);
    let off: Config = toml::from_str("[general]\ncheck_for_secrets = false\n").unwrap();
    assert!(!off.general.check_for_secrets);
    let written = toml::to_string(&off).unwrap();
    assert!(written.contains("check_for_secrets = false"), "{written}");
}

#[test]
fn picking_a_window_with_copy_on_release_is_not_checked_either() {
    let mut config = Config::default();
    config.general.finish_on_release = true;
    let mut o = OverlayState::new(capture(), &config);
    o.window_pick = Some(vec![(50, 50, 300, 200).into()]);
    o.on_cursor_moved(Point::new(60.0, 60.0));
    assert_eq!(o.on_mouse_down(), Outcome::CopyOnRelease);
}

// ───────────── drawn where the text is ─────────────

/// Rendering reads the theme, which one test switches.
static THEME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Whether the overlay's pixel at (x, y) is the outline's crimson.
fn crimson(pixmap: &tiny_skia::Pixmap, x: f32, y: f32) -> bool {
    let px = pixmap.pixel(x.round() as u32, y.round() as u32).unwrap();
    px.red() > 200 && px.green() < 140 && px.blue() < 150
}

#[test]
fn the_outline_is_drawn_around_what_was_found() {
    let _theme = THEME.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card()]), t);
    let a = o.hold.outlines[0].area;
    let mut pixmap = tiny_skia::Pixmap::new(W, H).unwrap();
    screen_mark::renderer::render_overlay(&mut o, &mut pixmap);
    // Its left edge, two pixels outside the area, halfway down.
    assert!(crimson(&pixmap, a.x - 2.0, a.y + a.height / 2.0));
    assert!(!crimson(&pixmap, a.x - 8.0, a.y + a.height / 2.0));
    // And the card is drawn where its layout says.
    let (x, y, w, _) = o.prompt_layout().unwrap().rect;
    let inside = pixmap
        .pixel((x + w / 2.0) as u32, (y + 3.0) as u32)
        .unwrap();
    let bg = screen_mark::theme::bg_1();
    assert!(
        (inside.red() as i32 - bg.0 as i32).abs() < 24,
        "the card's background: {inside:?}"
    );
}

#[test]
fn marking_up_a_large_image_the_outline_follows_the_zoom() {
    let _theme = THEME.lock().unwrap_or_else(|e| e.into_inner());
    // A 3000 x 2000 image in a 1000 x 700 window: shown at about a third.
    let (iw, ih) = (3000u32, 2000u32);
    let image = screen_mark::history::Editable {
        pixels: vec![230; (iw * ih * 4) as usize],
        width: iw,
        height: ih,
        anchors: None,
        annotations: Vec::new(),
    };
    let mut o = screen_mark::editor::open(image, 1000, 700, (20, 20, 24), &Config::default());
    assert!(o.view.zoom < 0.5, "{:?}", o.view);
    let t = Instant::now();
    let Step::Scan(job) = o.ask(Output::Save, t) else {
        panic!()
    };
    // The whole image is scanned, at its own size.
    assert_eq!((job.width, job.height), (iw, ih));
    let hit = Hit {
        kind: Kind::Token,
        bounds: Bounds::new(1800.0, 1200.0, 600.0, 60.0),
    };
    o.scanned(job.id, Ok(vec![hit]), t);
    let sel = o.selection.unwrap();
    let a = o.hold.outlines[0].area;
    let expected = hit.redact_area(iw, ih).moved(sel.x, sel.y);
    assert_eq!(a, expected, "in the image's pixels");
    let mut pixmap = tiny_skia::Pixmap::new(1000, 700).unwrap();
    screen_mark::renderer::render_overlay(&mut o, &mut pixmap);
    let (x, y, _, h) = o.view.rect_to_window((a.x, a.y, a.width, a.height));
    assert!(
        crimson(&pixmap, x - 2.0, y + h / 2.0),
        "drawn through the view"
    );
    // Redact all puts the box over the text in the image, not the window.
    assert_eq!(o.press_prompt(PromptButton::RedactAll), Outcome::Redraw);
    let Annotation::Redact { top_left, size, .. } = o.annotations[0] else {
        panic!()
    };
    assert_eq!((top_left.x, top_left.y, size.width), (a.x, a.y, a.width));
}

#[test]
fn the_prompt_reads_in_both_themes() {
    use screen_mark::theme::{set_mode, ThemeMode};
    let _theme = THEME.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = overlay();
    let t = Instant::now();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![card(), email()]), t);
    let mut no_engine = overlay();
    ask_and_scan(
        &mut no_engine,
        Output::Save,
        Err(OcrError::NoEngine(
            screen_mark::ocr::tesseract::NOT_INSTALLED.to_string(),
        )),
        t,
    );
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    for (mode, name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        set_mode(mode);
        for (state, what) in [(&mut o, "found"), (&mut no_engine, "no-engine")] {
            let mut pixmap = tiny_skia::Pixmap::new(W, H).unwrap();
            screen_mark::renderer::render_overlay(state, &mut pixmap);
            let _ = pixmap.save_png(dir.join(format!("overlay-secrets-{what}-{name}.png")));
            // The title is drawn: the card isn't one flat colour.
            let (x, y, w, h) = state.prompt_layout().unwrap().rect;
            let mut colours = std::collections::HashSet::new();
            for py in y as u32..(y + h) as u32 {
                for px in x as u32..(x + w) as u32 {
                    let c = pixmap.pixel(px, py).unwrap();
                    colours.insert((c.red(), c.green(), c.blue()));
                }
            }
            assert!(colours.len() > 20, "{what} {name}: {}", colours.len());
        }
    }
    set_mode(ThemeMode::Dark);
}

#[test]
fn the_prompt_keeps_clear_of_what_it_outlines_when_it_can() {
    // No room above or below the selection and toolbar, so the card
    // goes over the image; it picks a place off the outlined token.
    let low = Hit {
        kind: Kind::Token,
        bounds: Bounds::new(40.0, 250.0, 200.0, 20.0),
    };
    let mut o = overlay();
    ask_and_scan(&mut o, Output::Copy, Ok(vec![low]), Instant::now());
    let (x, y, w, h) = o.prompt_layout().unwrap().rect;
    let a = o.hold.outlines[0].area;
    let (ax, ay, aw, ah) = o.view.rect_to_window((a.x, a.y, a.width, a.height));
    let apart = x + w <= ax || ax + aw <= x || y + h <= ay || ay + ah <= y;
    assert!(
        apart,
        "card {:?} covers {:?}",
        (x, y, w, h),
        (ax, ay, aw, ah)
    );
    let bar = o.toolbar().unwrap();
    assert!(
        y >= bar.y + bar.height || y + h <= bar.y,
        "clear of the toolbar"
    );
    assert!(y >= 0.0 && y + h <= H as f32);
}
