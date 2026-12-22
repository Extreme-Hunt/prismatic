//! The editor workspace: three panes under the top bar.
//!
//! - Left, navigator: the game card (engine, folder, Change folder) and the
//!   save list, which works with the arrow keys.
//! - Centre: the section tabs (only those the engine fills) with one search
//!   field that stays put, and the section under them.
//! - Right: the changes pane, or below 1100 px an overlay opened from the
//!   top bar's "N changes" button.
//!
//! The open save is an [`editor::model::Document`](crate::editor::model).
//! Sections draw from it and hand back [`EditCommand`]s, which are applied
//! after the frame's widgets are drawn. Save and Reload run on background
//! tasks; the app asks before anything would throw edits away (see
//! `App::apply`).
//!
//! # Views
//!
//! - **Sections** (party, inventory, variables, switches) and the **raw
//!   tree** ([`raw`]) edit the document; batch mode (Ctrl+B) applies one
//!   action to selected entries as one undo step (`Document::apply_group`).
//! - **SQLite** saves show the table grid ([`tables`]) instead, with its
//!   own pending cell edits; they count as unsaved changes, and the changes
//!   pane is hidden.
//! - **Compare / Backups** open dialogs (`dialogs::compare`,
//!   `dialogs::backups`); a restore runs here and reads the save again.
//! - **Debug patch:** the game card's switch ([`EditorScreen::debug_controls`]).

pub mod batch_bar;
pub mod cells;
pub mod changes;
pub mod inventory;
pub mod party;
pub mod raw;
pub mod switches;
pub mod tables;
pub mod variables;

use crate::actions::{AppAction, EditorAction};
use crate::app::Cx;
use crate::dialogs::confirm::{ButtonKind, Confirm, ConfirmButton};
use crate::dialogs::disk_changes::DiskChanges;
use crate::editor::model::{Document, EditCommand, Sync};
use crate::engine_meta::{self, DebugInfo};
use crate::fonts::role;
use crate::keymap::{Command, Keymap};
use crate::notify::FlashKind;
use crate::tasks::{self, Task};
use crate::theme::{palette, Palette};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Id, Key, Layout, Margin, RichText, Ui};
use egui_phosphor::regular as icon;
use prismatic_core::diff::compute_diff;
use prismatic_core::engines::types::{EngineInfo, NameMap, PatchInfo, SaveData, SaveFile};
use prismatic_core::engines::EnginePlugin;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Below this window width the changes pane collapses (design.md).
pub const CHANGES_PANE_MIN_WINDOW: f32 = 1100.0;
/// Show the Compare and Backups buttons.
pub const SHOW_COMPARE_AND_BACKUPS: bool = true;
/// Show the Raw tab.
pub const SHOW_RAW_TAB: bool = true;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Party,
    Inventory,
    Variables,
    Switches,
    Raw,
    /// The SQLite grid, the only tab of a SQLite save.
    Tables,
}

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Tab::Party => "Party",
            Tab::Inventory => "Inventory",
            Tab::Variables => "Variables",
            Tab::Switches => "Switches",
            Tab::Raw => "Raw",
            Tab::Tables => "Tables",
        }
    }

    fn search_hint(self) -> &'static str {
        match self {
            Tab::Party => "Search characters",
            Tab::Inventory => "Search by name or ID",
            Tab::Variables => "Search variables",
            Tab::Switches => "Search switches",
            Tab::Raw => "Search keys and values",
            Tab::Tables => "Search tables",
        }
    }
}

/// The tabs a save has, in order.
pub fn tabs_for(data: &SaveData) -> Vec<Tab> {
    let mut tabs = Vec::new();
    if data.party.is_some() || data.currency.is_some() {
        tabs.push(Tab::Party);
    }
    if data.inventory.is_some() {
        tabs.push(Tab::Inventory);
    }
    if data.variables.is_some() {
        tabs.push(Tab::Variables);
    }
    if data.switches.is_some() {
        tabs.push(Tab::Switches);
    }
    if SHOW_RAW_TAB {
        tabs.push(Tab::Raw);
    }
    tabs
}

enum Saves {
    Loading(Task<Result<Vec<SaveFile>, String>>),
    Ready(Vec<SaveFile>),
    Failed(String),
}

/// A parsed save with the names to show it with.
struct Loaded {
    data: SaveData,
    names: NameMap,
}

enum Opened {
    Parsing(Task<Result<Loaded, String>>),
    Ready(Box<Document>),
    Failed(String),
}

struct SaveJob {
    task: Task<Result<PathBuf, String>>,
    snapshot: Value,
    then: Option<AppAction>,
}

struct ReloadJob {
    task: Task<Result<Loaded, String>>,
    old_disk: Value,
}

/// The debug patch, as found on disk.
enum Debug {
    /// The engine has no debug patch.
    Unsupported,
    Checking(Task<Option<PatchInfo>>),
    Known(Option<PatchInfo>),
    /// Applying (`on`) or reverting it. `files` are the files a revert
    /// removes, for the confirmation message.
    Working {
        on: bool,
        files: Vec<String>,
        task: Task<Result<Option<PatchInfo>, String>>,
    },
}

pub struct EditorScreen {
    pub engine: EngineInfo,
    plugin: Arc<dyn EnginePlugin>,
    pub game_dir: PathBuf,
    debug: Debug,
    debug_info: Option<DebugInfo>,
    saves: Saves,
    /// Saves are listed again after a write (sizes and times change); the
    /// old list stays usable meanwhile.
    refresh: Option<Task<Result<Vec<SaveFile>, String>>>,
    selected: Option<usize>,
    opened: Option<Opened>,
    tab: Tab,
    queries: HashMap<Tab, String>,
    focus_search: bool,
    /// Batch mode (Ctrl+B): row checkboxes and the batch bar.
    batch: bool,
    party: party::State,
    inventory: inventory::State,
    variables: variables::State,
    switches: switches::State,
    raw: raw::State,
    tables: tables::State,
    changes_open: bool,
    saving: Option<SaveJob>,
    reloading: Option<ReloadJob>,
    /// An action to run once the focused text field has committed (Ctrl+S
    /// while typing: the field commits on losing focus, then the save runs).
    deferred: Option<EditorAction>,
    last_saved: Option<String>,
    /// Bumped whenever the save is written, so an open Backups dialog
    /// lists again.
    backup_generation: Arc<AtomicU64>,
    /// The file dialog for Compare.
    picking: Option<Task<Option<PathBuf>>>,
    /// Restoring a backup, then reading the save again; the backup's time.
    restoring: Option<(Task<Result<Loaded, String>>, String)>,
}

impl EditorScreen {
    /// Start listing the saves of `game_dir` in the background.
    pub fn new(ctx: &egui::Context, plugin: Arc<dyn EnginePlugin>, game_dir: PathBuf) -> Self {
        let engine = plugin.info();
        let saves = Saves::Loading(list_saves(ctx, &plugin, &game_dir));
        let renpy = engine.id == "renpy";
        let debug_info = engine_meta::debug_info(&engine.id).filter(|_| engine.supports_debug);
        let debug = match debug_info {
            Some(_) => Debug::Checking(debug_status(ctx, &plugin, &game_dir)),
            None => Debug::Unsupported,
        };
        Self {
            engine,
            plugin,
            game_dir,
            debug,
            debug_info,
            saves,
            refresh: None,
            selected: None,
            opened: None,
            tab: Tab::Party,
            queries: HashMap::new(),
            focus_search: false,
            batch: false,
            party: party::State::default(),
            inventory: inventory::State::default(),
            variables: variables::State::default(),
            switches: switches::State::default(),
            raw: raw::State::new(renpy),
            tables: tables::State::default(),
            changes_open: false,
            saving: None,
            reloading: None,
            deferred: None,
            last_saved: None,
            backup_generation: Arc::new(AtomicU64::new(0)),
            picking: None,
            restoring: None,
        }
    }

    /// The selected save's file name, for the breadcrumb and status line.
    pub fn selected_save_name(&self) -> Option<&str> {
        self.selected_save().map(|s| s.name.as_str())
    }

    fn selected_save(&self) -> Option<&SaveFile> {
        match (&self.saves, self.selected) {
            (Saves::Ready(saves), Some(i)) => saves.get(i),
            _ => None,
        }
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    /// The open save, once it has been read.
    pub fn document(&self) -> Option<&Document> {
        match &self.opened {
            Some(Opened::Ready(doc)) => Some(doc),
            _ => None,
        }
    }

    fn document_mut(&mut self) -> Option<&mut Document> {
        match &mut self.opened {
            Some(Opened::Ready(doc)) => Some(doc),
            _ => None,
        }
    }

    /// The Raw tab's state (rows, search), for tests and measurements.
    pub fn raw_state(&self) -> &raw::State {
        &self.raw
    }

    /// Unsaved changes in the open save.
    pub fn unsaved_count(&self) -> usize {
        self.document().map_or(0, Document::pending_count) + self.tables.unsaved()
    }

    pub fn is_saving(&self) -> bool {
        self.saving.is_some() || self.tables.is_saving()
    }

    /// A SQLite database: the grid instead of sections, no changes pane.
    fn is_sqlite(&self) -> bool {
        self.engine.id == "sqlite"
    }

    fn tabs(&self, data: &SaveData) -> Vec<Tab> {
        if self.is_sqlite() {
            vec![Tab::Tables]
        } else {
            tabs_for(data)
        }
    }

    fn poll_tables(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        let Some(done) = self.tables.poll() else {
            return;
        };
        if done.wrote {
            self.last_saved = Some(clock_now());
            self.backup_generation.fetch_add(1, Ordering::Relaxed);
            self.refresh = Some(list_saves(ctx, &self.plugin, &self.game_dir));
        }
        match done.message {
            Ok(text) => cx.notify.flash(text, FlashKind::Success),
            Err((text, Some(retry))) => cx.notify.error_with_action(text, "Try again", retry),
            Err((text, None)) => cx.notify.error(text),
        }
        if let Some(then) = done.then {
            cx.actions.push(then);
        }
    }

    /// "09:41" after a save in this session.
    pub fn last_saved(&self) -> Option<&str> {
        self.last_saved.as_deref()
    }

    /// Run `action` after the next frame, so a focused field commits first.
    pub fn defer(&mut self, action: EditorAction) {
        self.deferred = Some(action);
    }

    fn poll(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        if let Saves::Loading(task) = &mut self.saves {
            let polled = task.poll();
            match polled.result {
                Some(Ok(saves)) => self.saves = Saves::Ready(saves),
                Some(Err(e)) => self.saves = Saves::Failed(e),
                None if task.is_finished() => {
                    self.saves = Saves::Failed("listing stopped unexpectedly".into())
                }
                None => {}
            }
        }
        if let Some(task) = &mut self.refresh {
            let result = task.poll().result;
            if result.is_some() || task.is_finished() {
                self.refresh = None;
            }
            if let Some(Ok(saves)) = result {
                let path = self.selected_save().map(|s| s.path.clone());
                self.selected = path.and_then(|path| saves.iter().position(|s| s.path == path));
                self.saves = Saves::Ready(saves);
            }
        }
        if let Some(Opened::Parsing(task)) = &mut self.opened {
            let result = task.poll().result;
            let finished = task.is_finished();
            match result {
                Some(Ok(loaded)) => self.open_document(loaded, cx),
                Some(Err(e)) => self.opened = Some(Opened::Failed(e)),
                None if finished => {
                    self.opened = Some(Opened::Failed("reading stopped unexpectedly".into()))
                }
                None => {}
            }
        }
        self.poll_save(ctx, cx);
        self.poll_reload(cx);
        self.poll_debug(ctx, cx);
        self.poll_compare_and_restore(ctx, cx);
        self.poll_tables(ctx, cx);
        if let Some(doc) = self.document_mut() {
            doc.set_depth(cx.prefs.undo_history_depth as usize);
        }
    }

    fn poll_debug(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        match &mut self.debug {
            Debug::Checking(task) => {
                let result = task.poll().result;
                if result.is_some() || task.is_finished() {
                    self.debug = Debug::Known(result.flatten());
                }
            }
            Debug::Working { on, files, task } => {
                let result = match task.poll().result {
                    Some(r) => r,
                    None if task.is_finished() => Err("the patch stopped unexpectedly".into()),
                    None => return,
                };
                let (on, files) = (*on, std::mem::take(files));
                match result {
                    Ok(status) => {
                        let text = if on {
                            let added = status
                                .as_ref()
                                .map(|p| self.patch_files(p))
                                .unwrap_or_default();
                            let key = self
                                .debug_info
                                .and_then(|d| d.keys.first().copied())
                                .map(|(k, what)| {
                                    format!(" In the game, {k} opens the {}.", what.to_lowercase())
                                })
                                .unwrap_or_default();
                            if added.is_empty() {
                                format!("Debug mode is on.{key}")
                            } else {
                                format!("Debug mode is on: added {}.{key}", added.join(", "))
                            }
                        } else if files.is_empty() {
                            "Debug mode is off.".to_string()
                        } else {
                            format!("Debug mode is off: removed {}.", files.join(", "))
                        };
                        cx.notify.flash(text, FlashKind::Success);
                        self.debug = Debug::Known(status);
                    }
                    Err(e) => {
                        let what = if on {
                            "turn debug mode on"
                        } else {
                            "turn debug mode off"
                        };
                        cx.notify.error_with_action(
                            format!("Couldn't {what}: {e}"),
                            "Try again",
                            AppAction::Editor(EditorAction::SetDebug(on)),
                        );
                        self.debug =
                            Debug::Checking(debug_status(ctx, &self.plugin, &self.game_dir));
                    }
                }
            }
            Debug::Unsupported | Debug::Known(_) => {}
        }
    }

    /// The files of a patch, relative to the game folder.
    fn patch_files(&self, patch: &PatchInfo) -> Vec<String> {
        patch
            .patches
            .iter()
            .map(|e| {
                let path = Path::new(&e.file_path);
                path.strip_prefix(&self.game_dir)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    /// Whether the debug patch is on, as last read from disk.
    pub fn debug_on(&self) -> Option<bool> {
        match &self.debug {
            Debug::Known(p) => Some(p.is_some()),
            _ => None,
        }
    }

    fn set_debug(&mut self, ctx: &egui::Context, on: bool) {
        let files = match &self.debug {
            Debug::Known(Some(p)) if !on => self.patch_files(p),
            Debug::Known(_) => Vec::new(),
            _ => return,
        };
        let plugin = Arc::clone(&self.plugin);
        let dir = self.game_dir.clone();
        let task = tasks::spawn(ctx, "debug-patch", move |_| {
            if on {
                plugin.apply_debug_patch(&dir).map_err(|e| e.to_string())?;
            } else if let Some(patch) = plugin.debug_patch_status(&dir) {
                plugin
                    .revert_debug_patch(&dir, &patch)
                    .map_err(|e| e.to_string())?;
            }
            Ok(plugin.debug_patch_status(&dir))
        });
        self.debug = Debug::Working { on, files, task };
    }

    fn poll_compare_and_restore(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        if let Some(task) = &mut self.picking {
            let result = task.poll().result;
            if result.is_some() || task.is_finished() {
                self.picking = None;
            }
            if let Some(Some(path)) = result {
                let label = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into(),
                );
                self.compare_with(ctx, path, label, cx);
            }
        }
        let Some((task, _)) = &mut self.restoring else {
            return;
        };
        let result = match task.poll().result {
            Some(r) => r,
            None if task.is_finished() => Err("restoring stopped unexpectedly".into()),
            None => return,
        };
        let Some((_, when)) = self.restoring.take() else {
            return;
        };
        self.backup_generation.fetch_add(1, Ordering::Relaxed);
        self.refresh = Some(list_saves(ctx, &self.plugin, &self.game_dir));
        match result {
            Ok(loaded) => {
                self.open_document(loaded, cx);
                cx.clear_drafts = true;
                cx.notify.flash(
                    format!("Restored the backup from {when}. The file it replaced was backed up."),
                    FlashKind::Success,
                );
            }
            Err(e) => cx
                .notify
                .error(format!("Couldn't restore the backup from {when}: {e}.")),
        }
    }

    fn compare_with(&mut self, ctx: &egui::Context, path: PathBuf, label: String, cx: &mut Cx<'_>) {
        let Some(doc) = self.document() else {
            return;
        };
        let this = self.selected_save_name().unwrap_or("the save").to_string();
        let dialog = crate::dialogs::compare::CompareDialog::new(
            ctx,
            Arc::clone(&self.plugin),
            &self.game_dir,
            path,
            doc.data().clone(),
            this,
            label,
            doc.pending_count(),
            cx.prefs.show_unchanged_default,
        );
        cx.open_dialog(Box::new(dialog), None);
    }

    fn open_document(&mut self, loaded: Loaded, cx: &mut Cx<'_>) {
        let sync = Sync {
            plugin: Arc::clone(&self.plugin),
            names: Arc::new(loaded.names),
        };
        let doc = Document::new(
            loaded.data,
            Some(sync),
            cx.prefs.undo_history_depth as usize,
        );
        let tabs = self.tabs(doc.data());
        if !tabs.contains(&self.tab) {
            self.tab = tabs.first().copied().unwrap_or(Tab::Party);
        }
        self.opened = Some(Opened::Ready(Box::new(doc)));
    }

    fn poll_save(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        let Some(job) = &mut self.saving else {
            return;
        };
        let result = job.task.poll().result;
        let result = match result {
            Some(r) => r,
            None if job.task.is_finished() => Err("saving stopped unexpectedly".into()),
            None => return,
        };
        let Some(job) = self.saving.take() else {
            return;
        };
        let name = self.selected_save_name().unwrap_or("the save").to_string();
        match result {
            Ok(_backup) => {
                if let Some(doc) = self.document_mut() {
                    doc.mark_saved(job.snapshot);
                }
                self.last_saved = Some(clock_now());
                self.backup_generation.fetch_add(1, Ordering::Relaxed);
                cx.notify
                    .flash("Saved. Backup kept in save_backups.", FlashKind::Success);
                self.refresh = Some(list_saves(ctx, &self.plugin, &self.game_dir));
                if let Some(then) = job.then {
                    cx.actions.push(then);
                }
            }
            Err(e) => cx.notify.error_with_action(
                format!("Couldn't save {name}: {e}. Your changes are still here."),
                "Try again",
                AppAction::Editor(EditorAction::Save),
            ),
        }
    }

    fn poll_reload(&mut self, cx: &mut Cx<'_>) {
        let Some(job) = &mut self.reloading else {
            return;
        };
        let result = job.task.poll().result;
        let result = match result {
            Some(r) => r,
            None if job.task.is_finished() => Err("reading stopped unexpectedly".into()),
            None => return,
        };
        let Some(job) = self.reloading.take() else {
            return;
        };
        let name = self.selected_save_name().unwrap_or("the save").to_string();
        match result {
            Ok(loaded) => {
                let diff = compute_diff(&job.old_disk, &loaded.data.raw, "");
                let names = loaded.names.clone();
                self.open_document(loaded, cx);
                cx.clear_drafts = true;
                if diff.is_empty() {
                    cx.notify.flash(
                        format!("Reloaded {name}. Nothing changed on disk."),
                        FlashKind::Info,
                    );
                } else {
                    cx.open_dialog(Box::new(DiskChanges::new(&name, &diff, Some(&names))), None);
                }
            }
            Err(e) => cx.notify.error(format!(
                "Couldn't reload {name}: {e}. The open copy is unchanged."
            )),
        }
    }

    fn load(&mut self, ctx: &egui::Context, index: usize) -> bool {
        let Saves::Ready(saves) = &self.saves else {
            return false;
        };
        let Some(save) = saves.get(index) else {
            return false;
        };
        if self.selected != Some(index) {
            self.raw = raw::State::new(self.engine.id == "renpy");
            self.tables = tables::State::default();
        }
        self.selected = Some(index);
        let task = parse_task(ctx, &self.plugin, PathBuf::from(&save.path), &self.game_dir);
        self.opened = Some(Opened::Parsing(task));
        self.reloading = None;
        true
    }

    /// Handle an editor action. The app has already asked about unsaved
    /// changes where an action would discard them.
    pub fn handle(&mut self, ctx: &egui::Context, action: EditorAction, cx: &mut Cx<'_>) {
        match action {
            EditorAction::SelectSave(i) => {
                if self.load(ctx, i) {
                    cx.clear_drafts = true;
                }
            }
            EditorAction::Save => self.save(ctx, None, cx),
            EditorAction::SaveThen(then) => {
                if self.unsaved_count() == 0 {
                    cx.actions.push(*then);
                } else {
                    self.save(ctx, Some(*then), cx);
                }
            }
            EditorAction::Reload => self.reload(ctx),
            EditorAction::Undo => {
                if let Some(doc) = self.document_mut() {
                    doc.undo();
                    cx.clear_drafts = true;
                }
            }
            EditorAction::Redo => {
                if let Some(doc) = self.document_mut() {
                    doc.redo();
                    cx.clear_drafts = true;
                }
            }
            EditorAction::UndoOne(pointer) => {
                if let Some(doc) = self.document_mut() {
                    if let Err(e) = doc.undo_one(&pointer) {
                        cx.notify.error(format!("Couldn't undo that change: {e}"));
                    }
                    cx.clear_drafts = true;
                }
            }
            EditorAction::DiscardAll if self.is_sqlite() => {
                let n = self.tables.unsaved();
                self.tables.discard();
                cx.notify.flash(
                    match n {
                        1 => "Discarded 1 change.".to_string(),
                        n => format!("Discarded {n} changes."),
                    },
                    FlashKind::Info,
                );
            }
            EditorAction::DiscardAll => {
                if let Some(doc) = self.document_mut() {
                    let n = doc.pending_count();
                    doc.discard_all();
                    cx.clear_drafts = true;
                    cx.notify.flash(
                        match n {
                            1 => "Discarded 1 change.".to_string(),
                            n => format!("Discarded {n} changes."),
                        },
                        FlashKind::Info,
                    );
                }
            }
            EditorAction::FocusSearch => self.focus_search = true,
            EditorAction::ToggleChanges => self.changes_open = !self.changes_open,
            EditorAction::SetDebug(on) => self.set_debug(ctx, on),
            EditorAction::ToggleBatch => {
                if self.tab != Tab::Raw && self.document().is_some_and(|d| d.scope().sections) {
                    self.batch = !self.batch;
                }
            }
            EditorAction::Backups => {
                let Some(save) = self.selected_save().map(|s| PathBuf::from(&s.path)) else {
                    return;
                };
                let name = self.selected_save_name().unwrap_or("the save").to_string();
                let dialog = crate::dialogs::backups::BackupsDialog::new(
                    ctx,
                    save,
                    name,
                    self.unsaved_count(),
                    Arc::clone(&self.backup_generation),
                );
                cx.open_dialog(Box::new(dialog), None);
            }
            EditorAction::Compare => {
                if self.picking.is_some() || self.document().is_none() {
                    return;
                }
                let dir = self
                    .selected_save()
                    .and_then(|s| Path::new(&s.path).parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| self.game_dir.clone());
                self.picking = Some(tasks::spawn(ctx, "pick-compare", move |_| {
                    rfd::FileDialog::new()
                        .set_title("Compare with another save")
                        .set_directory(dir)
                        .pick_file()
                }));
            }
            EditorAction::CompareWith { path, label } => self.compare_with(ctx, path, label, cx),
            EditorAction::RestoreBackup { path, when } => {
                let Some(save) = self.selected_save().map(|s| PathBuf::from(&s.path)) else {
                    return;
                };
                let plugin = Arc::clone(&self.plugin);
                let dir = self.game_dir.clone();
                let task = tasks::spawn(ctx, "restore-backup", move |_| {
                    prismatic_core::backup::BackupManager::restore_backup(&path, &save)
                        .map_err(|e| e.to_string())?;
                    let data = plugin.parse_save(&save, &dir).map_err(|e| e.to_string())?;
                    let names = plugin.resolve_names(&dir).unwrap_or_default();
                    Ok(Loaded { data, names })
                });
                self.reloading = None;
                self.restoring = Some((task, when));
            }
            EditorAction::DeleteRows { table, rowids } => {
                if let Some(db) = self.selected_save().map(|s| PathBuf::from(&s.path)) {
                    self.tables.delete(ctx, &db, table, rowids);
                }
            }
        }
    }

    fn save(&mut self, ctx: &egui::Context, then: Option<AppAction>, cx: &mut Cx<'_>) {
        if self.saving.is_some() {
            return;
        }
        let Some(path) = self.selected_save().map(|s| PathBuf::from(&s.path)) else {
            return;
        };
        if self.is_sqlite() {
            if self.tables.unsaved() == 0 {
                cx.notify.flash("Nothing to save.", FlashKind::Info);
            } else {
                self.tables.save(ctx, &path, then);
            }
            return;
        }
        let Some(doc) = self.document() else {
            return;
        };
        if doc.pending_count() == 0 {
            cx.notify.flash("Nothing to save.", FlashKind::Info);
            return;
        }
        let snapshot = doc.snapshot();
        let data = doc.save_data();
        let plugin = Arc::clone(&self.plugin);
        let task = tasks::spawn(ctx, "write-save", move |_| {
            prismatic_core::session::write_with_backup(plugin.as_ref(), &path, &data)
                .map_err(|e| e.to_string())
        });
        self.saving = Some(SaveJob {
            task,
            snapshot,
            then,
        });
    }

    fn reload(&mut self, ctx: &egui::Context) {
        // The app has asked about pending cell edits already.
        self.tables.discard();
        let Some(path) = self.selected_save().map(|s| PathBuf::from(&s.path)) else {
            return;
        };
        let Some(old_disk) = self.document().map(|d| d.disk_raw().clone()) else {
            // Not open yet (or it failed): just read it again.
            if let Some(i) = self.selected {
                self.load(ctx, i);
            }
            return;
        };
        let task = parse_task(ctx, &self.plugin, path, &self.game_dir);
        self.reloading = Some(ReloadJob { task, old_disk });
    }

    /// The editor's buttons on the right of the top bar, drawn right to
    /// left: Save, the "N changes" button when the pane is collapsed,
    /// Reload, Redo, Undo.
    pub fn toolbar(&self, ui: &mut Ui, keymap: &Keymap, actions: &mut Vec<AppAction>) {
        let p = palette(ui.ctx());
        let window_w = ui.ctx().content_rect().width();
        let compact = window_w < CHANGES_PANE_MIN_WINDOW;
        let doc = self.document();
        let pending = self.unsaved_count();
        let tip = |what: String, cmd: Command| {
            let keys = keymap.text(cmd);
            if keys.is_empty() {
                what
            } else {
                format!("{what} ({keys})")
            }
        };

        let save_text = if self.is_saving() {
            "Saving…"
        } else {
            "Save"
        };
        let save = ui
            .add_enabled(
                pending > 0 && self.saving.is_none(),
                PrimaryButton::new(save_text).icon(icon::FLOPPY_DISK),
            )
            .on_hover_text(tip("Save, keeping a backup".into(), Command::Save))
            .on_disabled_hover_text(if self.is_saving() {
                "Saving…".to_string()
            } else {
                "Nothing to save yet".to_string()
            });
        if save.clicked() {
            actions.push(AppAction::Editor(EditorAction::Save));
        }

        if compact && doc.is_some() && !self.is_sqlite() {
            let label = match pending {
                0 => "No changes".to_string(),
                1 => "1 change".to_string(),
                n => format!("{n} changes"),
            };
            let button = egui::Button::selectable(
                self.changes_open,
                (
                    RichText::new(icon::LIST_CHECKS.to_string())
                        .family(crate::fonts::icons())
                        .size(15.0),
                    RichText::new(label.as_str()).color(if pending > 0 {
                        p.text
                    } else {
                        p.text_secondary
                    }),
                ),
            );
            let r = ui
                .add(button)
                .accessible_name(label.as_str())
                .on_hover_text("Show the unsaved changes");
            if r.clicked() {
                actions.push(AppAction::Editor(EditorAction::ToggleChanges));
            }
        }

        let has_save = self.selected_save().is_some();
        let reload = toolbar_button(ui, compact, icon::ARROW_CLOCKWISE, "Reload", has_save)
            .on_hover_text(tip("Read the save from disk again".into(), Command::Reload));
        if reload.clicked() {
            actions.push(AppAction::Editor(EditorAction::Reload));
        }

        if SHOW_COMPARE_AND_BACKUPS {
            if toolbar_button(
                ui,
                compact,
                icon::CLOCK_COUNTER_CLOCKWISE,
                "Backups",
                has_save,
            )
            .clicked()
            {
                actions.push(AppAction::Editor(EditorAction::Backups));
            }
            if toolbar_button(ui, compact, icon::GIT_DIFF, "Compare", has_save).clicked() {
                actions.push(AppAction::Editor(EditorAction::Compare));
            }
        }

        let redo_label = doc.and_then(Document::redo_label);
        let redo = toolbar_button(
            ui,
            compact,
            icon::ARROW_U_UP_RIGHT,
            "Redo",
            redo_label.is_some(),
        )
        .on_hover_text(tip(
            format!("Redo {}", redo_label.unwrap_or_default()),
            Command::Redo,
        ))
        .on_disabled_hover_text("Nothing to redo");
        if redo.clicked() {
            actions.push(AppAction::Editor(EditorAction::Redo));
        }
        let undo_label = doc.and_then(Document::undo_label);
        let undo = toolbar_button(
            ui,
            compact,
            icon::ARROW_U_UP_LEFT,
            "Undo",
            undo_label.is_some(),
        )
        .on_hover_text(tip(
            format!("Undo {}", undo_label.unwrap_or_default()),
            Command::Undo,
        ))
        .on_disabled_hover_text("Nothing to undo");
        if undo.clicked() {
            actions.push(AppAction::Editor(EditorAction::Undo));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, cx);
        if let Some(action) = self.deferred.take() {
            // Fields committed during the previous frame; run it now.
            cx.actions.push(AppAction::Editor(action));
        }
        let p = palette(&ctx);
        let window_w = ctx.content_rect().width();
        let narrow = window_w < 1000.0;
        let wide = window_w >= CHANGES_PANE_MIN_WINDOW;
        if wide {
            self.changes_open = false;
        }

        egui::Panel::left("navigator")
            .resizable(true)
            .default_size(if narrow { 200.0 } else { 240.0 })
            .size_range(200.0..=360.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::same(12)),
            )
            .show(ui, |ui| self.navigator(ui, cx, &p));

        let sqlite = self.is_sqlite();
        if wide && !sqlite {
            egui::Panel::right("changes")
                .resizable(true)
                .default_size(300.0)
                .size_range(240.0..=420.0)
                .frame(
                    egui::Frame::new()
                        .fill(p.panel)
                        .inner_margin(Margin::same(16)),
                )
                .show(ui, |ui| {
                    changes::pane(
                        ui,
                        self.document(),
                        self.saving.is_some(),
                        cx.keymap,
                        cx.actions,
                    )
                });
        }

        let mut out = Out::default();
        let opts = CentreOpts {
            debounce: f64::from(cx.prefs.search_debounce) / 1000.0,
            batch_keys: cx.keymap.text(Command::ToggleBatch),
            page_size: cx.prefs.table_page_size as usize,
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.canvas)
                    .inner_margin(Margin::symmetric(24, 18)),
            )
            .show(ui, |ui| self.centre(ui, &p, &opts, &mut out));

        if !wide && self.changes_open && !sqlite {
            let close = changes::overlay(
                &ctx,
                self.document(),
                self.saving.is_some(),
                cx.keymap,
                cx.actions,
            );
            if close {
                self.changes_open = false;
            }
        }

        for text in out.flash {
            cx.notify.flash(text, FlashKind::Info);
        }
        for (dialog, opener) in out.dialogs {
            cx.open_dialog(dialog, opener);
        }
        if let Some(doc) = self.document_mut() {
            for edit in out.edits {
                if let Err(e) = doc.apply(edit) {
                    cx.notify.error(format!("Couldn't make that change: {e}"));
                }
            }
            for (label, group) in out.groups {
                if let Err(e) = doc.apply_group(label, group) {
                    cx.notify.error(format!("Couldn't make that change: {e}"));
                }
            }
        }
    }

    fn navigator(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette) {
        // Game card.
        ui.horizontal(|ui| {
            widgets::engine_logo(ui, &self.engine.id, 24.0);
            ui.add(egui::Label::new(widgets::section(p, self.engine.name.as_str())).truncate());
        });
        ui.add_space(8.0);
        let folder = crate::screens::start::folder_name(&self.game_dir);
        ui.add(egui::Label::new(RichText::new(&folder).color(p.text)).truncate());
        let full = self.game_dir.to_string_lossy().into_owned();
        let font = egui::FontId::monospace(12.5);
        let shown = truncate_start(ui, &full, &font, ui.available_width());
        ui.add(egui::Label::new(widgets::mono_meta(p, shown)).truncate())
            .on_hover_text(&full);
        ui.add_space(8.0);
        let change = ui
            .add(widgets::icon_text_button(
                icon::FOLDER_OPEN,
                "Change folder",
            ))
            .accessible_name("Change folder");
        if change.clicked() {
            cx.actions.push(AppAction::BrowseForEngine {
                engine_id: self.engine.id.clone(),
                start_dir: Some(self.game_dir.clone()),
                opener: Some(change.id),
            });
        }
        self.debug_controls(ui, cx);
        ui.add_space(12.0);
        widgets::divider(ui);
        ui.add_space(10.0);

        // Save list.
        let mut choose = None;
        match &self.saves {
            Saves::Loading(_) => {
                ui.label(widgets::label(p, "Saves"));
                ui.add_space(4.0);
                widgets::busy(ui, "Loading saves…");
            }
            Saves::Failed(e) => {
                ui.label(widgets::label(p, "Saves"));
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Couldn't list the saves: {e}")).color(p.danger),
                    )
                    .wrap(),
                );
            }
            Saves::Ready(saves) if saves.is_empty() => {
                ui.label(widgets::label(p, "Saves"));
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(RichText::new("No saves found in this folder.").color(p.text))
                        .wrap(),
                );
                if let Some(hint) = &self.engine.save_dir_hint {
                    ui.add(egui::Label::new(widgets::meta(p, hint.as_str())).wrap());
                }
            }
            Saves::Ready(saves) => {
                ui.horizontal(|ui| {
                    ui.label(widgets::label(p, "Saves"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(saves.len().to_string())
                                .text_style(role::numeric_meta())
                                .color(p.text_secondary),
                        );
                    });
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let mut ids = Vec::with_capacity(saves.len());
                        for (i, save) in saves.iter().enumerate() {
                            let r = save_row(ui, p, save, self.selected == Some(i));
                            if r.clicked() {
                                choose = Some(i);
                            }
                            ids.push(r.id);
                        }
                        // Up and Down move between saves; Enter opens one.
                        let focused = ids.iter().position(|id| ui.memory(|m| m.has_focus(*id)));
                        if let Some(i) = focused {
                            let (up, down) = ui.input_mut(|inp| {
                                (
                                    inp.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                                    inp.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                                )
                            });
                            let next = if down {
                                Some((i + 1).min(ids.len() - 1))
                            } else if up {
                                Some(i.saturating_sub(1))
                            } else {
                                None
                            };
                            if let Some(n) = next {
                                ui.memory_mut(|m| m.request_focus(ids[n]));
                            }
                        }
                    });
            }
        }
        if let Some(i) = choose {
            if self.selected != Some(i) {
                cx.actions
                    .push(AppAction::Editor(EditorAction::SelectSave(i)));
            }
        }
    }

    /// The debug-mode switch (engines with a debug patch), read from disk:
    /// on shows the in-game keys, off says what turning it on changes.
    /// Turning it off asks first.
    pub fn debug_controls(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let Some(info) = self.debug_info else {
            return;
        };
        let p = palette(ui.ctx());
        ui.add_space(12.0);
        let (on, busy) = match &self.debug {
            Debug::Unsupported => return,
            Debug::Checking(_) => (false, Some("Checking…")),
            Debug::Known(patch) => (patch.is_some(), None),
            Debug::Working { on: true, .. } => (false, Some("Turning on…")),
            Debug::Working { on: false, .. } => (true, Some("Turning off…")),
        };
        let mut toggle = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Debug mode").color(p.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = ui
                    .add_enabled_ui(busy.is_none(), |ui| {
                        switches::on_off(ui, &p, on, "Debug mode")
                    })
                    .inner;
                if r.clicked() {
                    toggle = Some(r.id);
                }
            });
        });
        if let Some(text) = busy {
            widgets::busy(ui, text);
        } else if on {
            ui.label(widgets::label(&p, "In the game"));
            egui::Grid::new("debug_keys")
                .num_columns(2)
                .spacing([8.0, 3.0])
                .show(ui, |ui| {
                    for (key, what) in info.keys {
                        ui.label(widgets::mono_meta(&p, *key).color(p.text));
                        ui.add(egui::Label::new(widgets::meta(&p, *what)).wrap());
                        ui.end_row();
                    }
                });
        } else {
            let note = info.note.trim_end_matches('.');
            ui.add(egui::Label::new(widgets::meta(&p, format!("{note}."))).wrap());
        }
        let Some(opener) = toggle else {
            return;
        };
        if on {
            let files = match &self.debug {
                Debug::Known(Some(patch)) => self.patch_files(patch),
                _ => Vec::new(),
            };
            let removed = if files.is_empty() {
                "Prismatic undoes its changes to the game".to_string()
            } else {
                format!("Prismatic removes {}", files.join(", "))
            };
            cx.open_dialog(
                Box::new(Confirm::new(
                    "Turn off debug mode?",
                    format!("{removed}, and the in-game debug keys stop working."),
                    vec![
                        ConfirmButton::cancel(),
                        ConfirmButton::new(
                            "Turn off debug mode",
                            ButtonKind::Danger,
                            Some(AppAction::Editor(EditorAction::SetDebug(false))),
                        ),
                    ],
                    0,
                )),
                Some(opener),
            );
        } else {
            cx.actions
                .push(AppAction::Editor(EditorAction::SetDebug(true)));
        }
    }

    fn centre(&mut self, ui: &mut Ui, p: &Palette, opts: &CentreOpts, out: &mut Out) {
        let (debounce, batch_keys) = (opts.debounce, opts.batch_keys.as_str());
        let db = self.selected_save().map(|s| PathBuf::from(&s.path));
        let Some(name) = self.selected_save_name().map(str::to_string) else {
            empty_state(
                ui,
                p,
                "Select a save",
                "Choose a save on the left to edit it.",
            );
            return;
        };
        let doc = match &self.opened {
            Some(Opened::Parsing(_)) | None => {
                ui.label(widgets::title(p, &name));
                ui.add_space(12.0);
                widgets::busy(ui, "Reading the save…");
                return;
            }
            Some(Opened::Failed(e)) => {
                ui.label(widgets::title(p, &name));
                ui.add_space(12.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Couldn't read this save: {e}")).color(p.danger),
                    )
                    .wrap(),
                );
                return;
            }
            Some(Opened::Ready(doc)) => doc,
        };

        let tabs = self.tabs(doc.data());
        let mut tab = self.tab;

        // Header: the save name on the left; the search field on the right
        // stays in place whichever tab is showing.
        ui.horizontal(|ui| {
            ui.label(widgets::title(p, &name));
            if self.reloading.is_some() {
                ui.add_space(8.0);
                widgets::busy(ui, "Reloading…");
            }
            if tabs.is_empty() {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let query = self.queries.entry(tab).or_default();
                let width = ui.available_width().clamp(120.0, 280.0);
                let search = ui.add(
                    egui::TextEdit::singleline(query)
                        .id(Id::unique("editor_search"))
                        .prefix(
                            RichText::new(icon::MAGNIFYING_GLASS)
                                .family(crate::fonts::icons())
                                .size(14.0)
                                .color(p.text_secondary),
                        )
                        .hint_text(tab.search_hint())
                        .desired_width(width),
                );
                let search = search.accessible_name(tab.search_hint());
                if self.focus_search {
                    search.request_focus();
                    self.focus_search = false;
                }
                if tab != Tab::Raw && doc.scope().sections {
                    let tip = if batch_keys.is_empty() {
                        "Select several entries and change them at once".to_string()
                    } else {
                        format!("Select several entries and change them at once ({batch_keys})")
                    };
                    let r = ui
                        .add(egui::Button::selectable(
                            self.batch,
                            (
                                RichText::new(icon::CHECK_SQUARE)
                                    .family(crate::fonts::icons())
                                    .size(15.0),
                                "Batch edit",
                            ),
                        ))
                        .accessible_name("Batch edit")
                        .on_hover_text(tip);
                    if r.clicked() {
                        self.batch = !self.batch;
                    }
                }
            });
        });
        ui.add_space(8.0);

        if tabs.is_empty() {
            empty_state(
                ui,
                p,
                "Nothing to edit here yet",
                "This save has no party, inventory, variables or switches that Prismatic can show.",
            );
            return;
        }

        // A SQLite save has one view, so no tab row.
        if tabs != [Tab::Tables] {
            ui.horizontal(|ui| {
                for &t in &tabs {
                    if tab_button(ui, p, t, count_for(doc.data(), t), t == tab).clicked() {
                        tab = t;
                    }
                }
            });
        }
        self.tab = tab;
        let query = self.queries.get(&self.tab).cloned().unwrap_or_default();
        // The active tab's underline sits on this line.
        widgets::divider(ui);
        ui.add_space(12.0);

        let batch = self.batch;
        match self.tab {
            Tab::Party => party::ui(ui, doc, &mut self.party, &query, batch, out),
            Tab::Inventory => inventory::ui(ui, doc, &mut self.inventory, &query, batch, out),
            Tab::Variables => variables::ui(ui, doc, &mut self.variables, &query, batch, out),
            Tab::Switches => switches::ui(ui, doc, &mut self.switches, &query, batch, out),
            Tab::Raw => {
                let mut raw_out = raw::Output::default();
                let renpy = self.engine.id == "renpy";
                raw::ui(
                    ui,
                    doc,
                    &mut self.raw,
                    &query,
                    debounce,
                    renpy,
                    &mut raw_out,
                );
                out.edits.extend(raw_out.edits);
                out.flash.extend(raw_out.flash);
            }
            Tab::Tables => {
                let tables = tables::tables_of(&doc.data().raw);
                if let Some(db) = &db {
                    tables::ui(
                        ui,
                        &mut self.tables,
                        &tables,
                        db,
                        opts.page_size,
                        &query,
                        &mut out.dialogs,
                    );
                }
            }
        }
        if std::mem::take(&mut out.clear_search) {
            self.queries.remove(&self.tab);
        }
    }
}

/// What the centre needs from the preferences and keymap.
struct CentreOpts {
    debounce: f64,
    batch_keys: String,
    page_size: usize,
}

/// What the sections hand back after drawing; applied after the frame.
#[derive(Default)]
pub struct Out {
    pub edits: Vec<EditCommand>,
    /// Batch edits, each one undo step.
    pub groups: Vec<(String, Vec<EditCommand>)>,
    /// Short confirmations for the status line.
    pub flash: Vec<String>,
    /// The section's "Clear search" button was pressed.
    pub clear_search: bool,
    /// Dialogs to open (with the control that opened them).
    pub dialogs: Vec<(Box<dyn crate::dialogs::Dialog>, Option<Id>)>,
}

/// How many entries a tab holds, shown next to its name.
fn count_for(data: &SaveData, tab: Tab) -> Option<usize> {
    match tab {
        Tab::Party => data.party.as_ref().map(Vec::len),
        Tab::Inventory => data
            .inventory
            .as_ref()
            .map(|i| i.items.len() + i.weapons.len() + i.armors.len()),
        Tab::Variables => data.variables.as_ref().map(Vec::len),
        Tab::Switches => data.switches.as_ref().map(Vec::len),
        Tab::Raw | Tab::Tables => None,
    }
}

fn tab_button(
    ui: &mut Ui,
    p: &Palette,
    tab: Tab,
    count: Option<usize>,
    active: bool,
) -> egui::Response {
    let name = RichText::new(tab.title())
        .text_style(if active {
            role::section()
        } else {
            egui::TextStyle::Body
        })
        .color(if active { p.text } else { p.text_secondary });
    let count_text = count.map(|n| cells::group(n as i64)).unwrap_or_default();
    let button = egui::Button::new((
        name,
        RichText::new(count_text)
            .text_style(role::numeric_meta())
            .color(p.text_secondary),
    ))
    .frame_when_inactive(false)
    .selected(false);
    let r = ui.add(button);
    let r = r.accessible_name(match count {
        Some(n) => format!("{}, {n}", tab.title()),
        None => tab.title().to_string(),
    });
    if active {
        // Underline on the divider below the tab row.
        let rect = r.rect;
        let y = rect.bottom() + ui.spacing().item_spacing.y - 1.0;
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(rect.left() + 6.0, y - 1.0),
                egui::pos2(rect.right() - 6.0, y + 1.0),
            ),
            1,
            p.focus,
        );
    }
    r
}

fn toolbar_button(
    ui: &mut Ui,
    compact: bool,
    glyph: &str,
    text: &str,
    enabled: bool,
) -> egui::Response {
    if compact {
        ui.add_enabled_ui(enabled, |ui| widgets::icon_button(ui, glyph, text))
            .inner
    } else {
        ui.add_enabled(enabled, widgets::icon_text_button(glyph, text))
            .accessible_name(text)
    }
}

fn empty_state(ui: &mut Ui, p: &Palette, title: &str, body: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() / 2.0 - 40.0).max(0.0));
        ui.label(widgets::section(p, title));
        ui.add_space(4.0);
        ui.set_max_width(420.0);
        ui.add(egui::Label::new(RichText::new(body).color(p.text_secondary)).wrap());
    });
}

fn debug_status(
    ctx: &egui::Context,
    plugin: &Arc<dyn EnginePlugin>,
    dir: &Path,
) -> Task<Option<PatchInfo>> {
    let plugin = Arc::clone(plugin);
    let dir = dir.to_path_buf();
    tasks::spawn(ctx, "debug-status", move |_| {
        plugin.debug_patch_status(&dir)
    })
}

fn list_saves(
    ctx: &egui::Context,
    plugin: &Arc<dyn EnginePlugin>,
    dir: &Path,
) -> Task<Result<Vec<SaveFile>, String>> {
    let plugin = Arc::clone(plugin);
    let dir = dir.to_path_buf();
    tasks::spawn(ctx, "list-saves", move |_| {
        plugin.list_saves(&dir).map_err(|e| e.to_string())
    })
}

fn parse_task(
    ctx: &egui::Context,
    plugin: &Arc<dyn EnginePlugin>,
    path: PathBuf,
    dir: &Path,
) -> Task<Result<Loaded, String>> {
    let plugin = Arc::clone(plugin);
    let dir = dir.to_path_buf();
    tasks::spawn(ctx, "parse-save", move |_| {
        let data = plugin.parse_save(&path, &dir).map_err(|e| e.to_string())?;
        let names = plugin.resolve_names(&dir).unwrap_or_default();
        Ok(Loaded { data, names })
    })
}

/// The time now as "09:41", local.
fn clock_now() -> String {
    let stamp = prismatic_core::engines::utils::format_modified_time(std::time::SystemTime::now());
    short_time(&stamp)
        .split_once(' ')
        .map(|(_, t)| t.to_string())
        .unwrap_or_default()
}

/// Cut `text` from the start so its end (the distinguishing part of a
/// path) fits in `max_width`.
pub fn truncate_start(ui: &Ui, text: &str, font: &egui::FontId, max_width: f32) -> String {
    let width = |s: &str| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    };
    if width(text) <= max_width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    // Find the smallest cut that fits.
    while lo < hi {
        let mid = (lo + hi) / 2;
        let candidate: String = std::iter::once('…')
            .chain(chars[mid..].iter().copied())
            .collect();
        if width(&candidate) <= max_width {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    std::iter::once('…')
        .chain(chars[lo..].iter().copied())
        .collect()
}

fn save_row(ui: &mut Ui, p: &Palette, save: &SaveFile, selected: bool) -> egui::Response {
    let size = format_size(save.size);
    let modified = short_time(&save.modified);
    widgets::clickable(
        ui,
        ("save", &save.path),
        &format!("{}, {size}, modified {modified}", save.name),
        selected,
        Margin::symmetric(10, 6),
        6,
        |ui| {
            let numeric = |text: String| {
                RichText::new(text)
                    .text_style(role::numeric_meta())
                    .color(p.text_secondary)
            };
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(numeric(size.clone()));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&save.name).color(p.text)).truncate(),
                        );
                    });
                });
            });
            ui.add(egui::Label::new(numeric(modified.clone())).truncate());
        },
    )
    .response
}

/// "512 B", "12.4 KB", "3.1 MB".
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.1} MB", b / (KB * KB))
    }
}

/// "2026-12-22 09:00" from an RFC 3339 time such as
/// "2026-12-22T09:00:25.72+01:00"; anything else is shown as it is.
pub fn short_time(rfc3339: &str) -> String {
    let b = rfc3339.as_bytes();
    let looks_right =
        b.len() >= 16 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':';
    if looks_right {
        format!("{} {}", &rfc3339[..10], &rfc3339[11..16])
    } else {
        rfc3339.to_string()
    }
}

/// The game folder's name, for the breadcrumb.
pub fn game_label(dir: &Path) -> String {
    crate::screens::start::folder_name(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_times() {
        assert_eq!(
            short_time("2026-12-22T09:00:25.726609+01:00"),
            "2026-12-22 09:00"
        );
        assert_eq!(short_time("yesterday"), "yesterday");
        assert_eq!(clock_now().len(), 5);
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024 + 100_000), "3.1 MB");
    }

    #[test]
    fn long_paths_keep_their_end() {
        let ctx = egui::Context::default();
        let mut out = String::new();
        let mut full = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::FontId::monospace(12.5);
            out = truncate_start(
                ui,
                "C:/Games/Example Studio/Sample Quest/www/save",
                &font,
                120.0,
            );
        });
        full.textures_delta.clear();
        assert!(out.starts_with('…'), "{out}");
        assert!(out.ends_with("www/save"), "{out}");
    }
}
