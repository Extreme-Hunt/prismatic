mod lz;
pub mod names;

use crate::engines::types::*;
use crate::engines::utils::has_extension;
use crate::engines::{sync, EnginePlugin};
use crate::error::{format_err, CoreError, Result};
use crate::file;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MZ_EXTENSION: &str = "rmmzsave";
const DATA_KEY: &str = "_data";
const ARRAY_WRAPPER: &str = "@a";
const PARTY_KEY: &str = "party";
const ITEMS_KEY: &str = "_items";
const WEAPONS_KEY: &str = "_weapons";
const ARMORS_KEY: &str = "_armors";
const WEAPON_CLASS: &str = "weapon";
const ARMOR_CLASS: &str = "armor";
/// Non-slot save files (settings and the save index), for MV and MZ alike.
const NON_SLOT_SAVES: &[&str] = &["config", "global"];
const DEBUG_PLUGIN_NAME: &str = "SaveEditorDebug";
const DEBUG_PLUGIN_FILE: &str = "SaveEditorDebug.js";
const DEBUG_PLUGIN_ENTRY: &str = r#"{"name":"SaveEditorDebug","status":true,"description":"Debug mode for Prismatic","parameters":{}}"#;
const PARAM_KEYS: [&str; 8] = ["mhp", "mmp", "atk", "def", "mat", "mdf", "agi", "luk"];
const EQUIP_SLOT_NAMES: &[&str] = &["Weapon", "Shield", "Head", "Body", "Accessory"];

/// Far more than any save unpacks to. Without a limit a small crafted file
/// could use up all memory.
const MAX_UNPACKED: usize = 128 << 20;

pub struct RpgMakerMvPlugin;

/// Unwrap RPG Maker MV's serialized array format.
/// Arrays may be plain JSON arrays OR wrapped as `{"@c": N, "@a": [...]}`.
fn unwrap_array(val: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
    val.as_array()
        .or_else(|| val.get(ARRAY_WRAPPER).and_then(|a| a.as_array()))
}

/// Mutable version of unwrap_array.
fn unwrap_array_mut(val: &mut serde_json::Value) -> Option<&mut Vec<serde_json::Value>> {
    if val.is_array() {
        val.as_array_mut()
    } else {
        val.get_mut(ARRAY_WRAPPER).and_then(|a| a.as_array_mut())
    }
}

impl RpgMakerMvPlugin {
    /// `www/js/plugins` (MV) or `js/plugins` (MZ), if present.
    fn plugins_dir(game_dir: &Path) -> Option<PathBuf> {
        [
            game_dir.join("www").join("js").join("plugins"),
            game_dir.join("js").join("plugins"),
        ]
        .into_iter()
        .find(|d| d.is_dir())
    }

    fn plugins_js_path(game_dir: &Path) -> PathBuf {
        match Self::plugins_dir(game_dir) {
            Some(dir) => dir.with_file_name("plugins.js"),
            None => game_dir.join("js").join("plugins.js"),
        }
    }

    /// Whether the file is the debug plugin this editor writes (its log
    /// message has been the same in every version).
    fn is_debug_plugin(path: &Path) -> bool {
        let message = format!("[{DEBUG_PLUGIN_NAME}] Debug mode enabled");
        fs::read_to_string(path).is_ok_and(|text| text.contains(&message))
    }

    /// `plugins.js` with the debug plugin as the last entry of its list, and
    /// nothing else changed.
    fn add_plugin(list: &str) -> Option<String> {
        let body = list.trim_end().trim_end_matches(';').trim_end();
        let entries = body.strip_suffix(']')?.trim_end();
        let rest = &list[entries.len()..];
        // A comma after the last entry stays the last thing in the list.
        let (before, after) = match entries.chars().last()? {
            '}' => (",", ""),
            ',' => ("", ","),
            _ => ("", ""),
        };
        Some(format!(
            "{entries}{before}\n{DEBUG_PLUGIN_ENTRY}{after}{rest}"
        ))
    }

    fn remove_plugin(list: &str) -> String {
        let list = list
            // As `add_plugin` writes it, and as earlier versions did.
            .replace(&format!("\n{DEBUG_PLUGIN_ENTRY},"), "")
            .replace(&format!(",\n{DEBUG_PLUGIN_ENTRY}"), "")
            .replace(&format!("\n{DEBUG_PLUGIN_ENTRY}"), "")
            .replace(&format!(",{DEBUG_PLUGIN_ENTRY}"), "")
            .replace(&format!("{DEBUG_PLUGIN_ENTRY},"), "")
            .replace(DEBUG_PLUGIN_ENTRY, "");
        // RPG Maker writes the entry its own way when the project is saved
        // there, one per line. A comma left at the end is fine in JavaScript.
        let own_entry = format!("{{\"name\":\"{DEBUG_PLUGIN_NAME}\"");
        list.split_inclusive('\n')
            .filter(|line| !line.trim_start().starts_with(&own_entry))
            .collect()
    }

    /// Find the save directory (www/save/ for MV, save/ for MZ)
    fn find_save_dir(game_dir: &Path) -> Result<PathBuf> {
        let candidates = [game_dir.join("www").join("save"), game_dir.join("save")];
        for candidate in &candidates {
            if candidate.is_dir() {
                return Ok(candidate.clone());
            }
        }
        Err("Could not find save directory".into())
    }

    /// Decode an MV `.rpgsave`: base64 → LZString decompress → JSON
    fn decode_lz(content: &str) -> Result<serde_json::Value> {
        let decompressed = lz::decompress_from_base64(content, MAX_UNPACKED)
            .map_err(|e| format_err!("Failed to LZString decompress save data: {e}"))?;
        let json_str = String::from_utf16(&decompressed)
            .map_err(|e| format!("Failed to convert decompressed data to string: {e}"))?;
        serde_json::from_str(&json_str)
            .map_err(|e| format_err!("Failed to parse decompressed save JSON: {e}"))
    }

    /// Encode an MV `.rpgsave`: JSON → LZString compress → base64
    fn encode_lz(data: &serde_json::Value) -> Result<String> {
        let json_str = serde_json::to_string(data)?;
        let utf16: Vec<u16> = json_str.encode_utf16().collect();
        Ok(lz_str::compress_to_base64(&utf16))
    }

    /// Decode an MZ `.rmmzsave`.
    ///
    /// MZ's StorageManager saves `pako.deflate(json, { to: "string", level: 1 })`:
    /// zlib-compressed UTF-8 JSON held in a "binary string" (one char per
    /// byte, U+0000..=U+00FF), which `fs.writeFileSync` then writes as UTF-8.
    /// Files holding the raw zlib bytes are accepted too.
    fn decode_mz(bytes: &[u8]) -> Result<serde_json::Value> {
        let zlib: Vec<u8> = match std::str::from_utf8(bytes) {
            Ok(text) => text
                .chars()
                .map(|c| u8::try_from(u32::from(c)))
                .collect::<std::result::Result<_, _>>()
                .map_err(|_| format_err!("MZ save is not a zlib binary string"))?,
            Err(_) => bytes.to_vec(),
        };
        let json = Self::inflate(&zlib, MAX_UNPACKED)?;
        serde_json::from_str(&json)
            .map_err(|e| format_err!("Failed to parse decompressed save JSON: {e}"))
    }

    fn inflate(zlib: &[u8], limit: usize) -> Result<String> {
        let mut json = String::new();
        flate2::read::ZlibDecoder::new(zlib)
            .take(limit as u64 + 1)
            .read_to_string(&mut json)
            .map_err(|e| format_err!("Failed to zlib-decompress MZ save: {e}"))?;
        if json.len() > limit {
            return Err(format_err!(
                "The save unpacks to more than {limit} bytes, which no real save does"
            ));
        }
        Ok(json)
    }

    /// Encode an MZ `.rmmzsave` the way MZ does (see [`Self::decode_mz`]).
    fn encode_mz(data: &serde_json::Value) -> Result<Vec<u8>> {
        let json = serde_json::to_string(data)?;
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(1));
        encoder
            .write_all(json.as_bytes())
            .and_then(|_| encoder.finish())
            .map(|zlib| {
                zlib.into_iter()
                    .map(char::from)
                    .collect::<String>()
                    .into_bytes()
            })
            .map_err(|e| format_err!("Failed to zlib-compress MZ save: {e}"))
    }

    fn is_mz_save(path: &Path) -> bool {
        has_extension(path, MZ_EXTENSION)
    }

    /// Decode a save file's bytes, trying the format its extension implies
    /// first and the other format second.
    fn decode_save(path: &Path, bytes: &[u8]) -> Result<serde_json::Value> {
        let lz = || {
            let text = std::str::from_utf8(bytes)
                .map_err(|e| format_err!("Save file is not text: {e}"))?;
            Self::decode_lz(text.trim())
        };
        if Self::is_mz_save(path) {
            Self::decode_mz(bytes).or_else(|e| lz().map_err(|_| e))
        } else {
            lz().or_else(|e| Self::decode_mz(bytes).map_err(|_| e))
        }
    }

    fn encode_save(path: &Path, data: &serde_json::Value) -> Result<Vec<u8>> {
        if Self::is_mz_save(path) {
            Self::encode_mz(data)
        } else {
            Self::encode_lz(data).map(String::into_bytes)
        }
    }

    /// Extract structured data from raw RPG Maker MV save JSON
    #[allow(clippy::type_complexity)]
    fn extract_structured(
        raw: &serde_json::Value,
        name_map: &NameMap,
    ) -> (
        Option<Vec<Character>>,
        Option<Inventory>,
        Option<CurrencyInfo>,
        Option<Vec<Variable>>,
        Option<Vec<Switch>>,
    ) {
        let party = Self::extract_party(raw, name_map);
        let inventory = Self::extract_inventory(raw, name_map);
        let currency = Self::extract_currency(raw);
        let variables = Self::extract_variables(raw, name_map);
        let switches = Self::extract_switches(raw, name_map);
        (party, inventory, currency, variables, switches)
    }

    fn extract_party(raw: &serde_json::Value, names: &NameMap) -> Option<Vec<Character>> {
        let actors = unwrap_array(raw.get("actors")?.get(DATA_KEY)?)?;
        let mut characters = Vec::new();

        for actor_val in actors.iter() {
            if actor_val.is_null() {
                continue;
            }

            if let Some(id) = Self::actor_id(actor_val) {
                characters.push(Self::extract_character(id, actor_val, names));
            }
        }

        if characters.is_empty() {
            None
        } else {
            Some(characters)
        }
    }

    fn actor_id(actor_val: &serde_json::Value) -> Option<u32> {
        let id = actor_val.get("_actorId")?.as_u64()?;
        Some(id as u32)
    }

    /// The key in `_exp` of the actor's class, which has the EXP that counts;
    /// the EXP of other classes is kept for when the actor changes back.
    fn exp_key(actor_val: &serde_json::Value) -> Option<String> {
        if let Some(class) = actor_val.get("_classId").and_then(|v| v.as_u64()) {
            return Some(class.to_string());
        }
        let exp = actor_val.get("_exp")?.as_object()?;
        exp.keys().find(|k| !k.starts_with('@')).cloned()
    }

    fn extract_character(id: u32, actor_val: &serde_json::Value, names: &NameMap) -> Character {
        let name = actor_val
            .get("_name")
            .and_then(|v| v.as_str())
            .or_else(|| names.actors.get(&id).map(|s| s.as_str()))
            .unwrap_or("Unknown")
            .to_string();

        let class_id = actor_val
            .get("_classId")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let class_name = names.classes.get(&class_id).cloned();

        let level = actor_val
            .get("_level")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as u32;

        let exp = Self::exp_key(actor_val)
            .and_then(|key| actor_val.get("_exp")?.get(&key)?.as_u64())
            .unwrap_or(0);

        let hp = actor_val.get("_hp").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let mp = actor_val.get("_mp").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let tp = actor_val.get("_tp").and_then(|v| v.as_f64()).unwrap_or(0.0);

        // Permanent bonuses, which the game adds to the class's stats.
        let param_base = actor_val.get("_paramPlus").and_then(|v| unwrap_array(v));
        let param_labels = [
            "Max HP",
            "Max MP",
            "Attack",
            "Defence",
            "Magic attack",
            "Magic defence",
            "Agility",
            "Luck",
        ];

        let mut stats = vec![
            Stat {
                key: "hp".into(),
                label: "HP".into(),
                current: hp,
                max: None,
            },
            Stat {
                key: "mp".into(),
                label: "MP".into(),
                current: mp,
                max: None,
            },
            Stat {
                key: "tp".into(),
                label: "TP".into(),
                current: tp,
                max: None,
            },
        ];

        if let Some(params) = param_base {
            for (i, param) in params.iter().enumerate() {
                if i < PARAM_KEYS.len() {
                    stats.push(Stat {
                        key: PARAM_KEYS[i].to_string(),
                        label: format!("{} bonus", param_labels[i]),
                        current: param.as_f64().unwrap_or(0.0),
                        max: None,
                    });
                }
            }
        }

        // Equipment
        let mut equipment = Vec::new();
        if let Some(equips) = actor_val.get("_equips").and_then(|v| unwrap_array(v)) {
            for (i, equip) in equips.iter().enumerate() {
                let slot_name = EQUIP_SLOT_NAMES.get(i).unwrap_or(&"Slot").to_string();
                let item_id = equip
                    .get("_itemId")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32);
                let data_class = equip
                    .get("_dataClass")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");

                let item_name = item_id.and_then(|id| {
                    if id == 0 {
                        return None;
                    }
                    match data_class {
                        WEAPON_CLASS => names.weapons.get(&id),
                        ARMOR_CLASS => names.armors.get(&id),
                        _ => None,
                    }
                    .cloned()
                });

                // Default data_class based on slot if empty
                let data_class_str = if data_class.is_empty() {
                    if i == 0 {
                        WEAPON_CLASS
                    } else {
                        ARMOR_CLASS
                    }
                } else {
                    data_class
                };

                equipment.push(EquipSlot {
                    slot_name,
                    item_id: item_id.filter(|&id| id != 0),
                    item_name,
                    data_class: data_class_str.to_string(),
                });
            }
        }

        // Skills
        let skills = actor_val
            .get("_skills")
            .and_then(|v| unwrap_array(v))
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64())
                    .map(|id| {
                        let id = id as u32;
                        NamedId {
                            id,
                            name: names
                                .skills
                                .get(&id)
                                .cloned()
                                .unwrap_or_else(|| format!("Skill #{id}")),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        Character {
            id,
            name,
            class_name,
            level,
            exp,
            stats,
            equipment,
            skills,
            states: Vec::new(),
        }
    }

    /// The quantity of an inventory entry, if it is one: the game's own
    /// bookkeeping (`@c`) and unusual values are left alone.
    fn quantity(id: &str, value: &serde_json::Value) -> Option<(u32, u32)> {
        Some((id.parse().ok()?, u32::try_from(value.as_u64()?).ok()?))
    }

    fn extract_inventory(raw: &serde_json::Value, names: &NameMap) -> Option<Inventory> {
        let party = raw.get(PARTY_KEY)?;

        let extract_items =
            |key: &str, name_map: &std::collections::HashMap<u32, String>| -> Vec<InventoryItem> {
                party
                    .get(key)
                    .and_then(|v| v.as_object())
                    .map(|obj| {
                        obj.iter()
                            .filter_map(|(id_str, qty)| {
                                let (id, quantity) = Self::quantity(id_str, qty)?;
                                if quantity == 0 {
                                    return None;
                                }
                                Some(InventoryItem {
                                    id,
                                    name: name_map
                                        .get(&id)
                                        .cloned()
                                        .unwrap_or_else(|| format!("#{id}")),
                                    quantity,
                                    description: None,
                                    category: None,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            };

        let items = extract_items(ITEMS_KEY, &names.items);
        let weapons = extract_items(WEAPONS_KEY, &names.weapons);
        let armors = extract_items(ARMORS_KEY, &names.armors);

        if items.is_empty() && weapons.is_empty() && armors.is_empty() {
            None
        } else {
            Some(Inventory {
                items,
                weapons,
                armors,
            })
        }
    }

    fn extract_currency(raw: &serde_json::Value) -> Option<CurrencyInfo> {
        let gold = raw.get(PARTY_KEY)?.get("_gold")?.as_i64()?;
        Some(CurrencyInfo {
            label: "Gold".into(),
            amount: gold,
        })
    }

    fn extract_variables(raw: &serde_json::Value, names: &NameMap) -> Option<Vec<Variable>> {
        let data = unwrap_array(raw.get("variables")?.get(DATA_KEY)?)?;
        let mut vars = Vec::new();

        for (i, val) in data.iter().enumerate() {
            if i == 0 {
                continue; // index 0 is unused
            }
            // Skip default/zero values to reduce noise
            let is_default =
                val.is_null() || (val.as_i64() == Some(0)) || (val.as_f64() == Some(0.0));
            let has_name = names.variables.contains_key(&(i as u32));

            if !is_default || has_name {
                vars.push(Variable {
                    id: i as u32,
                    name: names.variables.get(&(i as u32)).cloned(),
                    value: val.clone(),
                    group: None,
                });
            }
        }

        if vars.is_empty() {
            None
        } else {
            Some(vars)
        }
    }

    fn extract_switches(raw: &serde_json::Value, names: &NameMap) -> Option<Vec<Switch>> {
        let data = unwrap_array(raw.get("switches")?.get(DATA_KEY)?)?;
        let mut switches = Vec::new();

        for (i, val) in data.iter().enumerate() {
            if i == 0 {
                continue;
            }
            let value = val.as_bool().unwrap_or(false);
            let has_name = names.switches.contains_key(&(i as u32));

            if value || has_name {
                switches.push(Switch {
                    id: i as u32,
                    name: names.switches.get(&(i as u32)).cloned(),
                    value,
                });
            }
        }

        if switches.is_empty() {
            None
        } else {
            Some(switches)
        }
    }

    /// Apply structured edits back to the raw JSON. Only values that differ
    /// from what the save has are written: the sections simplify what they
    /// show, and that must not reach values nobody edited.
    fn apply_edits(raw: &mut serde_json::Value, data: &SaveData) {
        // Apply currency
        if let (Some(new), Some(current)) = (&data.currency, Self::extract_currency(raw)) {
            if new.amount != current.amount {
                raw[PARTY_KEY]["_gold"] = serde_json::json!(new.amount);
            }
        }

        // Apply variables
        if let Some(slots) = Self::data_list_mut(raw, "variables") {
            for var in data.variables.iter().flatten() {
                if let Some(slot) = slots.get_mut(var.id as usize) {
                    if *slot != var.value {
                        *slot = var.value.clone();
                    }
                }
            }
        }

        // Apply switches
        if let Some(slots) = Self::data_list_mut(raw, "switches") {
            for sw in data.switches.iter().flatten() {
                if let Some(slot) = slots.get_mut(sw.id as usize) {
                    // An unset switch is null, which shows as off.
                    if slot.as_bool().unwrap_or(false) != sw.value {
                        *slot = serde_json::json!(sw.value);
                    }
                }
            }
        }

        // Apply inventory
        let party = raw.get_mut(PARTY_KEY).and_then(|p| p.as_object_mut());
        if let (Some(inventory), Some(party)) = (&data.inventory, party) {
            for (key, items) in [
                (ITEMS_KEY, &inventory.items),
                (WEAPONS_KEY, &inventory.weapons),
                (ARMORS_KEY, &inventory.armors),
            ] {
                Self::apply_quantities(party, key, items);
            }
        }

        // Apply party/actor edits
        if let Some(actors) = Self::data_list_mut(raw, "actors") {
            for character in data.party.iter().flatten() {
                let mut actors = actors.iter_mut();
                if let Some(actor) = actors.find(|a| Self::actor_id(a) == Some(character.id)) {
                    Self::apply_character(actor, character);
                }
            }
        }
    }

    /// The list in `variables`, `switches` or `actors`.
    fn data_list_mut<'a>(
        raw: &'a mut serde_json::Value,
        key: &str,
    ) -> Option<&'a mut Vec<serde_json::Value>> {
        unwrap_array_mut(raw.get_mut(key)?.get_mut(DATA_KEY)?)
    }

    fn apply_quantities(
        party: &mut serde_json::Map<String, serde_json::Value>,
        key: &str,
        items: &[InventoryItem],
    ) {
        if !party.contains_key(key) && items.iter().any(|item| item.quantity > 0) {
            party.insert(key.to_string(), serde_json::json!({}));
        }
        let Some(current) = party.get_mut(key).and_then(|v| v.as_object_mut()) else {
            return;
        };
        // An added item that was undone is no longer in the list.
        current.retain(|id, value| match Self::quantity(id, value) {
            Some((id, quantity)) => quantity == 0 || items.iter().any(|item| item.id == id),
            None => true,
        });
        for item in items {
            let id = item.id.to_string();
            let quantity = current.get(&id).and_then(|v| Self::quantity(&id, v));
            if quantity.map_or(0, |q| q.1) == item.quantity {
                continue;
            }
            // The game removes an item when none are left.
            if item.quantity == 0 {
                current.shift_remove(&id);
            } else {
                current.insert(id, serde_json::json!(item.quantity));
            }
        }
    }

    fn apply_character(actor: &mut serde_json::Value, new: &Character) {
        let current = Self::extract_character(new.id, actor, &NameMap::default());
        // Without a name of its own, the actor shows the one from the game's
        // data.
        let has_name = actor.get("_name").is_some_and(|v| v.is_string());
        if has_name && current.name != new.name {
            actor["_name"] = serde_json::json!(new.name);
        }
        if current.level != new.level {
            actor["_level"] = serde_json::json!(new.level);
        }
        if current.exp != new.exp {
            if let Some(key) = Self::exp_key(actor) {
                if let Some(exp) = actor.get_mut("_exp").and_then(|v| v.as_object_mut()) {
                    exp.insert(key, serde_json::json!(new.exp));
                }
            }
        }

        for stat in &new.stats {
            let old = current.stats.iter().find(|s| s.key == stat.key);
            if old.is_none_or(|old| old.current == stat.current) {
                continue;
            }
            match stat.key.as_str() {
                "hp" => actor["_hp"] = sync::number(stat.current),
                "mp" => actor["_mp"] = sync::number(stat.current),
                "tp" => actor["_tp"] = sync::number(stat.current),
                key => {
                    let bonuses = actor.get_mut("_paramPlus").and_then(unwrap_array_mut);
                    let index = PARAM_KEYS.iter().position(|k| *k == key);
                    if let (Some(bonuses), Some(index)) = (bonuses, index) {
                        if let Some(slot) = bonuses.get_mut(index) {
                            *slot = sync::number(stat.current);
                        }
                    }
                }
            }
        }

        let Some(slots) = actor.get_mut("_equips").and_then(unwrap_array_mut) else {
            return;
        };
        for ((slot, old), new) in slots.iter_mut().zip(&current.equipment).zip(&new.equipment) {
            let item_id = new.item_id.unwrap_or(0);
            if old.item_id.unwrap_or(0) == item_id {
                continue;
            }
            // A slot nothing was ever in can be null; the game expects one of
            // its own objects in the others.
            if !slot.is_object() {
                *slot = serde_json::json!({"@": "Game_Item"});
            }
            slot["_dataClass"] = match item_id {
                0 => "".into(),
                _ => new.data_class.as_str().into(),
            };
            slot["_itemId"] = item_id.into();
        }
    }
}

impl EnginePlugin for RpgMakerMvPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "rpg-maker-mv".into(),
            name: "RPG Maker MV/MZ".into(),
            icon: "rpg-maker-mv".into(),
            supports_debug: true,
            folder_kind: FolderKind::GameRoot,
            save_extensions: vec!["rpgsave".into(), "rmmzsave".into()],
            description: "RPG Maker MV and MZ game saves".into(),
            save_dir_hint: Some(
                "Select the game folder (the one containing Game.exe).\n\
                 Saves are read from www/save (MV) or save (MZ) inside it."
                    .to_string(),
            ),
            pick_mode: "folder".into(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        // MV: www/js/rpg_managers.js
        // MZ: js/rmmz_managers.js
        game_dir
            .join("www")
            .join("js")
            .join("rpg_managers.js")
            .exists()
            || game_dir.join("js").join("rmmz_managers.js").exists()
            || game_dir
                .join("www")
                .join("js")
                .join("rmmz_managers.js")
                .exists()
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let save_dir = Self::find_save_dir(game_dir)?;
        let mut saves = Vec::new();

        let entries =
            fs::read_dir(&save_dir).map_err(|e| format!("Failed to read save directory: {e}"))?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read entry: {e}"))?;
            let path = entry.path();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();

            if name.ends_with(".rpgsave") || name.ends_with(".rmmzsave") {
                // Skip config saves
                if NON_SLOT_SAVES.contains(&name.split('.').next().unwrap_or_default()) {
                    continue;
                }

                let meta = entry
                    .metadata()
                    .map_err(|e| format!("Failed to get metadata: {e}"))?;
                let modified = meta
                    .modified()
                    .ok()
                    .map(crate::engines::utils::format_modified_time)
                    .unwrap_or_default();

                saves.push(SaveFile {
                    path: path.to_string_lossy().to_string(),
                    name: name.replace(".rpgsave", "").replace(".rmmzsave", ""),
                    modified,
                    size: meta.len(),
                });
            }
        }

        saves.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(saves)
    }

    fn parse_save(&self, save_path: &Path, game_dir: &Path) -> Result<SaveData> {
        let bytes =
            fs::read(save_path).map_err(|e| CoreError::io("Failed to read", save_path, e))?;
        let raw = Self::decode_save(save_path, &bytes)?;
        let name_map = self.resolve_names(game_dir).unwrap_or_default();
        let (party, inventory, currency, variables, switches) =
            Self::extract_structured(&raw, &name_map);

        Ok(SaveData {
            raw,
            party,
            inventory,
            currency,
            variables,
            switches,
            custom_sections: Vec::new(),
        })
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        let mut raw = data.raw.clone();
        Self::apply_edits(&mut raw, data);

        let encoded = Self::encode_save(save_path, &raw)?;
        file::replace(save_path, encoded.as_ref())
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::BOTH
    }

    fn sections_to_raw(&self, data: &mut SaveData) {
        let mut raw = std::mem::take(&mut data.raw);
        Self::apply_edits(&mut raw, data);
        data.raw = raw;
    }

    fn raw_to_sections(&self, data: &mut SaveData, names: &NameMap) {
        let (party, inventory, currency, variables, switches) =
            Self::extract_structured(&data.raw, names);
        if currency.is_some() {
            data.currency = currency;
        }
        if let Some(fresh) = party {
            match &mut data.party {
                Some(existing) => sync::merge_list(existing, fresh, |c| c.id, |_| {}),
                None => data.party = Some(fresh),
            }
        }
        if let Some(fresh) = inventory {
            match &mut data.inventory {
                Some(existing) => {
                    let gone = |item: &mut InventoryItem| item.quantity = 0;
                    sync::merge_list(&mut existing.items, fresh.items, |i| i.id, gone);
                    sync::merge_list(&mut existing.weapons, fresh.weapons, |i| i.id, gone);
                    sync::merge_list(&mut existing.armors, fresh.armors, |i| i.id, gone);
                }
                None => data.inventory = Some(fresh),
            }
        } else if let Some(existing) = &mut data.inventory {
            for list in [
                &mut existing.items,
                &mut existing.weapons,
                &mut existing.armors,
            ] {
                list.iter_mut().for_each(|i| i.quantity = 0);
            }
        }
        let raw_list = |key: &str| -> Vec<serde_json::Value> {
            data.raw
                .get(key)
                .and_then(|v| v.get(DATA_KEY))
                .and_then(unwrap_array)
                .cloned()
                .unwrap_or_default()
        };
        let var_data = raw_list("variables");
        let sw_data = raw_list("switches");
        if let Some(fresh) = variables {
            match &mut data.variables {
                Some(existing) => sync::merge_list(
                    existing,
                    fresh,
                    |v| v.id,
                    |v| {
                        v.value = var_data
                            .get(v.id as usize)
                            .cloned()
                            .unwrap_or(serde_json::Value::Null)
                    },
                ),
                None => data.variables = Some(fresh),
            }
        } else if let Some(existing) = &mut data.variables {
            for v in existing {
                v.value = var_data
                    .get(v.id as usize)
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
            }
        }
        let switch_value = |id: u32| {
            sw_data
                .get(id as usize)
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        };
        match (switches, &mut data.switches) {
            (Some(fresh), Some(existing)) => {
                sync::merge_list(existing, fresh, |s| s.id, |s| s.value = switch_value(s.id))
            }
            (Some(fresh), None) => data.switches = Some(fresh),
            (None, Some(existing)) => existing
                .iter_mut()
                .for_each(|s| s.value = switch_value(s.id)),
            (None, None) => {}
        }
    }

    fn resolve_names(&self, game_dir: &Path) -> Result<NameMap> {
        names::resolve_names(game_dir)
    }

    fn apply_debug_patch(&self, game_dir: &Path) -> Result<PatchInfo> {
        let plugins_dir = Self::plugins_dir(game_dir).ok_or("Could not find plugins directory")?;
        let plugin_path = plugins_dir.join(DEBUG_PLUGIN_FILE);
        if plugin_path.exists() && !Self::is_debug_plugin(&plugin_path) {
            return Err(format_err!(
                "The game already has a {DEBUG_PLUGIN_FILE} that Prismatic didn't make"
            ));
        }

        // The game loads the plugins in this list.
        let list_path = Self::plugins_js_path(game_dir);
        let list = fs::read_to_string(&list_path)
            .map_err(|e| CoreError::io("Failed to read", &list_path, e))?;
        let new_list = if list.contains(DEBUG_PLUGIN_NAME) {
            list
        } else {
            Self::add_plugin(&list).ok_or_else(|| {
                format_err!(
                    "{} isn't a plugin list Prismatic knows",
                    list_path.display()
                )
            })?
        };

        // Write the debug plugin
        let plugin_content = r#"/*:
 * @plugindesc Enable debug mode for Prismatic
 * @author Extreme-Hunt
 *
 * @help Enables F9 (switch/variable editor) and F8 (console) in-game.
 * Remove this plugin to disable debug mode.
 */
(function() {
    // Enable F9 debug menu
    var _orig_isPlaytest = Utils.isOptionValid;
    Utils.isOptionValid = function(name) {
        if (name === 'test') return true;
        return _orig_isPlaytest.call(this, name);
    };

    // Also enable via the newer method if available
    if (typeof Utils.isNwjs === 'function') {
        var _Scene_Map_update = Scene_Map.prototype.update;
        Scene_Map.prototype.update = function() {
            _Scene_Map_update.call(this);
            if (Input.isTriggered('debug')) {
                SceneManager.push(Scene_Debug);
            }
        };
    }

    console.log('[SaveEditorDebug] Debug mode enabled. Press F9 for variable editor.');
})();
"#;

        // The plugin before the list, as the game stops at a listed plugin
        // that isn't there.
        file::replace(&plugin_path, plugin_content.as_bytes())?;
        if let Err(e) = file::replace(&list_path, new_list.as_bytes()) {
            fs::remove_file(&plugin_path).ok();
            return Err(e);
        }

        self.debug_patch_status(game_dir)
            .ok_or_else(|| "Failed to add the debug plugin".into())
    }

    fn debug_patch_status(&self, game_dir: &Path) -> Option<PatchInfo> {
        let plugin = Self::plugins_dir(game_dir)?.join(DEBUG_PLUGIN_FILE);
        if Self::is_debug_plugin(&plugin) {
            return PatchInfo::from_created_files("rpg-maker-mv", game_dir, &[plugin]);
        }
        // A plugin of that name from someone else.
        if plugin.exists() {
            return None;
        }
        // The plugin file is gone but plugins.js still loads it: reverting
        // cleans that up.
        let registered = fs::read_to_string(Self::plugins_js_path(game_dir))
            .is_ok_and(|c| c.contains(DEBUG_PLUGIN_NAME));
        registered.then(|| PatchInfo {
            engine: "rpg-maker-mv".into(),
            game_dir: game_dir.to_string_lossy().to_string(),
            patches: Vec::new(),
            applied_at: String::new(),
        })
    }

    fn revert_debug_patch(&self, game_dir: &Path, _patch: &PatchInfo) -> Result<()> {
        // First the list, then the plugin: the game stops at a listed plugin
        // that isn't there.
        let list_path = Self::plugins_js_path(game_dir);
        if list_path.exists() {
            let list = fs::read_to_string(&list_path)
                .map_err(|e| CoreError::io("Failed to read", &list_path, e))?;
            if list.contains(DEBUG_PLUGIN_NAME) {
                let new_list = Self::remove_plugin(&list);
                if new_list.contains(DEBUG_PLUGIN_NAME) {
                    return Err(format_err!(
                        "Couldn't find where {} lists {DEBUG_PLUGIN_NAME}. \
                         Turn the plugin off in it by hand",
                        list_path.display()
                    ));
                }
                file::replace(&list_path, new_list.as_bytes())?;
            }
        }
        if let Some(plugin) = Self::plugins_dir(game_dir).map(|d| d.join(DEBUG_PLUGIN_FILE)) {
            if Self::is_debug_plugin(&plugin) {
                fs::remove_file(&plugin)
                    .map_err(|e| CoreError::io("Failed to remove", &plugin, e))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("prismatic_mv_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_save() -> serde_json::Value {
        serde_json::json!({
            "system": {"_saveCount": 3, "_versionId": 1},
            "party": {"_gold": 1234, "_items": {"1": 5}, "_weapons": {}, "_armors": {}},
            "actors": {"_data": {"@c": 2, "@a": [null, {"_actorId": 1, "_name": "Hero", "_level": 7}]}},
            "variables": {"_data": {"@a": [null, 42, "text \u{e9}\u{4e16}"]}},
            "switches": {"_data": {"@a": [null, true, false]}}
        })
    }

    fn data_from(raw: serde_json::Value) -> SaveData {
        let names = NameMap::default();
        let (party, inventory, currency, variables, switches) =
            RpgMakerMvPlugin::extract_structured(&raw, &names);
        SaveData {
            raw,
            party,
            inventory,
            currency,
            variables,
            switches,
            custom_sections: Vec::new(),
        }
    }

    #[test]
    fn sections_and_raw_stay_in_step() {
        let plugin = RpgMakerMvPlugin;
        let mut raw = sample_save();
        raw["actors"]["_data"]["@a"][1]["_exp"] = serde_json::json!({"1": 300});
        raw["actors"]["_data"]["@a"][1]["_hp"] = serde_json::json!(120);
        let mut data = data_from(raw);

        // Section edits reach raw; whole numbers stay integers.
        data.currency.as_mut().unwrap().amount = 50;
        data.party.as_mut().unwrap()[0].exp = 999;
        plugin.sections_to_raw(&mut data);
        assert_eq!(data.raw["party"]["_gold"], serde_json::json!(50));
        let actor = &data.raw["actors"]["_data"]["@a"][1];
        assert_eq!(actor["_exp"]["1"], serde_json::json!(999));
        assert_eq!(actor["_hp"], serde_json::json!(120));

        // Raw edits reach the sections without moving entries.
        data.raw["party"]["_items"] = serde_json::json!({"2": 3});
        data.raw["variables"]["_data"]["@a"][1] = serde_json::json!(0);
        data.raw["switches"]["_data"]["@a"][2] = serde_json::json!(true);
        plugin.raw_to_sections(&mut data, &NameMap::default());
        let items = &data.inventory.as_ref().unwrap().items;
        assert_eq!((items[0].id, items[0].quantity), (1, 0));
        assert_eq!((items[1].id, items[1].quantity), (2, 3));
        let vars = data.variables.as_ref().unwrap();
        assert_eq!((vars[0].id, &vars[0].value), (1, &serde_json::json!(0)));
        let switches = data.switches.as_ref().unwrap();
        assert_eq!(
            switches.iter().map(|s| (s.id, s.value)).collect::<Vec<_>>(),
            [(1, true), (2, true)]
        );
    }

    #[test]
    fn mz_encode_matches_mz_storage_format() {
        let bytes = RpgMakerMvPlugin::encode_mz(&sample_save()).unwrap();
        // The file is UTF-8 text in which every char is one zlib byte.
        let text = std::str::from_utf8(&bytes).unwrap();
        let zlib: Vec<u8> = text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect();
        // zlib header for level 1 (as pako writes it): 0x78 0x01.
        assert_eq!(&zlib[..2], &[0x78, 0x01]);
        let mut json = String::new();
        flate2::read::ZlibDecoder::new(zlib.as_slice())
            .read_to_string(&mut json)
            .unwrap();
        // Key order is preserved.
        assert!(json.starts_with(r#"{"system":"#), "{json}");
    }

    #[test]
    fn mz_save_round_trips_through_parse_and_write() {
        let dir = temp_dir("mz_roundtrip");
        let path = dir.join("file1.rmmzsave");
        fs::write(&path, RpgMakerMvPlugin::encode_mz(&sample_save()).unwrap()).unwrap();

        let plugin = RpgMakerMvPlugin;
        let mut data = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(data.raw, sample_save());
        assert_eq!(data.currency.as_ref().unwrap().amount, 1234);
        assert_eq!(data.party.as_ref().unwrap()[0].name, "Hero");

        data.currency.as_mut().unwrap().amount = 99999;
        plugin.write_save(&path, &data).unwrap();
        let reloaded = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(reloaded.currency.unwrap().amount, 99999);
        assert_eq!(reloaded.raw["variables"], sample_save()["variables"]);

        // Written in MZ format, not LZString.
        let written = fs::read(&path).unwrap();
        assert!(RpgMakerMvPlugin::decode_mz(&written).is_ok());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn mz_decoder_accepts_raw_zlib_bytes() {
        let json = serde_json::to_string(&sample_save()).unwrap();
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(1));
        encoder.write_all(json.as_bytes()).unwrap();
        let raw = encoder.finish().unwrap();
        assert_eq!(RpgMakerMvPlugin::decode_mz(&raw).unwrap(), sample_save());
    }

    #[test]
    fn mv_save_round_trips_through_lzstring() {
        let dir = temp_dir("mv_roundtrip");
        let path = dir.join("file1.rpgsave");
        fs::write(&path, RpgMakerMvPlugin::encode_lz(&sample_save()).unwrap()).unwrap();
        let plugin = RpgMakerMvPlugin;
        let data = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(data.raw, sample_save());
        plugin.write_save(&path, &data).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let written = RpgMakerMvPlugin::decode_lz(&text).unwrap();
        // Untouched sections survive unchanged (structured edits may add
        // actor fields such as _hp).
        for key in ["system", "party", "variables", "switches"] {
            assert_eq!(written[key], sample_save()[key], "{key}");
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn debug_patch_state_comes_from_disk() {
        let game = temp_dir("debug_patch");
        let js = game.join("www").join("js");
        fs::create_dir_all(js.join("plugins")).unwrap();
        fs::write(js.join("rpg_managers.js"), "").unwrap();
        let original = "var $plugins =\n[\n{\"name\":\"Other\",\"status\":true}\n];\n";
        fs::write(js.join("plugins.js"), original).unwrap();

        let plugin = RpgMakerMvPlugin;
        assert!(plugin.debug_patch_status(&game).is_none());

        plugin.apply_debug_patch(&game).unwrap();
        // A fresh plugin instance (as after a restart) sees the patch.
        let status = RpgMakerMvPlugin
            .debug_patch_status(&game)
            .expect("patch applied");
        assert_eq!(status.patches.len(), 1);
        assert!(!status.applied_at.is_empty());

        plugin.revert_debug_patch(&game, &status).unwrap();
        assert!(plugin.debug_patch_status(&game).is_none());
        let restored = fs::read_to_string(js.join("plugins.js")).unwrap();
        assert_eq!(restored, original);
        fs::remove_dir_all(&game).ok();
    }

    #[test]
    fn mz_list_saves_skips_config_and_global() {
        let game = temp_dir("mz_list");
        fs::create_dir_all(game.join("js")).unwrap();
        fs::write(game.join("js").join("rmmz_managers.js"), "").unwrap();
        fs::create_dir_all(game.join("save")).unwrap();
        for name in [
            "file1.rmmzsave",
            "global.rmmzsave",
            "config.rmmzsave",
            "notes.txt",
        ] {
            fs::write(game.join("save").join(name), "x").unwrap();
        }

        let plugin = RpgMakerMvPlugin;
        assert!(plugin.detect(&game));
        let saves = plugin.list_saves(&game).unwrap();
        let names: Vec<&str> = saves.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["file1"]);
        fs::remove_dir_all(&game).ok();
    }

    /// Values as real saves have them that the sections show differently.
    fn unusual_save() -> serde_json::Value {
        serde_json::json!({
            "party": {
                "_gold": 5,
                "_items": {"1": 2, "3": 0, "7": -1, "9": 1.5, "@c": 11},
                "_weapons": {"@c": 12},
                "_armors": {"2": 1, "@c": 13}
            },
            "actors": {"_data": {"@c": 2, "@a": [null, {
                "_actorId": 1, "_classId": 2, "_level": 7,
                "_exp": {"1": 10, "2": 300, "@c": 14},
                "_hp": 90.0, "_mp": null, "_tp": 12.5,
                "_paramPlus": {"@c": 15, "@a": [0, 1.0, null]},
                "_equips": {"@c": 16, "@a": [
                    {"@": "Game_Item", "_dataClass": "weapon", "_itemId": 0},
                    null,
                    {"@": "Game_Item", "_dataClass": "armor", "_itemId": 4},
                    5
                ]}
            }]}},
            "variables": {"_data": {"@a": [null, 1.0, [1, 2]]}},
            "switches": {"_data": {"@a": [null, null, true]}}
        })
    }

    #[test]
    fn unedited_values_are_not_rewritten() {
        let mut data = data_from(unusual_save());
        RpgMakerMvPlugin.sections_to_raw(&mut data);
        assert_eq!(data.raw.to_string(), unusual_save().to_string());
    }

    #[test]
    fn edits_change_only_their_own_value() {
        let mut data = data_from(unusual_save());
        let hero = &mut data.party.as_mut().unwrap()[0];
        assert_eq!(hero.exp, 300, "of the current class");
        hero.exp = 400;
        hero.stats[2].current = 20.0;
        hero.equipment[0].item_id = Some(3);
        hero.equipment[1].item_id = Some(6);
        hero.equipment[2].item_id = None;
        let inventory = data.inventory.as_mut().unwrap();
        inventory.items[0].quantity = 9;
        inventory.armors[0].quantity = 0;
        data.switches.as_mut().unwrap()[0].value = false;
        RpgMakerMvPlugin.sections_to_raw(&mut data);

        let mut expected = unusual_save();
        let actor = &mut expected["actors"]["_data"]["@a"][1];
        actor["_exp"]["2"] = 400.into();
        actor["_tp"] = 20.into();
        let slots = &mut actor["_equips"]["@a"];
        slots[0]["_itemId"] = 3.into();
        slots[1] = serde_json::json!({"@": "Game_Item", "_dataClass": "armor", "_itemId": 6});
        slots[2]["_dataClass"] = "".into();
        slots[2]["_itemId"] = 0.into();
        expected["party"]["_items"]["1"] = 9.into();
        expected["party"]["_armors"] = serde_json::json!({"@c": 13});
        expected["switches"]["_data"]["@a"][2] = false.into();
        assert_eq!(data.raw.to_string(), expected.to_string());
    }

    #[test]
    fn unpacking_stops_at_the_limit() {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(9));
        encoder.write_all(&[b' '; 10_000]).unwrap();
        let zlib = encoder.finish().unwrap();
        assert!(zlib.len() < 100);
        assert_eq!(
            RpgMakerMvPlugin::inflate(&zlib, 10_000).unwrap().len(),
            10_000
        );
        assert!(RpgMakerMvPlugin::inflate(&zlib, 9_999).is_err());
    }

    #[test]
    fn the_plugin_list_comes_back_as_it_was() {
        for list in [
            "var $plugins =\n[\n{\"name\":\"A\"}\n];\n",
            "var $plugins =\r\n[\r\n{\"name\":\"A\"},\r\n];",
            "var $plugins = [\n];\n",
            "var $plugins = [{\"name\":\"A\"}]",
        ] {
            let added = RpgMakerMvPlugin::add_plugin(list).unwrap();
            assert!(added.contains(DEBUG_PLUGIN_ENTRY), "{added}");
            assert_eq!(RpgMakerMvPlugin::remove_plugin(&added), list);
        }
        assert!(RpgMakerMvPlugin::add_plugin("something else").is_none());

        let resaved = "[\n{\"name\":\"A\"},\n{\"name\":\"SaveEditorDebug\",\"status\":false}\n];";
        assert_eq!(
            RpgMakerMvPlugin::remove_plugin(resaved),
            "[\n{\"name\":\"A\"},\n];"
        );
    }

    #[test]
    fn a_failed_revert_keeps_the_plugin() {
        let game = temp_dir("debug_order");
        let js = game.join("js");
        fs::create_dir_all(js.join("plugins")).unwrap();
        fs::write(js.join("plugins.js"), "var $plugins = [\n];\n").unwrap();
        let plugin = RpgMakerMvPlugin;
        let status = plugin.apply_debug_patch(&game).unwrap();

        // An entry in a form that can't be taken out.
        let odd = "var $plugins = [{ name: 'SaveEditorDebug' }];";
        fs::write(js.join("plugins.js"), odd).unwrap();
        assert!(plugin.revert_debug_patch(&game, &status).is_err());
        assert!(js.join("plugins").join(DEBUG_PLUGIN_FILE).exists());
        fs::remove_dir_all(&game).ok();
    }

    #[test]
    fn a_plugin_of_the_same_name_is_left_alone() {
        let game = temp_dir("debug_foreign");
        let js = game.join("js");
        fs::create_dir_all(js.join("plugins")).unwrap();
        fs::write(js.join("plugins.js"), "var $plugins = [\n];\n").unwrap();
        let file = js.join("plugins").join(DEBUG_PLUGIN_FILE);
        fs::write(&file, "// from the game").unwrap();
        let plugin = RpgMakerMvPlugin;
        assert!(plugin.apply_debug_patch(&game).is_err());
        assert!(plugin.debug_patch_status(&game).is_none());
        assert_eq!(fs::read_to_string(&file).unwrap(), "// from the game");
        fs::remove_dir_all(&game).ok();
    }

    /// Unedited, each save in the folder PRISMATIC_REAL_SAVES has to keep the
    /// same data; after an edit only the edited value may differ.
    #[test]
    #[ignore = "needs a folder with real saves"]
    fn real_saves_survive() {
        let root = std::env::var("PRISMATIC_REAL_SAVES").expect("PRISMATIC_REAL_SAVES");
        let dir = temp_dir("real");
        let plugin = RpgMakerMvPlugin;
        // As text, which also shows the order of keys.
        let text = |json: &serde_json::Value| json.to_string();
        let mut count = 0;
        for kind in ["rpgsave", "rmmzsave"] {
            let path = dir.join(format!("file1.{kind}"));
            for folder in fs::read_dir(Path::new(&root).join(kind)).unwrap() {
                for file in fs::read_dir(folder.unwrap().path()).unwrap() {
                    let file = file.unwrap().path();
                    fs::copy(&file, &path).unwrap();
                    let mut data = plugin.parse_save(&path, &dir).unwrap();
                    let original = data.raw.clone();
                    plugin.write_save(&path, &data).unwrap();
                    let written = plugin.parse_save(&path, &dir).unwrap();
                    assert!(text(&written.raw) == text(&original));
                    if let Some(currency) = &mut data.currency {
                        currency.amount += 1;
                        let amount = currency.amount;
                        plugin.write_save(&path, &data).unwrap();
                        let written = plugin.parse_save(&path, &dir).unwrap();
                        let mut expected = original;
                        expected["party"]["_gold"] = amount.into();
                        assert!(text(&written.raw) == text(&expected));
                    }
                    count += 1;
                }
            }
        }
        fs::remove_dir_all(&dir).ok();
        println!("{count} saves");
        assert!(count > 0);
    }
}
