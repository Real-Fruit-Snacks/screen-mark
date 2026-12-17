//! A UI Automation client: Screen Mark asking other apps about what they
//! show. (`access.rs` is the other direction: Screen Mark describing its own
//! windows to screen readers.)
//!
//! Everything runs on one thread of its own, set up for COM's multithreaded
//! apartment, never on the UI thread. A UI Automation call waits on the app
//! it asks, up to seconds for a slow or hung one; and AccessKit answers for
//! Screen Mark's own windows on the UI thread, so a UI thread that waited
//! here for an answer about one of them would be waiting on itself.
//!
//! The API is a channel to that thread. Each call posts a job and returns a
//! [`Pending`] answer, which the event loop polls with [`Pending::try_take`]
//! and any other thread can wait for with [`Pending::wait`]. Elements stay
//! on the thread; a caller holds a [`ScrollTarget`], which names one and
//! lets it go when dropped. The thread ends when the last [`Client`] clone
//! is dropped.
//!
//! What it does now is for scrolling capture: find the scrollable element at
//! a point and scroll it through its `ScrollPattern`. Other jobs (such as a
//! time- and depth-limited snapshot of the elements in given windows) belong
//! here too, as more methods that hand a closure to the thread the way
//! these do. Jobs run one at a time, so a long one should watch a deadline
//! between calls.
//!
//! Nothing here reads, keeps or logs an element's name or a window's title:
//! either can hold what the user is about to redact.

use std::sync::mpsc;
use std::time::Duration;

/// How close to 100 the vertical scroll percentage must be to count as the
/// end. Some providers stop a hair short of 100 through rounding; on a page
/// a million pixels tall this leaves at most a hundred of them unscrolled,
/// and the stitcher's own "stopped growing" check covers the rest.
pub const END_TOLERANCE: f64 = 0.01;

/// The smallest change in the percentage that counts as a move. A line of a
/// very long document is a tiny fraction of a percent.
const MOVE_TOLERANCE: f64 = 1e-9;

/// How long UI Automation waits to connect to an app, and for any one call
/// to it, before giving up. Its defaults are 20 seconds.
#[cfg(target_os = "windows")]
const CONNECTION_TIMEOUT_MS: u32 = 2_000;
#[cfg(target_os = "windows")]
const TRANSACTION_TIMEOUT_MS: u32 = 3_000;

/// How many parents up from the element at the point to look for one that
/// scrolls.
#[cfg(target_os = "windows")]
const MAX_PARENTS: u32 = 64;

/// What went wrong talking to UI Automation. None of these name an element
/// or a window.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UiaError {
    #[error("UI Automation is only available on Windows")]
    Unsupported,
    #[error("UI Automation couldn't start: {0}")]
    Start(String),
    #[error("the UI Automation thread has stopped")]
    Stopped,
    #[error("UI Automation didn't answer in time")]
    TimedOut,
    #[error("Screen Mark's own window is at that point")]
    OwnWindow,
    #[error("the element is gone (its window closed or changed)")]
    Gone,
    #[error("a UI Automation call failed: {0}")]
    Call(String),
}

/// Where a scrollable element is in its content, as UI Automation reports
/// it through `ScrollPattern`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollPosition {
    /// How far down, from 0 to 100. `None` when it can't scroll vertically
    /// (the content fits).
    pub percent: Option<f64>,
    /// How much of the content's height is in view, as a percentage of the
    /// whole (100: all of it).
    pub view_size: f64,
}

impl ScrollPosition {
    /// From `CurrentVerticalScrollPercent` and `CurrentVerticalViewSize`.
    /// A negative percentage (`UIA_ScrollPatternNoScroll`, -1) means there
    /// is nothing to scroll.
    pub fn from_uia(percent: f64, view_size: f64) -> Self {
        let percent = (percent.is_finite() && percent >= 0.0).then(|| percent.min(100.0));
        Self { percent, view_size }
    }

    /// Whether it is as far down as it goes: the stop signal for automatic
    /// scrolling. Content with nothing to scroll counts as at the end.
    pub fn at_end(&self) -> bool {
        self.percent.is_none_or(|p| p >= 100.0 - END_TOLERANCE)
    }

    /// Whether the content moved between `before` and now. A scroll that
    /// didn't move it should be retried a bounded number of times, then
    /// the session stops as stalled.
    pub fn moved_since(&self, before: &ScrollPosition) -> bool {
        match (before.percent, self.percent) {
            (Some(a), Some(b)) => (a - b).abs() > MOVE_TOLERANCE,
            (None, None) => false,
            _ => true,
        }
    }
}

/// The scroll percentage that moves the content down by `fraction` of what
/// is in view (up, when negative), kept within 0 to 100. `None` when there
/// is nothing to scroll or the fraction isn't a number.
///
/// With the content `H` tall and `V` of it in view, the percentage runs over
/// the `H - V` the view can travel, and `view_size` is `100 * V / H`; so a
/// move of `fraction * V` is `fraction * view_size / (100 - view_size)` of
/// the range.
pub fn percent_after(position: &ScrollPosition, fraction: f64) -> Option<f64> {
    let current = position.percent?;
    let view = position.view_size;
    if !fraction.is_finite() || !view.is_finite() || view <= 0.0 || view >= 100.0 {
        return None;
    }
    let step = fraction * view / (100.0 - view) * 100.0;
    Some((current + step).clamp(0.0, 100.0))
}

/// How far one scroll goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollStep {
    /// The app's small increment: about a line.
    Line,
    /// The app's large increment: about a page. Many apps leave too little
    /// overlap between pages to stitch.
    Page,
    /// A fraction of the height in view, set through the scroll percentage
    /// ([`percent_after`]). What it moves in pixels is up to the app; the
    /// stitcher measures the real movement from the frames.
    View(f64),
}

/// What is known about a scrollable element, without its name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetInfo {
    /// Where it was in its content when found.
    pub position: ScrollPosition,
    /// Its bounding rectangle on screen in physical pixels: (x, y, w, h).
    pub bounds: (i32, i32, i32, i32),
    /// The process that owns it.
    pub process_id: u32,
    /// Its UI Automation control type id (50008 is a list, 50030 a
    /// document). A number, so safe to log.
    pub control_type: i32,
    /// How many parents up from the element at the point it was.
    pub depth: u32,
}

/// An answer still on its way from the UI Automation thread. Take it once.
pub struct Pending<T> {
    rx: mpsc::Receiver<Result<T, UiaError>>,
}

impl<T> Pending<T> {
    /// The answer if it has come, without waiting: for the event loop.
    pub fn try_take(&self) -> Option<Result<T, UiaError>> {
        match self.rx.try_recv() {
            Ok(answer) => Some(answer),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(UiaError::Stopped)),
        }
    }

    /// Wait for the answer, up to `timeout`. Never on the UI thread: the
    /// app being asked can take seconds, and if it is Screen Mark itself the
    /// wait never ends.
    pub fn wait(self, timeout: Duration) -> Result<T, UiaError> {
        match self.rx.recv_timeout(timeout) {
            Ok(answer) => answer,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(UiaError::TimedOut),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(UiaError::Stopped),
        }
    }
}

/// A scrollable element found by [`Client::find_scrollable`]. The element
/// stays on the UI Automation thread; this names it, and lets it go when
/// dropped.
pub struct ScrollTarget {
    id: u64,
    release: mpsc::Sender<u64>,
    info: TargetInfo,
}

impl ScrollTarget {
    /// What was known about it when it was found.
    pub fn info(&self) -> &TargetInfo {
        &self.info
    }
}

impl std::fmt::Debug for ScrollTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollTarget")
            .field("id", &self.id)
            .field("info", &self.info)
            .finish()
    }
}

impl Drop for ScrollTarget {
    fn drop(&mut self) {
        // The thread may already have ended; then there is nothing to free.
        let _ = self.release.send(self.id);
    }
}

type Job = Box<dyn FnOnce(Result<&mut Worker, &UiaError>) + Send>;

/// A handle to the UI Automation thread. Clones share it.
#[derive(Clone)]
pub struct Client {
    jobs: mpsc::Sender<Job>,
}

impl Client {
    /// Start the UI Automation thread. Returns at once; if COM or UI
    /// Automation can't start there, every answer says why.
    pub fn start() -> Result<Client, UiaError> {
        start_thread()
    }

    /// The nearest element at `at` (screen coordinates, physical pixels)
    /// that can scroll vertically: the element there or one of its
    /// parents. `None` when nothing there scrolls through UI Automation (use
    /// the mouse wheel then). [`UiaError::OwnWindow`] when one of Screen
    /// Mark's windows is at the point; UI Automation isn't asked then.
    pub fn find_scrollable(&self, at: (i32, i32)) -> Pending<Option<ScrollTarget>> {
        self.run(move |worker| worker.find_scrollable(at))
    }

    /// Where `target` is in its content now.
    pub fn position(&self, target: &ScrollTarget) -> Pending<ScrollPosition> {
        let id = target.id;
        self.run(move |worker| worker.position(id))
    }

    /// Scroll `target` down by `step`, and say where it is after. A scroll
    /// the element refuses (it is at the end) is not an error: the position
    /// comes back unchanged, and [`ScrollPosition::moved_since`] says so.
    pub fn scroll(&self, target: &ScrollTarget, step: ScrollStep) -> Pending<ScrollPosition> {
        let id = target.id;
        self.run(move |worker| worker.scroll(id, step))
    }

    /// Hand `job` to the thread; its answer comes back through the
    /// returned [`Pending`].
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Worker) -> Result<T, UiaError> + Send + 'static,
    ) -> Pending<T> {
        let (tx, rx) = mpsc::channel();
        let job: Job = Box::new(move |worker| {
            let answer = match worker {
                Ok(worker) => job(worker),
                Err(e) => Err(e.clone()),
            };
            // The caller may have stopped waiting; a ScrollTarget in an
            // unwanted answer is dropped here and lets its element go.
            let _ = tx.send(answer);
        });
        // A thread that has ended drops the job, and with it `tx`: the
        // answer is then `Stopped`.
        let _ = self.jobs.send(job);
        Pending { rx }
    }
}

#[cfg(target_os = "windows")]
fn start_thread() -> Result<Client, UiaError> {
    let (jobs, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("ui-automation".into())
        .spawn(move || win::thread_main(rx))
        .map_err(|e| UiaError::Start(e.to_string()))?;
    Ok(Client { jobs })
}

#[cfg(not(target_os = "windows"))]
fn start_thread() -> Result<Client, UiaError> {
    Err(UiaError::Unsupported)
}

#[cfg(target_os = "windows")]
use win::Worker;

/// No UI Automation here: a [`Client`] is never made, and there is no
/// worker for a job to reach.
#[cfg(not(target_os = "windows"))]
enum Worker {}

#[cfg(not(target_os = "windows"))]
impl Worker {
    fn find_scrollable(&mut self, _at: (i32, i32)) -> Result<Option<ScrollTarget>, UiaError> {
        match *self {}
    }
    fn position(&mut self, _id: u64) -> Result<ScrollPosition, UiaError> {
        match *self {}
    }
    fn scroll(&mut self, _id: u64, _step: ScrollStep) -> Result<ScrollPosition, UiaError> {
        match *self {}
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;

    use windows::core::Interface;
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
        IUIAutomationScrollPattern, IUIAutomationTreeWalker, ScrollAmount_LargeIncrement,
        ScrollAmount_NoAmount, ScrollAmount_SmallIncrement, UIA_ScrollPatternId,
        UIA_ScrollPatternNoScroll, UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION,
        UIA_E_TIMEOUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT,
    };

    use super::{
        percent_after, Job, ScrollPosition, ScrollStep, ScrollTarget, TargetInfo, UiaError,
        CONNECTION_TIMEOUT_MS, MAX_PARENTS, TRANSACTION_TIMEOUT_MS,
    };

    /// The thread's state: UI Automation itself, and the elements callers
    /// hold a [`ScrollTarget`] for.
    pub(super) struct Worker {
        automation: IUIAutomation,
        walker: IUIAutomationTreeWalker,
        targets: HashMap<u64, Target>,
        release_tx: mpsc::Sender<u64>,
        release_rx: mpsc::Receiver<u64>,
    }

    struct Target {
        pattern: IUIAutomationScrollPattern,
    }

    /// Target ids, unique in the process: a target handed to another
    /// client's thread is unknown there, never some other element.
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    pub(super) fn thread_main(jobs: mpsc::Receiver<Job>) {
        // SAFETY: a new thread, initialised once and uninitialised below
        // after every COM object it made is released.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut state = if com.is_err() {
            Err(UiaError::Start(format!("COM: {}", com.message())))
        } else {
            Worker::new()
        };
        if let Err(e) = &state {
            tracing::warn!("UI Automation is unavailable: {e}");
        }
        while let Ok(job) = jobs.recv() {
            match &mut state {
                Ok(worker) => {
                    worker.forget_released();
                    job(Ok(worker));
                }
                Err(e) => job(Err(&*e)),
            }
        }
        drop(state);
        if com.is_ok() {
            // SAFETY: pairs the successful CoInitializeEx above, on the
            // same thread, after the worker's COM objects are gone.
            unsafe { CoUninitialize() };
        }
    }

    impl Worker {
        fn new() -> Result<Self, UiaError> {
            // SAFETY: COM is initialised on this thread (thread_main).
            let automation: IUIAutomation = unsafe {
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
            }
            .map_err(|e| UiaError::Start(e.message().to_string()))?;
            // Windows 8 and later: don't wait 20 seconds on a hung app.
            if let Ok(automation2) = automation.cast::<IUIAutomation2>() {
                // SAFETY: plain setters on a live object.
                unsafe {
                    let _ = automation2.SetConnectionTimeout(CONNECTION_TIMEOUT_MS);
                    let _ = automation2.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS);
                }
            }
            // The raw view: every element, so a scroller the control view
            // leaves out is still found.
            // SAFETY: a getter on a live object.
            let walker = unsafe { automation.RawViewWalker() }.map_err(|e| failed(&e))?;
            let (release_tx, release_rx) = mpsc::channel();
            Ok(Self {
                automation,
                walker,
                targets: HashMap::new(),
                release_tx,
                release_rx,
            })
        }

        /// Let go of the elements whose [`ScrollTarget`] was dropped.
        fn forget_released(&mut self) {
            while let Ok(id) = self.release_rx.try_recv() {
                self.targets.remove(&id);
            }
        }

        pub(super) fn find_scrollable(
            &mut self,
            at: (i32, i32),
        ) -> Result<Option<ScrollTarget>, UiaError> {
            let point = POINT { x: at.0, y: at.1 };
            // Ask Windows, not UI Automation, whose window is there: asking
            // UI Automation about one of Screen Mark's own windows needs
            // the UI thread to answer.
            // SAFETY: plain Win32 calls with no pointers kept.
            let window = unsafe { WindowFromPoint(point) };
            if window.is_invalid() {
                return Ok(None);
            }
            if owned_by_us(unsafe { GetAncestor(window, GA_ROOT) }) {
                return Err(UiaError::OwnWindow);
            }

            // SAFETY: COM calls on this thread's live objects throughout.
            let mut element =
                unsafe { self.automation.ElementFromPoint(point) }.map_err(|e| failed(&e))?;
            for depth in 0..MAX_PARENTS {
                let pid = unsafe { element.CurrentProcessId() }.map_err(|e| failed(&e))? as u32;
                if pid == std::process::id() {
                    return Err(UiaError::OwnWindow);
                }
                if let Some(pattern) = vertical_scroll_pattern(&element)? {
                    let position = read_position(&pattern)?;
                    let rect =
                        unsafe { element.CurrentBoundingRectangle() }.map_err(|e| failed(&e))?;
                    let control_type = unsafe { element.CurrentControlType() }
                        .map(|t| t.0)
                        .unwrap_or(0);
                    let info = TargetInfo {
                        position,
                        bounds: (
                            rect.left,
                            rect.top,
                            rect.right - rect.left,
                            rect.bottom - rect.top,
                        ),
                        process_id: pid,
                        control_type,
                        depth,
                    };
                    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                    self.targets.insert(id, Target { pattern });
                    tracing::debug!(
                        "UI Automation: a scrollable element (control type {control_type}) \
                         {depth} level(s) up from the point, at {:.1}%",
                        position.percent.unwrap_or(-1.0)
                    );
                    return Ok(Some(ScrollTarget {
                        id,
                        release: self.release_tx.clone(),
                        info,
                    }));
                }
                match unsafe { self.walker.GetParentElement(&element) } {
                    Ok(parent) => element = parent,
                    // The desktop has no parent: nothing up there scrolls.
                    Err(_) => break,
                }
            }
            Ok(None)
        }

        pub(super) fn position(&mut self, id: u64) -> Result<ScrollPosition, UiaError> {
            let target = self.targets.get(&id).ok_or(UiaError::Gone)?;
            read_position(&target.pattern)
        }

        pub(super) fn scroll(
            &mut self,
            id: u64,
            step: ScrollStep,
        ) -> Result<ScrollPosition, UiaError> {
            let pattern = &self.targets.get(&id).ok_or(UiaError::Gone)?.pattern;
            // SAFETY: COM calls on a live pattern object of this thread.
            let done = unsafe {
                match step {
                    ScrollStep::Line => {
                        pattern.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement)
                    }
                    ScrollStep::Page => {
                        pattern.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement)
                    }
                    ScrollStep::View(fraction) => {
                        match percent_after(&read_position(pattern)?, fraction) {
                            // NoScroll for "leave the horizontal alone".
                            Some(p) => pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, p),
                            None => Ok(()),
                        }
                    }
                }
            };
            if let Err(e) = done {
                // Refused because it can't go further: not a failure.
                if hresult(&e) != UIA_E_INVALIDOPERATION {
                    return Err(failed(&e));
                }
            }
            read_position(pattern)
        }
    }

    /// Its `ScrollPattern`, if it has one and can scroll vertically now.
    fn vertical_scroll_pattern(
        element: &IUIAutomationElement,
    ) -> Result<Option<IUIAutomationScrollPattern>, UiaError> {
        // SAFETY: COM calls on live objects of this thread.
        let pattern = match unsafe {
            element.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
        } {
            Ok(pattern) => pattern,
            Err(e) => {
                return match failed(&e) {
                    // The app went away or hung: say so rather than walk on.
                    e @ (UiaError::Gone | UiaError::TimedOut) => Err(e),
                    // No ScrollPattern here.
                    _ => Ok(None),
                };
            }
        };
        let vertical = unsafe { pattern.CurrentVerticallyScrollable() }.map_err(|e| failed(&e))?;
        Ok(vertical.as_bool().then_some(pattern))
    }

    fn read_position(pattern: &IUIAutomationScrollPattern) -> Result<ScrollPosition, UiaError> {
        // SAFETY: COM getters on a live pattern object of this thread.
        unsafe {
            let percent = pattern
                .CurrentVerticalScrollPercent()
                .map_err(|e| failed(&e))?;
            let view = pattern.CurrentVerticalViewSize().map_err(|e| failed(&e))?;
            Ok(ScrollPosition::from_uia(percent, view))
        }
    }

    fn owned_by_us(window: HWND) -> bool {
        let mut pid = 0u32;
        // SAFETY: writes one u32 we own.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        pid == std::process::id()
    }

    fn hresult(e: &windows::core::Error) -> u32 {
        e.code().0 as u32
    }

    /// A failed call, in words that name nothing on screen.
    fn failed(e: &windows::core::Error) -> UiaError {
        match hresult(e) {
            UIA_E_ELEMENTNOTAVAILABLE => UiaError::Gone,
            UIA_E_TIMEOUT => UiaError::TimedOut,
            _ => UiaError::Call(format!("{:#010x} {}", hresult(e), e.message())),
        }
    }
}
