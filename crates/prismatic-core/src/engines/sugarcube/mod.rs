use crate::engines::types::*;
use crate::engines::utils::{check_whole_numbers, has_extension};
use crate::engines::EnginePlugin;
use crate::error::{format_err, Result};
use crate::file;
use std::path::Path;

/// The most text a save may unpack to, in UTF-16 units. A few kilobytes can
/// be made to unpack to more than the memory holds.
const MAX_UNPACKED: usize = 128 * 1024 * 1024;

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
            variables,
            switches: None,
            custom_sections: Vec::new(),
        })
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        let original = std::fs::read_to_string(save_path)
            .map_err(|e| format!("failed to read {}: {e}", save_path.display()))?;
        check_whole_numbers(&decompress_save(&original)?)?;

        let json_str = serde_json::to_string(&data.raw)
            .map_err(|e| format!("failed to serialize JSON: {e}"))?;

        let compressed = compress_save(&json_str)?;
        file::replace(save_path, compressed.as_ref())
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::RAW_ONLY
    }

    fn write_scope_for(&self, save_path: &Path, _data: &SaveData) -> WriteScope {
        let writable = std::fs::read_to_string(save_path)
            .map_err(|e| format_err!("{e}"))
            .and_then(|text| check_whole_numbers(&decompress_save(&text)?))
            .is_ok();
        if writable {
            self.write_scope()
        } else {
            WriteScope::NONE
        }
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
    let utf16 = unpack(content, MAX_UNPACKED)?;
    String::from_utf16(&utf16).map_err(|e| format_err!("failed to decode UTF-16: {e}"))
}

/// Compress a JSON string to SugarCube save format (LZString base64).
fn compress_save(json_str: &str) -> Result<String> {
    let utf16: Vec<u16> = json_str.encode_utf16().collect();
    Ok(lz_str::compress_to_base64(&utf16))
}

/// Read LZString's base64 form, up to `limit` UTF-16 units. The lz_str crate
/// has no limit, and copies every entry of its dictionary.
fn unpack(text: &str, limit: usize) -> Result<Vec<u16>> {
    const DAMAGED: &str = "failed to decompress LZString";
    // Six bits per character, first bit first; numbers are stored lowest bit
    // first.
    let mut bits = text
        .bytes()
        .filter_map(|b| {
            Some(match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            })
        })
        .flat_map(|six| (0..6).rev().map(move |i| u32::from(six >> i & 1)));
    let mut read = |count: u32| -> Result<u32> {
        let mut n = 0;
        for i in 0..count {
            n |= bits.next().ok_or(DAMAGED)? << i;
        }
        Ok(n)
    };

    let mut out: Vec<u16> = Vec::new();
    // Every entry is a stretch of what is already unpacked, as (start,
    // length). The codes 0, 1 and 2 mean something else.
    let mut entries = vec![(0, 0); 3];
    let mut width = 2;
    let mut previous: Option<(usize, usize)> = None;
    loop {
        let code = read(width)? as usize;
        let start = out.len();
        let entry = match code {
            0 | 1 => {
                out.push(read(if code == 0 { 8 } else { 16 })? as u16);
                entries.push((start, 1));
                (start, 1)
            }
            2 => return Ok(out),
            _ => {
                let (from, len) = match (entries.get(code), previous) {
                    (Some(&entry), _) => entry,
                    // The entry this very code completes.
                    (None, Some((from, len))) if code == entries.len() => (from, len + 1),
                    _ => return Err(DAMAGED.into()),
                };
                if start + len > limit {
                    return Err("the save unpacks to too much data".into());
                }
                // One by one: the entry may run into what it adds.
                for i in from..from + len {
                    out.push(out[i]);
                }
                (start, len)
            }
        };
        // The previous entry with the first unit of this one follows it
        // directly in `out`.
        if let Some((from, len)) = previous {
            entries.push((from, len + 1));
        }
        previous = Some(entry);
        // A code can name any entry, or the one it completes itself.
        width = usize::BITS - entries.len().leading_zeros();
    }
}

/// The variables of the moment the player is at.
///
/// `state.delta` is the history: the first moment in full, then for each
/// later one what changed. `state.index` is the current one. Some games pack
/// a moment further, as `data` indexes into `values`. `None` if this save's
/// variables can't be worked out; they can still be found in the raw data.
fn extract_variables(raw: &serde_json::Value) -> Result<Option<Vec<Variable>>> {
    let state = raw.get("state");
    let delta = state
        .and_then(|s| s.get("delta"))
        .and_then(|d| d.as_array())
        .filter(|d| !d.is_empty())
        .ok_or("missing state.delta[0]")?;
    let index = state
        .and_then(|s| s.get("index"))
        .and_then(|i| i.as_u64())
        .map_or(delta.len() - 1, |i| i as usize);

    let variables = if let (Some(values), Some(data)) = (
        delta[0].get("values").and_then(|v| v.as_array()),
        delta[0].get("data").and_then(|v| v.as_array()),
    ) {
        // With a `dictionary`, the indexes count from a table inside the
        // game: looked up here, they would give wrong names and values.
        if delta[0].get("dictionary").is_some_and(|d| !d.is_null()) {
            return Ok(None);
        }
        Some(resolve_compressed(data, values))
    } else {
        moment_at(delta, index).and_then(|moment| moment.get("variables").cloned())
    };
    let Some(serde_json::Value::Object(map)) = variables else {
        return Ok(None);
    };
    Ok(Some(
        map.into_iter()
            .enumerate()
            .map(|(i, (key, value))| Variable {
                id: i as u32,
                name: Some(key),
                value,
                group: None,
            })
            .collect(),
    ))
}

/// The moment at `index` in the history.
fn moment_at(delta: &[serde_json::Value], index: usize) -> Option<serde_json::Value> {
    let (first, changes) = delta.get(..=index)?.split_first()?;
    let mut moment = first.clone();
    for change in changes {
        apply_change(&mut moment, change)?;
    }
    Some(moment)
}

/// Apply one of SugarCube's diffs: an object with, for each key that changed,
/// an operation or the diff of what is inside. `None` if it doesn't fit.
fn apply_change(value: &mut serde_json::Value, change: &serde_json::Value) -> Option<()> {
    use serde_json::Value;
    const DELETE: u64 = 0;
    const SPLICE: u64 = 1;
    const COPY: u64 = 2;
    const COPY_DATE: u64 = 3;

    let change = match change {
        Value::Null => return Some(()),
        other => other.as_object()?,
    };
    for (key, operation) in change {
        let new = match operation {
            Value::Object(_) => {
                let inner = match value {
                    Value::Object(map) => map.get_mut(key)?,
                    Value::Array(items) => items.get_mut(key.parse::<usize>().ok()?)?,
                    _ => return None,
                };
                apply_change(inner, operation)?;
                continue;
            }
            Value::Number(n) if n.as_u64() == Some(DELETE) => {
                value.as_object_mut()?.shift_remove(key);
                continue;
            }
            Value::Array(parts) => {
                let number = |i: usize| parts.get(i).and_then(Value::as_u64);
                match number(0)? {
                    SPLICE => {
                        let items = value.as_array_mut()?;
                        let (first, last) = (number(1)? as usize, number(2)? as usize);
                        if first > last || last >= items.len() {
                            return None;
                        }
                        items.drain(first..=last);
                        continue;
                    }
                    COPY => parts.get(1)?.clone(),
                    // As SugarCube writes a date elsewhere in a save.
                    COPY_DATE => {
                        let date =
                            chrono::DateTime::from_timestamp_millis(parts.get(1)?.as_i64()?)?;
                        let text = date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                        serde_json::json!(["(revive:date)", text])
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        match value {
            Value::Object(map) => {
                map.insert(key.clone(), new);
            }
            Value::Array(items) => {
                let i = key.parse::<usize>().ok()?;
                if i == items.len() {
                    items.push(new);
                } else {
                    *items.get_mut(i)? = new;
                }
            }
            _ => return None,
        }
    }
    Some(())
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

    #[test]
    fn variables_are_those_of_the_current_moment() {
        let mut save = json!({"id": "sample", "state": {"index": 2, "delta": [
            {"title": "Start", "variables": {
                "gold": 5, "old": 1, "list": [1, 2, 3, 4], "hero": {"hp": 9, "mp": 3}
            }},
            {"title": [2, "Shop"], "variables": {
                "gold": [2, 900], "old": 0, "list": {"0": [2, 7], "~": [1, 2, 3]}
            }},
            {"variables": {
                "hero": {"hp": [2, 1]}, "list": {"2": [2, 8]}, "met": [3, 0]
            }},
            {"variables": {"gold": [2, 1]}}
        ]}});
        let shown = |save: &serde_json::Value| -> Option<serde_json::Value> {
            let vars = extract_variables(save).unwrap()?;
            Some(
                vars.into_iter()
                    .map(|v| (v.name.unwrap(), v.value))
                    .collect(),
            )
        };
        assert_eq!(
            shown(&save),
            Some(json!({
                "gold": 900,
                "list": [7, 2, 8],
                "hero": {"hp": 1, "mp": 3},
                "met": ["(revive:date)", "1970-01-01T00:00:00.000Z"]
            }))
        );
        save["state"]["index"] = json!(0);
        assert_eq!(shown(&save).unwrap()["gold"], json!(5));
        // Rather nothing than something wrong.
        save["state"]["index"] = json!(1);
        save["state"]["delta"][1]["variables"]["gold"] = json!([9, 900]);
        assert_eq!(shown(&save), None);
    }

    #[test]
    fn values_that_need_the_games_own_table_are_not_guessed() {
        let mut save = compressed_format_save();
        save["state"]["delta"][0]["dictionary"] = json!("v0");
        assert!(extract_variables(&save).unwrap().is_none());
    }

    #[test]
    fn unpacking_agrees_with_lz_str_and_has_a_limit() {
        let mut texts = vec![
            String::new(),
            "a".into(),
            "a".repeat(5000),
            "héllo wörld 日本 🎲".into(),
        ];
        texts.push((0..3000).map(|i| format!("{},", i * i % 977)).collect());
        for text in texts {
            let packed = compress_save(&text).unwrap();
            assert_eq!(decompress_save(&packed).unwrap(), text);
            assert!(unpack(&packed[..packed.len() / 2], 1 << 20).is_err() || text.is_empty());
        }
        let packed = compress_save(&"a".repeat(5000)).unwrap();
        assert!(unpack(&packed, 1000).is_err());
        assert!(unpack("!!", 1000).is_err());
    }
}
