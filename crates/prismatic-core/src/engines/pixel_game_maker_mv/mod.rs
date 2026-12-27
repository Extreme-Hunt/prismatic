use crate::error::{format_err, Result};
use crate::file;
pub mod crypto;
pub mod names;

use crate::engines::types::*;
use crate::engines::utils::{check_whole_numbers, has_extension};
use crate::engines::EnginePlugin;
use std::fs;
use std::path::{Path, PathBuf};

pub struct PgmmvPlugin;

impl PgmmvPlugin {
    fn info_json_path(game_dir: &Path) -> PathBuf {
        game_dir.join("Resources").join("data").join("info.json")
    }

    fn project_json_path(game_dir: &Path) -> PathBuf {
        game_dir.join("Resources").join("data").join("project.json")
    }

    fn save_dir(game_dir: &Path) -> PathBuf {
        game_dir.join("Resources").join("save")
    }

    fn load_key(game_dir: &Path) -> Result<Vec<u8>> {
        crypto::load_key(&Self::info_json_path(game_dir))
    }

    /// The text of a save or of project.json, decrypted if it is encrypted.
    fn read_text(path: &Path, game_dir: &Path) -> Result<String> {
        let mut data =
            fs::read(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        if crypto::is_encrypted(&data) {
            data = crypto::decrypt_resource(&data, &Self::load_key(game_dir)?)?;
        }
        String::from_utf8(data)
            .map_err(|e| format_err!("{} is not valid UTF-8: {e}", path.display()))
    }

    /// The game a save belongs to.
    fn game_dir_of(save_path: &Path) -> Result<&Path> {
        Ok(save_path
            .ancestors()
            .find(|p| Self::info_json_path(p).exists())
            .ok_or("Could not find game directory from save path")?)
    }

    fn load_project(game_dir: &Path) -> Result<serde_json::Value> {
        let path = Self::project_json_path(game_dir);
        if !path.exists() {
            return Err("project.json not found".into());
        }
        serde_json::from_str(&Self::read_text(&path, game_dir)?)
            .map_err(|e| format_err!("Failed to parse project.json: {e}"))
    }

    /// Extract structured data from PGMMV save JSON
    fn extract_structured(
        raw: &serde_json::Value,
        name_map: &NameMap,
    ) -> (
        Option<Vec<Variable>>,
        Option<Vec<Switch>>,
        Vec<CustomSection>,
    ) {
        let mut variables = Vec::new();
        let mut switches = Vec::new();
        let mut custom = Vec::new();

        // Extract play data variables
        if let Some(play_data) = raw.get("playData") {
            // Variables from playData
            if let Some(var_list) = play_data.get("variableList").and_then(|v| v.as_array()) {
                for (i, val) in var_list.iter().enumerate() {
                    let id = i as u32;
                    variables.push(Variable {
                        id,
                        name: name_map.variables.get(&id).cloned(),
                        value: val.clone(),
                        group: Some("Global".into()),
                    });
                }
            }

            // Switches from playData
            if let Some(sw_list) = play_data.get("switchList").and_then(|v| v.as_array()) {
                for (i, val) in sw_list.iter().enumerate() {
                    let id = i as u32;
                    switches.push(Switch {
                        id,
                        name: name_map.switches.get(&id).cloned(),
                        value: is_on(val),
                    });
                }
            }

            // Object data as custom sections
            if let Some(obj_list) = play_data.get("objectDataList").and_then(|v| v.as_array()) {
                custom.push(CustomSection {
                    key: "objectDataList".into(),
                    label: "Object Data".into(),
                    data: serde_json::Value::Array(obj_list.clone()),
                });
            }
        }

        (
            if variables.is_empty() {
                None
            } else {
                Some(variables)
            },
            if switches.is_empty() {
                None
            } else {
                Some(switches)
            },
            custom,
        )
    }

    /// Apply edits back to raw JSON
    fn apply_edits(raw: &mut serde_json::Value, data: &SaveData) {
        if let Some(play_data) = raw.get_mut("playData") {
            // Apply variables
            if let Some(ref variables) = data.variables {
                if let Some(var_list) = play_data
                    .get_mut("variableList")
                    .and_then(|v| v.as_array_mut())
                {
                    for var in variables {
                        if (var.id as usize) < var_list.len() {
                            var_list[var.id as usize] = var.value.clone();
                        }
                    }
                }
            }

            // Apply switches
            if let Some(ref switches) = data.switches {
                if let Some(sw_list) = play_data
                    .get_mut("switchList")
                    .and_then(|v| v.as_array_mut())
                {
                    for sw in switches {
                        // A switch that is as it was keeps its form.
                        if let Some(slot) = sw_list.get_mut(sw.id as usize) {
                            if is_on(slot) != sw.value {
                                *slot = if slot.is_number() {
                                    serde_json::json!(u8::from(sw.value))
                                } else {
                                    serde_json::json!(sw.value)
                                };
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Whether a switch is on: `true`, or a number other than 0.
fn is_on(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Number(n) => n.as_f64() != Some(0.0),
        other => other.as_bool().unwrap_or(false),
    }
}

impl EnginePlugin for PgmmvPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "pixel-game-maker-mv".into(),
            name: "Pixel Game Maker MV".into(),
            icon: "pixel-game-maker-mv".into(),
            supports_debug: false,
            folder_kind: FolderKind::GameRoot,
            save_extensions: vec!["json".into()],
            description: "Pixel Game Maker MV encrypted saves".into(),
            save_dir_hint: Some(
                "Select the game folder (the one containing Resources).\n\
                 Saves are read from Resources/save inside it."
                    .to_string(),
            ),
            pick_mode: "folder".into(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        Self::info_json_path(game_dir).exists()
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let save_dir = Self::save_dir(game_dir);
        if !save_dir.exists() {
            return Ok(vec![]);
        }

        let mut saves = Vec::new();
        let entries =
            fs::read_dir(&save_dir).map_err(|e| format!("Failed to read save directory: {e}"))?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read entry: {e}"))?;
            let path = entry.path();
            // The backup folder next to the saves has no extension either.
            if path.is_file() && (has_extension(&path, "json") || path.extension().is_none()) {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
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
                    name,
                    modified,
                    size: meta.len(),
                });
            }
        }

        saves.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(saves)
    }

    fn parse_save(&self, save_path: &Path, game_dir: &Path) -> Result<SaveData> {
        let json_str = Self::read_text(save_path, game_dir)?;
        let raw: serde_json::Value = serde_json::from_str(&json_str)
            .map_err(|e| format!("Failed to parse save JSON: {e}"))?;

        // Skip inline name resolution if project.json is very large (>10MB)
        // to avoid freezing the UI. Names will be resolved separately.
        let name_map = if Self::project_json_path(game_dir)
            .metadata()
            .map(|m| m.len())
            .unwrap_or(0)
            > 10_000_000
        {
            NameMap::default()
        } else {
            self.resolve_names(game_dir).unwrap_or_default()
        };
        let (variables, switches, custom_sections) = Self::extract_structured(&raw, &name_map);

        Ok(SaveData {
            raw,
            party: None, // PGMMV doesn't have a standard party system
            inventory: None,
            currency: None,
            variables,
            switches,
            custom_sections,
        })
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        let game_dir = Self::game_dir_of(save_path)?;
        check_whole_numbers(&Self::read_text(save_path, game_dir)?)?;
        let original = fs::read(save_path).map_err(|e| format!("Failed to read save file: {e}"))?;

        let mut raw = data.raw.clone();
        Self::apply_edits(&mut raw, data);

        let json_bytes = serde_json::to_string(&raw)
            .map_err(|e| format!("Failed to serialize: {e}"))?
            .into_bytes();

        if crypto::is_encrypted(&original) {
            let key = Self::load_key(game_dir)?;
            file::replace(save_path, &crypto::encrypt_resource(&json_bytes, &key)?)
        } else {
            file::replace(save_path, &json_bytes)
        }
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::BOTH
    }

    fn write_scope_for(&self, save_path: &Path, _data: &SaveData) -> WriteScope {
        let writable = Self::game_dir_of(save_path)
            .and_then(|game_dir| Self::read_text(save_path, game_dir))
            .and_then(|text| check_whole_numbers(&text))
            .is_ok();
        if writable {
            self.write_scope()
        } else {
            WriteScope::NONE
        }
    }

    fn sections_to_raw(&self, data: &mut SaveData) {
        let mut raw = std::mem::take(&mut data.raw);
        Self::apply_edits(&mut raw, data);
        data.raw = raw;
    }

    fn raw_to_sections(&self, data: &mut SaveData, names: &NameMap) {
        // Variables and switches are positional lists in raw, so every id
        // is present in a fresh extraction.
        let (variables, switches, _) = Self::extract_structured(&data.raw, names);
        if let Some(fresh) = variables {
            match &mut data.variables {
                Some(existing) => {
                    crate::engines::sync::merge_list(existing, fresh, |v| v.id, |_| {})
                }
                None => data.variables = Some(fresh),
            }
        }
        if let Some(fresh) = switches {
            match &mut data.switches {
                Some(existing) => {
                    crate::engines::sync::merge_list(existing, fresh, |s| s.id, |_| {})
                }
                None => data.switches = Some(fresh),
            }
        }
    }

    fn resolve_names(&self, game_dir: &Path) -> Result<NameMap> {
        let project = Self::load_project(game_dir)?;
        Ok(names::resolve_names_from_project(&project))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A game folder with one save, encrypted or not.
    fn game(name: &str, save: &str, encrypted: bool) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("prismatic_pgmmv_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Resources/data")).unwrap();
        fs::create_dir_all(PgmmvPlugin::save_dir(&dir)).unwrap();
        let info = json!({"key": "AAECAwQFBgcICQoLDA0ODw=="});
        fs::write(PgmmvPlugin::info_json_path(&dir), info.to_string()).unwrap();
        let path = PgmmvPlugin::save_dir(&dir).join("save00.json");
        let bytes = if encrypted {
            let key = PgmmvPlugin::load_key(&dir).unwrap();
            crypto::encrypt_resource(save.as_bytes(), &key).unwrap()
        } else {
            save.as_bytes().to_vec()
        };
        fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    #[test]
    fn an_unedited_save_is_written_back_as_it_was() {
        let save = r#"{"playData":{"variableList":[1,2.5],"switchList":[1,0,true,"x",null]}}"#;
        for encrypted in [true, false] {
            let (dir, path) = game(&format!("same_{encrypted}"), save, encrypted);
            let before = fs::read(&path).unwrap();
            assert_eq!(crypto::is_encrypted(&before), encrypted);
            let mut data = PgmmvPlugin.parse_save(&path, &dir).unwrap();
            PgmmvPlugin.sections_to_raw(&mut data);
            PgmmvPlugin.write_save(&path, &data).unwrap();
            assert_eq!(fs::read(&path).unwrap(), before);

            // One edited switch changes alone, and keeps its form.
            let on: Vec<bool> = data.switches.iter().flatten().map(|s| s.value).collect();
            assert_eq!(on, [true, false, true, false, false]);
            data.switches.as_mut().unwrap()[1].value = true;
            PgmmvPlugin.sections_to_raw(&mut data);
            PgmmvPlugin.write_save(&path, &data).unwrap();
            let raw = PgmmvPlugin.parse_save(&path, &dir).unwrap().raw;
            let switches = &raw["playData"]["switchList"];
            assert_eq!(switches, &json!([1, 1, true, "x", null]));
            fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn the_backup_folder_is_not_a_save() {
        let (dir, path) = game("backups", "{}", true);
        crate::backup::BackupManager::create_backup(&path).unwrap();
        let saves = PgmmvPlugin.list_saves(&dir).unwrap();
        assert_eq!(saves.len(), 1);
        fs::remove_dir_all(&dir).ok();
    }
}
