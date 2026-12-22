//! The backups of the open save, newest first, each with Compare and
//! Restore. Restoring asks first; the editor then backs up the current
//! file, copies the backup over it and reads the save again. The list is
//! read again whenever the editor writes the file (`generation` changes).

use super::confirm::{ButtonKind, Confirm, ConfirmButton};
use super::{Dialog, DialogResult};
use crate::actions::{AppAction, EditorAction};
use crate::app::Cx;
use crate::screens::editor::{format_size, short_time};
use crate::tasks::{self, Task};
use crate::theme::palette;
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Layout, RichText, Ui};
use prismatic_core::backup::{BackupEntry, BackupManager};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

enum List {
    Loading(Task<Result<Vec<BackupEntry>, String>>),
    Ready(Vec<BackupEntry>),
    Failed(String),
}

pub struct BackupsDialog {
    save: PathBuf,
    name: String,
    /// Unsaved edits a restore would throw away.
    unsaved: usize,
    list: List,
    /// Bumped by the editor after each write of the save.
    generation: Arc<AtomicU64>,
    seen: u64,
}

fn list(ctx: &egui::Context, save: &std::path::Path) -> List {
    let save = save.to_path_buf();
    List::Loading(tasks::spawn(ctx, "list-backups", move |_| {
        BackupManager::list_backups(&save).map_err(|e| e.to_string())
    }))
}

impl BackupsDialog {
    pub fn new(
        ctx: &egui::Context,
        save: PathBuf,
        name: impl Into<String>,
        unsaved: usize,
        generation: Arc<AtomicU64>,
    ) -> Self {
        let seen = generation.load(Ordering::Relaxed);
        Self {
            list: list(ctx, &save),
            save,
            name: name.into(),
            unsaved,
            generation,
            seen,
        }
    }
}

impl Dialog for BackupsDialog {
    fn width(&self) -> f32 {
        600.0
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, first_frame: bool) -> DialogResult {
        let p = palette(ui.ctx());
        let now = self.generation.load(Ordering::Relaxed);
        if now != self.seen {
            self.seen = now;
            // A restore discarded any edits.
            self.unsaved = 0;
            self.list = list(ui.ctx(), &self.save);
        }
        if let List::Loading(task) = &mut self.list {
            match task.poll().result {
                Some(Ok(entries)) => self.list = List::Ready(entries),
                Some(Err(e)) => self.list = List::Failed(e),
                None if task.is_finished() => {
                    self.list = List::Failed("listing stopped unexpectedly".into())
                }
                None => {}
            }
        }

        ui.label(widgets::title(&p, format!("Backups of {}", self.name)));
        ui.add_space(2.0);
        // The empty state says it in its own words.
        if !matches!(&self.list, List::Ready(e) if e.is_empty()) {
            ui.add(
                egui::Label::new(widgets::meta(
                    &p,
                    "Prismatic copies the save to save_backups before every write and keeps the newest 10.",
                ))
                .wrap(),
            );
        }
        ui.add_space(12.0);

        match &self.list {
            List::Loading(_) => {
                ui.allocate_ui(egui::vec2(ui.available_width(), 60.0), |ui| {
                    widgets::busy(ui, "Looking for backups…");
                });
            }
            List::Failed(e) => {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Couldn't list the backups: {e}.")).color(p.danger),
                    )
                    .wrap(),
                );
            }
            List::Ready(entries) if entries.is_empty() => {
                ui.allocate_ui(egui::vec2(ui.available_width(), 60.0), |ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("No backups yet. Prismatic makes one every time you save.")
                            .color(p.text),
                    );
                });
            }
            List::Ready(entries) => {
                let max_h = (ui.ctx().content_rect().height() * 0.5).max(160.0);
                egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (i, b) in entries.iter().enumerate() {
                            if i > 0 {
                                widgets::divider(ui);
                            }
                            let when = short_time(&b.modified);
                            ui.horizontal(|ui| {
                                ui.set_min_height(40.0);
                                ui.vertical(|ui| {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(&when)
                                            .color(p.text)
                                            .family(crate::fonts::tabular()),
                                    );
                                    let mut meta = format_size(b.size);
                                    if i == 0 {
                                        meta.push_str(" · newest");
                                    }
                                    ui.label(widgets::meta(&p, meta));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let restore = ui
                                        .button("Restore…")
                                        .accessible_name(format!("Restore the backup from {when}"));
                                    let compare = ui.button("Compare").accessible_name(format!(
                                        "Compare with the backup from {when}"
                                    ));
                                    if compare.clicked() {
                                        cx.actions.push(AppAction::Editor(
                                            EditorAction::CompareWith {
                                                path: PathBuf::from(&b.path),
                                                label: format!("the backup from {when}"),
                                                column: "Backup".into(),
                                            },
                                        ));
                                    }
                                    if restore.clicked() {
                                        let mut body =
                                            "The current file is backed up first.".to_string();
                                        if self.unsaved > 0 {
                                            let s = if self.unsaved == 1 { "" } else { "s" };
                                            body.push_str(&format!(
                                                " Your {} unsaved change{s} will be discarded.",
                                                self.unsaved
                                            ));
                                        }
                                        cx.open_dialog(
                                            Box::new(Confirm::new(
                                                format!("Restore the backup from {when}?"),
                                                body,
                                                vec![
                                                    ConfirmButton::cancel(),
                                                    ConfirmButton::new(
                                                        "Restore backup",
                                                        ButtonKind::Primary,
                                                        Some(AppAction::Editor(
                                                            EditorAction::RestoreBackup {
                                                                path: PathBuf::from(&b.path),
                                                                when: when.clone(),
                                                            },
                                                        )),
                                                    ),
                                                ],
                                                0,
                                            )),
                                            Some(restore.id),
                                        );
                                    }
                                });
                            });
                        }
                    });
            }
        }

        ui.add_space(14.0);
        let mut result = DialogResult::Open;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let close = ui.add(PrimaryButton::new("Close"));
            if first_frame {
                close.request_focus();
            }
            if close.clicked() {
                result = DialogResult::Close;
            }
        });
        result
    }
}
