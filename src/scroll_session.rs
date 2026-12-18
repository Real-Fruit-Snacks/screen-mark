//! A scrolling capture session: one area of the screen grabbed again and
//! again while its content scrolls, each frame handed to the stitcher
//! (`stitch.rs`), until the user finishes or the session stops by itself.
//!
//! Two modes, switched with the Auto-scroll button on the session's
//! controls (`scroll_frame.rs`):
//!
//! - Manual: the user scrolls the app. Frames are taken as they come, about
//!   fifteen a second, moving or not; the stitcher lines each up with what
//!   is stitched. Pausing to read stops nothing: only [`IDLE_TIMEOUT`]
//!   without any movement ends the session.
//! - Automatic: Screen Mark scrolls the app one step at a time through a
//!   [`Scroll`] (UI Automation or the mouse wheel, `scroll_input.rs`), waits
//!   for the view to settle after each step, and adds the settled frame. It
//!   stops when UI Automation reports the end, or when steps stop adding
//!   rows ([`MAX_IDLE_STEPS`] in a row: the end of a page scrolled with the
//!   wheel, or content that won't move). A step that loses its place (it
//!   moved further than the area shows, or into rows that repeat) hands
//!   back to the user, who can scroll back up, which automatic scrolling
//!   can't.
//!
//! [`Session`] is the logic, with the clock passed in and the grabs and
//! scrolling behind traits, so tests drive it with made-up frames. [`Worker`]
//! runs one on a thread of its own: grabbing, stitching and scrolling never
//! wait on the UI thread, or it on them.
//!
//! Nothing here logs pixels, sizes of what is on screen beyond the image's
//! own, window titles or element names.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::capture::{CaptureError, RegionGrabber};
use crate::display::{Monitor, Rect};
use crate::scroll_input::{Method, ScrollError, Scroller, StepSize};
use crate::stitch::{self, End, Frame, StitchError, Stitched, Stitcher};

/// How often manual mode grabs the area.
pub const GRAB_EVERY: Duration = Duration::from_millis(66);
/// How often automatic mode grabs while it waits for a step to settle.
pub const SETTLE_EVERY: Duration = Duration::from_millis(40);
/// After a step, how long a view that hasn't moved yet is waited for before
/// it counts as not moving (the app may take a moment to redraw).
pub const MOVE_WAIT: Duration = Duration::from_millis(600);
/// After a step, how long to wait for the view to settle at most: a video
/// or a wide animation in the area never does, and is taken as it is.
pub const SETTLE_LIMIT: Duration = Duration::from_millis(1500);
/// How long the first grab waits, so the capture overlay has left the
/// screen.
pub const START_DELAY: Duration = Duration::from_millis(250);
/// Manual mode ends after this long with nothing moving in the area.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Automatic steps in a row that may add nothing before it stops.
pub const MAX_IDLE_STEPS: u32 = 3;
/// How far one automatic step aims to move the content: this share of the
/// area's height, which leaves the stitcher plenty of overlap.
const STEP_SHARE: f64 = 0.5;
/// The smallest share of the scrolled element's view a UI Automation step
/// moves.
const MIN_FRACTION: f64 = 0.02;

/// Who scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The user, with the wheel, the scrollbar or the keyboard.
    Manual,
    /// Screen Mark, one step at a time.
    Auto,
}

/// What the readout says besides the height, until things line up again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// The last frames shared no rows with what is stitched.
    TooFar,
    /// They fitted in more than one place (rows that repeat).
    Ambiguous,
    /// The view is above where the capture started.
    ScrollDown,
    /// Automatic scrolling lost its place and handed back to the user.
    AutoLost,
    /// Automatic scrolling couldn't start or stopped, and why. The reasons
    /// come from `ScrollError`, which names no window or element.
    AutoStopped(String),
}

impl Note {
    pub fn text(&self) -> String {
        match self {
            Note::TooFar => "Scrolled too far to line up: scroll back up a little".to_string(),
            Note::Ambiguous => {
                "Can't tell where that goes: scroll back up a little, then scroll by less"
                    .to_string()
            }
            Note::ScrollDown => "Only scrolling down adds to the capture".to_string(),
            Note::AutoLost => {
                "Automatic scrolling lost its place: scroll back up a little, then go on \
                 yourself or press Auto-scroll"
                    .to_string()
            }
            // Most reasons say what stopped; the rest get it said for them.
            Note::AutoStopped(why) if why.contains("utomatic scrolling") => why.clone(),
            Note::AutoStopped(why) => format!("Automatic scrolling stopped. {why}"),
        }
    }
}

/// Where a session stands, for the readout.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub mode: Mode,
    pub width: u32,
    /// The stitched image's height so far.
    pub height: u32,
    pub note: Option<Note>,
    /// How automatic scrolling scrolls, while it runs.
    pub method: Option<Method>,
}

/// Why a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The user pressed Finish.
    Finished,
    /// Automatic scrolling reached the end (UI Automation said 100%).
    AutoEnd,
    /// Automatic scrolling stopped adding anything: the end of a page
    /// scrolled with the wheel, or content that won't move.
    NoMove,
    /// Manual mode saw nothing move for [`IDLE_TIMEOUT`].
    Idle,
    /// The image reached the size limit.
    Full,
    /// The screen couldn't be read any more; what was stitched is kept.
    GrabFailed,
}

impl Stop {
    fn end(self) -> End {
        match self {
            Stop::Finished | Stop::AutoEnd | Stop::Full => End::Finished,
            Stop::NoMove | Stop::Idle | Stop::GrabFailed => End::Stalled,
        }
    }
}

/// What went wrong grabbing or stitching.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("{0}")]
    Grab(#[from] CaptureError),
    #[error("{0}")]
    Stitch(#[from] StitchError),
}

/// Automatic scrolling, one step at a time: what
/// [`scroll_input::Scroller`](crate::scroll_input::Scroller) does, as a
/// trait so tests can scroll a made-up page.
pub trait Scroll {
    fn method(&self) -> Method;
    /// The scrolled element's height on screen in pixels, when known.
    fn view_height(&self) -> Option<u32>;
    fn set_step_size(&mut self, size: StepSize);
    fn step_size(&self) -> StepSize;
    /// Scroll one step down.
    fn step(&mut self) -> Result<crate::scroll_input::Step, ScrollError>;
}

impl Scroll for Scroller {
    fn method(&self) -> Method {
        Scroller::method(self)
    }
    fn view_height(&self) -> Option<u32> {
        Scroller::view_height(self)
    }
    fn set_step_size(&mut self, size: StepSize) {
        Scroller::set_step_size(self, size)
    }
    fn step_size(&self) -> StepSize {
        Scroller::step_size(self)
    }
    fn step(&mut self) -> Result<crate::scroll_input::Step, ScrollError> {
        Scroller::step(self)
    }
}

struct Auto {
    scroller: Box<dyn Scroll>,
    phase: Phase,
    /// Steps in a row that added nothing.
    idle_steps: u32,
    /// The last step reported the end.
    at_end: bool,
}

enum Phase {
    /// Scroll a step next.
    Step,
    /// Wait for the view to settle after the step taken at `since`:
    /// `before` is the view before it, `last` the previous grab.
    Settle {
        since: Instant,
        before: Vec<u8>,
        last: Vec<u8>,
    },
}

/// One session. See the module comment.
pub struct Session {
    grabber: Box<dyn RegionGrabber>,
    stitcher: Stitcher,
    /// A frame's size.
    width: u32,
    height: u32,
    mode: Mode,
    auto: Option<Auto>,
    /// When the next grab is due.
    next: Instant,
    /// The last time anything moved in manual mode.
    active_at: Instant,
    note: Option<Note>,
    stopped: Option<Stop>,
}

impl Session {
    /// Start with a first grab of the area. Refuses an area too small to
    /// stitch, and one taller than the app's size limit
    /// ([`budget::max_height`](crate::budget::max_height)). The stitched
    /// image stops growing at that limit too.
    pub fn start(grabber: Box<dyn RegionGrabber>, now: Instant) -> Result<Self, SessionError> {
        Self::start_with_limit(grabber, crate::budget::max_height, now)
    }

    /// [`Session::start`] with another size limit: the tallest image for a
    /// width.
    pub fn start_with_limit(
        mut grabber: Box<dyn RegionGrabber>,
        limit: impl Fn(u32) -> u32,
        now: Instant,
    ) -> Result<Self, SessionError> {
        let pointer = pointer_row(grabber.as_ref());
        let shot = grabber.grab()?;
        let (width, height) = (shot.width, shot.height);
        let stitcher = Stitcher::new(Frame::of(shot)?.with_pointer(pointer), limit(width))?;
        Ok(Self {
            grabber,
            stitcher,
            width,
            height,
            mode: Mode::Manual,
            auto: None,
            next: now + GRAB_EVERY,
            active_at: now,
            note: None,
            stopped: None,
        })
    }

    pub fn progress(&self) -> Progress {
        Progress {
            mode: self.mode,
            width: self.width,
            height: self.stitcher.height(),
            note: self.note.clone(),
            method: self.auto.as_ref().map(|a| a.scroller.method()),
        }
    }

    /// When `tick` has work next; `None` once the session has stopped.
    pub fn next_tick(&self) -> Option<Instant> {
        self.stopped.is_none().then_some(self.next)
    }

    /// Why the session stopped by itself, if it has: `finish` it with that.
    pub fn stopped(&self) -> Option<Stop> {
        self.stopped
    }

    /// Do the work due at `now`: a grab, and in automatic mode a step.
    /// An error leaves what is stitched in place; finish with
    /// [`Stop::GrabFailed`] to keep it.
    pub fn tick(&mut self, now: Instant) -> Result<(), SessionError> {
        if self.stopped.is_some() || now < self.next {
            return Ok(());
        }
        match self.mode {
            Mode::Manual => self.manual(now),
            Mode::Auto => self.automatic(now),
        }
    }

    /// Take over the scrolling from now on.
    pub fn start_auto(&mut self, mut scroller: Box<dyn Scroll>, now: Instant) {
        let mut size = scroller.step_size();
        // Aim each step at half the area's height. The wheel starts at one
        // notch and learns what a notch moves from the first step; UI
        // Automation steps by a share of the element's own view, which may
        // be much taller than the area.
        size.wheel_notches = 1;
        if let Some(view) = scroller.view_height().filter(|v| *v > 0) {
            size.view_fraction = (STEP_SHARE * self.height as f64 / view as f64)
                .clamp(MIN_FRACTION, StepSize::default().view_fraction);
        }
        scroller.set_step_size(size);
        self.auto = Some(Auto {
            scroller,
            phase: Phase::Step,
            idle_steps: 0,
            at_end: false,
        });
        self.mode = Mode::Auto;
        self.note = None;
        self.next = now;
    }

    /// Automatic scrolling couldn't start: say why, and stay manual.
    pub fn auto_refused(&mut self, why: &ScrollError) {
        self.note = Some(Note::AutoStopped(why.to_string()));
    }

    /// Hand the scrolling back to the user, saying why with `note`.
    pub fn stop_auto(&mut self, now: Instant, note: Option<Note>) {
        self.auto = None;
        self.mode = Mode::Manual;
        self.note = note;
        self.active_at = now;
        self.next = now + GRAB_EVERY;
    }

    /// The image. The status says whether it holds everything up to where
    /// the view ended (see `stitch::Status`).
    pub fn finish(self, stop: Stop) -> Stitched {
        self.stitcher.finish(stop.end())
    }

    fn manual(&mut self, now: Instant) -> Result<(), SessionError> {
        self.next = now + GRAB_EVERY;
        let pointer = pointer_row(self.grabber.as_ref());
        let shot = self.grabber.grab()?;
        let step = self.stitcher.push(Frame::of(shot)?.with_pointer(pointer))?;
        match step {
            stitch::Step::Unchanged => {
                if now.duration_since(self.active_at) >= IDLE_TIMEOUT {
                    self.stopped = Some(Stop::Idle);
                }
                return Ok(());
            }
            stitch::Step::Grew(_) | stitch::Step::Inside => self.note = None,
            stitch::Step::Above => self.note = Some(Note::ScrollDown),
            // Automatic scrolling that lost its place says more than these.
            stitch::Step::NoOverlap | stitch::Step::Ambiguous
                if self.note == Some(Note::AutoLost) => {}
            stitch::Step::NoOverlap => self.note = Some(Note::TooFar),
            stitch::Step::Ambiguous => self.note = Some(Note::Ambiguous),
            stitch::Step::Full(_) => self.stopped = Some(Stop::Full),
        }
        self.active_at = now;
        Ok(())
    }

    fn automatic(&mut self, now: Instant) -> Result<(), SessionError> {
        let (w, h) = (self.width, self.height);
        let Some(auto) = self.auto.as_mut() else {
            self.mode = Mode::Manual;
            return Ok(());
        };
        let Phase::Settle {
            since,
            before,
            last,
        } = &mut auto.phase
        else {
            // Scroll a step, keeping the view from before it.
            let before = self.grabber.grab()?.pixels.clone();
            match auto.scroller.step() {
                Ok(step) => {
                    auto.at_end = step.at_end;
                    auto.phase = Phase::Settle {
                        since: now,
                        last: before.clone(),
                        before,
                    };
                    self.next = now + SETTLE_EVERY;
                }
                Err(e) => self.stop_auto(now, Some(Note::AutoStopped(e.to_string()))),
            }
            return Ok(());
        };

        let pointer = pointer_row(self.grabber.as_ref());
        let shot = self.grabber.grab()?;
        let frame = Frame::of(shot)?.with_pointer(pointer);
        let still = stitch::same_view(Frame::new(last, w, h)?, frame);
        let moved = !stitch::same_view(Frame::new(before, w, h)?, frame);
        let waited = now.duration_since(*since);
        let settled = (still && (moved || waited >= MOVE_WAIT)) || waited >= SETTLE_LIMIT;
        if !settled {
            last.copy_from_slice(&shot.pixels);
            self.next = now + SETTLE_EVERY;
            return Ok(());
        }

        let step = self.stitcher.push(frame)?;
        auto.phase = Phase::Step;
        self.next = now;
        match step {
            stitch::Step::Grew(rows) => {
                auto.idle_steps = 0;
                self.note = None;
                adjust_step(auto.scroller.as_mut(), rows, h);
                if auto.at_end {
                    self.stopped = Some(Stop::AutoEnd);
                }
            }
            stitch::Step::Full(_) => self.stopped = Some(Stop::Full),
            stitch::Step::Unchanged | stitch::Step::Inside | stitch::Step::Above => {
                if auto.at_end {
                    self.stopped = Some(Stop::AutoEnd);
                } else {
                    auto.idle_steps += 1;
                    if auto.idle_steps > MAX_IDLE_STEPS {
                        self.stopped = Some(Stop::NoMove);
                    }
                }
            }
            // Only scrolling back up finds the place again, and automatic
            // scrolling only goes down: the user takes over.
            stitch::Step::NoOverlap | stitch::Step::Ambiguous => {
                self.stop_auto(now, Some(Note::AutoLost));
            }
        }
        Ok(())
    }
}

/// The row of the area the pointer is on, if it is level with the area.
/// Only its height counts: a list lights up the whole line under the
/// pointer, past the area's sides too.
fn pointer_row(grabber: &dyn RegionGrabber) -> Option<u32> {
    let area = grabber.rect();
    let (_, y) = grabber.pointer()?;
    let row = y.checked_sub(area.y)?;
    (0..area.h as i32).contains(&row).then_some(row as u32)
}

/// After a step moved the content `rows` rows, size the next one to move
/// about [`STEP_SHARE`] of an `area_height`-tall area.
fn adjust_step(scroller: &mut dyn Scroll, rows: u32, area_height: u32) {
    if rows == 0 {
        return;
    }
    let want = STEP_SHARE * area_height as f64;
    let mut size = scroller.step_size();
    match scroller.method() {
        Method::Wheel => {
            let per_notch = rows as f64 / size.wheel_notches.max(1) as f64;
            size.wheel_notches =
                ((want / per_notch).floor() as u32).clamp(1, crate::scroll_input::MAX_NOTCHES);
        }
        Method::ScrollPattern => {
            size.view_fraction = (size.view_fraction * want / rows as f64)
                .clamp(MIN_FRACTION, StepSize::default().view_fraction);
        }
    }
    scroller.set_step_size(size);
}

/// What the session's controls ask of its worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Finish,
    Cancel,
    /// Start automatic scrolling.
    Auto,
    /// Stop it: the user scrolls.
    Manual,
}

/// How a session ended.
#[derive(Debug)]
pub enum Done {
    /// The image, why it ended, and the error that ended it, if one did.
    Image {
        image: Stitched,
        stop: Stop,
        error: Option<String>,
    },
    Cancelled,
    /// It couldn't start.
    Failed(String),
}

/// What a worker tells the UI thread.
#[derive(Debug)]
pub enum Event {
    Progress(Progress),
    Done(Box<Done>),
}

type MakeGrabber = Box<dyn FnOnce(Rect) -> Result<Box<dyn RegionGrabber>, CaptureError> + Send>;
type MakeScroller = Box<dyn FnMut((i32, i32)) -> Result<Box<dyn Scroll>, ScrollError> + Send>;

/// Where a session's frames and scrolling come from: the screen and the
/// real scroller ([`Sources::screen`]), or made-up ones in tests.
pub struct Sources {
    pub grabber: MakeGrabber,
    pub scroller: MakeScroller,
    /// How long to wait before the first grab.
    pub start_delay: Duration,
}

impl Sources {
    pub fn screen() -> Self {
        Self {
            grabber: Box::new(|rect| crate::capture::create_capturer()?.region(rect)),
            scroller: Box::new(|point| {
                // UI Automation where there is one; the scroller keeps its
                // own handle on the client's thread.
                let client = crate::uia::Client::start().ok();
                let scroller = Scroller::at(point, client.as_ref(), StepSize::default())?;
                Ok(Box::new(scroller) as Box<dyn Scroll>)
            }),
            start_delay: START_DELAY,
        }
    }
}

/// A session running on a thread of its own.
pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Worker {
    /// Start grabbing `area` (virtual-desktop pixels) after the sources'
    /// start delay, scrolling it automatically from the start if `auto`.
    /// `wake` is called after each event, from the worker's thread.
    pub fn spawn(
        area: Rect,
        auto: bool,
        sources: Sources,
        wake: impl Fn() + Send + 'static,
    ) -> Worker {
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("scrolling-capture".into())
            .spawn(move || {
                let send = |event: Event| {
                    if event_tx.send(event).is_ok() {
                        wake();
                    }
                };
                run(area, auto, sources, &command_rx, &send);
            });
        if let Err(e) = spawned {
            // No thread: the session ends before it starts.
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(Event::Done(Box::new(Done::Failed(format!(
                "couldn't start a thread: {e}"
            )))));
            return Worker {
                commands,
                events: rx,
            };
        }
        Worker { commands, events }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// What happened since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

/// The centre of `area`: where automatic scrolling scrolls.
pub fn scroll_point(area: Rect) -> (i32, i32) {
    (
        area.x.saturating_add((area.w / 2) as i32),
        area.y.saturating_add((area.h / 2) as i32),
    )
}

fn run(
    area: Rect,
    mut auto: bool,
    sources: Sources,
    commands: &Receiver<Command>,
    send: &dyn Fn(Event),
) {
    let done = |d: Done| send(Event::Done(Box::new(d)));
    let Sources {
        grabber,
        mut scroller,
        start_delay,
    } = sources;
    // Let the capture overlay leave the screen.
    let start = Instant::now() + start_delay;
    loop {
        let wait = start.saturating_duration_since(Instant::now());
        match commands.recv_timeout(wait) {
            Ok(Command::Cancel | Command::Finish) | Err(RecvTimeoutError::Disconnected) => {
                return done(Done::Cancelled);
            }
            Ok(Command::Auto) => auto = true,
            Ok(Command::Manual) => auto = false,
            Err(RecvTimeoutError::Timeout) => break,
        }
    }
    let session = grabber(area)
        .map_err(SessionError::from)
        .and_then(|grabber| Session::start(grabber, Instant::now()));
    let mut session = match session {
        Ok(s) => s,
        Err(e) => return done(Done::Failed(e.to_string())),
    };
    tracing::info!("Scrolling capture started, {} px wide", session.width);
    if auto {
        start_auto(&mut session, &mut scroller, area);
    }
    let mut told = session.progress();
    send(Event::Progress(told.clone()));
    loop {
        let wait = session
            .next_tick()
            .map(|t| t.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::ZERO);
        match commands.recv_timeout(wait) {
            Ok(Command::Cancel) | Err(RecvTimeoutError::Disconnected) => {
                tracing::info!("Scrolling capture cancelled");
                return done(Done::Cancelled);
            }
            Ok(Command::Finish) => return finish(session, Stop::Finished, None, &done),
            Ok(Command::Auto) => start_auto(&mut session, &mut scroller, area),
            Ok(Command::Manual) => session.stop_auto(Instant::now(), None),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Err(e) = session.tick(Instant::now()) {
            return finish(session, Stop::GrabFailed, Some(e.to_string()), &done);
        }
        if let Some(stop) = session.stopped() {
            return finish(session, stop, None, &done);
        }
        let now = session.progress();
        if now != told {
            send(Event::Progress(now.clone()));
            told = now;
        }
    }
}

fn start_auto(session: &mut Session, scroller: &mut MakeScroller, area: Rect) {
    match scroller(scroll_point(area)) {
        Ok(scroller) => {
            tracing::info!("Automatic scrolling with {:?}", scroller.method());
            session.start_auto(scroller, Instant::now());
        }
        Err(e) => {
            tracing::info!("Automatic scrolling refused: {e}");
            session.auto_refused(&e);
        }
    }
}

fn finish(session: Session, stop: Stop, error: Option<String>, done: &dyn Fn(Done)) {
    let image = session.finish(stop);
    tracing::info!(
        "Scrolling capture ended ({stop:?}): {}x{}, {:?}",
        image.width,
        image.height,
        image.status
    );
    done(Done::Image { image, stop, error });
}

/// What the result popup or the editor's message says about a finished
/// image.
pub fn summary(image: &Stitched, stop: Stop) -> String {
    use crate::stitch::{Shortfall, Status};
    let size = format!(
        "{} \u{00d7} {}",
        thousands(image.width),
        thousands(image.height)
    );
    let why = match (image.status, stop) {
        (Status::Incomplete(Shortfall::Budget), _) => {
            "it reached the size limit, so the rest was left out".to_string()
        }
        (Status::Incomplete(Shortfall::NoOverlap), _) => {
            "the last part didn't line up and was left out".to_string()
        }
        (Status::Incomplete(Shortfall::Ambiguous), _) => {
            "the last part fitted in more than one place and was left out".to_string()
        }
        (_, Stop::AutoEnd) => "scrolled to the end".to_string(),
        (_, Stop::NoMove) => "stopped where the content stopped scrolling".to_string(),
        (_, Stop::Idle) => format!(
            "stopped after {} minutes with nothing scrolling",
            IDLE_TIMEOUT.as_secs() / 60
        ),
        (_, Stop::GrabFailed) => "the screen couldn't be read any more".to_string(),
        (_, Stop::Finished | Stop::Full) => return format!("Stitched {size} px"),
    };
    format!("Stitched {size} px: {why}")
}

/// `1234567` as `1,234,567`.
pub fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ───────────────────────── where the windows go ─────────────────────────

/// Where a session's frame and controls go, in virtual-desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// What is grabbed: the area asked for, or less of it when nothing
    /// could go outside it.
    pub grab: Rect,
    /// The frame around `grab`, just outside it: top, bottom, left, right.
    pub frame: [Rect; 4],
    /// The controls and the readout.
    pub controls: Rect,
    /// `grab` was made smaller than the area asked for, to make room.
    pub inset: bool,
}

/// The frame's four sides, `border` thick, just outside `grab`.
pub fn frame_around(grab: Rect, border: u32) -> [Rect; 4] {
    let b = border as i32;
    let (x, y) = (grab.x, grab.y);
    let right = x.saturating_add(grab.w as i32);
    let bottom = y.saturating_add(grab.h as i32);
    [
        Rect::new(x - b, y - b, grab.w + 2 * border, border),
        Rect::new(x - b, bottom, grab.w + 2 * border, border),
        Rect::new(x - b, y, border, grab.h),
        Rect::new(right, y, border, grab.h),
    ]
}

fn right(r: &Rect) -> i32 {
    r.x.saturating_add(r.w as i32)
}

fn bottom(r: &Rect) -> i32 {
    r.y.saturating_add(r.h as i32)
}

fn inside(inner: &Rect, outer: &Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && right(inner) <= right(outer)
        && bottom(inner) <= bottom(outer)
}

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.intersect(b).is_some()
}

/// `size` with its corner at (x, y), slid sideways (`horizontal`) or up and
/// down to lie within `work`, if it can.
fn fit(work: &Rect, size: (u32, u32), x: i32, y: i32, horizontal: bool) -> Option<Rect> {
    let (w, h) = size;
    if w > work.w || h > work.h {
        return None;
    }
    let (x, y) = if horizontal {
        (x.clamp(work.x, right(work) - w as i32), y)
    } else {
        (x, y.clamp(work.y, bottom(work) - h as i32))
    };
    let r = Rect::new(x, y, w, h);
    inside(&r, work).then_some(r)
}

/// Lay out a session for `area` (virtual-desktop pixels) on `monitors`: a
/// frame `border` thick around what is grabbed, and controls of `size`,
/// `gap` away from it. Nothing of either may overlap what is grabbed, so no
/// grab can show them, and the controls must be where a monitor shows them
/// whole (within its work area, clear of task bars).
///
/// The controls go just outside the area if a monitor has room there:
/// below it, above it, right of it, left of it, in that order; otherwise
/// anywhere on a monitor clear of the area and its frame. When there is no
/// such room (the area fills every monitor, as Ctrl+A in the overlay
/// selects the whole desktop), what is grabbed is made smaller: by the
/// frame on every side, and by the controls' height at the bottom or the
/// top, where a monitor shows them. `None` when what is left is too small
/// to stitch.
pub fn layout(
    area: Rect,
    monitors: &[Monitor],
    border: u32,
    size: (u32, u32),
    gap: u32,
) -> Option<Layout> {
    if area.w < stitch::MIN_WIDTH || area.h < stitch::MIN_HEIGHT {
        return None;
    }
    let b = border as i32;
    let g = gap as i32;
    let (cw, ch) = (size.0 as i32, size.1 as i32);
    let outer = Rect::new(
        area.x - b,
        area.y - b,
        area.w + 2 * border,
        area.h + 2 * border,
    );
    // Monitors nearest the area's bottom-right corner first.
    let corner = (right(&area), bottom(&area));
    let mut works: Vec<Rect> = monitors.iter().map(|m| m.work).collect();
    works.sort_by_key(|w| {
        let dx = (corner.0.clamp(w.x, right(w)) - corner.0) as i64;
        let dy = (corner.1.clamp(w.y, bottom(w)) - corner.1) as i64;
        dx * dx + dy * dy
    });

    let outside = |at: Option<Rect>| at.filter(|r| !overlaps(r, &outer));
    let mut found = None;
    'sides: for side in 0..4 {
        for work in &works {
            let at = match side {
                // Below, right-aligned with the area.
                0 => fit(work, size, right(&area) - cw, bottom(&outer) + g, true),
                // Above.
                1 => fit(work, size, right(&area) - cw, outer.y - g - ch, true),
                // Right of it, level with its bottom.
                2 => fit(work, size, right(&outer) + g, bottom(&area) - ch, false),
                // Left of it.
                _ => fit(work, size, outer.x - g - cw, bottom(&area) - ch, false),
            };
            if let Some(r) = outside(at) {
                found = Some(r);
                break 'sides;
            }
        }
    }
    if found.is_none() {
        // Anywhere on a monitor clear of the area: its corners, bottom
        // first.
        'monitors: for work in &works {
            let (l, t) = (work.x + g, work.y + g);
            let (r, bt) = (right(work) - g - cw, bottom(work) - g - ch);
            for (x, y) in [(r, bt), (l, bt), (r, t), (l, t)] {
                let at = Rect::new(x, y, size.0, size.1);
                if inside(&at, work) && !overlaps(&at, &outer) {
                    found = Some(at);
                    break 'monitors;
                }
            }
        }
    }
    if let Some(controls) = found {
        return Some(Layout {
            grab: area,
            frame: frame_around(area, border),
            controls,
            inset: false,
        });
    }

    // No room outside: make room inside. The frame goes just inside the
    // area, and the controls in a band at its bottom or top, on whichever
    // monitor leaves the most to grab.
    let inner_x = area.x + b;
    let inner_w = area.w.checked_sub(2 * border)?;
    let mut best: Option<Layout> = None;
    for work in &works {
        let Some(shared) = work.intersect(&area) else {
            continue;
        };
        let x = (right(&area).min(right(work)) - b - g - cw).max(shared.x + b);
        // At the bottom: the band ends where the area or the monitor does.
        let low = Rect::new(x, bottom(&shared) - g - ch, size.0, size.1);
        let grab_low = (inner_x, area.y + b, low.y - g - b - (area.y + b));
        // At the top.
        let high = Rect::new(x, shared.y + g, size.0, size.1);
        let top = bottom(&high) + g + b;
        let grab_high = (inner_x, top, bottom(&area) - b - top);
        for (controls, (gx, gy, gh)) in [(low, grab_low), (high, grab_high)] {
            if !inside(&controls, &shared) || !inside(&controls, work) || gh <= 0 {
                continue;
            }
            let grab = Rect::new(gx, gy, inner_w, gh as u32);
            if grab.w < stitch::MIN_WIDTH || grab.h < stitch::MIN_HEIGHT {
                continue;
            }
            let frame = frame_around(grab, border);
            if overlaps(
                &controls,
                &Rect::new(
                    grab.x - b,
                    grab.y - b,
                    grab.w + 2 * border,
                    grab.h + 2 * border,
                ),
            ) {
                continue;
            }
            let area_of = |r: &Rect| r.w as u64 * r.h as u64;
            if best.is_none_or(|l| area_of(&grab) > area_of(&l.grab)) {
                best = Some(Layout {
                    grab,
                    frame,
                    controls,
                    inset: true,
                });
            }
        }
    }
    best
}
