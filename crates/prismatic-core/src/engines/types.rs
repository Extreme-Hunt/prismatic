use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveFile {
    pub path: String,
    pub name: String,
    pub modified: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveData {
    pub raw: serde_json::Value,
    pub party: Option<Vec<Character>>,
    pub inventory: Option<Inventory>,
    pub currency: Option<CurrencyInfo>,
    pub variables: Option<Vec<Variable>>,
    pub switches: Option<Vec<Switch>>,
    pub custom_sections: Vec<CustomSection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Character {
    pub id: u32,
    pub name: String,
    pub class_name: Option<String>,
    pub level: u32,
    pub exp: u64,
    pub stats: Vec<Stat>,
    pub equipment: Vec<EquipSlot>,
    pub skills: Vec<NamedId>,
    pub states: Vec<NamedId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stat {
    pub key: String,
    pub label: String,
    pub current: f64,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipSlot {
    pub slot_name: String,
    pub item_id: Option<u32>,
    pub item_name: Option<String>,
    /// "weapon" or "armor" — determines which name list to use
    pub data_class: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inventory {
    pub items: Vec<InventoryItem>,
    pub weapons: Vec<InventoryItem>,
    pub armors: Vec<InventoryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InventoryItem {
    pub id: u32,
    pub name: String,
    pub quantity: u32,
    pub description: Option<String>,
    pub category: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurrencyInfo {
    pub label: String,
    pub amount: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variable {
    pub id: u32,
    pub name: Option<String>,
    pub value: serde_json::Value,
    pub group: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Switch {
    pub id: u32,
    pub name: Option<String>,
    pub value: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamedId {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomSection {
    pub key: String,
    pub label: String,
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NameMap {
    pub actors: HashMap<u32, String>,
    pub classes: HashMap<u32, String>,
    pub items: HashMap<u32, String>,
    pub weapons: HashMap<u32, String>,
    pub armors: HashMap<u32, String>,
    pub skills: HashMap<u32, String>,
    pub variables: HashMap<u32, String>,
    pub switches: HashMap<u32, String>,
    pub custom: HashMap<String, HashMap<u32, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchInfo {
    pub engine: String,
    pub game_dir: String,
    pub patches: Vec<PatchEntry>,
    pub applied_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchEntry {
    pub file_path: String,
    pub action: PatchAction,
    pub original_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PatchAction {
    Created,
    Modified { original: String },
}

/// Which parts of a [`SaveData`] an engine's `write_save` writes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteScope {
    /// Edits to `raw` reach the file.
    pub raw: bool,
    /// Edits to the structured sections (party, inventory, currency,
    /// variables, switches) reach the file.
    pub sections: bool,
}

impl WriteScope {
    pub const RAW_ONLY: Self = Self {
        raw: true,
        sections: false,
    };
    pub const SECTIONS_ONLY: Self = Self {
        raw: false,
        sections: true,
    };
    pub const BOTH: Self = Self {
        raw: true,
        sections: true,
    };
    pub const NONE: Self = Self {
        raw: false,
        sections: false,
    };
}

/// Which folder the user should choose for an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderKind {
    /// The game's install folder; the engine finds the saves inside it.
    GameRoot,
    /// The folder that holds the save files themselves.
    SaveFolder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineInfo {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub supports_debug: bool,
    /// Whether the user picks the game folder or the save folder.
    pub folder_kind: FolderKind,
    /// File extensions (without the dot, lower case) that identify save files.
    pub save_extensions: Vec<String>,
    pub description: String,
    /// Shown when choosing a folder: what to pick and where it usually is.
    pub save_dir_hint: Option<String>,
    /// Pick mode: "folder" (default) opens folder picker, "file" opens file dialog.
    #[serde(default = "default_pick_mode")]
    pub pick_mode: String,
}

fn default_pick_mode() -> String {
    "folder".to_string()
}

impl PatchInfo {
    /// Describe a debug patch made of files the editor created, using each
    /// file's modification time as the time it was applied.
    pub fn from_created_files(
        engine: &str,
        game_dir: &std::path::Path,
        files: &[std::path::PathBuf],
    ) -> Option<Self> {
        let existing: Vec<&std::path::PathBuf> = files.iter().filter(|p| p.is_file()).collect();
        let first = existing.first()?;
        let applied_at = std::fs::metadata(first)
            .and_then(|m| m.modified())
            .map(crate::engines::utils::format_modified_time)
            .unwrap_or_default();
        Some(PatchInfo {
            engine: engine.to_string(),
            game_dir: game_dir.to_string_lossy().to_string(),
            patches: existing
                .iter()
                .map(|p| PatchEntry {
                    file_path: p.to_string_lossy().to_string(),
                    action: PatchAction::Created,
                    original_hash: None,
                })
                .collect(),
            applied_at,
        })
    }
}
