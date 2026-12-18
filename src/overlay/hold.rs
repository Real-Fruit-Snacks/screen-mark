//! Holding a capture back before it leaves: the check for secrets.
//!
//! Before Copy, Save, Pin, Upload or Send, the overlay reads the capture as
//! it will leave (cropped, every mark drawn, Redact boxes blacked out) with
//! the secret scanner (`scan`), on a worker thread. While it reads, the
//! overlay says so and stays usable; Escape cancels the waiting action. If
//! nothing is found, the action goes ahead. If something is, the overlay
//! stays open with the action waiting, outlines what was found, and offers
//! the Redact tool's key to cover all of it with Redact boxes (one undo
//! step). Pressing the action again goes ahead without redacting.
//!
//! One prompt holds a list of reasons and one press releases all of them.
//! A capture taken again by Retake with marks (`RetakeCheck`) is one more:
//! its Redact and Pixelate boxes are outlined and every output is held,
//! Copy text (OCR) and "Copy as soon as a region is drawn" included, until
//! that press.
//!
//! What counts as pressing again:
//! - a new press after the prompt shows, for the same capture and action
//!   (a different action takes the prompt over);
//! - not key auto-repeat, and not a synthetic press (the overlay drops
//!   both for every output, see `input`);
//! - not a press within `SETTLE` of the prompt showing, which is the
//!   second click of a double-click.
//!
//! The go-ahead lasts until the capture changes. Upload's own confirmation
//! (it is public) comes after this prompt, under the same press rules, and
//! the go-ahead doesn't bring the warning back. An edit withdraws both,
//! and scans again if the prompt was up. Losing focus or Escape withdraws
//! a waiting prompt.
//!
//! The work happens here, on `OverlayState` and plain values, so tests drive
//! it with a made-up scan. `main.rs` runs the scan on a thread, hands the
//! result back with `scanned`, and carries out the action on `Step::Go`.
//!
//! Nothing a scan finds is logged or kept: a `Flag` holds a kind and a box,
//! and the prompt says how many of which kinds, never what they say.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::geometry::{Color, Point, Size};
use crate::keys::KeyId;
use crate::ocr::{Bounds, OcrError};
use crate::overlay::input::Outcome;
use crate::scan::{Hit, Kind};
use crate::state::OverlayState;
use crate::tools::{measure_text_width, record_undo, Annotation, ToolKind, UndoAction, TOOL_ORDER};

/// How long after a prompt shows a press of its action still belongs to the
/// press that brought it up: the second click of a double-click, or a
/// second press made before the prompt could be read.
pub const SETTLE: Duration = Duration::from_millis(700);

/// A capture narrower or shorter than this holds no text OCR could read,
/// and isn't scanned.
pub const LEAST_SIDE: u32 = 8;

/// What Upload says before it shares a capture publicly.
pub const UPLOAD_CONFIRM: &str = "Click Upload again to share to Imgur (public)";

/// The ways a capture leaves the overlay that are checked first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Copy,
    Save,
    Pin,
    Upload,
    Send,
    /// Copy text (OCR). It is only checked while a capture taken again by
    /// Retake with marks waits for a look; otherwise it goes ahead.
    Ocr,
}

impl Output {
    pub const ALL: [Output; 6] = [
        Output::Copy,
        Output::Save,
        Output::Pin,
        Output::Upload,
        Output::Send,
        Output::Ocr,
    ];

    /// The output an overlay outcome asks for. "Copy as soon as a region is
    /// drawn" (`Outcome::CopyOnRelease`) is not one: it isn't checked.
    pub fn of(outcome: Outcome) -> Option<Output> {
        Some(match outcome {
            Outcome::Copy => Output::Copy,
            Outcome::Save => Output::Save,
            Outcome::Pin => Output::Pin,
            Outcome::Upload => Output::Upload,
            Outcome::Send => Output::Send,
            Outcome::Ocr => Output::Ocr,
            _ => return None,
        })
    }

    /// What the overlay asks for to carry it out.
    pub fn outcome(self) -> Outcome {
        match self {
            Output::Copy => Outcome::Copy,
            Output::Save => Outcome::Save,
            Output::Pin => Outcome::Pin,
            Output::Upload => Outcome::Upload,
            Output::Send => Outcome::Send,
            Output::Ocr => Outcome::Ocr,
        }
    }

    fn key(self) -> KeyId {
        match self {
            Output::Copy => KeyId::Copy,
            Output::Save => KeyId::Save,
            Output::Pin => KeyId::Pin,
            Output::Upload => KeyId::Upload,
            Output::Send => KeyId::Send,
            Output::Ocr => KeyId::Ocr,
        }
    }

    /// The button's name: "Copy".
    pub fn name(self) -> &'static str {
        match self {
            Output::Copy => "Copy",
            Output::Save => "Save",
            Output::Pin => "Pin",
            Output::Upload => "Upload",
            Output::Send => "Send",
            Output::Ocr => "Copy text",
        }
    }

    /// "copies", as in "Ctrl+C copies anyway".
    fn does(self) -> &'static str {
        match self {
            Output::Copy => "copies",
            Output::Save => "saves",
            Output::Pin => "pins",
            Output::Upload => "uploads",
            Output::Send => "sends",
            Output::Ocr => "copies its text",
        }
    }

    /// "copying", as in "Checking for secrets before copying".
    fn doing(self) -> &'static str {
        match self {
            Output::Copy => "copying",
            Output::Save => "saving",
            Output::Pin => "pinning",
            Output::Upload => "uploading",
            Output::Send => "sending",
            Output::Ocr => "copying its text",
        }
    }
}

/// Something the scanner found: its kind, and the area a Redact box needs
/// to hide it (`Hit::redact_area`), in the image's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flag {
    pub kind: Kind,
    pub area: Bounds,
}

/// Why the capture is held back.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    /// What the scanner found.
    Secrets(Vec<Flag>),
    /// No OCR engine, so nothing is checked: said once, with what to
    /// install (see `OcrError::NoEngine`).
    NoEngine(String),
    /// The engine is there but couldn't read this capture.
    Unchecked(String),
    /// Retake with marks put the marks back on a new picture: `boxes`
    /// Redact and Pixelate boxes stayed where they were, and `unplaced`
    /// marks couldn't follow their element (see `retake::Unplaced`).
    Retake { boxes: usize, unplaced: Vec<String> },
}

/// A capture taken again by Retake with marks, held until a person has
/// looked at where its marks landed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RetakeCheck {
    /// The marks that stayed where they were relative to the region, as
    /// `retake::Unplaced::describe` says them.
    pub unplaced: Vec<String>,
    /// A press after the prompt showed let the capture go: it isn't held
    /// for this again, whatever is edited after.
    pub released: bool,
}

/// Where the check stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Idle,
    /// The scanner is reading the capture for `output`. With `pressed`, a
    /// press asked for it and the action goes ahead if nothing is found;
    /// without, an edit made while the prompt was up did, and a clean
    /// result only says so.
    Checking {
        output: Output,
        pressed: bool,
    },
    /// The prompt is up, holding `output` for `reasons`, since `shown_at`.
    Held {
        output: Output,
        reasons: Vec<Reason>,
        shown_at: Instant,
    },
}

/// What the caller does next.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Carry the action out now.
    Go(Output),
    /// Read these pixels with the scanner off the UI thread, and hand the
    /// result to `scanned`.
    Scan(ScanJob),
    /// Nothing to do yet: the overlay shows where things stand.
    Wait,
}

/// A capture for the scanner to read: what will leave, cropped and
/// flattened.
#[derive(PartialEq)]
pub struct ScanJob {
    pub id: u64,
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for ScanJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScanJob")
            .field("id", &self.id)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// What leaves: the selection, cut to the image, and the marks drawn on it.
#[derive(Debug, Clone, PartialEq)]
struct Shot {
    area: Option<(u32, u32, u32, u32)>,
    marks: Vec<Annotation>,
}

/// What a finished scan said about a capture.
#[derive(Debug, Clone, PartialEq)]
enum Found {
    Flags(Vec<Flag>),
    NoEngine(String),
    Failed(String),
}

/// The scan being read now.
#[derive(Debug, Clone)]
struct Running {
    id: u64,
    shot: Shot,
    /// Where the scanned crop's corner is in the image, and its size.
    origin: (u32, u32),
    size: (u32, u32),
}

/// The keys the prompt names, as bound when the overlay opened.
#[derive(Debug, Clone, Default)]
struct Labels {
    outputs: Vec<(Output, Option<String>)>,
    redact: Option<String>,
}

/// The check before a capture leaves, for one overlay.
#[derive(Debug, Clone)]
pub struct Hold {
    /// Scan before output (`check_for_secrets`).
    pub enabled: bool,
    pub stage: Stage,
    /// The boxes outlined on the capture: what the prompt showed, less any
    /// a Redact box has covered since.
    pub outlines: Vec<Flag>,
    /// The user was told once that there is no OCR engine to check with.
    /// The app keeps this between runs (`load_notice` / `save_notice`).
    pub notice_given: bool,
    /// The capture what follows was worked out for.
    seen: Option<Shot>,
    /// What the scanner made of `seen`, once it has.
    found: Option<Found>,
    /// The user went ahead with `seen` as it is.
    go_ahead: bool,
    running: Option<Running>,
    /// When Upload's own confirmation was shown.
    upload_asked: Option<Instant>,
    labels: Labels,
    /// Set when the capture was taken again by Retake with marks.
    pub retake: Option<RetakeCheck>,
}

impl Hold {
    pub fn new(config: &crate::config::Config) -> Self {
        let report = config.key_report();
        let redact = TOOL_ORDER
            .iter()
            .position(|k| *k == ToolKind::Redact)
            .and_then(|i| report.binding(KeyId::Tool(i)))
            .map(|b| b.to_string());
        Self {
            enabled: config.general.check_for_secrets,
            stage: Stage::Idle,
            outlines: Vec::new(),
            notice_given: false,
            seen: None,
            found: None,
            go_ahead: false,
            running: None,
            upload_asked: None,
            retake: None,
            labels: Labels {
                outputs: Output::ALL
                    .iter()
                    .map(|o| (*o, report.binding(o.key()).map(|b| b.to_string())))
                    .collect(),
                redact,
            },
        }
    }

    /// Whether the prompt (or "checking") is showing.
    pub fn is_up(&self) -> bool {
        self.stage != Stage::Idle
    }

    /// A capture taken again by Retake with marks is waiting for a look:
    /// every output, Copy text and "Copy as soon as a region is drawn"
    /// included, is held until a press after the prompt lets it go.
    pub fn retake_pending(&self) -> bool {
        self.retake.as_ref().is_some_and(|r| !r.released)
    }

    /// The flags the prompt is holding the capture for, if it is.
    pub fn flags(&self) -> Option<&[Flag]> {
        match &self.stage {
            Stage::Held { reasons, .. } => reasons.iter().find_map(|r| match r {
                Reason::Secrets(flags) => Some(flags.as_slice()),
                _ => None,
            }),
            _ => None,
        }
    }

    fn label(&self, output: Output) -> Option<&str> {
        self.labels
            .outputs
            .iter()
            .find(|(o, _)| *o == output)
            .and_then(|(_, l)| l.as_deref())
    }
}

/// A new scan's id, unique in this run, so a result that comes back after
/// its overlay closed, or after a newer scan started, is told apart.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl OverlayState {
    /// What leaves now.
    fn shot_area(&self) -> Option<(u32, u32, u32, u32)> {
        let r = self
            .selection?
            .clamped(self.screenshot.width, self.screenshot.height);
        (r.w > 0 && r.h > 0).then_some((r.x, r.y, r.w, r.h))
    }

    fn same_shot(&self) -> bool {
        self.hold
            .seen
            .as_ref()
            .is_some_and(|s| s.area == self.shot_area() && s.marks == self.annotations)
    }

    /// No drag, drawing or typing under way: what leaves has settled, and
    /// is worth reading.
    fn settled(&self) -> bool {
        !self.is_selecting
            && self.drag_zone.is_none()
            && !self.text_input_active
            && self.select_drag_start.is_none()
            && self.resize_handle.is_none()
            && !self
                .tool(self.active_tool)
                .is_some_and(|tool| tool.is_drawing())
    }

    /// The user asked for `output` (a key, a toolbar button, the prompt's
    /// own button or a screen reader), at `now`. Key repeats and synthetic
    /// presses never get here.
    pub fn ask(&mut self, output: Output, now: Instant) -> Step {
        if output == Output::Ocr && !self.hold.retake_pending() {
            // Copy text isn't checked for secrets: it copies what the
            // person can read on the screen.
            return Step::Go(Output::Ocr);
        }
        self.note_edits();
        if self.shot_area().is_none() {
            return Step::Wait;
        }
        match self.hold.stage.clone() {
            // Still reading: this press is for the capture as it is now,
            // and what it asks for goes ahead if nothing is found.
            Stage::Checking { .. } => return self.check(output, now),
            Stage::Held {
                output: held,
                reasons,
                shown_at,
            } => {
                if held != output {
                    // The same prompt, now for this action: the release is
                    // a press of it, after the prompt is read again.
                    self.hold.stage = Stage::Held {
                        output,
                        reasons,
                        shown_at: now,
                    };
                    return Step::Wait;
                }
                if now.saturating_duration_since(shown_at) < SETTLE {
                    return Step::Wait;
                }
                tracing::info!(
                    "Going ahead with {} although the check held it",
                    output.name()
                );
                self.hold.go_ahead = true;
                self.hold.stage = Stage::Idle;
                self.hold.outlines.clear();
                if let Some(retake) = self.hold.retake.as_mut() {
                    retake.released = true;
                }
                return self.through_upload(output, now);
            }
            Stage::Idle => {}
        }
        if output != Output::Upload && self.upload_confirmed {
            // Another action withdraws Upload's confirmation.
            self.withdraw_upload();
        }
        if self.hold.go_ahead {
            return self.through_upload(output, now);
        }
        self.check(output, now)
    }

    /// Hold `output` for what is known about this capture, or start
    /// reading it.
    fn check(&mut self, output: Output, now: Instant) -> Step {
        if self.hold.enabled && self.hold.found.is_none() {
            let reading = self
                .hold
                .running
                .as_ref()
                .is_some_and(|r| Some(&r.shot) == self.hold.seen.as_ref());
            if reading {
                self.hold.stage = Stage::Checking {
                    output,
                    pressed: true,
                };
                return Step::Wait;
            }
            if let Some(job) = self.start_scan() {
                self.hold.stage = Stage::Checking {
                    output,
                    pressed: true,
                };
                return Step::Scan(job);
            }
        }
        self.decide(output, true, now)
    }

    /// With what is known about the capture: hold `output`, or let it go
    /// (when a press asked for it), or say nothing was found.
    fn decide(&mut self, output: Output, pressed: bool, now: Instant) -> Step {
        let reasons = self.reasons();
        if reasons.is_empty() {
            self.hold.stage = Stage::Idle;
            self.hold.outlines.clear();
            if pressed {
                return self.through_upload(output, now);
            }
            if !matches!(self.hold.found, Some(Found::Flags(_))) {
                // Not read (no engine): there is nothing to report.
                return Step::Wait;
            }
            let key = self
                .hold
                .label(output)
                .map(|k| format!("{k} {}", output.does()))
                .unwrap_or_else(|| format!("{} goes ahead", output.name()));
            self.show_toast(format!("Nothing found now. {key}"), 4000);
            return Step::Wait;
        }
        if reasons.iter().any(|r| matches!(r, Reason::NoEngine(_))) {
            self.hold.notice_given = true;
        }
        self.hold.outlines = reasons
            .iter()
            .flat_map(|r| match r {
                Reason::Secrets(flags) => flags.clone(),
                _ => Vec::new(),
            })
            .collect();
        tracing::info!("Holding {} for the check", output.name());
        self.hold.stage = Stage::Held {
            output,
            reasons,
            shown_at: now,
        };
        Step::Wait
    }

    /// Why the capture as it is now should be held, from what the scanner
    /// made of it.
    fn reasons(&self) -> Vec<Reason> {
        let mut reasons = Vec::new();
        match &self.hold.found {
            Some(Found::Flags(flags)) if !flags.is_empty() => {
                reasons.push(Reason::Secrets(flags.clone()))
            }
            Some(Found::NoEngine(why)) if !self.hold.notice_given => {
                reasons.push(Reason::NoEngine(why.clone()))
            }
            Some(Found::Failed(why)) => reasons.push(Reason::Unchecked(why.clone())),
            _ => {}
        }
        if let Some(retake) = self.hold.retake.as_ref().filter(|r| !r.released) {
            reasons.push(Reason::Retake {
                boxes: self.retake_outlines().len(),
                unplaced: retake.unplaced.clone(),
            });
        }
        reasons
    }

    /// Upload asks for a second press before a public upload, under the
    /// same rules as the prompt's.
    fn through_upload(&mut self, output: Output, now: Instant) -> Step {
        if output != Output::Upload {
            return Step::Go(output);
        }
        if !self.upload_confirmed {
            self.upload_confirmed = true;
            self.hold.upload_asked = Some(now);
            self.show_toast(UPLOAD_CONFIRM.into(), 4000);
            return Step::Wait;
        }
        let asked = self.hold.upload_asked.unwrap_or(now);
        if now.saturating_duration_since(asked) < SETTLE {
            return Step::Wait;
        }
        self.withdraw_upload();
        Step::Go(Output::Upload)
    }

    fn withdraw_upload(&mut self) {
        self.upload_confirmed = false;
        self.hold.upload_asked = None;
        if self.toast_message.as_deref() == Some(UPLOAD_CONFIRM) {
            self.toast_message = None;
            self.toast_until = None;
        }
    }

    /// Start reading what leaves now. `None` when there is nothing to read,
    /// or it is too small to hold text (then it counts as clean).
    fn start_scan(&mut self) -> Option<ScanJob> {
        let (x, y, w, h) = self.shot_area()?;
        let shot = Shot {
            area: Some((x, y, w, h)),
            marks: self.annotations.clone(),
        };
        if w < LEAST_SIDE || h < LEAST_SIDE {
            self.hold.seen = Some(shot);
            self.hold.found = Some(Found::Flags(Vec::new()));
            return None;
        }
        let (pixels, width, height) = self.flattened_selection()?;
        let id = next_id();
        self.hold.seen = Some(shot.clone());
        self.hold.running = Some(Running {
            id,
            shot,
            origin: (x, y),
            size: (width, height),
        });
        Some(ScanJob {
            id,
            pixels,
            width,
            height,
        })
    }

    /// A scan finished. A result for a capture that has changed since is
    /// dropped, and the capture read again if the prompt is waiting on it.
    pub fn scanned(&mut self, id: u64, result: Result<Vec<Hit>, OcrError>, now: Instant) -> Step {
        let Some(run) = self.hold.running.take_if(|r| r.id == id) else {
            return Step::Wait;
        };
        let found = match result {
            Ok(hits) => {
                // An engine is there again: if it goes, say so again.
                self.hold.notice_given = false;
                let (ox, oy) = (run.origin.0 as f32, run.origin.1 as f32);
                Found::Flags(
                    hits.iter()
                        .map(|hit| Flag {
                            kind: hit.kind,
                            area: hit.redact_area(run.size.0, run.size.1).moved(ox, oy),
                        })
                        .collect(),
                )
            }
            Err(OcrError::NoEngine(why)) => Found::NoEngine(why),
            Err(OcrError::Failed(why)) => {
                tracing::warn!("Couldn't check the capture for secrets: {why}");
                Found::Failed(why)
            }
        };
        if !self.same_shot() || self.hold.seen.as_ref() != Some(&run.shot) {
            // Read too late: the capture has changed since.
            return match (&self.hold.stage, self.settled()) {
                (Stage::Checking { .. }, true) => match self.start_scan() {
                    Some(job) => Step::Scan(job),
                    None => self.resolve(now),
                },
                _ => Step::Wait,
            };
        }
        self.hold.found = Some(found);
        self.resolve(now)
    }

    /// A check under way gets its answer from what is known now.
    fn resolve(&mut self, now: Instant) -> Step {
        match self.hold.stage {
            Stage::Checking { output, pressed } => self.decide(output, pressed, now),
            _ => Step::Wait,
        }
    }

    /// After any input: if what leaves has changed, the go-ahead and
    /// Upload's confirmation are withdrawn, and a prompt that was up reads
    /// the capture again once nothing is being dragged or typed. Returns
    /// the scan to start, if one is due.
    pub fn follow_edits(&mut self) -> Option<ScanJob> {
        self.note_edits();
        let waiting = matches!(self.hold.stage, Stage::Checking { .. });
        let reading = self
            .hold
            .running
            .as_ref()
            .is_some_and(|r| Some(&r.shot) == self.hold.seen.as_ref());
        if !waiting || reading || self.hold.found.is_some() || !self.settled() {
            return None;
        }
        if self.shot_area().is_none() {
            self.hold.stage = Stage::Idle;
            self.hold.outlines.clear();
            return None;
        }
        if !self.hold.enabled {
            // Nothing to read. A capture Retake with marks took is still
            // held, and its prompt comes back for the new capture.
            let _ = self.resolve(Instant::now());
            return None;
        }
        let job = self.start_scan();
        if job.is_none() {
            let _ = self.resolve(Instant::now());
        }
        job
    }

    /// If what leaves has changed since it was last looked at: forget what
    /// was known about it, withdraw the go-ahead and Upload's confirmation,
    /// and turn a prompt that was up into a check of the new capture.
    fn note_edits(&mut self) {
        if !self.same_shot() {
            let first = self.hold.seen.is_none();
            self.hold.seen = Some(Shot {
                area: self.shot_area(),
                marks: self.annotations.clone(),
            });
            self.hold.found = None;
            self.hold.go_ahead = false;
            if !first && self.upload_confirmed {
                self.withdraw_upload();
            }
            let marks = &self.annotations;
            self.hold
                .outlines
                .retain(|f| !marks.iter().any(|a| covers(a, &f.area)));
            if let Stage::Held { output, .. } | Stage::Checking { output, .. } = self.hold.stage {
                self.hold.stage = Stage::Checking {
                    output,
                    pressed: false,
                };
            }
        }
    }

    /// Escape, or the overlay lost focus: a waiting action, its prompt and
    /// Upload's confirmation are withdrawn. The go-ahead stays: the capture
    /// hasn't changed. Returns whether anything was.
    pub fn withdraw(&mut self) -> bool {
        let up = self.hold.is_up() || self.upload_confirmed;
        if self.hold.is_up() {
            tracing::info!("The waiting action was withdrawn");
        }
        self.hold.stage = Stage::Idle;
        self.hold.outlines.clear();
        if self.upload_confirmed {
            self.withdraw_upload();
        }
        up
    }

    /// Cover everything the prompt holds the capture for with Redact
    /// boxes, as one undo step. The capture is read again after.
    pub fn redact_flagged(&mut self) -> Outcome {
        if !self.same_shot() {
            return Outcome::Nothing;
        }
        let Some(flags) = self.hold.flags() else {
            return Outcome::Nothing;
        };
        let color = Color::new(0.0, 0.0, 0.0, 1.0);
        let boxes: Vec<Annotation> = flags
            .iter()
            .filter(|f| !self.annotations.iter().any(|a| covers(a, &f.area)))
            .map(|f| Annotation::Redact {
                top_left: Point::new(f.area.x, f.area.y),
                size: Size::new(f.area.width, f.area.height),
                color,
            })
            .collect();
        if boxes.is_empty() {
            return Outcome::Nothing;
        }
        let first = self.annotations.len();
        let count = boxes.len();
        self.annotations.extend(boxes);
        record_undo(
            &mut self.undo_stack,
            &mut self.redo_stack,
            UndoAction::AddRun(first, count),
        );
        self.selected_index = None;
        tracing::info!("Redacted {count} flagged areas");
        Outcome::Redraw
    }

    /// The prompt as it reads now, if one is up.
    pub fn prompt(&self) -> Option<Prompt> {
        let keys = |output: Output, anyway: bool| -> (String, String) {
            let verb = output.does();
            let anyway = if anyway { " anyway" } else { "" };
            let go = match self.hold.label(output) {
                Some(key) => format!("{key} {verb}{anyway}"),
                None => format!("{} again {verb}{anyway}", output.name()),
            };
            (
                format!("{go}, Esc goes back"),
                format!("{go}, Escape goes back"),
            )
        };
        match &self.hold.stage {
            Stage::Idle => None,
            Stage::Checking { output, .. } => Some(Prompt {
                title: format!("Checking for secrets before {}...", output.doing()),
                lines: Vec::new(),
                keys: "Esc cancels".to_string(),
                spoken_keys: "Escape cancels".to_string(),
                buttons: Vec::new(),
            }),
            Stage::Held {
                output, reasons, ..
            } => {
                let mut lines = Vec::new();
                let mut title = String::new();
                let mut redact = false;
                let mut anyway = false;
                for reason in reasons {
                    let (head, more) = match reason {
                        Reason::Secrets(flags) => {
                            redact = true;
                            anyway = true;
                            (
                                "This may show a secret".to_string(),
                                vec![format!("Found {}.", found_phrase(flags))],
                            )
                        }
                        Reason::NoEngine(why) => (
                            "Captures can't be checked for secrets".to_string(),
                            vec![
                                why.clone(),
                                "Screen Mark says this once. Settings \u{203a} Capture turns the check off."
                                    .to_string(),
                            ],
                        ),
                        Reason::Unchecked(why) => {
                            anyway = true;
                            (
                                "Couldn't check this capture for secrets".to_string(),
                                vec![why.clone()],
                            )
                        }
                        Reason::Retake { boxes, unplaced } => (
                            "Check the marks Retake with marks put back".to_string(),
                            retake_lines(*boxes, unplaced),
                        ),
                    };
                    if title.is_empty() {
                        title = head;
                    } else {
                        lines.push(head);
                    }
                    lines.extend(more);
                }
                let (mut keys, mut spoken_keys) = keys(*output, anyway);
                let mut buttons = Vec::new();
                if redact {
                    let all = match &self.hold.labels.redact {
                        Some(key) => format!("{key} redacts them all, "),
                        None => String::new(),
                    };
                    keys = format!("{all}{keys}");
                    spoken_keys = format!("{all}{spoken_keys}");
                    buttons.push((PromptButton::RedactAll, "Redact all".to_string()));
                }
                let go = if anyway {
                    format!("{} anyway", output.name())
                } else {
                    output.name().to_string()
                };
                buttons.push((PromptButton::GoAhead, go));
                Some(Prompt {
                    title,
                    lines,
                    keys,
                    spoken_keys,
                    buttons,
                })
            }
        }
    }

    /// What a screen reader hears about the prompt: what it says, never
    /// what was found, only how many of which kinds.
    pub fn prompt_status(&self) -> Option<String> {
        let prompt = self.prompt()?;
        let mut parts = vec![prompt.title.trim_end_matches('.').to_string()];
        parts.extend(
            prompt
                .lines
                .iter()
                .map(|l| l.trim_end_matches('.').to_string()),
        );
        parts.push(prompt.spoken_keys);
        Some(format!("{}.", parts.join(". ")))
    }

    /// Where the prompt is drawn, beside the toolbar: below it when there
    /// is room, above it otherwise. In window pixels.
    pub fn prompt_layout(&self) -> Option<PromptLayout> {
        let prompt = self.prompt()?;
        let (win_w, win_h) = (self.window.0 as f32, self.window.1 as f32);
        let max_w = (win_w - 2.0 * CARD_MARGIN).clamp(120.0, CARD_MAX_W);
        let text_w = max_w - 2.0 * CARD_PAD;
        let mut lines: Vec<(String, f32)> = vec![(prompt.title.clone(), TITLE_SIZE)];
        for line in &prompt.lines {
            for part in wrap(line, BODY_SIZE, text_w) {
                lines.push((part, BODY_SIZE));
            }
        }
        for part in wrap(&prompt.keys, BODY_SIZE, text_w) {
            lines.push((part, BODY_SIZE));
        }
        let widest = lines
            .iter()
            .map(|(t, size)| measure_text_width(t, *size))
            .fold(0.0_f32, f32::max);
        let buttons_w: f32 = prompt
            .buttons
            .iter()
            .map(|(_, l)| button_width(l) + BUTTON_GAP)
            .sum::<f32>()
            - if prompt.buttons.is_empty() {
                0.0
            } else {
                BUTTON_GAP
            };
        let width = (widest.max(buttons_w) + 2.0 * CARD_PAD)
            .ceil()
            .min(max_w)
            .max(160.0_f32.min(max_w));
        let text_h: f32 = lines.iter().map(|(_, size)| line_height(*size)).sum();
        let buttons_h = if prompt.buttons.is_empty() {
            0.0
        } else {
            BUTTON_H + 10.0
        };
        let height = (CARD_PAD * 2.0 + text_h + buttons_h).ceil();

        // Beside the toolbar, which is beside the selection: below both, or
        // above both, or else over the image just clear of the toolbar.
        let (anchor_x, anchor_w, bar_top, bar_bottom) = match self.toolbar() {
            Some(bar) => (bar.x, bar.width, bar.y, bar.y + bar.height),
            None => (0.0, win_w, win_h, win_h),
        };
        let (sel_top, sel_bottom) = self
            .selection_on_window()
            .map_or((bar_top, bar_bottom), |s| (s.y, s.y + s.height));
        let x = (anchor_x + (anchor_w - width) / 2.0).round().clamp(
            CARD_MARGIN.min(win_w),
            (win_w - width - CARD_MARGIN).max(0.0),
        );
        let below = bar_bottom.max(sel_bottom) + CARD_GAP;
        let above = bar_top.min(sel_top) - CARD_GAP - height;
        let y = if below + height <= win_h {
            below
        } else if above >= 0.0 {
            above
        } else {
            // Over the image: clear of the toolbar and, where it can be,
            // of the outlines, so what was found stays in view.
            let near = if bar_top >= sel_bottom - 1.0 {
                (bar_top - CARD_GAP - height).max(0.0)
            } else {
                (bar_bottom + CARD_GAP).min((win_h - height).max(0.0))
            };
            let outlines: Vec<WindowRect> = self
                .hold
                .outlines
                .iter()
                .map(|f| f.area)
                .chain(self.retake_outlines())
                .map(|a| {
                    let (ax, ay, aw, ah) = self.view.rect_to_window((a.x, a.y, a.width, a.height));
                    (ax - 3.0, ay - 3.0, aw + 6.0, ah + 6.0)
                })
                .collect();
            let fits = |cy: f32| {
                let off_bar = cy + height <= bar_top || cy >= bar_bottom;
                let in_window = cy >= 0.0 && cy + height <= win_h;
                let clear = outlines.iter().all(|&(ax, ay, aw, ah)| {
                    x + width <= ax || ax + aw <= x || cy + height <= ay || ay + ah <= cy
                });
                off_bar && in_window && clear
            };
            [
                near,
                CARD_MARGIN,
                win_h - height - CARD_MARGIN,
                bar_bottom + CARD_GAP,
                bar_top - CARD_GAP - height,
            ]
            .into_iter()
            .find(|&cy| fits(cy))
            .unwrap_or(near)
        };
        let mut texts = Vec::new();
        let mut ty = y + CARD_PAD;
        for (i, (text, size)) in lines.into_iter().enumerate() {
            texts.push(PromptText {
                x: x + CARD_PAD,
                y: ty,
                size,
                text,
                title: i == 0,
            });
            ty += line_height(size);
        }
        let mut bx = x + CARD_PAD;
        let by = ty + 10.0;
        let buttons = prompt
            .buttons
            .into_iter()
            .map(|(button, label)| {
                let w = button_width(&label);
                let rect = (bx, by, w, BUTTON_H);
                bx += w + BUTTON_GAP;
                (button, label, rect)
            })
            .collect();
        Some(PromptLayout {
            rect: (x, y.round(), width, height),
            texts,
            buttons,
        })
    }

    /// The prompt button under `pos` (window pixels), or whether `pos` is
    /// on the card at all.
    pub fn prompt_hit(&self, pos: Point) -> Option<Option<PromptButton>> {
        let layout = self.prompt_layout()?;
        let inside = |(x, y, w, h): (f32, f32, f32, f32)| {
            pos.x >= x && pos.x <= x + w && pos.y >= y && pos.y <= y + h
        };
        if !inside(layout.rect) {
            return None;
        }
        Some(
            layout
                .buttons
                .iter()
                .find(|(_, _, rect)| inside(*rect))
                .map(|(button, _, _)| *button),
        )
    }

    /// One of the prompt's buttons was pressed (a click, or a screen
    /// reader).
    pub fn press_prompt(&mut self, button: PromptButton) -> Outcome {
        match (button, &self.hold.stage) {
            (PromptButton::RedactAll, _) => self.redact_flagged(),
            (PromptButton::GoAhead, Stage::Held { output, .. }) => output.outcome(),
            (PromptButton::GoAhead, _) => Outcome::Nothing,
        }
    }
}

impl OverlayState {
    /// The Redact and Pixelate boxes of a capture taken again by Retake
    /// with marks, outlined until it is let go: they stayed where they
    /// were, and may no longer cover what they did. In image pixels.
    pub fn retake_outlines(&self) -> Vec<Bounds> {
        if !self.hold.retake_pending() {
            return Vec::new();
        }
        self.annotations
            .iter()
            .filter_map(|a| match a {
                Annotation::Redact { top_left, size, .. }
                | Annotation::Pixelate { top_left, size, .. } => {
                    Some(Bounds::new(top_left.x, top_left.y, size.width, size.height))
                }
                _ => None,
            })
            .collect()
    }
}

/// What the prompt says about a capture Retake with marks took again.
fn retake_lines(boxes: usize, unplaced: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    match boxes {
        0 => {}
        1 => lines.push(
            "Its Redact or Pixelate box stayed where it was, outlined: check it still covers what it should."
                .to_string(),
        ),
        n => lines.push(format!(
            "Its {n} Redact and Pixelate boxes stayed where they were, outlined: check they still cover what they should."
        )),
    }
    const SHOWN: usize = 3;
    for line in unplaced.iter().take(SHOWN) {
        lines.push(format!("Stayed where it was: {line}."));
    }
    if unplaced.len() > SHOWN {
        lines.push(format!(
            "{} more marks stayed where they were.",
            unplaced.len() - SHOWN
        ));
    }
    if lines.is_empty() {
        lines.push("Check each mark is where it should be.".to_string());
    }
    lines
}

/// Whether `a` is a Redact box over all of `area`.
fn covers(a: &Annotation, area: &Bounds) -> bool {
    match a {
        Annotation::Redact { top_left, size, .. } => {
            top_left.x <= area.x + 0.5
                && top_left.y <= area.y + 0.5
                && top_left.x + size.width >= area.right() - 0.5
                && top_left.y + size.height >= area.bottom() - 0.5
        }
        _ => false,
    }
}

/// "2 card numbers and 1 email address": how many of each kind, never
/// what they say.
pub fn found_phrase(flags: &[Flag]) -> String {
    let mut kinds: Vec<Kind> = flags.iter().map(|f| f.kind).collect();
    kinds.sort();
    kinds.dedup();
    let parts: Vec<String> = kinds
        .iter()
        .map(|kind| {
            let n = flags.iter().filter(|f| f.kind == *kind).count();
            let (one, many) = match kind {
                Kind::PrivateKey => ("private key", "private keys"),
                Kind::CardNumber => ("card number", "card numbers"),
                Kind::Token => ("API key or token", "API keys or tokens"),
                Kind::Password => ("password or secret", "passwords or secrets"),
                Kind::Email => ("email address", "email addresses"),
            };
            format!("{n} {}", if n == 1 { one } else { many })
        })
        .collect();
    match parts.as_slice() {
        [] => "nothing".to_string(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What the prompt says.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub title: String,
    pub lines: Vec<String>,
    /// The keys, as drawn ("Esc goes back").
    pub keys: String,
    /// The keys, as a screen reader says them ("Escape goes back").
    pub spoken_keys: String,
    pub buttons: Vec<(PromptButton, String)>,
}

/// A button on the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptButton {
    /// Cover everything found with Redact boxes.
    RedactAll,
    /// Go ahead with the waiting action as the capture is.
    GoAhead,
}

/// A line of the prompt where it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptText {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub text: String,
    /// The first line, drawn brighter.
    pub title: bool,
}

/// x, y, width and height in window pixels.
pub type WindowRect = (f32, f32, f32, f32);

/// The prompt card where it is drawn, in window pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptLayout {
    pub rect: WindowRect,
    pub texts: Vec<PromptText>,
    pub buttons: Vec<(PromptButton, String, WindowRect)>,
}

const CARD_MAX_W: f32 = 560.0;
const CARD_PAD: f32 = 14.0;
const CARD_MARGIN: f32 = 8.0;
const CARD_GAP: f32 = 8.0;
const TITLE_SIZE: f32 = 15.0;
const BODY_SIZE: f32 = 13.0;
const BUTTON_H: f32 = 28.0;
const BUTTON_GAP: f32 = 8.0;
/// The size the prompt's button labels are drawn at.
pub const BUTTON_TEXT: f32 = 13.0;

fn line_height(size: f32) -> f32 {
    (size * 1.45).round()
}

fn button_width(label: &str) -> f32 {
    (measure_text_width(label, BUTTON_TEXT) + 28.0).ceil()
}

/// Greedy word wrap by measured width.
fn wrap(text: &str, size: f32, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split(' ') {
        let candidate = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        if measure_text_width(&candidate, size) > max_w && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else {
            cur = candidate;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

// ───────────── the one-time notice, kept between runs ─────────────

const NOTICE_FILE: &str = "secret-check-notice.txt";

/// Where the app notes that it said there is no OCR engine to check with:
/// `<local data dir>/screen-mark/secret-check-notice.txt`, or the same name
/// in `SCREEN_MARK_HOME`.
pub fn notice_path() -> Option<PathBuf> {
    if let Some(home) = crate::config::home_override() {
        return Some(home.join(NOTICE_FILE));
    }
    dirs::data_local_dir().map(|d| d.join("screen-mark").join(NOTICE_FILE))
}

/// Whether the notice was given (the file is there).
pub fn load_notice_from(path: &Path) -> bool {
    path.is_file()
}

/// Note that the notice was given, or forget it so it is given again.
pub fn save_notice_to(path: &Path, given: bool) -> std::io::Result<()> {
    if !given {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(
        path,
        "Screen Mark said once that it has no OCR engine to check captures for secrets with.\n\
         Delete this file to be told again.\n",
    )
}

/// `load_notice_from` at `notice_path`.
pub fn load_notice() -> bool {
    notice_path().is_some_and(|p| load_notice_from(&p))
}

/// `save_notice_to` at `notice_path`.
pub fn save_notice(given: bool) -> std::io::Result<()> {
    let path = notice_path().ok_or_else(|| std::io::Error::other("no data folder"))?;
    save_notice_to(&path, given)
}
