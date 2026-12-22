use crate::engines::types::*;
use crate::engines::utils::has_extension;
use crate::engines::EnginePlugin;
use crate::error::{format_err, Result};
use std::path::Path;

pub struct SugarCubePlugin;

impl EnginePlugin for SugarCubePlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "sugarcube".to_string(),
            name: "SugarCube".to_string(),
            icon: "sugarcube".to_string(),
            supports_debug: false,
            folder_kind: FolderKind::SaveFolder,
            save_extensions: vec!["save".to_string()],
            description: "SugarCube / Twine 2 game saves".to_string(),
            save_dir_hint: Some(
                "Select the folder containing your exported .save files.".to_string(),
            ),
            pick_mode: "folder".to_string(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        if let Ok(entries) = std::fs::read_dir(game_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if has_extension(&path, "save") && is_sugarcube_save(&path) {
                    return true;
                }
            }
        }
        false
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let entries = std::fs::read_dir(game_dir)
            .map_err(|e| format!("failed to read dir {}: {e}", game_dir.display()))?;

        let mut saves = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if has_extension(&path, "save") {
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
        let content = std::fs::read_to_string(save_path)
            .map_err(|e| format!("failed to read {}: {e}", save_path.display()))?;

        let raw = decompress_save(&content)?;
        let raw_value: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| format!("failed to parse JSON: {e}"))?;

        let variables = extract_variables(&raw_value)?;

        Ok(SaveData {
            raw: raw_value,
            party: None,
            inventory: None,
            currency: None,
            variables: Some(variables),
            switches: None,
            custom_sections: Vec::new(),
        })
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        let json_str = serde_json::to_string(&data.raw)
            .map_err(|e| format!("failed to serialize JSON: {e}"))?;

        let compressed = compress_save(&json_str)?;
        std::fs::write(save_path, compressed)
            .map_err(|e| format!("failed to write {}: {e}", save_path.display()))?;

        Ok(())
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::RAW_ONLY
    }

    fn resolve_names(&self, _game_dir: &Path) -> Result<NameMap> {
        Ok(NameMap::default())
    }
}

/// Check if a .save file looks like a SugarCube save (base64-encoded LZString).
fn is_sugarcube_save(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| {
            let trimmed = content.trim();
            if trimmed.len() < 20 {
                return None;
            }
            decompress_save(trimmed).ok()
        })
        .and_then(|json_str| {
            let val: serde_json::Value = serde_json::from_str(&json_str).ok()?;
            val.get("state")?.get("delta")?;
            Some(true)
        })
        .unwrap_or(false)
}

/// Decompress a SugarCube save string (LZString base64) to JSON string.
fn decompress_save(content: &str) -> Result<String> {
    let trimmed = content.trim();
    let utf16: Vec<u16> =
        lz_str::decompress_from_base64(trimmed).ok_or("failed to decompress LZString")?;
    String::from_utf16(&utf16).map_err(|e| format_err!("failed to decode UTF-16: {e}"))
}

/// Compress a JSON string to SugarCube save format (LZString base64).
fn compress_save(json_str: &str) -> Result<String> {
    let utf16: Vec<u16> = json_str.encode_utf16().collect();
    Ok(lz_str::compress_to_base64(&utf16))
}

/// Extract variables from the parsed save JSON.
/// Handles both old format (variables in delta[0].variables)
/// and new compressed format (data + values dictionary).
fn extract_variables(raw: &serde_json::Value) -> Result<Vec<Variable>> {
    let delta = raw
        .get("state")
        .and_then(|s| s.get("delta"))
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .ok_or("missing state.delta[0]")?;

    // Try old format first: direct variables dict
    if let Some(vars) = delta.get("variables").and_then(|v| v.as_object()) {
        if !vars.is_empty() {
            return Ok(vars
                .iter()
                .enumerate()
                .map(|(i, (key, val))| Variable {
                    id: i as u32,
                    name: Some(key.clone()),
                    value: val.clone(),
                    group: None,
                })
                .collect());
        }
    }

    // New compressed format: reconstruct from data + values
    if let (Some(values_arr), Some(data_arr)) = (
        delta.get("values").and_then(|v| v.as_array()),
        delta.get("data").and_then(|v| v.as_array()),
    ) {
        let resolved = resolve_compressed(data_arr, values_arr);
        if let serde_json::Value::Object(map) = resolved {
            return Ok(map
                .iter()
                .enumerate()
                .map(|(i, (key, val))| Variable {
                    id: i as u32,
                    name: Some(key.clone()),
                    value: val.clone(),
                    group: None,
                })
                .collect());
        }
    }

    Ok(Vec::new())
}

/// Resolve SugarCube's compressed delta format.
fn resolve_compressed(
    data: &[serde_json::Value],
    values: &[serde_json::Value],
) -> serde_json::Value {
    resolve_value(&serde_json::Value::Array(data.to_vec()), values)
}

fn resolve_value(item: &serde_json::Value, values: &[serde_json::Value]) -> serde_json::Value {
    match item {
        serde_json::Value::Number(n) => {
            if let Some(idx) = n.as_u64() {
                let idx = idx as usize;
                if idx < values.len() {
                    return values[idx].clone();
                }
            }
            item.clone()
        }
        serde_json::Value::Array(arr) if !arr.is_empty() => {
            match arr[0].as_u64() {
                Some(1) => {
                    // Object: [1, key_idx, val, key_idx, val, ...]
                    let mut map = serde_json::Map::new();
                    let mut i = 1;
                    while i + 1 < arr.len() {
                        let key = resolve_value(&arr[i], values);
                        let key_str = match &key {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        let val = resolve_value(&arr[i + 1], values);
                        map.insert(key_str, val);
                        i += 2;
                    }
                    serde_json::Value::Object(map)
                }
                Some(0) => {
                    // Array: [0, val, val, ...]
                    let resolved: Vec<serde_json::Value> =
                        arr[1..].iter().map(|v| resolve_value(v, values)).collect();
                    serde_json::Value::Array(resolved)
                }
                _ => {
                    let resolved: Vec<serde_json::Value> =
                        arr.iter().map(|v| resolve_value(v, values)).collect();
                    serde_json::Value::Array(resolved)
                }
            }
        }
        _ => item.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::EnginePlugin;
    use serde_json::json;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_sugarcube_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Older SugarCube saves keep variables directly in delta[0].
    fn old_format_save() -> serde_json::Value {
        json!({
            "id": "sample",
            "state": {
                "delta": [{
                    "title": "Start",
                    "variables": {"name": "Player", "gold": 25, "flags": [true, false]}
                }],
                "index": 0
            },
            "date": 1700000000000u64
        })
    }

    /// Newer saves store delta[0] as `data` indexes into a `values` table:
    /// [1, k, v, ...] is an object, [0, v, ...] an array.
    fn compressed_format_save() -> serde_json::Value {
        json!({
            "id": "sample",
            "state": {
                "delta": [{
                    "values": ["name", "Hero", "gold", 40, "items", "Potion"],
                    "data": [1, 0, 1, 2, 3, 4, [0, 5, 5]]
                }],
                "index": 0
            }
        })
    }

    fn write_save_file(dir: &Path, name: &str, value: &serde_json::Value) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, compress_save(&value.to_string()).unwrap()).unwrap();
        path
    }

    #[test]
    fn parse_old_format_save() {
        let dir = temp_dir("old");
        let path = write_save_file(&dir, "sample.save", &old_format_save());
        let plugin = SugarCubePlugin;
        assert!(plugin.detect(&dir));
        let vars = plugin.parse_save(&path, &dir).unwrap().variables.unwrap();
        let names: Vec<&str> = vars.iter().map(|v| v.name.as_deref().unwrap()).collect();
        assert_eq!(names, ["name", "gold", "flags"]);
        assert_eq!(vars[1].value, json!(25));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parse_compressed_format_save() {
        let dir = temp_dir("compressed");
        let path = write_save_file(&dir, "sample.save", &compressed_format_save());
        let vars = SugarCubePlugin
            .parse_save(&path, &dir)
            .unwrap()
            .variables
            .unwrap();
        let find = |n: &str| vars.iter().find(|v| v.name.as_deref() == Some(n)).unwrap();
        assert_eq!(find("name").value, json!("Hero"));
        assert_eq!(find("gold").value, json!(40));
        assert_eq!(find("items").value, json!(["Potion", "Potion"]));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn roundtrip_sugarcube_save() {
        let dir = temp_dir("roundtrip");
        let path = write_save_file(&dir, "sample.save", &old_format_save());
        let plugin = SugarCubePlugin;

        let mut data = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(data.raw, old_format_save());
        data.raw["state"]["delta"][0]["variables"]["gold"] = json!(999);
        plugin.write_save(&path, &data).unwrap();

        let reloaded = plugin.parse_save(&path, &dir).unwrap();
        let mut expected = old_format_save();
        expected["state"]["delta"][0]["variables"]["gold"] = json!(999);
        assert_eq!(reloaded.raw, expected);
        // Key order is preserved through the round trip.
        let written = decompress_save(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(
            written.starts_with(r#"{"id":"sample","state":"#),
            "{written}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detect_ignores_other_save_files() {
        let dir = temp_dir("other");
        std::fs::write(dir.join("other.save"), "not a sugarcube save at all").unwrap();
        assert!(!SugarCubePlugin.detect(&dir));
        std::fs::remove_dir_all(&dir).ok();
    }
}
