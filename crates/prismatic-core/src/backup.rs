use crate::engines::sqlite::{self, SqlitePlugin};
use crate::error::{CoreError, Result};
use crate::file;
use chrono::Local;
use rusqlite::{backup::Backup, Connection, ErrorCode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_BACKUPS: usize = 10;

pub struct BackupManager;

impl BackupManager {
    /// Copy the save to `save_backups` and delete the oldest copies past the
    /// limit.
    pub fn create_backup(save_path: &Path) -> Result<PathBuf> {
        let backup = Self::copy_save(save_path, SqlitePlugin::is_sqlite_file(save_path))?;
        Self::prune_after(save_path, &backup)?;
        Ok(backup)
    }

    /// The same for a database this process has open. It never opens the file
    /// itself: on Unix, closing it would drop SQLite's locks.
    pub(crate) fn create_database_backup(db: &Path) -> Result<PathBuf> {
        let backup = Self::copy_save(db, true)?;
        Self::prune_after(db, &backup)?;
        Ok(backup)
    }

    fn copy_save(save_path: &Path, is_database: bool) -> Result<PathBuf> {
        if !save_path.exists() {
            return Err("Save file does not exist".into());
        }
        // The write would be refused after this, so don't leave a copy for
        // every try.
        file::check_writable(save_path)?;

        let backup_dir = Self::backup_dir_for(save_path)?;
        fs::create_dir_all(&backup_dir).map_err(|e| format!("Failed to create backup dir: {e}"))?;

        let file_name = save_path
            .file_name()
            .ok_or("Invalid file name")?
            .to_string_lossy();
        let timestamp = Local::now().format("%Y%m%d_%H%M%S");
        // Several backups in the same second must not overwrite each other.
        let mut backup_path = backup_dir.join(format!("{file_name}_{timestamp}"));
        let mut n = 1;
        while backup_path.exists() {
            backup_path = backup_dir.join(format!("{file_name}_{timestamp}_{n}"));
            n += 1;
        }

        let bytes = if is_database {
            database_bytes(save_path)?
        } else {
            fs::read(save_path).map_err(|e| CoreError::io("Failed to read", save_path, e))?
        };
        // Written in one step: an incomplete copy must not be offered as a
        // backup, even when the app is stopped halfway.
        file::replace(&backup_path, &bytes)?;
        // Keep a private save's backup private.
        let permissions = fs::metadata(save_path).map(|m| m.permissions());
        permissions
            .and_then(|p| fs::set_permissions(&backup_path, p))
            .map_err(|e| CoreError::io("Failed to protect backup", &backup_path, e))?;
        Ok(backup_path)
    }

    fn prune_after(save_path: &Path, newest: &Path) -> Result<()> {
        let backup_dir = Self::backup_dir_for(save_path)?;
        let file_name = save_path
            .file_name()
            .ok_or("Invalid file name")?
            .to_string_lossy();
        Self::prune_old_backups(&backup_dir, &file_name, Some(newest))
    }

    pub fn list_backups(save_path: &Path) -> Result<Vec<BackupEntry>> {
        let backup_dir = Self::backup_dir_for(save_path)?;
        if !backup_dir.exists() {
            return Ok(vec![]);
        }

        let file_name = save_path
            .file_name()
            .ok_or("Invalid file name")?
            .to_string_lossy()
            .to_string();

        let mut entries: Vec<BackupEntry> = fs::read_dir(&backup_dir)
            .map_err(|e| format!("Failed to read backup dir: {e}"))?
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().to_string_lossy().to_string();
                if is_backup_of(&name, &file_name) {
                    let meta = entry.metadata().ok()?;
                    Some(BackupEntry {
                        path: entry.path().to_string_lossy().to_string(),
                        name: name.clone(),
                        size: meta.len(),
                        modified: meta
                            .modified()
                            .ok()
                            .map(|t| chrono::DateTime::<Local>::from(t).to_rfc3339())
                            .unwrap_or_default(),
                    })
                } else {
                    None
                }
            })
            .collect();

        entries.sort_by(|a, b| b.modified.cmp(&a.modified));
        Ok(entries)
    }

    /// Back up the save as it is now, then put the backup in its place.
    pub fn restore_backup(backup_path: &Path, save_path: &Path) -> Result<()> {
        let is_database =
            SqlitePlugin::is_sqlite_file(backup_path) && SqlitePlugin::is_sqlite_file(save_path);
        // Prune last: the backup to restore may be the oldest one.
        let before = if save_path.exists() {
            Some(Self::copy_save(save_path, is_database)?)
        } else {
            None
        };
        if is_database {
            restore_database(backup_path, save_path)?;
        } else {
            let backup = fs::read(backup_path)
                .map_err(|e| CoreError::io("Failed to read backup", backup_path, e))?;
            file::replace(save_path, &backup)?;
        }
        match before {
            Some(before) => Self::prune_after(save_path, &before),
            None => Ok(()),
        }
    }

    fn backup_dir_for(save_path: &Path) -> Result<PathBuf> {
        let parent = save_path.parent().ok_or("No parent directory")?;
        Ok(parent.join("save_backups"))
    }

    /// `newest` was made just now and is kept whatever the clock says.
    fn prune_old_backups(backup_dir: &Path, file_name: &str, newest: Option<&Path>) -> Result<()> {
        let mut backups: Vec<_> = fs::read_dir(backup_dir)
            .map_err(|e| format!("Failed to read backup dir: {e}"))?
            .filter_map(|e| e.ok())
            .filter(|e| is_backup_of(&e.file_name().to_string_lossy(), file_name))
            .filter(|e| newest != Some(e.path().as_path()))
            .collect();

        backups.sort_by(|a, b| {
            let ma = a.metadata().and_then(|m| m.modified()).ok();
            let mb = b.metadata().and_then(|m| m.modified()).ok();
            mb.cmp(&ma)
        });

        let keep = MAX_BACKUPS - usize::from(newest.is_some());
        for old in backups.into_iter().skip(keep) {
            let _ = fs::remove_file(old.path());
        }

        Ok(())
    }
}

/// The whole database as one file's bytes, with the changes that are still in
/// its `-wal` file.
fn database_bytes(path: &Path) -> Result<Vec<u8>> {
    let read = || -> rusqlite::Result<Vec<u8>> {
        Ok(sqlite::open_existing(path)?.serialize("main")?.to_vec())
    };
    match read() {
        Ok(bytes) => Ok(bytes),
        // Too damaged for SQLite, but still worth a copy before it changes.
        Err(e) if is_damaged(&e) => {
            fs::read(path).map_err(|e| CoreError::io("Failed to read", path, e))
        }
        Err(e) => Err(e.into()),
    }
}

/// Copy a database over another through SQLite: a `-wal` file left next to
/// the save would otherwise bring the replaced contents back, and the game
/// may have the save open.
fn restore_database(from: &Path, to: &Path) -> Result<()> {
    let source = sqlite::open_existing(from)?;
    // A damaged backup must not replace anything.
    source.query_row("SELECT COUNT(*) FROM sqlite_master", [], |_| Ok(()))?;
    let copy = || -> rusqlite::Result<()> {
        let mut target = sqlite::open_existing(to)?;
        copy_database(&source, &mut target)
    };
    match copy() {
        Err(e) if is_damaged(&e) => {
            // The save itself is unreadable, so nothing in its journals counts.
            drop(source);
            let backup = database_bytes(from)?;
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut name = to.as_os_str().to_owned();
                name.push(suffix);
                match fs::remove_file(&name) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(CoreError::io("Failed to delete", PathBuf::from(name), e))
                    }
                    _ => {}
                }
            }
            file::replace(to, &backup)
        }
        result => Ok(result?),
    }
}

fn copy_database(source: &Connection, target: &mut Connection) -> rusqlite::Result<()> {
    use rusqlite::backup::StepResult;
    let backup = Backup::new(source, target)?;
    match backup.step(-1)? {
        StepResult::Done => Ok(()),
        // Locked for longer than the connections' timeout.
        _ => Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("the database is in use by another program".into()),
        )),
    }
}

fn is_damaged(e: &rusqlite::Error) -> bool {
    matches!(
        e.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// Whether `name` is a backup of the save called `file_name`: exactly
/// `{file_name}_{YYYYMMDD}_{HHMMSS}`, optionally followed by `_{n}` (several
/// backups in one second). A plain prefix match would also take the backups
/// of `save.dat2` for `save.dat`.
fn is_backup_of(name: &str, file_name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix(file_name)
        .and_then(|r| r.strip_prefix('_'))
    else {
        return false;
    };
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let mut parts = rest.split('_');
    let (Some(date), Some(time)) = (parts.next(), parts.next()) else {
        return false;
    };
    if !digits(date, 8) || !digits(time, 6) {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, _) => true,
        (Some(n), None) => !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    /// Creates a unique temp directory for a test and returns its path.
    /// The caller is responsible for removing it when done.
    fn make_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("backup_test_{}_{}", name, std::process::id()));
        fs::create_dir_all(&dir).expect("failed to create test dir");
        dir
    }

    /// Writes `content` to `path`, creating parent directories as needed.
    fn write_file(path: &Path, content: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("failed to create parent dir");
        }
        fs::write(path, content).expect("failed to write file");
    }

    // -------------------------------------------------------------------------
    // 1. create_backup — creates a backup file in the backup directory
    // -------------------------------------------------------------------------
    #[test]
    fn test_create_backup_creates_file() {
        let dir = make_test_dir("create_file");
        let save_path = dir.join("save.dat");
        write_file(&save_path, b"save data");

        let backup_path =
            BackupManager::create_backup(&save_path).expect("create_backup should succeed");

        assert!(backup_path.exists(), "backup file should exist on disk");

        let backup_dir = dir.join("save_backups");
        assert!(
            backup_path.starts_with(&backup_dir),
            "backup should be inside the save_backups subdirectory"
        );

        let backup_name = backup_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(
            backup_name.starts_with("save.dat_"),
            "backup name should be prefixed with the original filename"
        );

        let contents = fs::read(&backup_path).expect("should be able to read backup");
        assert_eq!(
            contents, b"save data",
            "backup contents should match original"
        );

        fs::remove_dir_all(&dir).ok();
    }

    // -------------------------------------------------------------------------
    // 2. create_backup creates directory — backup dir is created if it doesn't exist
    // -------------------------------------------------------------------------
    #[test]
    fn test_create_backup_creates_backup_dir() {
        let dir = make_test_dir("create_dir");
        let save_path = dir.join("save.dat");
        write_file(&save_path, b"hello");

        let backup_dir = dir.join("save_backups");
        assert!(!backup_dir.exists(), "backup dir should not exist yet");

        BackupManager::create_backup(&save_path).expect("create_backup should succeed");

        assert!(backup_dir.exists(), "backup dir should have been created");
        assert!(backup_dir.is_dir(), "backup dir should be a directory");

        fs::remove_dir_all(&dir).ok();
    }

    // -------------------------------------------------------------------------
    // 3. list_backups — returns backups sorted by date (newest first)
    // -------------------------------------------------------------------------
    #[test]
    fn test_list_backups_sorted_newest_first() {
        let dir = make_test_dir("list_sorted");
        let backup_dir = dir.join("save_backups");
        fs::create_dir_all(&backup_dir).unwrap();

        // Create three backup files with artificially separated modified times
        // so that filesystem resolution is not an issue.
        let names = [
            "save.dat_20240101_120000",
            "save.dat_20240102_120000",
            "save.dat_20240103_120000",
        ];
        let base_time = SystemTime::now() - Duration::from_secs(60);

        for (i, name) in names.iter().enumerate() {
            let path = backup_dir.join(name);
            fs::write(&path, b"data").unwrap();
            // Stagger modified times by 10 seconds each
            let mtime = base_time + Duration::from_secs(i as u64 * 10);
            filetime_set(&path, mtime);
        }

        let save_path = dir.join("save.dat");
        write_file(&save_path, b"current");

        let entries = BackupManager::list_backups(&save_path).expect("list_backups should succeed");

        assert_eq!(entries.len(), 3, "should find all 3 backup files");

        // modified is rfc3339; sorted newest first means descending order
        for window in entries.windows(2) {
            assert!(
                window[0].modified >= window[1].modified,
                "entries should be sorted newest first: {} < {}",
                window[0].modified,
                window[1].modified
            );
        }

        // The most recent entry should correspond to the last-created file
        assert!(
            entries[0].name.contains("20240103"),
            "newest entry name should contain 20240103, got: {}",
            entries[0].name
        );

        fs::remove_dir_all(&dir).ok();
    }

    // -------------------------------------------------------------------------
    // 4. list_backups empty dir — returns empty vec when no backups exist
    // -------------------------------------------------------------------------
    #[test]
    fn test_list_backups_empty_when_no_backups() {
        let dir = make_test_dir("list_empty");
        let save_path = dir.join("save.dat");
        // No save file and no backup dir needed — list_backups checks existence.

        let entries = BackupManager::list_backups(&save_path)
            .expect("list_backups should succeed even when backup dir is absent");

        assert!(
            entries.is_empty(),
            "should return empty vec when no backups exist"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restoring_the_oldest_backup_works_when_the_list_is_full() {
        let dir = make_test_dir("restore_oldest");
        let save_path = dir.join("save.dat");
        for i in 0..MAX_BACKUPS {
            write_file(&save_path, format!("version {i}").as_bytes());
            let backup = BackupManager::create_backup(&save_path).unwrap();
            let age = Duration::from_secs(60 * (MAX_BACKUPS - i) as u64);
            let file = fs::File::options().write(true).open(backup).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        }
        let backups = BackupManager::list_backups(&save_path).unwrap();
        let oldest = PathBuf::from(&backups.last().unwrap().path);

        // Backing up the current save first removes this one from the list.
        BackupManager::restore_backup(&oldest, &save_path).unwrap();
        assert_eq!(fs::read(&save_path).unwrap(), b"version 0");
        fs::remove_dir_all(&dir).ok();
    }

    // -------------------------------------------------------------------------
    // 5. restore_backup — restores a backup file to the original path
    // -------------------------------------------------------------------------
    #[test]
    fn test_restore_backup_overwrites_save() {
        let dir = make_test_dir("restore");
        let save_path = dir.join("save.dat");
        let backup_dir = dir.join("save_backups");
        fs::create_dir_all(&backup_dir).unwrap();

        // Create a "current" save and a backup with different content.
        write_file(&save_path, b"current save");
        let backup_path = backup_dir.join("save.dat_20240101_000000");
        write_file(&backup_path, b"old save data");

        BackupManager::restore_backup(&backup_path, &save_path)
            .expect("restore_backup should succeed");

        let restored = fs::read(&save_path).expect("save file should exist after restore");
        assert_eq!(
            restored, b"old save data",
            "save file should contain the backup's content"
        );

        fs::remove_dir_all(&dir).ok();
    }

    // -------------------------------------------------------------------------
    // 6. prune_old_backups — keeps only MAX_BACKUPS most recent files
    // -------------------------------------------------------------------------
    #[test]
    fn test_prune_old_backups_removes_excess() {
        let dir = make_test_dir("prune_excess");
        let backup_dir = dir.join("save_backups");
        fs::create_dir_all(&backup_dir).unwrap();

        // Create MAX_BACKUPS + 3 backup files, staggering modified times.
        let total = MAX_BACKUPS + 3;
        let base_time = SystemTime::now() - Duration::from_secs(total as u64 * 10);

        for i in 0..total {
            let name = format!("save.dat_20240101_{:06}", i);
            let path = backup_dir.join(&name);
            fs::write(&path, b"x").unwrap();
            let mtime = base_time + Duration::from_secs(i as u64 * 10);
            filetime_set(&path, mtime);
        }

        // The test module is inside backup.rs so it can call the private method directly.
        BackupManager::prune_old_backups(&backup_dir, "save.dat", None)
            .expect("prune should succeed");

        let remaining: Vec<_> = fs::read_dir(&backup_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();

        assert_eq!(
            remaining.len(),
            MAX_BACKUPS,
            "prune should leave exactly MAX_BACKUPS ({}) files, found {}",
            MAX_BACKUPS,
            remaining.len()
        );

        fs::remove_dir_all(&dir).ok();
    }

    // -------------------------------------------------------------------------
    // 7. prune with fewer than max — doesn't delete anything when under limit
    // -------------------------------------------------------------------------
    #[test]
    fn test_prune_does_not_delete_when_under_limit() {
        let dir = make_test_dir("prune_under");
        let backup_dir = dir.join("save_backups");
        fs::create_dir_all(&backup_dir).unwrap();

        let count = MAX_BACKUPS - 2;
        for i in 0..count {
            let name = format!("save.dat_20240101_{:06}", i);
            let path = backup_dir.join(&name);
            fs::write(&path, b"x").unwrap();
        }

        BackupManager::prune_old_backups(&backup_dir, "save.dat", None)
            .expect("prune should succeed");

        let remaining: Vec<_> = fs::read_dir(&backup_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();

        assert_eq!(
            remaining.len(),
            count,
            "prune should not delete files when count ({}) is below MAX_BACKUPS ({})",
            count,
            MAX_BACKUPS
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_backups_in_the_same_second_are_all_kept() {
        let dir = make_test_dir("same_second");
        let save_path = dir.join("save.dat");
        let mut paths = Vec::new();
        for i in 0..3 {
            write_file(&save_path, format!("version {i}").as_bytes());
            paths.push(BackupManager::create_backup(&save_path).unwrap());
        }
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 3, "each backup gets its own file");
        assert_eq!(BackupManager::list_backups(&save_path).unwrap().len(), 3);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_backups_of_a_longer_name_are_not_listed() {
        let dir = make_test_dir("similar_names");
        let save_path = dir.join("save.dat");
        let other = dir.join("save.dat2");
        write_file(&save_path, b"one");
        write_file(&other, b"two");
        BackupManager::create_backup(&save_path).unwrap();
        BackupManager::create_backup(&other).unwrap();
        BackupManager::create_backup(&other).unwrap();
        // Not backups at all, though they share the prefix.
        let backup_dir = dir.join("save_backups");
        write_file(&backup_dir.join("save.dat_notes.txt"), b"x");
        write_file(&backup_dir.join("save.dat_20240101_120000_x"), b"x");

        let mine = BackupManager::list_backups(&save_path).unwrap();
        assert_eq!(mine.len(), 1, "{mine:?}");
        assert!(mine[0].name.starts_with("save.dat_2"));
        assert_eq!(BackupManager::list_backups(&other).unwrap().len(), 2);

        // Pruning one save never deletes another save's backups.
        for _ in 0..MAX_BACKUPS + 2 {
            BackupManager::create_backup(&save_path).unwrap();
        }
        assert_eq!(
            BackupManager::list_backups(&save_path).unwrap().len(),
            MAX_BACKUPS
        );
        assert_eq!(BackupManager::list_backups(&other).unwrap().len(), 2);
        assert!(backup_dir.join("save.dat_notes.txt").exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_backup_name_pattern() {
        assert!(is_backup_of("a.sav_20240101_120000", "a.sav"));
        assert!(is_backup_of("a.sav_20240101_120000_3", "a.sav"));
        assert!(!is_backup_of("a.sav", "a.sav"));
        assert!(!is_backup_of("a.sav2_20240101_120000", "a.sav"));
        assert!(!is_backup_of("a.sav_2024_120000", "a.sav"));
        assert!(!is_backup_of("a.sav_20240101_120000_", "a.sav"));
    }

    #[test]
    fn a_backup_made_with_the_clock_set_back_is_kept() {
        let dir = make_test_dir("clock_back");
        let save_path = dir.join("save.dat");
        write_file(&save_path, b"now");
        for i in 0..MAX_BACKUPS as u64 {
            let old = BackupManager::create_backup(&save_path).unwrap();
            filetime_set(&old, SystemTime::now() + Duration::from_secs(3600 + i));
        }
        let newest = BackupManager::create_backup(&save_path).unwrap();
        assert!(newest.exists());
        let count = BackupManager::list_backups(&save_path).unwrap().len();
        assert_eq!(count, MAX_BACKUPS);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_read_only_save_is_refused_without_a_copy() {
        let dir = make_test_dir("read_only");
        let save_path = dir.join("save.dat");
        write_file(&save_path, b"x");
        let writable = fs::metadata(&save_path).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&save_path, read_only).unwrap();
        let error = BackupManager::create_backup(&save_path).unwrap_err();
        fs::set_permissions(&save_path, writable).unwrap();
        assert!(error.to_string().contains("read-only"), "{error}");
        assert!(BackupManager::list_backups(&save_path).unwrap().is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    fn names(db: &Path) -> Vec<String> {
        let conn = Connection::open(db).unwrap();
        let mut stmt = conn.prepare("SELECT name FROM t ORDER BY rowid").unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    /// A database whose last change is only in its `-wal` file, and the
    /// connection that keeps it there.
    fn wal_database(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE t (name TEXT);
             INSERT INTO t VALUES ('first');
             PRAGMA wal_checkpoint(TRUNCATE);
             INSERT INTO t VALUES ('second');",
        )
        .unwrap();
        conn
    }

    #[test]
    fn a_database_backup_has_the_changes_in_the_wal_file() {
        let dir = make_test_dir("wal_backup");
        let db = dir.join("save.db");
        let game = wal_database(&db);
        let backup = BackupManager::create_backup(&db).unwrap();
        assert_eq!(names(&backup), ["first", "second"]);
        drop(game);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restoring_a_database_replaces_what_is_in_the_wal_file() {
        let dir = make_test_dir("wal_restore");
        let db = dir.join("save.db");
        let game = wal_database(&db);
        let backup = BackupManager::create_backup(&db).unwrap();
        game.execute_batch("DELETE FROM t; INSERT INTO t VALUES ('later');")
            .unwrap();
        // While the game has it open.
        BackupManager::restore_backup(&backup, &db).unwrap();
        assert_eq!(names(&db), ["first", "second"]);
        let seen: i64 = game
            .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(seen, 2, "the open connection sees the restored rows");
        drop(game);
        assert_eq!(names(&db), ["first", "second"]);
        // What was replaced is in the backup made first.
        let newest = BackupManager::list_backups(&db).unwrap();
        assert!(newest
            .iter()
            .any(|b| names(Path::new(&b.path)) == ["later"]));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_damaged_database_can_be_backed_up_and_restored() {
        let dir = make_test_dir("damaged_db");
        let db = dir.join("save.db");
        drop(wal_database(&db));
        let backup = BackupManager::create_backup(&db).unwrap();
        let mut bytes = fs::read(&db).unwrap();
        bytes[16..].fill(0xff);
        fs::write(&db, &bytes).unwrap();
        fs::write(dir.join("save.db-wal"), b"stale").unwrap();
        BackupManager::restore_backup(&backup, &db).unwrap();
        assert_eq!(names(&db), ["first", "second"]);
        fs::remove_dir_all(&dir).ok();
    }

    // -------------------------------------------------------------------------
    // Helper: set file modification time via std (platform-agnostic enough for tests)
    // -------------------------------------------------------------------------
    fn filetime_set(path: &Path, time: SystemTime) {
        // We use std::fs::File + set_modified where available.
        // On Windows this requires the `set_modified` stabilised in Rust 1.75.
        // Fall back gracefully: if it errors, we skip the ordering guarantee.
        let _ = fs::File::options()
            .write(true)
            .open(path)
            .and_then(|f| f.set_modified(time));
    }
}
