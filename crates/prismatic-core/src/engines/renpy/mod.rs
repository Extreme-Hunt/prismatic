mod pickle;

use crate::engines::types::*;
use crate::engines::utils::has_extension;
use crate::engines::EnginePlugin;
use crate::error::{format_err, CoreError, Result};
use crate::file;
use chrono::Local;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const DEBUG_PATCH_FILE: &str = "01-debug-patch.rpy";
/// The first line of our patch: a game or a mod may have a file of that name.
const DEBUG_PATCH_MARK: &str = "# Prismatic - Debug Mode Patch";

/// The most an entry of a save may unpack to. A small ZIP can hold more than
/// the memory does.
const MAX_ENTRY: u64 = 256 * 1024 * 1024;

fn read_limited(from: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("it unpacks to too much data".into());
    }
    Ok(bytes)
}

pub struct RenpyPlugin;

impl RenpyPlugin {
    /// Find the game directory containing renpy files
    fn find_game_subdir(game_dir: &Path) -> PathBuf {
        let game_sub = game_dir.join("game");
        if game_sub.exists() {
            game_sub
        } else {
            game_dir.to_path_buf()
        }
    }

    /// Find saves directory — either game/saves/ or %APPDATA%/RenPy/<save_dir>/
    fn find_save_dirs(game_dir: &Path) -> Vec<PathBuf> {
        let mut dirs = Vec::new();

        // Local saves
        let local_saves = Self::find_game_subdir(game_dir).join("saves");
        if local_saves.is_dir() {
            dirs.push(local_saves);
        }

        // AppData saves — try to find config.save_directory from options.rpy
        if let Some(save_dir_name) = Self::find_save_directory_name(game_dir) {
            if let Ok(appdata) = std::env::var("APPDATA") {
                let appdata_saves = PathBuf::from(appdata).join("RenPy").join(&save_dir_name);
                if appdata_saves.is_dir() {
                    dirs.push(appdata_saves);
                }
            }

            // ~/.renpy/<save_dir>/ on Linux, ~/Library/RenPy/<save_dir>/ on macOS
            if let Some(saves) = crate::platform::renpy_saves_dir() {
                let renpy_saves = saves.join(&save_dir_name);
                if renpy_saves.is_dir() {
                    dirs.push(renpy_saves);
                }
            }
        }

        // Also check AppData/RenPy/ for any directory matching the game name
        if dirs.is_empty() {
            if let Ok(appdata) = std::env::var("APPDATA") {
                let renpy_dir = PathBuf::from(appdata).join("RenPy");
                if renpy_dir.is_dir() {
                    // Try to find a matching directory
                    let game_name = game_dir
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase();
                    if let Ok(entries) = fs::read_dir(&renpy_dir) {
                        for entry in entries.flatten() {
                            let name = entry.file_name().to_string_lossy().to_lowercase();
                            if name.contains(&game_name) || game_name.contains(&name) {
                                dirs.push(entry.path());
                            }
                        }
                    }
                }
            }
        }

        // Also check there for any directory matching the game name
        if dirs.is_empty() {
            if let Some(renpy_dir) = crate::platform::renpy_saves_dir() {
                if renpy_dir.is_dir() {
                    let game_name = game_dir
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase();
                    if let Ok(entries) = fs::read_dir(&renpy_dir) {
                        for entry in entries.flatten() {
                            let name = entry.file_name().to_string_lossy().to_lowercase();
                            if name.contains(&game_name) || game_name.contains(&name) {
                                dirs.push(entry.path());
                            }
                        }
                    }
                }
            }
        }

        dirs
    }

    /// Parse options.rpy to find config.save_directory
    fn find_save_directory_name(game_dir: &Path) -> Option<String> {
        let game_sub = Self::find_game_subdir(game_dir);

        // Try options.rpy
        for filename in &["options.rpy", "options.rpyc"] {
            let path = game_sub.join(filename);
            if path.exists() && filename.ends_with(".rpy") {
                if let Ok(content) = fs::read_to_string(&path) {
                    for line in content.lines() {
                        let trimmed = line.trim();
                        if trimmed.starts_with("define config.save_directory") {
                            // Extract the string value
                            if let Some(start) = trimmed.find('"') {
                                if let Some(end) = trimmed[start + 1..].find('"') {
                                    return Some(trimmed[start + 1..start + 1 + end].to_string());
                                }
                            }
                        }
                    }
                }
            }
        }

        None
    }

    /// Unpack an entry of the save, if it has it.
    fn read_entry(archive: &mut zip::ZipArchive<fs::File>, name: &str) -> Result<Option<Vec<u8>>> {
        let entry = match archive.by_name(name) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(format_err!("Failed to read {name} entry: {e}")),
        };
        read_limited(entry, MAX_ENTRY)
            .map(Some)
            .map_err(|e| format_err!("Failed to read {name} entry: {e}"))
    }

    /// The variables, and all of the save for the raw view.
    fn read_log(log: Option<&[u8]>) -> Result<(Vec<pickle::Named>, serde_json::Value)> {
        let Some(log) = log else {
            return Ok((Vec::new(), serde_json::Value::Null));
        };
        // The log is pickle data, which our own VM reads: it knows Ren'Py's types
        pickle::read(log)
            .and_then(|pickle| Ok((pickle.named(), pickle.to_json()?)))
            .map_err(|e| format_err!("Couldn't understand the save's data: {e}"))
    }

    fn open_zip(save_path: &Path) -> Result<zip::ZipArchive<fs::File>> {
        let file =
            fs::File::open(save_path).map_err(|e| format!("Failed to open save file: {e}"))?;
        zip::ZipArchive::new(file).map_err(|e| format_err!("Failed to open ZIP archive: {e}"))
    }

    fn variables_of(named: Vec<pickle::Named>) -> Vec<Variable> {
        let variables = (0..).zip(named).map(|(id, named)| Variable {
            id,
            name: Some(named.name),
            value: named.value,
            group: named.group,
        });
        variables.collect()
    }

    /// The save with another log.
    fn with_log(archive: &mut zip::ZipArchive<fs::File>, log: &[u8]) -> Result<Vec<u8>> {
        let failed = |e: zip::result::ZipError| format_err!("Failed to write the save: {e}");
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for i in 0..archive.len() {
            let entry = archive.by_index_raw(i).map_err(failed)?;
            match &*entry.name().map_err(failed)? {
                "log" => {
                    let mut options = zip::write::SimpleFileOptions::default()
                        .compression_method(entry.compression());
                    if let Some(time) = entry.last_modified() {
                        options = options.last_modified_time(time);
                    }
                    out.start_file("log", options).map_err(failed)?;
                    out.write_all(log).map_err(|e| failed(e.into()))?;
                }
                // Made with a key of the player's for the old log. With a
                // wrong one Ren'Py never opens the save; without one it asks.
                "signatures" => {}
                _ => out.raw_copy_file(entry).map_err(failed)?,
            }
        }
        Ok(out.finish().map_err(failed)?.into_inner())
    }
}

impl EnginePlugin for RenpyPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "renpy".into(),
            name: "Ren'Py".into(),
            icon: "renpy".into(),
            supports_debug: true,
            folder_kind: FolderKind::GameRoot,
            save_extensions: vec!["save".into()],
            description: "Ren'Py visual novel engine saves".into(),
            save_dir_hint: Some(if cfg!(target_os = "windows") {
                "Select the game folder (the one containing the game and renpy folders).\n\
                 Saves are read from game/saves and %APPDATA%\\RenPy\\<save directory>."
                    .to_string()
            } else if cfg!(target_os = "macos") {
                "Select the game folder (the one containing the game and renpy folders).\n\
                 Saves are read from game/saves and ~/Library/RenPy/<save directory>."
                    .to_string()
            } else {
                "Select the game folder (the one containing the game and renpy folders).\n\
                 Saves are read from game/saves and ~/.renpy/<save directory>."
                    .to_string()
            }),
            pick_mode: "folder".into(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        // Check for renpy/ directory or .rpa files
        game_dir.join("renpy").is_dir()
            || game_dir.join("lib").join("python2.7").is_dir()
            || game_dir.join("lib").join("py3-linux-x86_64").is_dir()
            || Self::find_game_subdir(game_dir)
                .read_dir()
                .ok()
                .map(|entries| entries.flatten().any(|e| has_extension(&e.path(), "rpa")))
                .unwrap_or(false)
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let save_dirs = Self::find_save_dirs(game_dir);
        let mut saves = Vec::new();

        for save_dir in save_dirs {
            let entries = fs::read_dir(&save_dir)
                .map_err(|e| format!("Failed to read save directory: {e}"))?;

            for entry in entries.flatten() {
                let path = entry.path();
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();

                if name.ends_with(".save") {
                    let meta = entry
                        .metadata()
                        .map_err(|e| format!("Metadata error: {e}"))?;
                    let modified = meta
                        .modified()
                        .ok()
                        .map(crate::engines::utils::format_modified_time)
                        .unwrap_or_default();

                    saves.push(SaveFile {
                        path: path.to_string_lossy().to_string(),
                        name: name.replace(".save", ""),
                        modified,
                        size: meta.len(),
                    });
                }
            }
        }

        saves.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(saves)
    }

    fn parse_save(&self, save_path: &Path, _game_dir: &Path) -> Result<SaveData> {
        let mut archive = Self::open_zip(save_path)?;
        let metadata = Self::read_entry(&mut archive, "json")?
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
        let log = Self::read_entry(&mut archive, "log")?;
        let (named, shown) = Self::read_log(log.as_deref())?;

        let raw = serde_json::json!({ "_metadata": metadata, "_save_data": shown });
        let variables = Some(Self::variables_of(named)).filter(|v| !v.is_empty());

        Ok(SaveData {
            raw,
            party: None,
            inventory: None,
            currency: None,
            variables,
            switches: None,
            custom_sections: Vec::new(),
        })
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        let mut archive = Self::open_zip(save_path)?;
        let Some(log) = Self::read_entry(&mut archive, "log")? else {
            return Err("the save holds no game data".into());
        };
        let pickle = pickle::read(&log)?;
        let named = pickle.named();
        let mut expected = named.clone();
        let mut edits = Vec::new();
        for variable in data.variables.iter().flatten() {
            let old = named
                .get(variable.id as usize)
                .filter(|old| Some(&old.name) == variable.name.as_ref())
                .ok_or("the save changed since it was opened. Reload it first")?;
            if old.value != variable.value {
                expected[variable.id as usize].value = variable.value.clone();
                edits.push((old, &variable.value));
            }
        }
        if edits.is_empty() {
            return Ok(());
        }

        let log = pickle.edit(&edits)?;
        // Better no save than a damaged one: what is written must read back
        // with the edits and nothing else changed.
        let written = pickle::read(&log)?.named();
        if !pickle::same_values(&expected, &written) {
            return Err("this edit can't be written without damaging the save".into());
        }
        let bytes = Self::with_log(&mut archive, &log)?;
        // Windows doesn't replace a file that is open.
        drop(archive);
        file::replace(save_path, &bytes)
    }

    /// The log to roll back with is made of Ren'Py's own objects, so only the
    /// variables can be edited.
    fn write_scope(&self) -> WriteScope {
        WriteScope::SECTIONS_ONLY
    }

    fn resolve_names(&self, game_dir: &Path) -> Result<NameMap> {
        let mut names = NameMap::default();
        let game_sub = Self::find_game_subdir(game_dir);

        // Scan .rpy files for variable definitions
        if let Ok(entries) = fs::read_dir(&game_sub) {
            for entry in entries.flatten() {
                let path = entry.path();
                if has_extension(&path, "rpy") {
                    if let Ok(content) = fs::read_to_string(&path) {
                        Self::scan_rpy_for_names(&content, &mut names);
                    }
                }
            }
        }

        Ok(names)
    }

    fn apply_debug_patch(&self, game_dir: &Path) -> Result<PatchInfo> {
        let game_sub = Self::find_game_subdir(game_dir);
        let patch_path = game_sub.join(DEBUG_PATCH_FILE);
        if patch_path.exists() && !Self::is_our_patch(&patch_path) {
            return Err(format_err!(
                "the game already has its own {DEBUG_PATCH_FILE}, which Prismatic leaves alone"
            ));
        }

        let content = r#"# Prismatic - Debug Mode Patch
# Enables developer console (Shift+O), reload (Shift+R), and debug menu
init +1:
    python hide:
        config.developer = True
        config.console = True
"#;

        // Half a script would keep the game from starting.
        file::replace(&patch_path, content.as_bytes())?;

        Ok(PatchInfo {
            engine: "renpy".into(),
            game_dir: game_dir.to_string_lossy().to_string(),
            patches: vec![PatchEntry {
                file_path: patch_path.to_string_lossy().to_string(),
                action: PatchAction::Created,
                original_hash: None,
            }],
            applied_at: Local::now().to_rfc3339(),
        })
    }

    fn debug_patch_status(&self, game_dir: &Path) -> Option<PatchInfo> {
        let patch = Self::find_game_subdir(game_dir).join(DEBUG_PATCH_FILE);
        // Ren'Py compiles the script to .rpyc on launch, and the compiled
        // file alone keeps the patch active.
        let compiled = patch.with_extension("rpyc");
        if patch.exists() && !Self::is_our_patch(&patch) {
            return None;
        }
        PatchInfo::from_created_files("renpy", game_dir, &[patch, compiled])
    }

    fn revert_debug_patch(&self, _game_dir: &Path, patch: &PatchInfo) -> Result<()> {
        for entry in &patch.patches {
            if let PatchAction::Created = &entry.action {
                let path = Path::new(&entry.file_path);
                let mut targets = vec![path.to_path_buf()];
                if has_extension(path, "rpy") {
                    targets.push(path.with_extension("rpyc"));
                }
                for target in targets.iter().filter(|t| t.exists()) {
                    fs::remove_file(target)
                        .map_err(|e| CoreError::io("Failed to remove", target, e))?;
                }
            }
        }
        Ok(())
    }
}

impl RenpyPlugin {
    fn is_our_patch(path: &Path) -> bool {
        fs::read_to_string(path).is_ok_and(|text| text.starts_with(DEBUG_PATCH_MARK))
    }

    fn scan_rpy_for_names(content: &str, names: &mut NameMap) {
        let mut var_id = 0u32;
        for line in content.lines() {
            let trimmed = line.trim();

            // define statements: define variable_name = value
            if trimmed.starts_with("define ") || trimmed.starts_with("default ") {
                let rest = if let Some(r) = trimmed.strip_prefix("define ") {
                    r
                } else if let Some(r) = trimmed.strip_prefix("default ") {
                    r
                } else {
                    continue;
                };

                if let Some(eq_pos) = rest.find('=') {
                    let var_name = rest[..eq_pos].trim().to_string();
                    if !var_name.is_empty() && !var_name.contains('(') {
                        names.variables.insert(var_id, var_name);
                        var_id += 1;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debug_patch_state_comes_from_disk_and_revert_removes_compiled_file() {
        let game =
            std::env::temp_dir().join(format!("prismatic_renpy_patch_{}", std::process::id()));
        let _ = fs::remove_dir_all(&game);
        fs::create_dir_all(game.join("game")).unwrap();
        fs::create_dir_all(game.join("renpy")).unwrap();

        let plugin = RenpyPlugin;
        assert!(plugin.debug_patch_status(&game).is_none());
        let applied = plugin.apply_debug_patch(&game).unwrap();
        assert!(RenpyPlugin.debug_patch_status(&game).is_some());

        // Simulate the game having been launched: Ren'Py compiled the patch.
        let compiled = game.join("game").join("01-debug-patch.rpyc");
        fs::write(&compiled, b"compiled").unwrap();
        // Reverting with the PatchInfo returned by apply (which only lists
        // the .rpy) must remove the compiled file too.
        plugin.revert_debug_patch(&game, &applied).unwrap();
        assert!(!compiled.exists());
        assert!(plugin.debug_patch_status(&game).is_none());

        // A leftover .rpyc alone still counts as applied.
        fs::write(&compiled, b"compiled").unwrap();
        let status = plugin
            .debug_patch_status(&game)
            .expect("compiled patch is active");
        plugin.revert_debug_patch(&game, &status).unwrap();
        assert!(!compiled.exists());
        fs::remove_dir_all(&game).ok();
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_renpy_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The game data of saves by Ren'Py 7 and 8, with made-up variables. When
    /// the save is loaded, the game undoes the last two steps, in which
    /// `gold`, `fresh`, `hero` and `bag` changed.
    const LOGS: [&[u8]; 2] = [
        include_bytes!("test_log_2.pickle"),
        include_bytes!("test_log_5.pickle"),
    ];

    fn write_zip(path: &Path, log: &[u8]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let entries: [(&str, &[u8]); 5] = [
            ("screenshot.png", b"picture"),
            ("extra_info", b""),
            ("json", br#"{"_save_name": "Chapter 1"}"#),
            ("log", log),
            ("signatures", b"signature AAAA BBBB"),
        ];
        for (name, bytes) in entries {
            zip.start_file::<_, ()>(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    fn set(data: &mut SaveData, name: &str, value: serde_json::Value) {
        let mut variables = data.variables.iter_mut().flatten();
        let variable = variables.find(|v| v.name.as_deref() == Some(name));
        variable.unwrap_or_else(|| panic!("no {name}")).value = value;
    }

    fn values(data: &SaveData) -> Vec<(String, serde_json::Value)> {
        let variables = data.variables.iter().flatten();
        variables
            .map(|v| (v.name.clone().unwrap(), v.value.clone()))
            .collect()
    }

    #[test]
    fn edits_reach_the_save_and_what_the_game_goes_back_to() {
        let dir = temp_dir("edit");
        let path = dir.join("1-1-LT1.save");
        for log in LOGS {
            write_zip(&path, log);
            let mut data = RenpyPlugin.parse_save(&path, &dir).unwrap();
            assert_eq!(
                RenpyPlugin.write_scope_for(&path, &data),
                WriteScope::SECTIONS_ONLY
            );
            let names: Vec<_> = values(&data).into_iter().map(|(name, _)| name).collect();
            let expected = "gold big health easy name same_name place fresh hero.hp hero.title \
                            bag.rope bag.map ui.volume";
            assert_eq!(names.join(" "), expected);

            set(&mut data, "gold", json!(99_999));
            set(&mut data, "big", json!(-5_000_000_000_i64));
            set(&mut data, "health", json!(1));
            set(&mut data, "easy", json!(false));
            set(&mut data, "name", json!("Zo\u{eb}"));
            set(&mut data, "hero.hp", json!(500));
            set(&mut data, "hero.title", json!("Captain ".repeat(60)));
            set(&mut data, "bag.rope", json!(9));
            RenpyPlugin.write_save(&path, &data).unwrap();

            let mut again = RenpyPlugin.parse_save(&path, &dir).unwrap();
            set(&mut data, "health", json!(1.0));
            assert_eq!(values(&again), values(&data));
            // The steps the game undoes, and the one before them.
            let shown = again.raw["_save_data"][1]["log"].to_string();
            assert!(!shown.contains("100") && !shown.contains("110"), "{shown}");
            assert!(shown.contains("Older"), "{shown}");

            let mut archive = RenpyPlugin::open_zip(&path).unwrap();
            let entries: Vec<_> = (0..archive.len())
                .map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned())
                .collect();
            assert_eq!(entries, ["screenshot.png", "extra_info", "json", "log"]);
            let picture = RenpyPlugin::read_entry(&mut archive, "screenshot.png");
            assert_eq!(picture.unwrap().unwrap(), b"picture");
            drop(archive);

            // Nothing to change: not a byte is written.
            let before = fs::read(&path).unwrap();
            RenpyPlugin.write_save(&path, &again).unwrap();
            assert_eq!(fs::read(&path).unwrap(), before);

            // The game sets it when it loads the save.
            set(&mut again, "fresh", json!(8));
            let refused = RenpyPlugin.write_save(&path, &again).unwrap_err();
            assert!(refused.to_string().contains("save again"), "{refused}");
            set(&mut again, "fresh", json!(7));
            set(&mut again, "gold", json!("much"));
            assert!(RenpyPlugin.write_save(&path, &again).is_err());
            assert_eq!(fs::read(&path).unwrap(), before);
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn damaged_saves_are_errors() {
        for log in LOGS {
            for len in 0..log.len() {
                assert!(pickle::read(&log[..len]).is_err(), "{len}");
            }
            for i in 0..log.len() {
                for bit in 0..8 {
                    let mut bytes = log.to_vec();
                    bytes[i] ^= 1 << bit;
                    let Ok(pickle) = pickle::read(&bytes) else {
                        continue;
                    };
                    let _ = pickle.to_json();
                    let named = pickle.named();
                    if let Some(first) = named.first() {
                        let _ = pickle.edit(&[(first, &json!(1))]);
                    }
                }
            }
        }
    }

    #[test]
    fn unpacking_stops_at_the_limit() {
        assert_eq!(read_limited(&[7u8; 10][..], 10).unwrap().len(), 10);
        assert!(read_limited(std::io::repeat(0), 10).is_err());
    }

    #[test]
    fn a_file_of_the_games_own_is_left_alone() {
        let game = temp_dir("own_patch");
        fs::create_dir_all(game.join("game")).unwrap();
        let own = game.join("game").join(DEBUG_PATCH_FILE);
        fs::write(&own, "label start:\n    pass\n").unwrap();
        assert!(RenpyPlugin.debug_patch_status(&game).is_none());
        assert!(RenpyPlugin.apply_debug_patch(&game).is_err());
        assert!(fs::read_to_string(&own).unwrap().starts_with("label start"));
        fs::remove_dir_all(&game).ok();
    }
}
