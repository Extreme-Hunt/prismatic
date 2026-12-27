//! The backups of the open save, newest first: when each was made, its size
//! and what is different in it, with Compare and Restore. Restoring asks
//! first; the editor then backs up the current file, copies the backup over
//! it and reads the save again. The list is read again whenever the editor
//! writes the file.

use super::sheet;
use super::{day_time, format_size};
use crate::actions::{AppAction, EditorAction};
use crate::app::Cx;
use crate::dialogs::confirm::{ButtonKind, Confirm, ConfirmButton};
use crate::editor::compare;
use crate::editor::model::Document;
use crate::fonts::role;
use crate::tasks::{self, Task};
use crate::theme::palette;
use crate::widgets;
use egui::{Align, Layout, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use prismatic_core::backup::{BackupEntry, BackupManager};
use prismatic_core::engines::EnginePlugin;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ROW_H: f32 = 46.0;
const MAX_WIDTH: f32 = 980.0;

enum List {
    Loading,
    Ready(Vec<BackupEntry>),
    Failed(String),
}

/// (backup path, what differs).
type Finding = (String, String);
type Listed = Result<Vec<BackupEntry>, String>;

/// The open save's backups; kept while the save is open, for the count in
/// the rail.
pub struct Backups {
    save: PathBuf,
    list: List,
    /// Reading the folder; the list so far stays until it is done.
    reading: Option<Task<Listed>>,
    /// What differs from the open save, by backup path, and the document
    /// revision that was compared.
    findings: HashMap<String, String>,
    compared: Option<u64>,
    comparing: Option<Task<(), Finding>>,
}

impl Backups {
    pub fn new(ctx: &egui::Context, save: PathBuf) -> Self {
        Self {
            list: List::Loading,
            reading: Some(list(ctx, &save)),
            save,
            findings: HashMap::new(),
            compared: None,
            comparing: None,
        }
    }

    /// List again after a write.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        self.reading = Some(list(ctx, &self.save));
    }

    pub fn entries(&self) -> &[BackupEntry] {
        match &self.list {
            List::Ready(entries) => entries,
            _ => &[],
        }
    }

    /// How many there are, once listed.
    pub fn count(&self) -> Option<usize> {
        match &self.list {
            List::Ready(entries) => Some(entries.len()),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.list, List::Loading)
    }

    pub fn poll(&mut self) {
        if let Some(task) = &mut self.reading {
            let result = match task.poll().result {
                None if task.is_finished() => Some(Err("listing stopped unexpectedly".into())),
                r => r,
            };
            if let Some(result) = result {
                self.reading = None;
                self.list = match result {
                    Ok(entries) => List::Ready(entries),
                    Err(e) => List::Failed(e),
                };
                // Compare the new list, even if the save is the same.
                self.compared = None;
            }
        }
        if let Some(task) = &mut self.comparing {
            let polled = task.poll();
            self.findings.extend(polled.progress);
            if polled.result.is_some() || task.is_finished() {
                self.comparing = None;
            }
        }
    }

    /// Work out in the background what each backup has different, once per
    /// state of the open save.
    fn compare(
        &mut self,
        ctx: &egui::Context,
        plugin: &Arc<dyn EnginePlugin>,
        game_dir: &Path,
        doc: &Document,
    ) {
        if self.compared == Some(doc.revision()) || self.entries().is_empty() {
            return;
        }
        self.compared = Some(doc.revision());
        let paths: Vec<String> = self.entries().iter().map(|b| b.path.clone()).collect();
        let (plugin, dir) = (Arc::clone(plugin), game_dir.to_path_buf());
        let open = doc.data().clone();
        self.comparing = Some(tasks::spawn(ctx, "compare-backups", move |cx| {
            for path in paths {
                if cx.is_cancelled() {
                    return;
                }
                let found = match plugin.parse_save(Path::new(&path), &dir) {
                    Ok(theirs) => compare::summary(&open, &theirs),
                    Err(_) => "Can't be read".to_string(),
                };
                cx.progress((path, found));
            }
        }));
    }

    /// The page. `findings` is false for engines whose saves Prismatic can't
    /// compare value by value (SQLite).
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        cx: &mut Cx<'_>,
        name: &str,
        doc: &Document,
        unsaved: usize,
        plugin: &Arc<dyn EnginePlugin>,
        game_dir: &Path,
        findings: bool,
    ) {
        let p = palette(ui.ctx());
        if findings {
            self.compare(ui.ctx(), plugin, game_dir, doc);
        }
        sheet::heading(ui, &format!("Backups of {name}"), |_| {});
        let entries = match &self.list {
            List::Loading => {
                widgets::busy(ui, "Looking for backups…");
                return;
            }
            List::Failed(e) => {
                let text = format!("Couldn't list the backups: {e}.");
                ui.add(egui::Label::new(RichText::new(text).color(p.danger)).wrap());
                return;
            }
            List::Ready(entries) if entries.is_empty() => {
                ui.label(
                    RichText::new("No backups yet. Prismatic makes one every time you save.")
                        .color(p.text),
                );
                return;
            }
            List::Ready(entries) => entries,
        };
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Prismatic copies the save to save_backups before every write and keeps the newest 10.",
                )
                .color(p.text_secondary),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        sheet::table(ui, MAX_WIDTH, |ui| {
            let mut table = TableBuilder::new(ui)
                .id_salt("backups")
                .striped(false)
                .auto_shrink([false, true])
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::exact(160.0))
                .column(Column::exact(100.0));
            if findings {
                table = table.column(Column::remainder().at_least(80.0).clip(true));
            }
            let actions_w = 196.0;
            table = table.column(if findings {
                Column::exact(actions_w)
            } else {
                Column::remainder().at_least(actions_w)
            });
            table
                .header(sheet::HEAD_H, |mut h| {
                    h.col(|ui| sheet::head(ui, &p, "Made", false));
                    h.col(|ui| sheet::head(ui, &p, "Size", true));
                    if findings {
                        h.col(|ui| sheet::head(ui, &p, "Different from the open save", false));
                    }
                    h.col(|ui| sheet::bottom_line(ui, &p, ui.max_rect()));
                })
                .body(|body| {
                    body.rows(ROW_H, entries.len(), |mut row| {
                        let b = &entries[row.index()];
                        let when = day_time(&b.modified);
                        row.col(|ui| {
                            sheet::bottom_line(ui, &p, ui.max_rect());
                            sheet::text_cell(ui, widgets::section(&p, when.as_str()), false);
                        });
                        row.col(|ui| {
                            sheet::bottom_line(ui, &p, ui.max_rect());
                            let size = RichText::new(format_size(b.size))
                                .text_style(role::numeric_meta())
                                .color(p.text_secondary);
                            sheet::text_cell(ui, size, true);
                        });
                        if findings {
                            row.col(|ui| {
                                sheet::bottom_line(ui, &p, ui.max_rect());
                                let found = self.findings.get(&b.path);
                                let text = found.map_or("Comparing…", String::as_str);
                                let color = if found.is_some_and(|f| f != compare::SAME) {
                                    p.text
                                } else {
                                    p.text_secondary
                                };
                                sheet::text_cell(ui, RichText::new(text).color(color), false)
                                    .on_hover_text(text);
                            });
                        }
                        row.col(|ui| {
                            sheet::bottom_line(ui, &p, ui.max_rect());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let restore = ui
                                    .button("Restore…")
                                    .accessible_name(format!("Restore the backup from {when}"));
                                let compare = ui.button("Compare").accessible_name(format!(
                                    "Compare with the backup from {when}"
                                ));
                                if compare.clicked() {
                                    cx.actions
                                        .push(AppAction::Editor(EditorAction::CompareWith {
                                            path: PathBuf::from(&b.path),
                                            label: format!("Backup from {when}"),
                                            column: "Backup".into(),
                                        }));
                                }
                                if restore.clicked() {
                                    let dialog = confirm(b, &when, unsaved);
                                    cx.open_dialog(Box::new(dialog), Some(restore.id));
                                }
                            });
                        });
                    });
                });
        });
    }
}

fn confirm(b: &BackupEntry, when: &str, unsaved: usize) -> Confirm {
    let mut body = "The current file is backed up first.".to_string();
    if unsaved > 0 {
        let s = if unsaved == 1 { "" } else { "s" };
        body.push_str(&format!(
            " Your {unsaved} unsaved change{s} will be discarded."
        ));
    }
    Confirm::new(
        format!("Restore the backup from {when}?"),
        body,
        vec![
            ConfirmButton::cancel(),
            ConfirmButton::new(
                "Restore backup",
                // Red only when edits are lost; the file itself is safe.
                if unsaved > 0 {
                    ButtonKind::Danger
                } else {
                    ButtonKind::Primary
                },
                Some(AppAction::Editor(EditorAction::RestoreBackup {
                    path: PathBuf::from(&b.path),
                    when: when.to_string(),
                })),
            ),
        ],
        0,
    )
}

fn list(ctx: &egui::Context, save: &Path) -> Task<Listed> {
    let save = save.to_path_buf();
    tasks::spawn(ctx, "list-backups", move |_| {
        BackupManager::list_backups(&save).map_err(|e| e.to_string())
    })
}
