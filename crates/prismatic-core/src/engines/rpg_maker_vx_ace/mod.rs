use crate::engines::launcher::Launcher;
use crate::error::{format_err, Result};
use crate::file;
pub mod names;

use crate::engines::types::*;
use crate::engines::EnginePlugin;
use marshal_rs::{Graph, Value, ValueType};
use serde_json::Value as Json;
use std::fs;
use std::ops::Range;
use std::path::Path;

pub struct RpgMakerVxaPlugin;

const LAUNCHER: Launcher = Launcher {
    engine: "rpg-maker-vx-ace",
    executables: &["Game.exe"],
    arguments: "test console",
    shortcut_description: "Launch with debug mode (F9=variables, F8=console)",
};

const EQUIP_SLOT_NAMES: [&str; 5] = ["Weapon", "Shield", "Head", "Body", "Accessory"];
const WEAPON_CLASS: &str = "RPG::Weapon";
const ARMOR_CLASS: &str = "RPG::Armor";
const PARAM_KEYS: [&str; 8] = ["mhp", "mmp", "atk", "def", "mat", "mdf", "agi", "luk"];
const PARAM_LABELS: [&str; 8] = [
    "Max HP",
    "Max MP",
    "Attack",
    "Defence",
    "Magic attack",
    "Magic defence",
    "Agility",
    "Luck",
];

/// Read access to a save's contents, shared by showing the save and by
/// finding out what was edited: both have to see the same values.
struct Contents<'a> {
    root: &'a Value,
    graph: Graph<'a>,
}

impl<'a> Contents<'a> {
    fn new(root: &'a Value) -> Self {
        Self {
            root,
            graph: Graph::new(root),
        }
    }

    fn section(&self, name: &str) -> Option<&'a Value> {
        self.graph.symbol_key(self.root, name)
    }

    fn field(&self, object: &'a Value, name: &str) -> Option<&'a Value> {
        self.graph.field(object, name)
    }

    fn int(&self, object: &'a Value, name: &str) -> Option<i64> {
        self.field(object, name)?.as_i64()
    }

    /// The array in a `Game_Variables`, `Game_Switches` or `Game_Actors`.
    fn data(&self, section: &str) -> Option<&'a Value> {
        let data = self.field(self.section(section)?, "@data")?;
        data.as_array().map(|_| data)
    }

    fn items(&self, array: Option<&'a Value>) -> impl Iterator<Item = &'a Value> + '_ {
        let items = array.and_then(Value::as_array).unwrap_or_default();
        items.iter().map(|v| self.graph.follow(v))
    }

    /// The actors with their ids.
    fn actors(&self) -> impl Iterator<Item = (u32, &'a Value)> + '_ {
        self.items(self.data("actors"))
            .filter_map(|actor| Some((self.int(actor, "@actor_id")? as u32, actor)))
    }

    /// EXP is kept per class.
    fn exp(&self, actor: &'a Value) -> Option<u64> {
        let class = self.int(actor, "@class_id")?;
        let exp = self.field(actor, "@exp")?.as_hash()?;
        let entry = exp.entries.iter().find(|(k, _)| k.as_i64() == Some(class));
        u64::try_from(entry?.1.as_i64()?).ok()
    }

    /// The items of a category (`@items`, `@weapons`, `@armors`) as
    /// (id, quantity).
    fn quantities(&self, category: &str) -> Vec<(u32, u32)> {
        let hash = self
            .section("party")
            .and_then(|party| self.field(party, category)?.as_hash());
        let entries = hash.map(|h| h.entries.as_slice()).unwrap_or_default();
        entries
            .iter()
            .filter_map(|(k, v)| {
                let number = |v: &Value| u32::try_from(v.as_i64()?).ok();
                Some((number(k)?, number(v)?))
            })
            .collect()
    }

    /// A variable as JSON, if it is something the editor can write back:
    /// nil, a number, text, true or false, or a plain list of those.
    fn variable(&self, value: &'a Value) -> Option<Json> {
        let value = self.graph.follow(value);
        self.plain(value)
    }

    fn plain(&self, value: &'a Value) -> Option<Json> {
        if !value.class.is_empty() || !value.extensions.is_empty() || value.ivars.len() > 1 {
            return None;
        }
        match &value.val {
            ValueType::Null => Some(Json::Null),
            ValueType::Bool(b) => Some(Json::Bool(*b)),
            ValueType::Float(_) => {
                serde_json::Number::from_f64(value.as_float()?).map(Json::Number)
            }
            ValueType::String(text) => Some(Json::String(text.clone())),
            ValueType::Array(items) if value.ivars.is_empty() => {
                items.iter().map(|item| self.plain(item)).collect()
            }
            _ => value.as_i64().map(Json::from),
        }
    }

    fn extract_party(&self, name_map: &NameMap) -> Option<Vec<Character>> {
        let characters: Vec<Character> = self
            .actors()
            .map(|(id, actor)| self.extract_character(id, actor, name_map))
            .collect();
        (!characters.is_empty()).then_some(characters)
    }

    fn extract_character(&self, id: u32, actor: &'a Value, name_map: &NameMap) -> Character {
        let name = self
            .field(actor, "@name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| name_map.actors.get(&id).cloned())
            .unwrap_or_else(|| format!("Actor {id}"));
        let class_id = self.int(actor, "@class_id").unwrap_or(0) as u32;

        let mut stats: Vec<Stat> = [("hp", "HP"), ("mp", "MP"), ("tp", "TP")]
            .into_iter()
            .map(|(key, label)| Stat {
                key: key.into(),
                label: label.into(),
                current: number(self.field(actor, &format!("@{key}"))),
                max: None,
            })
            .collect();
        // Permanent bonuses, which the game adds to the class's stats.
        let bonuses = self.items(self.field(actor, "@param_plus"));
        for ((key, label), bonus) in PARAM_KEYS.iter().zip(PARAM_LABELS).zip(bonuses) {
            stats.push(Stat {
                key: format!("{key}_plus"),
                label: format!("{label} bonus"),
                current: number(Some(bonus)),
                max: None,
            });
        }

        let equipment = self
            .items(self.field(actor, "@equips"))
            .enumerate()
            .map(|(i, equip)| {
                let item_id = self.item_id(equip);
                let is_weapon = match self.field(equip, "@class").map(|c| &c.val) {
                    Some(ValueType::Class(name)) => name == WEAPON_CLASS,
                    // An empty slot doesn't say what it is for.
                    _ => i == 0,
                };
                let (data_class, names) = if is_weapon {
                    ("weapon", &name_map.weapons)
                } else {
                    ("armor", &name_map.armors)
                };
                EquipSlot {
                    slot_name: EQUIP_SLOT_NAMES.get(i).unwrap_or(&"Unknown").to_string(),
                    item_id,
                    item_name: item_id.and_then(|id| names.get(&id).cloned()),
                    data_class: data_class.into(),
                }
            })
            .collect();

        let skills = self
            .items(self.field(actor, "@skills"))
            .filter_map(|v| {
                let id = v.as_i64()? as u32;
                let name = name_map.skills.get(&id).cloned();
                Some(NamedId {
                    id,
                    name: name.unwrap_or_else(|| format!("Skill {id}")),
                })
            })
            .collect();

        Character {
            id,
            name,
            class_name: name_map.classes.get(&class_id).cloned(),
            level: self.level(actor),
            exp: self.exp(actor).unwrap_or(0),
            stats,
            equipment,
            skills,
            states: Vec::new(),
        }
    }

    fn level(&self, actor: &'a Value) -> u32 {
        self.int(actor, "@level").unwrap_or(1) as u32
    }

    /// The item in an equipment slot; `None` when it is empty.
    fn item_id(&self, equip: &'a Value) -> Option<u32> {
        let id = self.int(equip, "@item_id")? as u32;
        (id != 0).then_some(id)
    }

    fn extract_inventory(&self, name_map: &NameMap) -> Option<Inventory> {
        self.section("party")?;
        let category = |field: &str, names: &std::collections::HashMap<u32, String>, word: &str| {
            self.quantities(field)
                .into_iter()
                .map(|(id, quantity)| InventoryItem {
                    id,
                    name: names
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| format!("{word} {id}")),
                    quantity,
                    description: None,
                    category: Some(word.to_string()),
                })
                .collect()
        };
        Some(Inventory {
            items: category("@items", &name_map.items, "Item"),
            weapons: category("@weapons", &name_map.weapons, "Weapon"),
            armors: category("@armors", &name_map.armors, "Armor"),
        })
    }

    fn extract_currency(&self) -> Option<CurrencyInfo> {
        Some(CurrencyInfo {
            label: "Gold".into(),
            amount: self.int(self.section("party")?, "@gold")?,
        })
    }

    fn extract_variables(&self, name_map: &NameMap) -> Option<Vec<Variable>> {
        let data = self.data("variables")?.as_array()?;
        let variables: Vec<Variable> = (0u32..)
            .zip(data)
            .skip(1) // index 0 is unused
            .filter_map(|(id, value)| {
                let value = self.variable(value)?;
                // Unset ones only add noise.
                (!value.is_null() && value != 0).then(|| Variable {
                    id,
                    name: name_map.variables.get(&id).cloned(),
                    value,
                    group: None,
                })
            })
            .collect();
        (!variables.is_empty()).then_some(variables)
    }

    fn extract_switches(&self, name_map: &NameMap) -> Option<Vec<Switch>> {
        let switches: Vec<Switch> = (0u32..)
            .zip(self.items(self.data("switches")))
            .skip(1)
            .map(|(id, value)| Switch {
                id,
                name: name_map.switches.get(&id).cloned(),
                value: value.as_bool().unwrap_or(false),
            })
            .collect();
        (!switches.is_empty()).then_some(switches)
    }

    /// What `data` changes in the save. Values that are as they were read
    /// aren't touched, so nothing the editor simplifies for showing (unset
    /// switches, unusual types) ends up in the file.
    fn edits(&self, data: &SaveData) -> Result<Vec<Edit>> {
        let mut edits = Vec::new();
        if let (Some(new), Some(party)) = (&data.currency, self.section("party")) {
            if self.int(party, "@gold").is_some_and(|n| n != new.amount) {
                edits.push(Edit::field(party, "@gold", Value::int(new.amount)));
            }
        }
        for new in data.variables.iter().flatten() {
            let Some(array) = self.data("variables") else {
                break;
            };
            let slot = array.as_array().and_then(|a| a.get(new.id as usize));
            if slot.is_some_and(|v| self.variable(v).as_ref() != Some(&new.value)) {
                let value = json_to_value(&new.value).ok_or_else(|| {
                    format_err!(
                        "Variable {} can hold a number, text, true, false or a list of those",
                        new.id
                    )
                })?;
                edits.push(Edit::item(array, new.id as usize, value));
            }
        }
        for new in data.switches.iter().flatten() {
            let Some(array) = self.data("switches") else {
                break;
            };
            let slot = array.as_array().and_then(|a| a.get(new.id as usize));
            let current = |v| self.graph.follow(v).as_bool().unwrap_or(false);
            if slot.is_some_and(|v| current(v) != new.value) {
                edits.push(Edit::item(array, new.id as usize, Value::bool(new.value)));
            }
        }
        for new in data.party.iter().flatten() {
            if let Some((_, actor)) = self.actors().find(|(id, _)| *id == new.id) {
                self.character_edits(actor, new, &mut edits)?;
            }
        }
        if let (Some(new), Some(party)) = (&data.inventory, self.section("party")) {
            for (category, items) in [
                ("@items", &new.items),
                ("@weapons", &new.weapons),
                ("@armors", &new.armors),
            ] {
                self.inventory_edits(party, category, items, &mut edits);
            }
        }
        Ok(edits)
    }

    fn character_edits(
        &self,
        actor: &'a Value,
        new: &Character,
        edits: &mut Vec<Edit>,
    ) -> Result<()> {
        let name = self.field(actor, "@name").and_then(Value::as_str);
        if name.is_some_and(|name| name != new.name) {
            edits.push(Edit::field(actor, "@name", Value::string(&*new.name)));
        }
        if self.level(actor) != new.level {
            edits.push(Edit::field(actor, "@level", Value::int(new.level.into())));
        }
        if self.exp(actor).unwrap_or(0) != new.exp {
            let class = self.int(actor, "@class_id");
            let hash = self.field(actor, "@exp").filter(|h| h.as_hash().is_some());
            let exp = i64::try_from(new.exp).ok();
            if let (Some(class), Some(hash), Some(exp)) = (class, hash, exp) {
                edits.push(Edit::key(hash, class, Some(Value::int(exp))));
            }
        }
        for stat in &new.stats {
            let bonus = stat.key.strip_suffix("_plus");
            let bonus = bonus.and_then(|key| PARAM_KEYS.iter().position(|k| *k == key));
            if let Some(i) = bonus {
                let bonuses = self.field(actor, "@param_plus");
                let slot = bonuses.and_then(|b| Some((b, b.as_array()?.get(i)?)));
                if let Some((bonuses, current)) = slot {
                    let current = self.graph.follow(current);
                    if let Some(value) = stat_edit(current, stat, new)? {
                        edits.push(Edit::item(bonuses, i, value));
                    }
                }
            } else if let Some(field) = [("hp", "@hp"), ("mp", "@mp"), ("tp", "@tp")]
                .iter()
                .find_map(|(key, field)| (*key == stat.key).then_some(*field))
            {
                if let Some(current) = self.field(actor, field) {
                    if let Some(value) = stat_edit(current, stat, new)? {
                        edits.push(Edit::field(actor, field, value));
                    }
                }
            }
        }
        let equips = self.items(self.field(actor, "@equips"));
        for (equip, slot) in equips.zip(&new.equipment) {
            let item_id = slot.item_id.filter(|id| *id != 0);
            if self.item_id(equip) == item_id {
                continue;
            }
            // The game looks the item up by class and id. An empty slot has
            // neither.
            let class = self.field(equip, "@class").filter(|c| !c.is_null());
            let class = match (item_id, class) {
                (None, _) => Some(ValueType::Null),
                (Some(_), Some(_)) => None,
                (Some(_), None) if slot.data_class == "weapon" => {
                    Some(ValueType::Class(WEAPON_CLASS.into()))
                }
                (Some(_), None) => Some(ValueType::Class(ARMOR_CLASS.into())),
            };
            if let Some(class) = class {
                edits.push(Edit::field(equip, "@class", class.into()));
            }
            let item_id = Value::int(item_id.unwrap_or(0).into());
            edits.push(Edit::field(equip, "@item_id", item_id));
        }
        Ok(())
    }

    fn inventory_edits(
        &self,
        party: &'a Value,
        category: &str,
        items: &[InventoryItem],
        edits: &mut Vec<Edit>,
    ) {
        let hash = self.field(party, category);
        let Some(hash) = hash.filter(|h| h.as_hash().is_some()) else {
            return;
        };
        let current = self.quantities(category);
        for item in items {
            let quantity = current.iter().find(|(id, _)| *id == item.id).map(|c| c.1);
            if quantity.unwrap_or(0) != item.quantity {
                // The game removes an item when none are left.
                let new = (item.quantity != 0).then(|| Value::int(item.quantity.into()));
                edits.push(Edit::key(hash, item.id.into(), new));
            }
        }
        for (id, _) in current {
            if !items.iter().any(|item| item.id == id) {
                edits.push(Edit::key(hash, id.into(), None));
            }
        }
    }
}

/// One replaced value, found by the id of the object that holds it.
struct Edit {
    holder: usize,
    place: Place,
    /// `None` removes a hash entry.
    new: Option<Value>,
}

enum Place {
    Field(&'static str),
    Item(usize),
    Key(i64),
}

impl Edit {
    fn field(holder: &Value, name: &'static str, new: Value) -> Self {
        Self {
            holder: holder.id(),
            place: Place::Field(name),
            new: Some(new),
        }
    }

    fn item(holder: &Value, index: usize, new: Value) -> Self {
        Self {
            holder: holder.id(),
            place: Place::Item(index),
            new: Some(new),
        }
    }

    fn key(holder: &Value, key: i64, new: Option<Value>) -> Self {
        Self {
            holder: holder.id(),
            place: Place::Key(key),
            new,
        }
    }

    /// Returns the value that was replaced or removed.
    fn apply(self, holder: &mut Value) -> Option<Value> {
        let slot = match (&mut holder.val, self.place) {
            (ValueType::Object(fields), Place::Field(name)) => {
                fields.iter_mut().find(|(k, _)| k == name).map(|(_, v)| v)
            }
            (ValueType::Array(items), Place::Item(i)) => items.get_mut(i),
            (ValueType::HashMap(map), Place::Key(key)) => {
                let entries = &mut map.entries;
                let at = entries.iter().position(|(k, _)| k.as_i64() == Some(key));
                match (at, &self.new) {
                    (Some(i), None) => return Some(entries.remove(i).1),
                    (Some(i), Some(_)) => Some(&mut entries[i].1),
                    (None, _) => {
                        entries.extend(self.new.map(|v| (Value::int(key), v)));
                        return None;
                    }
                }
            }
            _ => None,
        };
        Some(std::mem::replace(slot?, self.new?))
    }
}

fn apply_edits(contents: &mut Value, edits: Vec<Edit>) {
    let mut by_holder: std::collections::HashMap<usize, Vec<Edit>> = Default::default();
    for edit in edits {
        by_holder.entry(edit.holder).or_default().push(edit);
    }
    let mut removed = Vec::new();
    contents.for_each_mut(&mut |value| {
        for edit in by_holder.remove(&value.id()).unwrap_or_default() {
            removed.extend(edit.apply(value));
        }
    });
    contents.restore_links(&removed);
}

/// A stat for showing; TP is often a fraction.
fn number(value: Option<&Value>) -> f64 {
    value
        .and_then(|v| v.as_float().or_else(|| v.as_i64().map(|n| n as f64)))
        .filter(|x| x.is_finite())
        .unwrap_or(0.0)
}

/// The value for an edited stat, in the type the save uses for it.
fn stat_edit(current: &Value, stat: &Stat, character: &Character) -> Result<Option<Value>> {
    let new = stat.current;
    if number(Some(current)) == new {
        return Ok(None);
    }
    let value = if matches!(current.val, ValueType::Float(_)) {
        Value::float(new)
    } else {
        // Above this, not every whole number has its own f64.
        (new.fract() == 0.0 && new.abs() < 9.0e15).then(|| Value::int(new as i64))
    };
    match value {
        Some(value) => Ok(Some(value)),
        None => Err(format_err!(
            "{} of {} has to be a whole number",
            stat.label,
            character.name
        )),
    }
}

/// `None` for an object, which has no counterpart in Ruby.
fn json_to_value(json: &Json) -> Option<Value> {
    Some(match json {
        Json::Null => Value::default(),
        Json::Bool(b) => Value::bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(n) => Value::int(n),
            None => Value::float(n.as_f64()?)?,
        },
        Json::String(s) => Value::string(&**s),
        Json::Array(items) => Value::array(items.iter().map(json_to_value).collect::<Option<_>>()?),
        Json::Object(_) => return None,
    })
}

/// The Marshal dumps in a save file, which follow each other directly, with
/// the bytes each takes. The first is a header for the load screen, the
/// second the contents; scripts can add more.
fn read_dumps(bytes: &[u8]) -> Result<Vec<(Value, Range<usize>)>> {
    let mut dumps = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let (value, len) = marshal_rs::load_prefix(&bytes[start..])
            .map_err(|e| format_err!("Failed to read the save (part {}): {e}", dumps.len() + 1))?;
        dumps.push((value, start..start + len));
        start += len;
    }
    if dumps.len() < 2 {
        return Err("Invalid VX Ace save: expected at least 2 Marshal dumps".into());
    }
    Ok(dumps)
}

/// The contents of the save with the edits in `data`, or `None` if there
/// aren't any.
fn edit_contents(bytes: &[u8], data: &SaveData) -> Result<Option<Vec<u8>>> {
    let unsupported = || {
        format_err!(
            "This save holds data that Prismatic can't write back unchanged, \
             so it was left as it is"
        )
    };
    let contents = marshal_rs::load_lossless(bytes)
        .map_err(|e| format_err!("Failed to read the save: {e}"))?;
    let mut contents = contents.ok_or_else(unsupported)?;
    let edits = Contents::new(&contents).edits(data)?;
    if edits.is_empty() {
        return Ok(None);
    }
    apply_edits(&mut contents, edits);
    let new = marshal_rs::dump(&contents).map_err(|_| unsupported())?;
    // The file has to say what was meant, not only be readable.
    match marshal_rs::load(&new) {
        Ok(written) if written == contents => Ok(Some(new)),
        _ => Err(unsupported()),
    }
}

// ---------------------------------------------------------------------------
// EnginePlugin implementation
// ---------------------------------------------------------------------------

impl EnginePlugin for RpgMakerVxaPlugin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            id: "rpg-maker-vx-ace".into(),
            name: "RPG Maker VX Ace".into(),
            icon: "rpg-maker-vx-ace".into(),
            supports_debug: true,
            folder_kind: FolderKind::GameRoot,
            save_extensions: vec!["rvdata2".into()],
            description: "RPG Maker VX Ace game saves".into(),
            save_dir_hint: Some(
                "Select the game folder (the one containing Game.exe and Data).\n\
                 Save*.rvdata2 files are read from that folder."
                    .to_string(),
            ),
            pick_mode: "folder".into(),
        }
    }

    fn detect(&self, game_dir: &Path) -> bool {
        // Must have Data/Actors.rvdata2 (VX Ace data file)
        let has_rvdata2 = game_dir.join("Data").join("Actors.rvdata2").exists();
        // Must NOT have www/js/ (that would be MV/MZ)
        let has_mv = game_dir.join("www").join("js").exists()
            || game_dir.join("js").join("rmmz_managers.js").exists();
        has_rvdata2 && !has_mv
    }

    fn list_saves(&self, game_dir: &Path) -> Result<Vec<SaveFile>> {
        let mut saves = Vec::new();

        let entries =
            fs::read_dir(game_dir).map_err(|e| format!("Failed to read game directory: {e}"))?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read entry: {e}"))?;
            let path = entry.path();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();

            // Match Save*.rvdata2 but skip Volume.rvdata2 and other non-save files
            if name.ends_with(".rvdata2") && name.starts_with("Save") {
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
                    name: name.replace(".rvdata2", ""),
                    modified,
                    size: meta.len(),
                });
            }
        }

        saves.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(saves)
    }

    fn parse_save(&self, save_path: &Path, game_dir: &Path) -> Result<SaveData> {
        let bytes = fs::read(save_path).map_err(|e| format!("Failed to read save: {e}"))?;
        let dumps = read_dumps(&bytes)?;
        let contents = Contents::new(&dumps[1].0);
        let name_map = self.resolve_names(game_dir).unwrap_or_default();

        Ok(SaveData {
            raw: contents.root.to_json(),
            party: contents.extract_party(&name_map),
            inventory: contents.extract_inventory(&name_map),
            currency: contents.extract_currency(),
            variables: contents.extract_variables(&name_map),
            switches: contents.extract_switches(&name_map),
            custom_sections: Vec::new(),
        })
    }

    fn write_save(&self, save_path: &Path, data: &SaveData) -> Result<()> {
        let bytes = fs::read(save_path).map_err(|e| format!("Failed to read save: {e}"))?;
        let place = read_dumps(&bytes)?.swap_remove(1).1;
        let Some(contents) = edit_contents(&bytes[place.clone()], data)? else {
            return Ok(());
        };
        // Everything around the contents stays as it is.
        let out = [&bytes[..place.start], &contents, &bytes[place.end..]].concat();
        file::replace(save_path, &out)
    }

    fn write_scope(&self) -> WriteScope {
        WriteScope::SECTIONS_ONLY
    }

    fn resolve_names(&self, game_dir: &Path) -> Result<NameMap> {
        names::resolve_names(game_dir)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_patch_status_finds_launcher_on_disk() {
        let game = temp_dir("patch");
        let plugin = RpgMakerVxaPlugin;
        assert!(plugin.debug_patch_status(&game).is_none());

        fs::write(game.join("Game.exe"), "").unwrap();
        plugin.apply_debug_patch(&game).unwrap();
        let status = plugin.debug_patch_status(&game).expect("launcher present");
        assert_eq!(status.engine, "rpg-maker-vx-ace");
        plugin.revert_debug_patch(&game, &status).unwrap();
        assert!(plugin.debug_patch_status(&game).is_none());
        fs::remove_dir_all(&game).ok();
    }

    #[test]
    fn dumps_follow_each_other() {
        // An empty hash, nil and 1.
        let bytes = b"\x04\x08{\x00\x04\x080\x04\x08i\x06";
        let dumps = read_dumps(bytes).unwrap();
        let places: Vec<_> = dumps.into_iter().map(|d| d.1).collect();
        assert_eq!(places, [0..4, 4..7, 7..11]);

        for bad in [&bytes[..4], &bytes[..9], b"\x04\x08{\x00\x04\x07"] {
            assert!(read_dumps(bad).is_err());
        }
    }

    fn object(class: &str, ivars: Vec<(&str, Value)>) -> Value {
        let fields = ivars.into_iter().map(|(k, v)| (k.into(), v)).collect();
        let mut object = Value::from(ValueType::Object(fields));
        object.class = class.into();
        object
    }

    fn hash(entries: Vec<(Value, Value)>) -> Value {
        ValueType::HashMap(marshal_rs::HashMap {
            entries,
            default: None,
        })
        .into()
    }

    fn int_hash(pairs: &[(i64, i64)]) -> Value {
        hash(
            pairs
                .iter()
                .map(|&(k, v)| (Value::int(k), Value::int(v)))
                .collect(),
        )
    }

    /// A synthetic VX Ace save: a header dump followed by a contents dump,
    /// built with marshal-rs the way the game's Marshal.dump would.
    fn sample_save() -> Vec<u8> {
        let header = hash(vec![(
            Value::symbol("playtime_s"),
            Value::string("00:12:34"),
        )]);

        let equip = |id: i64, class: Option<&str>| {
            object(
                "Game_BaseItem",
                vec![
                    (
                        "@class",
                        class.map_or(Value::default(), |c| ValueType::Class(c.into()).into()),
                    ),
                    ("@item_id", Value::int(id)),
                ],
            )
        };
        let actor = object(
            "Game_Actor",
            vec![
                ("@actor_id", Value::int(1)),
                ("@name", Value::string("Hero")),
                ("@class_id", Value::int(1)),
                ("@level", Value::int(5)),
                ("@exp", int_hash(&[(1, 420)])),
                ("@hp", Value::int(120)),
                ("@mp", Value::int(30)),
                ("@tp", Value::float(12.5).unwrap()),
                ("@param_plus", Value::array([0; 8].map(Value::int).to_vec())),
                (
                    "@equips",
                    Value::array(vec![equip(2, Some(WEAPON_CLASS)), equip(0, None)]),
                ),
                ("@skills", Value::array(vec![Value::int(3)])),
            ],
        );
        let contents = hash(vec![
            (
                Value::symbol("actors"),
                object(
                    "Game_Actors",
                    vec![("@data", Value::array(vec![Value::default(), actor]))],
                ),
            ),
            (
                Value::symbol("party"),
                object(
                    "Game_Party",
                    vec![
                        ("@gold", Value::int(1500)),
                        ("@items", int_hash(&[(1, 3), (2, 1)])),
                        ("@weapons", int_hash(&[])),
                        ("@armors", int_hash(&[(4, 1)])),
                    ],
                ),
            ),
            (
                Value::symbol("variables"),
                object(
                    "Game_Variables",
                    vec![(
                        "@data",
                        Value::array(vec![
                            Value::default(),
                            Value::int(7),
                            Value::int(0),
                            Value::string("note"),
                        ]),
                    )],
                ),
            ),
            (
                Value::symbol("switches"),
                object(
                    "Game_Switches",
                    vec![(
                        "@data",
                        Value::array(vec![
                            Value::default(),
                            Value::bool(true),
                            Value::bool(false),
                        ]),
                    )],
                ),
            ),
        ]);

        let mut out = marshal_rs::dump(&header).unwrap();
        out.extend(marshal_rs::dump(&contents).unwrap());
        out
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("prismatic_vxa_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parse_synthetic_save() {
        let dir = temp_dir("parse");
        let path = dir.join("Save01.rvdata2");
        fs::write(&path, sample_save()).unwrap();
        fs::write(dir.join("Volume.rvdata2"), b"x").unwrap();

        let plugin = RpgMakerVxaPlugin;
        let saves = plugin.list_saves(&dir).unwrap();
        assert_eq!(saves.len(), 1, "only Save*.rvdata2 files are saves");

        let data = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(data.currency.unwrap().amount, 1500);
        let party = data.party.unwrap();
        assert_eq!(party[0].name, "Hero");
        assert_eq!(party[0].level, 5);
        assert_eq!(party[0].exp, 420);
        assert_eq!(party[0].equipment[0].item_id, Some(2));
        let vars = data.variables.unwrap();
        assert_eq!(vars.len(), 2, "zero variables are skipped");
        assert_eq!(vars[0].value, serde_json::json!(7));
        assert_eq!(vars[1].value, serde_json::json!("note"));
        let switches = data.switches.unwrap();
        assert!(switches[0].value && !switches[1].value);
        let inventory = data.inventory.unwrap();
        assert_eq!(inventory.items.len(), 2);
        assert_eq!(inventory.armors[0].id, 4);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_synthetic_save_round_trip() {
        let dir = temp_dir("write");
        let path = dir.join("Save01.rvdata2");
        fs::write(&path, sample_save()).unwrap();
        let plugin = RpgMakerVxaPlugin;

        let mut data = plugin.parse_save(&path, &dir).unwrap();
        data.currency.as_mut().unwrap().amount = 99999;
        data.variables.as_mut().unwrap()[0].value = serde_json::json!(8);
        data.switches.as_mut().unwrap()[1].value = true;
        data.inventory.as_mut().unwrap().items[0].quantity = 9;
        data.party.as_mut().unwrap()[0].level = 6;
        plugin.write_save(&path, &data).unwrap();

        let reloaded = plugin.parse_save(&path, &dir).unwrap();
        assert_eq!(reloaded.currency.unwrap().amount, 99999);
        assert_eq!(reloaded.variables.unwrap()[0].value, serde_json::json!(8));
        assert!(reloaded.switches.unwrap()[1].value);
        let items = reloaded.inventory.unwrap().items;
        assert_eq!(items.iter().find(|i| i.id == 1).unwrap().quantity, 9);
        assert_eq!(reloaded.party.unwrap()[0].level, 6);

        // The header dump is written back unchanged.
        let written = fs::read(&path).unwrap();
        let original = sample_save();
        let header_len = read_dumps(&original).unwrap()[0].1.end;
        assert_eq!(written[..header_len], original[..header_len]);
        fs::remove_dir_all(&dir).ok();
    }

    /// Write `bytes` as a save, let `edit` change what the editor shows, save
    /// it and return the file's new bytes.
    fn after_edit(name: &str, bytes: &[u8], edit: impl FnOnce(&mut SaveData)) -> Result<Vec<u8>> {
        let dir = temp_dir(name);
        let path = dir.join("Save01.rvdata2");
        fs::write(&path, bytes).unwrap();
        let mut data = RpgMakerVxaPlugin.parse_save(&path, &dir)?;
        edit(&mut data);
        let result = RpgMakerVxaPlugin.write_save(&path, &data);
        let after = fs::read(&path).unwrap();
        fs::remove_dir_all(&dir).ok();
        if result.is_err() {
            assert_eq!(after, bytes, "a refused save is left as it was");
        }
        result.map(|()| after)
    }

    /// Written by hand as Ruby would: a player whose follower points back to
    /// the player, variables of many types (4 is the text in the list of 3),
    /// items with a default quantity, gold, and a third dump from a script.
    const GAME_SAVE: &[u8] = b"\x04\x080\x04\x08{\x09\
        :\x0bplayero:\x10Game_Player\x06:\x0f@followers[\x06o:\x12Game_Follower\x06:\x0f@preceding@\x06\
        :\x0evariableso:\x13Game_Variables\x06:\x0a@data[\x0e\
        0i\xff\x38f\x081.5[\x07i\x06I\"\x06a\x06:\x06ET@\x0d{\x00l+\x08\x00\x00\x00\x00\x01\x00i\x00T\
        :\x0dswitcheso:\x12Game_Switches\x06;\x0c[\x080TF\
        :\x0apartyo:\x0fGame_Party\x07:\x0b@items}\x06i\x06i\x07i\x00:\x0a@goldi\x0a\
        \x04\x08i\x06";

    /// `GAME_SAVE` with one piece replaced.
    fn game_save_with(old: &[u8], new: &[u8]) -> String {
        let at = GAME_SAVE.windows(old.len()).position(|w| w == old).unwrap();
        let end = at + old.len();
        let bytes = [&GAME_SAVE[..at], new, &GAME_SAVE[end..]].concat();
        bytes.escape_ascii().to_string()
    }

    fn set_variable(data: &mut SaveData, id: u32, value: Json) {
        let variables = data.variables.as_mut().unwrap();
        variables.iter_mut().find(|v| v.id == id).unwrap().value = value;
    }

    #[test]
    fn an_unedited_save_stays_as_it_is() {
        assert_eq!(after_edit("same", GAME_SAVE, |_| {}).unwrap(), GAME_SAVE);
    }

    #[test]
    fn an_edit_changes_nothing_else() {
        type Case = (
            &'static str,
            fn(&mut SaveData),
            &'static [u8],
            &'static [u8],
        );
        let cases: [Case; 7] = [
            (
                "gold",
                |d| d.currency.as_mut().unwrap().amount = 1_500_000_000,
                b"@goldi\x0a",
                b"@goldl+\x07\x00\x2f\x68\x59",
            ),
            (
                "negative",
                |d| set_variable(d, 1, (-201).into()),
                b"i\xff\x38",
                b"i\xff\x37",
            ),
            (
                "fraction",
                |d| set_variable(d, 2, 2.25.into()),
                b"f\x081.5",
                b"f\x092.25",
            ),
            // The text that was in the list is still variable 4.
            (
                "shared",
                |d| set_variable(d, 3, 7.into()),
                b"[\x07i\x06I\"\x06a\x06:\x06ET@\x0d",
                b"i\x0cI\"\x06a\x06:\x06ET",
            ),
            (
                "switch",
                |d| d.switches.as_mut().unwrap()[1].value = true,
                b"[\x080TF",
                b"[\x080TT",
            ),
            (
                "quantity",
                |d| d.inventory.as_mut().unwrap().items[0].quantity = 0,
                b"}\x06i\x06i\x07i\x00",
                b"}\x00i\x00",
            ),
            (
                "text",
                |d| set_variable(d, 4, "b".into()),
                b"@\x0d",
                b"I\"\x06b\x06;\x0dT",
            ),
        ];
        for (name, edit, old, new) in cases {
            let after = after_edit(name, GAME_SAVE, edit).unwrap();
            let after = after.escape_ascii().to_string();
            assert_eq!(after, game_save_with(old, new), "{name}");
        }
    }

    #[test]
    fn only_variables_that_can_be_written_back_are_shown() {
        let mut shown = Vec::new();
        after_edit("shown", GAME_SAVE, |d| {
            let variables = d.variables.iter().flatten();
            shown = variables.map(|v| (v.id, v.value.clone())).collect();
        })
        .unwrap();
        // 5 is a hash and 7 is zero.
        let expected = serde_json::json!([
            [1, -200],
            [2, 1.5],
            [3, [1, "a"]],
            [4, "a"],
            [6, 1u64 << 32],
            [8, true]
        ]);
        assert_eq!(serde_json::to_value(shown).unwrap(), expected);
    }

    #[test]
    fn what_cannot_be_written_is_refused() {
        let object = serde_json::json!({"a": 1});
        let error = after_edit("object", GAME_SAVE, |d| set_variable(d, 1, object));
        let error = error.unwrap_err().to_string();
        assert!(error.contains("Variable 1"), "{error}");

        // The needless word in the number would be lost.
        let odd = b"\x04\x080\x04\x08{\x07:\x06al+\x07\x01\x00\x00\x00\
            :\x0apartyo:\x0fGame_Party\x06:\x0a@goldi\x0a";
        let error = after_edit("odd", odd, |d| d.currency.as_mut().unwrap().amount = 6);
        let error = error.unwrap_err().to_string();
        assert!(error.contains("left as it is"), "{error}");
    }

    #[test]
    fn party_edits_are_written() {
        let edit = |d: &mut SaveData| {
            let hero = &mut d.party.as_mut().unwrap()[0];
            assert_eq!(hero.stats[2].current, 12.5);
            assert_eq!(hero.equipment[0].data_class, "weapon");
            assert_eq!(hero.equipment[1].data_class, "armor");
            hero.exp = 999;
            hero.stats[2].current = 20.0;
            hero.stats[3].current = 5.0;
            hero.equipment[0].item_id = None;
            hero.equipment[1].item_id = Some(7);
        };
        let after = after_edit("party", &sample_save(), edit).unwrap();
        let dumps = read_dumps(&after).unwrap();
        let contents = Contents::new(&dumps[1].0);
        let (_, actor) = contents.actors().next().unwrap();
        assert_eq!(contents.exp(actor), Some(999));
        // Still a float, as the game had it.
        assert_eq!(actor.field("@tp").unwrap().as_float(), Some(20.0));
        let bonuses = actor.field("@param_plus").unwrap();
        assert_eq!(bonuses.as_array().unwrap()[0].as_i64(), Some(5));
        let equips = actor.field("@equips").unwrap().as_array().unwrap();
        assert!(equips[0].field("@class").unwrap().is_null());
        assert_eq!(equips[0].field("@item_id").unwrap().as_i64(), Some(0));
        let class = &equips[1].field("@class").unwrap().val;
        assert!(matches!(class, ValueType::Class(name) if name == ARMOR_CLASS));
        assert_eq!(equips[1].field("@item_id").unwrap().as_i64(), Some(7));

        let error = after_edit("half", &sample_save(), |d| {
            d.party.as_mut().unwrap()[0].stats[0].current = 1.5;
        });
        assert!(error.unwrap_err().to_string().contains("HP of Hero"));
    }

    /// Give each save in the folder PRISMATIC_REAL_SAVES through the editor:
    /// unedited it has to stay the same, and after changing the gold and
    /// changing it back too.
    #[test]
    #[ignore = "needs a folder with real saves"]
    fn real_saves_survive() {
        let root = std::env::var("PRISMATIC_REAL_SAVES").expect("PRISMATIC_REAL_SAVES");
        let mut count = 0;
        for folder in fs::read_dir(Path::new(&root).join("vxace")).unwrap() {
            for file in fs::read_dir(folder.unwrap().path()).unwrap() {
                let bytes = fs::read(file.unwrap().path()).unwrap();
                assert!(after_edit("real", &bytes, |_| {}).unwrap() == bytes);
                let gold = |change: i64| {
                    move |d: &mut SaveData| d.currency.as_mut().unwrap().amount += change
                };
                let changed = after_edit("real", &bytes, gold(1_500_000_000)).unwrap();
                let back = after_edit("real", &changed, gold(-1_500_000_000)).unwrap();
                let contents = |bytes: &[u8]| read_dumps(bytes).unwrap().swap_remove(1).0;
                assert!(contents(&changed) != contents(&bytes));
                assert!(contents(&back) == contents(&bytes));
                count += 1;
            }
        }
        println!("{count} saves");
        assert!(count > 0);
    }
}
