//! Comparing the open save with another save of the same engine (often
//! one of its backups): the structured sections as rows of readable labels
//! with both values, and the raw data as a line diff.
//!
//! "A" is always the open save and "B" the other file. Entries are matched
//! by id, never by position.

use crate::editor::linediff::{json_diff, DiffLine};
use crate::screens::editor::cells::{number_text, value_text};
use crate::screens::editor::{switches, variables};
use prismatic_core::engines::types::{Character, InventoryItem, SaveData};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Party,
    Inventory,
    Variables,
    Switches,
    Raw,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Party => "Party",
            Section::Inventory => "Inventory",
            Section::Variables => "Variables",
            Section::Switches => "Switches",
            Section::Raw => "Raw",
        }
    }
}

/// One compared value. `None` means the entry isn't in that save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The heading the row sits under (a character, an inventory list).
    pub group: Option<String>,
    pub label: String,
    pub a: Option<String>,
    pub b: Option<String>,
}

impl Row {
    pub fn differs(&self) -> bool {
        self.a != self.b
    }
}

#[derive(Debug, Default)]
pub struct Comparison {
    /// The structured sections either save has, in tab order.
    pub sections: Vec<(Section, Vec<Row>)>,
    pub raw: Vec<DiffLine>,
}

impl Comparison {
    pub fn rows(&self, section: Section) -> &[Row] {
        self.sections
            .iter()
            .find(|(s, _)| *s == section)
            .map_or(&[], |(_, rows)| rows.as_slice())
    }

    /// How many values differ in `section` (changed raw lines for Raw).
    pub fn differences(&self, section: Section) -> usize {
        match section {
            Section::Raw => self
                .raw
                .iter()
                .filter(|l| {
                    matches!(
                        l.kind,
                        crate::editor::linediff::LineKind::Added
                            | crate::editor::linediff::LineKind::Removed
                    )
                })
                .count(),
            s => self.rows(s).iter().filter(|r| r.differs()).count(),
        }
    }
}

/// Pair up entries of two lists by id: A's order first, then B-only ones.
fn pair<'a, T>(
    a: &'a [T],
    b: &'a [T],
    id: impl Fn(&T) -> u32,
) -> Vec<(Option<&'a T>, Option<&'a T>)> {
    let by_id: BTreeMap<u32, &T> = b.iter().map(|x| (id(x), x)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<_> = a
        .iter()
        .map(|x| {
            seen.insert(id(x));
            (Some(x), by_id.get(&id(x)).copied())
        })
        .collect();
    out.extend(
        b.iter()
            .filter(|x| !seen.contains(&id(x)))
            .map(|x| (None, Some(x))),
    );
    out
}

fn party_rows(a: &SaveData, b: &SaveData) -> Vec<Row> {
    let mut rows = Vec::new();
    if a.currency.is_some() || b.currency.is_some() {
        let label = a
            .currency
            .as_ref()
            .or(b.currency.as_ref())
            .map_or("Gold".to_string(), |c| c.label.clone());
        rows.push(Row {
            group: None,
            label,
            a: a.currency.as_ref().map(|c| c.amount.to_string()),
            b: b.currency.as_ref().map(|c| c.amount.to_string()),
        });
    }
    let empty = Vec::new();
    let (pa, pb) = (
        a.party.as_ref().unwrap_or(&empty),
        b.party.as_ref().unwrap_or(&empty),
    );
    for (ca, cb) in pair(pa, pb, |c: &Character| c.id) {
        let Some(name) = ca.or(cb).map(|c| c.name.clone()) else {
            continue;
        };
        let mut push = |label: &str, f: &dyn Fn(&Character) -> Option<String>| {
            rows.push(Row {
                group: Some(name.clone()),
                label: label.to_string(),
                a: ca.and_then(f),
                b: cb.and_then(f),
            });
        };
        push("Level", &|c| Some(c.level.to_string()));
        push("EXP", &|c| Some(c.exp.to_string()));
        // Stats and slots by key, in the order the first save lists them.
        let mut stats: Vec<(String, String)> = Vec::new();
        for c in ca.into_iter().chain(cb) {
            for s in &c.stats {
                if !stats.iter().any(|(k, _)| *k == s.key) {
                    stats.push((s.key.clone(), s.label.clone()));
                }
            }
        }
        for (key, label) in &stats {
            push(label, &|c| {
                c.stats
                    .iter()
                    .find(|s| s.key == *key)
                    .map(|s| number_text(s.current))
            });
        }
        let mut slots: Vec<String> = Vec::new();
        for c in ca.into_iter().chain(cb) {
            for e in &c.equipment {
                if !slots.contains(&e.slot_name) {
                    slots.push(e.slot_name.clone());
                }
            }
        }
        for slot in &slots {
            push(slot, &|c| {
                c.equipment.iter().find(|e| e.slot_name == *slot).map(|e| {
                    e.item_name.clone().unwrap_or_else(|| match e.item_id {
                        Some(id) if id > 0 => format!("#{id}"),
                        _ => "Empty".into(),
                    })
                })
            });
        }
    }
    rows
}

fn inventory_rows(a: &SaveData, b: &SaveData) -> Vec<Row> {
    let mut rows = Vec::new();
    let lists = |d: &SaveData| {
        d.inventory
            .as_ref()
            .map(|i| [i.items.clone(), i.weapons.clone(), i.armors.clone()])
    };
    let (la, lb) = (lists(a), lists(b));
    let empty: [Vec<InventoryItem>; 3] = Default::default();
    let (la, lb) = (la.as_ref().unwrap_or(&empty), lb.as_ref().unwrap_or(&empty));
    for (k, title) in ["Items", "Weapons", "Armors"].into_iter().enumerate() {
        for (ia, ib) in pair(&la[k], &lb[k], |i: &InventoryItem| i.id) {
            let Some(name) = ia.or(ib).map(|i| i.name.clone()) else {
                continue;
            };
            rows.push(Row {
                group: Some(title.to_string()),
                label: name,
                a: ia.map(|i| i.quantity.to_string()),
                b: ib.map(|i| i.quantity.to_string()),
            });
        }
    }
    rows
}

pub fn compare(a: &SaveData, b: &SaveData) -> Comparison {
    Comparison {
        sections: compare_sections(a, b),
        raw: json_diff(&a.raw, &b.raw),
    }
}

/// What [`summary`] says when nothing differs.
pub const SAME: &str = "Nothing";

/// The values that differ, in a few words: "Gold, Arden's level, 3 more".
pub fn summary(a: &SaveData, b: &SaveData) -> String {
    const NAMED: usize = 4;
    let names: Vec<String> = compare_sections(a, b)
        .into_iter()
        .flat_map(|(section, rows)| rows.into_iter().map(move |r| (section, r)))
        .filter(|(_, r)| r.differs())
        .map(|(section, r)| match (section, r.group) {
            (Section::Party, Some(who)) => {
                // "EXP" stays, "Level" doesn't.
                let caps = r.label.chars().nth(1).is_some_and(char::is_uppercase);
                let what = if caps {
                    r.label
                } else {
                    r.label.to_lowercase()
                };
                format!("{who}'s {what}")
            }
            _ => r.label,
        })
        .collect();
    match names.len() {
        0 if a.raw == b.raw => SAME.into(),
        0 => "Raw values only".into(),
        n if n <= NAMED => names.join(", "),
        n => format!("{}, {} more", names[..NAMED - 1].join(", "), n + 1 - NAMED),
    }
}

fn compare_sections(a: &SaveData, b: &SaveData) -> Vec<(Section, Vec<Row>)> {
    let mut sections = Vec::new();
    let has = |f: &dyn Fn(&SaveData) -> bool| f(a) || f(b);
    if has(&|d| d.party.is_some() || d.currency.is_some()) {
        sections.push((Section::Party, party_rows(a, b)));
    }
    if has(&|d| d.inventory.is_some()) {
        sections.push((Section::Inventory, inventory_rows(a, b)));
    }
    if has(&|d| d.variables.is_some()) {
        let empty = Vec::new();
        let rows = pair(
            a.variables.as_ref().unwrap_or(&empty),
            b.variables.as_ref().unwrap_or(&empty),
            |v| v.id,
        )
        .into_iter()
        .filter_map(|(va, vb)| {
            Some(Row {
                group: None,
                label: variables::display_name(va.or(vb)?),
                a: va.map(|v| value_text(&v.value)),
                b: vb.map(|v| value_text(&v.value)),
            })
        })
        .collect();
        sections.push((Section::Variables, rows));
    }
    if has(&|d| d.switches.is_some()) {
        let empty = Vec::new();
        let on = |v: bool| if v { "ON" } else { "OFF" }.to_string();
        let rows = pair(
            a.switches.as_ref().unwrap_or(&empty),
            b.switches.as_ref().unwrap_or(&empty),
            |s| s.id,
        )
        .into_iter()
        .filter_map(|(sa, sb)| {
            Some(Row {
                group: None,
                label: switches::display_name(sa.or(sb)?),
                a: sa.map(|s| on(s.value)),
                b: sb.map(|s| on(s.value)),
            })
        })
        .collect();
        sections.push((Section::Switches, rows));
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::linediff::LineKind;
    use prismatic_core::engines::types::*;
    use serde_json::json;

    fn save(gold: i64, potions: u32, switch: bool) -> SaveData {
        SaveData {
            raw: json!({"gold": gold}),
            party: Some(vec![Character {
                id: 1,
                name: "Hero".into(),
                class_name: None,
                level: 3,
                exp: 10,
                stats: vec![Stat {
                    key: "hp".into(),
                    label: "HP".into(),
                    current: 40.0,
                    max: None,
                }],
                equipment: vec![],
                skills: vec![],
                states: vec![],
            }]),
            inventory: Some(Inventory {
                items: vec![InventoryItem {
                    id: 1,
                    name: "Potion".into(),
                    quantity: potions,
                    description: None,
                    category: None,
                }],
                weapons: vec![],
                armors: vec![],
            }),
            currency: Some(CurrencyInfo {
                label: "Gold".into(),
                amount: gold,
            }),
            variables: None,
            switches: Some(vec![Switch {
                id: 2,
                name: Some("Door open".into()),
                value: switch,
            }]),
            custom_sections: vec![],
        }
    }

    #[test]
    fn rows_are_matched_by_id_with_readable_labels() {
        let a = save(100, 3, true);
        let mut b = save(250, 3, false);
        b.inventory.as_mut().unwrap().items.insert(
            0,
            InventoryItem {
                id: 9,
                name: "Tent".into(),
                quantity: 1,
                description: None,
                category: None,
            },
        );
        let c = compare(&a, &b);
        let sections: Vec<_> = c.sections.iter().map(|(s, _)| *s).collect();
        assert_eq!(
            sections,
            [Section::Party, Section::Inventory, Section::Switches]
        );
        let party = c.rows(Section::Party);
        assert_eq!(party[0].label, "Gold");
        assert_eq!(
            (party[0].a.as_deref(), party[0].b.as_deref()),
            (Some("100"), Some("250"))
        );
        assert_eq!(party[1].group.as_deref(), Some("Hero"));
        assert_eq!(c.differences(Section::Party), 1);

        let inv = c.rows(Section::Inventory);
        assert_eq!(inv.len(), 2);
        assert_eq!(inv[0].label, "Potion");
        assert!(!inv[0].differs());
        assert_eq!(inv[1].label, "Tent");
        assert_eq!(
            (inv[1].a.as_deref(), inv[1].b.as_deref()),
            (None, Some("1"))
        );
        assert_eq!(c.differences(Section::Inventory), 1);

        let sw = c.rows(Section::Switches);
        assert_eq!(sw[0].label, "Switch 2 Door open");
        assert_eq!(
            (sw[0].a.as_deref(), sw[0].b.as_deref()),
            (Some("ON"), Some("OFF"))
        );

        assert_eq!(c.differences(Section::Raw), 2);
        assert!(c
            .raw
            .iter()
            .any(|l| l.kind == LineKind::Removed && l.line.contains("100")));
        assert!(c
            .raw
            .iter()
            .any(|l| l.kind == LineKind::Added && l.line.contains("250")));
    }

    #[test]
    fn summaries_name_the_first_differences() {
        let a = save(100, 3, true);
        assert_eq!(summary(&a, &a.clone()), SAME);
        let mut b = save(250, 1, false);
        assert_eq!(summary(&a, &b), "Gold, Potion, Switch 2 Door open");
        let hero = &mut b.party.as_mut().unwrap()[0];
        hero.level = 9;
        hero.exp = 7;
        assert_eq!(summary(&a, &b), "Gold, Hero's level, Hero's EXP, 2 more");
        let mut c = a.clone();
        c.raw = json!({"gold": 100, "x": 1});
        assert_eq!(summary(&a, &c), "Raw values only");
    }

    #[test]
    fn identical_saves_have_no_differences() {
        let a = save(5, 1, true);
        let c = compare(&a, &a.clone());
        for (s, _) in &c.sections {
            assert_eq!(c.differences(*s), 0);
        }
        assert_eq!(c.differences(Section::Raw), 0);
        assert_eq!(c.raw.len(), 1, "one 'no differences' line");
    }
}
