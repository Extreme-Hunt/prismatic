use crate::error::{format_err, Result};
pub mod crypto;
pub mod reader;
pub mod vardb;

use crate::engines::types::*;
use crate::engines::utils::has_extension;
use crate::engines::EnginePlugin;

// Magic number constants for Wolf RPG Editor save file parsing
pub(crate) const HEADER_SIZE: usize = 20;
pub(crate) const SAVE_MARKER: u8 = 0x19;
pub(crate) const VARDB_TYPE_MULTIPLIER: u32 = 100000;
pub(crate) const VARDB_ENTRY_MULTIPLIER: u32 = 100;
use chrono::Local;
use std::fs;
use std::path::Path;

pub struct WolfRpgEditorPlugin;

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

        let mut walker = reader::FileWalker::new(&buf);

        // Header
        walker.skip(HEADER_SIZE)?; // 20-byte header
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

        // Skip SaveParts 1-5
        reader::skip_save_part_1(&mut walker)?;
        reader::skip_save_part_2(&mut walker)?;
        reader::skip_save_part_3(&mut walker)?;
        reader::skip_save_part_4(&mut walker)?;
        reader::skip_save_part_5(&mut walker)?;

        // Parse VariableDatabase
        let vardb = vardb::VariableDatabase::parse(&mut walker)?;

        // Convert to Variables for the UI
        let variables = vardb_to_variables(&vardb);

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

        let mut walker = reader::FileWalker::new(&buf);

        // Skip header
        walker.skip(HEADER_SIZE)?;
        let marker = walker.read_u8()?;
        if marker != SAVE_MARKER {
            return Err(format_err!(
                "Invalid save: expected 0x19 marker, got 0x{:02X}",
                marker
            ));
        }
        walker.skip_memdata_u16()?; // game name
        let ver = walker.read_u16_le()?;
        walker.set_file_version(ver);

        // Skip SaveParts 1-5
        reader::skip_save_part_1(&mut walker)?;
        reader::skip_save_part_2(&mut walker)?;
        reader::skip_save_part_3(&mut walker)?;
        reader::skip_save_part_4(&mut walker)?;
        reader::skip_save_part_5(&mut walker)?;

        let vardb_start = walker.pos();
        let mut vardb = vardb::VariableDatabase::parse(&mut walker)?;
        let vardb_end = walker.pos();

        // Apply edits from SaveData.variables back into the VarDB structs
        if let Some(ref variables) = data.variables {
            for var in variables {
                let type_idx = (var.id / VARDB_TYPE_MULTIPLIER) as usize;
                let entry_idx =
                    ((var.id % VARDB_TYPE_MULTIPLIER) / VARDB_ENTRY_MULTIPLIER) as usize;
                let field_idx = (var.id % VARDB_ENTRY_MULTIPLIER) as usize;

                if let Some(vtype) = vardb.types.get_mut(type_idx) {
                    if let Some(entry) = vtype.entries.get_mut(entry_idx) {
                        if let Some(field) = entry.fields.get_mut(field_idx) {
                            match field {
                                vardb::VarField::Int(ref mut n) => {
                                    *n = var.value.as_i64().unwrap_or(0) as i32;
                                }
                                vardb::VarField::Str(ref mut bytes) => {
                                    if let Some(s) = var.value.as_str() {
                                        let mut new_bytes = s.as_bytes().to_vec();
                                        new_bytes.push(0); // null terminator
                                        *bytes = new_bytes;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Serialize modified VarDB and splice into the buffer
        let new_vardb = vardb.to_bytes();

        let mut out = Vec::with_capacity(buf.len());
        out.extend_from_slice(&buf[..vardb_start]);
        out.extend_from_slice(&new_vardb);
        out.extend_from_slice(&buf[vardb_end..]);

        // Recompute checksum (stored at byte 0x02, computed over data region)
        out[0x02] = crypto::checksum(&out);

        // Re-encrypt
        crypto::encrypt(&mut out);

        fs::write(save_path, &out).map_err(|e| format!("Failed to write: {e}"))?;
        Ok(())
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::SECTIONS_ONLY
    }

    fn resolve_names(&self, _game_dir: &Path) -> Result<NameMap> {
        Ok(NameMap::default())
    }

    fn apply_debug_patch(&self, game_dir: &Path) -> Result<PatchInfo> {
        // Find Game.exe or GamePro.exe (some Wolf RPG Editor games rename the exe)
        let game_exe_name = if game_dir.join("Game.exe").exists() {
            "Game.exe"
        } else if game_dir.join("GamePro.exe").exists() {
            "GamePro.exe"
        } else {
            "Game.exe"
        };

        if cfg!(target_os = "windows") {
            let lnk_path = game_dir.join("Debug Mode.lnk");
            let game_exe = game_dir.join(game_exe_name);

            let ps_script = format!(
                "$ws = New-Object -ComObject WScript.Shell; \
                 $s = $ws.CreateShortcut('{}'); \
                 $s.TargetPath = '{}'; \
                 $s.Arguments = 'Test_Of_Main Use_Debug_Window'; \
                 $s.WorkingDirectory = '{}'; \
                 $s.Description = 'Wolf RPG Editor debug mode (F9=variables, F3=debug window, F10=pause)'; \
                 $s.Save()",
                lnk_path.to_string_lossy().replace('\'', "''"),
                game_exe.to_string_lossy().replace('\'', "''"),
                game_dir.to_string_lossy().replace('\'', "''"),
            );

            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &ps_script])
                .output()
                .map_err(|e| format!("Failed to run PowerShell: {e}"))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format_err!("Failed to create shortcut: {stderr}"));
            }

            Ok(PatchInfo {
                engine: "wolf-rpg-editor".into(),
                game_dir: game_dir.to_string_lossy().to_string(),
                patches: vec![PatchEntry {
                    file_path: lnk_path.to_string_lossy().to_string(),
                    action: PatchAction::Created,
                    original_hash: None,
                }],
                applied_at: Local::now().to_rfc3339(),
            })
        } else {
            let sh_path = game_dir.join("debug-mode.sh");

            let script = format!(
                "#!/bin/bash\n\
                 cd \"$(dirname \"$0\")\"\n\
                 if ! command -v wine &>/dev/null; then\n\
                     echo \"Error: wine not found. Install Wine or adjust PATH.\" >&2\n\
                     exit 1\n\
                 fi\n\
                 wine {game_exe_name} Test_Of_Main Use_Debug_Window\n"
            );

            fs::write(&sh_path, &script)
                .map_err(|e| format!("Failed to write debug script: {e}"))?;

            // Make script executable on Unix
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&sh_path, fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("Failed to set script permissions: {e}"))?;
            }

            Ok(PatchInfo {
                engine: "wolf-rpg-editor".into(),
                game_dir: game_dir.to_string_lossy().to_string(),
                patches: vec![PatchEntry {
                    file_path: sh_path.to_string_lossy().to_string(),
                    action: PatchAction::Created,
                    original_hash: None,
                }],
                applied_at: Local::now().to_rfc3339(),
            })
        }
    }

    fn debug_patch_status(&self, game_dir: &Path) -> Option<PatchInfo> {
        // apply_debug_patch creates one launcher: a shortcut on Windows, a
        // shell script elsewhere.
        PatchInfo::from_created_files(
            "wolf-rpg-editor",
            game_dir,
            &[
                game_dir.join("Debug Mode.lnk"),
                game_dir.join("debug-mode.sh"),
            ],
        )
    }

    fn revert_debug_patch(&self, _game_dir: &Path, patch: &PatchInfo) -> Result<()> {
        for entry in &patch.patches {
            if let PatchAction::Created = &entry.action {
                let path = Path::new(&entry.file_path);
                if path.exists() {
                    fs::remove_file(path)
                        .map_err(|e| format!("Failed to remove {}: {e}", entry.file_path))?;
                }
            }
        }
        Ok(())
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

fn vardb_to_variables(vardb: &vardb::VariableDatabase) -> Vec<Variable> {
    let mut variables = Vec::new();
    for (ti, vtype) in vardb.types.iter().enumerate() {
        let group = format!("Type {}", ti);
        for (ei, entry) in vtype.entries.iter().enumerate() {
            for (fi, field) in entry.fields.iter().enumerate() {
                let id = (ti as u32) * VARDB_TYPE_MULTIPLIER
                    + (ei as u32) * VARDB_ENTRY_MULTIPLIER
                    + (fi as u32);
                let value = match field {
                    vardb::VarField::Int(n) => serde_json::json!(*n),
                    vardb::VarField::Str(bytes) => {
                        let s = String::from_utf8_lossy(bytes.strip_suffix(&[0]).unwrap_or(bytes));
                        serde_json::json!(s)
                    }
                };
                // Skip zero/empty/default values to reduce noise
                let is_default = match field {
                    vardb::VarField::Int(0) => true,
                    vardb::VarField::Str(b) => b.is_empty() || b == &[0],
                    _ => false,
                };
                if !is_default {
                    variables.push(Variable {
                        id,
                        name: None,
                        value,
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
        // id = type * 100000 + entry * 100 + field; zero and empty are skipped.
        assert_eq!(value(0), Some(serde_json::json!(10)));
        assert_eq!(value(1), Some(serde_json::json!("Hero")));
        assert_eq!(value(2), None);
        assert_eq!(value(100), Some(serde_json::json!(-3)));
        assert_eq!(value(100_000), Some(serde_json::json!(500)));
        assert_eq!(value(200_001), Some(serde_json::json!(2)));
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
            value(100_000),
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
        let mut buf = vec![0u8; HEADER_SIZE];
        // Encryption seeds live in the header.
        buf[0x00] = 0x5A;
        buf[0x03] = 0x21;
        buf[0x09] = 0xC3;
        buf.push(SAVE_MARKER);
        buf.extend_from_slice(&(GAME_NAME.len() as u16).to_le_bytes());
        buf.extend_from_slice(GAME_NAME);
        buf.extend_from_slice(&FILE_VERSION.to_le_bytes());
        buf.resize(buf.len() + SAVE_PARTS_LEN, 0);
        assert_eq!(buf.len(), vardb_offset());
        buf.extend(sample_vardb().to_bytes());
        buf.extend_from_slice(TRAILER);
        buf[0x02] = crypto::checksum(&buf);
        buf
    }

    /// The file as stored on disk.
    pub fn sample_save() -> Vec<u8> {
        let mut buf = sample_save_decrypted();
        crypto::encrypt(&mut buf);
        buf
    }
}
