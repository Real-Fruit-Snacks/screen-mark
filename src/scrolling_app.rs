//! Scrolling capture as the app runs it: starting a session from the
//! capture overlay, its windows and keys while it runs, and what happens to
//! the stitched image at the end.
//!
//! Part of the `screen-mark` program (`main.rs`), not the library: the
//! session itself is `scroll_session`, its windows `scroll_frame`.
//!
//! A session starts from an area drawn in the overlay: the Scrolling
//! capture button or key on a selection, or the tray item or hotkey, which
//! open the overlay to pick one. The overlay closes, the frame and its
//! controls open outside the area, the finish and cancel keys are
//! registered, and a worker thread grabs and stitches. While it runs, no
//! other capture starts and popups wait, so neither ends up in a frame.
//! When it ends the stitched image opens in the editor, or for
//! `screen-mark capture --scroll --clipboard/--save` goes straight out.

use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use screen_mark::display::{self, Monitor};
use screen_mark::hotkey::Status;
use screen_mark::keys::KeyId;
use screen_mark::scroll_frame::{self, Button, ControlsView, FrameWindows, KeyState, Running};
use screen_mark::scroll_session::{self, Command, Done, Event, Mode, Progress, Sources, Worker};
use screen_mark::state::AppState;
use screen_mark::toast::{Kind, Spec};

use super::{cli_output, App, CaptureKind};

/// `screen-mark capture --scroll`: what to do once an area is picked.
#[derive(Debug, Clone, Default)]
pub struct ScrollCli {
    /// Scroll automatically from the start (`--auto`).
    pub auto: bool,
    /// Copy the stitched image (`--clipboard`).
    pub clipboard: bool,
    /// Save it here (`--save`).
    pub save: Option<String>,
}

impl ScrollCli {
    /// The image goes out without the editor.
    fn writes(&self) -> bool {
        self.clipboard || self.save.is_some()
    }
}

/// A monitor's scale factor, as winit knows it.
fn scale_of(event_loop: &ActiveEventLoop, m: &Monitor) -> f64 {
    event_loop
        .available_monitors()
        .find(|wm| {
            let p = wm.position();
            p.x == m.area.x && p.y == m.area.y
        })
        .map(|wm| wm.scale_factor())
        .unwrap_or(1.0)
}

impl App {
    /// A scrolling capture is running.
    pub(crate) fn scrolling(&self) -> bool {
        matches!(self.state, AppState::Scrolling(_))
    }

    /// Open the overlay to pick the area of a scrolling capture (its tray
    /// item, its hotkey, `capture --scroll`).
    pub(crate) fn pick_scroll_area(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(e) = screen_mark::scroll_input::availability() {
            self.scroll_refused(event_loop, e.to_string());
            return;
        }
        // A stitched capture gets no UI elements: none are recorded.
        self.open_capture(event_loop, false, false);
        if let AppState::Capturing(overlay) = &mut self.state {
            overlay.scroll_pick = true;
            overlay.show_toast(
                "Scrolling capture: drag over the part of the window that scrolls".to_string(),
                4000,
            );
            self.needs_redraw = true;
        }
    }

    /// A scrolling capture can't start here at all.
    fn scroll_refused(&mut self, event_loop: &ActiveEventLoop, why: String) {
        if self.scroll_cli.take().is_some() {
            eprintln!("{why}");
            self.exit_code = 1;
        }
        let spec = Spec::new(Kind::Info, "Scrolling capture isn't available", why);
        self.feedback(event_loop, spec, None);
    }

    /// Start a scrolling capture of the overlay's selection.
    pub(crate) fn start_scrolling(&mut self, event_loop: &ActiveEventLoop) {
        let AppState::Capturing(overlay) = &mut self.state else {
            return;
        };
        if let Some(why) = overlay.scroll_refusal() {
            overlay.show_toast(why, 5000);
            self.needs_redraw = true;
            return;
        }
        let Some(area) = overlay.selection_on_screen() else {
            return;
        };
        let monitors = display::monitors();
        let Some(plan) = scroll_frame::plan(area, &monitors, |m| scale_of(event_loop, m)) else {
            overlay.show_toast(
                "There's no room for the scrolling capture's controls: draw a bigger area"
                    .to_string(),
                5000,
            );
            self.needs_redraw = true;
            return;
        };
        let auto = self.scroll_cli.as_ref().is_some_and(|o| o.auto);
        // The worker waits for the overlay to leave the screen before its
        // first grab (`scroll_session::START_DELAY`), but Windows fades a
        // closed window out, and on a busy PC the fade can outlast the wait:
        // the first frame then shows the overlay's selection outline. Out of
        // grabs, the overlay can't show in one however long it takes to go.
        if let Some(window) = &self.overlay_window {
            scroll_frame::keep_out_of_grabs(window);
        }
        self.close_overlay();
        let (finish_key, cancel_key) = self.register_session_keys();
        let grab = plan.layout.grab;
        let progress = Progress {
            mode: if auto { Mode::Auto } else { Mode::Manual },
            width: grab.w,
            height: grab.h,
            note: None,
            method: None,
        };
        let view = ControlsView::new(progress, plan.layout.inset, finish_key, cancel_key);
        let windows = match FrameWindows::open(event_loop, &plan, view, self.waker()) {
            Ok(w) => w,
            Err(e) => {
                self.release_session_keys();
                self.scroll_cli = None;
                self.report_failure(event_loop, "Couldn't start the scrolling capture", e);
                return;
            }
        };
        let worker = Worker::spawn(grab, auto, Sources::screen(), self.waker());
        tracing::info!(
            "Scrolling capture: {}x{} area{}{}",
            grab.w,
            grab.h,
            if plan.layout.inset {
                ", made smaller for the controls"
            } else {
                ""
            },
            if auto {
                ", scrolling automatically"
            } else {
                ""
            }
        );
        self.state = AppState::Scrolling(Box::new(Running {
            worker,
            windows,
            held: None,
        }));
    }

    /// The global hotkeys (none for a command-line run) and, while a
    /// session runs, its finish and cancel keys.
    pub(crate) fn wanted_hotkeys(&self) -> Vec<(KeyId, String)> {
        let mut wanted: Vec<(KeyId, String)> = if self.cli_only {
            Vec::new()
        } else {
            KeyId::GLOBALS
                .iter()
                .map(|id| (*id, self.config.binding(*id)))
                .collect()
        };
        if self.scrolling() {
            wanted.extend(
                KeyId::SESSION
                    .iter()
                    .map(|id| (*id, self.config.binding(*id))),
            );
        }
        wanted
    }

    /// Register the session's keys, and say how each stands.
    fn register_session_keys(&mut self) -> (KeyState, KeyState) {
        let mut wanted = self.wanted_hotkeys();
        wanted.extend(
            KeyId::SESSION
                .iter()
                .map(|id| (*id, self.config.binding(*id))),
        );
        self.hotkeys.apply(&wanted);
        let state = |id: KeyId| {
            let shown = screen_mark::settings_ui::display_binding(&self.config.binding(id));
            match self.hotkeys.status(id) {
                Status::Active => KeyState::Ready(shown),
                Status::Unbound => KeyState::Unbound,
                other => KeyState::Unavailable {
                    why: other
                        .describe(&shown)
                        .unwrap_or_else(|| format!("{shown} isn't available")),
                    key: shown,
                },
            }
        };
        let keys = (state(KeyId::ScrollFinish), state(KeyId::ScrollCancel));
        tracing::info!("Scrolling capture keys: {keys:?}");
        keys
    }

    /// Give the session's keys back.
    fn release_session_keys(&mut self) {
        let wanted = self.wanted_hotkeys();
        self.hotkeys.apply(&wanted);
    }

    /// Ask the running session to do something. Cancel ends it at once.
    pub(crate) fn scroll_command(&mut self, event_loop: &ActiveEventLoop, command: Command) {
        let AppState::Scrolling(running) = &self.state else {
            return;
        };
        if command == Command::Cancel {
            self.end_scrolling(event_loop, Done::Cancelled);
        } else {
            running.worker.send(command);
        }
    }

    /// A button on the controls was pressed (by the mouse or a screen
    /// reader).
    fn scroll_button(&mut self, event_loop: &ActiveEventLoop, button: Button) {
        let AppState::Scrolling(running) = &self.state else {
            return;
        };
        let command = match button {
            Button::Mode => match running.windows.view.progress.mode {
                Mode::Manual => Command::Auto,
                Mode::Auto => Command::Manual,
            },
            Button::Finish => Command::Finish,
            Button::Cancel => Command::Cancel,
        };
        tracing::info!("Scrolling capture: {button:?} pressed");
        self.scroll_command(event_loop, command);
    }

    /// Whether `id` is one of the session's windows.
    pub(crate) fn scroll_owns(&self, id: WindowId) -> bool {
        matches!(&self.state, AppState::Scrolling(running) if running.windows.owns(id))
    }

    /// An event for one of the session's windows.
    pub(crate) fn scroll_window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        id: WindowId,
        event: WindowEvent,
    ) {
        let AppState::Scrolling(running) = &mut self.state else {
            return;
        };
        if let Some(button) = running.windows.window_event(id, event) {
            self.scroll_button(event_loop, button);
        }
    }

    /// Catch up with the running session: its progress, its end, and what
    /// a screen reader pressed. When to look again, if a spoken update is
    /// waiting.
    pub(crate) fn poll_scrolling(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Option<std::time::Instant> {
        let AppState::Scrolling(running) = &mut self.state else {
            return None;
        };
        let pressed = running.windows.requests();
        let mut done = None;
        let mut changed = false;
        for event in running.worker.events() {
            match event {
                Event::Progress(p) => {
                    running.windows.view.progress = p;
                    changed = true;
                }
                Event::Done(d) => done = Some(*d),
            }
        }
        let now = std::time::Instant::now();
        let due = running.windows.view.speak_due();
        if changed || due.is_some_and(|t| now >= t) {
            running.windows.refresh(now);
        }
        let wake = running.windows.view.speak_due();
        for button in pressed {
            self.scroll_button(event_loop, button);
        }
        if let Some(done) = done {
            self.end_scrolling(event_loop, done);
            return None;
        }
        wake
    }

    /// The session is over: close its windows, give its keys back, and use
    /// the image.
    fn end_scrolling(&mut self, event_loop: &ActiveEventLoop, done: Done) {
        let AppState::Scrolling(running) = std::mem::replace(&mut self.state, AppState::Idle)
        else {
            return;
        };
        let Running {
            worker,
            windows,
            held,
        } = *running;
        // A worker still grabbing stops at its next look for commands.
        drop(worker);
        drop(windows);
        self.release_session_keys();
        let cli = self.scroll_cli.take();
        let writes = cli.as_ref().is_some_and(ScrollCli::writes);
        match done {
            Done::Cancelled => {
                tracing::info!("Scrolling capture cancelled");
                if writes {
                    eprintln!("Scrolling capture cancelled: nothing was written");
                    self.exit_code = 1;
                }
            }
            Done::Failed(why) => {
                if cli.is_some() {
                    eprintln!("Scrolling capture failed: {why}");
                    self.exit_code = 1;
                }
                self.report_failure(event_loop, "Couldn't start the scrolling capture", why);
            }
            Done::Image { image, stop, error } => {
                if let Some(e) = &error {
                    tracing::warn!("Scrolling capture stopped: {e}");
                }
                let summary = scroll_session::summary(&image, stop);
                tracing::info!("{summary}");
                match cli.filter(ScrollCli::writes) {
                    Some(out) => {
                        let shot = screen_mark::capture::CapturedScreen {
                            pixels: image.pixels,
                            width: image.width,
                            height: image.height,
                            x_offset: 0,
                            y_offset: 0,
                            scale_factor: 1.0,
                        };
                        println!("{summary}");
                        self.exit_code = cli_output(
                            &shot,
                            out.clipboard,
                            out.save.as_deref(),
                            self.config.general.sign_saved_captures,
                            screen_mark::signing::Source::Image,
                        );
                    }
                    None => {
                        let editable = screen_mark::history::Editable {
                            pixels: image.pixels,
                            width: image.width,
                            height: image.height,
                            annotations: Vec::new(),
                            anchors: None,
                        };
                        self.open_editor(event_loop, editable, None);
                        if let AppState::Capturing(overlay) = &mut self.state {
                            overlay.show_toast(summary, 6000);
                            self.needs_redraw = true;
                        }
                    }
                }
            }
        }
        if let Some((spec, monitor)) = held {
            self.feedback(event_loop, spec, monitor);
        }
    }

    /// While a session runs, a popup waits for it to end: on screen it
    /// could land in the area and be captured. True if `spec` was held.
    pub(crate) fn hold_popup(&mut self, spec: &Spec, monitor: Option<Monitor>) -> bool {
        let AppState::Scrolling(running) = &mut self.state else {
            return false;
        };
        running.held = Some((spec.clone(), monitor));
        true
    }

    /// The tray item, the hotkey, or `capture --scroll` after its delay.
    pub(crate) fn scroll_hotkey(&mut self, event_loop: &ActiveEventLoop) {
        if self.scrolling() {
            // Pressed again during a session: finish it.
            self.scroll_command(event_loop, Command::Finish);
        } else {
            self.request_capture(event_loop, CaptureKind::Scroll);
        }
    }

    /// A command-line run that asked for a file or the clipboard and is
    /// leaving without a scrolling capture (the overlay was closed): say
    /// so, and fail.
    pub(crate) fn scroll_cli_unused(&mut self) {
        if let Some(cli) = self.scroll_cli.take() {
            if cli.writes() {
                eprintln!("No scrolling capture was made: nothing was written");
                self.exit_code = 1;
            }
        }
    }
}
