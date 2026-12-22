//! Folder browsing for the save-folder picker, and a cached deep scan that
//! counts save files below each subfolder.

use crate::engines::utils::has_any_extension;
use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// Maximum number of entries kept in the scan cache before it is cleared.
pub const MAX_CACHE_ENTRIES: usize = 500;

/// One row in the folder browser: a subfolder, or a matching save file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveDirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    /// For folders: matching files directly inside it (not recursive).
    pub file_count: usize,
}

/// Progress of [`deep_scan`], reported once per top-level subfolder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanProgress {
    pub path: String,
    /// Matching files anywhere below `path`.
    pub file_count: usize,
    pub folders_done: usize,
    pub folders_total: usize,
}

/// Recursive file counts keyed by folder and extension set, reused while the
/// folder's modification time is unchanged. Safe to share between threads.
#[derive(Debug, Default)]
pub struct ScanCache {
    entries: Mutex<HashMap<(PathBuf, String), (usize, SystemTime)>>,
}

impl ScanCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of cached folders.
    pub fn len(&self) -> usize {
        self.entries.lock().map(|e| e.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn get(&self, key: &(PathBuf, String), modified: SystemTime) -> Option<usize> {
        let entries = self.entries.lock().ok()?;
        match entries.get(key) {
            Some(&(count, cached)) if cached == modified => Some(count),
            _ => None,
        }
    }

    fn insert(&self, key: (PathBuf, String), count: usize, modified: SystemTime) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(key, (count, modified));
            // Evict everything if the cache grows too large.
            if entries.len() > MAX_CACHE_ENTRIES {
                entries.clear();
            }
        }
    }
}

/// The folder a browse starts in: `dir` if given, otherwise `default_dir`
/// with `%APPDATA%`-style placeholders expanded.
pub fn resolve_browse_dir(dir: Option<&str>, default_dir: Option<&str>) -> Result<PathBuf> {
    match (dir, default_dir) {
        (Some(d), _) => Ok(PathBuf::from(d)),
        (None, Some(dd)) => Ok(PathBuf::from(crate::platform::expand_env(dd))),
        (None, None) => Err(CoreError::Format(
            "No directory specified and no default directory provided".into(),
        )),
    }
}

/// List the subfolders of `dir` and the files in it whose extension is one of
/// `extensions` (case-insensitive). Folders come first, then by name.
pub fn browse_dir(dir: &Path, extensions: &[String]) -> Result<Vec<SaveDirEntry>> {
    if !dir.is_dir() {
        return Err(CoreError::Format(format!(
            "Directory not found: {}",
            dir.display()
        )));
    }

    let read = std::fs::read_dir(dir).map_err(|e| CoreError::io("Failed to read", dir, e))?;
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            // Only count immediate children, so large trees such as
            // %LOCALAPPDATA% don't freeze the browser.
            entries.push(SaveDirEntry {
                name,
                file_count: count_files_shallow(&path, extensions),
                path: path.to_string_lossy().to_string(),
                is_dir: true,
            });
        } else if has_any_extension(&path, extensions) {
            entries.push(SaveDirEntry {
                name,
                path: path.to_string_lossy().to_string(),
                is_dir: false,
                file_count: 0,
            });
        }
    }

    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    Ok(entries)
}

/// Count matching files below each subfolder of `dir`, calling `progress`
/// after each one. Counts are cached in `cache` per folder.
pub fn deep_scan(
    dir: &Path,
    extensions: &[String],
    cache: &ScanCache,
    mut progress: impl FnMut(ScanProgress),
) -> Result<()> {
    if !dir.is_dir() {
        return Err(CoreError::Format(format!(
            "Directory not found: {}",
            dir.display()
        )));
    }

    let subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| CoreError::io("Failed to read", dir, e))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();

    let ext_key = extension_key(extensions);
    let total = subdirs.len();
    for (i, subdir) in subdirs.iter().enumerate() {
        let file_count = count_files_recursive_cached(subdir, extensions, &ext_key, cache);
        progress(ScanProgress {
            path: subdir.to_string_lossy().to_string(),
            file_count,
            folders_done: i + 1,
            folders_total: total,
        });
    }
    Ok(())
}

fn extension_key(extensions: &[String]) -> String {
    let mut exts: Vec<String> = extensions.iter().map(|e| e.to_lowercase()).collect();
    exts.sort();
    exts.join(",")
}

fn dir_modified(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

fn count_files_recursive_cached(
    dir: &Path,
    extensions: &[String],
    ext_key: &str,
    cache: &ScanCache,
) -> usize {
    let key = (dir.to_path_buf(), ext_key.to_string());
    if let Some(modified) = dir_modified(dir) {
        if let Some(count) = cache.get(&key, modified) {
            return count;
        }
    }

    let mut count = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                count += count_files_recursive_cached(&path, extensions, ext_key, cache);
            } else if has_any_extension(&path, extensions) {
                count += 1;
            }
        }
    }

    if let Some(modified) = dir_modified(dir) {
        cache.insert(key, count, modified);
    }
    count
}

/// Count matching files in a directory's immediate children only.
fn count_files_shallow(dir: &Path, extensions: &[String]) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let p = e.path();
                    !p.is_dir() && has_any_extension(&p, extensions)
                })
                .count()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_tree(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_browse_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a/deep")).unwrap();
        fs::create_dir_all(dir.join("b")).unwrap();
        fs::write(dir.join("top.rpgsave"), "x").unwrap();
        fs::write(dir.join("notes.txt"), "x").unwrap();
        fs::write(dir.join("a/one.rpgsave"), "x").unwrap();
        fs::write(dir.join("a/two.RMMZSAVE"), "x").unwrap();
        fs::write(dir.join("a/deep/three.rpgsave"), "x").unwrap();
        dir
    }

    fn exts() -> Vec<String> {
        vec!["rpgsave".into(), "rmmzsave".into()]
    }

    #[test]
    fn browse_lists_folders_first_and_matching_files() {
        let dir = temp_tree("list");
        let entries = browse_dir(&dir, &exts()).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "top.rpgsave"]);
        // Shallow count: both extensions, case-insensitive, not recursive.
        assert_eq!(entries[0].file_count, 2);
        assert_eq!(entries[1].file_count, 0);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn browse_missing_dir_is_an_error() {
        let missing = std::env::temp_dir().join("prismatic_browse_missing_dir");
        assert!(browse_dir(&missing, &exts()).is_err());
    }

    #[test]
    fn deep_scan_counts_recursively_and_caches() {
        let dir = temp_tree("scan");
        let cache = ScanCache::new();
        let mut reports = Vec::new();
        deep_scan(&dir, &exts(), &cache, |p| reports.push(p)).unwrap();
        reports.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].file_count, 3);
        assert_eq!(reports[1].file_count, 0);
        assert!(reports.iter().all(|r| r.folders_total == 2));
        assert!(!cache.is_empty());

        // A second scan gives the same answer from the cache.
        let mut again = Vec::new();
        deep_scan(&dir, &exts(), &cache, |p| again.push(p.file_count)).unwrap();
        again.sort();
        assert_eq!(again, [0, 3]);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn deep_scan_progress_over_a_channel() {
        let dir = temp_tree("channel");
        let cache = ScanCache::new();
        let (tx, rx) = std::sync::mpsc::channel();
        deep_scan(&dir, &exts(), &cache, |p| tx.send(p).unwrap()).unwrap();
        drop(tx);
        assert_eq!(rx.iter().count(), 2);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cache_is_cleared_past_the_cap() {
        let cache = ScanCache::new();
        let now = SystemTime::now();
        for i in 0..=MAX_CACHE_ENTRIES {
            cache.insert((PathBuf::from(format!("d{i}")), String::new()), 1, now);
        }
        assert!(cache.is_empty());
    }

    #[test]
    fn resolve_browse_dir_prefers_explicit_dir() {
        assert_eq!(
            resolve_browse_dir(Some("x"), Some("y")).unwrap(),
            PathBuf::from("x")
        );
        assert!(resolve_browse_dir(None, None).is_err());
    }
}
