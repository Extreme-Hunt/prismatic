use crate::error::Result;
use crate::file;
pub mod amf3;

use crate::engines::types::*;
use crate::engines::utils::has_extension;
use crate::engines::EnginePlugin;
use std::path::Path;

pub struct FlashSolPlugin;

impl EnginePlugin for FlashSolPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "flash".to_string(),
            name: "Flash".to_string(),
            icon: "flash".to_string(),
            supports_debug: false,
            folder_kind: FolderKind::SaveFolder,
            save_extensions: vec!["sol".to_string()],
            description: "Flash .sol saves".to_string(),
            save_dir_hint: Some(if cfg!(target_os = "windows") {
                "Select the folder containing your .sol save files.\n\
                 Typically found in:\n\
                 C:\\Users\\<you>\\AppData\\Roaming\\Macromedia\\Flash Player\\#SharedObjects"
                    .to_string()
            } else if cfg!(target_os = "macos") {
                "Select the folder containing your .sol save files.\n\
                 Typically found in:\n\
                 ~/Library/Preferences/Macromedia/Flash Player/#SharedObjects"
                    .to_string()
            } else {
                "Select the folder containing your .sol save files.\n\
                 Typically found in:\n\
                 ~/.macromedia/Flash_Player/#SharedObjects (native)\n\
                 or inside your Wine prefix under AppData/Roaming/Macromedia/Flash Player/#SharedObjects"
                    .to_string()
            }),
            pick_mode: "folder".to_string(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        // Detect Flash game by .swf files in the folder
        Self::has_swf_files(game_dir) || Self::has_sol_files(game_dir)
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let entries = std::fs::read_dir(game_dir)
            .map_err(|e| format!("failed to read dir {}: {e}", game_dir.display()))?;

        let mut saves = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if has_extension(&path, "sol") {
                let meta = std::fs::metadata(&path).ok();
                saves.push(SaveFile {
                    path: path.to_string_lossy().to_string(),
                    name: path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    modified: meta
                        .as_ref()
                        .and_then(|m| m.modified().ok())
                        .map(crate::engines::utils::format_modified_time)
                        .unwrap_or_default(),
                    size: meta.map(|m| m.len()).unwrap_or(0),
                });
            }
        }
        saves.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(saves)
    }

    fn parse_save(&self, save_path: &Path, _game_dir: &Path) -> Result<SaveData> {
        let data = std::fs::read(save_path)
            .map_err(|e| format!("failed to read {}: {e}", save_path.display()))?;

        let sol = amf3::parse_sol(&data)?;

        let mut raw_map = serde_json::Map::new();
        for (key, value) in &sol.pairs {
            raw_map.insert(key.clone(), value.to_json());
        }
        let raw = serde_json::Value::Object(raw_map);

        let variables: Vec<Variable> = sol
            .pairs
            .iter()
            .enumerate()
            .map(|(i, (key, value))| Variable {
                id: i as u32,
                name: Some(key.clone()),
                value: value.to_json(),
                group: None,
            })
            .collect();

        Ok(SaveData {
            raw,
            party: None,
            inventory: None,
            currency: None,
            variables: Some(variables),
            switches: None,
            custom_sections: Vec::new(),
        })
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        let original_data = std::fs::read(save_path)
            .map_err(|e| format!("failed to read original {}: {e}", save_path.display()))?;
        let original_sol = amf3::parse_sol(&original_data)?;

        let pairs = if let serde_json::Value::Object(map) = &data.raw {
            amf3::pairs_with_edits(&original_sol.pairs, map, |_| false)
        } else {
            return Err("raw data must be a JSON object".into());
        };

        let sol = amf3::SolFile {
            name: original_sol.name,
            amf_version: original_sol.amf_version,
            pairs,
        };

        let bytes = amf3::write_sol(&sol);
        // Better no save than a damaged one: what is written must read back
        // as what was meant.
        let same = amf3::parse_sol(&bytes)
            .is_ok_and(|read| read.name == sol.name && amf3::same_pairs(&read.pairs, &sol.pairs));
        if !same {
            return Err("this save can't be written back without damaging it".into());
        }
        file::replace(save_path, &bytes)
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::BOTH
    }

    fn sections_to_raw(&self, data: &mut SaveData) {
        crate::engines::sync::variables_to_object(data);
    }

    fn raw_to_sections(&self, data: &mut SaveData, _names: &NameMap) {
        crate::engines::sync::object_to_variables(data);
    }

    fn resolve_names(&self, _game_dir: &Path) -> Result<NameMap> {
        Ok(NameMap::default())
    }
}

impl FlashSolPlugin {
    fn has_swf_files(dir: &Path) -> bool {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if has_extension(&entry.path(), "swf") {
                    return true;
                }
            }
        }
        false
    }

    fn has_sol_files(dir: &Path) -> bool {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if has_extension(&entry.path(), "sol") {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use amf3::{AmfValue, SolFile};

    #[test]
    fn plugin_parse_edit_write_round_trip() {
        let dir = std::env::temp_dir().join(format!("prismatic_flash_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.sol");
        for amf_version in [0, 3] {
            let sol = SolFile {
                name: "sample".into(),
                amf_version,
                pairs: vec![
                    ("name".into(), AmfValue::String("Hero".into())),
                    ("gold".into(), AmfValue::Integer(10)),
                ],
            };
            std::fs::write(&path, amf3::write_sol(&sol)).unwrap();

            let plugin = FlashSolPlugin;
            assert!(plugin.detect(&dir));
            assert_eq!(plugin.list_saves(&dir).unwrap().len(), 1);
            let mut data = plugin.parse_save(&path, &dir).unwrap();
            assert_eq!(data.raw["name"], "Hero");
            data.raw["gold"] = serde_json::json!(500);
            plugin.write_save(&path, &data).unwrap();

            let reloaded = plugin.parse_save(&path, &dir).unwrap();
            assert_eq!(reloaded.raw["gold"].as_f64(), Some(500.0));
            assert_eq!(reloaded.raw["name"], "Hero");
            let written = amf3::parse_sol(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(written.amf_version, amf_version, "AMF version is kept");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn one_edit_changes_nothing_else() {
        let dir = std::env::temp_dir().join(format!("prismatic_flash_edit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.sol");
        let array = |amf_version| match amf_version {
            0 => AmfValue::EcmaArray {
                len: 1,
                pairs: vec![("0".into(), AmfValue::Undefined)],
            },
            _ => AmfValue::Array {
                dense: vec![AmfValue::Undefined],
                assoc: vec![("named".into(), AmfValue::Double(3.0))],
            },
        };
        for amf_version in [0, 3] {
            let sol = |gold| SolFile {
                name: "sample".into(),
                amf_version,
                pairs: vec![
                    ("list".into(), array(amf_version)),
                    ("ratio".into(), AmfValue::Double(f64::NAN)),
                    ("gold".into(), AmfValue::Double(gold)),
                ],
            };
            std::fs::write(&path, amf3::write_sol(&sol(10.0))).unwrap();
            let mut data = FlashSolPlugin.parse_save(&path, &dir).unwrap();
            FlashSolPlugin.write_save(&path, &data).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), amf3::write_sol(&sol(10.0)));
            data.raw["gold"] = serde_json::json!(300_000_000);
            FlashSolPlugin.write_save(&path, &data).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), amf3::write_sol(&sol(3e8)));
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
