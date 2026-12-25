//! The event loop of the app: what each window's events do, and what
//! happens between events (results from worker threads, hotkeys, timers).
//!
//! Part of the `screen-mark` program (`main.rs`), not the library.

use super::update_app::UPDATE_CHECK_EVERY;
use super::*;

/// How long the Settings window may be out of focus before it stops
/// listening for a combination.
const SETTINGS_BLUR_GRACE: Duration = Duration::from_millis(1500);

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        tracing::info!("Application resumed");
        event_loop.set_control_flow(ControlFlow::Wait);

        if !self.cli_only && !self.startup_notified {
            self.startup_notified = true;
            if self.tray.is_none() {
                let proxy = self.proxy.clone();
                let wake = move || {
                    if let Some(ref p) = proxy {
                        let _ = p.send_event(());
                    }
                };
                match tray::start(self.tray_tx.clone(), wake) {
                    Ok(t) => {
                        tracing::info!("Tray icon created");
                        self.tray = Some(t);
                        self.refresh_retake_available();
                    }
                    Err(e) => {
                        tracing::error!("Failed to create tray icon: {e}");
                    }
                }
            }
            // Register hotkeys and say which ones are live (or which failed).
            // After an update, say that instead of "Screen Mark is running".
            let updated_from = self.updated_from.take();
            self.apply_hotkeys(event_loop, updated_from.is_none());
            if let (Some(old), true) = (updated_from, self.toast.is_none()) {
                let spec = Spec::new(
                    Kind::Success,
                    format!("Screen Mark {} is installed", Version::running()),
                    format!("Updated from {old}"),
                );
                self.feedback(event_loop, spec, None);
            }
            if self.config.updates.auto_check {
                self.update_check_at = Some(Instant::now() + FIRST_UPDATE_CHECK);
            }
        }

        match self.startup.take() {
            None => {}
            Some(Startup::Overlay(0)) => self.trigger_capture(event_loop, false),
            Some(Startup::Overlay(secs)) => {
                self.start_countdown(event_loop, secs, CaptureKind::Region)
            }
            Some(Startup::Grab(secs)) => {
                self.start_countdown(event_loop, secs, CaptureKind::CliGrab)
            }
            Some(Startup::Edit(image, name)) => self.open_editor(event_loop, *image, name),
            Some(Startup::Scroll(secs, options)) => {
                self.scroll_cli = Some(options);
                if secs == 0 {
                    self.run_capture(event_loop, CaptureKind::Scroll);
                } else {
                    self.start_countdown(event_loop, secs, CaptureKind::Scroll);
                }
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: ()) {
        // A worker finished; about_to_wait drains the results.
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if let Some(pin) = self
            .pinned_windows
            .iter()
            .position(|p| p.window_id() == window_id)
        {
            self.pin_event(pin, event);
        } else if self
            .history_window
            .as_ref()
            .is_some_and(|hw| hw.window.id() == window_id)
        {
            self.history_event(event_loop, event);
        } else if self
            .toast
            .as_ref()
            .is_some_and(|t| t.window_id() == window_id)
        {
            self.toast_event(event_loop, event);
        } else if self
            .settings_window
            .as_ref()
            .is_some_and(|sw| sw.window.id() == window_id)
        {
            self.settings_event(event_loop, event);
        } else if self
            .countdown
            .as_ref()
            .is_some_and(|cd| cd.window_id() == window_id)
        {
            self.countdown_event(event);
        } else if self.scroll_owns(window_id) {
            // A scrolling capture's frame and controls.
            self.scroll_window_event(event_loop, window_id, event);
        } else if self
            .overlay_window
            .as_ref()
            .is_none_or(|w| w.id() == window_id)
        {
            // What's left is the overlay, and only while capturing.
            self.overlay_event(event_loop, event);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.process_tray_events(event_loop);

        self.take_requests(event_loop);

        // Settings lost focus while listening: stop, so the hotkeys work again.
        let mut blur_deadline = None;
        if let Some(t) = self.settings_blur_at {
            let deadline = t + SETTINGS_BLUR_GRACE;
            if Instant::now() >= deadline {
                self.settings_blur_at = None;
                if let Some(sw) = self.settings_window.as_mut() {
                    if sw.view.stop_listening() {
                        sw.window.request_redraw();
                    }
                }
            } else {
                blur_deadline = Some(deadline);
            }
        }

        self.take_hotkeys(event_loop);
        self.finish_jobs(event_loop);

        // Apply async folder-picker results for the settings window.
        if let Some(ref mut sw) = self.settings_window {
            if sw.view.poll_browse() {
                sw.window.request_redraw();
            }
        }

        let mut wake: Option<Instant> = None;
        let mut wake_at = |t: Instant| {
            wake = Some(wake.map_or(t, |w: Instant| w.min(t)));
        };
        if let Some(t) = blur_deadline {
            wake_at(t);
        }

        // A covered window's own picture, for the overlay.
        if let Some(t) = self.land_window_picture(event_loop) {
            wake_at(t);
        }

        // `[updates] auto_check`: look for a new release now and then.
        if let Some(when) = self.update_check_at {
            let now = Instant::now();
            if now < when {
                wake_at(when);
            } else {
                self.update_check_at = Some(now + UPDATE_CHECK_EVERY);
                if matches!(lock(&self.update).stage, UpdateStage::Unknown) {
                    self.check_for_updates(false);
                }
            }
        }

        // Countdown before a delayed capture.
        if let Some(ref mut cd) = self.countdown {
            let now = Instant::now();
            if cd.tick(now) {
                // Hide before dropping so the window is gone from the screen
                // before the screenshot is taken.
                cd.hide();
                self.countdown = None;
                self.capture_at
                    .push_back((now + Duration::from_millis(300), self.countdown_kind));
            } else {
                wake_at(cd.next_tick());
            }
        }

        if let Some(&(when, kind)) = self.capture_at.front() {
            if Instant::now() >= when {
                if self.toast.take().is_some() {
                    // A result popup appeared while this capture waited;
                    // give the compositor time to remove it too.
                    let later = Instant::now() + TOAST_CLEAR_DELAY;
                    self.capture_at[0].0 = later;
                    wake_at(later);
                } else if self.overlay_window.is_some() {
                    // The overlay from an earlier press is open: a region
                    // would be lost behind it and a screenshot would show it.
                    self.capture_at.pop_front();
                } else {
                    self.capture_at.pop_front();
                    self.run_capture(event_loop, kind);
                    if let Some(&(next, _)) = self.capture_at.front() {
                        wake_at(next);
                    }
                }
            } else {
                wake_at(when);
            }
        }

        // A scrolling capture's progress and end.
        if let Some(t) = self.poll_scrolling(event_loop) {
            wake_at(t);
        }

        // The popup closes itself.
        if let Some(until) = self.toast.as_ref().map(|t| t.until()) {
            if Instant::now() >= until {
                self.toast = None;
            } else {
                wake_at(until);
            }
        }

        // The overlay's own in-place message expires.
        if let AppState::Capturing(ref overlay) = self.state {
            if let Some(until) = overlay.toast_until {
                if Instant::now() >= until {
                    self.needs_redraw = true;
                } else {
                    wake_at(until);
                }
            }
        }

        // `screen-mark capture` (interactive): quit once the overlay is gone
        // and its copy/save has finished and been reported.
        if self.cli_only
            && self.startup.is_none()
            && self.countdown.is_none()
            && self.overlay_window.is_none()
            && !self.state.busy()
            && self.jobs_pending == 0
            && self.toast.is_none()
            && self.capture_at.is_empty()
        {
            self.scroll_cli_unused();
            event_loop.exit();
            event_loop.set_control_flow(screen_mark::state::control_flow(true, None));
            return;
        }

        // Frame rate cap: only render if enough time has passed since last frame
        if self.needs_redraw {
            let now = Instant::now();
            if now.duration_since(self.last_render) >= FRAME_INTERVAL {
                self.render();
                self.last_render = now;
            } else {
                wake_at(self.last_render + FRAME_INTERVAL);
            }
        }

        // While a folder-picker dialog is open we must self-schedule wakeups —
        // the dialog produces no winit events.
        if self
            .settings_window
            .as_ref()
            .is_some_and(|sw| sw.view.browse_pending())
        {
            wake_at(Instant::now() + Duration::from_millis(100));
        }

        // With no window of ours left that draws text, a system font that
        // was read for one (a CJK file name in a popup) can go.
        if self.toast.is_none()
            && self.overlay_window.is_none()
            && !self.scrolling()
            && self.settings_window.is_none()
            && self.history_window.is_none()
        {
            screen_mark::font::release_fallbacks();
        }

        event_loop.set_control_flow(screen_mark::state::control_flow(event_loop.exiting(), wake));
    }
}

impl App {
    /// A pinned capture's window.
    fn pin_event(&mut self, pin_idx: usize, event: WindowEvent) {
        match self.pinned_windows[pin_idx].handle_event(&event) {
            PinEvent::Close => {
                // PinnedWindow::drop removes the backing temp file.
                self.pinned_windows.remove(pin_idx);
                tracing::info!("Pinned window closed");
            }
            PinEvent::Copy => {
                // Reported like any other copy, so the popup follows
                // the `notifications` setting.
                let (pixels, w, h) = self.pinned_windows[pin_idx].image();
                self.spawn_job(None, move || {
                    let copied = export::copy_to_clipboard(&pixels, w, h);
                    Some(screen_mark::actions::describe(None, Some(copied), w, h))
                });
            }
            PinEvent::Nothing => {}
        }
    }

    fn history_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        let Some(hw) = self.history_window.as_mut() else {
            return;
        };
        let outcome = match event {
            WindowEvent::CloseRequested => HistoryOutcome::Close,
            WindowEvent::RedrawRequested => {
                hw.render();
                if let Some(access) = self.history_access.as_mut() {
                    access.update(hw.view.snapshot(), hw.window.scale_factor());
                }
                HistoryOutcome::Nothing
            }
            WindowEvent::CursorMoved { position, .. } => {
                if hw.on_cursor_moved(position.x as f32, position.y as f32) {
                    HistoryOutcome::Redraw
                } else {
                    HistoryOutcome::Nothing
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: WinitMouseButton::Left,
                ..
            } => hw.on_click(),
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 20.0,
                };
                if hw.view.scroll(lines) {
                    HistoryOutcome::Redraw
                } else {
                    HistoryOutcome::Nothing
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.history_modifiers = mods.state();
                HistoryOutcome::Nothing
            }
            WindowEvent::KeyboardInput { ref event, .. }
                if event.state == ElementState::Pressed =>
            {
                let key = keys::key_from_winit(&event.logical_key, &event.physical_key);
                // A held Enter must not copy over and over.
                let presses = matches!(
                    key,
                    Some(keys::Key::Named(keys::Named::Enter | keys::Named::Space))
                );
                if event.repeat && presses {
                    HistoryOutcome::Nothing
                } else {
                    hw.view.key(KeyPress {
                        mods: keys::mods_from_winit(self.history_modifiers),
                        key,
                        pressed: true,
                    })
                }
            }
            _ => HistoryOutcome::Nothing,
        };
        self.history_outcome(event_loop, outcome);
    }

    /// The result popup.
    fn toast_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        let Some(t) = self.toast.as_mut() else {
            return;
        };
        match event {
            WindowEvent::RedrawRequested | WindowEvent::Resized(_) => t.render(),
            WindowEvent::ScaleFactorChanged {
                mut inner_size_writer,
                ..
            } => t.keep_place(&mut inner_size_writer),
            WindowEvent::CursorMoved { .. } => t.hold(),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button,
                ..
            } => {
                let click = t.spec.click.clone();
                self.toast = None;
                if button == WinitMouseButton::Left {
                    match click {
                        Click::ShowFile(path) => toast::show_in_folder(&path),
                        Click::OpenKeySettings => self.open_settings(event_loop, Some(Tab::Keys)),
                        Click::Update => self.update_clicked(event_loop),
                        Click::Nothing => {}
                    }
                }
            }
            WindowEvent::CloseRequested => self.toast = None,
            _ => {}
        }
    }

    fn settings_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        let outcome = match event {
            WindowEvent::CloseRequested => Outcome::Close { saved: false },
            WindowEvent::RedrawRequested => {
                self.render_settings();
                Outcome::Nothing
            }
            WindowEvent::CursorMoved { position, .. } => {
                let moved = self
                    .settings_window
                    .as_mut()
                    .is_some_and(|sw| sw.on_cursor_moved(position.x as f32, position.y as f32));
                if moved {
                    Outcome::Redraw
                } else {
                    Outcome::Nothing
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: WinitMouseButton::Left,
                ..
            } => match self.settings_window {
                Some(ref mut sw) => sw.on_click(),
                None => Outcome::Nothing,
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 26.0,
                };
                let scrolled = self
                    .settings_window
                    .as_mut()
                    .is_some_and(|sw| sw.view.scroll_by(lines));
                if scrolled {
                    Outcome::Redraw
                } else {
                    Outcome::Nothing
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.settings_modifiers = mods.state();
                let press = KeyPress {
                    mods: keys::mods_from_winit(self.settings_modifiers),
                    key: None,
                    pressed: true,
                };
                match self.settings_window {
                    Some(ref mut sw) => sw.view.key(press),
                    None => Outcome::Nothing,
                }
            }
            WindowEvent::Focused(false) => {
                // Switched away while listening: the keys now go to
                // another app while the global hotkeys stay
                // suspended, so listening stops (in about_to_wait,
                // after a grace period: on X11, pressing a combo
                // another app has grabbed also blurs the window
                // for as long as it's held).
                self.settings_modifiers = ModifiersState::empty();
                self.settings_blur_at = Some(Instant::now());
                Outcome::Nothing
            }
            WindowEvent::Focused(true) => {
                self.settings_blur_at = None;
                Outcome::Nothing
            }
            WindowEvent::KeyboardInput { ref event, .. } => {
                let key = if keys::is_modifier_key(&event.logical_key) {
                    None
                } else {
                    keys::key_from_winit(&event.logical_key, &event.physical_key)
                };
                // Skip keys that can't be bound (media, IME, ...) and
                // auto-repeat, except that a held Tab or arrow key
                // keeps moving through the controls.
                let unbindable = key.is_none() && !keys::is_modifier_key(&event.logical_key);
                let listening = self
                    .settings_window
                    .as_ref()
                    .is_some_and(|sw| sw.view.editing().is_some());
                let moves_focus = matches!(
                    key,
                    Some(keys::Key::Named(
                        keys::Named::Tab
                            | keys::Named::Up
                            | keys::Named::Down
                            | keys::Named::Left
                            | keys::Named::Right
                            | keys::Named::PageUp
                            | keys::Named::PageDown
                    ))
                );
                if unbindable || (event.repeat && (listening || !moves_focus)) {
                    Outcome::Nothing
                } else {
                    let press = KeyPress {
                        mods: keys::mods_from_winit(self.settings_modifiers),
                        key,
                        pressed: event.state == ElementState::Pressed,
                    };
                    match self.settings_window {
                        Some(ref mut sw) => sw.view.key(press),
                        None => Outcome::Nothing,
                    }
                }
            }
            _ => Outcome::Nothing,
        };
        self.settings_outcome(event_loop, outcome);
    }

    fn countdown_event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.countdown = None;
                self.capture_at.clear(); // cancel the delayed capture
            }
            WindowEvent::RedrawRequested => {
                if let Some(cd) = self.countdown.as_mut() {
                    cd.render();
                }
            }
            _ => {}
        }
    }

    fn overlay_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        let AppState::Capturing(overlay) = &mut self.state else {
            return;
        };
        // Between two pointer moves little changes, and the frame is
        // patched. After anything else (a click, a key, the wheel) it is
        // drawn from scratch, so a patch that missed something could never
        // outlive the next click.
        let pointer_moved = matches!(event, WindowEvent::CursorMoved { .. });
        let outcome = match event {
            WindowEvent::CloseRequested => OverlayOutcome::Close,
            WindowEvent::RedrawRequested => {
                // The system wants the window painted (it was shown or
                // uncovered): all of it, not just what changed.
                self.present_all = true;
                self.needs_redraw = true;
                self.render();
                return;
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
                // Shift constrains a drag in progress.
                overlay.set_modifiers(keys::mods_from_winit(self.modifiers))
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } if event.state == ElementState::Pressed => {
                let mut input = KeyInput::from_winit(
                    &event.logical_key,
                    &event.physical_key,
                    keys::mods_from_winit(self.modifiers),
                );
                // Neither sends a capture anywhere (see `overlay::hold`).
                input.repeat = event.repeat;
                input.synthetic = is_synthetic;
                overlay.on_key(&input, &self.keymap)
            }
            // Letting go of Space ends moving the image with a drag.
            WindowEvent::KeyboardInput { event, .. } => {
                let input = KeyInput::from_winit(
                    &event.logical_key,
                    &event.physical_key,
                    keys::mods_from_winit(self.modifiers),
                );
                overlay.on_key_up(&input)
            }
            // A key or button let go of in another window never comes back
            // up here.
            WindowEvent::Focused(false) => overlay.on_focus_lost(),
            // Text from an input method (IME), while a text annotation is
            // being typed: what is being composed, then the final text.
            WindowEvent::Ime(Ime::Preedit(text, _)) => overlay.set_preedit(&text),
            WindowEvent::Ime(Ime::Commit(text)) => overlay.insert_text(&text),
            WindowEvent::CursorMoved { position, .. } => {
                overlay.on_cursor_moved(Point::new(position.x as f32, position.y as f32))
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: WinitMouseButton::Left,
                ..
            } => overlay.on_mouse_down(),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: WinitMouseButton::Left,
                ..
            } => overlay.on_mouse_up(),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: WinitMouseButton::Right,
                ..
            } => overlay.on_right_click(),
            // Marking up an image, a middle-button drag moves it about.
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: WinitMouseButton::Middle,
                ..
            } => overlay.on_middle_down(),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: WinitMouseButton::Middle,
                ..
            } => overlay.on_middle_up(),
            WindowEvent::MouseWheel { delta, .. } => overlay.on_scroll(match delta {
                MouseScrollDelta::LineDelta(_, y) => y,
                MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 20.0,
            }),
            _ => return,
        };
        if !pointer_moved {
            self.frame.invalidate();
        }
        self.apply_outcome(event_loop, outcome);
    }

    /// What screen readers have asked for and worker threads have sent
    /// since the last time.
    fn take_requests(&mut self, event_loop: &ActiveEventLoop) {
        // What a screen reader asked the overlay to do.
        let asked = self
            .overlay_access
            .as_mut()
            .map(|access| access.requests())
            .unwrap_or_default();
        for request in asked {
            let AppState::Capturing(overlay) = &mut self.state else {
                break;
            };
            let outcome = overlay.request(request);
            self.apply_outcome(event_loop, outcome);
        }

        // The check before a capture leaves: what a scan found, and a
        // prompt that wants the capture read again after an edit.
        while let Ok((id, result)) = self.scans_rx.try_recv() {
            let AppState::Capturing(overlay) = &mut self.state else {
                // The overlay closed while the scan ran.
                continue;
            };
            let step = overlay.scanned(id, result, Instant::now());
            self.follow_step(event_loop, step);
        }
        if let AppState::Capturing(overlay) = &mut self.state {
            if let Some(job) = overlay.follow_edits() {
                self.follow_step(event_loop, Step::Scan(job));
            }
        }

        // Retake with marks: what its worker found, and whether some
        // History capture can be taken again.
        while let Ok(retaken) = self.retakes_rx.try_recv() {
            self.retake_landed(event_loop, retaken);
        }
        let mut seen = None;
        while let Ok(available) = self.retake_seen_rx.try_recv() {
            seen = Some(available);
        }
        if let Some(available) = seen {
            self.retake_available = available;
            self.set_tray_retake();
        }

        // An image read on a worker thread, to mark up.
        while let Ok(opened) = self.opened_rx.try_recv() {
            match opened {
                Ok((image, name)) => self.open_editor(event_loop, image, name),
                Err(e) => self.report_failure(event_loop, "Couldn't open the image", e),
            }
        }

        // History thumbnails decoded on a worker thread.
        if let Some(hw) = self.history_window.as_mut() {
            if hw.view.receive_thumbnails() {
                hw.window.request_redraw();
            }
        }

        // What a screen reader asked Settings or History to do.
        let asked = self
            .settings_access
            .as_mut()
            .map(|access| access.requests())
            .unwrap_or_default();
        for request in asked {
            let Some(sw) = self.settings_window.as_mut() else {
                break;
            };
            let outcome = sw.view.request(request);
            self.settings_outcome(event_loop, outcome);
        }
        let asked = self
            .history_access
            .as_mut()
            .map(|access| access.requests())
            .unwrap_or_default();
        for request in asked {
            let Some(hw) = self.history_window.as_mut() else {
                break;
            };
            let outcome = hw.view.request(request);
            self.history_outcome(event_loop, outcome);
        }
    }

    fn take_hotkeys(&mut self, event_loop: &ActiveEventLoop) {
        // While Settings is listening for a new combination, give it every
        // key: release the OS registrations, take them back afterwards.
        let listening = self
            .settings_window
            .as_ref()
            .is_some_and(|sw| sw.view.editing().is_some());
        if listening {
            self.hotkeys.suspend();
        } else if self.hotkeys.is_suspended() {
            self.hotkeys.resume();
        }

        // Drain ALL pending hotkey events; key-repeat collapses to one press.
        let now = Instant::now();
        while let Ok(event) = self.hotkey_rx.try_recv() {
            tracing::debug!("hotkey event {:?}", event);
            match self.hotkeys.handle(&event, now) {
                Some(KeyId::Region) => {
                    tracing::info!("Region hotkey pressed");
                    self.request_capture(event_loop, CaptureKind::Region);
                }
                Some(KeyId::Screenshot) => {
                    tracing::info!("Screenshot hotkey pressed");
                    self.request_capture(event_loop, CaptureKind::Screenshot);
                }
                Some(KeyId::LastRegion) => {
                    tracing::info!("Last-region hotkey pressed");
                    self.request_capture(event_loop, CaptureKind::LastRegion);
                }
                Some(KeyId::ScrollCapture) => {
                    tracing::info!("Scrolling capture hotkey pressed");
                    self.scroll_hotkey(event_loop);
                }
                Some(KeyId::ScrollFinish) => {
                    self.scroll_command(event_loop, scroll_session::Command::Finish)
                }
                Some(KeyId::ScrollCancel) => {
                    self.scroll_command(event_loop, scroll_session::Command::Cancel)
                }
                _ => {}
            }
        }
    }

    /// Report what the jobs that finished did (`spawn_job`).
    fn finish_jobs(&mut self, event_loop: &ActiveEventLoop) {
        // Results from worker threads.
        let mut finished = false;
        while let Ok((spec, monitor)) = self.jobs_rx.try_recv() {
            self.jobs_pending = self.jobs_pending.saturating_sub(1);
            finished = true;
            if let Some(spec) = spec {
                self.feedback(event_loop, spec, monitor);
            }
        }
        if finished {
            // It may have been an update check or install.
            self.update_progress(event_loop);
            // Or a capture kept in History with recorded UI elements.
            self.refresh_retake_available();
        }
    }
}
