//! The save being edited, its undo/redo history and its pending changes.
//! No UI code: the editor screen draws from a [`Document`] and changes it
//! only through [`EditCommand`]s.
//!
//! # Model
//!
//! - The loaded [`SaveData`] is addressed as one JSON tree (`/raw/...`,
//!   `/currency/amount`, `/party/0/level`, `/inventory/items/3/quantity`,
//!   ...). The sections are kept twice, as JSON for editing and typed for
//!   drawing. `raw` is kept once and edited in place: it can be megabytes,
//!   and converting it for every edit would freeze the window.
//! - Every edit is an [`EditCommand`]: a JSON pointer into the tree, the
//!   old and the new value, and a label for people. Commands are grouped
//!   into undo steps ([`Document::apply`] makes a step of one,
//!   [`Document::apply_group`] a step of many, for batch edits).
//! - The undo stack holds at most `depth` steps; redo is cleared by a new
//!   edit.
//! - Pending changes are derived, not recorded: each pointer touched since
//!   the save was loaded (or saved) whose value now differs from the
//!   original. Editing a value back to what it was removes it from the
//!   list, and undoing past the depth limit can't lose track of a change.
//! - Structured sections and raw share the pointer space. For engines that
//!   write both (see `WriteScope`), a section edit is copied into raw with
//!   the engine's `sections_to_raw` and a raw edit back into the sections
//!   with `raw_to_sections`, so a change shows in both views. Section
//!   lists only grow during a session, so a position in them is a stable
//!   address: [`Document::pointer_for`] finds an entry by its id, never by
//!   its position in a filtered view.

use prismatic_core::engines::types::{NameMap, SaveData, Variable, WriteScope};
use prismatic_core::engines::EnginePlugin;
use serde::Deserialize;
use serde_json::Value;
use std::cell::OnceCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// One edit: set the value at `pointer` from `old` to `new`. `None` means
/// "absent" (a key that doesn't exist), so the raw tree can add and remove
/// keys; structured edits always use `Some`.
#[derive(Debug, Clone, PartialEq)]
pub struct EditCommand {
    pub pointer: String,
    pub old: Option<Value>,
    pub new: Option<Value>,
    /// What people see in the changes bar and the Undo tooltip, such as
    /// "Gold" or "Potion quantity".
    pub label: String,
}

impl EditCommand {
    /// Replace an existing value.
    pub fn set(
        pointer: impl Into<String>,
        old: Value,
        new: Value,
        label: impl Into<String>,
    ) -> Self {
        Self {
            pointer: pointer.into(),
            old: Some(old),
            new: Some(new),
            label: label.into(),
        }
    }

    fn inverse(&self) -> Self {
        Self {
            pointer: self.pointer.clone(),
            old: self.new.clone(),
            new: self.old.clone(),
            label: self.label.clone(),
        }
    }

    fn is_raw(&self) -> bool {
        is_raw_pointer(&self.pointer)
    }
}

/// A value that differs from the loaded save.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingChange {
    pub pointer: String,
    pub label: String,
    pub original: Option<Value>,
    pub current: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// The pointer doesn't lead anywhere in the save.
    NotFound(String),
    /// The value at the pointer isn't the command's `old` value any more.
    Stale(String),
    /// This engine doesn't write this part of the save back.
    ReadOnly(String),
    /// The new value doesn't fit there (a word where a number belongs).
    BadValue(String),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::NotFound(p) => write!(f, "{p} doesn't exist in this save"),
            EditError::Stale(p) => write!(f, "{p} changed since this edit was made"),
            EditError::ReadOnly(p) => {
                write!(f, "{p} can't be saved for this engine, so it's read-only")
            }
            EditError::BadValue(p) => write!(f, "that value doesn't fit {p}"),
        }
    }
}

/// An entry of a structured section, by its id (never by its position in
/// a filtered list).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Address {
    Gold,
    Character(u32),
    Item(InventoryKind, u32),
    Variable(u32),
    Switch(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InventoryKind {
    Items,
    Weapons,
    Armors,
}

impl InventoryKind {
    pub const ALL: [InventoryKind; 3] = [Self::Items, Self::Weapons, Self::Armors];

    pub fn key(self) -> &'static str {
        match self {
            Self::Items => "items",
            Self::Weapons => "weapons",
            Self::Armors => "armors",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Items => "Items",
            Self::Weapons => "Weapons",
            Self::Armors => "Armors",
        }
    }
}

struct Step {
    label: String,
    commands: Vec<EditCommand>,
}

/// The engine hooks that keep sections and raw in step.
#[derive(Clone)]
pub struct Sync {
    pub plugin: Arc<dyn EnginePlugin>,
    pub names: Arc<NameMap>,
    /// What can be written back of this save.
    pub scope: WriteScope,
}

fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The save as it was at one moment. Taking one is cheap; the document only
/// copies its data when it is edited while a snapshot still shares it.
#[derive(Debug)]
pub struct Snapshot {
    data: Arc<SaveData>,
    /// The sections as JSON; `raw` is null here.
    sections: Arc<Value>,
}

impl Snapshot {
    pub fn data(&self) -> &SaveData {
        &self.data
    }

    /// A copy that shares nothing, so the next edit doesn't have to make one.
    /// Slow for a big save: for the task that writes it.
    pub fn detach(self) -> Self {
        Self {
            data: Arc::new(SaveData::clone(&self.data)),
            sections: self.sections,
        }
    }

    fn get(&self, pointer: &str) -> Option<&Value> {
        value_at(&self.data, &self.sections, pointer)
    }
}

pub struct Document {
    /// The save as loaded (or last saved).
    original: Snapshot,
    /// The save as it is now: `raw`, and the sections typed.
    data: Arc<SaveData>,
    /// The sections as it is now, as JSON; `raw` is null here.
    sections: Arc<Value>,
    /// The save as last read from or written to disk, for "what changed on
    /// disk" after a reload. Only its `raw` counts.
    disk: Arc<SaveData>,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    depth: usize,
    /// Every pointer in `labels`, in the order they were first edited.
    touched: Vec<String>,
    labels: HashMap<String, String>,
    /// The pending changes of this revision, once asked for.
    pending: OnceCell<Vec<PendingChange>>,
    scope: WriteScope,
    sync: Option<Sync>,
    revision: u64,
}

impl Document {
    /// A document for `data` as parsed. With `sync`, its write
    /// scope applies and sections and raw are kept in step; without it,
    /// everything is editable and nothing is synced (tests).
    pub fn new(data: SaveData, sync: Option<Sync>, depth: usize) -> Self {
        let scope = sync.as_ref().map(|s| s.scope).unwrap_or(WriteScope::BOTH);
        let mut data = data;
        let mut disk = None;
        if let Some(s) = &sync {
            if scope == WriteScope::BOTH {
                // Start from raw as the engine would write it, so the first
                // section edit doesn't bring unrelated raw differences.
                let read = data.clone();
                s.plugin.sections_to_raw(&mut data);
                disk = (read.raw != data.raw).then(|| Arc::new(read));
            }
        }
        let sections = Arc::new(sections_of(&mut data, Value::Null));
        let original = Snapshot {
            data: Arc::new(data.clone()),
            sections: Arc::clone(&sections),
        };
        Self {
            disk: disk.unwrap_or_else(|| Arc::clone(&original.data)),
            original,
            data: Arc::new(data),
            sections,
            undo: VecDeque::new(),
            redo: Vec::new(),
            depth: depth.max(1),
            touched: Vec::new(),
            labels: HashMap::new(),
            pending: OnceCell::new(),
            scope,
            sync,
            revision: next_revision(),
        }
    }

    /// The save as it is now, typed, for drawing.
    pub fn data(&self) -> &SaveData {
        &self.data
    }

    /// The sections as they are now, as JSON (`raw` is null).
    pub fn sections(&self) -> &Value {
        &self.sections
    }

    /// The sections as loaded (or last saved).
    pub fn original_sections(&self) -> &Value {
        &self.original.sections
    }

    /// The save whose `raw` was last read from or written to disk.
    pub fn disk(&self) -> Arc<SaveData> {
        Arc::clone(&self.disk)
    }

    pub fn names(&self) -> Option<&NameMap> {
        self.sync.as_ref().map(|s| s.names.as_ref())
    }

    pub fn scope(&self) -> WriteScope {
        self.scope
    }

    /// Changes whenever the document does, and no two documents share one;
    /// for caching derived views.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn set_depth(&mut self, depth: usize) {
        self.depth = depth.max(1);
        self.trim();
    }

    pub fn get(&self, pointer: &str) -> Option<&Value> {
        value_at(&self.data, &self.sections, pointer)
    }

    pub fn original(&self, pointer: &str) -> Option<&Value> {
        self.original.get(pointer)
    }

    /// True if the value at `pointer`, or anything under it, differs from
    /// the loaded save.
    pub fn differs(&self, pointer: &str) -> bool {
        self.get(pointer) != self.original(pointer)
    }

    /// Whether edits at `pointer` can be saved for this engine.
    pub fn is_editable(&self, pointer: &str) -> bool {
        if is_raw_pointer(pointer) {
            self.scope.raw
        } else {
            self.scope.sections
        }
    }

    /// The pointer of a structured entry, found by id.
    pub fn pointer_for(&self, address: Address) -> Option<String> {
        let d = &self.data;
        let find =
            |len: usize, id_at: &dyn Fn(usize) -> u32, id: u32| (0..len).find(|&i| id_at(i) == id);
        match address {
            Address::Gold => d.currency.as_ref().map(|_| "/currency/amount".to_string()),
            Address::Character(id) => {
                let party = d.party.as_ref()?;
                find(party.len(), &|i| party[i].id, id).map(|i| format!("/party/{i}"))
            }
            Address::Item(kind, id) => {
                let inv = d.inventory.as_ref()?;
                let list = match kind {
                    InventoryKind::Items => &inv.items,
                    InventoryKind::Weapons => &inv.weapons,
                    InventoryKind::Armors => &inv.armors,
                };
                find(list.len(), &|i| list[i].id, id)
                    .map(|i| format!("/inventory/{}/{i}", kind.key()))
            }
            Address::Variable(id) => {
                let vars = d.variables.as_ref()?;
                find(vars.len(), &|i| vars[i].id, id).map(|i| format!("/variables/{i}"))
            }
            Address::Switch(id) => {
                let sws = d.switches.as_ref()?;
                find(sws.len(), &|i| sws[i].id, id).map(|i| format!("/switches/{i}"))
            }
        }
    }

    /// Build the command that sets `pointer` to `new`, or `None` if it
    /// already has that value.
    pub fn command(&self, pointer: &str, new: Value, label: &str) -> Option<EditCommand> {
        let old = self.get(pointer)?.clone();
        (old != new).then(|| EditCommand::set(pointer, old, new, label))
    }

    /// Apply one edit as its own undo step.
    pub fn apply(&mut self, command: EditCommand) -> Result<(), EditError> {
        let label = command.label.clone();
        self.apply_group(label, vec![command])
    }

    /// Apply several edits as one undo step (batch edits).
    pub fn apply_group(
        &mut self,
        label: impl Into<String>,
        commands: Vec<EditCommand>,
    ) -> Result<(), EditError> {
        if commands.is_empty() {
            return Ok(());
        }
        for c in &commands {
            if !self.is_editable(&c.pointer) {
                return Err(EditError::ReadOnly(c.pointer.clone()));
            }
            if self.get(&c.pointer) != c.old.as_ref() {
                return Err(EditError::Stale(c.pointer.clone()));
            }
        }
        let step = Step {
            label: label.into(),
            commands,
        };
        self.run(&step.commands)?;
        self.undo.push_back(step);
        self.redo.clear();
        self.trim();
        Ok(())
    }

    /// Set every command's new value, then sync and refresh the typed copy.
    /// On failure nothing changes.
    fn run(&mut self, commands: &[EditCommand]) -> Result<(), EditError> {
        let data = Arc::make_mut(&mut self.data);
        let sections = Arc::make_mut(&mut self.sections);
        let undo = |data: &mut SaveData, sections: &mut Value, done: &[EditCommand]| {
            for c in done.iter().rev() {
                let _ = put(data, sections, &c.pointer, c.old.clone());
            }
        };
        for (i, c) in commands.iter().enumerate() {
            if let Err(e) = put(data, sections, &c.pointer, c.new.clone()) {
                undo(data, sections, &commands[..i]);
                return Err(e);
            }
        }
        let in_sections = commands.iter().find(|c| !c.is_raw());
        let in_raw = commands.iter().any(EditCommand::is_raw);
        if let Some(first) = in_sections {
            match SaveData::deserialize(&*sections) {
                Ok(typed) => {
                    let raw = std::mem::take(&mut data.raw);
                    *data = SaveData { raw, ..typed };
                }
                Err(_) => {
                    undo(data, sections, commands);
                    return Err(EditError::BadValue(first.pointer.clone()));
                }
            }
        }
        if let (Some(sync), WriteScope::BOTH) = (&self.sync, self.scope) {
            if in_sections.is_some() {
                sync.plugin.sections_to_raw(data);
            }
            if in_raw {
                sync.plugin.raw_to_sections(data, &sync.names);
            }
            *sections = sections_of(data, std::mem::take(sections));
        }
        // Undo and redo too: undoing past a save makes a new unsaved change.
        for c in commands {
            self.touch(c);
        }
        self.changed();
        Ok(())
    }

    fn changed(&mut self) {
        self.revision = next_revision();
        self.pending = OnceCell::new();
    }

    fn touch(&mut self, c: &EditCommand) {
        let known = self.labels.insert(c.pointer.clone(), c.label.clone());
        if known.is_none() {
            self.touched.push(c.pointer.clone());
        }
    }

    fn trim(&mut self) {
        while self.undo.len() > self.depth {
            self.undo.pop_front();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.back().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Undo the last step. Returns its label.
    pub fn undo(&mut self) -> Option<String> {
        let step = self.undo.pop_back()?;
        let inverse: Vec<EditCommand> = step.commands.iter().rev().map(|c| c.inverse()).collect();
        if self.run(&inverse).is_err() {
            // Can't happen for a step that was applied; drop it rather
            // than leave a broken history.
            return None;
        }
        let label = step.label.clone();
        self.redo.push(step);
        Some(label)
    }

    /// Redo the last undone step. Returns its label.
    pub fn redo(&mut self) -> Option<String> {
        let step = self.redo.pop()?;
        if self.run(&step.commands).is_err() {
            return None;
        }
        let label = step.label.clone();
        self.undo.push_back(step);
        self.trim();
        Some(label)
    }

    /// The values that differ from the loaded save, in the order they were
    /// first edited.
    pub fn pending(&self) -> &[PendingChange] {
        self.pending.get_or_init(|| {
            self.touched
                .iter()
                .filter(|p| self.differs(p))
                .map(|p| PendingChange {
                    pointer: p.clone(),
                    label: self.labels.get(p).cloned().unwrap_or_else(|| p.clone()),
                    original: self.original(p).cloned(),
                    current: self.get(p).cloned(),
                })
                .collect()
        })
    }

    pub fn pending_count(&self) -> usize {
        self.pending().len()
    }

    /// Put one changed value back to its original, as an undoable step.
    pub fn undo_one(&mut self, pointer: &str) -> Result<(), EditError> {
        if !self.differs(pointer) {
            return Ok(());
        }
        let label = self
            .labels
            .get(pointer)
            .cloned()
            .unwrap_or_else(|| pointer.to_string());
        let command = EditCommand {
            pointer: pointer.to_string(),
            old: self.get(pointer).cloned(),
            new: self.original(pointer).cloned(),
            label: label.clone(),
        };
        self.apply_group(format!("Undo change to {label}"), vec![command])
    }

    /// Throw away every unsaved change and the history.
    pub fn discard_all(&mut self) {
        self.data = Arc::clone(&self.original.data);
        self.sections = Arc::clone(&self.original.sections);
        self.undo.clear();
        self.redo.clear();
        self.touched.clear();
        self.labels.clear();
        self.changed();
    }

    /// The save as it is now, for reading on another thread.
    pub fn save_data(&self) -> Arc<SaveData> {
        Arc::clone(&self.data)
    }

    /// The save to write; pass it to [`Document::mark_saved`] when the write
    /// succeeds.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            data: Arc::clone(&self.data),
            sections: Arc::clone(&self.sections),
        }
    }

    /// `snapshot` is now on disk: it becomes the original. Edits made
    /// while saving stay pending; the undo history is kept. Returns the
    /// original it replaces, as freeing a big one takes a while.
    pub fn mark_saved(&mut self, snapshot: Snapshot) -> Snapshot {
        self.disk = Arc::clone(&snapshot.data);
        let before = std::mem::replace(&mut self.original, snapshot);
        let mut touched = std::mem::take(&mut self.touched);
        touched.retain(|p| {
            let differs = self.differs(p);
            if !differs {
                self.labels.remove(p);
            }
            differs
        });
        self.touched = touched;
        self.changed();
        before
    }
}

/// The sections of `data` as JSON, with null for `raw`. Variables that are
/// the same in `before` are moved over: for some engines they hold the whole
/// save, and an edit changes one of them.
fn sections_of(data: &mut SaveData, mut before: Value) -> Value {
    let raw = std::mem::take(&mut data.raw);
    let variables = data.variables.take();
    let mut sections = serde_json::to_value(&*data).unwrap_or(Value::Null);
    if let Some(variables) = &variables {
        let mut before = match before.get_mut("variables").map(Value::take) {
            Some(Value::Array(list)) => list.into_iter(),
            _ => Vec::new().into_iter(),
        };
        let same = |old: &Value, v: &Variable| {
            old["id"] == v.id
                && old["name"].as_str() == v.name.as_deref()
                && old["group"].as_str() == v.group.as_deref()
                && old["value"] == v.value
        };
        sections["variables"] = variables
            .iter()
            .map(|v| match before.next() {
                Some(old) if same(&old, v) => old,
                _ => serde_json::to_value(v).unwrap_or(Value::Null),
            })
            .collect();
    }
    data.variables = variables;
    data.raw = raw;
    sections
}

/// `pointer` without its `/raw`, or `None` if it is in a section.
fn in_raw(pointer: &str) -> Option<&str> {
    pointer
        .strip_prefix("/raw")
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn value_at<'a>(data: &'a SaveData, sections: &'a Value, pointer: &str) -> Option<&'a Value> {
    match in_raw(pointer) {
        Some(rest) => data.raw.pointer(rest),
        None => sections.pointer(pointer),
    }
}

/// Set or remove one value, in `raw` or in the sections.
fn put(
    data: &mut SaveData,
    sections: &mut Value,
    pointer: &str,
    value: Option<Value>,
) -> Result<(), EditError> {
    match in_raw(pointer) {
        Some(rest) => {
            set_at(&mut data.raw, rest, value).map_err(|_| EditError::NotFound(pointer.to_string()))
        }
        None => set_at(sections, pointer, value),
    }
}

pub fn is_raw_pointer(pointer: &str) -> bool {
    in_raw(pointer).is_some()
}

/// Split a JSON pointer into unescaped tokens.
pub fn tokens(pointer: &str) -> Vec<String> {
    if pointer.is_empty() {
        return Vec::new();
    }
    pointer
        .split('/')
        .skip(1)
        .map(|t| t.replace("~1", "/").replace("~0", "~"))
        .collect()
}

/// Escape one token for a JSON pointer.
pub fn escape_token(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// Set (`Some`) or remove (`None`) the value at `pointer`. An array index
/// equal to the length appends; removing from an array only works for its
/// last element, so no other position shifts.
pub fn set_at(root: &mut Value, pointer: &str, value: Option<Value>) -> Result<(), EditError> {
    let not_found = || EditError::NotFound(pointer.to_string());
    let Some((parent, last)) = pointer.rsplit_once('/') else {
        return match value {
            Some(v) if pointer.is_empty() => {
                *root = v;
                Ok(())
            }
            _ => Err(not_found()),
        };
    };
    let last = last.replace("~1", "/").replace("~0", "~");
    let parent = root.pointer_mut(parent).ok_or_else(not_found)?;
    match parent {
        Value::Object(map) => {
            match value {
                Some(v) => {
                    map.insert(last, v);
                }
                None => {
                    map.shift_remove(&last).ok_or_else(not_found)?;
                }
            }
            Ok(())
        }
        Value::Array(list) => {
            let i: usize = last.parse().map_err(|_| not_found())?;
            match value {
                Some(v) if i < list.len() => list[i] = v,
                Some(v) if i == list.len() => list.push(v),
                None if i + 1 == list.len() => {
                    list.pop();
                }
                _ => return Err(not_found()),
            }
            Ok(())
        }
        _ => Err(not_found()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismatic_core::engines::rpg_maker_mv::RpgMakerMvPlugin;
    use prismatic_core::engines::types::*;
    use serde_json::json;

    fn item(id: u32, name: &str, quantity: u32) -> InventoryItem {
        InventoryItem {
            id,
            name: name.into(),
            quantity,
            description: None,
            category: None,
        }
    }

    fn sample() -> SaveData {
        SaveData {
            raw: json!({"party": {"_gold": 100}}),
            party: None,
            inventory: Some(Inventory {
                items: vec![
                    item(1, "Potion", 3),
                    item(5, "Ether", 1),
                    item(9, "Elixir", 2),
                ],
                weapons: vec![],
                armors: vec![],
            }),
            currency: Some(CurrencyInfo {
                label: "Gold".into(),
                amount: 100,
            }),
            variables: Some(vec![Variable {
                id: 4,
                name: Some("Door".into()),
                value: json!(0),
                group: None,
            }]),
            switches: None,
            custom_sections: vec![],
        }
    }

    fn doc() -> Document {
        Document::new(sample(), None, 100)
    }

    fn set_gold(d: &mut Document, amount: i64) {
        let c = d
            .command("/currency/amount", json!(amount), "Gold")
            .expect("a change");
        d.apply(c).unwrap();
    }

    #[test]
    fn pending_is_the_net_change_per_value() {
        let mut d = doc();
        set_gold(&mut d, 200);
        set_gold(&mut d, 300);
        let pending = d.pending();
        assert_eq!(pending.len(), 1, "two edits of one value are one change");
        assert_eq!(pending[0].label, "Gold");
        assert_eq!(pending[0].original, Some(json!(100)));
        assert_eq!(pending[0].current, Some(json!(300)));
        assert_eq!(d.undo_len(), 2);
    }

    #[test]
    fn editing_back_to_the_original_removes_the_change() {
        let mut d = doc();
        set_gold(&mut d, 200);
        set_gold(&mut d, 100);
        assert_eq!(d.pending_count(), 0);
        assert!(d.can_undo(), "the steps stay in the history");
    }

    #[test]
    fn no_command_for_an_unchanged_value() {
        assert!(doc()
            .command("/currency/amount", json!(100), "Gold")
            .is_none());
    }

    #[test]
    fn undo_and_redo_walk_the_history() {
        let mut d = doc();
        set_gold(&mut d, 200);
        set_gold(&mut d, 300);
        assert_eq!(d.undo_label(), Some("Gold"));
        assert_eq!(d.undo().as_deref(), Some("Gold"));
        assert_eq!(d.data().currency.as_ref().unwrap().amount, 200);
        d.undo();
        assert_eq!(d.data().currency.as_ref().unwrap().amount, 100);
        assert!(d.undo().is_none(), "nothing left to undo");
        assert_eq!(d.pending_count(), 0);
        d.redo();
        assert_eq!(d.data().currency.as_ref().unwrap().amount, 200);
        // A new edit clears redo.
        set_gold(&mut d, 999);
        assert!(!d.can_redo());
    }

    #[test]
    fn the_history_is_bounded_but_changes_are_not_lost() {
        let mut d = Document::new(sample(), None, 3);
        for g in 1..=5 {
            set_gold(&mut d, 100 + g);
        }
        assert_eq!(d.undo_len(), 3);
        while d.undo().is_some() {}
        // Three steps undone: back to 102, still a pending change.
        assert_eq!(d.data().currency.as_ref().unwrap().amount, 102);
        assert_eq!(d.pending_count(), 1);
        d.set_depth(1);
        assert!(d.undo_len() <= 1);
    }

    #[test]
    fn one_change_can_be_undone_on_its_own() {
        let mut d = doc();
        set_gold(&mut d, 500);
        let p = d
            .pointer_for(Address::Item(InventoryKind::Items, 5))
            .unwrap();
        let c = d
            .command(&format!("{p}/quantity"), json!(7), "Ether quantity")
            .unwrap();
        d.apply(c).unwrap();
        assert_eq!(d.pending_count(), 2);

        d.undo_one("/currency/amount").unwrap();
        let pending = d.pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].label, "Ether quantity");
        assert_eq!(d.data().currency.as_ref().unwrap().amount, 100);
        // The per-change undo is itself undoable.
        assert_eq!(d.undo_label(), Some("Undo change to Gold"));
        d.undo();
        assert_eq!(d.pending_count(), 2);
    }

    #[test]
    fn items_are_addressed_by_id_not_by_filtered_position() {
        let mut d = doc();
        // A search for "Eli" shows only Elixir, at position 0 of the view.
        let filtered: Vec<u32> = d
            .data()
            .inventory
            .as_ref()
            .unwrap()
            .items
            .iter()
            .filter(|i| i.name.contains("Eli"))
            .map(|i| i.id)
            .collect();
        assert_eq!(filtered, [9]);
        let p = d
            .pointer_for(Address::Item(InventoryKind::Items, filtered[0]))
            .unwrap();
        assert_eq!(p, "/inventory/items/2");
        let c = d
            .command(&format!("{p}/quantity"), json!(50), "Elixir quantity")
            .unwrap();
        d.apply(c).unwrap();
        let items = &d.data().inventory.as_ref().unwrap().items;
        assert_eq!(items[0].quantity, 3, "Potion untouched");
        assert_eq!(items[2].quantity, 50);
        assert!(d
            .pointer_for(Address::Item(InventoryKind::Items, 77))
            .is_none());
    }

    #[test]
    fn raw_edits_are_unsaved_changes() {
        let mut d = doc();
        let c = EditCommand::set("/raw/party/_gold", json!(100), json!(5), "party._gold");
        d.apply(c).unwrap();
        assert_eq!(d.pending_count(), 1);
        // Keys can be added and removed, and that is undoable.
        d.apply(EditCommand {
            pointer: "/raw/flag".into(),
            old: None,
            new: Some(json!(true)),
            label: "flag".into(),
        })
        .unwrap();
        assert_eq!(d.get("/raw/flag"), Some(&json!(true)));
        assert_eq!(d.pending_count(), 2);
        d.undo();
        assert_eq!(d.get("/raw/flag"), None);
        assert_eq!(d.pending_count(), 1);
    }

    #[test]
    fn stale_and_ill_typed_edits_are_refused() {
        let mut d = doc();
        let stale = EditCommand::set("/currency/amount", json!(1), json!(2), "Gold");
        assert!(matches!(d.apply(stale), Err(EditError::Stale(_))));
        let bad = EditCommand::set("/currency/amount", json!(100), json!("lots"), "Gold");
        assert!(matches!(d.apply(bad), Err(EditError::BadValue(_))));
        assert_eq!(d.get("/currency/amount"), Some(&json!(100)), "rolled back");
        assert_eq!(d.pending_count(), 0);
        assert!(!d.can_undo());
    }

    #[test]
    fn discard_all_and_mark_saved() {
        let mut d = doc();
        set_gold(&mut d, 1);
        d.discard_all();
        assert_eq!(d.pending_count(), 0);
        assert!(!d.can_undo());

        set_gold(&mut d, 2);
        let snapshot = d.snapshot();
        set_gold(&mut d, 3); // made while the save was being written
        d.mark_saved(snapshot);
        let pending = d.pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].original, Some(json!(2)));
    }

    #[test]
    fn undoing_past_a_save_is_an_unsaved_change() {
        let mut d = doc();
        set_gold(&mut d, 2);
        let snapshot = d.snapshot();
        d.mark_saved(snapshot.detach());
        assert_eq!(d.pending_count(), 0);
        d.undo();
        assert_eq!(d.data().currency.as_ref().unwrap().amount, 100);
        assert_eq!(d.pending().len(), 1);
        assert_eq!(d.pending()[0].original, Some(json!(2)));
        d.redo();
        assert_eq!(d.pending_count(), 0);
    }

    #[test]
    fn a_snapshot_does_not_follow_later_edits() {
        let mut d = doc();
        set_gold(&mut d, 2);
        let snapshot = d.snapshot();
        let c = d.command("/raw/party/_gold", json!(3), "gold").unwrap();
        d.apply(c).unwrap();
        assert_eq!(snapshot.data().raw["party"]["_gold"], json!(100));
        assert_eq!(snapshot.data().currency.as_ref().unwrap().amount, 2);
        assert_eq!(d.data().raw["party"]["_gold"], json!(3));
    }

    fn mv_data() -> SaveData {
        let raw = json!({
            "party": {"_gold": 1234, "_items": {"1": 5}, "_weapons": {}, "_armors": {}},
            "actors": {"_data": {"@a": [null, {"_actorId": 1, "_name": "Hero", "_level": 7}]}},
            "variables": {"_data": {"@a": [null, 42]}},
            "switches": {"_data": {"@a": [null, true]}}
        });
        let dir = std::env::temp_dir().join(format!("prismatic_model_mv_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("www/save")).unwrap();
        let path = dir.join("www/save/file1.rpgsave");
        let bare = SaveData {
            raw,
            party: None,
            inventory: None,
            currency: None,
            variables: None,
            switches: None,
            custom_sections: vec![],
        };
        RpgMakerMvPlugin.write_save(&path, &bare).unwrap();
        let data = RpgMakerMvPlugin.parse_save(&path, &dir).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        data
    }

    fn mv_doc() -> Document {
        let sync = Sync {
            plugin: Arc::new(RpgMakerMvPlugin),
            names: Arc::new(NameMap::default()),
            scope: RpgMakerMvPlugin.write_scope(),
        };
        Document::new(mv_data(), Some(sync), 100)
    }

    #[test]
    fn a_section_edit_shows_in_raw_and_back() {
        let mut d = mv_doc();
        set_gold(&mut d, 50);
        assert_eq!(d.get("/raw/party/_gold"), Some(&json!(50)));
        assert_eq!(d.pending_count(), 1, "the raw copy isn't a second change");

        // A raw edit shows in the section.
        let c = d
            .command("/raw/party/_items/1", json!(9), "party._items.1")
            .unwrap();
        d.apply(c).unwrap();
        assert_eq!(d.data().inventory.as_ref().unwrap().items[0].quantity, 9);

        // Undoing the raw edit puts the section back too.
        d.undo();
        assert_eq!(d.data().inventory.as_ref().unwrap().items[0].quantity, 5);
        d.undo();
        assert_eq!(d.get("/raw/party/_gold"), Some(&json!(1234)));
        assert_eq!(d.pending_count(), 0);

        // The JSON copy of the sections follows, variables included.
        let c = d
            .command("/raw/variables/_data/@a/1", json!(43), "variable 1")
            .unwrap();
        d.apply(c).unwrap();
        let typed = serde_json::to_value(&d.data().variables).unwrap();
        assert_eq!(typed[0]["value"], json!(43));
        assert_eq!(d.sections()["variables"], typed);
    }

    #[test]
    fn read_only_parts_refuse_edits() {
        struct SectionsOnly;
        impl EnginePlugin for SectionsOnly {
            fn info(&self) -> EngineInfo {
                RpgMakerMvPlugin.info()
            }
            fn detect(&self, _: &std::path::Path) -> bool {
                false
            }
            fn list_saves(&self, _: &std::path::Path) -> prismatic_core::Result<Vec<SaveFile>> {
                Ok(vec![])
            }
            fn parse_save(
                &self,
                _: &std::path::Path,
                _: &std::path::Path,
            ) -> prismatic_core::Result<SaveData> {
                Ok(sample())
            }
            fn write_save(&self, _: &std::path::Path, _: &SaveData) -> prismatic_core::Result<()> {
                Ok(())
            }
            fn resolve_names(&self, _: &std::path::Path) -> prismatic_core::Result<NameMap> {
                Ok(NameMap::default())
            }
            fn write_scope(&self) -> WriteScope {
                WriteScope::SECTIONS_ONLY
            }
        }
        let sync = Sync {
            plugin: Arc::new(SectionsOnly),
            names: Arc::new(NameMap::default()),
            scope: SectionsOnly.write_scope(),
        };
        let mut d = Document::new(sample(), Some(sync), 10);
        let raw = EditCommand::set("/raw/party/_gold", json!(100), json!(1), "gold");
        assert!(matches!(d.apply(raw), Err(EditError::ReadOnly(_))));
        set_gold(&mut d, 7);
        assert_eq!(d.pending_count(), 1);
    }

    #[test]
    fn pointer_helpers() {
        let mut v = json!({"a/b": {"list": [1, 2]}});
        assert_eq!(tokens("/a~1b/list/0"), ["a/b", "list", "0"]);
        assert_eq!(escape_token("a/b~c"), "a~1b~0c");
        set_at(&mut v, "/a~1b/list/2", Some(json!(3))).unwrap();
        assert_eq!(v["a/b"]["list"], json!([1, 2, 3]));
        assert!(
            set_at(&mut v, "/a~1b/list/0", None).is_err(),
            "only the last element"
        );
        set_at(&mut v, "/a~1b/list/2", None).unwrap();
        assert!(set_at(&mut v, "/missing/x", Some(json!(1))).is_err());
    }
}
