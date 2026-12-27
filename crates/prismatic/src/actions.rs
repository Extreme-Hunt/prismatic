//! What the UI asks the app to do. Screens and dialogs push [`AppAction`]s
//! while drawing; [`crate::App`] applies them after the frame's UI is built,
//! so no widget needs mutable access to the whole app.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub enum AppAction {
    /// Show the native folder dialog, then detect the engine of the folder.
    OpenGameFolder,
    /// Open the folder browser for an engine. `start_dir` overrides the
    /// remembered or default folder. `opener` gets focus back on close.
    BrowseForEngine {
        engine_id: String,
        start_dir: Option<PathBuf>,
        opener: Option<egui::Id>,
    },
    /// Open a game folder that has already been validated for the engine.
    OpenGame {
        engine_id: String,
        game_dir: PathBuf,
    },
    /// Open a recent game (checked for existence first).
    OpenRecent {
        engine_id: String,
        game_dir: PathBuf,
    },
    RemoveRecent {
        engine_id: String,
        game_dir: PathBuf,
    },
    /// Close the game and return to the start screen.
    GoToStart,
    SetEngineOrder(Vec<String>),
    ResetEngineOrder,
    /// Something for the open editor.
    Editor(EditorAction),
    /// Do the action without asking about unsaved changes (the user has
    /// already chosen to discard them).
    Proceed(Box<AppAction>),
    /// Close the window.
    Quit,
    /// "Check for updates": check now and report the result.
    CheckForUpdates,
    /// Install the available update (downloading it first if needed). The
    /// app exits when the installer starts.
    InstallUpdate,
    /// Open Settings on `page` (the last one used if `None`). `opener` gets
    /// focus back on close.
    OpenSettings {
        page: Option<crate::dialogs::settings::Page>,
        opener: Option<egui::Id>,
    },
    /// The keyboard shortcuts overlay.
    ShowShortcuts {
        opener: Option<egui::Id>,
    },
}

/// What the editor screen is asked to do. Actions that would throw away
/// unsaved changes (choosing another save, Reload, Discard all) are
/// confirmed by the app first.
#[derive(Debug, Clone, PartialEq)]
pub enum EditorAction {
    /// Open the save at this position in the save list.
    SelectSave(usize),
    Save,
    /// Save, then do the action if the save worked.
    SaveThen(Box<AppAction>),
    /// Save over a file that something else changed since it was opened (already
    /// confirmed), then do the action.
    Overwrite(Option<Box<AppAction>>),
    /// Read the save from disk again and show what changed there.
    Reload,
    Undo,
    Redo,
    /// Put the value at this pointer back to its original.
    UndoOne(String),
    DiscardAll,
    FocusSearch,
    /// Take back one edited cell of a SQLite table.
    UndoCell {
        table: String,
        rowid: i64,
        column: String,
    },
    /// Select every entry shown, or clear the selection (Ctrl+B).
    ToggleBatch,
    /// Show the Compare page.
    Compare,
    /// Pick a file from disk to compare with.
    CompareFile,
    /// Compare the open save with this file. `label` names it ("Backup from
    /// 27 Dec 09:41"), `column` heads its column.
    CompareWith {
        path: PathBuf,
        label: String,
        column: String,
    },
    /// Show the Backups page.
    Backups,
    /// Restore this backup over the open save (already confirmed), then
    /// read the save again. `when` names the backup for messages.
    RestoreBackup {
        path: PathBuf,
        when: String,
    },
    /// Turn the engine's debug patch on or off (off is confirmed first).
    SetDebug(bool),
    /// Delete rows from a SQLite table (already confirmed).
    DeleteRows {
        table: String,
        rowids: Vec<i64>,
    },
}
