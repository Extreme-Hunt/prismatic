//! Round trips of real saves, which can't be in the repository. Point
//! `PRISMATIC_REAL_SAVES` at a folder and run
//! `cargo test -p prismatic-core --test real_saves -- --ignored --nocapture`.
//! The files are copied before anything is written.

use prismatic_core::engines::flash::FlashSolPlugin;
use prismatic_core::engines::renpy::RenpyPlugin;
use prismatic_core::engines::sugarcube::SugarCubePlugin;
use prismatic_core::engines::types::{SaveData, WriteScope};
use prismatic_core::engines::unity::UnityPlugin;
use prismatic_core::engines::unreal_engine::UnrealPlugin;
use prismatic_core::engines::EnginePlugin;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn files_below(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_below(&path, found);
        } else {
            found.push(path);
        }
    }
}

/// Add one to the first whole number in the save.
fn edit(value: &mut Value) -> bool {
    match value {
        Value::Number(n) => match n.as_i64() {
            Some(i) => {
                *value = (i + 1).into();
                true
            }
            None => false,
        },
        Value::Array(items) => items.iter_mut().any(edit),
        Value::Object(map) => map.values_mut().any(edit),
        _ => false,
    }
}

/// What happened to the save at `path`, a copy. Never the save's contents.
fn round_trip(engine: &dyn EnginePlugin, path: &Path) -> &'static str {
    let dir = path.parent().unwrap();
    let Ok(mut data) = engine.parse_save(path, dir) else {
        return "can't be opened";
    };
    let scope = engine.write_scope_for(path, &data);
    if scope == WriteScope::NONE {
        return "read-only";
    }
    let before = fs::read(path).unwrap();
    if scope == WriteScope::BOTH {
        engine.sections_to_raw(&mut data);
    }
    engine.write_save(path, &data).unwrap();
    let same_bytes = fs::read(path).unwrap() == before;
    if engine.parse_save(path, dir).unwrap().raw != data.raw {
        return "CHANGED without an edit";
    }

    if scope == WriteScope::SECTIONS_ONLY {
        let variables = data.variables.as_deref_mut();
        let variables = variables.unwrap_or_default();
        if !variables.iter_mut().any(|v| edit(&mut v.value)) {
            return "nothing to edit";
        }
        if engine.write_save(path, &data).is_err() {
            let kept = fs::read(path).unwrap() == before;
            return if kept {
                "edit refused"
            } else {
                "CHANGED by a refused edit"
            };
        }
        let values = |data: &SaveData| -> Vec<_> {
            let variables = data.variables.iter().flatten();
            variables
                .map(|v| (v.name.clone(), v.value.clone()))
                .collect()
        };
        let written = engine.parse_save(path, dir).unwrap();
        return match values(&written) == values(&data) {
            true => "kept",
            false => "CHANGED more than the edit",
        };
    }

    if !edit(&mut data.raw) {
        return "nothing to edit";
    }
    engine.write_save(path, &data).unwrap();
    if engine.parse_save(path, dir).unwrap().raw != data.raw {
        return "CHANGED more than the edit";
    }
    if same_bytes {
        "kept, to the byte"
    } else {
        "kept"
    }
}

#[test]
#[ignore = "needs a folder of real saves"]
fn real_saves_survive_a_round_trip() {
    let root = std::env::var_os("PRISMATIC_REAL_SAVES").expect("PRISMATIC_REAL_SAVES is set");
    let mut files = Vec::new();
    files_below(Path::new(&root), &mut files);
    let temp = std::env::temp_dir().join(format!("prismatic_real_saves_{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();

    let mut counts: BTreeMap<(String, &str), usize> = BTreeMap::new();
    for file in files {
        let bytes = fs::read(&file).unwrap();
        let engine: &dyn EnginePlugin = match file.extension().and_then(|e| e.to_str()) {
            Some("sol") => &FlashSolPlugin,
            Some("sav") if bytes.starts_with(b"GVAS") => &UnrealPlugin,
            Some("save") if bytes.starts_with(b"PK") => &RenpyPlugin,
            Some("save") if bytes.starts_with(&[0]) => &UnityPlugin,
            Some("save") => &SugarCubePlugin,
            Some("json" | "xml" | "es3") => &UnityPlugin,
            _ => continue,
        };
        let copy = temp.join(file.file_name().unwrap());
        fs::write(&copy, bytes).unwrap();
        let outcome = round_trip(engine, &copy);
        *counts.entry((engine.info().name, outcome)).or_default() += 1;
        fs::remove_file(&copy).ok();
    }
    fs::remove_dir_all(&temp).ok();

    for ((engine, outcome), count) in &counts {
        println!("{engine}: {count} {outcome}");
    }
    assert!(!counts.is_empty(), "no saves found");
    assert!(counts.keys().all(|(_, o)| !o.starts_with("CHANGED")));
}
