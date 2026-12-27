mod nrbf;

use crate::engines::types::*;
use crate::engines::utils::{check_whole_numbers, strip_bom, MAX_DEPTH, TOO_DEEP};
use crate::engines::EnginePlugin;
use crate::error::{format_err, Result};
use crate::file;
use std::path::Path;

const TEXT_EXTENSIONS: &[&str] = &["json", "xml", "es3"];
/// What games call files made with .NET's `BinaryFormatter`. Other programs
/// use these too, so the contents decide.
const BINARY_EXTENSIONS: &[&str] = &["dat", "save", "sav", "bin", "gd"];

const ES3_ENCRYPTED: &str =
    "ES3 file appears to be encrypted. Encrypted ES3 files are not supported.";

pub struct UnityPlugin;

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default()
}

fn is_save(path: &Path) -> bool {
    let ext = extension(path);
    TEXT_EXTENSIONS.contains(&ext.as_str())
        || BINARY_EXTENSIONS.contains(&ext.as_str()) && starts_as_nrbf(path)
}

fn starts_as_nrbf(path: &Path) -> bool {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(18).read_to_end(&mut start))
        .is_ok_and(|_| nrbf::is_nrbf(&start))
}

impl EnginePlugin for UnityPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "unity".to_string(),
            name: "Unity".to_string(),
            icon: "unity".to_string(),
            supports_debug: false,
            folder_kind: FolderKind::SaveFolder,
            save_extensions: [TEXT_EXTENSIONS, BINARY_EXTENSIONS]
                .concat()
                .iter()
                .map(|e| e.to_string())
                .collect(),
            description: "Unity game saves (JSON, XML, ES3, .NET binary)".to_string(),
            save_dir_hint: Some(if cfg!(target_os = "windows") {
                "Select the folder containing your Unity save files.\n\
                 Usually in AppData/LocalLow/CompanyName/GameName."
                    .to_string()
            } else if cfg!(target_os = "macos") {
                "Select the folder containing your Unity save files.\n\
                 Usually in ~/Library/Application Support/CompanyName/GameName."
                    .to_string()
            } else {
                "Select the folder containing your Unity save files.\n\
                 Usually in ~/.config/unity3d/CompanyName/GameName (native)\n\
                 or inside your Wine prefix under AppData/LocalLow/CompanyName/GameName."
                    .to_string()
            }),
            pick_mode: "folder".to_string(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        let entries = match std::fs::read_dir(game_dir) {
            Ok(e) => e,
            Err(_) => return false,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_save(&path) {
                return true;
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
            if is_save(&path) {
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
        let ext = extension(save_path);
        let bytes = std::fs::read(save_path)
            .map_err(|e| format!("failed to read {}: {e}", save_path.display()))?;
        if nrbf::is_nrbf(&bytes) {
            let raw = nrbf::read(&bytes)
                .and_then(|save| save.to_json())
                .map_err(|e| format_err!("couldn't read this .NET binary save: {e}"))?;
            return Ok(with_variables(raw));
        }
        let content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(_) if ext == "es3" => return Err(ES3_ENCRYPTED.into()),
            Err(_) => return Err("the file isn't text, so it may be encrypted".into()),
        };
        let content = strip_bom(&content);

        let raw: serde_json::Value = match ext.as_str() {
            "json" => {
                serde_json::from_str(content).map_err(|e| format!("failed to parse JSON: {e}"))?
            }
            "xml" => xml_to_json(content)?,
            "es3" => serde_json::from_str(content).map_err(|e| {
                if content.trim_start().starts_with('{') {
                    format!("failed to parse ES3: {e}")
                } else {
                    ES3_ENCRYPTED.to_string()
                }
            })?,
            _ => return Err(format_err!("unsupported extension: {ext}")),
        };

        Ok(with_variables(raw))
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        if starts_as_nrbf(save_path) {
            let bytes = std::fs::read(save_path)
                .map_err(|e| format!("failed to read {}: {e}", save_path.display()))?;
            let Some(edited) = nrbf::read(&bytes)?.edit(&data.raw)? else {
                return Ok(());
            };
            // Better no save than a damaged one: writing the same edits again
            // must have nothing left to do.
            let again = nrbf::read(&edited).and_then(|save| save.edit(&data.raw));
            if !again.is_ok_and(|again| again.is_none_or(|again| again == edited)) {
                return Err("this edit can't be written without damaging the save".into());
            }
            return file::replace(save_path, &edited);
        }
        let ext = extension(save_path);
        if ext == "xml" {
            return Err("Prismatic can't write XML saves".into());
        }
        if ext != "json" && ext != "es3" {
            return Err(format_err!("unsupported extension: {ext}"));
        }

        // Keep the file's own form: its byte order mark, and one line or many.
        let original = std::fs::read_to_string(save_path)
            .map_err(|e| format!("failed to read {}: {e}", save_path.display()))?;
        let text = strip_bom(&original);
        check_whole_numbers(text)?;
        let json = if text.trim().contains('\n') {
            serde_json::to_string_pretty(&data.raw)
        } else {
            serde_json::to_string(&data.raw)
        }
        .map_err(|e| format!("failed to serialize JSON: {e}"))?;
        let bom = &original[..original.len() - text.len()];
        let output = format!("{bom}{json}");

        file::replace(save_path, output.as_bytes())
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::BOTH
    }

    fn write_scope_for(&self, save_path: &Path, _data: &SaveData) -> WriteScope {
        let writable = starts_as_nrbf(save_path)
            || extension(save_path) != "xml"
                && std::fs::read_to_string(save_path)
                    .is_ok_and(|text| check_whole_numbers(&text).is_ok());
        if writable {
            self.write_scope()
        } else {
            WriteScope::NONE
        }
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

fn with_variables(raw: serde_json::Value) -> SaveData {
    let variables = Some(extract_variables(&raw));
    SaveData {
        raw,
        party: None,
        inventory: None,
        currency: None,
        variables,
        switches: None,
        custom_sections: Vec::new(),
    }
}

fn extract_variables(raw: &serde_json::Value) -> Vec<Variable> {
    match raw {
        serde_json::Value::Object(map) => map
            .iter()
            .enumerate()
            .map(|(i, (key, val))| Variable {
                id: i as u32,
                name: Some(key.clone()),
                value: val.clone(),
                group: None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Parse XML content into a JSON value.
///
/// - Elements become object keys
/// - Attributes are stored as `@attr`
/// - Text content is stored as `#text`
/// - Duplicate sibling elements become arrays
fn xml_to_json(xml_content: &str) -> Result<serde_json::Value> {
    use quick_xml::events::Event;
    use quick_xml::Reader;
    use serde_json::{Map, Value};

    let mut reader = Reader::from_str(xml_content);

    // Parse recursively using a stack-based approach
    let mut stack: Vec<(String, Map<String, Value>)> = Vec::new();
    // Root container
    stack.push(("__root__".to_string(), Map::new()));

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let tag_name = e.name().as_ref().to_string();
                let mut element_map = Map::new();

                // Process attributes
                for attr in e.attributes().flatten() {
                    let key = format!("@{}", attr.key.as_ref());
                    let val = attr.value.into_owned();
                    element_map.insert(key, Value::String(val));
                }

                if stack.len() == MAX_DEPTH {
                    return Err(TOO_DEEP.into());
                }
                stack.push((tag_name, element_map));
            }
            Ok(Event::Empty(ref e)) => {
                let tag_name = e.name().as_ref().to_string();
                let mut element_map = Map::new();

                for attr in e.attributes().flatten() {
                    let key = format!("@{}", attr.key.as_ref());
                    let val = attr.value.into_owned();
                    element_map.insert(key, Value::String(val));
                }

                let child_value = if element_map.is_empty() {
                    Value::Null
                } else {
                    Value::Object(element_map)
                };

                // Add to parent
                if let Some(parent) = stack.last_mut() {
                    insert_into_map(&mut parent.1, &tag_name, child_value);
                }
            }
            Ok(Event::Text(ref e)) => {
                add_text(&mut stack, e.as_ref());
            }
            Ok(Event::CData(ref e)) => add_text(&mut stack, e.as_ref()),
            // `&amp;` and `&#38;` come apart from the text around them.
            Ok(Event::GeneralRef(ref e)) => {
                let name: &str = e.as_ref();
                match e.resolve_char_ref() {
                    Ok(Some(c)) => add_text(&mut stack, c.encode_utf8(&mut [0; 4])),
                    _ => match quick_xml::escape::resolve_predefined_entity(name) {
                        Some(text) => add_text(&mut stack, text),
                        None => add_text(&mut stack, &format!("&{name};")),
                    },
                }
            }
            Ok(Event::End(_)) => {
                let (tag_name, mut element_map) = stack.pop().ok_or("unexpected closing tag")?;
                trim_text(&mut element_map);

                let child_value = if element_map.len() == 1 {
                    if let Some(text) = element_map.get("#text") {
                        // Element with only text content — unwrap to just the string
                        text.clone()
                    } else {
                        Value::Object(element_map)
                    }
                } else if element_map.is_empty() {
                    Value::Null
                } else {
                    Value::Object(element_map)
                };

                if let Some(parent) = stack.last_mut() {
                    insert_into_map(&mut parent.1, &tag_name, child_value);
                } else {
                    // This was the root element
                    let mut root = Map::new();
                    root.insert(tag_name, child_value);
                    return Ok(Value::Object(root));
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {} // skip comments, PI, etc.
            Err(e) => return Err(format_err!("XML parse error: {e}")),
        }
    }

    // Return root container contents
    let (name, mut root_map) = stack.pop().ok_or("empty XML document")?;
    if !stack.is_empty() {
        return Err(format_err!("the XML is cut off: <{name}> has no end"));
    }
    trim_text(&mut root_map);
    if root_map.is_empty() {
        Ok(Value::Null)
    } else {
        Ok(Value::Object(root_map))
    }
}

/// Add to the text of the innermost open element.
fn add_text(stack: &mut [(String, serde_json::Map<String, serde_json::Value>)], text: &str) {
    if let Some((_, map)) = stack.last_mut() {
        match map.get_mut("#text") {
            Some(serde_json::Value::String(all)) => all.push_str(text),
            _ => {
                map.insert("#text".to_string(), text.into());
            }
        }
    }
}

/// Trim an element's text, and drop it if it was only layout.
fn trim_text(map: &mut serde_json::Map<String, serde_json::Value>) {
    if let Some(serde_json::Value::String(text)) = map.get_mut("#text") {
        *text = text.trim().to_string();
        if text.is_empty() {
            map.shift_remove("#text");
        }
    }
}

/// Insert a value into a map, converting to array if the key already exists.
fn insert_into_map(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: serde_json::Value,
) {
    use serde_json::Value;
    if let Some(existing) = map.get_mut(key) {
        match existing {
            Value::Array(arr) => arr.push(value),
            _ => {
                let prev = existing.take();
                *existing = Value::Array(vec![prev, value]);
            }
        }
    } else {
        map.insert(key.to_string(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_edits_reach_the_file() {
        let dir = std::env::temp_dir().join(format!("prismatic_unity_vars_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slot1.json");
        std::fs::write(&path, r#"{"gold": 10, "name": "Hero"}"#).unwrap();

        let plugin = UnityPlugin;
        let mut data = plugin.parse_save(&path, &dir).unwrap();
        data.variables.as_mut().unwrap()[0].value = serde_json::json!(77);
        // write_save writes raw as it is; the editor syncs sections first.
        plugin.sections_to_raw(&mut data);
        plugin.write_save(&path, &data).unwrap();
        let reloaded = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(reloaded.raw["gold"], serde_json::json!(77));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_unity_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_rewritten_json_file_keeps_its_form() {
        let dir = temp_dir("form");
        let path = dir.join("slot1.json");
        for text in [
            "\u{feff}{\n  \"b\": 985.6906946328695,\n  \"a\": 18446744073709551615\n}",
            r#"{"b":0.10000000149011612,"a":[1,2.0]}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            let data = UnityPlugin.parse_save(&path, &dir).unwrap();
            assert_eq!(UnityPlugin.write_scope_for(&path, &data), WriteScope::BOTH);
            UnityPlugin.write_save(&path, &data).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_number_that_would_lose_digits_makes_the_save_read_only() {
        let dir = temp_dir("digits");
        let path = dir.join("slot1.json");
        let text = r#"{"coins":123456789012345678901234567890}"#;
        std::fs::write(&path, text).unwrap();
        let data = UnityPlugin.parse_save(&path, &dir).unwrap();
        assert_eq!(UnityPlugin.write_scope_for(&path, &data), WriteScope::NONE);
        let error = UnityPlugin.write_save(&path, &data).unwrap_err();
        assert!(error.to_string().contains("too large"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn xml_is_shown_read_only() {
        let dir = temp_dir("xml");
        let path = dir.join("slot1.xml");
        std::fs::write(&path, "<save><gold>5</gold></save>").unwrap();
        let data = UnityPlugin.parse_save(&path, &dir).unwrap();
        assert_eq!(data.raw, serde_json::json!({"save": {"gold": "5"}}));
        assert_eq!(UnityPlugin.write_scope_for(&path, &data), WriteScope::NONE);
        assert!(UnityPlugin.write_save(&path, &data).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn xml_text_is_complete() {
        let xml =
            "<s>\n <name>Tom &amp; Ann &#33;</name>\n <c><![CDATA[a < b]]></c>\n <e> </e>\n</s>";
        assert_eq!(
            xml_to_json(xml).unwrap(),
            serde_json::json!({"s": {"name": "Tom & Ann !", "c": "a < b", "e": null}})
        );
    }

    #[test]
    fn broken_xml_is_an_error() {
        let error = xml_to_json("<s><gold>5</gold><inv><item>1").unwrap_err();
        assert!(error.to_string().contains("cut off"), "{error}");
        let error = xml_to_json(&"<a>".repeat(100_000)).unwrap_err();
        assert_eq!(error.to_string(), TOO_DEEP);
    }

    #[test]
    fn only_an_encrypted_es3_file_is_called_encrypted() {
        let dir = temp_dir("es3");
        let path = dir.join("slot1.es3");
        for (bytes, encrypted) in [(&b"\xff\xfe\x01"[..], true), (b"{\"gold\": }", false)] {
            std::fs::write(&path, bytes).unwrap();
            let error = UnityPlugin.parse_save(&path, &dir).unwrap_err().to_string();
            assert_eq!(error.contains("encrypted"), encrypted, "{error}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_binary_save_is_found_and_edited() {
        let dir = temp_dir("binary");
        let path = dir.join("slot1.save");
        std::fs::write(&path, include_bytes!("test_save.bin")).unwrap();
        // Another program's file with one of the same extensions.
        std::fs::write(dir.join("other.dat"), b"something else entirely").unwrap();
        assert!(UnityPlugin.detect(&dir));
        assert_eq!(UnityPlugin.list_saves(&dir).unwrap().len(), 1);

        let mut data = UnityPlugin.parse_save(&path, &dir).unwrap();
        assert_eq!(UnityPlugin.write_scope_for(&path, &data), WriteScope::BOTH);
        let mut variables = data.variables.iter_mut().flatten();
        let gold = variables.find(|v| v.name.as_deref() == Some("gold"));
        gold.unwrap().value = serde_json::json!(77);
        UnityPlugin.sections_to_raw(&mut data);
        UnityPlugin.write_save(&path, &data).unwrap();
        let again = UnityPlugin.parse_save(&path, &dir).unwrap();
        assert_eq!(again.raw, data.raw);
        assert_eq!(again.raw["gold"], 77);

        data.raw["gold"] = serde_json::json!("a lot");
        assert!(UnityPlugin.write_save(&path, &data).is_err());
        assert_eq!(UnityPlugin.parse_save(&path, &dir).unwrap().raw, again.raw);
        std::fs::remove_dir_all(&dir).ok();
    }
}
