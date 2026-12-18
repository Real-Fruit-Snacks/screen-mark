//! Living screenshots, first half: which UI elements were where when a
//! capture was taken, so that a later retake can move the marks with them.
//!
//! The marks are drawn on a frozen picture under an always-on-top overlay,
//! so asking UI Automation "what is at this point" while marking would hit
//! the overlay, or a desktop that has moved on. When recording is on
//! (Settings › Capture, off by default), the elements of the window under
//! the pointer and of the foreground window are walked once, at capture
//! time, on a thread of their own (`walker::Walker`), and kept here as a
//! [`Snapshot`]. Everything in this module is pure, so tests can feed it
//! made-up trees.
//!
//! When a capture with marks is kept in History, its marks are resolved
//! against the snapshot ([`Snapshot::resolve`]): an arrow's head and a step
//! marker's centre find the element under them; rectangles, ellipses and
//! highlights the element they match best. Only those elements are kept
//! ([`Snapshot::anchored`]), with the window each is in and where the
//! capture was relative to the window that holds most of it. Marks keep no
//! link to an element: the resolver runs again at every save.
//!
//! What is private: an element's name and AutomationId can hold anything an
//! app shows, including text from outside the selection. They are held in
//! [`Private`], whose `Debug` prints only the length, and are kept in
//! History on this computer only. A window is known by its program's file
//! name, its class and its frame, never its title. A capture with a Redact
//! box keeps none of this, only where it was on the screen, and one with a
//! Pixelate box keeps no names (see `history::Editable::scrubbed`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::tools::Annotation;

/// A walk that can't start within this long of its grab is skipped: the
/// screen it would read has moved on from the picture.
pub const START_LIMIT: Duration = Duration::from_millis(100);

/// The most time all of a capture's walks may take together.
pub const WALK_BUDGET: Duration = Duration::from_millis(1500);

/// How long to wait after a walk for events that say the window changed
/// while it was read.
pub const LATE_EVENTS: Duration = Duration::from_millis(100);

/// When a capture's walk is given up on, counted from its grab: saving the
/// capture's markup waits up to then for it, and no longer.
pub const WALK_LIMIT: Duration = Duration::from_millis(
    100 + 1500 + 100 + 200, /* removing the event handlers */
);

/// The most elements one snapshot keeps, all windows together.
pub const MAX_ELEMENTS: usize = 20_000;

/// How well a rectangle, ellipse or highlight must match an element's
/// bounds (the area they share over the area they cover together) to
/// anchor to it.
pub const MATCH_THRESHOLD: f32 = 0.5;

/// Text another app gave an element: its name or AutomationId. It can hold
/// anything the app shows, so it is never logged: `Debug` prints only its
/// length, and there is no `Display`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Private(String);

impl Private {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text itself, for matching an element again. Never for a log.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// How many characters it holds.
    pub fn len(&self) -> usize {
        self.0.chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Private {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Private({} chars)", self.len())
    }
}

/// A rectangle in whole pixels: its top left corner and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// From its left, top, right and bottom edges.
    pub fn from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self::new(
            left,
            top,
            right.saturating_sub(left),
            bottom.saturating_sub(top),
        )
    }

    fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn area(&self) -> i64 {
        if self.is_empty() {
            0
        } else {
            self.width as i64 * self.height as i64
        }
    }

    /// The part both share; empty when they share none.
    pub fn intersect(&self, other: &Rect) -> Rect {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left as i64 || bottom <= top as i64 {
            return Rect::new(left, top, 0, 0);
        }
        Rect::new(
            left,
            top,
            (right - left as i64) as i32,
            (bottom - top as i64) as i32,
        )
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        !self.intersect(other).is_empty()
    }

    /// Whether all of `other` is inside.
    pub fn contains_rect(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    /// Whether the point is on one of its pixels.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        !self.is_empty()
            && x >= self.x as f32
            && y >= self.y as f32
            && x < self.right() as f32
            && y < self.bottom() as f32
    }

    pub fn moved(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            self.x.saturating_add(dx),
            self.y.saturating_add(dy),
            self.width,
            self.height,
        )
    }
}

/// One step of an element's path from its top-level window: the element's
/// control type, and its position among its parent's children (from 0), in
/// UI Automation's control view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub control_type: i32,
    pub index: u32,
}

/// What finds a window again, never its title: the file name of the
/// program that owns it, its window class, and its DPI when it was walked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowIdentity {
    pub process: String,
    pub class: String,
    pub dpi: u32,
}

/// A top-level window on screen when the capture was taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// Its visible frame at the grab.
    pub frame: Rect,
    /// Set only for a window that was walked; the others are kept for
    /// where they are, as what covers the walked ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<WindowIdentity>,
}

/// A UI element as it was at the grab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Element {
    /// The window it is in, an index into [`Snapshot::windows`].
    pub window: usize,
    /// Where it was, cut to its ancestors' bounds and its window's frame.
    pub bounds: Rect,
    /// Its UI Automation control type id (`UIA_ButtonControlTypeId` is
    /// 50000). A number, so safe to log.
    pub control_type: i32,
    /// How to reach it from its top-level window; empty for the window's
    /// own element. Its depth is the path's length.
    pub path: Vec<Step>,
    #[serde(default)]
    pub offscreen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Private>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<Private>,
}

impl Element {
    pub fn depth(&self) -> usize {
        self.path.len()
    }

    fn forget_names(&mut self) {
        self.name = None;
        self.automation_id = None;
    }
}

/// One element as a walk reads it, before its path and cut bounds are
/// worked out (see [`Snapshot::add_tree`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// Its parent: the index of a node before it. `None` for the window's
    /// own element, which comes first.
    pub parent: Option<usize>,
    pub control_type: i32,
    /// Its bounds as the app gives them.
    pub bounds: Rect,
    pub offscreen: bool,
    pub name: Option<Private>,
    pub automation_id: Option<Private>,
}

/// The windows and elements known at a capture, front to back.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    /// Where (0, 0) of these coordinates was on the virtual desktop: (0, 0)
    /// for a fresh walk, the image's top left corner once kept with it.
    pub origin: (i32, i32),
    /// The windows on screen at the grab, front to back.
    pub windows: Vec<Window>,
    pub elements: Vec<Element>,
}

/// UI Automation control type ids an anchor may be: controls and the
/// things they hold. Panes, windows, custom elements, title bars, scroll
/// bars, separators and tooltips are left out: they are frames around the
/// content, or come and go.
pub const ANCHOR_TYPES: &[i32] = &[
    50000, // Button
    50001, // Calendar
    50002, // CheckBox
    50003, // ComboBox
    50004, // Edit
    50005, // Hyperlink
    50006, // Image
    50007, // ListItem
    50008, // List
    50009, // Menu
    50010, // MenuBar
    50011, // MenuItem
    50012, // ProgressBar
    50013, // RadioButton
    50015, // Slider
    50016, // Spinner
    50017, // StatusBar
    50018, // Tab
    50019, // TabItem
    50020, // Text
    50021, // ToolBar
    50023, // Tree
    50024, // TreeItem
    50026, // Group
    50028, // DataGrid
    50029, // DataItem
    50030, // Document
    50031, // SplitButton
    50034, // Header
    50035, // HeaderItem
    50036, // Table
];

/// The rectangle a mark is matched against, or the point it anchors at.
enum Target {
    Point(f32, f32),
    Area(f32, f32, f32, f32),
}

/// What a mark anchors by: the head of an arrow and the centre of a step
/// marker; the shape of a rectangle, ellipse or highlight. Text, Pencil,
/// Line, Measurement and Spotlight move with the region, and Pixelate and
/// Redact stay where they were relative to it.
fn target(annotation: &Annotation) -> Option<Target> {
    let area = |x: f32, y: f32, w: f32, h: f32| {
        let (x0, x1) = (x.min(x + w), x.max(x + w));
        let (y0, y1) = (y.min(y + h), y.max(y + h));
        Target::Area(x0, y0, x1 - x0, y1 - y0)
    };
    Some(match annotation {
        Annotation::Arrow { end, .. } => Target::Point(end.x, end.y),
        Annotation::StepMarker { position, .. } => Target::Point(position.x, position.y),
        Annotation::Rectangle { top_left, size, .. }
        | Annotation::RoundedRect { top_left, size, .. }
        | Annotation::Highlight { top_left, size, .. } => {
            area(top_left.x, top_left.y, size.width, size.height)
        }
        // Drawn around an element, an ellipse's inscribed rectangle is the
        // element's.
        Annotation::Ellipse {
            center,
            radius_x,
            radius_y,
            ..
        } => {
            let (hw, hh) = (
                radius_x.abs() * std::f32::consts::FRAC_1_SQRT_2,
                radius_y.abs() * std::f32::consts::FRAC_1_SQRT_2,
            );
            area(center.x - hw, center.y - hh, hw * 2.0, hh * 2.0)
        }
        Annotation::Text { .. }
        | Annotation::Pencil { .. }
        | Annotation::Line { .. }
        | Annotation::Measurement { .. }
        | Annotation::Spotlight { .. }
        | Annotation::Pixelate { .. }
        | Annotation::Redact { .. } => return None,
    })
}

/// The area two rectangles share over the area they cover together.
fn overlap((ax, ay, aw, ah): (f32, f32, f32, f32), b: &Rect) -> f32 {
    let (bx, by, bw, bh) = (b.x as f32, b.y as f32, b.width as f32, b.height as f32);
    let w = (ax + aw).min(bx + bw) - ax.max(bx);
    let h = (ay + ah).min(by + bh) - ay.max(by);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let shared = w * h;
    let union = aw * ah + bw * bh - shared;
    if union <= 0.0 {
        0.0
    } else {
        shared / union
    }
}

impl Snapshot {
    /// The windows on screen at a grab, front to back, with nothing walked
    /// yet; coordinates are the virtual desktop's.
    pub fn of_windows(frames: impl IntoIterator<Item = Rect>) -> Self {
        Self {
            origin: (0, 0),
            windows: frames
                .into_iter()
                .map(|frame| Window {
                    frame,
                    identity: None,
                })
                .collect(),
            elements: Vec::new(),
        }
    }

    /// Add what a walk read of window `window`: its identity, and its
    /// elements as a tree, each node after its parent. Each element's path
    /// is worked out from the tree, and its bounds are cut to its
    /// ancestors' and the window's frame; elements left with no area are
    /// not kept. Past [`MAX_ELEMENTS`] in all, the rest are left out.
    /// Returns how many were kept.
    pub fn add_tree(&mut self, window: usize, identity: WindowIdentity, nodes: Vec<Node>) -> usize {
        let Some(frame) = self.windows.get(window).map(|w| w.frame) else {
            return 0;
        };
        self.windows[window].identity = Some(identity);
        let mut paths: Vec<Option<Vec<Step>>> = Vec::with_capacity(nodes.len());
        let mut clipped: Vec<Rect> = Vec::with_capacity(nodes.len());
        let mut children: Vec<u32> = vec![0; nodes.len()];
        let mut kept = 0;
        for (i, node) in nodes.into_iter().enumerate() {
            let parent = node.parent.filter(|&p| p < i && paths[p].is_some());
            let (path, outer) = match parent {
                Some(p) => {
                    let mut path = paths[p].clone().unwrap_or_default();
                    path.push(Step {
                        control_type: node.control_type,
                        index: children[p],
                    });
                    children[p] += 1;
                    (Some(path), clipped[p])
                }
                // Only the first node is the window's own element; any
                // other without a known parent is out of the tree.
                None if i == 0 => (Some(Vec::new()), frame),
                None => (None, Rect::default()),
            };
            let bounds = node.bounds.intersect(&outer);
            clipped.push(bounds);
            if let Some(path) = &path {
                if !bounds.is_empty() && self.elements.len() < MAX_ELEMENTS {
                    self.elements.push(Element {
                        window,
                        bounds,
                        control_type: node.control_type,
                        path: path.clone(),
                        offscreen: node.offscreen,
                        name: node.name,
                        automation_id: node.automation_id,
                    });
                    kept += 1;
                }
            }
            paths.push(path);
        }
        kept
    }

    /// Forget what was read of window `window`: something in it changed
    /// while it was walked. The window stays, as what covers others.
    pub fn drop_window(&mut self, window: usize) {
        self.elements.retain(|e| e.window != window);
    }

    /// The front-most window at a point.
    fn window_at(&self, x: f32, y: f32) -> Option<usize> {
        self.windows.iter().position(|w| w.frame.contains(x, y))
    }

    /// Whether element `i` could be an anchor at all.
    fn qualifies(&self, i: usize) -> bool {
        let e = &self.elements[i];
        !e.offscreen && ANCHOR_TYPES.contains(&e.control_type)
    }

    /// The element at a point: in the front-most window there at the grab,
    /// the deepest one that contains the point (within its ancestors'
    /// bounds), isn't offscreen and has a type from [`ANCHOR_TYPES`]. Two
    /// at the same depth record none.
    pub fn element_at(&self, x: f32, y: f32) -> Option<usize> {
        let window = self.window_at(x, y)?;
        let mut best: Option<(usize, usize)> = None;
        let mut tied = false;
        for (i, e) in self.elements.iter().enumerate() {
            if e.window != window || !e.bounds.contains(x, y) || !self.qualifies(i) {
                continue;
            }
            match best {
                Some((_, depth)) if e.depth() < depth => {}
                Some((_, depth)) if e.depth() == depth => tied = true,
                _ => {
                    best = Some((i, e.depth()));
                    tied = false;
                }
            }
        }
        if tied {
            return None;
        }
        best.map(|(i, _)| i)
    }

    /// The element whose bounds best match a rectangle (x, y, width,
    /// height), in the front-most window at its centre, at least
    /// [`MATCH_THRESHOLD`] alike. Of an element and its descendants that
    /// match equally, the deepest; two others that match equally record
    /// none.
    pub fn best_match(&self, (x, y, w, h): (f32, f32, f32, f32)) -> Option<usize> {
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let window = self.window_at(x + w / 2.0, y + h / 2.0)?;
        let scored: Vec<(usize, f32)> = (0..self.elements.len())
            .filter(|&i| self.elements[i].window == window && self.qualifies(i))
            .map(|i| (i, overlap((x, y, w, h), &self.elements[i].bounds)))
            .filter(|&(_, s)| s >= MATCH_THRESHOLD)
            .collect();
        let top = scored.iter().map(|&(_, s)| s).fold(f32::MIN, f32::max);
        let best: Vec<usize> = scored
            .iter()
            .filter(|&&(_, s)| s >= top - 1e-6)
            .map(|&(i, _)| i)
            .collect();
        let deepest = *best.iter().max_by_key(|&&i| self.elements[i].depth())?;
        // Every other one must be an ancestor of the deepest.
        let path = &self.elements[deepest].path;
        best.iter()
            .all(|&i| path.starts_with(&self.elements[i].path))
            .then_some(deepest)
    }

    /// The element a mark anchors to, if any (see [`target`]).
    pub fn anchor_of(&self, annotation: &Annotation) -> Option<usize> {
        match target(annotation)? {
            Target::Point(x, y) => self.element_at(x, y),
            Target::Area(x, y, w, h) => self.best_match((x, y, w, h)),
        }
    }

    /// Which element each mark anchors to: what the marks of a capture
    /// point at, worked out again at every save.
    pub fn resolve(&self, annotations: &[Annotation]) -> Vec<Option<usize>> {
        annotations.iter().map(|a| self.anchor_of(a)).collect()
    }

    /// The same snapshot with (x, y) as its (0, 0): from screen to image
    /// coordinates, or from an image to a crop of it.
    pub fn relative_to(mut self, x: i32, y: i32) -> Snapshot {
        for w in &mut self.windows {
            w.frame = w.frame.moved(-x, -y);
        }
        for e in &mut self.elements {
            e.bounds = e.bounds.moved(-x, -y);
        }
        self.origin = (
            self.origin.0.saturating_add(x),
            self.origin.1.saturating_add(y),
        );
        self
    }

    /// Only what an image `width` x `height` at (0, 0) shows: the elements
    /// that reach into it, cut to it, of which those it cuts through keep
    /// no name or AutomationId (their name may come from what was cut
    /// away), and the windows that reach into it or hold a kept element.
    /// Window frames are kept whole: the image is placed by them.
    pub fn within(self, width: u32, height: u32) -> Snapshot {
        let image = Rect::new(0, 0, width as i32, height as i32);
        let mut elements: Vec<Element> = self
            .elements
            .into_iter()
            .filter(|e| e.bounds.intersects(&image))
            .collect();
        for e in &mut elements {
            if !image.contains_rect(&e.bounds) {
                e.forget_names();
                e.bounds = e.bounds.intersect(&image);
            }
        }
        let keep: Vec<bool> = self
            .windows
            .iter()
            .enumerate()
            .map(|(i, w)| w.frame.intersects(&image) || elements.iter().any(|e| e.window == i))
            .collect();
        reindex(self.origin, self.windows, elements, &keep, &keep)
    }

    /// The same, without any element's name or AutomationId.
    pub fn without_names(mut self) -> Snapshot {
        for e in &mut self.elements {
            e.forget_names();
        }
        self
    }

    /// The window that holds most of an image `width` x `height` at (0,
    /// 0), if one walked window holds more than half of it.
    fn region_window(&self, width: u32, height: u32) -> Option<usize> {
        let image = Rect::new(0, 0, width as i32, height as i32);
        let (i, shared) = self
            .windows
            .iter()
            .enumerate()
            .filter(|(_, w)| w.identity.is_some())
            .map(|(i, w)| (i, w.frame.intersect(&image).area()))
            // The front one of two alike.
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))?;
        (shared * 2 > image.area()).then_some(i)
    }

    /// Where an image `width` x `height` at (0, 0) was: relative to the
    /// frame of the window that holds most of it, or else to the screen.
    pub fn region(&self, width: u32, height: u32) -> Region {
        let (w, h) = (width as i32, height as i32);
        match self.region_window(width, height) {
            Some(i) => {
                let frame = self.windows[i].frame;
                Region {
                    window: Some(i),
                    rect: Rect::new(-frame.x, -frame.y, w, h),
                }
            }
            None => Region {
                window: None,
                rect: Rect::new(self.origin.0, self.origin.1, w, h),
            },
        }
    }

    /// What History keeps of the snapshot of an image `width` x `height`
    /// marked with `annotations`: the elements the marks anchor to, the
    /// windows they are in and the one that holds most of the image, the
    /// windows in front of those (where they were, and nothing else), and
    /// where the image was. Resolving the marks against what is kept gives
    /// the same elements as against the whole snapshot.
    pub fn anchored(&self, annotations: &[Annotation], width: u32, height: u32) -> Anchors {
        let mut wanted: Vec<usize> = self.resolve(annotations).into_iter().flatten().collect();
        wanted.sort_unstable();
        wanted.dedup();
        let region_window = self.region_window(width, height);
        let mut named = vec![false; self.windows.len()];
        // A window index out of range (a markup file edited by hand) names
        // nothing.
        for i in wanted
            .iter()
            .map(|&i| self.elements[i].window)
            .chain(region_window)
        {
            if let Some(n) = named.get_mut(i) {
                *n = true;
            }
        }
        let image = Rect::new(0, 0, width as i32, height as i32);
        let last = named.iter().rposition(|&n| n);
        let keep: Vec<bool> = self
            .windows
            .iter()
            .enumerate()
            .map(|(i, w)| named[i] || (last.is_some_and(|l| i < l) && w.frame.intersects(&image)))
            .collect();
        let elements = wanted.iter().map(|&i| self.elements[i].clone()).collect();
        let kept = reindex(self.origin, self.windows.clone(), elements, &keep, &named);
        let region = kept.region(width, height);
        Anchors {
            region,
            snapshot: kept,
        }
    }
}

/// `windows` with only those `keep` says, and identity only where `named`
/// says; elements pointed at the windows' new places.
fn reindex(
    origin: (i32, i32),
    windows: Vec<Window>,
    mut elements: Vec<Element>,
    keep: &[bool],
    named: &[bool],
) -> Snapshot {
    let mut new_index = vec![usize::MAX; windows.len()];
    let mut kept = Vec::new();
    for (i, mut w) in windows.into_iter().enumerate() {
        if keep[i] {
            new_index[i] = kept.len();
            if !named[i] {
                w.identity = None;
            }
            kept.push(w);
        }
    }
    elements.retain(|e| new_index.get(e.window).is_some_and(|&n| n != usize::MAX));
    for e in &mut elements {
        e.window = new_index[e.window];
    }
    Snapshot {
        origin,
        windows: kept,
        elements,
    }
}

/// Where a capture was: relative to the frame of the window that holds
/// most of it (`window`, an index into the windows kept with it), or to
/// the virtual desktop when none does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub window: Option<usize>,
    #[serde(flatten)]
    pub rect: Rect,
}

/// The anchored elements History keeps with a capture's markup, in the
/// image's coordinates. Written as the markup's `anchors` field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchors {
    pub region: Region,
    #[serde(flatten)]
    pub snapshot: Snapshot,
}

/// The windows to walk for a capture: the window under the pointer and the
/// foreground window, front to back, as indices into `windows` (front to
/// back). Screen Mark's own windows are never walked.
pub fn walk_targets(
    windows: &[crate::window_detect::DetectedWindow],
    pointer: Option<(i32, i32)>,
    foreground: isize,
) -> Vec<usize> {
    let under = pointer.and_then(|(x, y)| crate::window_detect::window_at_point(windows, x, y));
    let front = windows
        .iter()
        .position(|w| foreground != 0 && w.handle == foreground && !w.is_own());
    let mut targets: Vec<usize> = under.into_iter().chain(front).collect();
    targets.sort_unstable();
    targets.dedup();
    targets
}

/// A snapshot on its way from the walk thread. Dropping it tells the walk
/// to stop.
pub struct PendingSnapshot {
    rx: mpsc::Receiver<Option<Snapshot>>,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
}

/// Where a walk sends its snapshot (see [`PendingSnapshot::channel`]).
pub struct SnapshotSender {
    tx: mpsc::Sender<Option<Snapshot>>,
    cancelled: Arc<AtomicBool>,
}

impl SnapshotSender {
    /// Send what the walk found; `None` when it was skipped or failed.
    pub fn send(self, snapshot: Option<Snapshot>) {
        let _ = self.tx.send(snapshot);
    }

    /// Nobody wants it any more: the capture was closed or cancelled.
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

impl PendingSnapshot {
    /// A walk's two ends: what it sends to, and what waits for it until
    /// `deadline`.
    pub fn channel(deadline: Instant) -> (SnapshotSender, PendingSnapshot) {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        (
            SnapshotSender {
                tx,
                cancelled: Arc::clone(&cancelled),
            },
            PendingSnapshot {
                rx,
                deadline,
                cancelled,
            },
        )
    }

    /// When it is given up on.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// The snapshot, waiting for it until its deadline. `None` when it
    /// didn't come in time, was skipped or failed. Never on the UI thread.
    pub fn wait(self) -> Option<Snapshot> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        self.rx.recv_timeout(left).ok().flatten()
    }
}

impl Drop for PendingSnapshot {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for PendingSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingSnapshot")
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// Where the overlay's UI elements come from.
#[derive(Debug)]
pub enum Anchoring {
    /// A capture's walk, still on its way, in screen coordinates.
    Walk(PendingSnapshot),
    /// A History capture marked up again: the elements kept with it, in
    /// the image's coordinates.
    Stored(Snapshot),
}
