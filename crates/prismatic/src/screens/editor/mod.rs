//! The editor workspace.
//!
//! - Top bar: the game and the save, each a list to switch from, then the
//!   section's search field, Undo, Redo and Settings.
//! - Left rail: the sections the save has (or a database's tables) with how
//!   much each holds, then Compare, Backups, Reload and the debug switch.
//! - Middle: the chosen section or page. Before a save is open it lists the
//!   saves.
//! - Bottom bar ([`changes`]): every unsaved change with its own undo,
//!   Discard all and Save.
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
//!   tree** ([`raw`]) edit the document. Entries selected with their
//!   checkboxes (Ctrl+B selects them all) can be changed together, as one
//!   undo step (`Document::apply_group`).
//! - **SQLite** saves show the table grid ([`tables`]) instead, with its
//!   own pending cell edits; they count as unsaved changes like any other.
//! - **Compare** ([`compare`]) and **Backups** ([`backups`]) are pages of
//!   their own; a restore runs here and reads the save again.
//! - **Debug patch:** the rail's switch ([`EditorScreen::debug_controls`]).

#[cfg(test)]
mod background_tests;
pub mod backups;
pub mod batch_bar;
pub mod cells;
pub mod changes;
pub mod compare;
pub mod inventory;
pub mod party;
pub mod raw;
pub mod sheet;
pub mod switches;
pub mod tables;
pub mod variables;

use crate::actions::{AppAction, EditorAction};
use crate::app::Cx;
use crate::dialogs::confirm::{ButtonKind, Confirm, ConfirmButton};
use crate::dialogs::disk_changes::DiskChanges;
use crate::editor::model::{Document, EditCommand, Snapshot, Sync};
use crate::engine_meta::{self, DebugInfo};
use crate::fonts::role;
use crate::keymap::Command;
use crate::notify::{FlashKind, Notifications};
use crate::tasks::{self, Task};
use crate::theme::{palette, Palette};
use crate::widgets;
use egui::{Align, Id, Key, Layout, Margin, RichText, Ui};
use egui_phosphor::regular as icon;
use prismatic_core::diff::compute_diff;
use prismatic_core::engines::types::{EngineInfo, PatchInfo, SaveData, SaveFile, WriteScope};
use prismatic_core::engines::EnginePlugin;
use prismatic_core::file;
use prismatic_core::session::{write_if_unchanged, Written};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const TOP_BAR_HEIGHT: f32 = 48.0;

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
    tabs.push(Tab::Raw);
    tabs
}

/// What the middle of the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// The current tab.
    Section,
    Compare,
    Backups,
}

enum Saves {
    Loading(Task<Result<Vec<SaveFile>, String>>),
    Ready(Vec<SaveFile>),
    Failed(String),
}

/// A save as read from disk.
struct Loaded {
    doc: Document,
    /// The file's fingerprint from before it was read; `None` for a database,
    /// where a save only writes the edited cells.
    fingerprint: Option<u64>,
}

enum Opened {
    Parsing(Task<Result<Loaded, String>>),
    Ready(Box<Document>),
    Failed(String),
}

struct SaveJob {
    /// What happened, and what was written.
    task: Task<Result<(Written, Snapshot), String>>,
    then: Option<AppAction>,
}

struct ReloadJob {
    /// The save, and what changed in it on disk.
    task: Task<Result<(Loaded, Option<DiskChanges>), String>>,
    /// The document's revision when it started.
    revision: u64,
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
    /// The file `opened` was read from, and so the one to write to.
    path: Option<PathBuf>,
    /// The file's fingerprint when it was last read or written.
    fingerprint: Option<u64>,
    opened: Option<Opened>,
    tab: Tab,
    view: View,
    /// The search text of each tab, and of Compare (`None`).
    queries: HashMap<Option<Tab>, String>,
    focus_search: bool,
    /// Ctrl+B was pressed: the section selects everything or nothing.
    toggle_all: bool,
    party: party::State,
    inventory: inventory::State,
    variables: variables::State,
    switches: switches::State,
    raw: raw::State,
    tables: tables::State,
    saving: Option<SaveJob>,
    /// What was asked for while the save was being written, for when it is
    /// done: until then its result belongs to the open save.
    queued: Option<EditorAction>,
    reloading: Option<ReloadJob>,
    /// Typed text the save can't take. It counts as unsaved.
    refused: Vec<cells::Refused>,
    /// An action to run once the focused text field has committed (Ctrl+S
    /// while typing: the field commits on losing focus, then the save runs).
    deferred: Option<EditorAction>,
    last_saved: Option<String>,
    /// The open save's backups.
    backups: Option<backups::Backups>,
    compare: compare::ComparePage,
    /// Compare starts with unchanged values listed (from the preferences).
    show_unchanged: bool,
    /// The file dialog for Compare.
    picking: Option<Task<Option<PathBuf>>>,
    /// Restoring a backup, then reading the save again; the backup's time.
    restoring: Option<(Task<Result<Loaded, String>>, String)>,
}

impl EditorScreen {
    /// Start listing the saves of `game_dir` in the background.
    pub fn new(
        ctx: &egui::Context,
        plugin: Arc<dyn EnginePlugin>,
        game_dir: PathBuf,
        show_unchanged: bool,
    ) -> Self {
        cells::clear_drafts(ctx);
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
            path: None,
            fingerprint: None,
            opened: None,
            tab: Tab::Party,
            view: View::Section,
            queries: HashMap::new(),
            focus_search: false,
            toggle_all: false,
            party: party::State::default(),
            inventory: inventory::State::default(),
            variables: variables::State::default(),
            switches: switches::State::default(),
            raw: raw::State::new(renpy),
            tables: tables::State::default(),
            saving: None,
            queued: None,
            reloading: None,
            refused: Vec::new(),
            deferred: None,
            last_saved: None,
            backups: None,
            compare: compare::ComparePage::new(show_unchanged),
            show_unchanged,
            picking: None,
            restoring: None,
        }
    }

    /// The selected save's file name, for messages.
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

    /// Unsaved changes in the open save, typed text that was refused
    /// included: it would be lost too.
    pub fn unsaved_count(&self) -> usize {
        self.document()
            .map_or(0, |d| d.pending_count() + self.refused_only(d).count())
            + self.tables.unsaved()
    }

    /// Refused text for values that have no other unsaved change.
    fn refused_only<'a>(&'a self, doc: &'a Document) -> impl Iterator<Item = &'a cells::Refused> {
        self.refused.iter().filter(|r| !doc.differs(&r.pointer))
    }

    /// Put text that is still being typed into the save, as leaving its
    /// field would. Called before anything writes the save or leaves it.
    pub fn commit_typing(&mut self, ctx: &egui::Context, notify: &mut Notifications) {
        self.tables.commit_editing();
        let Some(Opened::Ready(doc)) = &self.opened else {
            return;
        };
        let raw = self.raw.take_edit(doc);
        self.commit_cells(ctx, cells::Commit::All, notify);
        self.apply_edits(raw, notify);
    }

    fn commit_cells(
        &mut self,
        ctx: &egui::Context,
        which: cells::Commit,
        notify: &mut Notifications,
    ) {
        if let Some(Opened::Ready(doc)) = &self.opened {
            let (edits, messages) = cells::commit_drafts(ctx, doc, which);
            self.apply_edits(edits, notify);
            for message in messages {
                notify.error(message);
            }
        }
        self.refused = cells::refused(ctx);
    }

    fn apply_edits(
        &mut self,
        edits: impl IntoIterator<Item = EditCommand>,
        notify: &mut Notifications,
    ) {
        let Some(doc) = self.document_mut() else {
            return;
        };
        for edit in edits {
            if let Err(e) = doc.apply(edit) {
                notify.error(format!("Couldn't make that change: {e}"));
            }
        }
    }

    pub fn is_saving(&self) -> bool {
        self.saving.is_some() || self.tables.is_saving() || self.restoring.is_some()
    }

    /// Something is writing to the open save.
    fn is_writing(&self) -> bool {
        self.saving.is_some() || self.tables.is_busy() || self.restoring.is_some()
    }

    /// Go on after a write that worked: `then`, or what was asked meanwhile.
    fn after_write(&mut self, then: Option<AppAction>, cx: &mut Cx<'_>) {
        let queued = self.queued.take();
        let unsaved = self.unsaved_count() > 0;
        match (then, queued) {
            // Edits made during the save are saved before moving on.
            (Some(then), _) if unsaved => cx
                .actions
                .push(AppAction::Editor(EditorAction::SaveThen(Box::new(then)))),
            (Some(then), _) => cx.actions.push(then),
            (None, Some(EditorAction::Save)) if !unsaved => {}
            (None, Some(action)) => cx.actions.push(AppAction::Editor(action)),
            (None, None) => {}
        }
    }

    /// A SQLite database: the grid instead of sections.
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
            self.refresh_backups(ctx);
            self.refresh = Some(list_saves(ctx, &self.plugin, &self.game_dir));
        }
        match done.message {
            Ok(text) => cx.notify.flash(text, FlashKind::Success),
            Err((text, Some(retry))) => cx.notify.error_with_action(text, "Try again", retry),
            Err((text, None)) => cx.notify.error(text),
        }
        if done.wrote {
            self.after_write(done.then, cx);
        } else {
            self.queued = None;
        }
    }

    fn refresh_backups(&mut self, ctx: &egui::Context) {
        if let Some(backups) = &mut self.backups {
            backups.refresh(ctx);
        }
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
        // Not while something waits for a write: it may name a save by its
        // position in the list.
        let waiting = self.queued.is_some();
        if let Some(task) = self.refresh.as_mut().filter(|_| !waiting) {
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
        if let Some(backups) = &mut self.backups {
            backups.poll();
        }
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
                            if added.is_empty() {
                                "Debug mode is on.".to_string()
                            } else {
                                format!("Debug mode is on: added {}.", added.join(", "))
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
                self.compare_with(compare::Target {
                    path,
                    column: label.clone(),
                    label,
                });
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
        self.refresh_backups(ctx);
        self.refresh = Some(list_saves(ctx, &self.plugin, &self.game_dir));
        match result {
            Ok(loaded) => {
                self.open_document(loaded, cx);
                // The question said that unsaved edits are discarded.
                self.tables.discard();
                self.tables.recount();
                cx.clear_drafts = true;
                self.after_write(None, cx);
                cx.notify.flash(
                    format!("Restored the backup from {when}. The file it replaced was backed up."),
                    FlashKind::Success,
                );
            }
            Err(e) => {
                self.queued = None;
                cx.notify
                    .error(format!("Couldn't restore the backup from {when}: {e}."));
            }
        }
    }

    fn compare_with(&mut self, target: compare::Target) {
        self.compare.set_target(target);
        self.view = View::Compare;
    }

    /// What the open save can be compared with: its backups, then the
    /// game's other saves.
    fn compare_targets(&self) -> Vec<compare::Target> {
        let mut out: Vec<compare::Target> = self
            .backups
            .iter()
            .flat_map(|b| b.entries())
            .map(|b| compare::Target {
                path: PathBuf::from(&b.path),
                label: format!("Backup from {}", day_time(&b.modified)),
                column: "Backup".into(),
            })
            .collect();
        if let Saves::Ready(saves) = &self.saves {
            out.extend(
                saves
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.selected != Some(*i))
                    .map(|(_, s)| compare::Target {
                        path: PathBuf::from(&s.path),
                        label: s.name.clone(),
                        column: s.name.clone(),
                    }),
            );
        }
        out
    }

    fn open_document(&mut self, loaded: Loaded, cx: &mut Cx<'_>) {
        let mut doc = loaded.doc;
        doc.set_depth(cx.prefs.undo_history_depth as usize);
        self.fingerprint = loaded.fingerprint;
        let tabs = self.tabs(doc.data());
        if !tabs.contains(&self.tab) {
            self.tab = tabs.first().copied().unwrap_or(Tab::Party);
        }
        self.refused.clear();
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
            Ok((Written::ChangedOnDisk, _)) => {
                self.queued = None;
                let dialog = self.changed_on_disk(&name, job.then);
                cx.open_dialog(Box::new(dialog), None);
            }
            Ok((Written::Saved { fingerprint, .. }, written)) => {
                self.fingerprint = fingerprint;
                if let Some(doc) = self.document_mut() {
                    let before = doc.mark_saved(written);
                    std::thread::spawn(move || drop(before));
                }
                self.last_saved = Some(clock_now());
                self.refresh_backups(ctx);
                cx.notify
                    .flash(saved_text(self.last_saved.as_deref()), FlashKind::Success);
                self.refresh = Some(list_saves(ctx, &self.plugin, &self.game_dir));
                self.after_write(job.then, cx);
            }
            Err(e) => {
                self.queued = None;
                cx.notify.error_with_action(
                    format!("Couldn't save {name}: {e}. Your changes are still here."),
                    "Try again",
                    AppAction::Editor(EditorAction::Save),
                );
            }
        }
    }

    /// What to do about a save that something else wrote to since it was
    /// opened. Nothing has been written yet.
    fn changed_on_disk(&self, name: &str, then: Option<AppAction>) -> Confirm {
        let n = self.unsaved_count();
        let s = if n == 1 { "" } else { "s" };
        let editor = AppAction::Editor;
        Confirm::new(
            format!("{name} changed on disk"),
            format!(
                "The game or another program wrote to it after you opened it. Overwrite replaces that version and keeps it in save_backups. Reload shows it and discards your {n} unsaved change{s}."
            ),
            vec![
                ConfirmButton::cancel(),
                ConfirmButton::new(
                    "Reload and discard",
                    ButtonKind::Danger,
                    // This is the question about discarding already.
                    Some(AppAction::Proceed(Box::new(editor(EditorAction::Reload)))),
                ),
                ConfirmButton::new(
                    "Overwrite",
                    ButtonKind::Primary,
                    Some(editor(EditorAction::Overwrite(then.map(Box::new)))),
                ),
            ],
            0,
        )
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
            Ok(_) if self.edited_since(job.revision) => cx.notify.info_with_action(
                format!("{name} wasn't reloaded, because you changed it meanwhile."),
                "Reload",
                AppAction::Editor(EditorAction::Reload),
            ),
            Ok((loaded, changes)) => {
                self.open_document(loaded, cx);
                self.tables.recount();
                cx.clear_drafts = true;
                match changes {
                    None => cx.notify.flash(
                        format!("Reloaded {name}. Nothing changed on disk."),
                        FlashKind::Info,
                    ),
                    Some(changes) => cx.open_dialog(Box::new(changes), None),
                }
            }
            Err(e) => cx.notify.error(format!(
                "Couldn't reload {name}: {e}. The open copy is unchanged."
            )),
        }
    }

    /// The document has unsaved edits made after `revision`.
    fn edited_since(&self, revision: u64) -> bool {
        self.document()
            .is_some_and(|d| d.revision() != revision && d.pending_count() > 0)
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
            self.last_saved = None;
            self.view = View::Section;
            self.compare = compare::ComparePage::new(self.show_unchanged);
        }
        self.backups = Some(backups::Backups::new(ctx, PathBuf::from(&save.path)));
        self.selected = Some(index);
        let path = PathBuf::from(&save.path);
        self.path = Some(path.clone());
        let (plugin, dir) = (Arc::clone(&self.plugin), self.game_dir.clone());
        let task = tasks::spawn(ctx, "parse-save", move |_| read_save(&plugin, &path, &dir));
        self.opened = Some(Opened::Parsing(task));
        self.reloading = None;
        true
    }

    /// Handle an editor action. The app has already asked about unsaved
    /// changes where an action would discard them.
    pub fn handle(&mut self, ctx: &egui::Context, action: EditorAction, cx: &mut Cx<'_>) {
        if self.is_writing() {
            match action {
                // A save that is waiting to go on already covers this one.
                EditorAction::Save if self.queued.is_some() => return,
                EditorAction::SelectSave(_)
                | EditorAction::Save
                | EditorAction::SaveThen(_)
                | EditorAction::Overwrite(_)
                | EditorAction::Reload
                | EditorAction::RestoreBackup { .. } => {
                    self.queued = Some(action);
                    return;
                }
                // The row numbers may mean other rows afterwards.
                EditorAction::DeleteRows { .. } => return,
                _ => {}
            }
        }
        match action {
            EditorAction::SelectSave(i) => {
                if self.load(ctx, i) {
                    cx.clear_drafts = true;
                }
            }
            EditorAction::Save => self.save(ctx, None, self.fingerprint, cx),
            EditorAction::Overwrite(then) => self.save(ctx, then.map(|a| *a), None, cx),
            EditorAction::SaveThen(then) => {
                if self.unsaved_count() == 0 {
                    cx.actions.push(*then);
                } else {
                    self.save(ctx, Some(*then), self.fingerprint, cx);
                }
            }
            EditorAction::Reload => self.reload(ctx),
            EditorAction::Undo => {
                if let Some(doc) = self.document_mut() {
                    doc.undo();
                }
            }
            EditorAction::Redo => {
                if let Some(doc) = self.document_mut() {
                    doc.redo();
                }
            }
            EditorAction::UndoOne(pointer) => {
                cells::drop_draft(ctx, &pointer);
                self.refused.retain(|r| r.pointer != pointer);
                if let Some(doc) = self.document_mut() {
                    if let Err(e) = doc.undo_one(&pointer) {
                        cx.notify.error(format!("Couldn't undo that change: {e}"));
                    }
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
                let n = self.unsaved_count();
                self.refused.clear();
                if let Some(doc) = self.document_mut() {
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
            EditorAction::SetDebug(on) => self.set_debug(ctx, on),
            EditorAction::ToggleBatch => self.toggle_all = true,
            EditorAction::UndoCell {
                table,
                rowid,
                column,
            } => self.tables.undo_cell(&table, rowid, &column),
            EditorAction::Backups => {
                if self.document().is_some() {
                    self.view = View::Backups;
                }
            }
            EditorAction::Compare => {
                if self.document().is_some() {
                    self.show_unchanged = cx.prefs.show_unchanged_default;
                    self.view = View::Compare;
                }
            }
            EditorAction::CompareFile => {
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
            EditorAction::CompareWith {
                path,
                label,
                column,
            } => self.compare_with(compare::Target {
                path,
                label,
                column,
            }),
            EditorAction::RestoreBackup { path, when } => {
                let Some(save) = self.path.clone() else {
                    return;
                };
                let plugin = Arc::clone(&self.plugin);
                let dir = self.game_dir.clone();
                let task = tasks::spawn(ctx, "restore-backup", move |_| {
                    prismatic_core::backup::BackupManager::restore_backup(&path, &save)
                        .map_err(|e| e.to_string())?;
                    read_save(&plugin, &save, &dir)
                });
                self.reloading = None;
                self.restoring = Some((task, when));
            }
            EditorAction::DeleteRows { table, rowids } => {
                if let Some(db) = self.path.clone() {
                    self.tables.delete(ctx, &db, table, rowids);
                }
            }
        }
    }

    /// Write the unsaved edits. `read` is the fingerprint the file should
    /// still have; `None` writes over whatever is there.
    fn save(
        &mut self,
        ctx: &egui::Context,
        then: Option<AppAction>,
        read: Option<u64>,
        cx: &mut Cx<'_>,
    ) {
        let Some(path) = self.path.clone() else {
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
        // Refused text stays behind, so say so and don't go on to `then`,
        // which would lose it.
        let then = match self.refused.first() {
            Some(r) => {
                cx.notify.error(r.message());
                None
            }
            None => then,
        };
        let Some(doc) = self.document() else {
            return;
        };
        if doc.pending_count() == 0 {
            if self.refused.is_empty() {
                cx.notify.flash("Nothing to save.", FlashKind::Info);
            }
            return;
        }
        let snapshot = doc.snapshot();
        let plugin = Arc::clone(&self.plugin);
        let task = tasks::spawn(ctx, "write-save", move |_| {
            let written = write_if_unchanged(plugin.as_ref(), &path, snapshot.data(), read)
                .map_err(|e| e.to_string())?;
            Ok((written, snapshot.detach()))
        });
        // It would show the file from before this save.
        self.reloading = None;
        self.saving = Some(SaveJob { task, then });
    }

    fn reload(&mut self, ctx: &egui::Context) {
        // The app has asked about pending cell edits already.
        self.tables.discard();
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some((old, revision)) = self.document().map(|d| (d.disk(), d.revision())) else {
            // Not open yet (or it failed): just read it again.
            if let Some(i) = self.selected {
                self.load(ctx, i);
            }
            return;
        };
        let name = self.selected_save_name().unwrap_or("the save").to_string();
        let (plugin, dir) = (Arc::clone(&self.plugin), self.game_dir.clone());
        let task = tasks::spawn(ctx, "reload-save", move |_| {
            let loaded = read_save(&plugin, &path, &dir)?;
            let diff = compute_diff(&old.raw, &loaded.doc.disk().raw, "");
            let changes =
                (!diff.is_empty()).then(|| DiskChanges::new(&name, &diff, loaded.doc.names()));
            Ok((loaded, changes))
        });
        self.reloading = Some(ReloadJob { task, revision });
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, cx);
        if let Some(action) = self.deferred.take() {
            // Fields committed during the previous frame; run it now.
            cx.actions.push(AppAction::Editor(action));
        }
        let p = palette(&ctx);
        egui::Panel::top("top_bar")
            .exact_size(TOP_BAR_HEIGHT)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(12, 0)),
            )
            .show(ui, |ui| {
                widgets::edge(ui, &p, true);
                self.top_bar(ui, cx, &p);
            });
        egui::Panel::bottom("changes_bar")
            .exact_size(changes::HEIGHT)
            .show_separator_line(false)
            .frame(changes::frame(&p))
            .show(ui, |ui| {
                widgets::edge(ui, &p, false);
                self.bottom_bar(ui, cx);
            });
        egui::Panel::left("rail")
            .exact_size(widgets::RAIL_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.panel))
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().vline(
                    r.right() - 0.5,
                    r.y_range(),
                    egui::Stroke::new(1.0, p.divider),
                );
                self.rail(ui, cx, &p);
            });

        let mut out = Out::default();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.canvas).inner_margin(Margin {
                left: 24,
                right: 24,
                top: 13,
                bottom: 0,
            }))
            .show(ui, |ui| self.main(ui, cx, &p, &mut out));

        for text in out.flash {
            cx.notify.flash(text, FlashKind::Info);
        }
        for (dialog, opener) in out.dialogs {
            cx.open_dialog(dialog, opener);
        }
        self.apply_edits(out.edits, cx.notify);
        self.commit_cells(&ctx, cells::Commit::NotDrawn, cx.notify);
        if let Some(doc) = self.document_mut() {
            for (label, group) in out.groups {
                if let Err(e) = doc.apply_group(label, group) {
                    cx.notify.error(format!("Couldn't make that change: {e}"));
                }
            }
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette) {
        let narrow = ui.ctx().content_rect().width() < 1000.0;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let home = ui
                .add(
                    egui::Button::image(
                        egui::Image::new(crate::assets::app_mark(p.mode))
                            .fit_to_exact_size(egui::vec2(24.0, 24.0))
                            .show_loading_spinner(false),
                    )
                    .frame_when_inactive(false),
                )
                .accessible_name("Close the game")
                .on_hover_text("Close the game and go back to the start screen");
            if home.clicked() {
                cx.actions.push(AppAction::GoToStart);
            }
            self.game_picker(ui, cx, p, if narrow { 150.0 } else { 170.0 });
            self.save_picker(ui, cx, p, if narrow { 176.0 } else { 190.0 });
            if self.reloading.is_some() {
                widgets::busy(ui, "Reloading…");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let settings = widgets::icon_button_tip(
                    ui,
                    icon::SLIDERS_HORIZONTAL,
                    "Settings",
                    &cx.keymap.tip("Settings", Command::OpenSettings),
                );
                if settings.clicked() {
                    cx.actions.push(AppAction::OpenSettings {
                        page: None,
                        opener: Some(settings.id),
                    });
                }
                let doc = self.document();
                let steps = [
                    (
                        icon::ARROW_U_UP_RIGHT,
                        "Redo",
                        doc.and_then(Document::redo_label),
                        Command::Redo,
                        EditorAction::Redo,
                    ),
                    (
                        icon::ARROW_U_UP_LEFT,
                        "Undo",
                        doc.and_then(Document::undo_label),
                        Command::Undo,
                        EditorAction::Undo,
                    ),
                ];
                for (glyph, name, label, command, action) in steps {
                    let tip = format!("{name} {}", label.unwrap_or_default());
                    let r = ui
                        .add_enabled_ui(label.is_some(), |ui| {
                            widgets::icon_button_tip(
                                ui,
                                glyph,
                                name,
                                &cx.keymap.tip(tip.trim_end(), command),
                            )
                        })
                        .inner
                        .on_disabled_hover_text(format!("Nothing to {}", name.to_lowercase()));
                    if r.clicked() {
                        cx.actions.push(AppAction::Editor(action));
                    }
                }
                self.search(ui, p);
            });
        });
    }

    /// The search field of the section showing; it stays in one place.
    fn search(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(doc) = self.document() else {
            return;
        };
        let nothing_to_search = self.tabs(doc.data()).is_empty();
        let (slot, hint) = match self.view {
            View::Section => (Some(self.tab), self.tab.search_hint()),
            View::Compare => (None, "Search differences"),
            View::Backups => return,
        };
        if nothing_to_search {
            return;
        }
        ui.add_space(4.0);
        let query = self.queries.entry(slot).or_default();
        let width = ui.available_width().clamp(120.0, 240.0);
        let search = ui
            .add(
                egui::TextEdit::singleline(query)
                    .id(Id::unique("editor_search"))
                    .prefix(
                        RichText::new(icon::MAGNIFYING_GLASS)
                            .family(crate::fonts::icons())
                            .size(15.0)
                            .color(p.text_secondary),
                    )
                    .hint_text(hint)
                    .min_size(egui::vec2(0.0, 32.0))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(width),
            )
            .accessible_name(hint);
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
    }

    fn game_picker(&self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, width: f32) {
        let name = game_label(&self.game_dir);
        let path = self.game_dir.to_string_lossy().into_owned();
        let r = egui::ComboBox::from_id_salt("game_picker")
            .selected_text(widgets::section(p, name.as_str()))
            .width(width)
            .height(420.0)
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_min_width(300.0);
                ui.set_max_width(420.0);
                ui.horizontal(|ui| {
                    // The list keeps the height it is first measured at, and
                    // a row's usual minimum isn't part of that.
                    ui.set_min_height(ui.spacing().interact_size.y);
                    widgets::engine_logo(ui, &self.engine.id, 20.0);
                    ui.label(widgets::section(p, self.engine.name.as_str()));
                });
                let font = egui::FontId::monospace(13.0);
                let shown = truncate_start(ui, &path, &font, 400.0);
                ui.label(widgets::mono_meta(p, shown)).on_hover_text(&path);
                if ui.selectable_label(false, "Change folder…").clicked() {
                    cx.actions.push(AppAction::BrowseForEngine {
                        engine_id: self.engine.id.clone(),
                        start_dir: Some(self.game_dir.clone()),
                        opener: None,
                    });
                }
                if ui.selectable_label(false, "Open another game…").clicked() {
                    cx.actions.push(AppAction::GoToStart);
                }
                let others: Vec<_> = cx
                    .prefs
                    .recent_games
                    .iter()
                    .filter(|g| Path::new(&g.game_dir) != self.game_dir)
                    .cloned()
                    .collect();
                if others.is_empty() {
                    return;
                }
                ui.separator();
                ui.label(widgets::label(p, "Recent games"));
                for g in others {
                    let dir = PathBuf::from(&g.game_dir);
                    let r = ui
                        .selectable_label(false, game_label(&dir))
                        .on_hover_text(&g.game_dir);
                    if r.clicked() {
                        cx.actions.push(AppAction::OpenRecent {
                            engine_id: g.engine_id,
                            game_dir: dir,
                        });
                    }
                }
            })
            .response;
        r.accessible_name(format!("Game: {name}, {}", self.engine.name))
            .on_hover_text(format!("{}\n{path}", self.engine.name));
    }

    fn save_picker(&self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, width: f32) {
        let Saves::Ready(saves) = &self.saves else {
            return;
        };
        if saves.is_empty() {
            return;
        }
        ui.label(RichText::new("Save").color(p.text_secondary));
        let current = self.selected_save().map_or_else(
            || "Choose a save".to_string(),
            |s| format!("{}, {}", s.name, day_time(&s.modified)),
        );
        egui::ComboBox::from_id_salt("save_picker")
            .selected_text(current.as_str())
            .width(width)
            .height(420.0)
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_min_width(320.0);
                for (i, save) in saves.iter().enumerate() {
                    let on = self.selected == Some(i);
                    let when = day_time(&save.modified);
                    let button = egui::Button::selectable(on, save.name.as_str())
                        .right_text(
                            RichText::new(when.as_str())
                                .text_style(role::numeric_meta())
                                .color(p.text_secondary),
                        )
                        .min_size(egui::vec2(ui.available_width(), 0.0));
                    let r = ui
                        .add(button)
                        .accessible_name(format!("{}, {when}", save.name));
                    if r.clicked() && !on {
                        cx.actions
                            .push(AppAction::Editor(EditorAction::SelectSave(i)));
                    }
                }
            })
            .response
            .accessible_name(format!("Save: {current}"));
    }

    fn bottom_bar(&self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let now = ui.input(|i| i.time);
        let secs = f64::from(cx.prefs.status_flash_duration);
        let flash = cx.notify.current_flash(now, secs).map(|f| f.text.clone());
        if flash.is_some() {
            ui.ctx().request_repaint_after_secs(1.0);
        }
        // What happened last; the time of the last save stays.
        let saved = self
            .last_saved
            .as_deref()
            .filter(|_| self.unsaved_count() == 0)
            .map(|t| saved_text(Some(t)));
        let text = flash.or(saved);
        let status = changes::Status {
            saving: self.is_saving(),
            text: text.as_deref(),
            keymap: cx.keymap,
        };
        if self.is_sqlite() {
            let list = self.tables.changes();
            let change = |i: usize| list[i].clone();
            changes::bar(ui, list.len(), &change, &status, cx.actions);
        } else if let Some(doc) = self.document() {
            let list = doc.pending();
            let refused: Vec<_> = self.refused_only(doc).collect();
            let change = |i: usize| match refused.get(i) {
                Some(r) => changes::Change::refused(r),
                None => changes::Change::of(doc, &list[i - refused.len()]),
            };
            changes::bar(ui, refused.len() + list.len(), &change, &status, cx.actions);
        } else if let Some(text) = &text {
            ui.horizontal_centered(|ui| {
                ui.add(egui::Label::new(text.as_str()).truncate());
            });
        }
    }

    fn rail(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let open = self.document().is_some();
        egui::Panel::bottom("rail_tools")
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(Margin {
                left: 0,
                right: 0,
                top: 8,
                bottom: 10,
            }))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_enabled_ui(open, |ui| self.tools(ui, cx));
                if self.debug_info.is_some() {
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .inner_margin(Margin::symmetric(16, 0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            widgets::divider(ui);
                            ui.add_space(8.0);
                            ui.spacing_mut().item_spacing.y = 4.0;
                            self.debug_controls(ui, cx);
                        });
                }
            });
        ui.add_space(12.0);
        egui::ScrollArea::vertical()
            .id_salt("rail_sections")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let showing = self.view == View::Section;
                let Some(Opened::Ready(doc)) = &self.opened else {
                    return;
                };
                if self.is_sqlite() {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 24.0),
                        egui::Sense::hover(),
                    );
                    ui.painter().text(
                        rect.left_center() + egui::vec2(16.0, -4.0),
                        egui::Align2::LEFT_CENTER,
                        "Tables",
                        role::label().resolve(ui.style()),
                        p.text_secondary,
                    );
                    let tables = tables::tables_of(&doc.data().raw);
                    let query = self
                        .queries
                        .get(&Some(Tab::Tables))
                        .cloned()
                        .unwrap_or_default();
                    if tables::rail(ui, &mut self.tables, &tables, &query, showing) {
                        self.view = View::Section;
                    }
                    return;
                }
                let mut picked = None;
                for tab in self.tabs(doc.data()) {
                    let count = count_for(doc.data(), tab).map(|n| cells::group(n as i64));
                    let name = match &count {
                        Some(n) => format!("{}, {n}", tab.title()),
                        None => tab.title().to_string(),
                    };
                    let r = widgets::rail_item(
                        ui,
                        Id::unique(("section", tab)),
                        tab.title(),
                        count.as_deref(),
                        showing && self.tab == tab,
                        &name,
                    );
                    if r.clicked() {
                        picked = Some(tab);
                    }
                }
                if let Some(tab) = picked {
                    self.tab = tab;
                    self.view = View::Section;
                }
            });
    }

    /// Compare, Backups and Reload.
    fn tools(&self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let count = self.backups.as_ref().and_then(backups::Backups::count);
        let count = count.map(|n| n.to_string());
        let items = [
            ("Compare", None, View::Compare, EditorAction::Compare),
            (
                "Backups",
                count.as_deref(),
                View::Backups,
                EditorAction::Backups,
            ),
        ];
        for (name, count, view, action) in items {
            let spoken = count.map_or_else(|| name.to_string(), |n| format!("{name}, {n}"));
            let r = widgets::rail_item(
                ui,
                Id::unique(("tool", name)),
                name,
                count,
                self.view == view,
                &spoken,
            );
            if r.clicked() {
                cx.actions.push(AppAction::Editor(action));
            }
        }
        let reload = widgets::rail_item(
            ui,
            Id::unique(("tool", "reload")),
            "Reload from disk",
            None,
            false,
            "Reload from disk",
        )
        .on_hover_text(cx.keymap.tip("Read the save again", Command::Reload));
        if reload.clicked() {
            cx.actions.push(AppAction::Editor(EditorAction::Reload));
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
        let (on, busy) = match &self.debug {
            Debug::Unsupported => return,
            Debug::Checking(_) => (false, Some("Checking…")),
            Debug::Known(patch) => (patch.is_some(), None),
            Debug::Working { on: true, .. } => (false, Some("Turning on…")),
            Debug::Working { on: false, .. } => (true, Some("Turning off…")),
        };
        let mut toggle = None;
        let note = info.note.trim_end_matches('.');
        ui.horizontal(|ui| {
            ui.label(RichText::new("Debug mode").color(p.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(busy.is_none(), |ui| {
                    let mut value = on;
                    let r = widgets::checkbox(ui, &mut value, if on { "On" } else { "Off" })
                        .accessible_name("Debug mode");
                    if r.clicked() {
                        toggle = Some(r.id);
                    }
                    if !on {
                        r.on_hover_text(format!("{note}."));
                    }
                });
            });
        });
        if let Some(text) = busy {
            widgets::busy(ui, text);
        } else if on {
            egui::Grid::new("debug_keys")
                .num_columns(2)
                .min_col_width(28.0)
                .spacing([8.0, 3.0])
                .show(ui, |ui| {
                    for (key, what) in info.keys {
                        ui.label(widgets::mono_meta(&p, *key).color(p.text));
                        ui.add(egui::Label::new(widgets::meta(&p, *what)).wrap());
                        ui.end_row();
                    }
                });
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

    fn main(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, out: &mut Out) {
        // Ctrl+B lasts one frame, whether or not the section uses it.
        let toggle = std::mem::take(&mut self.toggle_all);
        let Some(name) = self.selected_save_name().map(str::to_string) else {
            self.save_list(ui, cx, p);
            return;
        };
        // Its edits would be lost when the restored save opens.
        if self.restoring.is_some() {
            sheet::heading(ui, &name, |_| {});
            widgets::busy(ui, "Restoring the backup…");
            return;
        }
        match &self.opened {
            Some(Opened::Parsing(_)) | None => {
                sheet::heading(ui, &name, |_| {});
                widgets::busy(ui, "Reading the save…");
                return;
            }
            Some(Opened::Failed(e)) => {
                sheet::heading(ui, &name, |_| {});
                let text = format!("Couldn't read this save: {e}");
                ui.add(egui::Label::new(RichText::new(text).color(p.danger)).wrap());
                return;
            }
            Some(Opened::Ready(_)) => {}
        }
        match self.view {
            View::Section => self.section(ui, cx, p, toggle, out),
            View::Compare => self.compare_page(ui, cx),
            View::Backups => {
                let (unsaved, sqlite) = (self.unsaved_count(), self.is_sqlite());
                if let (Some(Opened::Ready(doc)), Some(backups)) = (&self.opened, &mut self.backups)
                {
                    let (plugin, dir) = (&self.plugin, &self.game_dir);
                    backups.ui(ui, cx, &name, doc, unsaved, plugin, dir, !sqlite);
                }
            }
        }
    }

    fn compare_page(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let targets = self.compare_targets();
        if !self.compare.has_target() {
            if self.backups.as_ref().is_some_and(|b| b.is_loading()) {
                widgets::busy(ui, "Looking for backups…");
                return;
            }
            // Start with the newest backup, else another save.
            if let Some(first) = targets.first() {
                self.compare.set_target(first.clone());
            }
        }
        let query = self.queries.get(&None).cloned().unwrap_or_default();
        if let Some(Opened::Ready(doc)) = &self.opened {
            let (plugin, dir) = (&self.plugin, &self.game_dir);
            self.compare
                .ui(ui, doc, plugin, dir, &targets, &query, cx.actions);
        }
    }

    /// Before a save is chosen: the saves in this game.
    fn save_list(&self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette) {
        let saves = match &self.saves {
            Saves::Loading(_) => {
                sheet::heading(ui, "Choose a save", |_| {});
                widgets::busy(ui, "Loading saves…");
                return;
            }
            Saves::Failed(e) => {
                sheet::heading(ui, "Choose a save", |_| {});
                let text = format!("Couldn't list the saves: {e}");
                ui.add(egui::Label::new(RichText::new(text).color(p.danger)).wrap());
                return;
            }
            Saves::Ready(saves) => saves,
        };
        if saves.is_empty() {
            sheet::heading(ui, "No saves found", |_| {});
            let text = "There are no saves in this folder.";
            ui.label(RichText::new(text).color(p.text));
            if let Some(hint) = &self.engine.save_dir_hint {
                let hint = RichText::new(hint).color(p.text_secondary);
                ui.add(egui::Label::new(hint).wrap());
            }
            ui.add_space(8.0);
            let change = ui.button("Change folder…");
            if change.clicked() {
                cx.actions.push(AppAction::BrowseForEngine {
                    engine_id: self.engine.id.clone(),
                    start_dir: Some(self.game_dir.clone()),
                    opener: Some(change.id),
                });
            }
            return;
        }
        sheet::heading(ui, "Choose a save", |_| {});
        let mut ids = Vec::with_capacity(saves.len());
        sheet::table(ui, 760.0, |ui| {
            let columns = |r: egui::Rect| widgets::columns(r, [r.width() - 240.0, 100.0, 140.0]);
            let put = |ui: &mut Ui, rect: egui::Rect, text: RichText, right: bool| {
                widgets::put(ui, rect, |ui| sheet::text_cell(ui, text, right));
            };
            let size = egui::vec2(ui.available_width(), sheet::HEAD_H);
            let (head, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            sheet::bottom_line(ui, p, head);
            let titles = [("Save", false), ("Size", true), ("Changed", true)];
            for (rect, (text, right)) in columns(head).into_iter().zip(titles) {
                put(ui, rect, widgets::label(p, text), right);
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (i, save) in saves.iter().enumerate() {
                        let size = format_size(save.size);
                        let when = day_time(&save.modified);
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 36.0),
                            egui::Sense::hover(),
                        );
                        let id = Id::unique(("save", &save.path));
                        let r = ui.interact(rect, id, egui::Sense::click());
                        let name = format!("{}, {size}, changed {when}", save.name);
                        r.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, &name)
                        });
                        if r.hovered() {
                            ui.painter().rect_filled(rect, 0, p.panel);
                        }
                        let numeric = |text: &str| {
                            RichText::new(text)
                                .text_style(role::numeric_meta())
                                .color(p.text_secondary)
                        };
                        let [a, b, c] = columns(rect);
                        put(ui, a, widgets::link(p, &save.name), false);
                        put(ui, b, numeric(&size), true);
                        put(ui, c, numeric(&when), true);
                        sheet::bottom_line(ui, p, rect);
                        if r.gained_focus() {
                            r.scroll_to_me(None);
                        }
                        if r.clicked() {
                            cx.actions
                                .push(AppAction::Editor(EditorAction::SelectSave(i)));
                        }
                        ids.push(id);
                    }
                });
        });
        // Up and Down move between saves; Enter opens one.
        let focused = ids.iter().position(|id| ui.memory(|m| m.has_focus(*id)));
        if let Some(i) = focused {
            let (up, down) = ui.input_mut(|inp| {
                (
                    inp.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                    inp.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                )
            });
            let next = match (up, down) {
                (_, true) => Some((i + 1).min(ids.len() - 1)),
                (true, _) => Some(i.saturating_sub(1)),
                _ => None,
            };
            if let Some(n) = next {
                ui.memory_mut(|m| m.request_focus(ids[n]));
            }
        }
    }

    fn section(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, toggle: bool, out: &mut Out) {
        let db = self.selected_save().map(|s| PathBuf::from(&s.path));
        let renpy = self.engine.id == "renpy";
        let Some(Opened::Ready(doc)) = &self.opened else {
            return;
        };
        if self.tabs(doc.data()).is_empty() {
            empty_state(
                ui,
                p,
                "Nothing to edit here yet",
                "This save has no party, inventory, variables or switches that Prismatic can show.",
            );
            return;
        }
        let slot = Some(self.tab);
        let query = self.queries.get(&slot).cloned().unwrap_or_default();
        match self.tab {
            Tab::Party => party::ui(ui, doc, &mut self.party, &query, toggle, out),
            Tab::Inventory => inventory::ui(ui, doc, &mut self.inventory, &query, toggle, out),
            Tab::Variables => {
                let note = crate::engine_meta::save_note(&self.engine.id);
                variables::ui(ui, doc, &mut self.variables, &query, toggle, note, out);
            }
            Tab::Switches => switches::ui(ui, doc, &mut self.switches, &query, toggle, out),
            Tab::Raw => {
                let mut raw_out = raw::Output::default();
                let debounce = f64::from(cx.prefs.search_debounce) / 1000.0;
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
                    let page = cx.prefs.table_page_size as usize;
                    tables::ui(ui, &mut self.tables, &tables, db, page, &mut out.dialogs);
                }
            }
        }
        if std::mem::take(&mut out.clear_search) {
            self.queries.remove(&slot);
        }
    }
}

/// What the sections hand back after drawing; applied after the frame.
#[derive(Default)]
pub struct Out {
    pub edits: Vec<EditCommand>,
    /// Batch edits, each one undo step.
    pub groups: Vec<(String, Vec<EditCommand>)>,
    /// Short confirmations for the bottom bar.
    pub flash: Vec<String>,
    /// The section's "Clear search" button was pressed.
    pub clear_search: bool,
    /// Dialogs to open (with the control that opened them).
    pub dialogs: Vec<(Box<dyn crate::dialogs::Dialog>, Option<Id>)>,
}

/// How many entries a section holds, shown in the rail.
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

/// Read a save and get it ready for editing, on a background thread.
fn read_save(plugin: &Arc<dyn EnginePlugin>, path: &Path, dir: &Path) -> Result<Loaded, String> {
    // Before reading: a write in between is then noticed when saving.
    let fingerprint = (plugin.write_scope() != WriteScope::NONE)
        .then(|| file::fingerprint(path).ok())
        .flatten();
    let data = plugin.parse_save(path, dir).map_err(|e| e.to_string())?;
    let sync = Sync {
        plugin: Arc::clone(plugin),
        names: Arc::new(plugin.resolve_names(dir).unwrap_or_default()),
        scope: plugin.write_scope_for(path, &data),
    };
    // The editor sets the undo depth from the preferences.
    let doc = Document::new(data, Some(sync), 1);
    Ok(Loaded { doc, fingerprint })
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

/// "Saved 14:20. Backup kept in save_backups."
fn saved_text(time: Option<&str>) -> String {
    match time {
        Some(t) if !t.is_empty() => format!("Saved {t}. Backup kept in save_backups."),
        _ => "Saved. Backup kept in save_backups.".into(),
    }
}

/// "22 Dec 09:00" from an RFC 3339 time, with the year when it isn't this
/// one; anything else is shown as it is.
pub fn day_time(rfc3339: &str) -> String {
    let now = prismatic_core::engines::utils::format_modified_time(std::time::SystemTime::now());
    day_time_in(rfc3339, now.get(..4).unwrap_or_default())
}

fn day_time_in(rfc3339: &str, this_year: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let short = short_time(rfc3339);
    let parts = (|| {
        let (date, time) = short.split_once(' ')?;
        let mut date = date.split('-');
        let year = date.next()?;
        let month: usize = date.next()?.parse().ok()?;
        let day: u32 = date.next()?.parse().ok()?;
        Some((year, *MONTHS.get(month.checked_sub(1)?)?, day, time))
    })();
    match parts {
        Some((year, month, day, time)) if year == this_year => format!("{day} {month} {time}"),
        Some((year, month, day, time)) => format!("{day} {month} {year} {time}"),
        None => short,
    }
}

/// The game's name: its folder.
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
        let stamp = "2026-12-02T09:00:25.726609+01:00";
        assert_eq!(day_time_in(stamp, "2026"), "2 Dec 09:00");
        assert_eq!(day_time_in(stamp, "2027"), "2 Dec 2026 09:00");
        assert_eq!(day_time_in("yesterday", "2026"), "yesterday");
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
            let font = egui::FontId::monospace(13.0);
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
