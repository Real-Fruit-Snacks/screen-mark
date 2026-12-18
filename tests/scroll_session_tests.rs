//! A scrolling capture session on a made-up page: a grabber that shows a
//! window onto a tall page of text-like lines, a scroller that moves that
//! window the way an app would (at once, or smoothly, through UI Automation
//! or the wheel), and a clock the test moves. Also where a session's frame
//! and controls go on made-up monitors, and that a Redact box drawn on the
//! stitched result keeps what it covers out of everything written.

use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use screen_mark::capture::{CaptureError, CapturedScreen, RegionGrabber};
use screen_mark::display::{Monitor, Rect};
use screen_mark::scroll_input::{Method, ScrollError, Step as ScrollStep, StepSize};
use screen_mark::scroll_session::{
    frame_around, layout, summary, thousands, Command, Done, Event, Mode, Note, Scroll, Session,
    SessionError, Sources, Stop, Worker, GRAB_EVERY, IDLE_TIMEOUT, MAX_IDLE_STEPS, SETTLE_EVERY,
    SETTLE_LIMIT,
};
use screen_mark::stitch::{Shortfall, Status, StitchError, Stitched};

const W: u32 = 240;
/// The area's height: what the grabber shows of the page.
const H: u32 = 200;

/// xorshift: the same page on every run.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u32) -> u32 {
        (self.next() % n as u64) as u32
    }
    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + self.below(hi - lo + 1)
    }
}

/// Lines of dark glyph-like runs on white, every line different.
fn page(w: u32, h: u32, seed: u64) -> Vec<u8> {
    let mut px = vec![255u8; w as usize * h as usize * 4];
    let mut fill = |x: u32, y: u32, fw: u32, fh: u32, rgb: [u8; 3]| {
        for yy in y..(y + fh).min(h) {
            for xx in x..(x + fw).min(w) {
                let i = (yy as usize * w as usize + xx as usize) * 4;
                px[i..i + 3].copy_from_slice(&rgb);
            }
        }
    };
    let mut rng = Rng::new(seed);
    let mut y = 10;
    while y + 16 < h {
        let line_end = rng.range(w * 3 / 10, w - w / 20 - 12);
        let mut x = 12 + rng.below(8);
        while x + 10 < line_end {
            let gw = rng.range(3, 8);
            let top = y + rng.below(4);
            let bottom = y + 10 + rng.below(4);
            let ink = rng.range(20, 90) as u8;
            fill(x, top, gw, bottom - top, [ink, ink, ink]);
            x += gw + rng.range(3, 5);
            if rng.below(6) == 0 {
                x += 7;
            }
        }
        y += 20;
        if rng.below(5) == 0 {
            y += 14;
        }
    }
    px
}

fn rows(page: &[u8], top: u32, h: u32) -> &[u8] {
    let stride = W as usize * 4;
    &page[top as usize * stride..(top + h) as usize * stride]
}

/// What the app shows: the page from `top`, moving to `target` by `speed`
/// rows a grab (0: at once).
#[derive(Default)]
struct View {
    top: AtomicU32,
    target: AtomicU32,
    speed: AtomicU32,
    grabs: AtomicUsize,
}

impl View {
    fn top(&self) -> u32 {
        self.top.load(Ordering::SeqCst)
    }
    /// The user scrolls to `top`.
    fn scroll_to(&self, top: u32) {
        self.top.store(top, Ordering::SeqCst);
        self.target.store(top, Ordering::SeqCst);
    }
}

struct PageGrab {
    page: Arc<Vec<u8>>,
    page_h: u32,
    view: Arc<View>,
    shot: CapturedScreen,
    /// The pointer's height on the desktop, over the page: the 20 rows
    /// around it lit, as a list lights the line under the pointer.
    pointer: Option<Arc<AtomicI32>>,
}

impl PageGrab {
    fn new(page: Arc<Vec<u8>>, view: Arc<View>) -> Self {
        let page_h = (page.len() / (W as usize * 4)) as u32;
        Self {
            page,
            page_h,
            view,
            shot: CapturedScreen {
                pixels: vec![0; W as usize * H as usize * 4],
                width: W,
                height: H,
                x_offset: 0,
                y_offset: 0,
                scale_factor: 1.0,
            },
            pointer: None,
        }
    }
}

/// Rows `y - 10..y + 10` of a frame with a pale tint behind the dark.
fn light(px: &mut [u8], y: u32) {
    let stride = W as usize * 4;
    for row in px.chunks_exact_mut(stride).skip(y as usize - 10).take(20) {
        for p in row.as_chunks_mut::<4>().0 {
            if p[..3] == [255, 255, 255] {
                p[..3].copy_from_slice(&[220, 235, 250]);
            }
        }
    }
}

impl RegionGrabber for PageGrab {
    fn rect(&self) -> Rect {
        Rect::new(0, 0, W, H)
    }
    fn grab(&mut self) -> Result<&CapturedScreen, CaptureError> {
        let v = &self.view;
        v.grabs.fetch_add(1, Ordering::SeqCst);
        let (top, target) = (v.top(), v.target.load(Ordering::SeqCst));
        let speed = v.speed.load(Ordering::SeqCst);
        let top = if speed == 0 || top.abs_diff(target) <= speed {
            target
        } else if target > top {
            top + speed
        } else {
            top - speed
        };
        let top = top.min(self.page_h - H);
        v.top.store(top, Ordering::SeqCst);
        self.shot.pixels.copy_from_slice(rows(&self.page, top, H));
        if let Some(y) = &self.pointer {
            light(&mut self.shot.pixels, y.load(Ordering::SeqCst) as u32);
        }
        Ok(&self.shot)
    }
    fn pointer(&self) -> Option<(i32, i32)> {
        let y = self.pointer.as_ref()?.load(Ordering::SeqCst);
        Some((W as i32 / 2, y))
    }
}

/// Scrolls the made-up page: by `per_notch` rows a wheel notch, or by a
/// share of an element `view_height` tall through UI Automation.
struct PageScroll {
    view: Arc<View>,
    page_h: u32,
    method: Method,
    per_notch: u32,
    view_height: u32,
    size: StepSize,
    steps: Arc<AtomicUsize>,
    /// Steps after which every step fails with this.
    fail_after: Option<(usize, ScrollError)>,
    sizes: Arc<Mutex<Vec<StepSize>>>,
}

impl PageScroll {
    fn new(view: Arc<View>, page_h: u32, method: Method) -> Self {
        Self {
            view,
            page_h,
            method,
            per_notch: 20,
            view_height: 600,
            size: StepSize::default(),
            steps: Arc::default(),
            fail_after: None,
            sizes: Arc::default(),
        }
    }
}

impl Scroll for PageScroll {
    fn method(&self) -> Method {
        self.method
    }
    fn view_height(&self) -> Option<u32> {
        (self.method == Method::ScrollPattern).then_some(self.view_height)
    }
    fn set_step_size(&mut self, size: StepSize) {
        self.size = size;
        self.sizes.lock().unwrap().push(size);
    }
    fn step_size(&self) -> StepSize {
        self.size
    }
    fn step(&mut self) -> Result<ScrollStep, ScrollError> {
        let n = self.steps.fetch_add(1, Ordering::SeqCst);
        if let Some((after, e)) = &self.fail_after {
            if n >= *after {
                return Err(e.clone());
            }
        }
        let rows = match self.method {
            Method::Wheel => self.size.wheel_notches * self.per_notch,
            Method::ScrollPattern => {
                (self.size.view_fraction * self.view_height as f64).round() as u32
            }
        };
        let last = self.page_h - H;
        let target = (self.view.target.load(Ordering::SeqCst) + rows).min(last);
        let moved = target != self.view.target.load(Ordering::SeqCst);
        self.view.target.store(target, Ordering::SeqCst);
        if self.view.speed.load(Ordering::SeqCst) == 0 {
            self.view.top.store(target, Ordering::SeqCst);
        }
        Ok(match self.method {
            Method::Wheel => ScrollStep {
                moved: None,
                at_end: false,
                position: None,
            },
            Method::ScrollPattern => ScrollStep {
                moved: Some(moved),
                at_end: target == last,
                position: None,
            },
        })
    }
}

/// A session on `page`, with the clock at `t0`.
fn start(page: &Arc<Vec<u8>>, view: &Arc<View>, t0: Instant) -> Session {
    Session::start(
        Box::new(PageGrab::new(Arc::clone(page), Arc::clone(view))),
        t0,
    )
    .unwrap()
}

/// Tick until the session stops or the clock reaches `until`; the time it
/// got to.
fn run_until(s: &mut Session, mut now: Instant, until: Instant) -> Instant {
    while let Some(next) = s.next_tick() {
        if next > until {
            return until;
        }
        now = next.max(now);
        s.tick(now).unwrap();
    }
    now
}

fn assert_page_top(image: &Stitched, page: &[u8], rows_expected: u32) {
    assert_eq!(image.width, W);
    assert_eq!(image.height, rows_expected, "height");
    assert!(
        image.pixels == rows(page, 0, rows_expected),
        "the image is the top {rows_expected} rows of the page"
    );
}

// ───────────────────────── manual ─────────────────────────

#[test]
fn scrolling_by_hand_builds_the_page_as_the_frames_come() {
    let page = Arc::new(page(W, 1200, 1));
    let view = Arc::new(View::default());
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    assert_eq!(s.progress().mode, Mode::Manual);
    assert_eq!(s.progress().height, H);
    let mut now = t0;
    for top in (50..=1000).step_by(50) {
        view.scroll_to(top);
        now = run_until(&mut s, now, now + GRAB_EVERY * 2);
        assert_eq!(s.progress().height, top + H, "after scrolling to {top}");
        assert_eq!(s.progress().note, None);
    }
    assert_eq!(s.stopped(), None);
    let image = s.finish(Stop::Finished);
    assert_eq!(image.status, Status::Finished);
    assert_page_top(&image, &page, 1200);
}

/// The pointer near the bottom of the area lights a line in the rows each
/// frame adds; the next frame shows them unlit, and they are taken from it.
/// Moving the pointer over other lines while the view holds still is no
/// scroll. Only the last frame's lit line is left, as it was on screen.
#[test]
fn the_line_lit_under_the_pointer_stays_out_of_the_image() {
    let page = Arc::new(page(W, 1200, 1));
    let view = Arc::new(View::default());
    let t0 = Instant::now();
    let pointer = Arc::new(AtomicI32::new(170));
    let mut grab = PageGrab::new(Arc::clone(&page), Arc::clone(&view));
    grab.pointer = Some(Arc::clone(&pointer));
    let mut s = Session::start(Box::new(grab), t0).unwrap();
    let mut now = t0;
    for top in (50..=1000).step_by(50) {
        view.scroll_to(top);
        now = run_until(&mut s, now, now + GRAB_EVERY * 2);
        assert_eq!(s.progress().height, top + H, "after scrolling to {top}");
    }
    for y in [150, 130, 100, 60, 40, 170] {
        pointer.store(y, Ordering::SeqCst);
        now = run_until(&mut s, now, now + GRAB_EVERY * 2);
        assert_eq!(s.progress().height, 1000 + H, "pointer at {y}");
        assert_eq!(s.progress().note, None, "pointer at {y}");
    }
    let image = s.finish(Stop::Finished);
    assert_eq!(image.status, Status::Finished);
    let mut want = page.to_vec();
    light(&mut want[1000 * W as usize * 4..], 170);
    assert!(image.pixels == want, "only the last frame's line is lit");
}

#[test]
fn pausing_to_read_does_not_end_it() {
    let page = Arc::new(page(W, 800, 2));
    let view = Arc::new(View::default());
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    view.scroll_to(80);
    let mut now = run_until(&mut s, t0, t0 + GRAB_EVERY * 2);
    // Reading for a while, just short of the idle timeout.
    now = run_until(&mut s, now, now + IDLE_TIMEOUT - GRAB_EVERY * 3);
    assert_eq!(s.stopped(), None, "still running");
    view.scroll_to(160);
    run_until(&mut s, now, now + GRAB_EVERY * 2);
    assert_eq!(s.progress().height, 160 + H);
    assert_eq!(s.stopped(), None);
}

#[test]
fn nothing_moving_for_the_idle_timeout_ends_it_as_stalled() {
    let page = Arc::new(page(W, 800, 3));
    let view = Arc::new(View::default());
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    view.scroll_to(100);
    // The first grab, one interval in, sees the move.
    let moved_at = t0 + GRAB_EVERY;
    let now = run_until(&mut s, t0, t0 + GRAB_EVERY * 2);
    let end = run_until(&mut s, now, now + IDLE_TIMEOUT + GRAB_EVERY * 2);
    assert_eq!(s.stopped(), Some(Stop::Idle));
    let idle = end.duration_since(moved_at);
    assert!(idle >= IDLE_TIMEOUT, "not before the timeout: {idle:?}");
    assert!(idle < IDLE_TIMEOUT + GRAB_EVERY, "at it: {idle:?}");
    assert_eq!(s.next_tick(), None);
    let image = s.finish(Stop::Idle);
    assert_eq!(image.status, Status::Stalled);
    assert_page_top(&image, &page, 100 + H);
}

#[test]
fn scrolling_too_far_says_so_and_scrolling_back_picks_up_again() {
    let page = Arc::new(page(W, 1200, 4));
    let view = Arc::new(View::default());
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    view.scroll_to(100);
    let mut now = run_until(&mut s, t0, t0 + GRAB_EVERY * 2);
    // Further than the area shows in one go.
    view.scroll_to(500);
    now = run_until(&mut s, now, now + GRAB_EVERY * 2);
    assert_eq!(s.progress().note, Some(Note::TooFar));
    assert_eq!(s.progress().height, 100 + H, "what was stitched is kept");
    assert!(Note::TooFar.text().contains("scroll back up"));
    view.scroll_to(200);
    run_until(&mut s, now, now + GRAB_EVERY * 2);
    assert_eq!(s.progress().note, None);
    assert_eq!(s.progress().height, 200 + H);
}

#[test]
fn scrolling_above_the_start_says_only_down_adds() {
    let page = Arc::new(page(W, 1200, 5));
    let view = Arc::new(View::default());
    view.scroll_to(300);
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    view.scroll_to(250);
    run_until(&mut s, t0, t0 + GRAB_EVERY * 2);
    assert_eq!(s.progress().note, Some(Note::ScrollDown));
    assert_eq!(s.progress().height, H);
}

#[test]
fn reaching_the_size_limit_ends_it() {
    let page = Arc::new(page(W, 1200, 6));
    let view = Arc::new(View::default());
    let t0 = Instant::now();
    let grab = PageGrab::new(Arc::clone(&page), Arc::clone(&view));
    let mut s = Session::start_with_limit(Box::new(grab), |_| 500, t0).unwrap();
    let mut now = t0;
    for top in (60..=600).step_by(60) {
        view.scroll_to(top);
        now = run_until(&mut s, now, now + GRAB_EVERY * 2);
    }
    assert_eq!(s.stopped(), Some(Stop::Full));
    let image = s.finish(Stop::Full);
    assert_eq!(image.status, Status::Incomplete(Shortfall::Budget));
    assert_page_top(&image, &page, 500);
    assert!(summary(&image, Stop::Full).contains("size limit"));
}

/// An area that never changes: every grab is the same white frame.
struct Still(CapturedScreen);

impl Still {
    fn new(width: u32, height: u32) -> Self {
        Still(CapturedScreen {
            pixels: vec![255; width as usize * height as usize * 4],
            width,
            height,
            x_offset: 0,
            y_offset: 0,
            scale_factor: 1.0,
        })
    }
}

impl RegionGrabber for Still {
    fn rect(&self) -> Rect {
        Rect::new(0, 0, self.0.width, self.0.height)
    }
    fn grab(&mut self) -> Result<&CapturedScreen, CaptureError> {
        Ok(&self.0)
    }
}

#[test]
fn a_scrolling_capture_keeps_to_the_apps_size_budget() {
    // An area wider than the longest side Screen Mark handles has no room
    // for a single row, so it can't start.
    let wide = screen_mark::budget::MAX_SIDE + 1;
    let started = Session::start(Box::new(Still::new(wide, 120)), Instant::now());
    assert!(
        matches!(
            started,
            Err(SessionError::Stitch(StitchError::OverBudget {
                max_height: 0,
                ..
            }))
        ),
        "{:?}",
        started.err()
    );
    // One as wide as that side may start.
    let widest = screen_mark::budget::MAX_SIDE;
    assert!(Session::start(Box::new(Still::new(widest, 120)), Instant::now()).is_ok());
}

#[test]
fn a_frame_as_tall_as_the_limit_starts() {
    for (limit, ok) in [(H, true), (H - 1, false)] {
        let view = Arc::new(View::default());
        let grab = PageGrab::new(Arc::new(page(W, 400, 7)), view);
        let started = Session::start_with_limit(Box::new(grab), move |_| limit, Instant::now());
        assert_eq!(started.is_ok(), ok, "limit {limit}");
    }
}

// ───────────────────────── automatic ─────────────────────────

/// Automatic scrolling with `scroller` on `page` until it stops, or a
/// minute of simulated time.
fn run_auto(page: &Arc<Vec<u8>>, view: &Arc<View>, scroller: PageScroll) -> Session {
    run_auto_for(page, view, scroller, Duration::from_secs(60))
}

fn run_auto_for(
    page: &Arc<Vec<u8>>,
    view: &Arc<View>,
    scroller: PageScroll,
    time: Duration,
) -> Session {
    let t0 = Instant::now();
    let mut s = start(page, view, t0);
    s.start_auto(Box::new(scroller), t0);
    assert_eq!(s.progress().mode, Mode::Auto);
    run_until(&mut s, t0, t0 + time);
    s
}

#[test]
fn ui_automation_stops_at_the_end_with_the_whole_page() {
    let page = Arc::new(page(W, 1500, 8));
    let view = Arc::new(View::default());
    let scroller = PageScroll::new(Arc::clone(&view), 1500, Method::ScrollPattern);
    let s = run_auto(&page, &view, scroller);
    assert_eq!(s.stopped(), Some(Stop::AutoEnd));
    let image = s.finish(Stop::AutoEnd);
    assert_eq!(image.status, Status::Finished);
    assert_page_top(&image, &page, 1500);
    assert!(summary(&image, Stop::AutoEnd).contains("scrolled to the end"));
}

#[test]
fn a_ui_automation_step_is_sized_to_the_area_not_the_element() {
    let page = Arc::new(page(W, 1500, 9));
    let view = Arc::new(View::default());
    let mut scroller = PageScroll::new(Arc::clone(&view), 1500, Method::ScrollPattern);
    // An element four times as tall as the area: its default step (0.6 of
    // its view) would move 480 rows, more than the area shows.
    scroller.view_height = 800;
    let sizes = Arc::clone(&scroller.sizes);
    let s = run_auto(&page, &view, scroller);
    let first = sizes.lock().unwrap()[0];
    let rows = first.view_fraction * 800.0;
    assert!(
        (rows - H as f64 / 2.0).abs() < 1.0,
        "first step {rows} rows"
    );
    assert_eq!(s.stopped(), Some(Stop::AutoEnd));
    assert_page_top(&s.finish(Stop::AutoEnd), &page, 1500);
}

#[test]
fn the_wheel_stops_when_nothing_moves_any_more_as_stalled() {
    let page = Arc::new(page(W, 1300, 10));
    let view = Arc::new(View::default());
    let scroller = PageScroll::new(Arc::clone(&view), 1300, Method::Wheel);
    let steps = Arc::clone(&scroller.steps);
    let s = run_auto(&page, &view, scroller);
    assert_eq!(s.stopped(), Some(Stop::NoMove));
    let image = s.finish(Stop::NoMove);
    assert_eq!(image.status, Status::Stalled);
    assert_page_top(&image, &page, 1300);
    // The steps at the end that moved nothing: the bounded retries, then
    // one more that gave up.
    let total = steps.load(Ordering::SeqCst);
    assert!(total > MAX_IDLE_STEPS as usize + 1, "{total} steps");
    assert!(summary(&image, Stop::NoMove).contains("stopped scrolling"));
}

#[test]
fn wheel_steps_grow_from_one_notch_to_half_the_area() {
    let page = Arc::new(page(W, 1300, 11));
    let view = Arc::new(View::default());
    let scroller = PageScroll::new(Arc::clone(&view), 1300, Method::Wheel);
    let sizes = Arc::clone(&scroller.sizes);
    run_auto(&page, &view, scroller);
    let sizes = sizes.lock().unwrap();
    assert_eq!(sizes[0].wheel_notches, 1, "starts at one notch");
    // 20 rows a notch, an area 200 rows tall: five notches is half of it.
    assert_eq!(sizes[1].wheel_notches, 5);
}

#[test]
fn a_smooth_scroll_is_waited_for_before_its_frame_is_added() {
    let page = Arc::new(page(W, 1300, 12));
    let view = Arc::new(View::default());
    // 12 rows a grab: a 100-row step takes the app a few grabs to draw.
    view.speed.store(12, Ordering::SeqCst);
    let scroller = PageScroll::new(Arc::clone(&view), 1300, Method::Wheel);
    let s = run_auto(&page, &view, scroller);
    assert_eq!(s.stopped(), Some(Stop::NoMove));
    assert_page_top(&s.finish(Stop::NoMove), &page, 1300);
}

#[test]
fn a_view_that_never_settles_is_taken_after_the_time_limit() {
    let page = Arc::new(page(W, 1300, 13));
    let view = Arc::new(View::default());
    // One row a grab, and a notch of 100 rows: the view is still moving
    // when the time limit is up.
    view.speed.store(1, Ordering::SeqCst);
    let mut scroller = PageScroll::new(Arc::clone(&view), 1300, Method::Wheel);
    scroller.per_notch = 100;
    scroller.fail_after = Some((2, ScrollError::PointerMoved));
    let steps = Arc::clone(&scroller.steps);
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    s.start_auto(Box::new(scroller), t0);
    let mut now = t0;
    let mut first_step_at = None;
    while steps.load(Ordering::SeqCst) < 2 {
        now = s.next_tick().unwrap();
        s.tick(now).unwrap();
        if steps.load(Ordering::SeqCst) == 1 && first_step_at.is_none() {
            first_step_at = Some(now);
        }
    }
    let waited = now.duration_since(first_step_at.unwrap());
    assert!(
        waited <= SETTLE_LIMIT + SETTLE_EVERY,
        "the next step came {waited:?} after the first"
    );
    assert!(waited >= SETTLE_LIMIT, "not before the limit: {waited:?}");
}

#[test]
fn moving_the_pointer_hands_the_scrolling_back_with_a_reason() {
    let page = Arc::new(page(W, 1300, 14));
    let view = Arc::new(View::default());
    let mut scroller = PageScroll::new(Arc::clone(&view), 1300, Method::Wheel);
    scroller.fail_after = Some((2, ScrollError::PointerMoved));
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    s.start_auto(Box::new(scroller), t0);
    run_until(&mut s, t0, t0 + Duration::from_secs(10));
    let p = s.progress();
    assert_eq!(p.mode, Mode::Manual);
    assert_eq!(p.method, None);
    let note = p.note.expect("a reason");
    assert!(note.text().contains("pointer moved"), "{}", note.text());
    assert_eq!(s.stopped(), None, "the session goes on, by hand");
    // What the two steps added is kept, and scrolling by hand adds more.
    let h = p.height;
    assert!(h > H);
    view.scroll_to(view.top() + 60);
    let now = s.next_tick().unwrap();
    run_until(&mut s, now, now + GRAB_EVERY * 2);
    assert_eq!(s.progress().height, h + 60);
}

#[test]
fn a_step_that_loses_its_place_hands_back_to_the_user() {
    let page = Arc::new(page(W, 2000, 15));
    let view = Arc::new(View::default());
    let mut scroller = PageScroll::new(Arc::clone(&view), 2000, Method::Wheel);
    // One notch moves more than the area shows.
    scroller.per_notch = 260;
    let s = run_auto_for(&page, &view, scroller, Duration::from_secs(2));
    let p = s.progress();
    assert_eq!(p.mode, Mode::Manual);
    assert_eq!(p.note, Some(Note::AutoLost));
    assert_eq!(p.height, H, "nothing was guessed");
    assert_eq!(s.stopped(), None);
}

#[test]
fn stopping_automatic_scrolling_goes_back_to_manual() {
    let page = Arc::new(page(W, 1300, 16));
    let view = Arc::new(View::default());
    let scroller = PageScroll::new(Arc::clone(&view), 1300, Method::Wheel);
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    s.start_auto(Box::new(scroller), t0);
    let now = run_until(&mut s, t0, t0 + Duration::from_millis(500));
    s.stop_auto(now, None);
    assert_eq!(s.progress().mode, Mode::Manual);
    assert_eq!(s.progress().note, None);
    let top = view.top();
    run_until(&mut s, now, now + Duration::from_secs(2));
    assert_eq!(view.top(), top, "nothing scrolls any more");
    assert_eq!(s.stopped(), None);
}

#[test]
fn automatic_scrolling_that_cannot_start_says_why() {
    let page = Arc::new(page(W, 600, 17));
    let view = Arc::new(View::default());
    let mut s = start(&page, &view, Instant::now());
    s.auto_refused(&ScrollError::Wayland);
    let p = s.progress();
    assert_eq!(p.mode, Mode::Manual);
    assert!(p.note.unwrap().text().contains("Wayland"));
}

// ───────────────────────── the worker ─────────────────────────

fn sources(page: Arc<Vec<u8>>, view: Arc<View>) -> Sources {
    let scroll_view = Arc::clone(&view);
    Sources {
        grabber: Box::new(move |_| {
            Ok(Box::new(PageGrab::new(page, view)) as Box<dyn RegionGrabber>)
        }),
        scroller: Box::new(move |_| {
            Ok(Box::new(PageScroll::new(
                Arc::clone(&scroll_view),
                1300,
                Method::Wheel,
            )) as Box<dyn Scroll>)
        }),
        start_delay: Duration::ZERO,
    }
}

/// Wait for the worker's next event.
fn next_event(w: &Worker) -> Event {
    let give_up = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(e) = w.events().into_iter().next() {
            return e;
        }
        assert!(Instant::now() < give_up, "no event from the worker");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_done(w: &Worker) -> Done {
    loop {
        if let Event::Done(d) = next_event(w) {
            return *d;
        }
    }
}

#[test]
fn the_worker_finishes_with_the_image_on_finish() {
    let page = Arc::new(page(W, 1300, 18));
    let view = Arc::new(View::default());
    let w = Worker::spawn(
        Rect::new(0, 0, W, H),
        false,
        sources(Arc::clone(&page), Arc::clone(&view)),
        || {},
    );
    match next_event(&w) {
        Event::Progress(p) => assert_eq!(p.height, H),
        other => panic!("{other:?}"),
    }
    view.scroll_to(80);
    loop {
        if let Event::Progress(p) = next_event(&w) {
            if p.height == 80 + H {
                break;
            }
        }
    }
    w.send(Command::Finish);
    match wait_done(&w) {
        Done::Image { image, stop, error } => {
            assert_eq!(stop, Stop::Finished);
            assert_eq!(error, None);
            assert_page_top(&image, &page, 80 + H);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_worker_scrolls_by_itself_when_asked_and_stops_at_the_end() {
    let page = Arc::new(page(W, 1300, 19));
    let view = Arc::new(View::default());
    let w = Worker::spawn(
        Rect::new(0, 0, W, H),
        true,
        sources(Arc::clone(&page), Arc::clone(&view)),
        || {},
    );
    match wait_done(&w) {
        Done::Image { image, stop, .. } => {
            assert_eq!(stop, Stop::NoMove);
            assert_page_top(&image, &page, 1300);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_worker_cancels_and_reports_a_screen_it_cannot_read() {
    let page = Arc::new(page(W, 600, 20));
    let view = Arc::new(View::default());
    let w = Worker::spawn(Rect::new(0, 0, W, H), false, sources(page, view), || {});
    let _ = next_event(&w);
    w.send(Command::Cancel);
    assert!(matches!(wait_done(&w), Done::Cancelled));

    let refused = Sources {
        grabber: Box::new(|_| Err(CaptureError::Unsupported("no screen here".into()))),
        scroller: Box::new(|_| Err(ScrollError::Unsupported)),
        start_delay: Duration::ZERO,
    };
    let w = Worker::spawn(Rect::new(0, 0, W, H), false, refused, || {});
    match wait_done(&w) {
        Done::Failed(why) => assert!(why.contains("no screen here"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_cancel_before_the_first_grab_grabs_nothing() {
    let page = Arc::new(page(W, 600, 21));
    let view = Arc::new(View::default());
    let mut src = sources(page, Arc::clone(&view));
    src.start_delay = Duration::from_secs(30);
    let w = Worker::spawn(Rect::new(0, 0, W, H), false, src, || {});
    w.send(Command::Cancel);
    assert!(matches!(wait_done(&w), Done::Cancelled));
    assert_eq!(view.grabs.load(Ordering::SeqCst), 0);
}

// ───────────────────────── what it says ─────────────────────────

#[test]
fn heights_are_written_with_thousands_separators() {
    assert_eq!(thousands(0), "0");
    assert_eq!(thousands(999), "999");
    assert_eq!(thousands(1000), "1,000");
    assert_eq!(thousands(32_767), "32,767");
    assert_eq!(thousands(1_234_567), "1,234,567");
}

#[test]
fn the_summary_says_why_an_image_stops_short() {
    let image = |status| Stitched {
        pixels: Vec::new(),
        width: 800,
        height: 4210,
        status,
    };
    assert_eq!(
        summary(&image(Status::Finished), Stop::Finished),
        "Stitched 800 \u{d7} 4,210 px"
    );
    assert!(summary(&image(Status::Stalled), Stop::Idle).contains("5 minutes"));
    assert!(summary(
        &image(Status::Incomplete(Shortfall::NoOverlap)),
        Stop::Finished
    )
    .contains("didn't line up"));
    assert!(summary(
        &image(Status::Incomplete(Shortfall::Ambiguous)),
        Stop::Finished
    )
    .contains("more than one place"));
}

// ───────────────────────── where the windows go ─────────────────────────

fn monitor(x: i32, y: i32, w: u32, h: u32) -> Monitor {
    Monitor {
        area: Rect::new(x, y, w, h),
        work: Rect::new(x, y, w, h),
    }
}

/// A monitor with a task bar `bar` tall along its bottom.
fn with_taskbar(x: i32, y: i32, w: u32, h: u32, bar: u32) -> Monitor {
    Monitor {
        area: Rect::new(x, y, w, h),
        work: Rect::new(x, y, w, h - bar),
    }
}

const BORDER: u32 = 3;
const CONTROLS: (u32, u32) = (560, 62);
const GAP: u32 = 8;

fn bottom(r: &Rect) -> i32 {
    r.y + r.h as i32
}

fn right(r: &Rect) -> i32 {
    r.x + r.w as i32
}

fn inside(a: &Rect, b: &Rect) -> bool {
    a.x >= b.x && a.y >= b.y && right(a) <= right(b) && bottom(a) <= bottom(b)
}

/// Nothing of the frame or controls overlaps what is grabbed, and the
/// controls are whole on one monitor's work area.
fn check(l: &screen_mark::scroll_session::Layout, monitors: &[Monitor]) {
    for f in l.frame.iter().chain([&l.controls]) {
        assert!(
            f.intersect(&l.grab).is_none(),
            "{f:?} overlaps {:?}",
            l.grab
        );
    }
    assert!(
        monitors.iter().any(|m| inside(&l.controls, &m.work)),
        "controls {:?} are not on a monitor",
        l.controls
    );
    let outer = Rect::new(
        l.grab.x - BORDER as i32,
        l.grab.y - BORDER as i32,
        l.grab.w + 2 * BORDER,
        l.grab.h + 2 * BORDER,
    );
    assert!(
        l.controls.intersect(&outer).is_none(),
        "controls over the frame"
    );
}

#[test]
fn the_frame_hugs_the_area_from_outside() {
    let grab = Rect::new(100, 200, 300, 400);
    let [top, bottom_side, left, right_side] = frame_around(grab, 3);
    assert_eq!(top, Rect::new(97, 197, 306, 3));
    assert_eq!(bottom_side, Rect::new(97, 600, 306, 3));
    assert_eq!(left, Rect::new(97, 200, 3, 400));
    assert_eq!(right_side, Rect::new(400, 200, 3, 400));
}

#[test]
fn the_controls_go_below_the_area_when_there_is_room() {
    let monitors = [monitor(0, 0, 1920, 1080)];
    let area = Rect::new(400, 100, 800, 600);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(!l.inset);
    assert_eq!(l.grab, area);
    assert_eq!(l.controls.y, bottom(&area) + 3 + 8);
    assert_eq!(right(&l.controls), right(&area), "right-aligned");
}

#[test]
fn a_narrow_area_near_the_left_edge_keeps_its_controls_on_screen() {
    let monitors = [monitor(0, 0, 1920, 1080)];
    let area = Rect::new(10, 100, 200, 500);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert_eq!(l.controls.x, 0, "slid right to stay on the monitor");
}

#[test]
fn the_controls_go_above_an_area_at_the_bottom_of_the_screen() {
    let monitors = [with_taskbar(0, 0, 1920, 1080, 48)];
    let area = Rect::new(400, 500, 800, 532);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(!l.inset);
    assert_eq!(bottom(&l.controls), area.y - 3 - 8);
}

#[test]
fn an_area_as_tall_as_the_screen_gets_its_controls_beside_it() {
    let monitors = [monitor(0, 0, 1920, 1080)];
    let area = Rect::new(300, 0, 800, 1080);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(!l.inset);
    assert_eq!(l.controls.x, right(&area) + 3 + 8, "to the right");
}

#[test]
fn a_full_monitor_area_puts_the_controls_on_another_monitor() {
    let monitors = [monitor(0, 0, 1920, 1080), monitor(1920, 0, 1920, 1080)];
    let area = Rect::new(0, 0, 1920, 1080);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(!l.inset);
    assert_eq!(l.grab, area);
    assert!(inside(&l.controls, &monitors[1].work));
}

#[test]
fn the_whole_desktop_is_made_smaller_to_fit_the_controls() {
    // Ctrl+A on one monitor: nothing is outside.
    let monitors = [monitor(0, 0, 1920, 1080)];
    let area = Rect::new(0, 0, 1920, 1080);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(l.inset);
    assert!(inside(&l.grab, &area));
    assert_eq!(l.grab.x, 3, "inset by the frame on the left");
    assert_eq!(l.grab.w, 1920 - 6, "and on the right");
    assert_eq!(
        l.grab.y, 3,
        "and at the top; the controls are at the bottom"
    );
    assert_eq!(bottom(&l.controls), 1080 - 8);
    assert_eq!(bottom(&l.grab) + 3 + 8, l.controls.y);
    assert_eq!(l.grab.h, 1080 - 3 - 8 - 62 - 8 - 3);
}

#[test]
fn with_a_task_bar_below_the_controls_go_where_they_leave_the_most() {
    // The controls can't go over the task bar, so at the bottom they would
    // leave the grab ending 48 px higher than at the top.
    let monitors = [with_taskbar(0, 0, 1920, 1080, 48)];
    let area = Rect::new(0, 0, 1920, 1080);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(l.inset);
    assert_eq!(l.controls.y, 8, "at the top");
    assert_eq!(l.grab.y, 8 + 62 + 8 + 3);
    assert_eq!(bottom(&l.grab), 1080 - 3);
}

#[test]
fn mixed_monitor_sizes_put_the_controls_where_a_monitor_shows_them() {
    // A 1080p monitor beside a taller 1440p one: the desktop's bounding box
    // takes in the strip under the smaller one, which no monitor shows.
    let monitors = [monitor(0, 0, 1920, 1080), monitor(1920, 0, 2560, 1440)];
    let area = Rect::new(0, 0, 1920 + 2560, 1440);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(l.inset);
    assert!(
        inside(&l.controls, &monitors[1].work),
        "on the taller monitor: {:?}",
        l.controls
    );
    // The bottom band of the taller monitor leaves the most to grab.
    assert_eq!(bottom(&l.controls), 1440 - 8);
}

#[test]
fn mixed_sizes_with_room_on_one_monitor_keep_the_area_whole() {
    let monitors = [monitor(0, 0, 1920, 1080), monitor(1920, -200, 2560, 1440)];
    // The whole of the left monitor: the right one has room.
    let area = Rect::new(0, 0, 1920, 1080);
    let l = layout(area, &monitors, BORDER, CONTROLS, GAP).unwrap();
    check(&l, &monitors);
    assert!(!l.inset);
    assert_eq!(l.grab, area);
}

#[test]
fn an_area_too_small_to_stitch_gets_no_layout() {
    let monitors = [monitor(0, 0, 1920, 1080)];
    assert!(layout(Rect::new(10, 10, 31, 500), &monitors, BORDER, CONTROLS, GAP).is_none());
    assert!(layout(Rect::new(10, 10, 500, 63), &monitors, BORDER, CONTROLS, GAP).is_none());
    assert!(layout(Rect::new(10, 10, 32, 64), &monitors, BORDER, CONTROLS, GAP).is_some());
    // A whole small screen leaves too little once the controls are in.
    let tiny = [monitor(0, 0, 600, 120)];
    assert!(layout(Rect::new(0, 0, 600, 120), &tiny, BORDER, CONTROLS, GAP).is_none());
}

// ───────────────────────── Redact ─────────────────────────

/// A 1,000-row page with the pixels under (20..120, 600..640) made from
/// `secret`.
fn page_with_secret(secret: u64) -> Vec<u8> {
    let mut p = page(W, 1000, 22);
    let mut rng = Rng::new(secret);
    for y in 600..640u32 {
        for x in 20..120u32 {
            let i = ((y * W + x) * 4) as usize;
            let v = rng.next();
            p[i..i + 3].copy_from_slice(&[v as u8, (v >> 8) as u8, (v >> 16) as u8]);
        }
    }
    p
}

/// The page scrolled through by hand, 50 rows at a time.
fn stitched(page: Vec<u8>) -> Stitched {
    let page = Arc::new(page);
    let view = Arc::new(View::default());
    let t0 = Instant::now();
    let mut s = start(&page, &view, t0);
    let mut now = t0;
    for top in (50..=800).step_by(50) {
        view.scroll_to(top);
        now = run_until(&mut s, now, now + GRAB_EVERY * 2);
    }
    s.finish(Stop::Finished)
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn a_redact_box_on_a_stitched_capture_keeps_the_secret_out_of_what_is_written() {
    use screen_mark::config::Config;
    use screen_mark::geometry::{Color, Point, Size};
    use screen_mark::history::{load_editable, markup_path, write_markup, Editable};
    use screen_mark::tools::Annotation;

    // The stitched image opens in the editor at its own size; a Text mark
    // and a Redact box go over the secret.
    let marked = |secret| {
        let image = stitched(page_with_secret(secret));
        assert_eq!((image.width, image.height), (W, 1000));
        let e = Editable {
            pixels: image.pixels,
            width: image.width,
            height: image.height,
            annotations: Vec::new(),
            anchors: None,
        };
        let mut o = screen_mark::editor::open(e, 1920, 1080, (90, 90, 90), &Config::default());
        o.annotations = vec![
            Annotation::Text {
                position: Point::new(30.0, 610.0),
                text: "hunter2".to_string(),
                color: Color::red(),
                font_size: 12.0,
            },
            Annotation::Redact {
                top_left: Point::new(20.0, 600.0),
                size: Size::new(100.0, 40.0),
                color: Color::new(0.0, 0.0, 0.0, 1.0),
            },
        ];
        o
    };
    let (one, two) = (marked(41), marked(42));
    // Copy, save and the History picture.
    let (a, w, h) = one.flattened_selection().unwrap();
    assert_eq!((w, h), (W, 1000), "at full size");
    assert!(Some((a, w, h)) == two.flattened_selection());
    // What OCR reads.
    assert!(one.redacted_selection() == two.redacted_selection());
    // The markup that keeps it editable.
    let dir =
        std::env::temp_dir().join(format!("screen-mark-scroll-redact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let kept = |name: &str, e: &Editable| {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let png = folder.join("capture.png");
        write_markup(&png, e).unwrap();
        let bytes = std::fs::read(markup_path(&png)).unwrap_or_default();
        (load_editable(&png).unwrap(), bytes)
    };
    let (reopened_one, file) = kept("one", &one.editable_selection().unwrap());
    assert!(!contains(&file, "hunter2"));
    let (reopened_two, _) = kept("two", &two.editable_selection().unwrap());
    assert!(reopened_one == reopened_two);
    let _ = std::fs::remove_dir_all(&dir);
}
