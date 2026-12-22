//! Tauri commands: thin wrappers over prismatic-core.

use prismatic_core::backup::{BackupEntry, BackupManager};
use prismatic_core::browse::{self, SaveDirEntry};
use prismatic_core::diff::DiffEntry;
use prismatic_core::engines::types::*;
use prismatic_core::sqlite_edit::{self, CellChange, TableQueryResult};
use prismatic_core::Session;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tauri::State;

pub struct AppState {
    pub session: Mutex<Session>,
}

type CmdResult<T> = Result<T, String>;

fn session<'a>(state: &'a State<'_, AppState>) -> CmdResult<MutexGuard<'a, Session>> {
    state
        .session
        .lock()
        .map_err(|e| format!("Lock poisoned: {e}"))
}

fn err(e: prismatic_core::CoreError) -> String {
    e.to_string()
}

#[tauri::command]
pub fn list_engines(state: State<AppState>) -> CmdResult<Vec<EngineInfo>> {
    Ok(session(&state)?.registry().list_engines())
}

#[tauri::command]
pub fn detect_engine(state: State<AppState>, game_dir: String) -> CmdResult<Option<EngineInfo>> {
    Ok(session(&state)?
        .registry()
        .detect_engine(Path::new(&game_dir))
        .map(|e| e.info()))
}

#[tauri::command]
pub fn set_game(state: State<AppState>, engine_id: String, game_dir: String) -> CmdResult<()> {
    session(&state)?.set_game(&engine_id, game_dir).map_err(err)
}

#[tauri::command]
pub fn list_saves(state: State<AppState>) -> CmdResult<Vec<SaveFile>> {
    session(&state)?.list_saves().map_err(err)
}

#[tauri::command]
pub async fn load_save(state: State<'_, AppState>, save_path: String) -> CmdResult<SaveData> {
    session(&state)?
        .load_save(Path::new(&save_path))
        .map_err(err)
}

#[tauri::command]
pub async fn compare_save(compare_path: String, state: State<'_, AppState>) -> CmdResult<SaveData> {
    session(&state)?
        .parse_save(Path::new(&compare_path))
        .map_err(err)
}

#[tauri::command]
pub async fn save_file(
    state: State<'_, AppState>,
    save_path: String,
    data: SaveData,
) -> CmdResult<String> {
    let backup = session(&state)?
        .write_save(Path::new(&save_path), &data)
        .map_err(err)?;
    Ok(format!("Saved. Backup at: {}", backup.display()))
}

#[tauri::command]
pub async fn get_names(state: State<'_, AppState>) -> CmdResult<NameMap> {
    session(&state)?.names().map_err(err)
}

#[tauri::command]
pub fn get_diff(state: State<AppState>, save_path: String) -> CmdResult<Vec<DiffEntry>> {
    session(&state)?
        .diff_with_loaded(Path::new(&save_path))
        .map_err(err)
}

#[tauri::command]
pub fn list_backups(save_path: String) -> CmdResult<Vec<BackupEntry>> {
    BackupManager::list_backups(Path::new(&save_path)).map_err(err)
}

#[tauri::command]
pub fn restore_backup(backup_path: String, save_path: String) -> CmdResult<()> {
    BackupManager::restore_backup(Path::new(&backup_path), Path::new(&save_path)).map_err(err)
}

#[tauri::command]
pub async fn browse_save_dir(
    dir: Option<String>,
    default_dir: Option<String>,
    extension: String,
) -> CmdResult<(String, Vec<SaveDirEntry>)> {
    let base = browse::resolve_browse_dir(dir.as_deref(), default_dir.as_deref()).map_err(err)?;
    let entries = browse::browse_dir(&base, &[extension]).map_err(err)?;
    Ok((base.to_string_lossy().to_string(), entries))
}

#[tauri::command]
pub async fn deep_scan_dir(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    dir: String,
    extension: String,
) -> CmdResult<()> {
    use tauri::Emitter;

    let cache = session(&state)?.scan_cache();
    browse::deep_scan(&PathBuf::from(dir), &[extension], &cache, |progress| {
        let _ = app.emit("scan-progress", progress);
    })
    .map_err(err)?;
    let _ = app.emit("scan-complete", ());
    Ok(())
}

#[tauri::command]
pub fn apply_debug_patch(state: State<AppState>) -> CmdResult<PatchInfo> {
    session(&state)?.apply_debug_patch().map_err(err)
}

#[tauri::command]
pub fn revert_debug_patch(state: State<AppState>, patch: PatchInfo) -> CmdResult<()> {
    // The patch state on disk is authoritative; the frontend's copy is ignored.
    let _ = patch;
    session(&state)?.revert_debug_patch().map_err(err)
}

fn loaded_db(state: &State<'_, AppState>) -> CmdResult<PathBuf> {
    Ok(session(state)?.loaded_path().map_err(err)?.to_path_buf())
}

#[tauri::command]
pub async fn query_table(
    state: State<'_, AppState>,
    table_name: String,
    offset: usize,
    limit: usize,
) -> CmdResult<TableQueryResult> {
    sqlite_edit::query_table(&loaded_db(&state)?, &table_name, offset, limit).map_err(err)
}

#[tauri::command]
pub async fn update_rows(state: State<'_, AppState>, changes: Vec<CellChange>) -> CmdResult<usize> {
    sqlite_edit::update_rows(&loaded_db(&state)?, &changes).map_err(err)
}

#[tauri::command]
pub async fn insert_row(state: State<'_, AppState>, table_name: String) -> CmdResult<i64> {
    sqlite_edit::insert_row(&loaded_db(&state)?, &table_name).map_err(err)
}

#[tauri::command]
pub async fn delete_rows(
    state: State<'_, AppState>,
    table_name: String,
    rowids: Vec<i64>,
) -> CmdResult<usize> {
    sqlite_edit::delete_rows(&loaded_db(&state)?, &table_name, &rowids).map_err(err)
}
