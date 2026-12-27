use crate::engines::types::*;
use crate::engines::utils::has_extension;
use crate::engines::EnginePlugin;
use crate::error::Result;
use crate::file;
use std::io::{Cursor, Read};
use std::path::Path;

const GVAS_MAGIC: &[u8; 4] = b"GVAS";

pub struct UnrealPlugin;

impl EnginePlugin for UnrealPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "unreal-engine".to_string(),
            name: "Unreal Engine".to_string(),
            icon: "unreal-engine".to_string(),
            supports_debug: false,
            folder_kind: FolderKind::SaveFolder,
            save_extensions: vec!["sav".to_string()],
            description: "Unreal Engine game saves".to_string(),
            save_dir_hint: Some(if cfg!(target_os = "windows") {
                "Select the folder containing your .sav save files.\n\
                 Usually somewhere in AppData."
                    .to_string()
            } else if cfg!(target_os = "macos") {
                "Select the folder containing your .sav save files.\n\
                 Usually in ~/Library/Application Support/Epic/<game>/Saved/SaveGames."
                    .to_string()
            } else {
                "Select the folder containing your .sav save files.\n\
                 Usually inside your Wine prefix under AppData/Local/<game>/Saved/SaveGames."
                    .to_string()
            }),
            pick_mode: "folder".to_string(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        if game_dir.join("Engine").is_dir() {
            return true;
        }
        Self::has_gvas_files(game_dir)
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let entries = std::fs::read_dir(game_dir)
            .map_err(|e| format!("failed to read dir {}: {e}", game_dir.display()))?;

        let mut saves = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if has_extension(&path, "sav") && Self::is_gvas_file(&path) {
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
        // In one go: uesave reads byte by byte.
        let bytes = std::fs::read(save_path)
            .map_err(|e| format!("failed to open {}: {e}", save_path.display()))?;

        let save = uesave::Save::read(&mut bytes.as_slice())
            .map_err(|e| format!("failed to parse GVAS: {e}"))?;

        // Convert full Save to JSON via serde
        let raw = serde_json::to_value(&save)
            .map_err(|e| format!("failed to serialize GVAS to JSON: {e}"))?;

        // Extract top-level properties as variables
        let properties_json = serde_json::to_value(&save.root.properties)
            .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));

        let variables: Vec<Variable> = if let serde_json::Value::Object(map) = &properties_json {
            map.iter()
                .enumerate()
                .map(|(i, (key, val))| Variable {
                    id: i as u32,
                    name: Some(key.clone()),
                    value: val.clone(),
                    group: None,
                })
                .collect()
        } else {
            Vec::new()
        };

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
        // The file must survive being read and written as it is, or an edit
        // would change more than was asked for.
        let original = self.parse_save(save_path, Path::new(""))?;
        if !Self::is_lossless(save_path, &original) {
            return Err("this save has values Prismatic can't write back unchanged".into());
        }
        file::replace(save_path, &Self::to_gvas(&data.raw)?)
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::RAW_ONLY
    }

    fn write_scope_for(&self, save_path: &Path, data: &SaveData) -> WriteScope {
        if Self::is_lossless(save_path, data) {
            self.write_scope()
        } else {
            WriteScope::NONE
        }
    }

    fn resolve_names(&self, _game_dir: &Path) -> Result<NameMap> {
        Ok(NameMap::default())
    }
}

impl UnrealPlugin {
    fn is_gvas_file(path: &Path) -> bool {
        let mut magic = [0; 4];
        std::fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut magic))
            .is_ok_and(|()| magic == *GVAS_MAGIC)
    }

    fn to_gvas(raw: &serde_json::Value) -> Result<Vec<u8>> {
        let save: uesave::Save = serde_json::from_value(raw.clone())
            .map_err(|e| format!("failed to deserialize edited data: {e}"))?;
        let mut buf = Cursor::new(Vec::new());
        save.write(&mut buf)
            .map_err(|e| format!("failed to write GVAS: {e}"))?;
        Ok(buf.into_inner())
    }

    /// Whether `data`, as read from `save_path`, gives the same file again.
    /// JSON has no NaN, for one.
    fn is_lossless(save_path: &Path, data: &SaveData) -> bool {
        match (std::fs::read(save_path), Self::to_gvas(&data.raw)) {
            (Ok(file), Ok(written)) => file == written,
            _ => false,
        }
    }

    fn has_gvas_files(dir: &Path) -> bool {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if has_extension(&path, "sav") && Self::is_gvas_file(&path) {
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
    use crate::engines::EnginePlugin;

    fn fstring(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&((s.len() + 1) as i32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    /// A minimal UE 4.27 GVAS save with an int, a string and a bool
    /// property, built byte by byte.
    fn sample_gvas() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GVAS");
        out.extend_from_slice(&2u32.to_le_bytes()); // save game version
        out.extend_from_slice(&522u32.to_le_bytes()); // UE4 package version
        for v in [4u16, 27, 2] {
            out.extend_from_slice(&v.to_le_bytes()); // engine major/minor/patch
        }
        out.extend_from_slice(&0u32.to_le_bytes()); // engine build
        fstring(&mut out, "++UE4+Release-4.27");
        out.extend_from_slice(&3u32.to_le_bytes()); // custom version format
        out.extend_from_slice(&0u32.to_le_bytes()); // no custom versions
        fstring(&mut out, "/Script/Sample.SampleSave");

        fstring(&mut out, "Gold");
        fstring(&mut out, "IntProperty");
        out.extend_from_slice(&4u64.to_le_bytes());
        out.push(0); // no property guid
        out.extend_from_slice(&1234i32.to_le_bytes());

        fstring(&mut out, "PlayerName");
        fstring(&mut out, "StrProperty");
        out.extend_from_slice(&9u64.to_le_bytes());
        out.push(0);
        fstring(&mut out, "Hero");

        fstring(&mut out, "Visited");
        fstring(&mut out, "BoolProperty");
        out.extend_from_slice(&0u64.to_le_bytes());
        out.push(1); // value
        out.push(0); // no property guid

        fstring(&mut out, "None");
        out.extend_from_slice(&0u32.to_le_bytes()); // trailing bytes
        out
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_unreal_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parse_synthetic_unreal_save() {
        let dir = temp_dir("parse");
        let path = dir.join("slot1.sav");
        std::fs::write(&path, sample_gvas()).unwrap();
        std::fs::write(dir.join("other.sav"), b"not gvas").unwrap();

        let plugin = UnrealPlugin;
        assert!(plugin.detect(&dir));
        let saves = plugin.list_saves(&dir).unwrap();
        assert_eq!(saves.len(), 1, "only GVAS files are listed");

        let vars = plugin.parse_save(&path, &dir).unwrap().variables.unwrap();
        let names: Vec<&str> = vars.iter().filter_map(|v| v.name.as_deref()).collect();
        for expected in ["Gold", "PlayerName", "Visited"] {
            assert!(
                names.iter().any(|n| n.starts_with(expected)),
                "{expected} missing from {names:?}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn roundtrip_unreal_save_is_byte_identical() {
        let original = sample_gvas();
        let save = uesave::Save::read(&mut Cursor::new(&original)).unwrap();
        let json = serde_json::to_value(&save).unwrap();
        let save2: uesave::Save = serde_json::from_value(json).unwrap();
        let mut buf = Cursor::new(Vec::new());
        save2.write(&mut buf).unwrap();
        assert_eq!(buf.into_inner(), original);
    }

    #[test]
    fn plugin_write_round_trip() {
        let dir = temp_dir("write");
        let path = dir.join("slot1.sav");
        std::fs::write(&path, sample_gvas()).unwrap();
        let plugin = UnrealPlugin;
        let data = plugin.parse_save(&path, &dir).unwrap();
        plugin.write_save(&path, &data).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), sample_gvas());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_save_that_cannot_be_kept_exactly_is_read_only() {
        let dir = temp_dir("nan");
        let path = dir.join("slot1.sav");
        std::fs::write(&path, sample_gvas()).unwrap();
        let plugin = UnrealPlugin;
        let data = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(plugin.write_scope_for(&path, &data), WriteScope::RAW_ONLY);

        // The int property as a float that is NaN.
        let mut bytes = Vec::new();
        let sample = sample_gvas();
        let at = |needle: &[u8]| sample.windows(needle.len()).position(|w| w == needle);
        let tag = at(b"IntProperty").unwrap() - 4;
        bytes.extend_from_slice(&sample[..tag]);
        fstring(&mut bytes, "FloatProperty");
        bytes.extend_from_slice(&4u64.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&f32::NAN.to_le_bytes());
        bytes.extend_from_slice(&sample[at(b"PlayerName").unwrap() - 4..]);
        std::fs::write(&path, &bytes).unwrap();
        let data = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(plugin.write_scope_for(&path, &data), WriteScope::NONE);
        assert!(plugin.write_save(&path, &data).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_dir_all(&dir).ok();
    }
}
