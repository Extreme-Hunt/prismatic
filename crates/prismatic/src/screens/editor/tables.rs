//! The SQLite grid: the database's tables with their row counts, and the
//! chosen table a page at a time (page size from the preferences).
//!
//! - Click a cell (or focus it and press Enter) to edit it; Enter keeps the
//!   value, Esc cancels. Edited cells are tinted and marked until saved.
//! - The keyboard moves a cell cursor: arrow keys move it, Tab / Shift+Tab
//!   go to the next / previous cell (wrapping to the next row), and while
//!   editing Tab keeps the value and moves on. Focus returns to the cell
//!   after Enter or Esc.
//! - Edits wait in [`Pending`] across tables and pages and count as unsaved
//!   changes: the top bar's Save and Ctrl+S write them with `update_rows`,
//!   and the app asks before anything would discard them. The grid's own
//!   bar shows the count with Discard and Save. They aren't listed in the
//!   changes pane, which is hidden for SQLite: adding and deleting rows
//!   write at once, so the database has no undo history to show there.
//! - "Add row" and "Delete N rows" (after a confirmation naming the count)
//!   write straight away; every write backs the database up first.

use super::cells;
use crate::actions::{AppAction, EditorAction};
use crate::dialogs::confirm::{ButtonKind, Confirm, ConfirmButton};
use crate::dialogs::Dialog;
use crate::editor::sqlite::{
    cell_text, edit_text, is_blob, page_count, page_label, parse_cell, Pending,
};
use crate::tasks::{self, Task};
use crate::theme::{mix, palette, Palette};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Id, Key, Layout, Margin, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular as icon;
use prismatic_core::engines::sqlite::TableMeta;
use prismatic_core::sqlite_edit::{self, TableQueryResult};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const ROW_H: f32 = 30.0;
const LIST_W: f32 = 220.0;
/// Cell text longer than this is cut, with the whole value in a tooltip.
const CELL_CHARS: usize = 60;

/// Which page of which table, as of which write.
type PageKey = (String, usize, usize, u64);

enum JobKind {
    Save {
        count: usize,
        then: Option<AppAction>,
    },
    Insert {
        table: String,
    },
    Delete {
        table: String,
        rowids: Vec<i64>,
    },
}

struct Job {
    kind: JobKind,
    task: Task<Result<i64, String>>,
}

struct Editing {
    rowid: i64,
    column: String,
    text: String,
    focus: bool,
}

/// A finished write, for the editor to report.
pub struct Done {
    pub message: Result<String, (String, Option<AppAction>)>,
    /// The file changed (refresh the save list and the backups).
    pub wrote: bool,
    pub then: Option<AppAction>,
}

#[derive(Default)]
pub struct State {
    pending: Pending,
    table: Option<String>,
    page: usize,
    /// Bumped after each write so the page is read again.
    generation: u64,
    loading: Option<(PageKey, Task<Result<TableQueryResult, String>>)>,
    loaded: Option<(PageKey, TableQueryResult)>,
    error: Option<String>,
    /// Row counts read since the save was parsed (after adds and deletes).
    counts: HashMap<String, i64>,
    editing: Option<Editing>,
    /// Selected rows of the current table, by rowid.
    selected: BTreeSet<i64>,
    job: Option<Job>,
    /// After adding a row: show the last page.
    to_last_page: bool,
    /// Give this cell (rowid, column) keyboard focus when it is drawn.
    focus_cell: Option<(i64, String)>,
    /// Scroll this row of the page into view (with `focus_cell`).
    scroll_to: Option<usize>,
}

/// Where a cell sits in the page, for moving the cell cursor.
struct Nav<'a> {
    rowids: &'a [i64],
    /// The editable columns (the rowid column is not one).
    columns: &'a [String],
    row: usize,
    col: usize,
}

#[derive(Clone, Copy)]
enum Move {
    Up,
    Down,
    Left,
    Right,
    Next,
    Prev,
}

impl Nav<'_> {
    /// The (row, column) index after `m`, or `None` at the edge.
    fn target(&self, m: Move) -> Option<(usize, usize)> {
        let (rows, cols) = (self.rowids.len(), self.columns.len());
        let (r, c) = (self.row, self.col);
        match m {
            Move::Up => r.checked_sub(1).map(|r| (r, c)),
            Move::Down => (r + 1 < rows).then_some((r + 1, c)),
            Move::Left => c.checked_sub(1).map(|c| (r, c)),
            Move::Right => (c + 1 < cols).then_some((r, c + 1)),
            Move::Next if c + 1 < cols => Some((r, c + 1)),
            Move::Next => (r + 1 < rows).then_some((r + 1, 0)),
            Move::Prev if c > 0 => Some((r, c - 1)),
            Move::Prev => r.checked_sub(1).map(|r| (r, cols - 1)),
        }
    }

    fn is_first(&self) -> bool {
        self.row == 0 && self.col == 0
    }

    fn is_last(&self) -> bool {
        self.row + 1 == self.rowids.len() && self.col + 1 == self.columns.len()
    }
}

impl State {
    /// Move the cell cursor to the target of `m`, if there is one.
    fn go(&mut self, nav: &Nav<'_>, m: Move) {
        if let Some((r, c)) = nav.target(m) {
            self.focus_cell = Some((nav.rowids[r], nav.columns[c].clone()));
            self.scroll_to = Some(r);
        }
    }
}

impl State {
    pub fn unsaved(&self) -> usize {
        self.pending.len()
    }

    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn is_saving(&self) -> bool {
        matches!(
            self.job,
            Some(Job {
                kind: JobKind::Save { .. },
                ..
            })
        )
    }

    /// Drop the pending edits and read the page again.
    pub fn discard(&mut self) {
        self.pending.clear();
        self.editing = None;
        self.generation += 1;
    }

    pub fn save(&mut self, ctx: &egui::Context, db: &Path, then: Option<AppAction>) -> bool {
        if self.job.is_some() || self.pending.is_empty() {
            return false;
        }
        let changes = self.pending.changes();
        let count = changes.len();
        let db = db.to_path_buf();
        let task = tasks::spawn(ctx, "sqlite-save", move |_| {
            sqlite_edit::update_rows(&db, &changes)
                .map(|n| n as i64)
                .map_err(|e| e.to_string())
        });
        self.job = Some(Job {
            kind: JobKind::Save { count, then },
            task,
        });
        true
    }

    fn insert(&mut self, ctx: &egui::Context, db: &Path, table: &str) {
        if self.job.is_some() {
            return;
        }
        let (db, t) = (db.to_path_buf(), table.to_string());
        let task = tasks::spawn(ctx, "sqlite-insert", move |_| {
            sqlite_edit::insert_row(&db, &t).map_err(|e| e.to_string())
        });
        self.job = Some(Job {
            kind: JobKind::Insert {
                table: table.to_string(),
            },
            task,
        });
    }

    /// Delete rows (already confirmed).
    pub fn delete(&mut self, ctx: &egui::Context, db: &Path, table: String, rowids: Vec<i64>) {
        if self.job.is_some() || rowids.is_empty() {
            return;
        }
        let (db2, t, ids) = (db.to_path_buf(), table.clone(), rowids.clone());
        let task = tasks::spawn(ctx, "sqlite-delete", move |_| {
            sqlite_edit::delete_rows(&db2, &t, &ids)
                .map(|n| n as i64)
                .map_err(|e| e.to_string())
        });
        self.job = Some(Job {
            kind: JobKind::Delete { table, rowids },
            task,
        });
    }

    /// Check on the page being read and on a running write.
    pub fn poll(&mut self) -> Option<Done> {
        if let Some((key, task)) = &mut self.loading {
            let result = task.poll().result;
            if result.is_some() || task.is_finished() {
                let key = key.clone();
                self.loading = None;
                match result {
                    Some(Ok(page)) => {
                        self.counts.insert(key.0.clone(), page.total_rows);
                        self.error = None;
                        self.loaded = Some((key, page));
                    }
                    Some(Err(e)) => self.error = Some(e),
                    None => self.error = Some("reading stopped unexpectedly".into()),
                }
            }
        }
        let job = self.job.as_mut()?;
        let result = match job.task.poll().result {
            Some(r) => r,
            None if job.task.is_finished() => Err("the write stopped unexpectedly".into()),
            None => return None,
        };
        let job = self.job.take()?;
        self.generation += 1;
        let plural = |n: usize, one: &str, many: &str| {
            if n == 1 {
                format!("1 {one}")
            } else {
                format!("{n} {many}")
            }
        };
        Some(match (job.kind, result) {
            (JobKind::Save { count, then }, Ok(_)) => {
                self.pending.clear();
                Done {
                    message: Ok(format!(
                        "Saved {}. Backup kept in save_backups.",
                        plural(count, "change", "changes")
                    )),
                    wrote: true,
                    then,
                }
            }
            (JobKind::Save { .. }, Err(e)) => Done {
                message: Err((
                    format!("Couldn't save: {e}. Your changes are still here."),
                    Some(AppAction::Editor(EditorAction::Save)),
                )),
                wrote: false,
                then: None,
            },
            (JobKind::Insert { table }, Ok(rowid)) => {
                self.to_last_page = true;
                Done {
                    message: Ok(format!("Added row {rowid} to {table}.")),
                    wrote: true,
                    then: None,
                }
            }
            (JobKind::Insert { table }, Err(e)) => Done {
                message: Err((format!("Couldn't add a row to {table}: {e}."), None)),
                wrote: false,
                then: None,
            },
            (JobKind::Delete { table, rowids }, Ok(n)) => {
                self.pending.forget_rows(&table, &rowids);
                self.selected.clear();
                Done {
                    message: Ok(format!(
                        "Deleted {} from {table}. Backup kept in save_backups.",
                        plural(n as usize, "row", "rows")
                    )),
                    wrote: true,
                    then: None,
                }
            }
            (JobKind::Delete { table, .. }, Err(e)) => Done {
                message: Err((format!("Couldn't delete rows from {table}: {e}."), None)),
                wrote: false,
                then: None,
            },
        })
    }
}

/// The tables listed in the parsed save.
pub fn tables_of(raw: &Value) -> Vec<TableMeta> {
    Vec::<TableMeta>::deserialize(raw).unwrap_or_default()
}

/// The grid. `query` filters the table list.
pub fn ui(
    ui: &mut Ui,
    state: &mut State,
    tables: &[TableMeta],
    db: &Path,
    page_size: usize,
    query: &str,
    dialogs: &mut Vec<(Box<dyn Dialog>, Option<Id>)>,
) {
    let p = palette(ui.ctx());
    if tables.is_empty() {
        ui.label(RichText::new("This database has no tables.").color(p.text));
        return;
    }
    let page_size = page_size.max(1);
    if state
        .table
        .as_ref()
        .is_none_or(|t| !tables.iter().any(|m| m.name == *t))
    {
        state.table = Some(tables[0].name.clone());
        state.page = 0;
    }
    let table = state.table.clone().unwrap_or_default();

    // Read the page when the table, page, page size or data changed.
    let key: PageKey = (table.clone(), state.page, page_size, state.generation);
    let have = state.loaded.as_ref().is_some_and(|(k, _)| *k == key)
        || state.loading.as_ref().is_some_and(|(k, _)| *k == key);
    if !have {
        let (db2, t, offset) = (PathBuf::from(db), table.clone(), state.page * page_size);
        let task = tasks::spawn(ui.ctx(), "sqlite-page", move |_| {
            sqlite_edit::query_table(&db2, &t, offset, page_size).map_err(|e| e.to_string())
        });
        state.loading = Some((key.clone(), task));
    }

    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        // Table list.
        ui.allocate_ui_with_layout(
            egui::vec2(LIST_W, height),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(LIST_W);
                table_list(ui, &p, state, tables, query);
            },
        );
        ui.add_space(16.0);
        ui.vertical(|ui| {
            grid(ui, &p, state, tables, db, page_size, &key, dialogs);
        });
    });
}

fn table_list(ui: &mut Ui, p: &Palette, state: &mut State, tables: &[TableMeta], query: &str) {
    ui.label(widgets::label(p, "Tables"));
    ui.add_space(4.0);
    let q = query.trim().to_lowercase();
    let shown: Vec<&TableMeta> = tables
        .iter()
        .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
        .collect();
    if shown.is_empty() {
        ui.label(widgets::meta(
            p,
            format!("No tables match \u{201c}{}\u{201d}.", query.trim()),
        ));
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("sqlite_tables")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for t in shown {
                let count = state.counts.get(&t.name).copied().unwrap_or(t.row_count);
                let edits = state.pending.count_in(&t.name);
                let selected = state.table.as_deref() == Some(t.name.as_str());
                let (rect, r) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::click());
                let rows = if count == 1 {
                    "1 row".to_string()
                } else {
                    format!("{} rows", cells::group(count))
                };
                let mut name = format!("{}, {rows}", t.name);
                if edits > 0 {
                    name.push_str(&format!(
                        ", {edits} unsaved change{}",
                        if edits == 1 { "" } else { "s" }
                    ));
                }
                r.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name)
                });
                if ui.is_rect_visible(rect) {
                    let painter = ui.painter();
                    if selected {
                        painter.rect_filled(rect, 4, p.selection_tint);
                    } else if r.hovered() {
                        painter.rect_filled(rect, 4, p.hover);
                    }
                    if edits > 0 {
                        cells::modified_bar(ui, rect);
                    }
                    let count_g = painter.layout_no_wrap(
                        cells::group(count),
                        crate::fonts::role::numeric_meta().resolve(ui.style()),
                        p.text_secondary,
                    );
                    let right = rect.right() - 8.0;
                    painter.galley(
                        egui::pos2(
                            right - count_g.size().x,
                            rect.center().y - count_g.size().y / 2.0,
                        ),
                        count_g.clone(),
                        p.text_secondary,
                    );
                    let name_w = rect.width() - count_g.size().x - 28.0;
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let text = crate::screens::editor::truncate_start(ui, &t.name, &font, name_w);
                    painter.with_clip_rect(rect).text(
                        egui::pos2(rect.left() + 10.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        text,
                        font,
                        if selected { p.text } else { p.text_secondary },
                    );
                }
                if r.clicked() && !selected {
                    state.table = Some(t.name.clone());
                    state.page = 0;
                    state.selected.clear();
                    state.editing = None;
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn grid(
    ui: &mut Ui,
    p: &Palette,
    state: &mut State,
    tables: &[TableMeta],
    db: &Path,
    page_size: usize,
    key: &PageKey,
    dialogs: &mut Vec<(Box<dyn Dialog>, Option<Id>)>,
) {
    let table = key.0.clone();
    let meta = tables.iter().find(|t| t.name == table);
    let page = state
        .loaded
        .as_ref()
        .filter(|(k, _)| k.0 == table)
        .map(|(_, page)| page.clone());
    let total = page
        .as_ref()
        .map(|pg| pg.total_rows)
        .or_else(|| state.counts.get(&table).copied())
        .unwrap_or_else(|| meta.map_or(0, |m| m.row_count));
    let pages = page_count(page_size, total);
    if state.to_last_page && page.is_some() {
        state.to_last_page = false;
        state.page = pages - 1;
    }
    if state.page >= pages {
        state.page = pages - 1;
    }

    // Title, paging.
    ui.horizontal(|ui| {
        ui.label(widgets::section(p, &table));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let next = ui
                .add_enabled_ui(state.page + 1 < pages, |ui| {
                    widgets::icon_button(ui, icon::CARET_RIGHT, "Next page")
                })
                .inner;
            if next.clicked() {
                state.page += 1;
                state.editing = None;
            }
            let shown = page.as_ref().map_or(0, |pg| pg.rows.len());
            ui.label(
                RichText::new(page_label(state.page, page_size, shown, total))
                    .color(p.text_secondary)
                    .family(crate::fonts::tabular()),
            );
            let prev = ui
                .add_enabled_ui(state.page > 0, |ui| {
                    widgets::icon_button(ui, icon::CARET_LEFT, "Previous page")
                })
                .inner;
            if prev.clicked() {
                state.page -= 1;
                state.editing = None;
            }
            if state.loading.is_some() || state.job.is_some() {
                ui.spinner();
            }
        });
    });
    ui.add_space(6.0);

    // Actions: add, delete; pending edits with Discard / Save.
    ui.horizontal(|ui| {
        let busy = state.job.is_some();
        let add = ui
            .add_enabled(!busy, widgets::icon_text_button(icon::PLUS, "Add row"))
            .accessible_name("Add row")
            .on_hover_text("Adds a row of default values now, after a backup");
        if add.clicked() {
            state.insert(ui.ctx(), db, &table);
        }
        let n = state.selected.len();
        let what = if n == 0 {
            "Delete rows".to_string()
        } else if n == 1 {
            "Delete 1 row".to_string()
        } else {
            format!("Delete {n} rows")
        };
        let delete = ui
            .add_enabled(
                n > 0 && !busy,
                egui::Button::new(
                    RichText::new(format!("{}  {what}…", icon::TRASH)).color(if n > 0 {
                        p.danger
                    } else {
                        p.text_secondary
                    }),
                ),
            )
            .accessible_name(format!("{what}…"))
            .on_disabled_hover_text("Select rows with their checkboxes first");
        if delete.clicked() {
            let rowids: Vec<i64> = state.selected.iter().copied().collect();
            let rows = if n == 1 { "1 row" } else { "rows" };
            let title = if n == 1 {
                format!("Delete 1 row from {table}?")
            } else {
                format!("Delete {n} {rows} from {table}?")
            };
            dialogs.push((
                Box::new(Confirm::new(
                    title,
                    "Prismatic backs the database up first, but deleted rows can't be undone here.",
                    vec![
                        ConfirmButton::cancel(),
                        ConfirmButton::new(
                            what.clone(),
                            ButtonKind::Danger,
                            Some(AppAction::Editor(EditorAction::DeleteRows {
                                table: table.clone(),
                                rowids,
                            })),
                        ),
                    ],
                    0,
                )),
                Some(delete.id),
            ));
        }
        if n > 0 && ui.button("Clear selection").clicked() {
            state.selected.clear();
        }
    });

    // Pending edits: a strip with the count, Discard and Save.
    let pending = state.pending.len();
    if pending > 0 {
        ui.add_space(8.0);
        let busy = state.job.is_some();
        let frame = egui::Frame::new()
            .fill(p.modified_tint)
            .corner_radius(6)
            .inner_margin(Margin {
                left: 14,
                right: 8,
                top: 6,
                bottom: 6,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let s = if pending == 1 { "" } else { "s" };
                    ui.label(
                        RichText::new(format!("{pending} unsaved change{s}")).color(p.modified),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let saving = state.is_saving();
                        let save = ui
                            .add_enabled(
                                !busy,
                                PrimaryButton::new(if saving { "Saving…" } else { "Save" }),
                            )
                            .on_hover_text("Write the edits, keeping a backup");
                        if save.clicked() {
                            state.save(ui.ctx(), db, None);
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("Discard"))
                            .clicked()
                        {
                            state.discard();
                        }
                    });
                });
            });
        cells::modified_bar(ui, frame.response.rect);
    }
    ui.add_space(8.0);

    if let Some(e) = &state.error {
        ui.label(RichText::new(format!("Couldn't read {table}: {e}.")).color(p.danger));
        return;
    }
    let Some(page) = page else {
        widgets::busy(ui, &format!("Reading {table}…"));
        return;
    };
    if page.rows.is_empty() {
        ui.add_space(12.0);
        ui.label(RichText::new(format!("{table} has no rows.")).color(p.text));
        ui.label(widgets::meta(p, "Add row creates one with default values."));
        return;
    }
    rows(ui, p, state, &table, &page);
}

fn rows(ui: &mut Ui, p: &Palette, state: &mut State, table: &str, page: &TableQueryResult) {
    let columns = &page.columns;
    let page_ids: Vec<i64> = page
        .rows
        .iter()
        .filter_map(|r| r.values.first().and_then(Value::as_i64))
        .collect();
    let edit_columns: Vec<String> = columns.iter().skip(1).cloned().collect();
    let scroll_to = state.scroll_to.take();
    egui::ScrollArea::horizontal()
        .id_salt(("sqlite_grid_h", table))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut builder = TableBuilder::new(ui)
                .id_salt(("sqlite_grid", table))
                .striped(false)
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::exact(36.0))
                .column(Column::exact(72.0));
            if let Some(row) = scroll_to {
                builder = builder.scroll_to_row(row, None);
            }
            for _ in 1..columns.len() {
                builder = builder.column(
                    Column::initial(160.0)
                        .at_least(64.0)
                        .resizable(true)
                        .clip(true),
                );
            }
            builder
                .header(28.0, |mut h| {
                    h.col(|ui| {
                        let all = !page_ids.is_empty()
                            && page_ids.iter().all(|id| state.selected.contains(id));
                        let mut on = all;
                        let r = ui
                            .checkbox(&mut on, "")
                            .accessible_name("Select every row on this page");
                        if r.changed() {
                            if on {
                                state.selected.extend(page_ids.iter().copied());
                            } else {
                                for id in &page_ids {
                                    state.selected.remove(id);
                                }
                            }
                        }
                    });
                    for c in columns {
                        h.col(|ui| {
                            ui.add_space(8.0);
                            ui.add(egui::Label::new(widgets::label(p, c.as_str())).truncate());
                        });
                    }
                })
                .body(|body| {
                    body.rows(ROW_H, page.rows.len(), |mut row| {
                        let r = &page.rows[row.index()];
                        let Some(rowid) = r.values.first().and_then(Value::as_i64) else {
                            return;
                        };
                        let checked = state.selected.contains(&rowid);
                        row.set_selected(checked);
                        row.col(|ui| {
                            let mut on = checked;
                            let resp = ui
                                .checkbox(&mut on, "")
                                .accessible_name(format!("Select row {rowid}"));
                            if resp.changed() {
                                if on {
                                    state.selected.insert(rowid);
                                } else {
                                    state.selected.remove(&rowid);
                                }
                            }
                        });
                        row.col(|ui| {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(rowid.to_string())
                                    .color(p.text_secondary)
                                    .family(crate::fonts::tabular()),
                            );
                        });
                        let row_pos = page_ids.iter().position(|&id| id == rowid).unwrap_or(0);
                        for (ci, column) in columns.iter().enumerate().skip(1) {
                            let original = r.values.get(ci).cloned().unwrap_or(Value::Null);
                            let nav = Nav {
                                rowids: &page_ids,
                                columns: &edit_columns,
                                row: row_pos,
                                col: ci - 1,
                            };
                            row.col(|ui| {
                                cell(ui, p, state, table, &nav, column, &original);
                            });
                        }
                    });
                });
        });
}

fn cell(
    ui: &mut Ui,
    p: &Palette,
    state: &mut State,
    table: &str,
    nav: &Nav<'_>,
    column: &str,
    original: &Value,
) {
    let rowid = nav.rowids[nav.row];
    let editing = state
        .editing
        .as_ref()
        .is_some_and(|e| e.rowid == rowid && e.column == column);
    let pending = state.pending.get(table, rowid, column).cloned();
    let value = pending.clone().unwrap_or_else(|| original.clone());
    let rect = ui.available_rect_before_wrap();

    if editing {
        let Some(e) = state.editing.as_mut() else {
            return;
        };
        let id = Id::unique(("sqlite_edit", table, rowid, column));
        let r = ui.add(
            egui::TextEdit::singleline(&mut e.text)
                .id(id)
                // Tab is handled here (keep the value, next cell), not by
                // egui's focus order.
                .event_filter(egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                })
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(6, 3)),
        );
        let r = r.accessible_name(format!("Edit {column} of row {rowid}"));
        if e.focus {
            r.request_focus();
            e.focus = false;
        } else if r.lost_focus()
            || !r.has_focus()
            // egui moves focus on Tab only at the end of the frame.
            || ui.input(|i| i.key_pressed(Key::Tab))
        {
            let (cancelled, enter, tab, shift) = ui.input(|i| {
                (
                    i.key_pressed(Key::Escape),
                    i.key_pressed(Key::Enter),
                    i.key_pressed(Key::Tab),
                    i.modifiers.shift,
                )
            });
            let text = e.text.clone();
            state.editing = None;
            if !cancelled {
                let new = parse_cell(&text, original);
                state.pending.set(table, rowid, column, original, new);
            }
            // Keyboard endings keep the cell cursor; a click elsewhere
            // leaves focus where it went.
            if cancelled || enter {
                state.focus_cell = Some((rowid, column.to_string()));
            } else if tab {
                // Used up here, so the next cell doesn't move on again.
                ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, Key::Tab)
                        || i.consume_key(egui::Modifiers::SHIFT, Key::Tab)
                });
                let m = if shift { Move::Prev } else { Move::Next };
                if nav.target(m).is_some() {
                    state.go(nav, m);
                } else {
                    state.focus_cell = Some((rowid, column.to_string()));
                }
            }
        }
        return;
    }

    let id = Id::unique(("sqlite_cell", table, rowid, column));
    let response = ui.interact(rect, id, Sense::click());
    if state
        .focus_cell
        .as_ref()
        .is_some_and(|(r, c)| *r == rowid && c == column)
    {
        state.focus_cell = None;
        response.request_focus();
    }
    if response.has_focus() {
        // The cell cursor: arrows always; Tab inside the grid, but the
        // first and last cell let Tab leave it.
        let leave = ui.input(|i| {
            (i.modifiers.shift && nav.is_first()) || (!i.modifiers.shift && nav.is_last())
        });
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: !leave,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                },
            )
        });
        let moved = ui.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            [
                (none, Key::ArrowUp, Move::Up),
                (none, Key::ArrowDown, Move::Down),
                (none, Key::ArrowLeft, Move::Left),
                (none, Key::ArrowRight, Move::Right),
                (egui::Modifiers::SHIFT, Key::Tab, Move::Prev),
                (none, Key::Tab, Move::Next),
            ]
            .into_iter()
            .find(|&(m, k, mv)| {
                let allowed = !matches!(mv, Move::Next | Move::Prev) || nav.target(mv).is_some();
                allowed && i.consume_key(m, k)
            })
            .map(|(_, _, mv)| mv)
        });
        if let Some(m) = moved {
            state.go(nav, m);
        }
    }
    let read_only = is_blob(original);
    let changed = pending.is_some();
    let text = cell_text(&value);
    let shown = crate::editor::humanize::truncate(&text, CELL_CHARS);
    let null = value.is_null();
    let name = format!(
        "{column} of row {rowid}: {text}{}",
        if changed { ", changed" } else { "" }
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Cell, true, &name));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        if changed {
            painter.rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 3, p.modified_tint);
            cells::modified_bar(ui, rect);
        } else if response.hovered() && !read_only {
            painter.rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 3, p.hover);
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect.shrink(1.0),
                3,
                egui::Stroke::new(2.0, p.focus),
                egui::StrokeKind::Inside,
            );
        }
        let color = if null || read_only {
            p.text_secondary
        } else if changed {
            p.text
        } else {
            mix(p.text, p.text_secondary, 0.85)
        };
        let font = if null {
            egui::FontId::new(12.0, egui::FontFamily::Monospace)
        } else {
            egui::TextStyle::Body.resolve(ui.style())
        };
        painter.text(
            egui::pos2(rect.left() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            shown.replace('\n', " "),
            font,
            color,
        );
    }
    let long = text.chars().count() > CELL_CHARS || text.contains('\n');
    let response = if read_only {
        response.on_hover_text("Binary data can't be edited here")
    } else if long {
        response.on_hover_ui(|ui| {
            ui.set_max_width(480.0);
            ui.label(&text);
        })
    } else {
        response
    };
    if read_only {
        return;
    }
    let enter = response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if response.clicked() || enter {
        state.editing = Some(Editing {
            rowid,
            column: column.to_string(),
            text: edit_text(&value),
            focus: true,
        });
    }
}
