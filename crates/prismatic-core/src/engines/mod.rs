//! Save-file engines. Each engine implements [`EnginePlugin`]; the
//! [`EngineRegistry`] holds them and picks one for a folder.

pub mod flash;
mod launcher;
pub mod pixel_game_maker_mv;
pub mod renpy;
pub mod rpg_maker_mv;
pub mod rpg_maker_vx_ace;
pub mod sqlite;
pub mod sugarcube;
pub mod sync;
pub mod types;
pub mod unity;
pub mod unreal_engine;
pub mod utils;
pub mod wolf_rpg_editor;

use crate::error::{CoreError, Result};
use std::path::Path;
use std::sync::Arc;
use types::*;

pub trait EnginePlugin: Send + Sync {
    fn info(&self) -> EngineInfo;
    fn detect(&self, game_dir: &Path) -> bool;
    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>>;
    fn parse_save(&self, save_path: &Path, game_dir: &Path) -> Result<SaveData>;
    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()>;
    fn resolve_names(&self, game_dir: &Path) -> Result<NameMap>;

    /// Which parts of [`SaveData`] `write_save` writes back. The editor
    /// shows the parts it doesn't write as read-only.
    fn write_scope(&self) -> WriteScope {
        WriteScope::RAW_ONLY
    }

    /// [`write_scope`](Self::write_scope) for one save, `data` as
    /// [`parse_save`](Self::parse_save) read it from `save_path`: nothing, if
    /// this file can be shown but not written back unharmed. Reads the file.
    fn write_scope_for(&self, _save_path: &Path, _data: &SaveData) -> WriteScope {
        self.write_scope()
    }

    /// Copy the structured sections into `data.raw`. Only engines whose
    /// scope has both `raw` and `sections` implement it; the default does
    /// nothing. Some engines' `write_save` applies the sections itself (RPG
    /// Maker MV, Pixel Game Maker MV), others write `raw` as it is (Unity,
    /// Flash), so a caller that edits sections calls this before writing.
    fn sections_to_raw(&self, _data: &mut SaveData) {}

    /// Update the structured sections from `data.raw` after the raw tree
    /// was edited. Entries keep their position in the section lists (new
    /// ones are appended, vanished ones keep their place with the value
    /// from raw), so a position stays a stable address for the session.
    /// The default does nothing.
    fn raw_to_sections(&self, _data: &mut SaveData, _names: &NameMap) {}

    fn apply_debug_patch(&self, _game_dir: &Path) -> Result<PatchInfo> {
        Err(CoreError::DebugPatchUnsupported)
    }
    fn revert_debug_patch(&self, _game_dir: &Path, _patch: &PatchInfo) -> Result<()> {
        Err(CoreError::DebugPatchUnsupported)
    }
    /// The debug patch currently applied to `game_dir`, worked out from the
    /// files on disk. `None` when no patch is applied or the engine has none.
    fn debug_patch_status(&self, _game_dir: &Path) -> Option<PatchInfo> {
        None
    }
}

pub struct EngineRegistry {
    engines: Vec<Arc<dyn EnginePlugin>>,
}

impl Default for EngineRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self {
            engines: Vec::new(),
        }
    }

    /// A registry with every built-in engine, in detection order.
    pub fn with_builtin_engines() -> Self {
        let mut registry = Self::new();
        registry.register(Box::new(rpg_maker_mv::RpgMakerMvPlugin));
        registry.register(Box::new(pixel_game_maker_mv::PgmmvPlugin));
        registry.register(Box::new(renpy::RenpyPlugin));
        registry.register(Box::new(rpg_maker_vx_ace::RpgMakerVxaPlugin));
        registry.register(Box::new(wolf_rpg_editor::WolfRpgEditorPlugin));
        registry.register(Box::new(flash::FlashSolPlugin));
        registry.register(Box::new(unreal_engine::UnrealPlugin));
        registry.register(Box::new(sugarcube::SugarCubePlugin));
        registry.register(Box::new(sqlite::SqlitePlugin));
        registry.register(Box::new(unity::UnityPlugin));
        registry
    }

    pub fn register(&mut self, engine: Box<dyn EnginePlugin>) {
        self.engines.push(Arc::from(engine));
    }

    pub fn list_engines(&self) -> Vec<EngineInfo> {
        self.engines.iter().map(|e| e.info()).collect()
    }

    pub fn detect_engine(&self, game_dir: &Path) -> Option<Arc<dyn EnginePlugin>> {
        self.engines.iter().find(|e| e.detect(game_dir)).cloned()
    }

    pub fn get_engine(&self, id: &str) -> Option<Arc<dyn EnginePlugin>> {
        self.engines.iter().find(|e| e.info().id == id).cloned()
    }
}

/// Check that `dir` is the kind of folder `engine` expects (see
/// [`FolderKind`]). On failure the error is [`CoreError::InvalidFolder`],
/// whose `reason` says what is wrong and whose `hint` says what to pick.
pub fn validate_folder(engine: &dyn EnginePlugin, dir: &Path) -> Result<()> {
    let info = engine.info();
    let default_hint = info.save_dir_hint.clone().unwrap_or_default();
    let invalid = |reason: String, hint: String| CoreError::InvalidFolder { reason, hint };

    if !dir.is_dir() {
        return Err(invalid(
            format!("Folder not found: {}", dir.display()),
            default_hint,
        ));
    }

    match info.folder_kind {
        FolderKind::GameRoot => {
            if engine.detect(dir) {
                return Ok(());
            }
            // A common mistake is picking the save folder inside the game.
            let game_root = dir.ancestors().skip(1).take(3).find(|a| engine.detect(a));
            if let Some(root) = game_root {
                return Err(invalid(
                    format!(
                        "This is a folder inside a {} game, not the game folder",
                        info.name
                    ),
                    format!("Choose the game folder instead: {}", root.display()),
                ));
            }
            let has_saves = utils::dir_has_extension(dir, &info.save_extensions);
            let reason = if has_saves {
                format!(
                    "This looks like a save folder. {} needs the game folder",
                    info.name
                )
            } else {
                format!("This folder doesn't look like a {} game", info.name)
            };
            Err(invalid(reason, default_hint))
        }
        FolderKind::SaveFolder => {
            if engine.list_saves(dir).is_ok_and(|saves| !saves.is_empty()) {
                return Ok(());
            }
            let extensions = info
                .save_extensions
                .iter()
                .map(|e| format!(".{e}"))
                .collect::<Vec<_>>()
                .join(", ");
            Err(invalid(
                format!("No {} save files ({extensions}) in this folder", info.name),
                default_hint,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_engines_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn every_engine_declares_folder_kind_and_extensions() {
        let registry = EngineRegistry::with_builtin_engines();
        let infos = registry.list_engines();
        assert_eq!(infos.len(), 10);
        for info in &infos {
            assert!(
                !info.save_extensions.is_empty(),
                "{} has no extensions",
                info.id
            );
            for ext in &info.save_extensions {
                assert!(
                    !ext.starts_with('.'),
                    "{}: extension {ext} has a dot",
                    info.id
                );
                assert_eq!(
                    ext,
                    &ext.to_lowercase(),
                    "{}: extension {ext} not lower case",
                    info.id
                );
            }
        }
        let kind = |id: &str| infos.iter().find(|i| i.id == id).unwrap().folder_kind;
        for id in [
            "rpg-maker-mv",
            "pixel-game-maker-mv",
            "renpy",
            "rpg-maker-vx-ace",
            "wolf-rpg-editor",
        ] {
            assert_eq!(kind(id), FolderKind::GameRoot, "{id}");
        }
        for id in ["flash", "unreal-engine", "sugarcube", "sqlite", "unity"] {
            assert_eq!(kind(id), FolderKind::SaveFolder, "{id}");
        }
        let mv = infos.iter().find(|i| i.id == "rpg-maker-mv").unwrap();
        assert!(mv.save_extensions.contains(&"rpgsave".to_string()));
        assert!(mv.save_extensions.contains(&"rmmzsave".to_string()));
    }

    #[test]
    fn validate_game_root_accepts_game_and_redirects_from_save_folder() {
        let root = temp_dir("validate_root");
        fs::create_dir_all(root.join("www/js")).unwrap();
        fs::write(root.join("www/js/rpg_managers.js"), "").unwrap();
        fs::create_dir_all(root.join("www/save")).unwrap();
        fs::write(root.join("www/save/file1.rpgsave"), "x").unwrap();

        let engine = rpg_maker_mv::RpgMakerMvPlugin;
        validate_folder(&engine, &root).expect("game root is valid");

        match validate_folder(&engine, &root.join("www/save")) {
            Err(CoreError::InvalidFolder { hint, .. }) => {
                assert!(hint.contains(&root.display().to_string()), "hint: {hint}")
            }
            other => panic!("expected InvalidFolder, got {other:?}"),
        }

        let empty = temp_dir("validate_root_empty");
        assert!(matches!(
            validate_folder(&engine, &empty),
            Err(CoreError::InvalidFolder { .. })
        ));
        fs::remove_dir_all(&root).ok();
        fs::remove_dir_all(&empty).ok();
    }

    #[test]
    fn validate_save_folder_needs_save_files() {
        let dir = temp_dir("validate_saves");
        let engine = unity::UnityPlugin;
        assert!(matches!(
            validate_folder(&engine, &dir),
            Err(CoreError::InvalidFolder { .. })
        ));
        fs::write(dir.join("slot1.json"), "{}").unwrap();
        validate_folder(&engine, &dir).expect("folder with a .json save is valid");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn validate_missing_folder() {
        let engine = unity::UnityPlugin;
        let missing = std::env::temp_dir().join("prismatic_engines_does_not_exist");
        assert!(matches!(
            validate_folder(&engine, &missing),
            Err(CoreError::InvalidFolder { .. })
        ));
    }
}
