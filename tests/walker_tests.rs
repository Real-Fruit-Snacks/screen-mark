//! The walk that records a capture's UI elements, driven with a made-up
//! reader: which windows it reads and in what order, what it skips, what
//! stops it, and what it throws away.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use screen_mark::anchors::{
    Node, Private, Rect, WindowIdentity, LATE_EVENTS, START_LIMIT, WALK_BUDGET, WALK_LIMIT,
};
use screen_mark::uia::UiaError;
use screen_mark::walker::{walk, Reader, WalkRequest, Walker, Watch};
use screen_mark::window_detect::{DetectedWindow, WinRect};

const BUTTON: i32 = 50000;
const WINDOW: i32 = 50032;

/// What the reader was asked, in order.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn push(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }
    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn count(&self, prefix: &str) -> usize {
        self.lines()
            .iter()
            .filter(|l| l.starts_with(prefix))
            .count()
    }
}

#[derive(Default)]
struct Fake {
    log: Log,
    /// Windows that don't answer (by handle).
    hung: Vec<isize>,
    /// Windows whose watch hears a change.
    changing: Vec<isize>,
    /// Windows that moved after the grab.
    moved: Vec<isize>,
    /// How long each read takes.
    read_time: Duration,
    /// A read ends only once this is set.
    read_may_end: Option<Arc<AtomicBool>>,
    /// Set once a read has finished.
    read_done: Option<Arc<AtomicBool>>,
}

struct FakeWatch {
    handle: isize,
    changed: bool,
    log: Log,
}

impl Watch for FakeWatch {
    fn changed(&self) -> bool {
        self.changed
    }
    fn stop(self: Box<Self>) {
        self.log.push(format!("stop {}", self.handle));
    }
}

fn tree((x, y, w, h): WinRect) -> Vec<Node> {
    let node = |parent, control_type, bounds| Node {
        parent,
        control_type,
        bounds,
        offscreen: false,
        name: None,
        automation_id: None,
    };
    let mut button = node(Some(0), BUTTON, Rect::new(x + 10, y + 10, 80, 24));
    button.name = Some(Private::new("Save"));
    vec![node(None, WINDOW, Rect::new(x, y, w, h)), button]
}

impl Reader for Fake {
    fn walkable(&mut self, window: &DetectedWindow) -> bool {
        self.log.push(format!("walkable {}", window.handle));
        !self.hung.contains(&window.handle)
    }

    fn watch(
        &mut self,
        window: &DetectedWindow,
        _limit: Duration,
    ) -> Result<Box<dyn Watch>, UiaError> {
        self.log.push(format!("watch {}", window.handle));
        Ok(Box::new(FakeWatch {
            handle: window.handle,
            changed: self.changing.contains(&window.handle),
            log: self.log.clone(),
        }))
    }

    fn read(
        &mut self,
        window: &DetectedWindow,
        _limit: Duration,
    ) -> Result<(WindowIdentity, Vec<Node>), UiaError> {
        self.log.push(format!("read {}", window.handle));
        std::thread::sleep(self.read_time);
        if let Some(may_end) = &self.read_may_end {
            let until = Instant::now() + Duration::from_secs(5);
            while !may_end.load(Ordering::SeqCst) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        if let Some(done) = &self.read_done {
            done.store(true, Ordering::SeqCst);
        }
        let identity = WindowIdentity {
            process: format!("app{}.exe", window.handle),
            class: "MadeUpClass".to_string(),
            dpi: 96,
        };
        Ok((identity, tree(window.rect)))
    }

    fn frame(&mut self, window: &DetectedWindow) -> Option<WinRect> {
        self.log.push(format!("frame {}", window.handle));
        let (x, y, w, h) = window.rect;
        Some(if self.moved.contains(&window.handle) {
            (x + 5, y, w, h)
        } else {
            (x, y, w, h)
        })
    }
}

fn window(rect: WinRect, handle: isize) -> DetectedWindow {
    DetectedWindow {
        rect,
        handle,
        pid: 4000 + handle as u32,
        caption: true,
    }
}

/// Three windows side by side, handles 1 to 3.
fn windows() -> Vec<DetectedWindow> {
    vec![
        window((0, 0, 300, 200), 1),
        window((300, 0, 300, 200), 2),
        window((600, 0, 300, 200), 3),
    ]
}

/// Counts as grabbed a little later than now, so that a busy PC which takes longer than
/// `START_LIMIT` to run the walker's thread doesn't have the walk skipped.
fn request(targets: Vec<usize>) -> WalkRequest {
    WalkRequest {
        grabbed_at: Instant::now() + Duration::from_secs(5),
        windows: windows(),
        targets,
    }
}

fn never() -> bool {
    false
}

#[test]
fn each_target_is_watched_then_read_front_to_back_and_checked_after() {
    let mut fake = Fake::default();
    let log = fake.log.clone();
    let started = Instant::now();
    let (snapshot, watches) = walk(&mut fake, &request(vec![0, 2]), started, &never);
    let snapshot = snapshot.expect("nothing stopped it");
    assert_eq!(
        log.lines(),
        [
            "walkable 1",
            "watch 1",
            "read 1",
            "walkable 3",
            "watch 3",
            "read 3",
            "frame 1",
            "frame 3",
        ]
    );
    // It waited for late events after the last read.
    assert!(started.elapsed() >= LATE_EVENTS, "{:?}", started.elapsed());
    // Every window stays, for where it was; only the walked ones say what
    // they are and hold elements.
    assert_eq!(snapshot.windows.len(), 3);
    assert!(snapshot.windows[0].identity.is_some());
    assert!(snapshot.windows[1].identity.is_none());
    assert_eq!(
        snapshot.windows[2].identity.as_ref().unwrap().process,
        "app3.exe"
    );
    let walked: Vec<usize> = snapshot.elements.iter().map(|e| e.window).collect();
    assert_eq!(walked, [0, 0, 2, 2]);
    // The watches come back to be stopped once the snapshot is sent.
    assert_eq!(watches.len(), 2);
    for w in watches {
        w.stop();
    }
    assert_eq!(log.count("stop"), 2);
}

#[test]
fn screen_marks_own_windows_and_hung_ones_are_never_read() {
    let mut fake = Fake {
        hung: vec![2],
        ..Fake::default()
    };
    let log = fake.log.clone();
    let mut req = request(vec![0, 1, 2]);
    // The first is a pin, Settings or History: ours.
    req.windows[0].pid = std::process::id();
    let (snapshot, watches) = walk(&mut fake, &req, Instant::now(), &never);
    let snapshot = snapshot.unwrap();
    // Ours isn't even asked about; the hung one is asked whether it
    // answers, and no more.
    assert_eq!(log.count("walkable 1"), 0);
    assert_eq!(log.count("walkable 2"), 1);
    assert_eq!(log.count("watch 2") + log.count("read 2"), 0);
    assert_eq!(log.count("read 3"), 1);
    assert!(snapshot.elements.iter().all(|e| e.window == 2));
    assert_eq!(watches.len(), 1);
}

#[test]
fn a_window_that_changed_or_moved_loses_its_part_and_no_more() {
    let mut fake = Fake {
        changing: vec![1],
        moved: vec![3],
        ..Fake::default()
    };
    let (snapshot, _) = walk(&mut fake, &request(vec![0, 1, 2]), Instant::now(), &never);
    let snapshot = snapshot.unwrap();
    // Window 1 heard an event and window 3 moved: only window 2 keeps its
    // elements. All three stay, for what covers what.
    let walked: Vec<usize> = snapshot.elements.iter().map(|e| e.window).collect();
    assert_eq!(walked, [1, 1]);
    assert_eq!(snapshot.windows.len(), 3);
}

#[test]
fn a_walk_that_is_stopped_sends_nothing_but_still_stops_its_watches() {
    let done = Arc::new(AtomicBool::new(false));
    let mut fake = Fake {
        read_done: Some(Arc::clone(&done)),
        ..Fake::default()
    };
    let log = fake.log.clone();
    let stop = move || done.load(Ordering::SeqCst);
    let (snapshot, watches) = walk(&mut fake, &request(vec![0, 1, 2]), Instant::now(), &stop);
    assert!(snapshot.is_none());
    // It stopped after the first read, and that window's watch is handed
    // back to be stopped.
    assert_eq!(log.count("read"), 1);
    assert_eq!(watches.len(), 1);
}

#[test]
fn reading_stops_when_the_time_for_walks_is_spent() {
    let mut fake = Fake {
        read_time: Duration::from_millis(300),
        ..Fake::default()
    };
    let log = fake.log.clone();
    // Started long enough ago that 200 ms of the budget is left: the first
    // read ends past it and is not kept, and the second is never begun.
    let started = Instant::now() - WALK_BUDGET + Duration::from_millis(200);
    let (snapshot, watches) = walk(&mut fake, &request(vec![0, 1]), started, &never);
    let snapshot = snapshot.unwrap();
    assert_eq!(log.count("read"), 1);
    assert!(snapshot.elements.is_empty());
    assert_eq!(watches.len(), 1);
}

#[test]
fn a_walk_comes_back_through_its_pending_snapshot() {
    let fake = Fake::default();
    let log = fake.log.clone();
    let walker = Walker::spawn(move || Ok(fake)).unwrap();
    let pending = walker.walk(request(vec![1]));
    let snapshot = pending.wait().expect("in time");
    assert_eq!(snapshot.elements.len(), 2);
    assert!(snapshot.elements.iter().all(|e| e.window == 1));
    // Its watch is stopped after the snapshot is sent.
    let until = Instant::now() + Duration::from_secs(5);
    while log.count("stop") == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(log.count("stop 2"), 1);
}

#[test]
fn a_walk_that_cant_start_soon_after_its_grab_is_skipped() {
    let fake = Fake::default();
    let log = fake.log.clone();
    let walker = Walker::spawn(move || Ok(fake)).unwrap();
    let mut req = request(vec![0]);
    req.grabbed_at = Instant::now() - START_LIMIT - Duration::from_millis(50);
    let asked = Instant::now();
    assert!(walker.walk(req).wait().is_none());
    // Told at once, not at the limit.
    assert!(asked.elapsed() < WALK_LIMIT, "{:?}", asked.elapsed());
    assert!(log.lines().is_empty(), "{:?}", log.lines());
}

#[test]
fn a_new_walk_stops_the_one_before_it() {
    let may_end = Arc::new(AtomicBool::new(false));
    let fake = Fake {
        read_may_end: Some(may_end.clone()),
        ..Fake::default()
    };
    let log = fake.log.clone();
    let walker = Walker::spawn(move || Ok(fake)).unwrap();
    let first = walker.walk(request(vec![0, 1, 2]));
    // Wait until the first walk is reading, then ask for another.
    let until = Instant::now() + Duration::from_secs(5);
    while log.count("read") == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    let second = walker.walk(request(vec![0, 1]));
    may_end.store(true, Ordering::SeqCst);
    assert!(first.wait().is_none(), "the first was stopped");
    let snapshot = second.wait().expect("the second ran");
    assert_eq!(snapshot.elements.len(), 4);
    // The first read one window; the second read its two.
    assert_eq!(log.count("read"), 3, "{:?}", log.lines());
}

#[test]
fn closing_the_capture_stops_its_walk() {
    let may_end = Arc::new(AtomicBool::new(false));
    let fake = Fake {
        read_may_end: Some(may_end.clone()),
        ..Fake::default()
    };
    let log = fake.log.clone();
    let walker = Walker::spawn(move || Ok(fake)).unwrap();
    let pending = walker.walk(request(vec![0, 1, 2]));
    let until = Instant::now() + Duration::from_secs(5);
    while log.count("read") == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    // The overlay closed with nothing to keep: nobody waits any more.
    drop(pending);
    may_end.store(true, Ordering::SeqCst);
    // The thread is free again once the stopped walk has let go.
    let until = Instant::now() + Duration::from_secs(5);
    while log.count("stop") == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(log.count("read"), 1, "{:?}", log.lines());
    assert_eq!(log.count("frame"), 0, "no late-event check after a stop");
}

#[test]
fn a_reader_that_cant_start_leaves_every_walk_without_a_snapshot() {
    let walker =
        Walker::spawn(|| -> Result<Fake, UiaError> { Err(UiaError::Start("made up".to_string())) })
            .unwrap();
    let asked = Instant::now();
    assert!(walker.walk(request(vec![0])).wait().is_none());
    assert!(asked.elapsed() < WALK_LIMIT, "{:?}", asked.elapsed());
}

#[test]
fn a_retake_walks_the_one_window_it_names_and_never_ours() {
    let now = Instant::now();
    let req = WalkRequest::for_window(now, windows(), 1);
    assert_eq!(req.targets, [1]);
    assert_eq!(
        req.windows.len(),
        3,
        "the others are kept for what covers it"
    );
    let mut ours = windows();
    ours[1].pid = std::process::id();
    assert!(WalkRequest::for_window(now, ours, 1).targets.is_empty());
    assert!(WalkRequest::for_window(now, windows(), 7)
        .targets
        .is_empty());
    // A capture's walk: under the pointer, then the foreground window.
    let req = WalkRequest::for_capture(now, windows(), Some((350, 50)), 3);
    assert_eq!(req.targets, [1, 2]);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn nothing_walks_off_windows() {
    assert_eq!(Walker::start().err(), Some(UiaError::Unsupported));
}

#[test]
fn a_retake_reads_the_windows_it_names_through_the_walker_it_is_given() {
    use screen_mark::retake::{Desktop, System};
    let fake = Fake::default();
    let log = fake.log.clone();
    let walker = Walker::spawn(move || Ok(fake)).unwrap();
    let mut desktop = System::new(Some(walker));
    let mut ask = || desktop.walk(Rect::new(0, 0, 900, 200), &windows(), &[0, 2]);
    // A busy PC can miss the start limit. A walk that is skipped for it reads nothing.
    let snapshot = (0..50).find_map(|_| ask().wait()).expect("in time");
    // One window for each on screen, in order, and the two it names read.
    assert_eq!(snapshot.windows.len(), 3);
    assert_eq!(snapshot.elements.len(), 4);
    assert!(snapshot.elements.iter().all(|e| e.window != 1));
    assert_eq!(log.count("read"), 2);
}
