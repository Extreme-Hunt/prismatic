use prismatic_core::backup::{BackupEntry, BackupManager};
use prismatic_core::engines::types::*;
use prismatic_core::engines::EngineRegistry;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;
use tauri::State;

/// Cache for deep scan results: (dir_path, extension) -> (file_count, dir_modified_time)
pub type ScanCache = HashMap<(String, String), (usize, SystemTime)>;

/// Maximum number of entries kept in the scan cache before it is cleared.
const MAX_CACHE_ENTRIES: usize = 500;

pub struct AppState {
    pub registry: EngineRegistry,
    pub current_engine: Mutex<Option<String>>,
    pub current_game_dir: Mutex<Option<String>>,
    pub last_loaded_save: Mutex<Option<(String, serde_json::Value)>>,
    pub scan_cache: Mutex<ScanCache>,
}

impl AppState {
    fn engine_and_dir(&self) -> Result<(std::sync::Arc<dyn prismatic_core::engines::EnginePlugin>, String), String> {
        let engine_id = self
            .current_engine
            .lock()
            .map_err(|e| format!("Lock poisoned: {e}"))?
            .clone()
            .ok_or("No engine selected")?;
        let game_dir = self
            .current_game_dir
            .lock()
            .map_err(|e| format!("Lock poisoned: {e}"))?
            .clone()
            .ok_or("No game directory selected")?;
        let engine = self
            .registry
            .get_engine(&engine_id)
            .ok_or("Engine not found")?;
        Ok((engine, game_dir))
    }
}

#[tauri::command]
pub fn list_engines(state: State<AppState>) -> Vec<EngineInfo> {
    state.registry.list_engines()
}

#[tauri::command]
pub fn detect_engine(state: State<AppState>, game_dir: String) -> Option<EngineInfo> {
    let path = Path::new(&game_dir);
    state.registry.detect_engine(path).map(|e| e.info())
}

#[tauri::command]
pub fn set_game(state: State<AppState>, engine_id: String, game_dir: String) -> Result<(), String> {
    *state.current_engine.lock().map_err(|e| format!("Lock poisoned: {e}"))? = Some(engine_id);
    *state.current_game_dir.lock().map_err(|e| format!("Lock poisoned: {e}"))? = Some(game_dir);
    Ok(())
}

#[tauri::command]
pub fn list_saves(state: State<AppState>) -> Result<Vec<SaveFile>, String> {
    let (engine, game_dir) = state.engine_and_dir()?;
    engine.list_saves(Path::new(&game_dir))
}

// Heavy commands are async so they run on a background thread,
// keeping the window responsive and allowing skeleton loaders to show.

#[tauri::command]
pub async fn load_save(state: State<'_, AppState>, save_path: String) -> Result<SaveData, String> {
    let (engine, game_dir) = state.engine_and_dir()?;
    let save_path_clone = save_path.clone();
    let data = engine.parse_save(Path::new(&save_path_clone), Path::new(&game_dir))?;

    *state.last_loaded_save.lock().map_err(|e| format!("Lock poisoned: {e}"))? = Some((save_path, data.raw.clone()));

    Ok(data)
}

#[tauri::command]
pub async fn compare_save(
    compare_path: String,
    state: State<'_, AppState>,
) -> Result<SaveData, String> {
    let (engine, game_dir) = state.engine_and_dir()?;
    engine
        .parse_save(Path::new(&compare_path), Path::new(&game_dir))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_file(
    state: State<'_, AppState>,
    save_path: String,
    data: SaveData,
) -> Result<String, String> {
    let (engine, _) = state.engine_and_dir()?;

    let path = Path::new(&save_path);
    let backup = BackupManager::create_backup(path)?;
    engine.write_save(path, &data)?;

    Ok(format!("Saved. Backup at: {}", backup.display()))
}

#[tauri::command]
pub async fn get_names(state: State<'_, AppState>) -> Result<NameMap, String> {
    let (engine, game_dir) = state.engine_and_dir()?;
    engine.resolve_names(Path::new(&game_dir))
}

#[tauri::command]
pub fn get_diff(state: State<AppState>, save_path: String) -> Result<Vec<DiffEntry>, String> {
    let (engine, game_dir) = state.engine_and_dir()?;

    let last = state.last_loaded_save.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
    let (_, old_raw) = last.as_ref().ok_or("No previous save loaded for diff")?;

    let new_data = engine.parse_save(Path::new(&save_path), Path::new(&game_dir))?;
    let diff = compute_diff(old_raw, &new_data.raw, "");
    Ok(diff)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiffEntry {
    pub path: String,
    pub old_value: Option<serde_json::Value>,
    pub new_value: Option<serde_json::Value>,
}

fn compute_diff(old: &serde_json::Value, new: &serde_json::Value, path: &str) -> Vec<DiffEntry> {
    fn child_path(parent: &str, key: &str) -> String {
        if parent.is_empty() {
            key.to_string()
        } else {
            format!("{parent}.{key}")
        }
    }

    let mut diffs = Vec::new();

    match (old, new) {
        (serde_json::Value::Object(o), serde_json::Value::Object(n)) => {
            for (key, old_val) in o {
                let cp = child_path(path, key);
                if let Some(new_val) = n.get(key) {
                    diffs.extend(compute_diff(old_val, new_val, &cp));
                } else {
                    diffs.push(DiffEntry {
                        path: cp,
                        old_value: Some(old_val.clone()),
                        new_value: None,
                    });
                }
            }
            for (key, new_val) in n {
                if !o.contains_key(key) {
                    diffs.push(DiffEntry {
                        path: child_path(path, key),
                        old_value: None,
                        new_value: Some(new_val.clone()),
                    });
                }
            }
        }
        (serde_json::Value::Array(o), serde_json::Value::Array(n)) => {
            let max_len = o.len().max(n.len());
            for i in 0..max_len {
                let child_path = format!("{path}[{i}]");
                match (o.get(i), n.get(i)) {
                    (Some(ov), Some(nv)) => diffs.extend(compute_diff(ov, nv, &child_path)),
                    (Some(ov), None) => diffs.push(DiffEntry {
                        path: child_path,
                        old_value: Some(ov.clone()),
                        new_value: None,
                    }),
                    (None, Some(nv)) => diffs.push(DiffEntry {
                        path: child_path,
                        old_value: None,
                        new_value: Some(nv.clone()),
                    }),
                    (None, None) => {}
                }
            }
        }
        _ => {
            if old != new {
                diffs.push(DiffEntry {
                    path: path.to_string(),
                    old_value: Some(old.clone()),
                    new_value: Some(new.clone()),
                });
            }
        }
    }

    diffs
}

#[tauri::command]
pub fn list_backups(save_path: String) -> Result<Vec<BackupEntry>, String> {
    BackupManager::list_backups(Path::new(&save_path))
}

#[tauri::command]
pub fn restore_backup(backup_path: String, save_path: String) -> Result<(), String> {
    BackupManager::restore_backup(Path::new(&backup_path), Path::new(&save_path))
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SaveDirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub file_count: usize,
}

#[tauri::command]
pub async fn browse_save_dir(
    dir: Option<String>,
    default_dir: Option<String>,
    extension: String,
) -> Result<(String, Vec<SaveDirEntry>), String> {
    let base = match dir {
        Some(d) => std::path::PathBuf::from(d),
        None => match default_dir {
            Some(dd) => std::path::PathBuf::from(prismatic_core::platform::expand_env(&dd)),
            None => return Err("No directory specified and no default directory provided".to_string()),
        },
    };

    if !base.is_dir() {
        return Err(format!("Directory not found: {}", base.display()));
    }

    let mut entries = Vec::new();
    let read = std::fs::read_dir(&base)
        .map_err(|e| format!("Failed to read {}: {e}", base.display()))?;

    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = path.is_dir();

        if is_dir {
            // Only count matching files in immediate children (not recursive)
            // to avoid freezing on large directory trees like %LOCALAPPDATA%
            let file_count = count_files_shallow(&path, &extension);
            entries.push(SaveDirEntry {
                name,
                path: path.to_string_lossy().to_string(),
                is_dir,
                file_count,
            });
        } else if path.extension().map(|e| e == extension.as_str()).unwrap_or(false) {
            entries.push(SaveDirEntry {
                name,
                path: path.to_string_lossy().to_string(),
                is_dir: false,
                file_count: 0,
            });
        }
    }

    entries.sort_by(|a, b| {
        // Directories first, then by name
        b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name))
    });

    Ok((base.to_string_lossy().to_string(), entries))
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScanProgressEvent {
    pub path: String,
    pub file_count: usize,
    pub folders_done: usize,
    pub folders_total: usize,
}

fn count_files_recursive_cached(
    dir: &Path,
    extension: &str,
    cache: &Mutex<ScanCache>,
) -> usize {
    let dir_str = dir.to_string_lossy().to_string();
    let ext_str = extension.to_string();

    // Check cache: if dir modified time matches, use cached count
    if let Ok(meta) = std::fs::metadata(dir) {
        if let Ok(modified) = meta.modified() {
            if let Ok(cache_guard) = cache.lock() {
                if let Some(&(count, cached_time)) = cache_guard.get(&(dir_str.clone(), ext_str.clone())) {
                    if cached_time == modified {
                        return count;
                    }
                }
            }
        }
    }

    // Not cached or stale — count recursively
    let mut count = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                count += count_files_recursive_cached(&path, extension, cache);
            } else if path.extension().map(|e| e == extension).unwrap_or(false) {
                count += 1;
            }
        }
    }

    // Store in cache; evict everything if the cache grows too large
    if let Ok(meta) = std::fs::metadata(dir) {
        if let Ok(modified) = meta.modified() {
            if let Ok(mut cache_guard) = cache.lock() {
                cache_guard.insert((dir_str, ext_str), (count, modified));
                if cache_guard.len() > MAX_CACHE_ENTRIES {
                    cache_guard.clear();
                }
            }
        }
    }

    count
}

#[tauri::command]
pub async fn deep_scan_dir(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    dir: String,
    extension: String,
) -> Result<(), String> {
    use tauri::Emitter;

    let base = std::path::PathBuf::from(&dir);
    if !base.is_dir() {
        return Err(format!("Directory not found: {}", base.display()));
    }

    // Collect subdirectories first
    let subdirs: Vec<std::path::PathBuf> = std::fs::read_dir(&base)
        .map_err(|e| format!("Failed to read {}: {e}", base.display()))?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.path())
        .collect();

    let total = subdirs.len();

    // Scan each subdirectory and emit progress, sharing state.scan_cache directly
    let cache = &state.scan_cache;
    for (i, subdir) in subdirs.iter().enumerate() {
        let count = count_files_recursive_cached(subdir, &extension, cache);

        let _ = app.emit("scan-progress", ScanProgressEvent {
            path: subdir.to_string_lossy().to_string(),
            file_count: count,
            folders_done: i + 1,
            folders_total: total,
        });
    }

    let _ = app.emit("scan-complete", ());

    Ok(())
}

/// Count matching files in a directory's immediate children only (no recursion).
fn count_files_shallow(dir: &Path, extension: &str) -> usize {
    let mut count = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() && path.extension().map(|e| e == extension).unwrap_or(false) {
                count += 1;
            }
        }
    }
    count
}

#[tauri::command]
pub fn apply_debug_patch(state: State<AppState>) -> Result<PatchInfo, String> {
    let (engine, game_dir) = state.engine_and_dir()?;
    engine.apply_debug_patch(Path::new(&game_dir))
}

#[tauri::command]
pub fn revert_debug_patch(state: State<AppState>, patch: PatchInfo) -> Result<(), String> {
    let (engine, game_dir) = state.engine_and_dir()?;
    engine.revert_debug_patch(Path::new(&game_dir), &patch)
}

// ── SQLite table query/update commands ──────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TableRow {
    pub values: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TableQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<TableRow>,
    pub total_rows: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CellChange {
    pub table: String,
    pub rowid: i64,
    pub column: String,
    pub value: serde_json::Value,
}

fn sqlite_value_to_json(row: &rusqlite::Row, idx: usize) -> serde_json::Value {
    if let Ok(v) = row.get::<_, i64>(idx) {
        serde_json::Value::Number(v.into())
    } else if let Ok(v) = row.get::<_, f64>(idx) {
        serde_json::json!(v)
    } else if let Ok(v) = row.get::<_, String>(idx) {
        serde_json::Value::String(v)
    } else if let Ok(v) = row.get::<_, Vec<u8>>(idx) {
        serde_json::Value::String(format!("[blob: {} bytes]", v.len()))
    } else {
        serde_json::Value::Null
    }
}

#[tauri::command]
pub async fn query_table(
    state: State<'_, AppState>,
    table_name: String,
    offset: usize,
    limit: usize,
) -> Result<TableQueryResult, String> {
    let save_path = {
        let guard = state.last_loaded_save.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        let (path, _) = guard.as_ref().ok_or("No save file loaded")?;
        path.clone()
    };

    let conn = rusqlite::Connection::open(&save_path)
        .map_err(|e| format!("Failed to open SQLite database: {e}"))?;

    // Get column names via PRAGMA
    let mut col_stmt = conn
        .prepare(&format!("PRAGMA table_info(\"{}\")", table_name))
        .map_err(|e| format!("Failed to query table info: {e}"))?;
    let columns: Vec<String> = col_stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("Failed to read column info: {e}"))?
        .filter_map(|r| r.ok())
        .collect();

    if columns.is_empty() {
        return Err(format!("Table '{}' not found or has no columns", table_name));
    }

    // Count total rows
    let total_rows: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM \"{}\"", table_name),
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("Failed to count rows: {e}"))?;

    // Query with LIMIT/OFFSET
    let sql = format!(
        "SELECT rowid, * FROM \"{}\" LIMIT {} OFFSET {}",
        table_name, limit, offset
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare query: {e}"))?;

    let col_count = columns.len();
    let rows: Vec<TableRow> = stmt
        .query_map([], |row| {
            let mut values = Vec::with_capacity(col_count + 1);
            // First column is rowid
            values.push(sqlite_value_to_json(row, 0));
            for i in 1..=col_count {
                values.push(sqlite_value_to_json(row, i));
            }
            Ok(TableRow { values })
        })
        .map_err(|e| format!("Failed to query rows: {e}"))?
        .filter_map(|r| r.ok())
        .collect();

    // Prepend "rowid" to columns
    let mut all_columns = vec!["rowid".to_string()];
    all_columns.extend(columns);

    Ok(TableQueryResult {
        columns: all_columns,
        rows,
        total_rows,
    })
}

#[tauri::command]
pub async fn update_rows(
    state: State<'_, AppState>,
    changes: Vec<CellChange>,
) -> Result<usize, String> {
    let save_path = {
        let guard = state.last_loaded_save.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        let (path, _) = guard.as_ref().ok_or("No save file loaded")?;
        path.clone()
    };

    // Create backup before modifying
    BackupManager::create_backup(Path::new(&save_path))?;

    let mut conn = rusqlite::Connection::open(&save_path)
        .map_err(|e| format!("Failed to open SQLite database: {e}"))?;

    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("Failed to start transaction: {e}"))?;

    let mut affected = 0usize;

    for change in &changes {
        let sql = format!(
            "UPDATE \"{}\" SET \"{}\" = ?1 WHERE rowid = ?2",
            change.table, change.column
        );
        let rows = match &change.value {
            serde_json::Value::Null => tx
                .execute(&sql, rusqlite::params![rusqlite::types::Null, change.rowid]),
            serde_json::Value::Bool(b) => tx
                .execute(&sql, rusqlite::params![*b as i64, change.rowid]),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    tx.execute(&sql, rusqlite::params![i, change.rowid])
                } else if let Some(f) = n.as_f64() {
                    tx.execute(&sql, rusqlite::params![f, change.rowid])
                } else {
                    tx.execute(&sql, rusqlite::params![n.to_string(), change.rowid])
                }
            }
            serde_json::Value::String(s) => tx
                .execute(&sql, rusqlite::params![s, change.rowid]),
            other => tx
                .execute(&sql, rusqlite::params![other.to_string(), change.rowid]),
        }
        .map_err(|e| format!("Failed to update {}.{}: {e}", change.table, change.column))?;
        affected += rows;
    }

    tx.commit()
        .map_err(|e| format!("Failed to commit transaction: {e}"))?;

    Ok(affected)
}

#[tauri::command]
pub async fn insert_row(
    state: State<'_, AppState>,
    table_name: String,
) -> Result<i64, String> {
    let save_path = {
        let guard = state.last_loaded_save.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        let (path, _) = guard.as_ref().ok_or("No save file loaded")?;
        path.clone()
    };

    let conn = rusqlite::Connection::open(&save_path)
        .map_err(|e| format!("Failed to open SQLite database: {e}"))?;

    conn.execute(
        &format!("INSERT INTO \"{}\" DEFAULT VALUES", table_name),
        [],
    )
    .map_err(|e| format!("Failed to insert row: {e}"))?;

    Ok(conn.last_insert_rowid())
}

#[tauri::command]
pub async fn delete_rows(
    state: State<'_, AppState>,
    table_name: String,
    rowids: Vec<i64>,
) -> Result<usize, String> {
    let save_path = {
        let guard = state.last_loaded_save.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        let (path, _) = guard.as_ref().ok_or("No save file loaded")?;
        path.clone()
    };

    BackupManager::create_backup(Path::new(&save_path))?;

    let mut conn = rusqlite::Connection::open(&save_path)
        .map_err(|e| format!("Failed to open SQLite database: {e}"))?;

    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("Failed to start transaction: {e}"))?;

    let mut deleted = 0usize;
    for rowid in &rowids {
        let count = tx
            .execute(
                &format!("DELETE FROM \"{}\" WHERE rowid = ?1", table_name),
                rusqlite::params![rowid],
            )
            .map_err(|e| format!("Failed to delete row {rowid}: {e}"))?;
        deleted += count;
    }

    tx.commit()
        .map_err(|e| format!("Failed to commit transaction: {e}"))?;

    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // 1. Identical values — no diffs produced
    #[test]
    fn identical_values_produce_no_diffs() {
        let v = json!({"x": 1, "y": "hello"});
        let diffs = compute_diff(&v, &v, "");
        assert!(diffs.is_empty(), "expected no diffs, got: {diffs:?}");
    }

    // 2. Simple scalar change — string "a" → "b" produces one DiffEntry
    #[test]
    fn simple_scalar_change() {
        let old = json!("a");
        let new = json!("b");
        let diffs = compute_diff(&old, &new, "field");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "field");
        assert_eq!(diffs[0].old_value, Some(json!("a")));
        assert_eq!(diffs[0].new_value, Some(json!("b")));
    }

    // 3. Object key added — new key in second object
    #[test]
    fn object_key_added() {
        let old = json!({"a": 1});
        let new = json!({"a": 1, "b": 2});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "b");
        assert_eq!(diffs[0].old_value, None);
        assert_eq!(diffs[0].new_value, Some(json!(2)));
    }

    // 4. Object key removed — key missing in second object
    #[test]
    fn object_key_removed() {
        let old = json!({"a": 1, "b": 2});
        let new = json!({"a": 1});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "b");
        assert_eq!(diffs[0].old_value, Some(json!(2)));
        assert_eq!(diffs[0].new_value, None);
    }

    // 5. Object key changed — same key, different value
    #[test]
    fn object_key_changed() {
        let old = json!({"score": 10});
        let new = json!({"score": 99});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "score");
        assert_eq!(diffs[0].old_value, Some(json!(10)));
        assert_eq!(diffs[0].new_value, Some(json!(99)));
    }

    // 6. Nested object change — path should be "parent.child"
    #[test]
    fn nested_object_change() {
        let old = json!({"parent": {"child": "before"}});
        let new = json!({"parent": {"child": "after"}});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "parent.child");
        assert_eq!(diffs[0].old_value, Some(json!("before")));
        assert_eq!(diffs[0].new_value, Some(json!("after")));
    }

    // 7. Array element changed — path should be "arr[0]"
    #[test]
    fn array_element_changed() {
        let old = json!({"arr": [1, 2, 3]});
        let new = json!({"arr": [9, 2, 3]});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "arr[0]");
        assert_eq!(diffs[0].old_value, Some(json!(1)));
        assert_eq!(diffs[0].new_value, Some(json!(9)));
    }

    // 8. Array length increased — new elements show as additions
    #[test]
    fn array_length_increased() {
        let old = json!([1, 2]);
        let new = json!([1, 2, 3]);
        let diffs = compute_diff(&old, &new, "arr");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "arr[2]");
        assert_eq!(diffs[0].old_value, None);
        assert_eq!(diffs[0].new_value, Some(json!(3)));
    }

    // 9. Array length decreased — removed elements show as removals
    #[test]
    fn array_length_decreased() {
        let old = json!([1, 2, 3]);
        let new = json!([1, 2]);
        let diffs = compute_diff(&old, &new, "arr");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "arr[2]");
        assert_eq!(diffs[0].old_value, Some(json!(3)));
        assert_eq!(diffs[0].new_value, None);
    }

    // 10. Mixed types — object vs array should show as single change
    #[test]
    fn mixed_types_object_vs_array() {
        let old = json!({"data": {"key": 1}});
        let new = json!({"data": [1, 2, 3]});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "data");
        assert_eq!(diffs[0].old_value, Some(json!({"key": 1})));
        assert_eq!(diffs[0].new_value, Some(json!([1, 2, 3])));
    }

    // 11. Empty path — top-level keys have no prefix (keys directly, no dot prefix)
    #[test]
    fn empty_path_top_level_keys() {
        let old = json!({"hp": 100});
        let new = json!({"hp": 50});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        // Path should be just "hp", not ".hp"
        assert_eq!(diffs[0].path, "hp");
    }

    // 12. Deeply nested — path like "a.b.c[0].d"
    #[test]
    fn deeply_nested_path() {
        let old = json!({"a": {"b": {"c": [{"d": "old"}]}}});
        let new = json!({"a": {"b": {"c": [{"d": "new"}]}}});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "a.b.c[0].d");
        assert_eq!(diffs[0].old_value, Some(json!("old")));
        assert_eq!(diffs[0].new_value, Some(json!("new")));
    }

    // Bonus: identical scalars produce no diffs (guard against false positives)
    #[test]
    fn identical_scalars_no_diff() {
        let v = json!(42);
        let diffs = compute_diff(&v, &v, "num");
        assert!(diffs.is_empty());
    }

    // Bonus: identical arrays produce no diffs
    #[test]
    fn identical_arrays_no_diff() {
        let v = json!([1, 2, 3]);
        let diffs = compute_diff(&v, &v, "list");
        assert!(diffs.is_empty());
    }
}
