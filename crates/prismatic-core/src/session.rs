//! The editing session: which engine and game folder are open, and which
//! save was loaded last.

use crate::backup::BackupManager;
use crate::browse::ScanCache;
use crate::diff::{compute_diff, DiffEntry};
use crate::engines::types::{NameMap, PatchInfo, SaveData, SaveFile};
use crate::engines::{EnginePlugin, EngineRegistry};
use crate::error::{CoreError, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The save that was loaded last, kept to diff against after a write.
#[derive(Debug, Clone)]
pub struct LoadedSave {
    pub path: PathBuf,
    pub raw: serde_json::Value,
}

/// Back up the save, then write `data` to it with `engine`. If that fails, the
/// save keeps its old content ([`crate::file::replace`]). Returns the
/// backup path. This is [`Session::write_save`] without the session, for
/// writing on a background thread.
pub fn write_with_backup(
    engine: &dyn EnginePlugin,
    save_path: &Path,
    data: &SaveData,
) -> Result<PathBuf> {
    let backup = BackupManager::create_backup(save_path)?;
    engine.write_save(save_path, data)?;
    Ok(backup)
}

/// What [`write_if_unchanged`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// The save was written. The fingerprint is that of the new file, `None`
    /// if it couldn't be read back.
    Saved {
        backup: PathBuf,
        fingerprint: Option<u64>,
    },
    /// Something else wrote to the save since it was read. Nothing was
    /// written and no backup was made.
    ChangedOnDisk,
}

/// [`write_with_backup`], but only if the file still has the fingerprint
/// ([`crate::file::fingerprint`]) it had when it was read. `None` writes
/// whatever is there.
pub fn write_if_unchanged(
    engine: &dyn EnginePlugin,
    save_path: &Path,
    data: &SaveData,
    read: Option<u64>,
) -> Result<Written> {
    if read.is_some_and(|read| crate::file::fingerprint(save_path).is_ok_and(|now| now != read)) {
        return Ok(Written::ChangedOnDisk);
    }
    let backup = write_with_backup(engine, save_path, data)?;
    Ok(Written::Saved {
        backup,
        fingerprint: crate::file::fingerprint(save_path).ok(),
    })
}

pub struct Session {
    registry: EngineRegistry,
    engine: Option<Arc<dyn EnginePlugin>>,
    game_dir: Option<PathBuf>,
    loaded: Option<LoadedSave>,
    scan_cache: Arc<ScanCache>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new(EngineRegistry::with_builtin_engines())
    }
}

impl Session {
    pub fn new(registry: EngineRegistry) -> Self {
        Self {
            registry,
            engine: None,
            game_dir: None,
            loaded: None,
            scan_cache: Arc::new(ScanCache::new()),
        }
    }

    pub fn registry(&self) -> &EngineRegistry {
        &self.registry
    }

    /// Open a game folder with the given engine. Forgets the loaded save.
    pub fn set_game(&mut self, engine_id: &str, game_dir: impl Into<PathBuf>) -> Result<()> {
        let engine = self
            .registry
            .get_engine(engine_id)
            .ok_or_else(|| CoreError::UnknownEngine(engine_id.to_string()))?;
        self.engine = Some(engine);
        self.game_dir = Some(game_dir.into());
        self.loaded = None;
        Ok(())
    }

    pub fn engine(&self) -> Option<&Arc<dyn EnginePlugin>> {
        self.engine.as_ref()
    }

    pub fn game_dir(&self) -> Option<&Path> {
        self.game_dir.as_deref()
    }

    pub fn loaded_save(&self) -> Option<&LoadedSave> {
        self.loaded.as_ref()
    }

    /// Path of the loaded save, or [`CoreError::NoSaveLoaded`].
    pub fn loaded_path(&self) -> Result<&Path> {
        self.loaded
            .as_ref()
            .map(|l| l.path.as_path())
            .ok_or(CoreError::NoSaveLoaded)
    }

    /// The shared deep-scan cache. Clone the `Arc` to scan on another thread.
    pub fn scan_cache(&self) -> Arc<ScanCache> {
        Arc::clone(&self.scan_cache)
    }

    fn engine_and_dir(&self) -> Result<(&Arc<dyn EnginePlugin>, &Path)> {
        let engine = self.engine.as_ref().ok_or(CoreError::NoEngine)?;
        let dir = self.game_dir.as_deref().ok_or(CoreError::NoGameDir)?;
        Ok((engine, dir))
    }

    pub fn list_saves(&self) -> Result<Vec<SaveFile>> {
        let (engine, dir) = self.engine_and_dir()?;
        engine.list_saves(dir)
    }

    /// Parse a save and remember it as the loaded save.
    pub fn load_save(&mut self, save_path: &Path) -> Result<SaveData> {
        let data = self.parse_save(save_path)?;
        self.loaded = Some(LoadedSave {
            path: save_path.to_path_buf(),
            raw: data.raw.clone(),
        });
        Ok(data)
    }

    /// Parse a save without changing the loaded save (for comparing).
    pub fn parse_save(&self, save_path: &Path) -> Result<SaveData> {
        let (engine, dir) = self.engine_and_dir()?;
        engine.parse_save(save_path, dir)
    }

    /// Back up the save, then write `data` to it. Returns the backup path.
    pub fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<PathBuf> {
        let (engine, _) = self.engine_and_dir()?;
        write_with_backup(engine.as_ref(), save_path, data)
    }

    pub fn names(&self) -> Result<NameMap> {
        let (engine, dir) = self.engine_and_dir()?;
        engine.resolve_names(dir)
    }

    /// Diff the loaded save (as it was when loaded) against the file at
    /// `save_path` as it is now.
    pub fn diff_with_loaded(&self, save_path: &Path) -> Result<Vec<DiffEntry>> {
        let old = &self.loaded.as_ref().ok_or(CoreError::NoSaveLoaded)?.raw;
        let new = self.parse_save(save_path)?;
        Ok(compute_diff(old, &new.raw, ""))
    }

    pub fn apply_debug_patch(&self) -> Result<PatchInfo> {
        let (engine, dir) = self.engine_and_dir()?;
        engine.apply_debug_patch(dir)
    }

    /// The debug patch applied to the open game, read from disk.
    pub fn debug_patch_status(&self) -> Result<Option<PatchInfo>> {
        let (engine, dir) = self.engine_and_dir()?;
        Ok(engine.debug_patch_status(dir))
    }

    /// Revert the debug patch found on disk. Does nothing if none is applied.
    pub fn revert_debug_patch(&self) -> Result<()> {
        let (engine, dir) = self.engine_and_dir()?;
        match engine.debug_patch_status(dir) {
            Some(patch) => engine.revert_debug_patch(dir, &patch),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_need_a_game() {
        let session = Session::default();
        assert!(matches!(session.list_saves(), Err(CoreError::NoEngine)));
        assert!(matches!(
            session.loaded_path(),
            Err(CoreError::NoSaveLoaded)
        ));
    }

    #[test]
    fn set_game_rejects_unknown_engine() {
        let mut session = Session::default();
        assert!(matches!(
            session.set_game("no-such-engine", "."),
            Err(CoreError::UnknownEngine(_))
        ));
    }

    #[test]
    fn a_save_the_game_wrote_since_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("prismatic_changed_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("slot1.json");
        std::fs::write(&save, r#"{"gold": 10}"#).unwrap();
        let mut session = Session::default();
        session.set_game("unity", &dir).unwrap();
        let engine = session.engine().unwrap().clone();
        let read = crate::file::fingerprint(&save).unwrap();
        let mut data = session.load_save(&save).unwrap();
        data.raw["gold"] = serde_json::json!(99);

        let progress = r#"{"gold": 10, "chapter": 2}"#;
        std::fs::write(&save, progress).unwrap();
        let write = |read| write_if_unchanged(engine.as_ref(), &save, &data, read).unwrap();
        assert_eq!(write(Some(read)), Written::ChangedOnDisk);
        assert_eq!(std::fs::read_to_string(&save).unwrap(), progress);
        assert!(BackupManager::list_backups(&save).unwrap().is_empty());

        // Overwriting on purpose keeps the game's version as a backup, and
        // the next save knows the file as it is now.
        let Written::Saved {
            backup,
            fingerprint,
        } = write(None)
        else {
            panic!("not written");
        };
        assert_eq!(std::fs::read_to_string(backup).unwrap(), progress);
        assert!(matches!(write(fingerprint), Written::Saved { .. }));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_write_and_diff_round_trip() {
        let dir = std::env::temp_dir().join(format!("prismatic_session_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("slot1.json");
        std::fs::write(&save, r#"{"gold": 10, "name": "Hero"}"#).unwrap();

        let mut session = Session::default();
        session.set_game("unity", &dir).unwrap();
        assert_eq!(session.list_saves().unwrap().len(), 1);

        let mut data = session.load_save(&save).unwrap();
        assert_eq!(session.loaded_path().unwrap(), save.as_path());
        data.raw["gold"] = serde_json::json!(99);
        let backup = session.write_save(&save, &data).unwrap();
        assert!(backup.is_file());

        let diff = session.diff_with_loaded(&save).unwrap();
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].path, "gold");
        assert_eq!(diff[0].new_value, Some(serde_json::json!(99)));
        std::fs::remove_dir_all(&dir).ok();
    }
}
