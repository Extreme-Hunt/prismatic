//! Helpers for keeping the structured sections and the raw tree of a
//! [`SaveData`] in step (see `EnginePlugin::sections_to_raw` and
//! `EnginePlugin::raw_to_sections`).

use crate::engines::types::{SaveData, Variable};
use serde_json::Value;
use std::collections::HashSet;
use std::hash::Hash;

/// A JSON number for `x`: an integer when `x` is whole, so a save that
/// stored `100` doesn't come back as `100.0`.
pub fn number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.0e15 {
        Value::from(x as i64)
    } else {
        serde_json::json!(x)
    }
}

/// Merge freshly extracted entries into `existing` without moving any
/// existing entry: entries found in `fresh` are replaced in place, entries
/// missing from it are passed to `missing` (which sets them from raw), and
/// new entries are appended in their `fresh` order.
pub fn merge_list<T, K: Eq + Hash>(
    existing: &mut Vec<T>,
    fresh: Vec<T>,
    key: impl Fn(&T) -> K,
    mut missing: impl FnMut(&mut T),
) {
    let mut fresh: Vec<Option<T>> = fresh.into_iter().map(Some).collect();
    let mut index: std::collections::HashMap<K, usize> = std::collections::HashMap::new();
    for (i, item) in fresh.iter().enumerate() {
        if let Some(item) = item {
            index.entry(key(item)).or_insert(i);
        }
    }
    let mut seen = HashSet::new();
    for item in existing.iter_mut() {
        let k = key(item);
        match index.get(&k).and_then(|&i| fresh[i].take()) {
            Some(new) => *item = new,
            None => missing(item),
        }
        seen.insert(k);
    }
    for item in fresh.into_iter().flatten() {
        if !seen.contains(&key(&item)) {
            existing.push(item);
        }
    }
}

/// Write named variables into a JSON object by key (engines whose
/// variables are the top-level keys of the save).
pub fn variables_to_object(data: &mut SaveData) {
    let Some(vars) = &data.variables else {
        return;
    };
    let Value::Object(map) = &mut data.raw else {
        return;
    };
    for var in vars {
        if let Some(name) = &var.name {
            if let Some(slot) = map.get_mut(name) {
                *slot = var.value.clone();
            }
        }
    }
}

/// The reverse of [`variables_to_object`]: refresh variables from the
/// object's keys, appending keys that are new.
pub fn object_to_variables(data: &mut SaveData) {
    let Value::Object(map) = &data.raw else {
        return;
    };
    let fresh: Vec<Variable> = map
        .iter()
        .enumerate()
        .map(|(i, (key, value))| Variable {
            id: i as u32,
            name: Some(key.clone()),
            value: value.clone(),
            group: None,
        })
        .collect();
    let vars = data.variables.get_or_insert_with(Vec::new);
    let mut next_id = vars.iter().map(|v| v.id + 1).max().unwrap_or(0);
    let fresh: Vec<Variable> = fresh
        .into_iter()
        .map(|mut v| {
            // Keep the ids of known keys; give new keys fresh ids.
            match vars.iter().find(|old| old.name == v.name) {
                Some(old) => v.id = old.id,
                None => {
                    v.id = next_id;
                    next_id += 1;
                }
            }
            v
        })
        .collect();
    merge_list(vars, fresh, |v| v.name.clone(), |v| v.value = Value::Null);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn whole_numbers_stay_integers() {
        assert_eq!(number(100.0), json!(100));
        assert_eq!(number(-3.0), json!(-3));
        assert_eq!(number(1.5), json!(1.5));
    }

    #[test]
    fn merge_keeps_positions_and_appends() {
        let mut existing = vec![(1, "a"), (2, "b"), (3, "c")];
        let fresh = vec![(3, "C"), (4, "D"), (1, "A")];
        merge_list(&mut existing, fresh, |e| e.0, |e| e.1 = "gone");
        assert_eq!(existing, [(1, "A"), (2, "gone"), (3, "C"), (4, "D")]);
    }

    #[test]
    fn keyed_variables_round_trip() {
        let mut data = SaveData {
            raw: json!({"gold": 1, "name": "x"}),
            party: None,
            inventory: None,
            currency: None,
            variables: None,
            switches: None,
            custom_sections: Vec::new(),
        };
        object_to_variables(&mut data);
        let vars = data.variables.as_mut().unwrap();
        assert_eq!(vars.len(), 2);
        vars[0].value = json!(50);
        variables_to_object(&mut data);
        assert_eq!(data.raw["gold"], json!(50));

        data.raw["new_key"] = json!(true);
        data.raw["gold"] = json!(7);
        object_to_variables(&mut data);
        let vars = data.variables.as_ref().unwrap();
        assert_eq!(vars[0].value, json!(7));
        assert_eq!(vars[2].name.as_deref(), Some("new_key"));
        assert_eq!(vars[2].id, 2);
    }
}
