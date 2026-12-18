//! What the capture overlay does with a key press, a mouse move or a click.
//!
//! Everything here works on `OverlayState` and plain values, with no window,
//! so tests can drive the overlay end to end (the way `settings_ui` does for
//! Settings). `main.rs` turns winit events into these calls and carries out
//! the `Outcome`.

use winit::keyboard::{Key as WKey, PhysicalKey};
use winit::window::CursorIcon;

use crate::covered_window::{Refusal, WindowFrame};
use crate::geometry::{Color, Point};
use crate::keys::{self, Key, KeyId, KeyMap, Mods, Named};
use crate::overlay::selection::{HitZone, Selection};
use crate::overlay::text_edit;
use crate::overlay::toolbar::{ButtonAction, Toolbar, BUTTONS};
use crate::state::{OverlayState, Pan};
use crate::tools::{
    annotation_bounding_box, apply_redo, apply_undo, hit_test_annotation, measure_text_block,
    measure_text_width, move_annotation, recolor_annotation, record_undo, resize_annotation,
    text_line_height, Annotation, AnnotationTool, ResizeHandle, ToolKind, UndoAction, TOOL_ORDER,
};
use crate::tools::{annotation_fillable, annotation_style, restyle_annotation, styled_tool};
use crate::view::View;

/// How close, in pixels, a click has to be to a selection edge, a resize
/// handle or an annotation to grab it.
pub const GRAB: f32 = 8.0;

/// What the app should do after the overlay handled an input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    /// Nothing visible changed.
    Nothing,
    /// The overlay changed; draw it again.
    Redraw,
    /// Close the overlay without using the capture.
    Close,
    /// "Copy as soon as a region is drawn": copy straight away, without
    /// the check for secrets (see `hold`), as soon as a region is drawn or
    /// a window picked.
    CopyOnRelease,
    Copy,
    Save,
    Pin,
    Ocr,
    Upload,
    /// Run the `[send] command` on the capture.
    Send,
    /// Start a scrolling capture of the selection.
    Scroll,
    /// Open the colour picker, starting from this preset (a right-click on
    /// its swatch), then call `apply_picked_color`.
    PickColor(usize),
    /// Read the clipboard's text and pass it to `insert_text`.
    Paste,
    /// Put the mouse pointer at this overlay position (an arrow key moved
    /// it by a pixel), then report the move with `on_cursor_moved`.
    MovePointer(Point),
    /// Fetch the picked window's own picture (see `OverlayState::fetching`
    /// and `covered_window`), then hand it to `land_window`.
    FetchWindow,
}

/// One key press, as the overlay sees it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyInput {
    pub mods: Mods,
    /// The key as bindings name it: a letter by what the layout types,
    /// everything else by position (`keys::key_from_winit`).
    pub key: Option<Key>,
    /// The named key the layout says this is (Enter, Esc, an arrow, ...).
    /// The fixed editor keys go by this, so a remapped key still works.
    pub logical: Option<Named>,
    /// The text this press types, if it types any.
    pub text: Option<String>,
    /// The key is held down and the system repeats it.
    pub repeat: bool,
    /// Not pressed now: the system reports a key that was already held
    /// down when the overlay got the keyboard.
    pub synthetic: bool,
}

impl KeyInput {
    pub fn from_winit(logical: &WKey, physical: &PhysicalKey, mods: Mods) -> Self {
        let named = keys::named_from_logical(logical);
        let text = match logical {
            WKey::Character(s) => Some(s.to_string()),
            _ if named == Some(Named::Space) => Some(" ".to_string()),
            _ => None,
        };
        Self {
            mods,
            key: keys::key_from_winit(logical, physical),
            logical: named,
            text,
            ..Self::default()
        }
    }

    /// A named key with no modifiers (tests).
    pub fn named(n: Named) -> Self {
        Self {
            mods: Mods::NONE,
            key: Some(Key::Named(n)),
            logical: Some(n),
            text: (n == Named::Space).then(|| " ".to_string()),
            ..Self::default()
        }
    }

    /// A key that types `s`, with no modifiers (tests).
    pub fn typed(s: &str) -> Self {
        let mut chars = s.chars();
        let key = match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphanumeric() => Some(Key::Char(c.to_ascii_lowercase())),
            _ => None,
        };
        Self {
            mods: Mods::NONE,
            key,
            logical: None,
            text: Some(s.to_string()),
            ..Self::default()
        }
    }

    pub fn with(mut self, mods: Mods) -> Self {
        self.mods = mods;
        self
    }

    /// The same press, repeated by the system while the key is held.
    pub fn repeated(mut self) -> Self {
        self.repeat = true;
        self
    }

    /// The same press, reported for a key that was held down when the
    /// overlay got the keyboard.
    pub fn synthesized(mut self) -> Self {
        self.synthetic = true;
        self
    }

    /// The single character this press types (lowercase), for 2.0-style
    /// tool keys bound to any typed character.
    fn typed_char(&self) -> Option<char> {
        if self.logical.is_some() {
            return None;
        }
        let mut chars = self.text.as_deref()?.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c.to_lowercase().next().unwrap_or(c)),
            _ => None,
        }
    }
}

impl OverlayState {
    // ───────────────────────── keyboard ─────────────────────────

    /// A key went down.
    pub fn on_key(&mut self, input: &KeyInput, keymap: &KeyMap) -> Outcome {
        // A repeat is a key held down since it went down here. On X11 the
        // last overlay can close before a key comes up, and the next press
        // of it then arrives marked as a repeat.
        let mut input = input.clone();
        if let Some(key) = input.key {
            input.repeat &= self.keys_down.contains(&key);
            if !self.keys_down.contains(&key) {
                self.keys_down.push(key);
            }
        }
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        let outcome = self.key_down(&input, keymap);
        self.keep_on_canvas();
        // Picking a window, a key that uses the capture (Enter, Ctrl+C,
        // Ctrl+S, ...) takes the window under the pointer, like a click.
        let uses_capture = matches!(
            outcome,
            Outcome::Copy
                | Outcome::Save
                | Outcome::Pin
                | Outcome::Ocr
                | Outcome::Upload
                | Outcome::Send
        );
        if uses_capture && self.window_pick.is_some() && self.selection.is_some() {
            return self.confirm_window(outcome);
        }
        outcome
    }

    fn key_down(&mut self, input: &KeyInput, keymap: &KeyMap) -> Outcome {
        self.mods = input.mods;
        // Typing a text annotation takes every key.
        if self.text_input_active {
            return self.text_key(input);
        }
        // A key held down, or one that was down when the overlay got the
        // keyboard, never sends the capture anywhere (see `hold`).
        let fresh = !input.repeat && !input.synthetic;
        // The check before a capture leaves: Escape withdraws the waiting
        // action, and while something found holds it, the Redact tool's
        // key covers all of it.
        if (self.hold.is_up() || self.upload_confirmed) && input.logical == Some(Named::Escape) {
            self.withdraw();
            return Outcome::Redraw;
        }
        if self.hold.flags().is_some() && self.redact_key(input, keymap) {
            return if fresh {
                self.redact_flagged()
            } else {
                Outcome::Nothing
            };
        }
        // A run of arrow-key nudges is one undo step; any other key ends it.
        let arrow = arrow_step(input);
        if arrow.is_none() {
            self.nudging = None;
        }

        // The rebindable key map comes first, so a bound Ctrl+Enter or
        // Ctrl+Delete runs its action; unbound Esc / Delete / Enter keep
        // their fixed meaning below.
        let action = input.key.and_then(|k| keymap.editor_action(input.mods, k));
        if let Some(action) = action {
            let output = matches!(
                action,
                KeyId::Copy | KeyId::Save | KeyId::Pin | KeyId::Ocr | KeyId::Upload | KeyId::Send
            );
            if output && !fresh {
                return Outcome::Nothing;
            }
            return match action {
                KeyId::Copy => Outcome::Copy,
                KeyId::Save => Outcome::Save,
                KeyId::Pin => Outcome::Pin,
                KeyId::Ocr => Outcome::Ocr,
                KeyId::Upload => Outcome::Upload,
                KeyId::Send => Outcome::Send,
                KeyId::Scroll => Outcome::Scroll,
                KeyId::Undo | KeyId::Redo => {
                    let changed = if action == KeyId::Undo {
                        apply_undo(
                            &mut self.annotations,
                            &mut self.undo_stack,
                            &mut self.redo_stack,
                        )
                    } else {
                        apply_redo(
                            &mut self.annotations,
                            &mut self.undo_stack,
                            &mut self.redo_stack,
                        )
                    };
                    if changed {
                        self.selected_index = None;
                        self.sync_step_counter();
                        Outcome::Redraw
                    } else {
                        Outcome::Nothing
                    }
                }
                KeyId::SelectAll => {
                    self.selection = Some(Selection {
                        x: 0.0,
                        y: 0.0,
                        width: self.screenshot.width as f32,
                        height: self.screenshot.height as f32,
                    });
                    Outcome::Redraw
                }
                KeyId::ZoomFit => self.zoom_to_fit(),
                KeyId::Zoom100 => self.zoom_to_100(),
                _ => Outcome::Nothing,
            };
        }

        if input.key.is_some_and(|k| keymap.style(input.mods, k))
            || input
                .typed_char()
                .is_some_and(|c| keymap.style(input.mods, Key::Typed(c)))
        {
            return self.cycle_style();
        }

        let tool = input
            .key
            .and_then(|k| keymap.tool(input.mods, k))
            .or_else(|| {
                // 2.0-style tool keys bound to a typed character.
                input
                    .typed_char()
                    .and_then(|c| keymap.tool(input.mods, Key::Typed(c)))
            });
        if let Some(i) = tool {
            return match TOOL_ORDER.get(i) {
                Some(kind) => {
                    self.active_tool = *kind;
                    self.selected_index = None;
                    Outcome::Redraw
                }
                None => Outcome::Nothing,
            };
        }

        match input.logical {
            Some(Named::Escape) => {
                if self.selected_index.is_some() {
                    self.selected_index = None;
                    self.select_drag_start = None;
                    Outcome::Redraw
                } else {
                    Outcome::Close
                }
            }
            Some(Named::Delete | Named::Backspace) => self.delete_selected(),
            // Picking a scrolling capture's area, Enter starts it.
            Some(Named::Enter) if self.selection.is_some() && self.scroll_pick => Outcome::Scroll,
            // Quick copy: the same path as the Copy key and button.
            Some(Named::Enter) if self.selection.is_some() && fresh => Outcome::Copy,
            Some(Named::Enter) if self.selection.is_some() => Outcome::Nothing,
            // Marking up an image, Space held makes a drag move the image.
            // Ctrl+Space and the like are left to the key map.
            Some(Named::Space) if self.editing() && !input.mods.has_command() => {
                let was = std::mem::replace(&mut self.space_held, true);
                if was {
                    Outcome::Nothing
                } else {
                    Outcome::Redraw
                }
            }
            _ => match arrow {
                Some((dx, dy)) => self.nudge(dx, dy, input.mods.ctrl()),
                None => Outcome::Nothing,
            },
        }
    }

    /// Whether `input` is the key that picks the Redact tool.
    fn redact_key(&self, input: &KeyInput, keymap: &KeyMap) -> bool {
        input
            .key
            .and_then(|k| keymap.tool(input.mods, k))
            .or_else(|| {
                input
                    .typed_char()
                    .and_then(|c| keymap.tool(input.mods, Key::Typed(c)))
            })
            .and_then(|i| TOOL_ORDER.get(i))
            == Some(&ToolKind::Redact)
    }

    /// A key came up: its next press is a new one. Letting go of Space also
    /// means the next drag works on the image again. A move already under
    /// way goes on until the button comes up.
    pub fn on_key_up(&mut self, input: &KeyInput) -> Outcome {
        if let Some(key) = input.key {
            self.keys_down.retain(|&k| k != key);
        }
        if self.fetching.is_some() || input.logical != Some(Named::Space) || !self.space_held {
            return Outcome::Nothing;
        }
        self.space_held = false;
        Outcome::Redraw
    }

    /// The overlay lost the keyboard: a key or button let go of elsewhere
    /// never comes back up here, so nothing stays held.
    pub fn on_focus_lost(&mut self) -> Outcome {
        let held = self.space_held || self.panning.is_some();
        self.space_held = false;
        self.keys_down.clear();
        self.panning = None;
        self.zoom_wheel = 0.0;
        // A waiting action, and its prompt, are withdrawn: the press that
        // releases one has to be made with the prompt in front of the user.
        let withdrawn = self.withdraw();
        if held || withdrawn {
            Outcome::Redraw
        } else {
            Outcome::Nothing
        }
    }

    /// An arrow key, for pixel-exact work. In order of what there is to
    /// move: the selected annotation; the region (with Ctrl, its bottom
    /// right corner, which resizes it); and before a region exists, or
    /// while one is being dragged out, the mouse pointer itself. Each
    /// moves by image pixels: zoomed in, a press moves the pointer by
    /// several window pixels.
    fn nudge(&mut self, dx: f32, dy: f32, resize: bool) -> Outcome {
        let selected = self.selected_index.filter(|i| *i < self.annotations.len());
        if let Some(idx) = selected {
            // The first nudge of a run records the undo step.
            if self.nudging != Some((idx, self.undo_stack.len())) {
                let before = self.annotations[idx].clone();
                record_undo(
                    &mut self.undo_stack,
                    &mut self.redo_stack,
                    UndoAction::Modify(idx, before),
                );
                self.nudging = Some((idx, self.undo_stack.len()));
            }
            move_annotation(&mut self.annotations[idx], dx, dy);
            return Outcome::Redraw;
        }

        let (max_w, max_h) = (self.screenshot.width as f32, self.screenshot.height as f32);
        // While a window is being picked the outline follows the pointer,
        // so there it is the pointer that moves.
        let placed = !self.is_selecting && self.window_pick.is_none();
        match &mut self.selection {
            Some(sel) if placed => {
                if resize {
                    sel.width = (sel.width + dx).clamp(3.0, (max_w - sel.x).max(3.0));
                    sel.height = (sel.height + dy).clamp(3.0, (max_h - sel.y).max(3.0));
                } else {
                    sel.x = (sel.x + dx).clamp(0.0, (max_w - sel.width).max(0.0));
                    sel.y = (sel.y + dy).clamp(0.0, (max_h - sel.height).max(0.0));
                }
                Outcome::Redraw
            }
            _ => {
                // An image pixel, but never less than a window pixel: the
                // pointer can't stop between two.
                let step = self.view.zoom.max(1.0);
                let (win_w, win_h) = (self.window.0 as f32, self.window.1 as f32);
                Outcome::MovePointer(Point::new(
                    (self.last_mouse_pos.x + dx * step).clamp(0.0, win_w - 1.0),
                    (self.last_mouse_pos.y + dy * step).clamp(0.0, win_h - 1.0),
                ))
            }
        }
    }

    /// The modifier keys changed. Shift constrains what is being dragged
    /// (see `constrained`), so a drag in progress is redone with the new
    /// state.
    pub fn set_modifiers(&mut self, mods: Mods) -> Outcome {
        let shift_changed = mods.shift() != self.mods.shift();
        self.mods = mods;
        let dragging = self.is_selecting
            || self
                .tool(self.active_tool)
                .is_some_and(|tool| tool.is_drawing());
        if shift_changed && dragging {
            self.on_cursor_moved(self.last_mouse_pos)
        } else {
            Outcome::Nothing
        }
    }

    /// Where a drag from `anchor` to `pos` ends. With Shift held, lines,
    /// arrows and measurements turn in steps of 15 degrees, and boxes,
    /// ellipses and the region itself become squares and circles.
    fn constrained(&self, anchor: Option<Point>, pos: Point, kind: Option<ToolKind>) -> Point {
        let Some(anchor) = anchor.filter(|_| self.mods.shift()) else {
            return pos;
        };
        let (dx, dy) = (pos.x - anchor.x, pos.y - anchor.y);
        match kind {
            Some(ToolKind::Arrow | ToolKind::Line | ToolKind::Measurement) => {
                let step = std::f32::consts::PI / 12.0;
                let angle = (dy.atan2(dx) / step).round() * step;
                let length = dx.hypot(dy);
                Point::new(
                    anchor.x + length * angle.cos(),
                    anchor.y + length * angle.sin(),
                )
            }
            Some(ToolKind::Pencil | ToolKind::Text | ToolKind::StepMarker) => pos,
            // Every other tool drags out a box, as does the region (`None`).
            _ => {
                let side = dx.abs().max(dy.abs());
                Point::new(anchor.x + side.copysign(dx), anchor.y + side.copysign(dy))
            }
        }
    }

    fn delete_selected(&mut self) -> Outcome {
        let Some(idx) = self.selected_index else {
            return Outcome::Nothing;
        };
        if idx >= self.annotations.len() {
            return Outcome::Nothing;
        }
        let removed = self.annotations.remove(idx);
        record_undo(
            &mut self.undo_stack,
            &mut self.redo_stack,
            UndoAction::Delete(idx, removed),
        );
        self.selected_index = None;
        self.sync_step_counter();
        Outcome::Redraw
    }

    // ───────────────────────── text ─────────────────────────

    /// A key while a text annotation is being typed.
    fn text_key(&mut self, input: &KeyInput) -> Outcome {
        let size = self.text_input_font_size;
        let width = move |s: &str| measure_text_width(s, size);
        let moved = |did: bool| {
            if did {
                Outcome::Redraw
            } else {
                Outcome::Nothing
            }
        };
        match input.logical {
            // Enter finishes; Shift+Enter starts a new line.
            Some(Named::Enter) if input.mods.shift() => self.insert_text("\n"),
            Some(Named::Enter) => {
                self.commit_text();
                Outcome::Redraw
            }
            Some(Named::Escape) => {
                self.cancel_text();
                Outcome::Redraw
            }
            Some(Named::Backspace) => moved(text_edit::backspace(
                &mut self.text_input_buffer,
                &mut self.text_caret,
            )),
            Some(Named::Delete) => moved(text_edit::delete(
                &mut self.text_input_buffer,
                &mut self.text_caret,
            )),
            Some(Named::Left) => moved(text_edit::left(
                &self.text_input_buffer,
                &mut self.text_caret,
            )),
            Some(Named::Right) => moved(text_edit::right(
                &self.text_input_buffer,
                &mut self.text_caret,
            )),
            Some(Named::Home) => moved(text_edit::home(
                &self.text_input_buffer,
                &mut self.text_caret,
            )),
            Some(Named::End) => moved(text_edit::end(
                &self.text_input_buffer,
                &mut self.text_caret,
            )),
            Some(Named::Up) => moved(text_edit::vertical(
                &self.text_input_buffer,
                &mut self.text_caret,
                true,
                &width,
            )),
            Some(Named::Down) => moved(text_edit::vertical(
                &self.text_input_buffer,
                &mut self.text_caret,
                false,
                &width,
            )),
            Some(Named::Space) => self.insert_text(" "),
            // Tab, F-keys, PageUp, ...: nothing while typing.
            Some(_) => Outcome::Nothing,
            None => match input.text.as_deref() {
                Some(t) if input.mods.ctrl() && t.eq_ignore_ascii_case("v") => Outcome::Paste,
                // Other Ctrl chords are commands, not text.
                Some(_) if input.mods.ctrl() => Outcome::Nothing,
                Some(t) => self.insert_text(t),
                None => Outcome::Nothing,
            },
        }
    }

    /// Put `text` in at the caret: typed, pasted, or committed by an input
    /// method. Does nothing unless a text annotation is being typed.
    pub fn insert_text(&mut self, text: &str) -> Outcome {
        if !self.text_input_active {
            return Outcome::Nothing;
        }
        self.text_preedit.clear();
        text_edit::insert(&mut self.text_input_buffer, &mut self.text_caret, text);
        Outcome::Redraw
    }

    /// What an input method is composing: shown at the caret, not yet part
    /// of the text. An empty string ends the composition.
    pub fn set_preedit(&mut self, text: &str) -> Outcome {
        if !self.text_input_active || self.text_preedit == text {
            return Outcome::Nothing;
        }
        self.text_preedit = text.to_string();
        Outcome::Redraw
    }

    /// Start typing a new text annotation at `at`.
    fn begin_text(&mut self, at: Point) {
        self.text_input_active = true;
        self.text_input_position = at;
        self.text_input_buffer.clear();
        self.text_caret = 0;
        self.text_preedit.clear();
        self.text_input_font_size = self.text_tool.font_size();
    }

    /// Finish typing: the text becomes an annotation (or replaces the one
    /// being re-edited). Blank text adds nothing, and removes an annotation
    /// that was being re-edited.
    pub fn commit_text(&mut self) {
        if !self.text_input_active {
            return;
        }
        self.text_input_active = false;
        self.text_preedit.clear();
        self.text_caret = 0;
        let text = std::mem::take(&mut self.text_input_buffer);
        let text = text.trim_end().to_string();
        let blank = text.trim().is_empty();
        let annotation = Annotation::Text {
            position: self.text_input_position,
            text,
            color: self.current_color,
            font_size: self.text_input_font_size,
        };
        if let Some((idx, old)) = self.text_edit_origin.take() {
            // Re-edit of an existing annotation: one Modify step (or a
            // Delete when the text was cleared).
            let idx = idx.min(self.annotations.len());
            let action = if blank {
                UndoAction::Delete(idx, old)
            } else {
                self.annotations.insert(idx, annotation);
                UndoAction::Modify(idx, old)
            };
            record_undo(&mut self.undo_stack, &mut self.redo_stack, action);
        } else if !blank {
            self.annotations.push(annotation);
            record_undo(
                &mut self.undo_stack,
                &mut self.redo_stack,
                UndoAction::Add(self.annotations.len() - 1),
            );
        }
    }

    /// Stop typing and drop the text; a re-edited annotation comes back as
    /// it was.
    fn cancel_text(&mut self) {
        if let Some((idx, old)) = self.text_edit_origin.take() {
            let idx = idx.min(self.annotations.len());
            self.annotations.insert(idx, old);
        }
        self.text_input_buffer.clear();
        self.text_preedit.clear();
        self.text_caret = 0;
        self.text_input_active = false;
    }

    /// The text being typed as it should be drawn (with any input-method
    /// composition in place), and the caret's offset in that string.
    pub fn text_for_display(&self) -> (String, usize) {
        let caret = text_edit::snap(&self.text_input_buffer, self.text_caret);
        let mut shown = self.text_input_buffer.clone();
        shown.insert_str(caret, &self.text_preedit);
        (shown, caret + self.text_preedit.len())
    }

    /// Where the caret is on the overlay, as (x, y, height), while typing.
    pub fn text_caret_rect(&self) -> Option<(f32, f32, f32)> {
        if !self.text_input_active {
            return None;
        }
        let size = self.text_input_font_size;
        let (shown, caret) = self.text_for_display();
        let (row, col) = text_edit::line_col(&shown, caret);
        let (start, _) = text_edit::line_range(&shown, caret);
        Some((
            self.text_input_position.x + measure_text_width(&shown[start..start + col], size),
            self.text_input_position.y + row as f32 * text_line_height(size),
            size,
        ))
    }

    /// While typing: is `pos` (image pixels) on the text itself, plus a
    /// small margin?
    fn on_typed_text(&self, pos: Point) -> bool {
        let size = self.text_input_font_size;
        let (w, h) = measure_text_block(&self.text_input_buffer, size);
        let at = self.text_input_position;
        // An empty line still has a caret to click next to.
        let w = w.max(size * 0.5);
        let grab = self.grab();
        pos.x >= at.x - grab && pos.x <= at.x + w + grab && pos.y >= at.y && pos.y <= at.y + h
    }

    // ───────────────────────── mouse ─────────────────────────

    /// The pointer moved to `pos` (overlay window pixels).
    pub fn on_cursor_moved(&mut self, pos: Point) -> Outcome {
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        let outcome = self.cursor_moved(pos);
        self.keep_on_canvas();
        outcome
    }

    fn cursor_moved(&mut self, pos: Point) -> Outcome {
        let prev = self.last_mouse_pos;
        self.last_mouse_pos = pos;

        // Moving the image about: the image follows the pointer.
        if self.panning.is_some() {
            let view = self.view.panned(
                pos.x - prev.x,
                pos.y - prev.y,
                self.image_size(),
                self.window,
            );
            self.set_view(view);
            return Outcome::Redraw;
        }

        // Window capture: select the window under the pointer.
        if let Some(windows) = &self.window_pick {
            let (x_off, y_off) = (self.screenshot.x_offset, self.screenshot.y_offset);
            let hit = self.window_under_pointer().map(|i| windows[i].rect);
            let view = self.view;
            self.selection = hit.map(|(wx, wy, ww, wh)| {
                let corner = view.to_image(Point::new((wx - x_off) as f32, (wy - y_off) as f32));
                Selection {
                    x: corner.x,
                    y: corner.y,
                    width: ww as f32 / view.zoom,
                    height: wh as f32 / view.zoom,
                }
            });
            return Outcome::Redraw;
        }

        // Everything below works on the image under the pointer.
        let at = self.view.to_image(pos);
        if self.is_selecting {
            if let Some(start) = self.drag_start {
                let end = self.constrained(Some(start), self.pixel_at(pos), None);
                self.selection = Some(Selection::from_points(start, end));
            }
        } else if let Some(zone) = self.drag_zone {
            // Whole image pixels, so the region stays on them zoomed in.
            let (now, before) = (self.pixel_at(pos), self.pixel_at(prev));
            let (dx, dy) = (now.x - before.x, now.y - before.y);
            if let Some(sel) = &mut self.selection {
                if zone == HitZone::Inside {
                    sel.move_by(dx, dy);
                } else {
                    sel.resize(zone, dx, dy);
                }
            }
        } else {
            let pos = at;
            match self.active_tool {
                ToolKind::Select => self.drag_selected(pos),
                ToolKind::Eyedropper => self.eyedropper_preview = self.color_at(pos),
                kind => {
                    let end = self.constrained(self.draw_anchor, pos, Some(kind));
                    if let Some(tool) = self.tool_mut(kind) {
                        if tool.is_drawing() {
                            tool.on_mouse_move(end);
                        }
                    }
                }
            }
        }
        // Tooltips, the crosshair and the cursor follow the pointer, so
        // every move is drawn (the app caps the frame rate).
        Outcome::Redraw
    }

    /// Select tool: carry on resizing or moving the selected annotation.
    fn drag_selected(&mut self, pos: Point) {
        let Some(idx) = self.selected_index else {
            return;
        };
        // A resize drag takes priority over a move.
        if let Some(handle) = self.resize_handle {
            if let Some(ann) = self.annotations.get_mut(idx) {
                resize_annotation(ann, handle, pos);
            }
        } else if let Some(from) = self.select_drag_start {
            if let Some(ann) = self.annotations.get_mut(idx) {
                move_annotation(ann, pos.x - from.x, pos.y - from.y);
            }
            self.select_drag_start = Some(pos);
        }
    }

    /// The capture's colour at `pos` (image pixels), if `pos` is on it.
    fn color_at(&self, pos: Point) -> Option<Color> {
        if pos.x < 0.0 || pos.y < 0.0 {
            return self.eyedropper_preview;
        }
        let (px, py) = (pos.x as u32, pos.y as u32);
        if px >= self.screenshot.width || py >= self.screenshot.height {
            return self.eyedropper_preview;
        }
        let i = (py as usize * self.screenshot.width as usize + px as usize) * 4;
        match self.screenshot.pixels.get(i..i + 3) {
            Some(rgb) => Some(Color::new(
                rgb[0] as f32 / 255.0,
                rgb[1] as f32 / 255.0,
                rgb[2] as f32 / 255.0,
                1.0,
            )),
            None => self.eyedropper_preview,
        }
    }

    /// The left button went down at the last pointer position.
    pub fn on_mouse_down(&mut self) -> Outcome {
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        let outcome = self.mouse_down();
        self.keep_on_canvas();
        outcome
    }

    fn mouse_down(&mut self) -> Outcome {
        // Window capture: the click confirms the highlighted window.
        if self.window_pick.is_some() {
            tracing::info!("Window captured");
            if self.selection.is_some() && self.scroll_pick {
                // A scrolling capture grabs the live screen once the
                // overlay closes: a covered window's own picture is no use.
                self.window_pick = None;
                return Outcome::Scroll;
            }
            let then = if self.selection.is_some() && self.finish_on_release {
                Outcome::CopyOnRelease
            } else {
                Outcome::Redraw
            };
            return self.confirm_window(then);
        }

        // Space held: this drag moves the image.
        if self.space_held && self.can_pan() {
            self.panning = Some(Pan::Left);
            return Outcome::Redraw;
        }

        // The toolbar is in the window; everything else is on the image.
        let on_window = self.last_mouse_pos;
        let pos = self.pointer();
        self.nudging = None;

        // Typing: a click on the text moves the caret; a click anywhere
        // else finishes the text first, then does what it would have done.
        if self.text_input_active {
            if self.toolbar_hit(on_window).is_none()
                && self.prompt_hit(on_window).is_none()
                && self.on_typed_text(pos)
            {
                let size = self.text_input_font_size;
                self.text_preedit.clear();
                self.text_caret = text_edit::offset_at_point(
                    &self.text_input_buffer,
                    pos.x - self.text_input_position.x,
                    pos.y - self.text_input_position.y,
                    text_line_height(size),
                    &|s| measure_text_width(s, size),
                );
                return Outcome::Redraw;
            }
            self.commit_text();
        }

        // The prompt of the check before a capture leaves sits over
        // everything: its buttons work, and the rest of it takes the click.
        if let Some(button) = self.prompt_hit(on_window) {
            return match button {
                Some(button) => self.press_prompt(button),
                None => Outcome::Nothing,
            };
        }

        // 1. The toolbar (only there once a selection exists).
        if let Some(button) = self.toolbar_hit(on_window) {
            return self.press_button(button);
        }

        // 2. No selection yet: start one.
        let corner = self.pixel_at(on_window);
        let Some(sel) = self.selection else {
            self.is_selecting = true;
            self.drag_start = Some(corner);
            return Outcome::Redraw;
        };

        // 3. A selection exists.
        match sel.hit_test(pos, self.grab()) {
            Some(HitZone::Inside) => {
                self.press_inside(pos);
                Outcome::Redraw
            }
            Some(zone) => {
                self.drag_zone = Some(zone);
                Outcome::Nothing
            }
            None => {
                // Outside it: drop it and start a new one.
                self.selection = None;
                self.is_selecting = true;
                self.drag_start = Some(corner);
                Outcome::Redraw
            }
        }
    }

    /// What toolbar button `button` (an index into `BUTTONS`) does when
    /// it is clicked, or pressed by a screen reader.
    pub fn press_button(&mut self, button: usize) -> Outcome {
        let action = BUTTONS.get(button).map(|d| d.action);
        // Upload asks for a second click; anything else withdraws it.
        if action != Some(ButtonAction::Upload) {
            self.upload_confirmed = false;
        }
        match action {
            Some(ButtonAction::Tool(kind)) => {
                self.active_tool = kind;
                if kind != ToolKind::Select {
                    self.selected_index = None;
                }
                Outcome::Redraw
            }
            Some(ButtonAction::Color(i)) => match Color::presets().get(i) {
                Some(color) => {
                    self.pick_color(*color, false);
                    Outcome::Redraw
                }
                None => Outcome::Nothing,
            },
            Some(ButtonAction::Style) => self.cycle_style(),
            Some(ButtonAction::Ocr) => Outcome::Ocr,
            Some(ButtonAction::Upload) => Outcome::Upload,
            Some(ButtonAction::Send) => Outcome::Send,
            Some(ButtonAction::Scroll) => Outcome::Scroll,
            Some(ButtonAction::Pin) => Outcome::Pin,
            Some(ButtonAction::Copy) => Outcome::Copy,
            Some(ButtonAction::Save) => Outcome::Save,
            None => Outcome::Nothing,
        }
    }

    /// A press inside the selection: the active tool starts work.
    fn press_inside(&mut self, pos: Point) {
        match self.active_tool {
            ToolKind::Select => self.press_select(pos),
            ToolKind::Text => {
                self.text_tool.on_mouse_down(pos);
                if let Some(at) = self.text_tool.take_pending_position() {
                    self.begin_text(at);
                }
            }
            ToolKind::Eyedropper => {
                if let Some(color) = self.eyedropper_preview {
                    self.set_color_all(color);
                    self.active_tool = ToolKind::Arrow;
                }
            }
            kind => {
                self.draw_anchor = Some(pos);
                if let Some(tool) = self.tool_mut(kind) {
                    tool.on_mouse_down(pos);
                }
            }
        }
    }

    /// Select tool: grab a resize handle, pick an annotation, or re-edit
    /// the text that is already selected.
    fn press_select(&mut self, pos: Point) {
        // The selected annotation's corner handles come first.
        if let Some(idx) = self.selected_index {
            if let Some(handle) = self.handle_at(idx, pos) {
                self.resize_handle = Some(handle);
                self.pre_drag_annotation = Some((idx, self.annotations[idx].clone()));
                return;
            }
        }

        // Otherwise the top-most annotation under the pointer.
        let grab = self.grab();
        let found = self
            .annotations
            .iter()
            .rposition(|a| hit_test_annotation(a, &pos, grab));
        let Some(idx) = found else {
            self.selected_index = None;
            return;
        };

        // A click on a text annotation that is already selected edits it.
        if self.selected_index == Some(idx) {
            if let Annotation::Text {
                position,
                text,
                color,
                font_size,
            } = self.annotations[idx].clone()
            {
                // Take the annotation out and remember it: finishing records
                // ONE Modify undo step; Escape puts it back.
                let removed = self.annotations.remove(idx);
                self.text_edit_origin = Some((idx, removed));
                self.selected_index = None;
                self.text_input_active = true;
                self.text_input_position = position;
                self.text_caret = text.len();
                self.text_input_buffer = text;
                self.text_preedit.clear();
                self.text_input_font_size = font_size;
                self.current_color = color;
                return;
            }
        }

        self.selected_index = Some(idx);
        self.select_drag_start = Some(pos);
        // Snapshot before the move, for undo.
        self.pre_drag_annotation = Some((idx, self.annotations[idx].clone()));
    }

    /// The left button came up at the last pointer position.
    pub fn on_mouse_up(&mut self) -> Outcome {
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        let outcome = self.mouse_up();
        self.keep_on_canvas();
        outcome
    }

    fn mouse_up(&mut self) -> Outcome {
        // The end of a Space+drag that moved the image.
        if self.panning == Some(Pan::Left) {
            self.panning = None;
            return Outcome::Redraw;
        }
        let pos = self.pointer();

        if self.is_selecting {
            self.is_selecting = false;
            let end = self.pixel_at(self.last_mouse_pos);
            // Two window pixels, whatever the zoom.
            let least = 2.0 / self.view.zoom;
            let drawn = self
                .drag_start
                .take()
                .map(|start| {
                    let end = self.constrained(Some(start), end, None);
                    Selection::from_points(start, end)
                })
                .filter(|sel| sel.width > least && sel.height > least);
            // A click, or a drag of a pixel or two, selects nothing.
            self.selection = drawn;
            return if drawn.is_some() && self.scroll_pick {
                // Picking a scrolling capture's area: drawing it starts it.
                Outcome::Scroll
            } else if drawn.is_some() && self.finish_on_release {
                // "Copy as soon as a region is drawn": skip markup, and
                // the check for secrets (it would hold the overlay open).
                Outcome::CopyOnRelease
            } else {
                Outcome::Redraw
            };
        }

        if self.drag_zone.take().is_some() {
            return Outcome::Nothing;
        }

        let annotation = match self.active_tool {
            ToolKind::Select => {
                // One undo step for a move or resize, if anything changed.
                if let Some((idx, before)) = self.pre_drag_annotation.take() {
                    if self.annotations.get(idx).is_some_and(|now| *now != before) {
                        record_undo(
                            &mut self.undo_stack,
                            &mut self.redo_stack,
                            UndoAction::Modify(idx, before),
                        );
                    }
                }
                self.select_drag_start = None;
                self.resize_handle = None;
                None
            }
            kind => {
                let anchor = self.draw_anchor.take();
                let end = self.constrained(anchor, pos, Some(kind));
                self.tool_mut(kind).and_then(|tool| tool.on_mouse_up(end))
            }
        };
        match annotation {
            Some(mut annotation) => {
                restyle_annotation(&mut annotation, self.shape_style);
                self.annotations.push(annotation);
                record_undo(
                    &mut self.undo_stack,
                    &mut self.redo_stack,
                    UndoAction::Add(self.annotations.len() - 1),
                );
                Outcome::Redraw
            }
            None => Outcome::Nothing,
        }
    }

    /// The right button went down: a colour swatch opens the picker;
    /// anywhere else cancels the capture, unless a region is selected.
    pub fn on_right_click(&mut self) -> Outcome {
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        if let Some(button) = self.toolbar_hit(self.last_mouse_pos) {
            if let Some(ButtonAction::Color(i)) = BUTTONS.get(button).map(|d| d.action) {
                return Outcome::PickColor(i);
            }
        }
        if self.selection.is_some() {
            Outcome::Nothing
        } else {
            Outcome::Close
        }
    }

    /// The middle button went down: marking up an image, a drag with it
    /// moves the image.
    pub fn on_middle_down(&mut self) -> Outcome {
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        if !self.can_pan() || self.panning.is_some() {
            return Outcome::Nothing;
        }
        self.panning = Some(Pan::Middle);
        Outcome::Redraw
    }

    /// The middle button came up.
    pub fn on_middle_up(&mut self) -> Outcome {
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        if self.panning != Some(Pan::Middle) {
            return Outcome::Nothing;
        }
        self.panning = None;
        Outcome::Redraw
    }

    /// The wheel turned by `lines` (up is positive): the size of whatever
    /// the active tool draws. Marking up an image, Ctrl+wheel zooms
    /// instead, about the pointer.
    pub fn on_scroll(&mut self, lines: f32) -> Outcome {
        if self.fetching.is_some() {
            return Outcome::Nothing;
        }
        if !lines.is_finite() || lines == 0.0 {
            return Outcome::Nothing;
        }
        if self.editing() && self.mods.ctrl() {
            return self.zoom_by_wheel(lines);
        }
        if self.text_input_active {
            self.text_input_font_size = (self.text_input_font_size + lines).clamp(10.0, 72.0);
        } else if self.active_tool == ToolKind::StepMarker {
            let size = self.step_marker_tool.size() + lines * 2.0;
            self.step_marker_tool.set_size(size);
        } else if self.active_tool == ToolKind::RoundedRect {
            let radius = self.rounded_rect_tool.radius() + lines * 2.0;
            self.rounded_rect_tool.set_radius(radius);
        } else {
            self.set_thickness_all(self.current_thickness + lines);
        }
        Outcome::Redraw
    }

    /// The colour picker returned `color`: it becomes the drawing colour,
    /// and the colour of the selected annotation if there is one.
    pub fn apply_picked_color(&mut self, color: Color) {
        self.pick_color(color, true);
    }

    /// A colour was chosen. With an annotation selected it is recoloured
    /// (one undo step); a swatch click then leaves the drawing colour alone,
    /// while the picker (`also_set`) changes both.
    /// Switch to the next shape style (outline, dashed, filled). With a
    /// shape selected, it is that shape that changes, as one undo step;
    /// otherwise it is the style new shapes are drawn with.
    pub fn cycle_style(&mut self) -> Outcome {
        let selected = self
            .selected_index
            .filter(|i| *i < self.annotations.len())
            .filter(|i| annotation_style(&self.annotations[*i]).is_some());
        if let Some(idx) = selected {
            let before = self.annotations[idx].clone();
            let current = annotation_style(&before).unwrap_or_default();
            let next = current.next(annotation_fillable(&before));
            restyle_annotation(&mut self.annotations[idx], next);
            record_undo(
                &mut self.undo_stack,
                &mut self.redo_stack,
                UndoAction::Modify(idx, before),
            );
            self.show_toast(format!("Style: {}", next.label().to_lowercase()), 1200);
            return Outcome::Redraw;
        }
        // Lines and arrows have no filled style; with one of those tools
        // the cycle skips it.
        let fillable = styled_tool(self.active_tool).unwrap_or(true);
        self.shape_style = self.shape_style.next(fillable);
        self.show_toast(
            format!("Style: {}", self.shape_style.label().to_lowercase()),
            1200,
        );
        Outcome::Redraw
    }

    fn pick_color(&mut self, color: Color, also_set: bool) {
        let selected = self.selected_index.filter(|i| *i < self.annotations.len());
        if also_set || self.selected_index.is_none() {
            self.set_color_all(color);
        }
        if let Some(idx) = selected {
            let before = self.annotations[idx].clone();
            recolor_annotation(&mut self.annotations[idx], color);
            record_undo(
                &mut self.undo_stack,
                &mut self.redo_stack,
                UndoAction::Modify(idx, before),
            );
        }
    }

    // ───────────────────────── window capture ─────────────────────────

    /// The window under the pointer while picking, as an index into
    /// `window_pick`.
    fn window_under_pointer(&self) -> Option<usize> {
        let windows = self.window_pick.as_ref()?;
        let pos = self.last_mouse_pos;
        crate::window_detect::window_at_point(
            windows,
            pos.x as i32 + self.screenshot.x_offset,
            pos.y as i32 + self.screenshot.y_offset,
        )
    }

    /// Picking a window: take the one under the pointer, then do `then`.
    /// A window that another one covers is taken from its own picture
    /// where the system can fetch it: `FetchWindow`, and `then` waits for
    /// `land_window`. Any other window is the frozen screen, as it stands.
    fn confirm_window(&mut self, then: Outcome) -> Outcome {
        let Some(windows) = &self.window_pick else {
            return then;
        };
        let wanted = self.window_under_pointer().filter(|&i| {
            self.window_frames
                && windows[i].handle != 0
                && crate::window_detect::covered(windows, i)
        });
        match wanted {
            Some(i) => {
                self.fetching = Some(crate::state::Fetching {
                    window: windows[i],
                    then,
                });
                Outcome::FetchWindow
            }
            None => {
                self.window_pick = None;
                then
            }
        }
    }

    /// The picked window's own picture arrived, or why there is none. The
    /// picture goes over the frozen screen where the window was, and what
    /// the click or key that picked it does follows. Without one the frozen
    /// screen stays, a note says why, and the overlay waits: a copy made
    /// now would hold whatever covered the window.
    pub fn land_window(&mut self, picture: Result<WindowFrame, Refusal>) -> Outcome {
        let Some(fetching) = self.fetching.take() else {
            return Outcome::Nothing;
        };
        self.window_pick = None;
        let (x, y, w, h) = fetching.window.rect;
        let fits = picture.and_then(|frame| {
            if (frame.width as i64, frame.height as i64) == (w as i64, h as i64) {
                Ok(frame)
            } else {
                Err(Refusal::OddSize)
            }
        });
        match fits {
            Ok(frame) => {
                crate::covered_window::blend_into(&mut self.screenshot, &frame, (x, y));
                // The picture is no longer what was on screen at the grab,
                // which is what the UI elements were read from: a covered
                // window's capture records none.
                self.anchoring = None;
                fetching.then
            }
            Err(why) => {
                self.show_toast(why.note(), 6000);
                Outcome::Redraw
            }
        }
    }

    // ───────────────────────── zoom ─────────────────────────

    /// Ctrl+wheel: a zoom level in or out for each notch, about the
    /// pointer. A touchpad sends parts of a notch, which add up.
    fn zoom_by_wheel(&mut self, lines: f32) -> Outcome {
        if self.zoom_wheel != 0.0 && self.zoom_wheel.signum() != lines.signum() {
            self.zoom_wheel = 0.0;
        }
        self.zoom_wheel += lines;
        let steps = self.zoom_wheel.trunc();
        if steps == 0.0 {
            return Outcome::Nothing;
        }
        self.zoom_wheel -= steps;
        let most = crate::view::ZOOM_LEVELS.len() as f32;
        let view = self.view.stepped(
            steps.clamp(-most, most) as i32,
            self.last_mouse_pos,
            self.image_size(),
            self.window,
        );
        self.set_view(view)
    }

    /// Marking up an image: the whole image, as it opened.
    pub fn zoom_to_fit(&mut self) -> Outcome {
        if !self.editing() {
            return Outcome::Nothing;
        }
        let view = View::fit(self.image_size(), self.window);
        self.set_view(view)
    }

    /// Marking up an image: one image pixel to a screen pixel, keeping
    /// what is in the middle of the window there.
    pub fn zoom_to_100(&mut self) -> Outcome {
        if !self.editing() {
            return Outcome::Nothing;
        }
        let middle = Point::new(self.window.0 as f32 / 2.0, self.window.1 as f32 / 2.0);
        let view = self
            .view
            .zoomed(1.0, middle, self.image_size(), self.window);
        self.set_view(view)
    }

    /// Show the image through `view`, saying the zoom when it changes.
    fn set_view(&mut self, view: View) -> Outcome {
        if view == self.view {
            return Outcome::Nothing;
        }
        let zoomed = view.zoom != self.view.zoom;
        self.view = view;
        if zoomed {
            self.show_toast(format!("Zoom {}%", view.percent()), 1200);
        }
        Outcome::Redraw
    }

    /// Whether a drag may move the image now: only marking up an image,
    /// and not while typing.
    fn can_pan(&self) -> bool {
        self.editing() && !self.text_input_active
    }

    // ───────────────────────── geometry ─────────────────────────

    /// Marking up an image that was already there, rather than a capture
    /// of the screen.
    pub fn editing(&self) -> bool {
        self.canvas.is_some()
    }

    /// The image's size in its own pixels.
    fn image_size(&self) -> (u32, u32) {
        (self.screenshot.width, self.screenshot.height)
    }

    /// The image position under the pointer.
    pub fn pointer(&self) -> Point {
        self.view.to_image(self.last_mouse_pos)
    }

    /// The image pixel edge nearest window position `pos`: where a region
    /// dragged out with the pointer starts and ends, so zoomed in it still
    /// takes whole pixels.
    fn pixel_at(&self, pos: Point) -> Point {
        let at = self.view.to_image(pos);
        Point::new(at.x.round(), at.y.round())
    }

    /// `GRAB` in image pixels: zoomed out, the same reach on screen covers
    /// more of the image.
    fn grab(&self) -> f32 {
        GRAB / self.view.zoom.max(1.0 / 64.0)
    }

    /// The selection where it is in the window.
    pub fn selection_on_window(&self) -> Option<Selection> {
        let sel = self.selection?;
        let (x, y, width, height) = self
            .view
            .rect_to_window((sel.x, sel.y, sel.width, sel.height));
        Some(Selection {
            x,
            y,
            width,
            height,
        })
    }

    /// `text_caret_rect` in window pixels: where the caret is drawn, and
    /// where an input method puts its window.
    pub fn text_caret_on_window(&self) -> Option<(f32, f32, f32)> {
        let (x, y, height) = self.text_caret_rect()?;
        let at = self.view.to_window(Point::new(x, y));
        Some((at.x, at.y, height * self.view.zoom))
    }

    /// Where a pin of the selection goes, in virtual-desktop pixels: over
    /// the selection as it is shown. The overlay window starts at the
    /// capture's offset, which can be negative on a multi-monitor desktop.
    pub fn pin_position(&self) -> Option<(i32, i32)> {
        let sel = self.selection_on_window()?;
        Some((
            sel.x as i32 + self.screenshot.x_offset,
            sel.y as i32 + self.screenshot.y_offset,
        ))
    }

    /// The markup toolbar, once there is a selection to hang it on. It is
    /// placed in the window, around the selection as it is shown there.
    pub fn toolbar(&self) -> Option<Toolbar> {
        self.selection_on_window().map(|sel| {
            Toolbar::position_in(
                &sel,
                self.window.0 as f32,
                self.window.1 as f32,
                self.visible_buttons.len(),
            )
        })
    }

    /// The toolbar button under `pos` (window pixels), as an index into
    /// `BUTTONS`.
    pub fn toolbar_hit(&self, pos: Point) -> Option<usize> {
        let visible = self
            .toolbar()?
            .hit_test_dynamic(pos, self.visible_buttons.len())?;
        self.visible_buttons.get(visible).copied()
    }

    /// The corner handle of annotation `idx` under `pos` (image pixels).
    fn handle_at(&self, idx: usize, pos: Point) -> Option<ResizeHandle> {
        let (x, y, w, h) = annotation_bounding_box(self.annotations.get(idx)?)?;
        let grab = self.grab();
        [
            (x, y, ResizeHandle::TopLeft),
            (x + w, y, ResizeHandle::TopRight),
            (x, y + h, ResizeHandle::BottomLeft),
            (x + w, y + h, ResizeHandle::BottomRight),
        ]
        .into_iter()
        .find(|(hx, hy, _)| (pos.x - hx).abs() < grab && (pos.y - hy).abs() < grab)
        .map(|(_, _, handle)| handle)
    }

    /// The mouse cursor for the pointer's current position.
    pub fn cursor_icon(&self) -> CursorIcon {
        if self.fetching.is_some() {
            return CursorIcon::Progress;
        }
        if self.panning.is_some() {
            return CursorIcon::Grabbing;
        }
        if self.space_held && self.can_pan() {
            return CursorIcon::Grab;
        }
        let pos = self.pointer();
        if self.window_pick.is_some() {
            return CursorIcon::Crosshair;
        }
        if self.text_input_active {
            return CursorIcon::Text;
        }
        if self.toolbar_hit(self.last_mouse_pos).is_some() {
            return CursorIcon::Pointer;
        }
        // The prompt of the check before a capture leaves.
        if let Some(button) = self.prompt_hit(self.last_mouse_pos) {
            return match button {
                Some(_) => CursorIcon::Pointer,
                None => CursorIcon::Default,
            };
        }
        // Dragging, or hovering over, a corner of the selected annotation.
        let handle = self.resize_handle.or_else(|| {
            (self.active_tool == ToolKind::Select)
                .then_some(self.selected_index)
                .flatten()
                .and_then(|idx| self.handle_at(idx, pos))
        });
        if let Some(handle) = handle {
            return match handle {
                ResizeHandle::TopLeft | ResizeHandle::BottomRight => CursorIcon::NwseResize,
                ResizeHandle::TopRight | ResizeHandle::BottomLeft => CursorIcon::NeswResize,
            };
        }
        if self.is_selecting {
            return CursorIcon::Crosshair;
        }
        let zone = self.drag_zone.or_else(|| {
            self.selection
                .as_ref()
                .and_then(|sel| sel.hit_test(pos, self.grab()))
        });
        match zone {
            Some(HitZone::TopLeft | HitZone::BottomRight) => CursorIcon::NwseResize,
            Some(HitZone::TopRight | HitZone::BottomLeft) => CursorIcon::NeswResize,
            Some(HitZone::Top | HitZone::Bottom) => CursorIcon::NsResize,
            Some(HitZone::Left | HitZone::Right) => CursorIcon::EwResize,
            Some(HitZone::Inside) => match self.active_tool {
                ToolKind::Select => CursorIcon::Default,
                ToolKind::Text => CursorIcon::Text,
                ToolKind::StepMarker => CursorIcon::Cell,
                _ => CursorIcon::Crosshair,
            },
            // No selection yet, or the pointer is outside it.
            None => CursorIcon::Crosshair,
        }
    }

    /// Whether the magnifier is up: while a region is being placed, dragged
    /// out or resized, which is when single pixels matter.
    pub fn magnifier_visible(&self) -> bool {
        self.magnifier
            && self.window_pick.is_none()
            && !self.text_input_active
            && (self.selection.is_none() || self.is_selecting || self.drag_zone.is_some())
    }
}

/// How far an arrow key moves things: a pixel, or ten with Shift.
fn arrow_step(input: &KeyInput) -> Option<(f32, f32)> {
    let step = if input.mods.shift() { 10.0 } else { 1.0 };
    match input.logical? {
        Named::Left => Some((-step, 0.0)),
        Named::Right => Some((step, 0.0)),
        Named::Up => Some((0.0, -step)),
        Named::Down => Some((0.0, step)),
        _ => None,
    }
}
