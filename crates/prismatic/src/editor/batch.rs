//! Batch edits: one action applied to the selected entries of a section,
//! as one undo step ([`Document::apply_group`]).
//!
//! Entries are selected by id (character, item, variable or switch id),
//! never by position, so a selection survives filtering and searching.
//! Each function returns the step's label ("Set quantity to 99 for 4
//! items") and its commands, or `None` when nothing would change. Every
//! command carries the same per-value label a single edit would, so the
//! changes bar reads the same either way.

use crate::editor::model::{Address, Document, EditCommand, InventoryKind};
use crate::screens::editor::cells::group;
use serde_json::{json, Value};

/// The value "Max all stats" uses for a stat without a known maximum (1.x).
pub const DEFAULT_MAX_STAT: f64 = 9999.0;

pub type Step = (String, Vec<EditCommand>);

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", group(n as i64))
    }
}

fn number(x: f64) -> String {
    crate::screens::editor::cells::number_text(x)
}

fn finish(label: String, commands: Vec<EditCommand>) -> Option<Step> {
    (!commands.is_empty()).then_some((label, commands))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PartyAction {
    /// Every stat's current value.
    SetStats(f64),
    /// Every stat to its maximum (or [`DEFAULT_MAX_STAT`]).
    MaxStats,
    SetLevel(u32),
    SetExp(u64),
}

pub fn party(doc: &Document, ids: &[u32], action: PartyAction) -> Option<Step> {
    let party = doc.data().party.as_ref()?;
    let mut commands = Vec::new();
    for &id in ids {
        let Some(c) = party.iter().find(|c| c.id == id) else {
            continue;
        };
        let Some(base) = doc.pointer_for(Address::Character(id)) else {
            continue;
        };
        let who = &c.name;
        match action {
            PartyAction::SetStats(_) | PartyAction::MaxStats => {
                for (i, stat) in c.stats.iter().enumerate() {
                    let value = match action {
                        PartyAction::SetStats(v) => v,
                        _ => stat.max.unwrap_or(DEFAULT_MAX_STAT),
                    };
                    let ptr = format!("{base}/stats/{i}/current");
                    let label = format!("{who}, {}", stat.label);
                    commands.extend(doc.command(&ptr, json!(value), &label));
                }
            }
            PartyAction::SetLevel(level) => {
                let label = format!("{who}, Level");
                commands.extend(doc.command(&format!("{base}/level"), json!(level), &label));
            }
            PartyAction::SetExp(exp) => {
                let label = format!("{who}, EXP");
                commands.extend(doc.command(&format!("{base}/exp"), json!(exp), &label));
            }
        }
    }
    let who = plural(ids.len(), "character", "characters");
    let label = match action {
        PartyAction::SetStats(v) => format!("Set stats to {} for {who}", number(v)),
        PartyAction::MaxStats => format!("Max all stats for {who}"),
        PartyAction::SetLevel(l) => format!("Set level to {} for {who}", group(i64::from(l))),
        PartyAction::SetExp(e) => format!("Set EXP to {} for {who}", group(e as i64)),
    };
    finish(label, commands)
}

/// `quantity` for the selected items, whichever lists they are in.
/// Quantity 0 removes an item from the save ("Remove selected").
pub fn set_quantity(
    doc: &Document,
    selected: &[(InventoryKind, Vec<u32>)],
    quantity: u32,
) -> Option<Step> {
    let inv = doc.data().inventory.as_ref()?;
    let mut commands = Vec::new();
    let mut count = 0;
    for (kind, ids) in selected {
        let list = match kind {
            InventoryKind::Items => &inv.items,
            InventoryKind::Weapons => &inv.weapons,
            InventoryKind::Armors => &inv.armors,
        };
        count += ids.len();
        for &id in ids {
            let (Some(item), Some(base)) = (
                list.iter().find(|i| i.id == id),
                doc.pointer_for(Address::Item(*kind, id)),
            ) else {
                continue;
            };
            let label = format!("{} quantity", item.name);
            commands.extend(doc.command(&format!("{base}/quantity"), json!(quantity), &label));
        }
    }
    let what = plural(count, "item", "items");
    let label = if quantity == 0 {
        format!("Remove {what}")
    } else {
        format!("Set quantity to {} for {what}", group(i64::from(quantity)))
    };
    finish(label, commands)
}

/// `value` for the selected variables ("Reset to 0" passes 0).
pub fn set_variables(doc: &Document, ids: &[u32], value: Value) -> Option<Step> {
    let vars = doc.data().variables.as_ref()?;
    let mut commands = Vec::new();
    for &id in ids {
        let (Some(v), Some(base)) = (
            vars.iter().find(|v| v.id == id),
            doc.pointer_for(Address::Variable(id)),
        ) else {
            continue;
        };
        let label = crate::screens::editor::variables::display_name(v);
        commands.extend(doc.command(&format!("{base}/value"), value.clone(), &label));
    }
    let what = plural(ids.len(), "variable", "variables");
    let label = if value == json!(0) {
        format!("Reset {what} to 0")
    } else {
        format!(
            "Set value to {} for {what}",
            crate::screens::editor::cells::value_text(&value)
        )
    };
    finish(label, commands)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchAction {
    On,
    Off,
    Toggle,
}

pub fn switches(doc: &Document, ids: &[u32], action: SwitchAction) -> Option<Step> {
    let sws = doc.data().switches.as_ref()?;
    let mut commands = Vec::new();
    for &id in ids {
        let (Some(s), Some(base)) = (
            sws.iter().find(|s| s.id == id),
            doc.pointer_for(Address::Switch(id)),
        ) else {
            continue;
        };
        let new = match action {
            SwitchAction::On => true,
            SwitchAction::Off => false,
            SwitchAction::Toggle => !s.value,
        };
        let label = crate::screens::editor::switches::display_name(s);
        commands.extend(doc.command(&format!("{base}/value"), Value::Bool(new), &label));
    }
    let what = plural(ids.len(), "switch", "switches");
    let label = match action {
        SwitchAction::On => format!("Turn on {what}"),
        SwitchAction::Off => format!("Turn off {what}"),
        SwitchAction::Toggle => format!("Toggle {what}"),
    };
    finish(label, commands)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismatic_core::engines::types::*;

    fn item(id: u32, name: &str, quantity: u32) -> InventoryItem {
        InventoryItem {
            id,
            name: name.into(),
            quantity,
            description: None,
            category: None,
        }
    }

    fn stat(label: &str, current: f64, max: Option<f64>) -> Stat {
        Stat {
            key: label.to_lowercase(),
            label: label.into(),
            current,
            max,
        }
    }

    fn data() -> SaveData {
        let hero = Character {
            id: 1,
            name: "Hero".into(),
            class_name: None,
            level: 5,
            exp: 100,
            stats: vec![stat("HP", 50.0, Some(120.0)), stat("ATK", 9.0, None)],
            equipment: vec![],
            skills: vec![],
            states: vec![],
        };
        let mut mage = hero.clone();
        mage.id = 2;
        mage.name = "Mage".into();
        SaveData {
            raw: json!({}),
            party: Some(vec![hero, mage]),
            inventory: Some(Inventory {
                items: vec![
                    item(1, "Potion", 3),
                    item(4, "Ether", 1),
                    item(7, "Elixir", 2),
                    item(9, "Tent", 99),
                ],
                weapons: vec![],
                armors: vec![],
            }),
            currency: None,
            variables: Some(vec![
                Variable {
                    id: 1,
                    name: Some("Door".into()),
                    value: json!(3),
                    group: None,
                },
                Variable {
                    id: 2,
                    name: None,
                    value: json!("x"),
                    group: None,
                },
            ]),
            switches: Some(vec![
                Switch {
                    id: 1,
                    name: None,
                    value: true,
                },
                Switch {
                    id: 2,
                    name: None,
                    value: false,
                },
            ]),
            custom_sections: vec![],
        }
    }

    fn doc() -> Document {
        Document::new(data(), None, 100)
    }

    #[test]
    fn set_quantity_is_one_undo_step() {
        let mut d = doc();
        let (label, commands) =
            set_quantity(&d, &[(InventoryKind::Items, vec![1, 4, 7, 9])], 99).unwrap();
        assert_eq!(label, "Set quantity to 99 for 4 items");
        assert_eq!(commands.len(), 3, "Tent already has 99");
        assert_eq!(commands[1].label, "Ether quantity");
        d.apply_group(label, commands).unwrap();
        assert_eq!(d.undo_len(), 1);
        assert_eq!(d.pending_count(), 3);
        assert_eq!(d.undo_label(), Some("Set quantity to 99 for 4 items"));
        d.undo();
        assert_eq!(d.pending_count(), 0);
        let items = &d.data().inventory.as_ref().unwrap().items;
        assert_eq!(items[0].quantity, 3);
    }

    #[test]
    fn selection_is_by_id_whatever_the_order() {
        let d = doc();
        let (_, commands) = set_quantity(&d, &[(InventoryKind::Items, vec![7])], 0).unwrap();
        assert_eq!(commands[0].pointer, "/inventory/items/2/quantity");
        let (label, _) = set_quantity(&d, &[(InventoryKind::Items, vec![7, 1])], 0).unwrap();
        assert_eq!(label, "Remove 2 items");
        // Unknown ids are skipped; nothing to change gives no step.
        assert!(set_quantity(&d, &[(InventoryKind::Items, vec![9, 42])], 99).is_none());
    }

    #[test]
    fn party_actions() {
        let mut d = doc();
        let (label, c) = party(&d, &[1, 2], PartyAction::MaxStats).unwrap();
        assert_eq!(label, "Max all stats for 2 characters");
        assert_eq!(c.len(), 4);
        assert_eq!(c[0].new, Some(json!(120.0)));
        assert_eq!(c[1].new, Some(json!(DEFAULT_MAX_STAT)), "no max known");
        assert_eq!(c[1].label, "Hero, ATK");
        d.apply_group(label, c).unwrap();
        assert_eq!(d.data().party.as_ref().unwrap()[1].stats[0].current, 120.0);

        let (label, c) = party(&d, &[2], PartyAction::SetLevel(50)).unwrap();
        assert_eq!(label, "Set level to 50 for 1 character");
        assert_eq!(c[0].pointer, "/party/1/level");
        let (label, _) = party(&d, &[1], PartyAction::SetExp(12000)).unwrap();
        assert_eq!(label, "Set EXP to 12,000 for 1 character");
        let (label, c) = party(&d, &[1], PartyAction::SetStats(500.0)).unwrap();
        assert_eq!(label, "Set stats to 500 for 1 character");
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn variable_and_switch_actions() {
        let mut d = doc();
        let (label, c) = set_variables(&d, &[1, 2], json!(0)).unwrap();
        assert_eq!(label, "Reset 2 variables to 0");
        assert_eq!(c[0].label, "Variable 1 Door");
        let (label, _) = set_variables(&d, &[1], json!(7)).unwrap();
        assert_eq!(label, "Set value to 7 for 1 variable");

        let (label, c) = switches(&d, &[1, 2], SwitchAction::Toggle).unwrap();
        assert_eq!(label, "Toggle 2 switches");
        d.apply_group(label, c).unwrap();
        let s = d.data().switches.as_ref().unwrap();
        assert!(!s[0].value && s[1].value);
        let (label, c) = switches(&d, &[1, 2], SwitchAction::On).unwrap();
        assert_eq!(label, "Turn on 2 switches");
        assert_eq!(c.len(), 1, "switch 2 is already on");
        assert!(switches(&d, &[2], SwitchAction::On).is_none());
    }
}
