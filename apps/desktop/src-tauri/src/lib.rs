mod commands;

use commands::AppState;
use prismatic_core::Session;
use std::sync::Mutex;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(AppState {
            session: Mutex::new(Session::default()),
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_engines,
            commands::detect_engine,
            commands::set_game,
            commands::list_saves,
            commands::load_save,
            commands::save_file,
            commands::compare_save,
            commands::get_names,
            commands::get_diff,
            commands::list_backups,
            commands::restore_backup,
            commands::browse_save_dir,
            commands::deep_scan_dir,
            commands::apply_debug_patch,
            commands::revert_debug_patch,
            commands::query_table,
            commands::update_rows,
            commands::insert_row,
            commands::delete_rows,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
