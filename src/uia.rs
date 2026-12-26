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
//! What [`Client`] does is for scrolling capture: find the scrollable
//! element at a point and scroll it through its `ScrollPattern`. Jobs run
//! one at a time, so a long one should watch a deadline between calls.
//!
//! Recording a capture's UI elements (`anchors`) reads whole windows, which
//! takes far longer than a scroll: it has a thread and a UI Automation
//! object of its own (`walker::Walker`), and reads through
//! [`ElementReader`], so a scroll never waits behind a walk.
//!
//! Nothing here logs an element's name or a window's title: either can
//! hold what the user is about to redact. The scrolling client never reads
//! them; [`ElementReader`] hands names to `anchors` as `anchors::Private`.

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

#[cfg(target_os = "windows")]
pub use win::ElementReader;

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
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use std::sync::{mpsc, Arc};

    use windows::core::Interface;
    use windows::Win32::Foundation::{CloseHandle, HWND, POINT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED, SAFEARRAY,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::Accessibility::{
        AutomationElementMode_None, CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2,
        IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationPropertyChangedEventHandler,
        IUIAutomationPropertyChangedEventHandler_Impl, IUIAutomationScrollPattern,
        IUIAutomationStructureChangedEventHandler, IUIAutomationStructureChangedEventHandler_Impl,
        IUIAutomationTreeWalker, ScrollAmount_LargeIncrement, ScrollAmount_NoAmount,
        ScrollAmount_SmallIncrement, StructureChangeType, TreeScope_Subtree,
        UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId,
        UIA_IsOffscreenPropertyId, UIA_NamePropertyId, UIA_ScrollHorizontalScrollPercentPropertyId,
        UIA_ScrollPatternId, UIA_ScrollPatternNoScroll, UIA_ScrollVerticalScrollPercentPropertyId,
        UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION, UIA_E_TIMEOUT, UIA_PROPERTY_ID,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetClassNameW, GetWindowThreadProcessId, IsHungAppWindow, IsWindow,
        WindowFromPoint, GA_ROOT,
    };

    use super::{
        percent_after, Job, ScrollPosition, ScrollStep, ScrollTarget, TargetInfo, UiaError,
        CONNECTION_TIMEOUT_MS, MAX_PARENTS, TRANSACTION_TIMEOUT_MS,
    };
    use crate::anchors::{Node, Private, Rect as AnchorRect, WindowIdentity};
    use crate::window_detect::DetectedWindow;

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
            // COM is initialised on this thread (thread_main).
            let (automation, _) = new_automation()?;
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
            // SAFETY: a plain Win32 call; a window that is gone has no ancestor.
            if owned_by_us(unsafe { GetAncestor(window, GA_ROOT) }) {
                return Err(UiaError::OwnWindow);
            }

            // SAFETY: COM calls on this thread's live objects throughout.
            let mut element =
                unsafe { self.automation.ElementFromPoint(point) }.map_err(|e| failed(&e))?;
            for depth in 0..MAX_PARENTS {
                // SAFETY: a COM call on a live object of this thread.
                let pid = unsafe { element.CurrentProcessId() }.map_err(|e| failed(&e))? as u32;
                if pid == std::process::id() {
                    return Err(UiaError::OwnWindow);
                }
                if let Some(pattern) = vertical_scroll_pattern(&element)? {
                    let position = read_position(&pattern)?;
                    // SAFETY: a COM call on a live object of this thread.
                    let rect =
                        unsafe { element.CurrentBoundingRectangle() }.map_err(|e| failed(&e))?;
                    // SAFETY: a COM call on a live object of this thread.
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
                // SAFETY: a COM call on a live object of this thread.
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
        // SAFETY: a COM call on a live object of this thread.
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

    // ───────────────────── reading windows for a walk ─────────────────────

    /// A UI Automation object of its own, with short timeouts: a hung app
    /// costs a walk at most its budget. Made on the calling thread, which
    /// it sets up for COM's multithreaded apartment.
    pub(super) fn new_automation() -> Result<(IUIAutomation, Option<IUIAutomation2>), UiaError> {
        // SAFETY: COM is initialised on this thread by the caller.
        let automation: IUIAutomation = unsafe {
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
        }
        .map_err(|e| UiaError::Start(e.message().to_string()))?;
        // Windows 8 and later: don't wait 20 seconds on a hung app.
        let automation2 = automation.cast::<IUIAutomation2>().ok();
        if let Some(a) = &automation2 {
            // SAFETY: plain setters on a live object.
            unsafe {
                let _ = a.SetConnectionTimeout(CONNECTION_TIMEOUT_MS);
                let _ = a.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS);
            }
        }
        Ok((automation, automation2))
    }

    /// How many elements one window's read may hold: past it, the rest of
    /// a huge tree is left out (a snapshot keeps fewer still).
    const MAX_READ: usize = 2 * crate::anchors::MAX_ELEMENTS;

    /// Reads windows' UI elements for the walk thread (`walker`): one
    /// cached request per window for its whole subtree in the control view,
    /// with each element's name, control type, AutomationId, bounds and
    /// `IsOffscreen`, and never the window's title.
    pub struct ElementReader {
        inner: Option<Reader>,
        com: bool,
    }

    struct Reader {
        automation: IUIAutomation,
        automation2: Option<IUIAutomation2>,
        request: IUIAutomationCacheRequest,
    }

    impl ElementReader {
        /// Set the calling thread up for COM and make UI Automation's
        /// object there; the reader must stay on that thread.
        pub fn new() -> Result<ElementReader, UiaError> {
            // SAFETY: once on this thread; undone in Drop after every COM
            // object made here is gone.
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if com.is_err() {
                return Err(UiaError::Start(format!("COM: {}", com.message())));
            }
            let mut reader = ElementReader {
                inner: None,
                com: true,
            };
            let (automation, automation2) = new_automation()?;
            // SAFETY: COM calls on live objects of this thread.
            let request = unsafe {
                let request = automation.CreateCacheRequest().map_err(|e| failed(&e))?;
                for property in [
                    UIA_ControlTypePropertyId,
                    UIA_BoundingRectanglePropertyId,
                    UIA_IsOffscreenPropertyId,
                    UIA_NamePropertyId,
                    UIA_AutomationIdPropertyId,
                ] {
                    request.AddProperty(property).map_err(|e| failed(&e))?;
                }
                request
                    .SetTreeScope(TreeScope_Subtree)
                    .map_err(|e| failed(&e))?;
                let control_view = automation.ControlViewCondition().map_err(|e| failed(&e))?;
                request
                    .SetTreeFilter(&control_view)
                    .map_err(|e| failed(&e))?;
                // Only what is cached: no live link to each element.
                request
                    .SetAutomationElementMode(AutomationElementMode_None)
                    .map_err(|e| failed(&e))?;
                request
            };
            reader.inner = Some(Reader {
                automation,
                automation2,
                request,
            });
            Ok(reader)
        }

        fn reader(&self) -> Result<&Reader, UiaError> {
            self.inner
                .as_ref()
                .ok_or_else(|| UiaError::Start("UI Automation isn't set up".into()))
        }
    }

    impl Drop for ElementReader {
        fn drop(&mut self) {
            self.inner = None;
            if self.com {
                // SAFETY: pairs the CoInitializeEx in `new`, on the same
                // thread, after its COM objects are released.
                unsafe { CoUninitialize() };
            }
        }
    }

    impl Reader {
        /// Wait on an app no longer than `limit` for any one call.
        fn limit(&self, limit: std::time::Duration) {
            if let Some(a) = &self.automation2 {
                let ms = (limit.as_millis() as u32).clamp(20, TRANSACTION_TIMEOUT_MS);
                // SAFETY: a plain setter on a live object.
                unsafe {
                    let _ = a.SetTransactionTimeout(ms);
                    let _ = a.SetConnectionTimeout(ms.min(CONNECTION_TIMEOUT_MS));
                }
            }
        }
    }

    fn hwnd_of(window: &DetectedWindow) -> HWND {
        HWND(window.handle as *mut core::ffi::c_void)
    }

    impl crate::walker::Reader for ElementReader {
        fn walkable(&mut self, window: &DetectedWindow) -> bool {
            let hwnd = hwnd_of(window);
            // SAFETY: plain Win32 calls on a handle that may be stale,
            // which they allow.
            unsafe {
                IsWindow(Some(hwnd)).as_bool()
                    && !IsHungAppWindow(hwnd).as_bool()
                    && !owned_by_us(GetAncestor(hwnd, GA_ROOT))
            }
        }

        fn watch(
            &mut self,
            window: &DetectedWindow,
            limit: std::time::Duration,
        ) -> Result<Box<dyn crate::walker::Watch>, UiaError> {
            let reader = self.reader()?;
            reader.limit(limit);
            let counts = Arc::new(Counts::default());
            let structure: IUIAutomationStructureChangedEventHandler =
                Changed(Arc::clone(&counts)).into();
            let property: IUIAutomationPropertyChangedEventHandler =
                structure.cast().map_err(|e| failed(&e))?;
            // SAFETY: COM calls on live objects of this thread.
            unsafe {
                let root = reader
                    .automation
                    .ElementFromHandle(hwnd_of(window))
                    .map_err(|e| failed(&e))?;
                reader
                    .automation
                    .AddStructureChangedEventHandler(
                        &root,
                        TreeScope_Subtree,
                        None::<&IUIAutomationCacheRequest>,
                        &structure,
                    )
                    .map_err(|e| failed(&e))?;
                let watching = Watching {
                    automation: reader.automation.clone(),
                    root,
                    structure,
                    property: None,
                    counts,
                };
                let added = reader.automation.AddPropertyChangedEventHandlerNativeArray(
                    &watching.root,
                    TreeScope_Subtree,
                    None::<&IUIAutomationCacheRequest>,
                    &property,
                    &[
                        UIA_ScrollVerticalScrollPercentPropertyId,
                        UIA_ScrollHorizontalScrollPercentPropertyId,
                    ],
                );
                match added {
                    Ok(()) => Ok(Box::new(Watching {
                        property: Some(property),
                        ..watching
                    })),
                    Err(e) => {
                        // Removes the structure handler.
                        watching.stop_watching();
                        Err(failed(&e))
                    }
                }
            }
        }

        fn read(
            &mut self,
            window: &DetectedWindow,
            limit: std::time::Duration,
        ) -> Result<(WindowIdentity, Vec<Node>), UiaError> {
            let reader = self.reader()?;
            reader.limit(limit);
            let hwnd = hwnd_of(window);
            // SAFETY: COM calls on live objects of this thread.
            let root = unsafe {
                reader
                    .automation
                    .ElementFromHandleBuildCache(hwnd, &reader.request)
            }
            .map_err(|e| failed(&e))?;
            let nodes = cached_tree(&root);
            Ok((identity(hwnd, window.pid), nodes))
        }

        fn frame(&mut self, window: &DetectedWindow) -> Option<crate::window_detect::WinRect> {
            crate::window_detect::frame_of(window.handle)
        }
    }

    /// The cached subtree under `root`, root first, each node after its
    /// parent and children in order. Text an app gave an element is kept
    /// as `Private`.
    fn cached_tree(root: &IUIAutomationElement) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        let mut stack: Vec<(IUIAutomationElement, Option<usize>)> = vec![(root.clone(), None)];
        while let Some((element, parent)) = stack.pop() {
            if nodes.len() >= MAX_READ {
                break;
            }
            let index = nodes.len();
            nodes.push(node_of(&element, parent));
            // SAFETY: COM calls on cached data of live objects.
            let Ok(children) = (unsafe { element.GetCachedChildren() }) else {
                continue;
            };
            // SAFETY: a COM call on a live object of this thread.
            let count = unsafe { children.Length() }.unwrap_or(0);
            // Last child pushed first: the first is read next.
            for i in (0..count).rev() {
                // SAFETY: as above, and `i` is below the length.
                if let Ok(child) = unsafe { children.GetElement(i) } {
                    stack.push((child, Some(index)));
                }
            }
        }
        nodes
    }

    fn node_of(element: &IUIAutomationElement, parent: Option<usize>) -> Node {
        let text = |b: windows::core::Result<windows::core::BSTR>| {
            b.ok()
                .map(|b| b.to_string())
                .filter(|s| !s.is_empty())
                .map(Private::new)
        };
        // SAFETY: getters of cached properties on a live object.
        unsafe {
            let r = element.CachedBoundingRectangle().unwrap_or_default();
            Node {
                parent,
                control_type: element.CachedControlType().map(|t| t.0).unwrap_or(0),
                bounds: AnchorRect::from_edges(r.left, r.top, r.right, r.bottom),
                offscreen: element
                    .CachedIsOffscreen()
                    .map(|b| b.as_bool())
                    .unwrap_or(false),
                name: text(element.CachedName()),
                automation_id: text(element.CachedAutomationId()),
            }
        }
    }

    /// What finds a window again: its program's file name, its class and
    /// its DPI. Never its title.
    fn identity(hwnd: HWND, pid: u32) -> WindowIdentity {
        let mut class = [0u16; 256];
        // SAFETY: plain Win32 calls writing into buffers we own.
        let class = unsafe {
            let n = GetClassNameW(hwnd, &mut class).max(0) as usize;
            String::from_utf16_lossy(&class[..n.min(class.len())])
        };
        // SAFETY: a plain Win32 call; a window that is gone gives 0.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        WindowIdentity {
            process: program_name(pid).unwrap_or_default(),
            class,
            dpi,
        }
    }

    /// The file name of the program a process runs, such as `msedge.exe`.
    fn program_name(pid: u32) -> Option<String> {
        // SAFETY: the handle is closed below; the buffer is ours.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let got = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(process);
            got.ok()?;
            let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
            std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        }
    }

    /// How many events a watched window sent.
    #[derive(Default)]
    struct Counts {
        structure: AtomicU32,
        scroll: AtomicU32,
    }

    /// Counts what UI Automation says changed. Called on UI Automation's
    /// own threads.
    #[windows_core::implement(
        IUIAutomationStructureChangedEventHandler,
        IUIAutomationPropertyChangedEventHandler
    )]
    struct Changed(Arc<Counts>);

    impl IUIAutomationStructureChangedEventHandler_Impl for Changed_Impl {
        fn HandleStructureChangedEvent(
            &self,
            _sender: windows_core::Ref<IUIAutomationElement>,
            _change: StructureChangeType,
            _runtime_id: *const SAFEARRAY,
        ) -> windows::core::Result<()> {
            self.0.structure.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    impl IUIAutomationPropertyChangedEventHandler_Impl for Changed_Impl {
        fn HandlePropertyChangedEvent(
            &self,
            _sender: windows_core::Ref<IUIAutomationElement>,
            _property: UIA_PROPERTY_ID,
            _value: &windows::Win32::System::Variant::VARIANT,
        ) -> windows::core::Result<()> {
            self.0.scroll.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    /// A window being watched: its event handlers, until stopped.
    struct Watching {
        automation: IUIAutomation,
        root: IUIAutomationElement,
        structure: IUIAutomationStructureChangedEventHandler,
        property: Option<IUIAutomationPropertyChangedEventHandler>,
        counts: Arc<Counts>,
    }

    impl Watching {
        fn stop_watching(self) {
            // SAFETY: COM calls on live objects of this thread. A removal
            // that fails leaves UI Automation to drop the handler with the
            // element.
            unsafe {
                let _ = self
                    .automation
                    .RemoveStructureChangedEventHandler(&self.root, &self.structure);
                if let Some(property) = &self.property {
                    let _ = self
                        .automation
                        .RemovePropertyChangedEventHandler(&self.root, property);
                }
            }
            let (s, p) = (
                self.counts.structure.load(Ordering::Relaxed),
                self.counts.scroll.load(Ordering::Relaxed),
            );
            tracing::debug!("UI elements: {s} structure and {p} scroll events while watched");
        }
    }

    impl crate::walker::Watch for Watching {
        fn changed(&self) -> bool {
            self.counts.structure.load(Ordering::Relaxed) > 0
                || self.counts.scroll.load(Ordering::Relaxed) > 0
        }

        fn stop(self: Box<Self>) {
            (*self).stop_watching();
        }
    }
}
