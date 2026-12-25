//! Updates as the app runs them: the tray's update item, the check once a
//! day, installing on a worker thread and restarting; and
//! `screen-mark update`.
//!
//! Part of the `screen-mark` program (`main.rs`), not the library: finding,
//! checking and installing a release is `screen_mark::update`.

use super::*;

/// `[updates] auto_check`: the first look after starting, and how often
/// after that.
pub(crate) const FIRST_UPDATE_CHECK: Duration = Duration::from_secs(60);
pub(crate) const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Where an update stands. The worker threads write it; the event loop
/// reads it when a job finishes (`update_progress`).
#[derive(Default)]
pub(crate) struct UpdateStatus {
    pub(crate) stage: UpdateStage,
    /// A result to show, and whether the user asked for it. One they asked
    /// for is shown whatever `notifications` says.
    pub(crate) news: Option<(Spec, bool)>,
}

#[derive(Default, Clone)]
pub(crate) enum UpdateStage {
    /// Nothing is known: no check yet, or the last one found nothing.
    #[default]
    Unknown,
    Checking,
    /// A newer release, verified and ready to install.
    Available(Release),
    Installing(Version),
    /// The new version is in place at this path; a restart runs it.
    Installed(Version, std::path::PathBuf),
}

pub(crate) fn lock(status: &Mutex<UpdateStatus>) -> MutexGuard<'_, UpdateStatus> {
    status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether this copy of screen-mark can replace itself with a new version
/// (not one a package manager owns, or a development build).
fn installs_updates() -> bool {
    update::running_copy().is_ok_and(|(_, kind)| kind.installs())
}

impl App {
    /// The tray's update item, or a click on an update popup: whatever
    /// comes next.
    pub(crate) fn update_clicked(&mut self, event_loop: &ActiveEventLoop) {
        let stage = lock(&self.update).stage.clone();
        match stage {
            UpdateStage::Unknown => self.check_for_updates(true),
            UpdateStage::Checking | UpdateStage::Installing(_) => {}
            UpdateStage::Available(release) => self.install_update(event_loop, release),
            UpdateStage::Installed(_, exe) => self.restart_into(event_loop, &exe),
        }
        self.update_progress(event_loop);
    }

    /// Look for a newer release, on a worker thread. `asked`: the user
    /// clicked for it and gets an answer either way. A check nobody asked
    /// for only speaks up when there is something new.
    pub(crate) fn check_for_updates(&mut self, asked: bool) {
        lock(&self.update).stage = UpdateStage::Checking;
        update::set_proxy(&self.config.updates.proxy);
        let status = Arc::clone(&self.update);
        let source = Source::from_setting(&self.config.updates.url);
        self.spawn_job(None, move || {
            let running = Version::running();
            let (stage, news) = match update::check(&source, running, &update::keys::trusted()) {
                Ok(Check::Available(release)) => {
                    let version = release.version();
                    tracing::info!("Screen Mark {version} is available");
                    let hint = if installs_updates() {
                        "Click to install it, or use the tray menu"
                    } else {
                        "Click to see how to get it"
                    };
                    let mut spec = Spec::new(
                        Kind::Info,
                        format!("Screen Mark {version} is available"),
                        format!("You have {running}"),
                    )
                    .hint(hint)
                    .click(Click::Update);
                    spec.duration = Duration::from_secs(12);
                    (UpdateStage::Available(release), Some(spec))
                }
                Ok(Check::UpToDate { latest }) => {
                    tracing::info!("No update: the newest release is {latest}");
                    let detail = if latest == running {
                        format!("{running} is the newest version")
                    } else {
                        format!("You have {running}; the newest release is {latest}")
                    };
                    let spec = Spec::new(Kind::Success, "Screen Mark is up to date", detail);
                    (UpdateStage::Unknown, asked.then_some(spec))
                }
                Err(e) => {
                    tracing::warn!("Couldn't check for updates: {e}");
                    let spec = failure_spec("Couldn't check for updates", sentence(&e.to_string()));
                    (UpdateStage::Unknown, asked.then_some(spec))
                }
            };
            let mut status = lock(&status);
            status.stage = stage;
            status.news = news.map(|spec| (spec, asked));
            None
        });
    }

    /// Download `release` and put it in place, on a worker thread.
    fn install_update(&mut self, event_loop: &ActiveEventLoop, release: Release) {
        update::set_proxy(&self.config.updates.proxy);
        let version = release.version();
        let (exe, kind) = match update::running_copy() {
            Ok(found) => found,
            Err(e) => {
                return self.report_failure(event_loop, "Couldn't update", sentence(&e.to_string()))
            }
        };
        if let Some(reason) = kind.reason() {
            // Not a copy screen-mark replaces by itself: say why, and show
            // where the release is unless a package manager brings it.
            let title = format!("Screen Mark {version} is available");
            self.popup(
                event_loop,
                Spec::new(Kind::Info, title, sentence(&reason)),
                None,
            );
            if !matches!(kind, update::Kind::Managed(_)) {
                open_url(&release.page());
            }
            return;
        }

        lock(&self.update).stage = UpdateStage::Installing(version);
        self.quit_warned = false;
        let spec = Spec::new(
            Kind::Info,
            format!("Downloading Screen Mark {version}"),
            "Screen Mark will restart after installation",
        );
        self.popup(event_loop, spec, None);
        let status = Arc::clone(&self.update);
        self.spawn_job(None, move || {
            let result = update::install(&release, &exe, kind);
            let mut status = lock(&status);
            match result {
                Ok(()) => {
                    tracing::info!("Screen Mark {version} is installed at {}", exe.display());
                    status.stage = UpdateStage::Installed(version, exe);
                }
                Err(e) => {
                    tracing::error!("The update to {version} failed: {e}");
                    status.stage = UpdateStage::Available(release);
                    let spec =
                        failure_spec("The update wasn't installed", sentence(&e.to_string()));
                    status.news = Some((spec, true));
                }
            }
            None
        });
    }

    /// Keep the tray's update item saying what a click on it does, show
    /// what a finished check or install has to say, and restart once an
    /// update is in place.
    pub(crate) fn update_progress(&mut self, event_loop: &ActiveEventLoop) {
        let (stage, news) = {
            let mut status = lock(&self.update);
            (status.stage.clone(), status.news.take())
        };
        let label = match &stage {
            UpdateStage::Unknown => tray::UPDATE_LABEL.to_string(),
            UpdateStage::Checking => "Checking for updates\u{2026}".to_string(),
            UpdateStage::Available(release) if installs_updates() => {
                format!("Install Screen Mark {}", release.version())
            }
            UpdateStage::Available(release) => format!("Get Screen Mark {}", release.version()),
            UpdateStage::Installing(version) => format!("Installing Screen Mark {version}\u{2026}"),
            UpdateStage::Installed(version, _) => format!("Restart to use Screen Mark {version}"),
        };
        if label != self.update_label {
            if let Some(ref tray) = self.tray {
                tray.set_update(&label);
            }
            self.update_label = label;
        }

        if let Some((mut spec, asked)) = news {
            if asked {
                self.popup(event_loop, spec, None);
            } else {
                // A system notification can't be clicked.
                if self.config.notification_mode() == screen_mark::config::NotificationMode::System
                {
                    spec.hint = "It is in the tray menu".to_string();
                }
                self.feedback(event_loop, spec, None);
            }
        }

        if let UpdateStage::Installed(version, exe) = stage {
            if !self.restart_handled {
                self.restart_handled = true;
                let busy = self.overlay_window.is_some()
                    || self.countdown.is_some()
                    || self.state.busy()
                    || !self.capture_at.is_empty()
                    || !self.pinned_windows.is_empty()
                    || self.settings_window.is_some()
                    || self.history_window.is_some()
                    || self.jobs_pending > 0;
                if busy {
                    // Not in the middle of a capture, and not with pins up.
                    let spec = Spec::new(
                        Kind::Success,
                        format!("Screen Mark {version} is installed"),
                        "The new version starts when you reopen Screen Mark",
                    )
                    .hint("Click to restart now, or use the tray menu")
                    .click(Click::Update);
                    self.popup(event_loop, spec, None);
                } else {
                    self.restart_into(event_loop, &exe);
                }
            }
        }
    }

    /// Start the version an update put at `exe`, and leave. The new one
    /// waits for this one to be gone (`update::UPDATED_FROM`).
    fn restart_into(&mut self, event_loop: &ActiveEventLoop, exe: &std::path::Path) {
        tracing::info!("Restarting into {}", exe.display());
        let started = std::process::Command::new(exe)
            .env(update::UPDATED_FROM, Version::running().to_string())
            .spawn();
        match started {
            Ok(_) => event_loop.exit(),
            Err(e) => self.report_failure(
                event_loop,
                "Couldn't restart Screen Mark",
                format!("{e}. Quit and start it again to finish the update."),
            ),
        }
    }
}

/// `screen-mark update`: look for a newer release and, unless `check_only`,
/// install it.
pub(crate) fn run_cli_update(check_only: bool, from: Option<String>) {
    let config = Config::load();
    update::set_proxy(&config.updates.proxy);
    let source = match from {
        Some(place) => Source::from_setting(&place),
        None => Source::from_setting(&config.updates.url),
    };
    let running = Version::running();
    let release = match update::check(&source, running, &update::keys::trusted()) {
        Ok(Check::Available(release)) => release,
        Ok(Check::UpToDate { latest }) if latest == running => {
            println!("[ok] Screen Mark {running} is up to date.");
            return;
        }
        Ok(Check::UpToDate { latest }) => {
            println!("[i] Screen Mark {running} is newer than the latest release ({latest}).");
            return;
        }
        Err(e) => {
            eprintln!("[x] Couldn't check for updates: {e}");
            std::process::exit(1);
        }
    };
    let version = release.version();
    println!("[i] Screen Mark {version} is available. You have {running}.");
    if check_only {
        return;
    }

    let installed = update::running_copy().and_then(|(exe, kind)| {
        println!("[i] Installing Screen Mark {version}...");
        update::install(&release, &exe, kind)
    });
    match installed {
        Ok(()) => println!("[ok] Screen Mark {version} is installed. Restart the app to use it."),
        Err(e) => {
            eprintln!("[x] The update wasn't installed: {e}");
            eprintln!("[i] Download Screen Mark from {}", release.page());
            std::process::exit(1);
        }
    }
}
