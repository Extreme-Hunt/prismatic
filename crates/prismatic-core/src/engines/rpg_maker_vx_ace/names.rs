use crate::engines::types::NameMap;
use crate::error::Result;
use marshal_rs::{Graph, Value};
use std::collections::HashMap;
use std::path::Path;

/// Load name mappings from Data/*.rvdata2 files for display purposes.
pub fn resolve_names(game_dir: &Path) -> Result<NameMap> {
    let data_dir = game_dir.join("Data");
    if !data_dir.exists() {
        return Err("Data directory not found".into());
    }

    let mut map = NameMap::default();

    extract_data_names(&data_dir.join("Actors.rvdata2"), &mut map.actors);
    extract_data_names(&data_dir.join("Classes.rvdata2"), &mut map.classes);
    extract_data_names(&data_dir.join("Items.rvdata2"), &mut map.items);
    extract_data_names(&data_dir.join("Weapons.rvdata2"), &mut map.weapons);
    extract_data_names(&data_dir.join("Armors.rvdata2"), &mut map.armors);
    extract_data_names(&data_dir.join("Skills.rvdata2"), &mut map.skills);

    extract_system_names(&data_dir.join("System.rvdata2"), &mut map);

    Ok(map)
}

/// The Ruby value in a data file. Names are only for showing, so a file that
/// can't be read is skipped.
fn read(path: &Path) -> Option<Value> {
    marshal_rs::load(&std::fs::read(path).ok()?).ok()
}

/// Parse a Data file (e.g., Actors.rvdata2) which is a single Marshal dump
/// containing an Array of RPG::* objects. Index 0 is nil.
/// Each object has `@id` (Int) and `@name` (String).
fn extract_data_names(path: &Path, target: &mut HashMap<u32, String>) {
    let Some(value) = read(path) else { return };
    let graph = Graph::new(&value);
    for item in value.as_array().unwrap_or_default() {
        let item = graph.follow(item);
        let id = graph.field(item, "@id").and_then(Value::as_i64);
        let name = graph.field(item, "@name").and_then(Value::as_str);
        if let (Some(id), Some(name)) = (id, name) {
            target.insert(id as u32, name.to_string());
        }
    }
}

/// Parse System.rvdata2 for variable and switch names.
/// The System object has `@variables` and `@switches` arrays of strings.
/// Index 0 is nil/empty, index 1+ are names (may be empty strings).
fn extract_system_names(path: &Path, map: &mut NameMap) {
    let Some(value) = read(path) else { return };
    let graph = Graph::new(&value);
    for (field, target) in [
        ("@variables", &mut map.variables),
        ("@switches", &mut map.switches),
    ] {
        let names = graph.field(&value, field).and_then(Value::as_array);
        for (i, name) in (0u32..).zip(names.unwrap_or_default()).skip(1) {
            if let Some(name) = graph.follow(name).as_str().filter(|n| !n.is_empty()) {
                target.insert(i, name.to_string());
            }
        }
    }
}
