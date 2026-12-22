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
    /// "Check for updates": check now and report the result.
    CheckForUpdates,
    /// Install the available update (downloading it first if needed). The
    /// app exits when the installer starts.
    InstallUpdate,
}
