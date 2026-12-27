//! The updater in the running app: checks in the background and reports
//! through [`Notifications`] and [`UpdateFlow::status`].
//!
//! - At startup ([`UpdateFlow::startup`]) per the update preference:
//!   **Automatic** checks, downloads and verifies in the background, then
//!   offers "Restart to update"; **Notify** checks and offers "Update";
//!   **Off** does nothing. Background failures are only logged.
//! - [`UpdateFlow::check_now`] is the manual check (Settings › General).
//!   Its result shows in Settings through [`UpdateFlow::status`], not as a
//!   toast: "You're on the latest version", "Version X is available", or
//!   the error with Retry. An error is never reported as "up to date".
//! - [`AppAction::InstallUpdate`] (the toast and Settings buttons)
//!   downloads if needed and installs; installing exits the app.
//! - A copy that can't update itself ([`crate::install::InstallKind::updates_itself`]) gets
//!   "Download" instead, in every mode: a link to the release
//!   ([`UpdateFlow::download_page`]).
//!
//! The check itself is a [`CheckFn`], so tests swap in one that never
//! touches the network ([`UpdateFlow::with_checker`]).

use super::{UpdateError, UpdateInfo, VerifiedUpdate};
use crate::actions::AppAction;
use crate::notify::{FlashKind, Notifications};
use crate::prefs::UpdateMode;
use crate::tasks::{self, Task};
use std::sync::Arc;

type Progress = (u64, Option<u64>);

/// Looks for an update: `Ok(None)` when the running version is the latest.
pub type CheckFn = Arc<dyn Fn() -> Result<Option<UpdateInfo>, UpdateError> + Send + Sync>;

/// What Settings shows next to "Check for updates".
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    /// Nothing checked yet in this session (or the result was cleared).
    Idle,
    Checking,
    /// The last manual check found nothing newer.
    UpToDate,
    Available {
        version: String,
        /// Prismatic installs it; otherwise it links to the download.
        installs: bool,
    },
    Downloading {
        version: String,
        /// 0–100, when the size is known.
        percent: Option<u8>,
    },
    /// Downloaded and verified, waiting for "Restart to update".
    Ready(String),
    Installing(String),
    /// The last manual check or download failed.
    Failed(String),
}

enum State {
    Idle,
    Checking {
        task: Task<Result<Option<UpdateInfo>, UpdateError>>,
        manual: bool,
    },
    /// Found; waiting for the user (Notify mode or a manual check).
    Available(UpdateInfo),
    Downloading {
        task: Task<Result<VerifiedUpdate, UpdateError>, Progress>,
        version: String,
        /// Install as soon as it is verified (the user asked to update).
        then_install: bool,
        percent: Option<u8>,
    },
    /// Downloaded and verified; waiting for "Restart to update".
    Ready(Box<VerifiedUpdate>),
    Installing {
        task: Task<UpdateError>,
        version: String,
    },
}

/// The outcome of the last manual check, kept while the state is idle.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    UpToDate,
    Failed(String),
}

pub struct UpdateFlow {
    state: State,
    mode: UpdateMode,
    checker: CheckFn,
    outcome: Option<Outcome>,
}

impl Default for UpdateFlow {
    /// Off, checking the real server when asked.
    fn default() -> Self {
        Self::with_checker(Arc::new(super::check))
    }
}

impl UpdateFlow {
    /// Off, using `checker` for manual checks (tests).
    pub fn with_checker(checker: CheckFn) -> Self {
        Self {
            state: State::Idle,
            mode: UpdateMode::Off,
            checker,
            outcome: None,
        }
    }

    /// Start the startup check unless the preference is Off. Debug builds
    /// never check on their own.
    pub fn startup(ctx: &egui::Context, mode: UpdateMode) -> Self {
        let mut flow = Self {
            mode,
            ..Self::default()
        };
        if mode != UpdateMode::Off && !cfg!(debug_assertions) {
            flow.spawn_check(ctx, false);
        }
        flow
    }

    /// Follow a change of the update preference. Only affects what happens
    /// after the next check; a running download carries on.
    pub fn set_mode(&mut self, mode: UpdateMode) {
        self.mode = mode;
    }

    /// "Check for updates" (and Retry).
    pub fn check_now(&mut self, ctx: &egui::Context) {
        match &self.state {
            State::Idle | State::Available(_) => self.spawn_check(ctx, true),
            State::Ready(_)
            | State::Checking { .. }
            | State::Downloading { .. }
            | State::Installing { .. } => {}
        }
    }

    /// True while checking, downloading or installing.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            State::Checking { .. } | State::Downloading { .. } | State::Installing { .. }
        )
    }

    pub fn status(&self) -> UpdateStatus {
        match &self.state {
            State::Idle => match &self.outcome {
                None => UpdateStatus::Idle,
                Some(Outcome::UpToDate) => UpdateStatus::UpToDate,
                Some(Outcome::Failed(e)) => UpdateStatus::Failed(e.clone()),
            },
            State::Checking { .. } => UpdateStatus::Checking,
            State::Available(info) => UpdateStatus::Available {
                version: info.version.to_string(),
                installs: info.kind.updates_itself(),
            },
            State::Downloading {
                version, percent, ..
            } => UpdateStatus::Downloading {
                version: version.clone(),
                percent: *percent,
            },
            State::Ready(update) => UpdateStatus::Ready(update.info().version.to_string()),
            State::Installing { version, .. } => UpdateStatus::Installing(version.clone()),
        }
    }

    /// Where to download the found update, for a copy that can't update itself.
    pub fn download_page(&self) -> Option<&str> {
        match &self.state {
            State::Available(info) if !info.kind.updates_itself() => Some(&info.url),
            _ => None,
        }
    }

    fn spawn_check(&mut self, ctx: &egui::Context, manual: bool) {
        let checker = Arc::clone(&self.checker);
        let task = tasks::spawn(ctx, "update-check", move |_| checker());
        self.outcome = None;
        self.state = State::Checking { task, manual };
    }

    fn spawn_download(&mut self, ctx: &egui::Context, info: UpdateInfo, then_install: bool) {
        let version = info.version.to_string();
        let task = tasks::spawn(ctx, "update-download", move |cx| {
            super::download_and_verify(&info, |done, total| cx.progress((done, total)))
        });
        self.state = State::Downloading {
            task,
            version,
            then_install,
            percent: None,
        };
    }

    fn spawn_install(&mut self, ctx: &egui::Context, update: VerifiedUpdate) {
        let version = update.info().version.to_string();
        // Off the UI thread: pkexec waits for a password. On success the
        // process exits from that thread.
        let task = tasks::spawn(ctx, "update-install", move |_| {
            match super::install(update) {
                Ok(()) => UpdateError::Install("the installer did not start".into()),
                Err(e) => e,
            }
        });
        self.state = State::Installing { task, version };
    }

    /// The Update / Restart to update buttons: install now, downloading
    /// first if needed.
    pub fn install_now(&mut self, ctx: &egui::Context, notify: &mut Notifications) {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Ready(update) => {
                notify.flash(
                    format!("Installing version {}…", update.info().version),
                    FlashKind::Info,
                );
                self.spawn_install(ctx, *update);
            }
            State::Available(info) => {
                notify.flash(
                    format!("Downloading version {}…", info.version),
                    FlashKind::Info,
                );
                self.spawn_download(ctx, info, true);
            }
            State::Downloading {
                task,
                version,
                percent,
                ..
            } => {
                // Already downloading in the background: install when done.
                self.state = State::Downloading {
                    task,
                    version,
                    then_install: true,
                    percent,
                };
            }
            other => self.state = other,
        }
    }

    /// Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context, notify: &mut Notifications) {
        match &mut self.state {
            State::Idle | State::Available(_) | State::Ready(_) => {}
            State::Checking { task, manual } => {
                let manual = *manual;
                let polled = task.poll();
                let finished = task.is_finished();
                match polled.result {
                    Some(Ok(Some(info))) => {
                        let installs = info.kind.updates_itself();
                        if self.mode == UpdateMode::Auto && !manual && installs {
                            self.spawn_download(ctx, info, false);
                        } else {
                            if !manual {
                                notify.info_with_action(
                                    format!("Version {} is available", info.version),
                                    if installs { "Update" } else { "Download" },
                                    AppAction::InstallUpdate,
                                );
                            }
                            self.state = State::Available(info);
                        }
                    }
                    Some(Ok(None)) => {
                        if manual {
                            self.outcome = Some(Outcome::UpToDate);
                        }
                        self.state = State::Idle;
                    }
                    Some(Err(e)) => {
                        let message = format!("Couldn't check for updates: {e}.");
                        if manual {
                            self.outcome = Some(Outcome::Failed(message));
                        } else {
                            eprintln!("prismatic: {message}");
                        }
                        self.state = State::Idle;
                    }
                    None if finished => self.state = State::Idle,
                    None => {}
                }
            }
            State::Downloading {
                task,
                then_install,
                percent,
                ..
            } => {
                let then_install = *then_install;
                let polled = task.poll();
                if let Some((done, Some(total))) = polled.progress.last().copied() {
                    if let Some(p) = (done.min(total) * 100).checked_div(total) {
                        *percent = Some(p as u8);
                    }
                }
                let finished = task.is_finished();
                match polled.result {
                    Some(Ok(update)) if then_install => self.spawn_install(ctx, update),
                    Some(Ok(update)) => {
                        offer_restart(notify, &update.info().version.to_string());
                        self.state = State::Ready(Box::new(update));
                    }
                    Some(Err(e)) => {
                        let message = format!("Couldn't download the update: {e}.");
                        if then_install {
                            notify.error(message.clone());
                            self.outcome = Some(Outcome::Failed(message));
                        } else {
                            eprintln!("prismatic: {message}");
                        }
                        self.state = State::Idle;
                    }
                    None if finished => self.state = State::Idle,
                    None => {}
                }
            }
            State::Installing { task, .. } => {
                let polled = task.poll();
                let finished = task.is_finished();
                if let Some(e) = polled.result {
                    notify.error(e.to_string());
                    self.outcome = Some(Outcome::Failed(format!("{e}.")));
                    self.state = State::Idle;
                } else if finished {
                    self.state = State::Idle;
                }
            }
        }
    }
}

fn offer_restart(notify: &mut Notifications, version: &str) {
    notify.info_with_action(
        format!("Version {version} is ready to install"),
        "Restart to update",
        AppAction::InstallUpdate,
    );
}
