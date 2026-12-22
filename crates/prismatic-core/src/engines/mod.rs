//! Save-file engines. Each engine implements [`EnginePlugin`]; the
//! [`EngineRegistry`] holds them and picks one for a folder.

pub mod flash;
pub mod pixel_game_maker_mv;
pub mod renpy;
pub mod rpg_maker_mv;
pub mod rpg_maker_vx_ace;
pub mod sqlite;
pub mod sugarcube;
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

    fn apply_debug_patch(&self, _game_dir: &Path) -> Result<PatchInfo> {
        Err(CoreError::DebugPatchUnsupported)
    }
    fn revert_debug_patch(&self, _game_dir: &Path, _patch: &PatchInfo) -> Result<()> {
        Err(CoreError::DebugPatchUnsupported)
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
