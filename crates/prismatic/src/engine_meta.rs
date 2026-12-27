//! What the UI shows about each engine beyond the core's `EngineInfo`:
//! the folder browser's title and start folder, and the in-game hotkeys the
//! debug patch enables (from 1.x's `engine-config.ts` and start page).

use prismatic_core::engines::types::{EngineInfo, FolderKind};
use std::path::{Path, PathBuf};

/// The debug patch's effect in the game, shown on engine cards and in the
/// editor's game card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugInfo {
    /// `(key, what it does)`.
    pub keys: &'static [(&'static str, &'static str)],
    /// What the patch changes on disk.
    pub note: &'static str,
}

pub fn debug_info(engine_id: &str) -> Option<DebugInfo> {
    const RPG_MAKER_KEYS: &[(&str, &str)] =
        &[("F9", "Variable and switch editor"), ("F8", "Console")];
    Some(match engine_id {
        "rpg-maker-mv" => DebugInfo {
            keys: RPG_MAKER_KEYS,
            note: "Adds a debug plugin to js/plugins",
        },
        "rpg-maker-vx-ace" => DebugInfo {
            keys: RPG_MAKER_KEYS,
            note: "Adds a shortcut that starts the game in test mode",
        },
        "renpy" => DebugInfo {
            keys: &[("Shift+O", "Developer console"), ("Shift+R", "Reload game")],
            note: "Adds a config file to the game folder",
        },
        "wolf-rpg-editor" => DebugInfo {
            keys: &[("F3", "Debug window"), ("F10", "Pause game")],
            note: "Adds a shortcut that starts the game with debug flags",
        },
        _ => return None,
    })
}

/// What to expect from the game after its save was edited.
pub fn save_note(engine_id: &str) -> Option<&'static str> {
    (engine_id == "renpy").then_some(
        "After an edit, the game may ask whether you trust the save, because it wasn't \
         written by the game itself. Answer Yes to load it.",
    )
}

/// "game folder" or "save folder", for titles and messages.
pub fn folder_noun(kind: FolderKind) -> &'static str {
    match kind {
        FolderKind::GameRoot => "game folder",
        FolderKind::SaveFolder => "save folder",
    }
}

/// Title of the folder browser for an engine.
pub fn browser_title(info: &EngineInfo) -> String {
    format!("Choose the {} {}", info.name, folder_noun(info.folder_kind))
}

/// The save formats as text, e.g. ".rpgsave, .rmmzsave".
pub fn formats(info: &EngineInfo) -> String {
    info.save_extensions
        .iter()
        .map(|e| format!(".{e}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Where saves usually live, with `%VAR%` placeholders the core expands.
/// `None` for engines whose folder is the game's own install folder.
pub fn default_dir(engine_id: &str) -> Option<String> {
    let windows = cfg!(target_os = "windows");
    let macos = cfg!(target_os = "macos");
    let dir = match engine_id {
        "flash" if windows => "%APPDATA%\\Macromedia\\Flash Player\\#SharedObjects".to_string(),
        "flash" if macos => {
            "%USERPROFILE%/Library/Preferences/Macromedia/Flash Player/#SharedObjects".to_string()
        }
        "flash" => "%USERPROFILE%/.macromedia/Flash_Player/#SharedObjects".to_string(),
        "unreal-engine" => "%LOCALAPPDATA%".to_string(),
        "unity" if windows => "%LOCALAPPDATA%Low".to_string(),
        "unity" if macos => "%APPDATA%".to_string(),
        "unity" => "%APPDATA%/unity3d".to_string(),
        "sugarcube" => return downloads_dir(),
        _ => return None,
    };
    Some(dir)
}

fn downloads_dir() -> Option<String> {
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(Path::to_path_buf))
        .map(|p| p.to_string_lossy().into_owned())
}

fn home_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|u| u.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The folder the browser opens in: the folder last chosen for the engine,
/// else its usual save location, else the home folder. Only folders that
/// exist are used.
pub fn start_dir(engine_id: &str, last_dir: Option<&str>) -> PathBuf {
    let candidates = [
        last_dir.map(PathBuf::from),
        default_dir(engine_id)
            .and_then(|d| prismatic_core::browse::resolve_browse_dir(None, Some(&d)).ok()),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.is_dir())
        .unwrap_or_else(home_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismatic_core::engines::EngineRegistry;

    #[test]
    fn titles_follow_the_folder_kind() {
        let registry = EngineRegistry::with_builtin_engines();
        let mv = registry.get_engine("rpg-maker-mv").unwrap().info();
        assert_eq!(browser_title(&mv), "Choose the RPG Maker MV/MZ game folder");
        let unity = registry.get_engine("unity").unwrap().info();
        assert_eq!(browser_title(&unity), "Choose the Unity save folder");
        assert_eq!(formats(&mv), ".rpgsave, .rmmzsave");
    }

    #[test]
    fn debug_info_exists_exactly_for_debug_engines() {
        let registry = EngineRegistry::with_builtin_engines();
        for info in registry.list_engines() {
            assert_eq!(
                debug_info(&info.id).is_some(),
                info.supports_debug,
                "{}",
                info.id
            );
        }
    }

    #[test]
    fn start_dir_prefers_an_existing_last_dir() {
        let tmp = std::env::temp_dir();
        assert_eq!(start_dir("unity", tmp.to_str()), tmp);
        let missing = tmp.join("prismatic_no_such_dir_for_start_dir");
        assert!(start_dir("rpg-maker-mv", missing.to_str()).is_dir());
    }
}
