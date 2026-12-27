use crate::error::{format_err, Result};
use crate::file;
pub mod crypto;
pub mod reader;
mod text;
pub mod vardb;

use crate::engines::launcher::Launcher;
use crate::engines::types::*;
use crate::engines::utils::has_extension;
use crate::engines::EnginePlugin;
use std::fs;
use std::ops::Range;
use std::path::Path;
use text::TextEncoding;

// Magic number constants for Wolf RPG Editor save file parsing
pub(crate) const HEADER_SIZE: usize = 20;
pub(crate) const SAVE_MARKER: u8 = 0x19;
/// A variable's id is `type * 1,000,000 + entry * 100 + field`, the numbering
/// Wolf RPG Editor itself uses for its databases.
pub(crate) const VARDB_TYPE_MULTIPLIER: u32 = 1_000_000;
pub(crate) const VARDB_ENTRY_MULTIPLIER: u32 = 100;

const LAUNCHER: Launcher = Launcher {
    engine: "wolf-rpg-editor",
    // Some Wolf RPG Editor games rename the exe.
    executables: &["Game.exe", "GamePro.exe"],
    arguments: "Test_Of_Main Use_Debug_Window",
    shortcut_description: "Wolf RPG Editor debug mode (F9=variables, F3=debug window, F10=pause)",
};

pub struct WolfRpgEditorPlugin;

/// The part of a decrypted save that Prismatic edits.
struct Database {
    file_version: u16,
    vardb: vardb::VariableDatabase,
    /// Where the variables are in the file.
    place: Range<usize>,
    encoding: TextEncoding,
}

impl Database {
    fn read(buf: &[u8]) -> Result<Self> {
        let mut walker = reader::FileWalker::new(buf);
        walker.skip(HEADER_SIZE)?;
        let marker = walker.read_u8()?;
        if marker != SAVE_MARKER {
            return Err(format_err!(
                "Invalid save: expected 0x19 marker, got 0x{:02X}",
                marker
            ));
        }
        walker.skip_memdata_u16()?; // game name
        let file_version = walker.read_u16_le()?;
        walker.set_file_version(file_version);

        reader::skip_save_part_1(&mut walker)?;
        reader::skip_save_part_2(&mut walker)?;
        reader::skip_save_part_3(&mut walker)?;
        reader::skip_save_part_4(&mut walker)?;
        reader::skip_save_part_5(&mut walker)?;

        let start = walker.pos();
        let vardb = vardb::VariableDatabase::parse(&mut walker)?;
        Ok(Self {
            file_version,
            encoding: TextEncoding::of(file_version, &vardb),
            vardb,
            place: start..walker.pos(),
        })
    }

    fn field_mut(&mut self, id: u32) -> Option<&mut vardb::VarField> {
        let vtype = (id / VARDB_TYPE_MULTIPLIER) as usize;
        let entry = (id % VARDB_TYPE_MULTIPLIER / VARDB_ENTRY_MULTIPLIER) as usize;
        let field = (id % VARDB_ENTRY_MULTIPLIER) as usize;
        let entries = &mut self.vardb.types.get_mut(vtype)?.entries;
        entries.get_mut(entry)?.fields.get_mut(field)
    }

    /// Apply the variables whose value isn't the one that was read. Returns
    /// whether there were any.
    fn apply(&mut self, variables: &[Variable]) -> Result<bool> {
        let encoding = self.encoding;
        let mut changed = false;
        for var in variables {
            let Some(field) = self.field_mut(var.id) else {
                continue;
            };
            if field_value(field, encoding) == var.value {
                continue;
            }
            match field {
                vardb::VarField::Int(n) => {
                    let new = var.value.as_i64().and_then(|n| i32::try_from(n).ok());
                    *n = new.ok_or_else(|| {
                        format_err!(
                            "Variable {} has to be a whole number from {} to {}",
                            var.id,
                            i32::MIN,
                            i32::MAX
                        )
                    })?;
                }
                vardb::VarField::Str(bytes) => {
                    let text = match &var.value {
                        serde_json::Value::String(s) => s.clone(),
                        // Digits typed into a text field.
                        serde_json::Value::Number(n) => n.to_string(),
                        _ => return Err(format_err!("Variable {} has to be text", var.id)),
                    };
                    *bytes = encoding
                        .encode(&text)
                        .map_err(|e| format_err!("Variable {}: {e}", var.id))?;
                }
            }
            changed = true;
        }
        Ok(changed)
    }
}

impl EnginePlugin for WolfRpgEditorPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "wolf-rpg-editor".into(),
            name: "Wolf RPG Editor".into(),
            icon: "wolf-rpg-editor".into(),
            supports_debug: true,
            folder_kind: FolderKind::GameRoot,
            save_extensions: vec!["sav".into()],
            description: "Wolf RPG Editor game saves".into(),
            save_dir_hint: Some(
                "Select the game folder (the one containing Game.exe and Data).\n\
                 Saves are read from the Save folder inside it."
                    .to_string(),
            ),
            pick_mode: "folder".into(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        is_wolf_game(game_dir)
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let save_dir = game_dir.join("Save");
        if !save_dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut saves = Vec::new();
        let entries = save_dir
            .read_dir()
            .map_err(|e| format!("Failed to read Save directory: {}", e))?;

        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();

            // Only include SaveData*.sav files, skip System.sav and others
            if !name.starts_with("SaveData") || !name.ends_with(".sav") {
                continue;
            }

            let meta = fs::metadata(&path).map_err(|e| format!("metadata error: {}", e))?;
            let modified = meta
                .modified()
                .map(crate::engines::utils::format_modified_time)
                .unwrap_or_default();

            saves.push(SaveFile {
                path: path.to_string_lossy().to_string(),
                name,
                modified,
                size: meta.len(),
            });
        }

        saves.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(saves)
    }

    fn parse_save(&self, save_path: &Path, _game_dir: &Path) -> Result<SaveData> {
        let mut buf = fs::read(save_path).map_err(|e| format!("Failed to read: {e}"))?;
        crypto::decrypt(&mut buf);

        let Database {
            file_version,
            vardb,
            encoding,
            ..
        } = Database::read(&buf)?;

        // Convert to Variables for the UI
        let variables = vardb_to_variables(&vardb, encoding);

        // Raw view
        let raw = serde_json::json!({
            "file_version": file_version,
            "vardb_types": vardb.types.len(),
            "total_entries": vardb.types.iter().map(|t| t.entries.len()).sum::<usize>(),
        });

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
        let mut buf = fs::read(save_path).map_err(|e| format!("Failed to read: {e}"))?;
        crypto::decrypt(&mut buf);

        let unsupported = || {
            format_err!(
                "This save holds data that Prismatic can't write back unchanged, \
                 so it was left as it is"
            )
        };
        let mut database = Database::read(&buf)?;
        let place = database.place.clone();
        // A wrong checksum means a damaged save, or a format that only looks
        // like the one this reader knows.
        if crypto::checksum(&buf) != buf[0x02] || database.vardb.to_bytes() != buf[place.clone()] {
            return Err(unsupported());
        }
        if !database.apply(data.variables.as_deref().unwrap_or_default())? {
            return Ok(());
        }

        // Splice the new variables into the file; the rest stays as it is.
        let variables = database.vardb.to_bytes();
        let mut out = [&buf[..place.start], &variables, &buf[place.end..]].concat();
        if !Database::read(&out).is_ok_and(|written| written.vardb == database.vardb) {
            return Err(unsupported());
        }

        // Recompute checksum (stored at byte 0x02, computed over data region)
        out[0x02] = crypto::checksum(&out);

        // Re-encrypt
        crypto::encrypt(&mut out);

        file::replace(save_path, &out)
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::SECTIONS_ONLY
    }

    fn resolve_names(&self, _game_dir: &Path) -> Result<NameMap> {
        Ok(NameMap::default())
    }

    fn apply_debug_patch(&self, game_dir: &Path) -> Result<PatchInfo> {
        LAUNCHER.create(game_dir)
    }

    fn debug_patch_status(&self, game_dir: &Path) -> Option<PatchInfo> {
        LAUNCHER.status(game_dir)
    }

    fn revert_debug_patch(&self, game_dir: &Path, _patch: &PatchInfo) -> Result<()> {
        LAUNCHER.remove(game_dir)
    }
}

/// A Wolf RPG Editor game folder has its data either packed into `.wolf`
/// archives (`Data/*.wolf`, or a single `Data.wolf` next to the exe) or
/// unpacked under `Data/BasicData/` (which holds `Game.dat`). RPG Maker
/// folders, which also have a `Data` folder, are rejected.
fn is_wolf_game(game_dir: &Path) -> bool {
    let data = game_dir.join("Data");
    let has_wolf_archive = data
        .read_dir()
        .map(|entries| entries.flatten().any(|e| has_extension(&e.path(), "wolf")))
        .unwrap_or(false);
    let has_wolf = has_wolf_archive
        || game_dir.join("Data.wolf").is_file()
        || data.join("BasicData").join("Game.dat").is_file();

    let is_rpgmaker =
        data.join("Actors.rvdata2").exists() || game_dir.join("www").join("js").exists();

    has_wolf && !is_rpgmaker
}

fn field_value(field: &vardb::VarField, encoding: TextEncoding) -> serde_json::Value {
    match field {
        vardb::VarField::Int(n) => (*n).into(),
        vardb::VarField::Str(bytes) => encoding.decode(bytes).into(),
    }
}

fn vardb_to_variables(vardb: &vardb::VariableDatabase, encoding: TextEncoding) -> Vec<Variable> {
    // The editor's own limits, which keep the ids apart. A file beyond them
    // is damaged; what doesn't fit isn't shown.
    const MAX_TYPES: usize = (u32::MAX / VARDB_TYPE_MULTIPLIER) as usize;
    const MAX_ENTRIES: usize = (VARDB_TYPE_MULTIPLIER / VARDB_ENTRY_MULTIPLIER) as usize;
    const MAX_FIELDS: usize = VARDB_ENTRY_MULTIPLIER as usize;

    let mut variables = Vec::new();
    for (ti, vtype) in vardb.types.iter().enumerate().take(MAX_TYPES) {
        let group = format!("Type {}", ti);
        for (ei, entry) in vtype.entries.iter().enumerate().take(MAX_ENTRIES) {
            for (fi, field) in entry.fields.iter().enumerate().take(MAX_FIELDS) {
                // Skip zero/empty/default values to reduce noise
                let is_default = match field {
                    vardb::VarField::Int(0) => true,
                    vardb::VarField::Str(b) => b.is_empty() || b == &[0],
                    _ => false,
                };
                if !is_default {
                    variables.push(Variable {
                        id: (ti as u32) * VARDB_TYPE_MULTIPLIER
                            + (ei as u32) * VARDB_ENTRY_MULTIPLIER
                            + (fi as u32),
                        name: None,
                        value: field_value(field, encoding),
                        group: Some(group.clone()),
                    });
                }
            }
        }
    }
    variables
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_game(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_wolf_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Data")).unwrap();
        dir
    }

    #[test]
    fn detect_packed_data_folder() {
        let dir = temp_game("packed");
        assert!(
            !WolfRpgEditorPlugin.detect(&dir),
            "empty Data folder is not Wolf"
        );
        fs::write(dir.join("Data").join("BasicData.WOLF"), b"").unwrap();
        assert!(WolfRpgEditorPlugin.detect(&dir));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detect_single_data_archive_and_unpacked_data() {
        let packed = temp_game("single");
        fs::write(packed.join("Data.wolf"), b"").unwrap();
        assert!(WolfRpgEditorPlugin.detect(&packed));

        let unpacked = temp_game("unpacked");
        fs::create_dir_all(unpacked.join("Data").join("BasicData")).unwrap();
        fs::write(
            unpacked.join("Data").join("BasicData").join("Game.dat"),
            b"",
        )
        .unwrap();
        assert!(WolfRpgEditorPlugin.detect(&unpacked));

        fs::remove_dir_all(&packed).ok();
        fs::remove_dir_all(&unpacked).ok();
    }

    #[test]
    fn detect_rejects_rpg_maker_folders() {
        let dir = temp_game("rpgmaker");
        fs::write(dir.join("Data").join("BasicData.wolf"), b"").unwrap();
        fs::write(dir.join("Data").join("Actors.rvdata2"), b"").unwrap();
        assert!(!WolfRpgEditorPlugin.detect(&dir));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn synthetic_save_parse() {
        let dir = temp_game("parse");
        let save_dir = dir.join("Save");
        fs::create_dir_all(&save_dir).unwrap();
        let path = save_dir.join("SaveData01.sav");
        fs::write(&path, test_support::sample_save()).unwrap();
        fs::write(save_dir.join("System.sav"), b"x").unwrap();

        let plugin = WolfRpgEditorPlugin;
        let saves = plugin.list_saves(&dir).unwrap();
        assert_eq!(saves.len(), 1, "only SaveData*.sav files are saves");

        let data = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(data.raw["file_version"], test_support::FILE_VERSION);
        assert_eq!(data.raw["vardb_types"], 3);
        let vars = data.variables.unwrap();
        let value = |id: u32| vars.iter().find(|v| v.id == id).map(|v| v.value.clone());
        // id = type * 1000000 + entry * 100 + field; zero and empty are skipped.
        assert_eq!(value(0), Some(serde_json::json!(10)));
        assert_eq!(value(1), Some(serde_json::json!("Hero")));
        assert_eq!(value(2), None);
        assert_eq!(value(100), Some(serde_json::json!(-3)));
        assert_eq!(value(1_000_000), Some(serde_json::json!(500)));
        assert_eq!(value(2_000_001), Some(serde_json::json!(2)));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn synthetic_save_write_roundtrip() {
        let dir = temp_game("write");
        let path = dir.join("SaveData01.sav");
        fs::write(&path, test_support::sample_save()).unwrap();
        let plugin = WolfRpgEditorPlugin;

        let original = plugin.parse_save(&path, &dir).unwrap();
        let edits = vec![
            Variable {
                id: 0,
                name: None,
                value: serde_json::json!(12345),
                group: None,
            },
            Variable {
                id: 1,
                name: None,
                value: serde_json::json!("Player"),
                group: None,
            },
        ];
        let modified = SaveData {
            variables: Some(edits),
            ..original
        };
        plugin.write_save(&path, &modified).unwrap();

        let reloaded = plugin.parse_save(&path, &dir).unwrap();
        let vars = reloaded.variables.unwrap();
        let value = |id: u32| vars.iter().find(|v| v.id == id).map(|v| v.value.clone());
        assert_eq!(value(0), Some(serde_json::json!(12345)));
        assert_eq!(value(1), Some(serde_json::json!("Player")));
        assert_eq!(
            value(1_000_000),
            Some(serde_json::json!(500)),
            "other values kept"
        );

        let mut raw = fs::read(&path).unwrap();
        crypto::decrypt(&mut raw);
        assert_eq!(crypto::checksum(&raw), raw[0x02], "checksum updated");
        assert!(
            raw.ends_with(test_support::TRAILER),
            "data after the VarDB kept"
        );
        fs::remove_dir_all(&dir).ok();
    }

    /// Write `database` as a save, let `edit` change the variables the editor
    /// shows, save it and return the file's bytes before and after.
    fn after_edit(
        name: &str,
        database: &vardb::VariableDatabase,
        version: u16,
        edit: impl FnOnce(&mut Vec<Variable>),
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let dir = temp_game(name);
        let path = dir.join("SaveData01.sav");
        let before = test_support::save_with(database, version);
        fs::write(&path, &before).unwrap();
        let mut data = WolfRpgEditorPlugin.parse_save(&path, &dir)?;
        edit(data.variables.as_mut().unwrap());
        let result = WolfRpgEditorPlugin.write_save(&path, &data);
        let after = fs::read(&path).unwrap();
        fs::remove_dir_all(&dir).ok();
        if result.is_err() {
            assert_eq!(after, before, "a refused save is left as it was");
        }
        result.map(|()| (before, after))
    }

    fn database(bytes: &[u8]) -> vardb::VariableDatabase {
        let mut bytes = bytes.to_vec();
        crypto::decrypt(&mut bytes);
        Database::read(&bytes).unwrap().vardb
    }

    fn set(variables: &mut [Variable], id: u32, value: serde_json::Value) {
        variables.iter_mut().find(|v| v.id == id).unwrap().value = value;
    }

    /// One type with a number and a text field.
    fn one_text(text: &[u8]) -> vardb::VariableDatabase {
        use vardb::{VarEntry, VarField, VarType};
        vardb::VariableDatabase {
            unknown_flag: 0,
            types: vec![VarType {
                type_unknown: -1,
                dis: None,
                field_configs: vec![0, 2000],
                entries: vec![VarEntry {
                    fields: vec![VarField::Int(5), VarField::Str(text.to_vec())],
                }],
            }],
        }
    }

    #[test]
    fn shift_jis_text_is_shown_and_kept() {
        // "test" in katakana.
        let old = one_text(b"\x83\x65\x83\x58\x83\x67\0");
        let version = test_support::FILE_VERSION;
        let (before, after) = after_edit("sjis_same", &old, version, |v| {
            assert_eq!(v[1].value, "\u{30c6}\u{30b9}\u{30c8}");
        })
        .unwrap();
        assert!(before == after, "an unedited save stays as it is");

        // Another value changes, the text doesn't.
        let edit = |v: &mut Vec<Variable>| set(v, 0, 6.into());
        let (_, after) = after_edit("sjis_number", &old, version, edit).unwrap();
        let mut expected = old.clone();
        expected.types[0].entries[0].fields[0] = vardb::VarField::Int(6);
        assert_eq!(database(&after), expected);

        let edit = |v: &mut Vec<Variable>| set(v, 1, "\u{30c8}a".into());
        let (_, after) = after_edit("sjis_text", &old, version, edit).unwrap();
        assert_eq!(database(&after), one_text(b"\x83\x67a\0"));

        // An emoji has no place in Shift_JIS.
        let edit = |v: &mut Vec<Variable>| set(v, 1, "\u{1f600}".into());
        let error = after_edit("sjis_emoji", &old, version, edit).unwrap_err();
        assert!(error.to_string().contains("Shift_JIS"), "{error}");
    }

    #[test]
    fn numbers_out_of_range_are_refused() {
        let edit = |v: &mut Vec<Variable>| set(v, 0, 3_000_000_000_i64.into());
        let error = after_edit("range", &one_text(b"a\0"), test_support::FILE_VERSION, edit);
        let error = error.unwrap_err().to_string();
        assert!(error.contains("whole number"), "{error}");
    }

    #[test]
    fn large_types_do_not_share_ids() {
        use vardb::{VarEntry, VarField, VarType};
        let vtype = |values: Vec<i32>| VarType {
            type_unknown: 1,
            dis: None,
            field_configs: vec![0],
            entries: values
                .into_iter()
                .map(|n| VarEntry {
                    fields: vec![VarField::Int(n)],
                })
                .collect(),
        };
        let db = vardb::VariableDatabase {
            unknown_flag: 0,
            types: vec![vtype((1..=3000).collect()), vtype(vec![0, 7])],
        };
        let version = test_support::FILE_VERSION;
        let edit = |v: &mut Vec<Variable>| {
            let ids: std::collections::HashSet<u32> = v.iter().map(|v| v.id).collect();
            assert_eq!(ids.len(), v.len());
            set(v, 1000 * VARDB_ENTRY_MULTIPLIER, (-1).into());
        };
        let (_, after) = after_edit("ids", &db, version, edit).unwrap();
        let mut expected = db.clone();
        expected.types[0].entries[1000].fields[0] = VarField::Int(-1);
        assert!(database(&after) == expected);
    }

    #[test]
    fn debug_mode_starts_the_exe_that_is_there() {
        let dir = temp_game("debug");
        fs::write(dir.join("GamePro.exe"), "").unwrap();
        let patch = WolfRpgEditorPlugin.apply_debug_patch(&dir).unwrap();
        let script = fs::read_to_string(&patch.patches[0].file_path).unwrap();
        assert!(
            script.contains("GamePro.exe\" Test_Of_Main")
                || script.contains("GamePro.exe Test_Of_Main")
        );
        WolfRpgEditorPlugin
            .revert_debug_patch(&dir, &patch)
            .unwrap();
        assert!(WolfRpgEditorPlugin.debug_patch_status(&dir).is_none());
        fs::remove_dir_all(&dir).ok();
    }

    /// Unedited, each save in the folder PRISMATIC_REAL_SAVES has to stay the
    /// same; edited and changed back too.
    #[test]
    #[ignore = "needs a folder with real saves"]
    fn real_saves_survive() {
        let root = std::env::var("PRISMATIC_REAL_SAVES").expect("PRISMATIC_REAL_SAVES");
        let dir = temp_game("real");
        let path = dir.join("SaveData01.sav");
        let mut count = 0;
        for folder in fs::read_dir(Path::new(&root).join("wolf")).unwrap() {
            for file in fs::read_dir(folder.unwrap().path()).unwrap() {
                let before = fs::read(file.unwrap().path()).unwrap();
                fs::write(&path, &before).unwrap();
                let plugin = WolfRpgEditorPlugin;
                let original = plugin.parse_save(&path, &dir).unwrap();
                plugin.write_save(&path, &original).unwrap();
                assert!(fs::read(&path).unwrap() == before);
                let mut edited = original.clone();
                for var in edited.variables.iter_mut().flatten() {
                    var.value = match var.value.as_str() {
                        Some(text) => format!("{text}!").into(),
                        None => 123_456.into(),
                    };
                }
                plugin.write_save(&path, &edited).unwrap();
                if edited.variables.iter().flatten().next().is_some() {
                    assert!(fs::read(&path).unwrap() != before);
                }
                plugin.write_save(&path, &original).unwrap();
                assert!(fs::read(&path).unwrap() == before);
                count += 1;
            }
        }
        fs::remove_dir_all(&dir).ok();
        println!("{count} saves");
        assert!(count > 0);
    }
}

/// Builds synthetic Wolf RPG Editor saves for tests.
#[cfg(test)]
pub(crate) mod test_support {
    use super::{crypto, vardb, HEADER_SIZE, SAVE_MARKER};

    /// File version 0x64: the oldest layout the reader handles, so every
    /// SavePart is a fixed run of fields with all counts zero.
    pub const FILE_VERSION: u16 = 0x64;
    /// Bytes after the VarDB, which writes must leave untouched.
    pub const TRAILER: &[u8] = b"\x01\x02 trailing data \xFE";
    const GAME_NAME: &[u8] = b"Sample";

    /// Zero bytes taken by SaveParts 1-5 at FILE_VERSION (see reader.rs):
    /// part 1 = 56, part 2 = 211, part 3 = 24, part 4 = 82, part 5 = 2.
    const SAVE_PARTS_LEN: usize = 56 + 211 + 24 + 82 + 2;

    pub fn vardb_offset() -> usize {
        HEADER_SIZE + 1 + 2 + GAME_NAME.len() + 2 + SAVE_PARTS_LEN
    }

    pub fn sample_vardb() -> vardb::VariableDatabase {
        use vardb::{VarEntry, VarField, VarType};
        let s = |text: &str| {
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(0);
            VarField::Str(bytes)
        };
        vardb::VariableDatabase {
            unknown_flag: 0,
            types: vec![
                // Explicit field configs: int, string, int.
                VarType {
                    type_unknown: -1,
                    dis: None,
                    field_configs: vec![0, 2000, 0],
                    entries: vec![
                        VarEntry {
                            fields: vec![VarField::Int(10), s("Hero"), VarField::Int(0)],
                        },
                        VarEntry {
                            fields: vec![
                                VarField::Int(-3),
                                VarField::Str(vec![0]),
                                VarField::Int(0),
                            ],
                        },
                    ],
                },
                // type_unknown <= -2 carries an extra value.
                VarType {
                    type_unknown: -2,
                    dis: Some(7),
                    field_configs: vec![0],
                    entries: vec![VarEntry {
                        fields: vec![VarField::Int(500)],
                    }],
                },
                // type_unknown >= 0 means that many int fields.
                VarType {
                    type_unknown: 2,
                    dis: None,
                    field_configs: vec![0, 0],
                    entries: vec![VarEntry {
                        fields: vec![VarField::Int(0), VarField::Int(2)],
                    }],
                },
            ],
        }
    }

    /// The decrypted file: header, marker, game name, version, SaveParts,
    /// VarDB, trailer, with the checksum filled in.
    pub fn sample_save_decrypted() -> Vec<u8> {
        save_with_decrypted(&sample_vardb(), FILE_VERSION)
    }

    fn save_with_decrypted(database: &vardb::VariableDatabase, version: u16) -> Vec<u8> {
        let mut buf = vec![0u8; HEADER_SIZE];
        // Encryption seeds live in the header.
        buf[0x00] = 0x5A;
        buf[0x03] = 0x21;
        buf[0x09] = 0xC3;
        buf.push(SAVE_MARKER);
        buf.extend_from_slice(&(GAME_NAME.len() as u16).to_le_bytes());
        buf.extend_from_slice(GAME_NAME);
        buf.extend_from_slice(&version.to_le_bytes());
        buf.resize(buf.len() + SAVE_PARTS_LEN, 0);
        assert_eq!(buf.len(), vardb_offset());
        buf.extend(database.to_bytes());
        buf.extend_from_slice(TRAILER);
        buf[0x02] = crypto::checksum(&buf);
        buf
    }

    /// A stored file with these variables.
    pub fn save_with(database: &vardb::VariableDatabase, version: u16) -> Vec<u8> {
        let mut buf = save_with_decrypted(database, version);
        crypto::encrypt(&mut buf);
        buf
    }

    /// The file as stored on disk.
    pub fn sample_save() -> Vec<u8> {
        let mut buf = sample_save_decrypted();
        crypto::encrypt(&mut buf);
        buf
    }
}
