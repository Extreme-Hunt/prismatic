//! The updater in the running app: checks in the background and reports
//! through [`Notifications`].
//!
//! - At startup ([`UpdateFlow::startup`]) per the update preference:
//!   **Automatic** checks, downloads and verifies in the background, then
//!   offers "Restart to update"; **Notify** checks and offers "Update";
//!   **Off** does nothing. Background failures are only logged.
//! - [`UpdateFlow::check_now`] is the manual check (Settings, Phase 4): it
//!   also reports "up to date" and errors.
//! - [`AppAction::InstallUpdate`] (the toast buttons) downloads if needed and
//!   installs; installing exits the app.

use super::{UpdateError, UpdateInfo, VerifiedUpdate};
use crate::actions::AppAction;
use crate::notify::{FlashKind, Notifications};
use crate::prefs::UpdateMode;
use crate::tasks::{self, Task};

type Progress = (u64, Option<u64>);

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
    },
    /// Downloaded and verified; waiting for "Restart to update".
    Ready(Box<VerifiedUpdate>),
    Installing(Task<UpdateError>),
}

pub struct UpdateFlow {
    state: State,
    mode: UpdateMode,
}

impl Default for UpdateFlow {
    fn default() -> Self {
        Self {
            state: State::Idle,
            mode: UpdateMode::Off,
        }
    }
}

impl UpdateFlow {
    /// Start the startup check unless the preference is Off. Debug builds
    /// never check on their own.
    pub fn startup(ctx: &egui::Context, mode: UpdateMode) -> Self {
        let mut flow = Self {
            state: State::Idle,
            mode,
        };
        if mode != UpdateMode::Off && !cfg!(debug_assertions) {
            flow.spawn_check(ctx, false);
        }
        flow
    }

    /// "Check for updates": reports the result whatever it is.
    pub fn check_now(&mut self, ctx: &egui::Context, notify: &mut Notifications) {
        match &self.state {
            State::Idle | State::Available(_) => self.spawn_check(ctx, true),
            State::Ready(update) => offer_restart(notify, &update.info().version.to_string()),
            State::Checking { .. } | State::Downloading { .. } | State::Installing(_) => {}
        }
    }

    /// True while checking, downloading or installing.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            State::Checking { .. } | State::Downloading { .. } | State::Installing(_)
        )
    }

    fn spawn_check(&mut self, ctx: &egui::Context, manual: bool) {
        let task = tasks::spawn(ctx, "update-check", |_| super::check());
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
        };
    }

    fn spawn_install(&mut self, ctx: &egui::Context, update: VerifiedUpdate) {
        // Off the UI thread: pkexec waits for a password. On success the
        // process exits from that thread.
        let task = tasks::spawn(ctx, "update-install", move |_| {
            match super::install(update) {
                Ok(()) => UpdateError::Install("the installer did not start".into()),
                Err(e) => e,
            }
        });
        self.state = State::Installing(task);
    }

    /// The toast buttons: install now, downloading first if needed.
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
            State::Downloading { task, version, .. } => {
                // Already downloading in the background: install when done.
                self.state = State::Downloading {
                    task,
                    version,
                    then_install: true,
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
                        if self.mode == UpdateMode::Auto && !manual {
                            self.spawn_download(ctx, info, false);
                        } else {
                            notify.info_with_action(
                                format!("Version {} is available", info.version),
                                "Update",
                                AppAction::InstallUpdate,
                            );
                            self.state = State::Available(info);
                        }
                    }
                    Some(Ok(None)) => {
                        if manual {
                            notify.flash(
                                format!("Prismatic {} is up to date", super::CURRENT_VERSION),
                                FlashKind::Success,
                            );
                        }
                        self.state = State::Idle;
                    }
                    Some(Err(e)) => {
                        report(notify, manual, format!("Couldn't check for updates: {e}"));
                        self.state = State::Idle;
                    }
                    None if finished => self.state = State::Idle,
                    None => {}
                }
            }
            State::Downloading {
                task, then_install, ..
            } => {
                let then_install = *then_install;
                let polled = task.poll();
                let finished = task.is_finished();
                match polled.result {
                    Some(Ok(update)) if then_install => self.spawn_install(ctx, update),
                    Some(Ok(update)) => {
                        offer_restart(notify, &update.info().version.to_string());
                        self.state = State::Ready(Box::new(update));
                    }
                    Some(Err(e)) => {
                        report(
                            notify,
                            then_install,
                            format!("Couldn't download the update: {e}"),
                        );
                        self.state = State::Idle;
                    }
                    None if finished => self.state = State::Idle,
                    None => {}
                }
            }
            State::Installing(task) => {
                let polled = task.poll();
                let finished = task.is_finished();
                if let Some(e) = polled.result {
                    notify.error(e.to_string());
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

/// Errors the user asked about become toasts; background ones are logged.
fn report(notify: &mut Notifications, user_asked: bool, message: String) {
    if user_asked {
        notify.error(message);
    } else {
        eprintln!("prismatic: {message}");
    }
}
