//! The tray menu as the app runs it: what each item does, and keeping the
//! menu in step with the app.
//!
//! Part of the `screen-mark` program (`main.rs`), not the library: the icon
//! and its menu are `screen_mark::tray`.

use super::*;

/// How long the tray menu takes to leave the screen after a click.
pub(crate) const TRAY_MENU_CLOSE_DELAY: Duration = Duration::from_millis(250);

impl App {
    pub(crate) fn update_tray_labels(&self) {
        if let Some(ref tray) = self.tray {
            tray.set_bindings(
                &self.config.hotkey.region,
                &self.config.hotkey.screenshot,
                &self.config.hotkey.last_region,
                &self.config.hotkey.scroll_capture,
            );
        }
    }

    pub(crate) fn process_tray_events(&mut self, event_loop: &ActiveEventLoop) {
        while let Ok(event) = self.tray_rx.try_recv() {
            let item = match event {
                TrayEvent::IconClicked => {
                    tracing::info!("Tray icon clicked — triggering capture");
                    self.request_capture(event_loop, CaptureKind::Region);
                    continue;
                }
                TrayEvent::Menu(item) => item,
            };
            use screen_mark::tray::Item;
            // Let the menu fade out first, or it ends up in the capture.
            let menu_gone = TRAY_MENU_CLOSE_DELAY;
            match item {
                Item::Region => self.request_capture_in(event_loop, CaptureKind::Region, menu_gone),
                Item::Screenshot => {
                    self.request_capture_in(event_loop, CaptureKind::Screenshot, menu_gone)
                }
                Item::LastRegion => {
                    self.request_capture_in(event_loop, CaptureKind::LastRegion, menu_gone)
                }
                Item::Window => self.request_capture_in(event_loop, CaptureKind::Window, menu_gone),
                Item::Scroll => self.request_capture_in(event_loop, CaptureKind::Scroll, menu_gone),
                Item::Retake => match self.state {
                    AppState::Retaking(_) => self.cancel_retake(),
                    _ => self.start_retake(event_loop, None),
                },
                Item::Delay(secs) => self.start_countdown(event_loop, secs, CaptureKind::Region),
                Item::EditFile => self.pick_image_to_edit(),
                Item::EditClipboard => match screen_mark::editor::from_clipboard() {
                    Ok(image) => self.open_editor(event_loop, image, None),
                    Err(e) => {
                        let spec = Spec::new(Kind::Info, "Nothing to mark up", e);
                        self.feedback(event_loop, spec, None);
                    }
                },
                Item::OpenFolder => {
                    let folder = self.config.save_folder();
                    if let Err(e) = std::fs::create_dir_all(&folder) {
                        let spec =
                            Spec::new(Kind::Error, "Can't open the save folder", e.to_string());
                        self.feedback(event_loop, spec, None);
                    } else {
                        toast::show_in_folder(&folder);
                    }
                }
                Item::History => self.open_history(event_loop),
                Item::Autostart => {
                    let new_state = !screen_mark::autostart::is_enabled();
                    match screen_mark::autostart::set_enabled(new_state) {
                        Ok(()) => {
                            if let Some(ref tray) = self.tray {
                                tray.set_autostart(new_state);
                            }
                        }
                        Err(e) => self.report_failure(event_loop, "Couldn't change auto-start", e),
                    }
                }
                Item::Settings => self.open_settings(event_loop, None),
                Item::Update => self.update_clicked(event_loop),
                Item::About => {
                    let version = env!("CARGO_PKG_VERSION");
                    let spec = Spec::new(
                        Kind::Info,
                        format!("Screen Mark {version}"),
                        "github.com/Real-Fruit-Snacks/screen-mark",
                    );
                    self.feedback(event_loop, spec, None);
                    open_url("https://github.com/Real-Fruit-Snacks/screen-mark");
                }
                Item::Quit => {
                    // Between moving the old version aside and the new one
                    // being in place there is no screen-mark.exe to start.
                    // Say so once; a second Quit goes through.
                    let installing = matches!(lock(&self.update).stage, UpdateStage::Installing(_));
                    if installing && !self.quit_warned {
                        self.quit_warned = true;
                        let spec = Spec::new(
                            Kind::Info,
                            "An update is being installed",
                            "Quitting now can leave it half done. Quit again to do it anyway.",
                        );
                        self.popup(event_loop, spec, None);
                        continue;
                    }
                    tracing::info!("Quit requested");
                    event_loop.exit();
                }
            }
        }
    }

    /// Show the tray's Retake item while some History capture has recorded
    /// UI elements, as Cancel retake while one is on its way.
    pub(crate) fn set_tray_retake(&self) {
        let item = if matches!(self.state, AppState::Retaking(_)) {
            tray::RetakeItem::Pending
        } else if self.retake_available {
            tray::RetakeItem::Shown
        } else {
            tray::RetakeItem::Hidden
        };
        if let Some(tray) = &self.tray {
            tray.set_retake(item);
        }
    }

    /// Work out again, on a worker thread, whether some History capture
    /// has recorded UI elements (`retake_seen_rx`).
    pub(crate) fn refresh_retake_available(&self) {
        if self.tray.is_none() || screen_mark::retake::unavailable().is_some() {
            return;
        }
        let tx = self.retake_seen_tx.clone();
        let wake = self.waker();
        std::thread::spawn(move || {
            let _ = tx.send(screen_mark::history::newest_with_anchors().is_some());
            wake();
        });
    }
}
