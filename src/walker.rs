//! The walk that records a capture's UI elements (see `anchors`): which
//! windows it reads, in what order, for how long, and what it throws away.
//!
//! Walks run on a thread of their own, apart from the UI Automation thread
//! that scrolls (`uia::Client`), so a scroll never waits behind a walk. The
//! thread and its UI Automation object are made before the grab
//! ([`Walker::start`]), and take one walk at a time: asking for a new walk
//! stops the one before it, and a walk that can't start within
//! [`START_LIMIT`] of its grab is skipped, since the screen it would read
//! has moved on from the picture. Screen Mark's own windows are never
//! walked, nor windows that don't answer.
//!
//! A window's changes are watched before it is read (structure changes in
//! its subtree and scroll positions; [`Reader::watch`]), and after the last
//! window is read the walk waits [`LATE_EVENTS`] for late ones. A window
//! that changed, or whose frame moved since the grab, loses its part of
//! the snapshot; the others keep theirs. Nothing walks twice.
//!
//! What reads a window is a [`Reader`]: UI Automation on Windows
//! (`uia::ElementReader`), made-up ones in tests. Nothing here logs a name,
//! an AutomationId, a window title or class, or a program's name.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use crate::anchors::{
    Node, PendingSnapshot, Rect, Snapshot, SnapshotSender, WindowIdentity, LATE_EVENTS,
    START_LIMIT, WALK_BUDGET, WALK_LIMIT,
};
use crate::uia::UiaError;
use crate::window_detect::{DetectedWindow, WinRect};

/// What one walk reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkRequest {
    /// When the screen it goes with was grabbed.
    pub grabbed_at: Instant,
    /// The windows on screen at the grab, front to back.
    pub windows: Vec<DetectedWindow>,
    /// Which of them to walk, as indices into `windows`, front to back.
    pub targets: Vec<usize>,
}

impl WalkRequest {
    /// A capture's walk: the window under the pointer and the foreground
    /// window (see `anchors::walk_targets`).
    pub fn for_capture(
        grabbed_at: Instant,
        windows: Vec<DetectedWindow>,
        pointer: Option<(i32, i32)>,
        foreground: isize,
    ) -> Self {
        let targets = crate::anchors::walk_targets(&windows, pointer, foreground);
        Self {
            grabbed_at,
            windows,
            targets,
        }
    }

    /// One window's walk, `windows[window]`: what a retake that already
    /// knows its window asks for. The others are kept for where they are,
    /// as what covers it. Cut what comes back to the region with
    /// `Snapshot::relative_to` and `Snapshot::within`.
    pub fn for_window(grabbed_at: Instant, windows: Vec<DetectedWindow>, window: usize) -> Self {
        let targets = windows
            .get(window)
            .filter(|w| !w.is_own())
            .map(|_| window)
            .into_iter()
            .collect();
        Self {
            grabbed_at,
            windows,
            targets,
        }
    }
}

/// Watches one window for changes while it is read.
pub trait Watch {
    /// Whether anything changed since it started: its structure, or where
    /// something in it is scrolled to.
    fn changed(&self) -> bool;
    /// Stop watching. Removing UI Automation's event handlers can wait on
    /// the app, so it is done after the snapshot is sent.
    fn stop(self: Box<Self>);
}

/// Reads windows' UI elements for a walk.
pub trait Reader {
    /// Whether the window can be read at all: it is still there and
    /// answers its messages (`IsHungAppWindow`).
    fn walkable(&mut self, window: &DetectedWindow) -> bool;
    /// Start watching the window for changes, waiting on it no longer than
    /// `limit`. Before it is read, so nothing that changes during the read
    /// goes unseen.
    fn watch(
        &mut self,
        window: &DetectedWindow,
        limit: Duration,
    ) -> Result<Box<dyn Watch>, UiaError>;
    /// Its elements as a tree, each node after its parent, and what finds
    /// the window again; giving up after `limit`.
    fn read(
        &mut self,
        window: &DetectedWindow,
        limit: Duration,
    ) -> Result<(WindowIdentity, Vec<Node>), UiaError>;
    /// Its frame now, as `window_detect` measures it.
    fn frame(&mut self, window: &DetectedWindow) -> Option<WinRect>;
}

fn rect((x, y, w, h): WinRect) -> Rect {
    Rect::new(x, y, w, h)
}

/// Walk `request` with `reader`, from `started`: each target front to
/// back while [`WALK_BUDGET`] lasts, then [`LATE_EVENTS`] for late events,
/// then without the windows that changed. `None` when `stop` says it is no
/// longer wanted. The watches still running come back with it, to be
/// stopped once the snapshot is on its way.
pub fn walk(
    reader: &mut dyn Reader,
    request: &WalkRequest,
    started: Instant,
    stop: &dyn Fn() -> bool,
) -> (Option<Snapshot>, Vec<Box<dyn Watch>>) {
    let mut snapshot = Snapshot::of_windows(request.windows.iter().map(|w| rect(w.rect)));
    let budget_end = started + WALK_BUDGET;
    let mut watched: Vec<(usize, Box<dyn Watch>)> = Vec::new();
    let left = || budget_end.saturating_duration_since(Instant::now());
    for &i in &request.targets {
        let Some(window) = request.windows.get(i) else {
            continue;
        };
        if stop() {
            break;
        }
        if left().is_zero() {
            tracing::debug!("UI elements: the time for walks ran out before window {i}");
            break;
        }
        if window.is_own() || window.handle == 0 || !reader.walkable(window) {
            tracing::debug!("UI elements: window {i} isn't walked (Screen Mark's, gone or hung)");
            continue;
        }
        let watch = match reader.watch(window, left()) {
            Ok(watch) => watch,
            Err(e) => {
                tracing::debug!("UI elements: window {i} can't be watched: {e}");
                continue;
            }
        };
        let read_from = Instant::now();
        let read = reader.read(window, left());
        let took = read_from.elapsed();
        match read {
            Ok(_) if left().is_zero() => {
                tracing::debug!(
                    "UI elements: window {i} took {} ms, past the time for walks",
                    took.as_millis()
                );
            }
            Ok((identity, nodes)) => {
                let read = nodes.len();
                let kept = snapshot.add_tree(i, identity, nodes);
                tracing::debug!(
                    "UI elements: window {i}, {read} read and {kept} kept in {} ms",
                    took.as_millis()
                );
            }
            Err(e) => tracing::debug!("UI elements: window {i} couldn't be read: {e}"),
        }
        watched.push((i, watch));
    }
    let leftovers = |watched: Vec<(usize, Box<dyn Watch>)>| {
        watched.into_iter().map(|(_, w)| w).collect::<Vec<_>>()
    };
    if stop() {
        return (None, leftovers(watched));
    }
    if !watched.is_empty() {
        // Late events: a short wait, cut short if the walk is stopped.
        let until = Instant::now() + LATE_EVENTS;
        while Instant::now() < until && !stop() {
            std::thread::sleep(Duration::from_millis(10).min(until - Instant::now()));
        }
    }
    for (i, watch) in &watched {
        let at_grab = request.windows[*i].rect;
        let moved = reader.frame(&request.windows[*i]) != Some(at_grab);
        if watch.changed() || moved {
            tracing::debug!(
                "UI elements: window {i} changed while it was read ({}), its part is dropped",
                if moved {
                    "it moved"
                } else {
                    "an event said so"
                }
            );
            snapshot.drop_window(*i);
        }
    }
    if stop() {
        return (None, leftovers(watched));
    }
    (Some(snapshot), leftovers(watched))
}

/// A walk waiting for the thread.
struct Job {
    request: WalkRequest,
    sender: SnapshotSender,
    generation: u64,
}

/// The walk thread. Clones share it; it ends when the last is dropped.
#[derive(Clone)]
pub struct Walker {
    jobs: mpsc::Sender<Job>,
    /// The newest walk asked for: any older one stops.
    latest: Arc<AtomicU64>,
}

impl std::fmt::Debug for Walker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Walker").finish_non_exhaustive()
    }
}

impl Walker {
    /// Start the walk thread with UI Automation, before the grab it is
    /// for: making UI Automation's object takes a moment. Returns at once.
    pub fn start() -> Result<Walker, UiaError> {
        #[cfg(target_os = "windows")]
        {
            Self::spawn(crate::uia::ElementReader::new)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err(UiaError::Unsupported)
        }
    }

    /// Start the walk thread with the reader `make` gives, made on that
    /// thread. One that fails leaves every walk without a snapshot.
    pub fn spawn<R: Reader + 'static>(
        make: impl FnOnce() -> Result<R, UiaError> + Send + 'static,
    ) -> Result<Walker, UiaError> {
        let (jobs, rx) = mpsc::channel::<Job>();
        let latest = Arc::new(AtomicU64::new(0));
        let newest = Arc::clone(&latest);
        std::thread::Builder::new()
            .name("ui-element-walk".into())
            .spawn(move || thread_main(make(), rx, newest))
            .map_err(|e| UiaError::Start(e.to_string()))?;
        Ok(Walker { jobs, latest })
    }

    /// Walk what `request` asks for; the snapshot comes back through the
    /// returned [`PendingSnapshot`], which gives up on it [`WALK_LIMIT`]
    /// after the grab. Stops any walk asked for before.
    pub fn walk(&self, request: WalkRequest) -> PendingSnapshot {
        let generation = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, pending) = PendingSnapshot::channel(request.grabbed_at + WALK_LIMIT);
        // A thread that has ended drops the job, and with it the sender:
        // the pending snapshot is then `None` at once.
        let _ = self.jobs.send(Job {
            request,
            sender,
            generation,
        });
        pending
    }
}

fn thread_main<R: Reader>(
    reader: Result<R, UiaError>,
    jobs: mpsc::Receiver<Job>,
    latest: Arc<AtomicU64>,
) {
    let mut reader = reader;
    if let Err(e) = &reader {
        tracing::warn!("UI elements can't be recorded: {e}");
    }
    while let Ok(job) = jobs.recv() {
        let Job {
            request,
            sender,
            generation,
        } = job;
        let stop = || sender.cancelled() || latest.load(Ordering::SeqCst) != generation;
        let started = Instant::now();
        let late = started.saturating_duration_since(request.grabbed_at) > START_LIMIT;
        let (snapshot, watches) = match &mut reader {
            Ok(_) if late => {
                tracing::debug!(
                    "UI elements: a walk couldn't start within {} ms of its grab and is skipped",
                    START_LIMIT.as_millis()
                );
                (None, Vec::new())
            }
            Ok(_) if stop() => (None, Vec::new()),
            Ok(reader) => walk(reader, &request, started, &stop),
            Err(_) => (None, Vec::new()),
        };
        tracing::debug!(
            "UI elements: walk ended {} ms after its grab",
            request.grabbed_at.elapsed().as_millis()
        );
        sender.send(snapshot);
        for watch in watches {
            watch.stop();
        }
    }
}
