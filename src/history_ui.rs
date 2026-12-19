//! The History window: thumbnails of the last captures. Click one to copy
//! it again; the buttons along the bottom act on the one clicked last:
//! copy, mark up again, save as, show in folder, delete. While a capture
//! has recorded UI elements (Windows), a row above them takes it again
//! with its marks, or saves it with a recording for `screen-mark reshoot`.
//!
//! `HistoryView` holds the state and draws into a `Pixmap`; it takes clicks
//! (logical pixels) and key presses, and needs no window, so tests can drive
//! it. `HistoryWindow` wraps it with a winit window and a softbuffer surface.
//!
//! Keyboard: the arrow keys move between captures (Tab and Shift+Tab too),
//! Enter or Space copies the focused one, E marks it up, S saves it
//! somewhere, O shows it in its folder, Delete deletes it, R takes it again
//! with its marks, W saves it with a recording, Esc closes.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use tiny_skia::{Color as SkiaColor, Paint, Pixmap, Rect, Transform};
use winit::window::Window;

use crate::access::{Control, Request, Role, Snapshot};
use crate::geometry::{Color, Point};
use crate::keys::{Key, KeyPress, Named};
use crate::tools::{measure_text_width, render_text_annotation};

/// Width / height of the history window in LOGICAL pixels (the window is
/// created with LogicalSize and the UI is scaled to the physical surface).
pub const WIN_W: u32 = 600;
pub const WIN_H: u32 = 400;

/// Thumbnail grid layout
pub const COLS: usize = 4;
const THUMB_W: u32 = (WIN_W - 2 * PADDING as u32 - (COLS as u32 - 1) * GAP as u32) / COLS as u32;
const THUMB_H: u32 = 80;
const PADDING: f32 = 16.0;
const GAP: f32 = 12.0;
const HEADER_H: f32 = 44.0;
/// The bar of buttons along the bottom.
const FOOTER_H: f32 = 48.0;
/// Where the thumbnails stop.
const FOOTER_TOP: f32 = WIN_H as f32 - FOOTER_H;
const BUTTON_H: f32 = 28.0;
const BUTTON_GAP: f32 = 8.0;
/// How much higher the footer reaches while the Retake row shows.
const RETAKE_ROW: f32 = BUTTON_H + BUTTON_GAP;

/// The "Clear All" button in the header: (x, y, w, h).
const CLEAR_RECT: (f32, f32, f32, f32) = (WIN_W as f32 - PADDING - 80.0, 10.0, 80.0, 24.0);

/// A capture in the window: its file, and its thumbnail once decoded.
struct Thumbnail {
    path: PathBuf,
    picture: Picture,
    /// Its annotations were kept, so marking it up can change them.
    editable: bool,
    /// The UI elements its marks point at were kept with them, so Retake
    /// with marks can take it again. Read on the worker thread.
    anchors: bool,
}

/// A thumbnail's picture. Thumbnails are decoded on a worker thread
/// (`HistoryView::new`), so the window opens at once.
enum Picture {
    /// Not decoded yet.
    Loading,
    /// RGBA8 pixels, `width` x `height`.
    Ready {
        pixels: Vec<u8>,
        width: u32,
        height: u32,
    },
    /// The file couldn't be decoded: a placeholder says so.
    Broken,
}

/// What the worker sends: which captures have recorded UI elements (first,
/// all at once), then each thumbnail as it is decoded.
enum Loaded {
    Anchors(Vec<PathBuf>),
    Picture(Decoded),
}

/// A decoded thumbnail, sent from the worker: the file, and its pixels,
/// width and height, or `None` when it couldn't be decoded.
type Decoded = (PathBuf, Option<(Vec<u8>, u32, u32)>);

/// The buttons along the bottom, which act on the current capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Copy,
    Edit,
    SaveAs,
    Show,
    Delete,
    /// Take it again with its marks (the row above, shown while a capture
    /// has recorded UI elements).
    Retake,
    /// Save it somewhere with a recording beside it, for reshoot.
    SaveRecording,
}

impl Act {
    /// The row along the bottom.
    pub const ALL: [Act; 5] = [Act::Copy, Act::Edit, Act::SaveAs, Act::Show, Act::Delete];
    /// The row above it, while a capture has recorded UI elements.
    pub const RETAKE: [Act; 2] = [Act::Retake, Act::SaveRecording];

    fn label(self) -> &'static str {
        match self {
            Act::Copy => "Copy",
            Act::Edit => "Mark up",
            Act::SaveAs => "Save as...",
            Act::Show => "Show in folder",
            Act::Delete => "Delete",
            Act::Retake => "Retake with marks",
            Act::SaveRecording => "Save with recording...",
        }
    }

    /// What a screen reader says the button does, for capture `n`.
    fn spoken(self, n: usize) -> String {
        match self {
            Act::Copy => format!("Copy capture {n}"),
            Act::Edit => format!("Mark up capture {n} again"),
            Act::SaveAs => format!("Save capture {n} as a file"),
            Act::Show => format!("Show capture {n} in its folder"),
            Act::Delete => format!("Delete capture {n} from History"),
            Act::Retake => format!("Take capture {n} again with its marks"),
            Act::SaveRecording => {
                format!("Save capture {n} with a recording for screen-mark reshoot")
            }
        }
    }

    /// Where the button is: (x, y, w, h), in logical pixels. The Retake
    /// row's buttons sit above the others, drawn only while it shows.
    pub fn rect(self) -> (f32, f32, f32, f32) {
        let (row, y): (&[Act], f32) = if Act::RETAKE.contains(&self) {
            (
                &Act::RETAKE,
                FOOTER_TOP + (FOOTER_H - BUTTON_H) / 2.0 - RETAKE_ROW,
            )
        } else {
            (&Act::ALL, FOOTER_TOP + (FOOTER_H - BUTTON_H) / 2.0)
        };
        let mut x = PADDING;
        for &act in row {
            let w = measure_text_width(act.label(), 12.0) + 24.0;
            if act == self {
                return (x, y, w, BUTTON_H);
            }
            x += w + BUTTON_GAP;
        }
        (x, y, 0.0, 0.0)
    }

    /// The letter key that presses it.
    fn letter(self) -> Option<char> {
        match self {
            Act::Edit => Some('e'),
            Act::SaveAs => Some('s'),
            Act::Show => Some('o'),
            Act::Retake => Some('r'),
            Act::SaveRecording => Some('w'),
            Act::Copy | Act::Delete => None,
        }
    }
}

/// What has keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    ClearAll,
    /// A capture, newest first.
    Capture(usize),
    /// A button along the bottom.
    Action(Act),
}

/// What the caller should do after an input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    Redraw,
    Close,
    /// Copy this capture to the clipboard and say so.
    Copy(PathBuf),
    /// Open this capture in the editor.
    Edit(PathBuf),
    /// Ask where to save a copy of this capture, and save it there.
    SaveAs(PathBuf),
    /// Show this capture in the file manager.
    Show(PathBuf),
    /// Take this capture again with its marks (Retake with marks).
    Retake(PathBuf),
    /// Ask where to save a copy of this capture, and save its recording
    /// for `screen-mark reshoot` beside it.
    SaveRecording(PathBuf),
}

/// All History state, no window.
pub struct HistoryView {
    thumbnails: Vec<Thumbnail>,
    /// What the worker has read, waiting for `receive_thumbnails`.
    decoded: Option<Receiver<Loaded>>,
    hovered: Option<usize>,
    hover_clear: bool,
    cursor: (f32, f32),
    /// Vertical scroll offset in logical pixels (0 = top).
    scroll_offset: f32,
    focus: Option<Focus>,
    /// Draw the focus ring. Set by the keyboard, cleared by the mouse.
    focus_ring: bool,
    /// The capture the buttons along the bottom act on: the one clicked or
    /// focused last.
    current: Option<usize>,
    hover_action: Option<Act>,
}

impl Default for HistoryView {
    fn default() -> Self {
        Self::new()
    }
}

impl HistoryView {
    /// The captures in the history folder, newest first. Their thumbnails
    /// are decoded on a worker thread, and shown once `receive_thumbnails`
    /// takes them in.
    pub fn new() -> Self {
        Self::loading(|| {})
    }

    /// Like `new`, calling `wake` each time a thumbnail is decoded, so the
    /// event loop can take it in (`receive_thumbnails`) and redraw.
    pub fn loading(wake: impl Fn() + Send + 'static) -> Self {
        let paths = crate::history::list_history();
        let thumbnails = paths
            .iter()
            .map(|path| Thumbnail {
                editable: crate::history::has_markup(path),
                anchors: false,
                path: path.clone(),
                picture: Picture::Loading,
            })
            .collect();
        let (tx, rx) = channel();
        let started = std::thread::Builder::new()
            .name("history-thumbnails".into())
            .spawn(move || {
                // Which can be taken again first, so the Retake row shows
                // once, with the first thumbnail (whose wake takes both in).
                if crate::retake::unavailable().is_none() {
                    let anchored = paths
                        .iter()
                        .filter(|p| crate::history::has_anchors(p))
                        .cloned()
                        .collect();
                    if tx.send(Loaded::Anchors(anchored)).is_err() {
                        return;
                    }
                }
                for path in paths {
                    let thumb = thumbnail_of(&path);
                    if tx.send(Loaded::Picture((path, thumb))).is_err() {
                        return; // the window is closed
                    }
                    wake();
                }
            });
        if let Err(e) = started {
            tracing::error!("Couldn't start decoding History thumbnails: {e}");
        }
        Self {
            thumbnails,
            decoded: Some(rx),
            hovered: None,
            hover_clear: false,
            cursor: (-1.0, -1.0),
            scroll_offset: 0.0,
            focus: None,
            focus_ring: false,
            current: None,
            hover_action: None,
        }
    }

    /// The capture the buttons act on, newest first.
    pub fn current(&self) -> Option<usize> {
        self.current.filter(|i| *i < self.thumbnails.len())
    }

    /// How many captures are shown.
    pub fn len(&self) -> usize {
        self.thumbnails.len()
    }

    pub fn is_empty(&self) -> bool {
        self.thumbnails.is_empty()
    }

    /// Take in the thumbnails decoded since the last call. True when one
    /// arrived, so the window redraws.
    pub fn receive_thumbnails(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(rx) = &self.decoded else {
            return false;
        };
        let mut arrived = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(decoded) => arrived.push(decoded),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.decoded = None;
                    break;
                }
            }
        }
        let changed = !arrived.is_empty();
        for decoded in arrived {
            self.place(decoded);
        }
        changed
    }

    /// Wait until every thumbnail is decoded, and take them all in.
    pub fn wait_for_thumbnails(&mut self) {
        if let Some(rx) = self.decoded.take() {
            for decoded in rx.iter() {
                self.place(decoded);
            }
        }
    }

    fn place(&mut self, loaded: Loaded) {
        let (path, thumb) = match loaded {
            Loaded::Anchors(anchored) => {
                for t in &mut self.thumbnails {
                    t.anchors = anchored.contains(&t.path);
                }
                self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
                return;
            }
            Loaded::Picture(decoded) => decoded,
        };
        if let Some(t) = self.thumbnails.iter_mut().find(|t| t.path == path) {
            t.picture = match thumb {
                Some((pixels, width, height)) => Picture::Ready {
                    pixels,
                    width,
                    height,
                },
                None => Picture::Broken,
            };
        }
    }

    /// Whether capture `i` (newest first) couldn't be decoded, and shows a
    /// placeholder instead of its thumbnail.
    pub fn is_broken(&self, i: usize) -> bool {
        matches!(
            self.thumbnails.get(i),
            Some(Thumbnail {
                picture: Picture::Broken,
                ..
            })
        )
    }

    pub fn focus(&self) -> Option<Focus> {
        self.focus
    }

    /// Whether the focus ring is drawn (the keyboard was used last).
    pub fn focus_visible(&self) -> bool {
        self.focus_ring && self.focus.is_some()
    }

    /// Returns (x, y, w, h) of the thumbnail at the given index, in logical
    /// coordinates with the current scroll applied.
    pub fn thumb_rect(&self, idx: usize) -> (f32, f32, f32, f32) {
        let col = idx % COLS;
        let row = idx / COLS;
        let cell_w = THUMB_W as f32 + GAP;
        let cell_h = THUMB_H as f32 + GAP;
        let x = PADDING + col as f32 * cell_w;
        let y = HEADER_H + PADDING + row as f32 * cell_h - self.scroll_offset;
        if let Some(Thumbnail {
            picture: Picture::Ready { width, height, .. },
            ..
        }) = self.thumbnails.get(idx)
        {
            (x, y, *width as f32, *height as f32)
        } else {
            (x, y, THUMB_W as f32, THUMB_H as f32)
        }
    }

    /// The "Clear All" button, shown while there is something to clear.
    pub fn clear_rect(&self) -> Option<(f32, f32, f32, f32)> {
        (!self.thumbnails.is_empty()).then_some(CLEAR_RECT)
    }

    /// Total height of the thumbnail grid content (without scroll).
    fn content_height(&self) -> f32 {
        if self.thumbnails.is_empty() {
            return 0.0;
        }
        let rows = self.thumbnails.len().div_ceil(COLS);
        PADDING + rows as f32 * (THUMB_H as f32 + GAP)
    }

    fn max_scroll(&self) -> f32 {
        (self.content_height() - (self.footer_top() - HEADER_H)).max(0.0)
    }

    /// Whether the Retake row shows: some capture here has recorded UI
    /// elements, on a system where Retake with marks works.
    pub fn retake_shown(&self) -> bool {
        crate::retake::unavailable().is_none() && self.thumbnails.iter().any(|t| t.anchors)
    }

    /// Whether capture `i` (newest first) can be taken again with its
    /// marks.
    pub fn can_retake(&self, i: usize) -> bool {
        self.thumbnails.get(i).is_some_and(|t| t.anchors)
    }

    /// Where the thumbnails stop: higher while the Retake row shows.
    fn footer_top(&self) -> f32 {
        if self.retake_shown() {
            FOOTER_TOP - RETAKE_ROW
        } else {
            FOOTER_TOP
        }
    }

    /// The buttons along the bottom, in reading order: the Retake row
    /// first while it shows.
    fn acts(&self) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.retake_shown() {
            acts.extend(Act::RETAKE);
        }
        acts.extend(Act::ALL);
        acts
    }

    // ───────────── input ─────────────

    /// Scroll by a wheel delta (positive = scroll up). Returns true if moved.
    pub fn scroll(&mut self, delta: f32) -> bool {
        let old = self.scroll_offset;
        self.scroll_offset = (self.scroll_offset - delta * 40.0).clamp(0.0, self.max_scroll());
        (self.scroll_offset - old).abs() > 0.01
    }

    /// The pointer moved (logical pixels). Returns true if what is
    /// highlighted changed.
    pub fn hover(&mut self, x: f32, y: f32) -> bool {
        self.cursor = (x, y);
        let before = (self.hovered, self.hover_clear, self.hover_action);
        self.hover_clear = self.clear_rect().is_some_and(|r| within(r, x, y));
        self.hovered = self.capture_at(x, y);
        self.hover_action = self.action_at(x, y);
        before != (self.hovered, self.hover_clear, self.hover_action)
    }

    fn action_at(&self, x: f32, y: f32) -> Option<Act> {
        if self.thumbnails.is_empty() {
            return None;
        }
        self.acts().into_iter().find(|a| within(a.rect(), x, y))
    }

    fn capture_at(&self, x: f32, y: f32) -> Option<usize> {
        if !(HEADER_H..self.footer_top()).contains(&y) {
            return None;
        }
        (0..self.thumbnails.len()).find(|i| within(self.thumb_rect(*i), x, y))
    }

    /// A left click at (x, y), in logical pixels.
    pub fn click(&mut self, x: f32, y: f32) -> Outcome {
        self.cursor = (x, y);
        // The mouse takes focus with it, without the ring.
        self.focus_ring = false;
        if self.clear_rect().is_some_and(|r| within(r, x, y)) {
            self.focus = Some(Focus::ClearAll);
            return self.press(Focus::ClearAll);
        }
        if let Some(act) = self.action_at(x, y) {
            self.focus = Some(Focus::Action(act));
            return self.press(Focus::Action(act));
        }
        match self.capture_at(x, y) {
            Some(i) => {
                self.focus = Some(Focus::Capture(i));
                self.press(Focus::Capture(i))
            }
            None => Outcome::Nothing,
        }
    }

    /// Do what a control does.
    fn press(&mut self, what: Focus) -> Outcome {
        match what {
            Focus::ClearAll => {
                if self.thumbnails.is_empty() {
                    return Outcome::Nothing;
                }
                let removed = crate::history::clear_history();
                tracing::info!("Cleared {} history entries", removed);
                self.thumbnails.clear();
                self.scroll_offset = 0.0;
                self.hovered = None;
                self.hover_clear = false;
                self.focus = None;
                self.current = None;
                Outcome::Redraw
            }
            Focus::Capture(i) => match self.thumbnails.get(i) {
                Some(thumb) => {
                    self.current = Some(i);
                    Outcome::Copy(thumb.path.clone())
                }
                None => Outcome::Nothing,
            },
            Focus::Action(act) => self.act(act),
        }
    }

    /// What a button along the bottom does, to the current capture.
    pub fn act(&mut self, act: Act) -> Outcome {
        let Some(i) = self.current() else {
            return Outcome::Nothing;
        };
        let path = self.thumbnails[i].path.clone();
        match act {
            Act::Copy => Outcome::Copy(path),
            Act::Edit => Outcome::Edit(path),
            Act::SaveAs => Outcome::SaveAs(path),
            Act::Show => Outcome::Show(path),
            // Only a capture with recorded UI elements can be found again;
            // for any other the buttons are greyed out.
            Act::Retake | Act::SaveRecording if !self.retake_shown() || !self.can_retake(i) => {
                Outcome::Nothing
            }
            Act::Retake => Outcome::Retake(path),
            Act::SaveRecording => Outcome::SaveRecording(path),
            Act::Delete => {
                if let Err(e) = crate::history::delete_entry(&path) {
                    tracing::error!("{e}");
                    return Outcome::Nothing;
                }
                tracing::info!("Deleted {} from History", path.display());
                self.thumbnails.remove(i);
                self.hovered = None;
                if self.thumbnails.is_empty() {
                    self.current = None;
                    self.focus = None;
                    self.scroll_offset = 0.0;
                    return Outcome::Redraw;
                }
                // The next capture takes its place.
                let next = i.min(self.thumbnails.len() - 1);
                self.current = Some(next);
                if self.focus == Some(Focus::Capture(i)) {
                    self.focus = Some(Focus::Capture(next));
                }
                // The Retake row goes with the last capture that had
                // recorded UI elements.
                if matches!(self.focus, Some(Focus::Action(a)) if !self.acts().contains(&a)) {
                    self.focus = Some(Focus::Action(Act::Delete));
                }
                self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
                Outcome::Redraw
            }
        }
    }

    /// A key went down.
    pub fn key(&mut self, press: KeyPress) -> Outcome {
        if !press.pressed {
            return Outcome::Nothing;
        }
        let mods = press.mods;
        if mods.has_command() {
            return Outcome::Nothing;
        }
        let count = self.thumbnails.len();
        // Letters for the buttons, on the capture that has focus (or was
        // clicked last).
        if let Some(Key::Char(c)) = press.key {
            let Some(act) = self.acts().into_iter().find(|a| a.letter() == Some(c)) else {
                return Outcome::Nothing;
            };
            self.focus_ring = true;
            return self.act(act);
        }
        let Some(Key::Named(key)) = press.key else {
            return Outcome::Nothing;
        };
        if key == Named::Escape {
            return Outcome::Close;
        }
        if count == 0 {
            return Outcome::Nothing;
        }
        if key == Named::Delete {
            self.focus_ring = true;
            return self.act(Act::Delete);
        }
        let acts = self.acts();
        let at = |a: Act| acts.iter().position(|x| *x == a).unwrap_or(0);
        let next = match (key, self.focus) {
            (Named::Enter | Named::Space, Some(focus)) => {
                self.focus_ring = true;
                return self.press(focus);
            }
            // Nothing focused yet: any movement key starts at the newest
            // capture (Shift+Tab at the oldest).
            (Named::Tab, None) if mods.shift() => Focus::Capture(count - 1),
            (
                Named::Tab | Named::Right | Named::Left | Named::Down | Named::Up | Named::Home,
                None,
            ) => Focus::Capture(0),
            (Named::End, Some(Focus::Action(_))) => Focus::Action(acts[acts.len() - 1]),
            (Named::Home, Some(Focus::Action(_))) => Focus::Action(acts[0]),
            (Named::End, _) => Focus::Capture(count - 1),
            (Named::Home, _) => Focus::Capture(0),

            // Tab walks everything in reading order: the button at the
            // top, the captures, the buttons along the bottom.
            (Named::Tab, Some(Focus::ClearAll)) if mods.shift() => {
                Focus::Action(acts[acts.len() - 1])
            }
            (Named::Tab, Some(Focus::ClearAll)) => Focus::Capture(0),
            (Named::Tab, Some(Focus::Capture(0))) if mods.shift() => Focus::ClearAll,
            (Named::Tab, Some(Focus::Capture(i))) if mods.shift() => Focus::Capture(i - 1),
            (Named::Tab, Some(Focus::Capture(i))) if i + 1 == count => Focus::Action(acts[0]),
            (Named::Tab, Some(Focus::Capture(i))) => Focus::Capture(i + 1),
            (Named::Tab, Some(Focus::Action(a))) if mods.shift() => match at(a) {
                0 => Focus::Capture(self.current().unwrap_or(count - 1)),
                n => Focus::Action(acts[n - 1]),
            },
            (Named::Tab, Some(Focus::Action(a))) => match acts.get(at(a) + 1) {
                Some(next) => Focus::Action(*next),
                None => Focus::ClearAll,
            },

            // Arrows move on the grid; up from the top row is the button,
            // down from the bottom row the buttons along the bottom.
            (Named::Right, Some(Focus::Capture(i))) => Focus::Capture((i + 1).min(count - 1)),
            (Named::Left, Some(Focus::Capture(i))) => Focus::Capture(i.saturating_sub(1)),
            (Named::Down, Some(Focus::Capture(i))) if i + COLS < count => Focus::Capture(i + COLS),
            (Named::Down, Some(Focus::Capture(_))) => Focus::Action(acts[0]),
            (Named::Up, Some(Focus::Capture(i))) if i >= COLS => Focus::Capture(i - COLS),
            (Named::Up, Some(Focus::Capture(_))) => Focus::ClearAll,
            (Named::Down | Named::Right, Some(Focus::ClearAll)) => Focus::Capture(0),
            (Named::Right, Some(Focus::Action(a))) => {
                Focus::Action(acts[(at(a) + 1).min(acts.len() - 1)])
            }
            (Named::Left, Some(Focus::Action(a))) => Focus::Action(acts[at(a).saturating_sub(1)]),
            (Named::Up, Some(Focus::Action(_))) => {
                Focus::Capture(self.current().unwrap_or(count - 1))
            }
            _ => return Outcome::Nothing,
        };
        if self.focus == Some(next) {
            return Outcome::Nothing;
        }
        self.set_focus(next);
        Outcome::Redraw
    }

    /// Focus a control with the ring showing, scrolling a capture into view.
    /// A focused capture becomes the one the buttons act on.
    pub fn set_focus(&mut self, focus: Focus) {
        self.focus = Some(focus);
        self.focus_ring = true;
        if let Focus::Capture(i) = focus {
            self.current = Some(i);
            let (_, y, _, h) = self.thumb_rect(i);
            let top = HEADER_H + PADDING;
            let bottom = self.footer_top() - PADDING;
            if y < top {
                self.scroll_offset -= top - y;
            } else if y + h > bottom {
                self.scroll_offset += y + h - bottom;
            }
            self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
        }
    }

    // ───────────── for assistive technology ─────────────

    /// Every control, in reading order.
    fn order(&self) -> Vec<Focus> {
        let mut order = Vec::new();
        if !self.thumbnails.is_empty() {
            order.push(Focus::ClearAll);
        }
        order.extend((0..self.thumbnails.len()).map(Focus::Capture));
        if !self.thumbnails.is_empty() {
            order.extend(self.acts().into_iter().map(Focus::Action));
        }
        order
    }

    /// The window as a screen reader should present it.
    pub fn snapshot(&self) -> Snapshot {
        let count = self.thumbnails.len();
        let order = self.order();
        let controls = order
            .iter()
            .map(|focus| match *focus {
                Focus::ClearAll => Control {
                    role: Role::Button,
                    label: "Clear all captures from History".to_string(),
                    checked: None,
                    value: None,
                    rect: Some(CLEAR_RECT),
                },
                Focus::Capture(i) => {
                    let rect = self.thumb_rect(i);
                    let in_view = rect.1 >= HEADER_H && rect.1 + rect.3 <= self.footer_top();
                    Control {
                        role: Role::Button,
                        label: format!(
                            "Capture {} of {count}{}{}{}{}. Copy it again",
                            i + 1,
                            capture_time(&self.thumbnails[i].path)
                                .map(|t| format!(", taken {t}"))
                                .unwrap_or_default(),
                            if self.thumbnails[i].editable {
                                ", its annotations can be changed"
                            } else {
                                ""
                            },
                            if self.retake_shown() && self.can_retake(i) {
                                ", it can be taken again with its marks"
                            } else {
                                ""
                            },
                            if self.is_broken(i) {
                                ", which can't be shown"
                            } else {
                                ""
                            }
                        ),
                        checked: None,
                        value: None,
                        rect: in_view.then_some(rect),
                    }
                }
                Focus::Action(act) => Control {
                    role: Role::Button,
                    label: match self.current() {
                        Some(i) if Act::RETAKE.contains(&act) && !self.can_retake(i) => format!(
                            "{} (capture {} has no recorded UI elements)",
                            act.label(),
                            i + 1
                        ),
                        Some(i) => act.spoken(i + 1),
                        None => format!("{} (pick a capture first)", act.label()),
                    },
                    checked: None,
                    value: None,
                    rect: Some(act.rect()),
                },
            })
            .collect();
        Snapshot {
            title: "Screen Mark History".to_string(),
            controls,
            focus: self.focus.and_then(|f| order.iter().position(|o| *o == f)),
            status: self
                .thumbnails
                .is_empty()
                .then(|| "No captures yet.".to_string()),
        }
    }

    /// Carry out a screen reader's request on control `index` of `snapshot`.
    pub fn request(&mut self, request: Request) -> Outcome {
        let order = self.order();
        match request {
            Request::Press(i) => match order.get(i) {
                Some(focus) => {
                    self.set_focus(*focus);
                    self.press(*focus)
                }
                None => Outcome::Nothing,
            },
            Request::Focus(i) => match order.get(i) {
                Some(focus) => {
                    self.set_focus(*focus);
                    Outcome::Redraw
                }
                None => Outcome::Nothing,
            },
        }
    }

    // ───────────── drawing ─────────────

    /// Draw the whole window at logical size.
    pub fn render(&self) -> Pixmap {
        let mut pixmap = Pixmap::new(WIN_W, WIN_H).expect("history size is non-zero");
        fill_rect_rgb(
            &mut pixmap,
            0.0,
            0.0,
            WIN_W as f32,
            WIN_H as f32,
            crate::theme::bg_1(),
        );
        let ring = |focus: Focus| self.focus_ring && self.focus == Some(focus);

        if self.thumbnails.is_empty() {
            // Empty viewfinder, outside the thumbnail list. It cannot be
            // mistaken for a saved capture and never enters the export.
            let cx = WIN_W as f32 / 2.;
            let cy = (WIN_H as f32 + HEADER_H) / 2. - 36.;
            let edge = crate::theme::selection();
            for x in [cx - 28., cx + 25.] {
                for y in [cy - 20., cy + 17.] {
                    fill_rect_rgb(
                        &mut pixmap,
                        if x < cx { x } else { x - 10. },
                        y,
                        13.,
                        3.,
                        edge,
                    );
                    fill_rect_rgb(
                        &mut pixmap,
                        x,
                        if y < cy { y } else { y - 10. },
                        3.,
                        13.,
                        edge,
                    );
                }
            }
            let target = crate::theme::beacon();
            fill_rect_rgb(&mut pixmap, cx - 8., cy - 1., 16., 2., target);
            fill_rect_rgb(&mut pixmap, cx - 1., cy - 8., 2., 16., target);
            draw_label(
                &mut pixmap,
                (WIN_W as f32 - measure_text_width("No captures yet", 16.)) * 0.5,
                cy + 38.,
                "No captures yet",
                16.,
                crate::theme::text_normal(),
            );
            let hint = "Your last 20 captures appear here when History is on.";
            draw_label(
                &mut pixmap,
                (WIN_W as f32 - measure_text_width(hint, 13.)) * 0.5,
                cy + 65.,
                hint,
                13.,
                crate::theme::text_muted(),
            );
        } else {
            for (i, thumb) in self.thumbnails.iter().enumerate() {
                let (x, y, tw, th) = self.thumb_rect(i);

                // Skip thumbnails fully outside the viewport
                if y + th < HEADER_H || y > WIN_H as f32 {
                    continue;
                }

                // Only the current thumbnail gets the solid Steel edge.
                // The wider Beacon ring follows the keyboard.
                let focused = ring(Focus::Capture(i));
                let (border_color, b) = if focused {
                    (crate::theme::accent(), 4.0)
                } else if self.current() == Some(i) {
                    (crate::theme::selection(), 3.0)
                } else if self.hovered == Some(i) {
                    (crate::theme::text_muted(), 2.0)
                } else {
                    (crate::theme::bg_3(), 2.0)
                };
                fill_rect_rgb(
                    &mut pixmap,
                    x - b,
                    y - b,
                    tw + b * 2.0,
                    th + b * 2.0,
                    border_color,
                );

                match &thumb.picture {
                    // The thumbnail's pixels, clipped against the header line.
                    Picture::Ready {
                        pixels,
                        width,
                        height,
                    } => blit_rgba_clipped(
                        &mut pixmap,
                        x as i32,
                        y as i32,
                        pixels,
                        *width,
                        *height,
                        HEADER_H as i32,
                    ),
                    // A blank cell until it is decoded; one that can't be
                    // says so. The header and footer are drawn over both.
                    picture => {
                        fill_rect_rgb(&mut pixmap, x, y, tw, th, crate::theme::bg_2());
                        if matches!(picture, Picture::Broken) {
                            let label = "Can't show";
                            draw_label(
                                &mut pixmap,
                                x + (tw - measure_text_width(label, 12.0)) / 2.0,
                                y + (th - 14.0) / 2.0,
                                label,
                                12.0,
                                crate::theme::text_muted(),
                            );
                        }
                    }
                }
            }

            // Scrollbar indicator when the content overflows
            let max_scroll = self.max_scroll();
            if max_scroll > 0.0 {
                let viewport_h = self.footer_top() - HEADER_H;
                let track_h = viewport_h - 8.0;
                let knob_h = (viewport_h / self.content_height() * track_h).max(24.0);
                let knob_y =
                    HEADER_H + 4.0 + (self.scroll_offset / max_scroll) * (track_h - knob_h);
                fill_rect_rgb(
                    &mut pixmap,
                    WIN_W as f32 - 6.0,
                    knob_y,
                    3.0,
                    knob_h,
                    crate::theme::border_strong(),
                );
            }
        }

        // The buttons along the bottom, over any thumbnail scrolled under
        // them.
        if !self.thumbnails.is_empty() {
            let top = self.footer_top();
            fill_rect_rgb(
                &mut pixmap,
                0.0,
                top,
                WIN_W as f32,
                WIN_H as f32 - top,
                crate::theme::bg_1(),
            );
            fill_rect_rgb(
                &mut pixmap,
                PADDING,
                top,
                WIN_W as f32 - PADDING * 2.0,
                1.0,
                crate::theme::bg_3(),
            );
            for act in self.acts() {
                // Greyed out until a capture is picked; the Retake row
                // also for one without recorded UI elements.
                let live = match self.current() {
                    Some(i) => !Act::RETAKE.contains(&act) || self.can_retake(i),
                    None => false,
                };
                let (bx, by, bw, bh) = act.rect();
                if ring(Focus::Action(act)) {
                    fill_rect_rgb(
                        &mut pixmap,
                        bx - 3.0,
                        by - 3.0,
                        bw + 6.0,
                        bh + 6.0,
                        crate::theme::accent(),
                    );
                    fill_rect_rgb(
                        &mut pixmap,
                        bx - 1.0,
                        by - 1.0,
                        bw + 2.0,
                        bh + 2.0,
                        crate::theme::bg_1(),
                    );
                }
                let bg = if live && act == Act::Delete && self.hover_action == Some(act) {
                    crate::theme::bg_2()
                } else if live && self.hover_action == Some(act) {
                    crate::theme::bg_4()
                } else {
                    crate::theme::bg_3()
                };
                fill_rect_rgb(&mut pixmap, bx, by, bw, bh, bg);
                let label = act.label();
                let tw = measure_text_width(label, 12.0);
                let ink = if !live {
                    crate::theme::text_muted()
                } else if act == Act::Delete {
                    crate::theme::red()
                } else {
                    crate::theme::text_normal()
                };
                draw_label(
                    &mut pixmap,
                    bx + (bw - tw) / 2.0,
                    by + 7.0,
                    label,
                    12.0,
                    ink,
                );
            }
            if self.current().is_none() {
                let hint = "Click a capture to pick it";
                let tw = measure_text_width(hint, 12.0);
                let (lx, ly, lw, _) = Act::Delete.rect();
                let x = (WIN_W as f32 - PADDING - tw).max(lx + lw + BUTTON_GAP);
                draw_label(
                    &mut pixmap,
                    x,
                    ly + 7.0,
                    hint,
                    12.0,
                    crate::theme::text_muted(),
                );
            }
        }

        // Header drawn last so scrolled thumbnails never overlap it
        fill_rect_rgb(
            &mut pixmap,
            0.0,
            0.0,
            WIN_W as f32,
            HEADER_H - 3.0,
            crate::theme::bg_1(),
        );
        crate::theme::draw_horizon_rule(&mut pixmap, 0.0, 0.0, WIN_W as f32, 2.0);
        crate::icons::draw_mark(&mut pixmap, PADDING, 9., 26.);
        draw_label(
            &mut pixmap,
            PADDING + 36.,
            13.0,
            "Screen Mark   /   Recent captures",
            16.0,
            crate::theme::text_normal(),
        );
        // Separator
        fill_rect_rgb(
            &mut pixmap,
            PADDING,
            HEADER_H - 4.0,
            WIN_W as f32 - PADDING * 2.0,
            1.0,
            crate::theme::bg_3(),
        );
        // Clear All button
        if let Some((cx, cy, cw, ch)) = self.clear_rect() {
            if ring(Focus::ClearAll) {
                fill_rect_rgb(
                    &mut pixmap,
                    cx - 3.0,
                    cy - 3.0,
                    cw + 6.0,
                    ch + 6.0,
                    crate::theme::accent(),
                );
                fill_rect_rgb(
                    &mut pixmap,
                    cx - 1.0,
                    cy - 1.0,
                    cw + 2.0,
                    ch + 2.0,
                    crate::theme::bg_1(),
                );
            }
            let bg = if self.hover_clear {
                crate::theme::bg_2()
            } else {
                crate::theme::bg_3()
            };
            fill_rect_rgb(&mut pixmap, cx, cy, cw, ch, bg);
            let label = "Clear all";
            let tw = measure_text_width(label, 12.0);
            draw_label(
                &mut pixmap,
                cx + (cw - tw) / 2.0,
                cy + 5.0,
                label,
                12.0,
                crate::theme::red(),
            );
        }
        pixmap
    }
}

/// When a history file was saved, from its name (milliseconds since 1970),
/// as "5 Nov 14:30".
fn capture_time(path: &std::path::Path) -> Option<String> {
    use chrono::TimeZone;
    let millis: i64 = path.file_stem()?.to_str()?.parse().ok()?;
    let when = chrono::Local.timestamp_millis_opt(millis).single()?;
    Some(when.format("%-d %b %H:%M").to_string())
}

fn within((x, y, w, h): (f32, f32, f32, f32), px: f32, py: f32) -> bool {
    px >= x && px <= x + w && py >= y && py <= y + h
}

// ───────────── the window ─────────────

/// `HistoryView` in a real window.
pub struct HistoryWindow {
    pub window: Arc<Window>,
    pub surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    pub view: HistoryView,
    applied_theme: Option<crate::theme::ThemeMode>,
}

impl HistoryWindow {
    /// `wake` wakes the event loop when a thumbnail is decoded (see
    /// `HistoryView::loading`).
    pub fn new(
        window: Arc<Window>,
        surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        crate::theme::apply_window_chrome(&window);
        Self {
            window,
            surface,
            view: HistoryView::loading(wake),
            applied_theme: Some(crate::theme::mode()),
        }
    }

    fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    /// Cursor moved (physical pixels). Returns true to redraw.
    pub fn on_cursor_moved(&mut self, x: f32, y: f32) -> bool {
        let s = self.scale();
        self.view.hover(x / s, y / s)
    }

    /// Left click at the last cursor position.
    pub fn on_click(&mut self) -> Outcome {
        let (x, y) = self.view.cursor;
        self.view.click(x, y)
    }

    /// Draw the view, scaling the logical pixmap to the physical surface
    /// (nearest neighbour) so the window is usable on high-DPI displays.
    pub fn render(&mut self) {
        let mode = crate::theme::mode();
        if self.applied_theme != Some(mode) {
            crate::theme::apply_window_chrome(&self.window);
            self.applied_theme = Some(mode);
        }
        let pixmap = self.view.render();
        let phys = self.window.inner_size();
        let pw = phys.width.max(1);
        let ph = phys.height.max(1);
        if let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(pw), NonZeroU32::new(ph)) {
            if let Err(e) = self.surface.resize(nz_w, nz_h) {
                tracing::error!("History surface resize failed: {e}");
                return;
            }
        }

        if let Ok(mut buffer) = self.surface.buffer_mut() {
            let src = pixmap.data();
            let src_w = WIN_W as usize;
            let src_h = WIN_H as usize;
            for y in 0..ph as usize {
                let sy = (y * src_h / ph as usize).min(src_h - 1);
                for x in 0..pw as usize {
                    let sx = (x * src_w / pw as usize).min(src_w - 1);
                    let si = (sy * src_w + sx) * 4;
                    buffer[y * pw as usize + x] = ((src[si] as u32) << 16)
                        | ((src[si + 1] as u32) << 8)
                        | (src[si + 2] as u32);
                }
            }
            let _ = buffer.present();
        }
    }
}

/// Decode a history file and put it on the clipboard. Returns the popup to
/// show, like any other copy.
pub fn copy_capture(path: &std::path::Path) -> crate::toast::Spec {
    use crate::toast::{Kind, Spec};
    let image = match open_capture(path) {
        Ok(image) => image,
        Err(why) => return Spec::new(Kind::Error, "Couldn't copy", why),
    };
    let (w, h) = image.dimensions();
    let copied = crate::export::copy_to_clipboard(image.as_raw(), w, h);
    crate::actions::describe(None, Some(copied), w, h)
}

/// Ask where to save a copy of a history capture, and save it there.
/// Returns the popup to show; `None` if the dialog was cancelled. Runs on
/// a worker thread (the dialog blocks it). The dialog offers only the
/// formats that can hold the capture; a failed write loses nothing, as
/// the capture is still in History.
///
/// With `sign`, the copy is signed with only its flattened pixels known:
/// the manifest says the marks and the crop weren't recorded. The entry's
/// markup is never read for it; one kept before 3.0 can still hold what a
/// Redact box hid.
pub fn save_capture_as(path: &std::path::Path, sign: bool) -> Option<crate::toast::Spec> {
    use crate::toast::{Kind, Spec};
    let image = match open_capture(path) {
        Ok(image) => image,
        Err(why) => return Some(Spec::new(Kind::Error, "Couldn't save", why)),
    };
    let (w, h) = image.dimensions();
    let thumb = crate::toast::make_thumb(image.as_raw(), w, h, 192, 120);
    let request = sign.then(crate::signing::Request::from_history);
    match crate::export::save_to_file(image.as_raw(), w, h, None, None, request.as_ref()) {
        Ok(Some((saved, signed))) => {
            let spec =
                crate::actions::describe(Some(Ok(PathBuf::from(saved))), None, w, h).thumb(thumb);
            Some(crate::actions::note_signature(spec, &signed))
        }
        Ok(None) => None,
        Err(e) => Some(Spec::new(Kind::Error, "Couldn't save", e)),
    }
}

/// Ask where to save a copy of a history capture, and save it there with
/// its recording beside it (`name.retake.json`), for `screen-mark reshoot`
/// (see `retake::Recording`). Runs on a worker thread, like
/// `save_capture_as`; `None` if the dialog was cancelled.
pub fn save_with_recording(path: &Path, sign: bool) -> Option<crate::toast::Spec> {
    save_with_recording_to(path, sign, |w, h| {
        crate::export::ask_where_to_save(w, h, None, None)
    })
}

/// `save_with_recording`, with `ask` standing for the save dialog: it gets
/// the image's size and gives where to save it.
///
/// The recording is built from what History keeps (`Recording::of`), never
/// from the picture: it holds no pixels, no mark a Redact box covers, and
/// no element names for a capture with a Redact or Pixelate box. Nothing
/// is written when the capture has no recorded UI elements.
pub fn save_with_recording_to(
    path: &Path,
    sign: bool,
    ask: impl FnOnce(u32, u32) -> Option<PathBuf>,
) -> Option<crate::toast::Spec> {
    use crate::toast::{Kind, Spec};
    let refuse = |why: &str| Some(Spec::new(Kind::Error, "Couldn't save a recording", why));
    let editable = match crate::history::load_editable(path) {
        Ok(e) => e,
        Err(why) => return refuse(&why),
    };
    if crate::retake::Recording::of(&editable, path).is_none() {
        return refuse("That capture has no recorded UI elements to find again");
    }
    let image = match open_capture(path) {
        Ok(image) => image,
        Err(why) => return refuse(&why),
    };
    let (w, h) = image.dimensions();
    let target = ask(w, h)?;
    let thumb = crate::toast::make_thumb(image.as_raw(), w, h, 192, 120);
    let request = sign.then(crate::signing::Request::from_history);
    let signed = match crate::export::write_image(&target, image.as_raw(), w, h, request.as_ref()) {
        Ok(signed) => signed,
        Err(e) => return Some(Spec::new(Kind::Error, "Couldn't save", e)),
    };
    let spec = crate::actions::describe(Some(Ok(target.clone())), None, w, h).thumb(thumb);
    let spec = crate::actions::note_signature(spec, &signed);
    let written = crate::retake::Recording::of(&editable, &target)
        .ok_or_else(|| "it has no marks to put back".to_string())
        .and_then(|recording| recording.save_beside(&target));
    match written {
        Ok(recording) => {
            tracing::info!("Saved a capture with its recording for reshoot");
            let name = recording
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut spec = spec;
            spec.detail = format!("{} and {name}", spec.detail);
            Some(spec)
        }
        Err(why) => {
            tracing::error!("Couldn't write a recording: {why}");
            Some(Spec::new(
                Kind::Error,
                "Saved, but not its recording",
                format!("The image is saved; its recording isn't: {why}"),
            ))
        }
    }
}

/// Read a history capture within the size budget. The error is what the
/// popup says.
fn open_capture(path: &std::path::Path) -> Result<image::RgbaImage, String> {
    use crate::budget::ReadError;
    crate::budget::open(path).map_err(|e| {
        tracing::error!("Failed to open history image {}: {e}", path.display());
        match e {
            ReadError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                "That capture is gone from History".to_string()
            }
            ReadError::Format | ReadError::Decode(_) => {
                "That capture is damaged and can't be opened".to_string()
            }
            e => format!("Couldn't open it: {e}"),
        }
    })
}

/// A History thumbnail of the image at `path`: RGBA8 pixels, width and
/// height, at most `THUMB_W` x `THUMB_H`, showing the top of a very tall
/// capture (`toast::thumb_area`). `None` when it can't be decoded.
///
/// A PNG is read row by row and only the rows shown are decoded, so a
/// capture tens of thousands of pixels tall takes the memory of one row.
/// Anything else is read whole, within the size budget: 2.5.1 kept JPEG,
/// WebP and BMP files from the save dialog under a .png name.
pub fn thumbnail_of(path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    png_thumbnail(path).or_else(|| {
        let image = crate::budget::open(path).ok()?;
        let (w, h) = image.dimensions();
        crate::toast::make_thumb(image.as_raw(), w, h, THUMB_W, THUMB_H)
            .map(|t| (t.pixels, t.w, t.h))
    })
}

/// `thumbnail_of` for a PNG that isn't interlaced, averaging each block of
/// the rows shown as they are decoded.
fn png_thumbnail(path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    let file = std::fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (w, h, interlaced) = {
        let info = reader.info();
        (info.width, info.height, info.interlaced)
    };
    if interlaced || w == 0 || h == 0 {
        return None;
    }
    let channels = match reader.output_color_type() {
        (png::ColorType::Grayscale, png::BitDepth::Eight) => 1,
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => 2,
        (png::ColorType::Rgb, png::BitDepth::Eight) => 3,
        (png::ColorType::Rgba, png::BitDepth::Eight) => 4,
        _ => return None,
    };
    let area = crate::toast::thumb_area(w, h, THUMB_W, THUMB_H);
    let (tw, th, rows) = (area.w as usize, area.h as usize, area.rows as usize);
    // Which thumbnail column each pixel of a row adds to.
    let column: Vec<usize> = (0..w as usize).map(|x| x * tw / w as usize).collect();
    let mut sum = vec![0u64; tw * th * 4];
    let mut count = vec![0u64; tw * th];
    for y in 0..rows {
        let row = reader.next_row().ok()??;
        let base = y * th / rows * tw;
        for (px, &tx) in row.data().chunks_exact(channels).zip(&column) {
            let rgba = match *px {
                [l] => [l, l, l, 255],
                [l, a] => [l, l, l, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => return None,
            };
            let cell = base + tx;
            for (s, v) in sum[cell * 4..cell * 4 + 4].iter_mut().zip(rgba) {
                *s += v as u64;
            }
            count[cell] += 1;
        }
    }
    let pixels = sum
        .as_chunks::<4>()
        .0
        .iter()
        .zip(&count)
        .flat_map(|(s, &n)| {
            let n = n.max(1);
            [s[0] / n, s[1] / n, s[2] / n, s[3] / n].map(|v| v as u8)
        })
        .collect();
    Some((pixels, area.w, area.h))
}

// ── Drawing helpers ──

fn fill_rect_rgb(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, (r, g, b): (u8, u8, u8)) {
    let rect = match Rect::from_xywh(x, y, w, h) {
        Some(r) => r,
        None => return,
    };
    let mut paint = Paint::default();
    paint.set_color(SkiaColor::from_rgba8(r, g, b, 255));
    paint.anti_alias = true;
    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
}

fn draw_label(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    text: &str,
    font_size: f32,
    (r, g, b): (u8, u8, u8),
) {
    let color = Color::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0);
    let pos = Point::new(x, y);
    render_text_annotation(pixmap, &pos, text, &color, font_size);
}

/// Blit RGBA pixels onto a pixmap, skipping rows above `min_y` (header clip).
fn blit_rgba_clipped(
    pixmap: &mut Pixmap,
    dst_x: i32,
    dst_y: i32,
    pixels: &[u8],
    w: u32,
    h: u32,
    min_y: i32,
) {
    let pm_w = pixmap.width() as i32;
    let pm_h = pixmap.height() as i32;
    let data = pixmap.data_mut();
    for y in 0..h as i32 {
        let py = dst_y + y;
        if py < min_y || py >= pm_h {
            continue;
        }
        for x in 0..w as i32 {
            let px = dst_x + x;
            if px < 0 || px >= pm_w {
                continue;
            }
            let src_i = ((y * w as i32 + x) * 4) as usize;
            let dst_i = ((py * pm_w + px) * 4) as usize;
            if src_i + 3 < pixels.len() && dst_i + 3 < data.len() {
                // Premultiply alpha for tiny-skia
                let a = pixels[src_i + 3] as u32;
                data[dst_i] = ((pixels[src_i] as u32 * a) / 255) as u8;
                data[dst_i + 1] = ((pixels[src_i + 1] as u32 * a) / 255) as u8;
                data[dst_i + 2] = ((pixels[src_i + 2] as u32 * a) / 255) as u8;
                data[dst_i + 3] = pixels[src_i + 3];
            }
        }
    }
}
