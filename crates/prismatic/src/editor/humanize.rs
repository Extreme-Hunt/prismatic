//! Words for paths and values: the "what changed on disk" list after a
//! reload, and the values in the changes bar.
//!
//! [`humanize_path`] is the port of 1.x's DiffView path cleaner. Raw paths
//! come from `prismatic_core::diff::compute_diff` (`a.b[0].c`); it strips
//! the wrappers that engines leave in raw trees (marshal-rs `__value`
//! objects in VX Ace, `@a` arrays and `_` prefixes in MV), turns VX Ace's
//! `param_plus` indexes into stat names and adds names from the NameMap.

use prismatic_core::engines::types::NameMap;
use serde_json::Value;
use std::collections::HashMap;

/// VX Ace / MV parameter indexes, in order.
const PARAM_NAMES: [&str; 8] = [
    "Max HP",
    "Max MP",
    "Attack",
    "Defence",
    "Magic attack",
    "Magic defence",
    "Agility",
    "Luck",
];

/// A raw diff path in words, e.g. `actors._data.@a[1]._level` →
/// `Actor "Harold" (#1) › Level`.
pub fn humanize_path(path: &str, names: Option<&NameMap>) -> String {
    let p = strip_wrappers(path);
    match names {
        Some(names) => with_names(&p, names),
        None => with_names(&p, &NameMap::default()),
    }
}

/// Remove engine wrappers and prefixes from a raw path.
fn strip_wrappers(path: &str) -> String {
    // marshal-rs symbol keys: {"__id":662,"__value":"actors","__type":7} → actors
    let mut s = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(start) = rest.find("{\"__id\":") {
        s.push_str(&rest[..start]);
        let tail = &rest[start..];
        let symbol = tail.find('}').and_then(|end| {
            let obj = &tail[..=end];
            let v: Value = serde_json::from_str(obj).ok()?;
            Some((v.get("__value")?.as_str()?.to_string(), end))
        });
        match symbol {
            Some((name, end)) => {
                s.push_str(&name);
                rest = &tail[end + 1..];
            }
            None => {
                s.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    s.push_str(rest);

    // .__value before ".", "[" or the end; a leading "__value.".
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let b = s.as_str();
    while i < b.len() {
        if b[i..].starts_with(".__value") {
            let after = &b[i + 8..];
            if after.is_empty() || after.starts_with('.') || after.starts_with('[') {
                i += 8;
                continue;
            }
        }
        let ch = b[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    let mut s = out.strip_prefix("__value.").unwrap_or(&out).to_string();
    if s == "__value" {
        s.clear();
    }

    // MV array wrappers: "@a" holding the elements, "@c" a class tag.
    let s = s.replace(".@a[", "[").replace(".@a.", ".");
    // Split into segments, strip "@" (Ruby ivars) and "_" (MV fields).
    let mut segments: Vec<String> = Vec::new();
    for seg in s.split('.') {
        if seg.is_empty() {
            continue;
        }
        let (key, index) = match seg.find('[') {
            Some(i) => (&seg[..i], &seg[i..]),
            None => (seg, ""),
        };
        let key = key.trim_start_matches('@');
        let key = if key.len() > 1 && key.starts_with('_') && !key.starts_with("__") {
            &key[1..]
        } else {
            key
        };
        if key.is_empty() && !index.is_empty() {
            // "[3]" on its own belongs to the previous segment.
            if let Some(last) = segments.last_mut() {
                last.push_str(index);
                continue;
            }
        }
        segments.push(format!("{key}{index}"));
    }
    segments.join(".")
}

/// A field name in words.
pub fn humanize_field(field: &str) -> String {
    let field = field.trim_start_matches('.');
    for prefix in ["param_plus[", "paramPlus["] {
        if let Some(rest) = field.strip_prefix(prefix) {
            if let Some(i) = rest.strip_suffix(']').and_then(|n| n.parse::<usize>().ok()) {
                return match PARAM_NAMES.get(i) {
                    Some(name) => format!("{name} bonus"),
                    None => field.to_string(),
                };
            }
        }
    }
    match field {
        "hp" => "HP".into(),
        "mp" => "MP".into(),
        "tp" => "TP".into(),
        "level" => "Level".into(),
        "gold" => "Gold".into(),
        "name" => "Name".into(),
        f if f == "exp" || f.starts_with("exp.") => "EXP".into(),
        f => f.to_string(),
    }
}

fn with_names(path: &str, names: &NameMap) -> String {
    if path == "party.gold" || path == "gold" {
        return "Gold".into();
    }
    let lookups: [(&str, &str, &HashMap<u32, String>); 3] = [
        ("actors.data[", "Actor", &names.actors),
        ("variables.data[", "Variable", &names.variables),
        ("switches.data[", "Switch", &names.switches),
    ];
    for (prefix, label, map) in lookups {
        if let Some(rest) = path.strip_prefix(prefix) {
            if let Some((id, rest)) = rest.split_once(']') {
                if let Ok(id) = id.parse::<u32>() {
                    return entity(label, map.get(&id), id, rest);
                }
            }
        }
    }
    for (key, label, map) in [
        ("items", "Item", &names.items),
        ("weapons", "Weapon", &names.weapons),
        ("armors", "Armor", &names.armors),
    ] {
        if let Some(rest) = path.strip_prefix(&format!("party.{key}.")) {
            let (id, rest) = match rest.find(['.', '[']) {
                Some(i) => (&rest[..i], &rest[i..]),
                None => (rest, ""),
            };
            if let Ok(id) = id.parse::<u32>() {
                return entity(label, map.get(&id), id, rest);
            }
        }
    }
    path.to_string()
}

fn entity(label: &str, name: Option<&String>, id: u32, rest: &str) -> String {
    let name = name
        .filter(|n| !n.is_empty())
        .map(|n| format!(" \"{n}\""))
        .unwrap_or_default();
    let rest = rest.trim_start_matches('.');
    if rest.is_empty() {
        format!("{label}{name} (#{id})")
    } else {
        format!("{label}{name} (#{id}) › {}", humanize_field(rest))
    }
}

/// A value for a one-line display: numbers and booleans as they are,
/// strings in quotes, objects and arrays as compact JSON cut at `max`
/// characters, and "(none)" for a value that doesn't exist.
pub fn short_value(value: Option<&Value>, max: usize) -> String {
    let text = match value {
        None => return "(none)".into(),
        Some(Value::String(s)) => format!("\"{s}\""),
        Some(Value::Null) => "null".into(),
        Some(v) => v.to_string(),
    };
    truncate(&text, max)
}

/// Cut `text` to `max` characters with an ellipsis.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// A value in the changes bar, using what the pointer says about it:
/// switches read ON/OFF, equipment shows item names.
pub fn change_value(
    tree: &Value,
    pointer: &str,
    value: Option<&Value>,
    names: Option<&NameMap>,
) -> String {
    if pointer.starts_with("/switches/") && pointer.ends_with("/value") {
        return match value.and_then(Value::as_bool) {
            Some(true) => "ON".into(),
            Some(false) => "OFF".into(),
            None => short_value(value, 40),
        };
    }
    if pointer.starts_with("/party/") && pointer.ends_with("/item_id") {
        let id = value.and_then(Value::as_u64);
        let Some(id) = id.filter(|&id| id != 0) else {
            return "None".into();
        };
        let class_ptr = pointer.replace("/item_id", "/data_class");
        let class = tree.pointer(&class_ptr).and_then(Value::as_str);
        let name = names.and_then(|n| match class {
            Some("weapon") => n.weapons.get(&(id as u32)),
            Some("armor") => n.armors.get(&(id as u32)),
            _ => None,
        });
        return match name {
            Some(name) => name.clone(),
            None => format!("#{id}"),
        };
    }
    short_value(value, 40)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names() -> NameMap {
        let mut n = NameMap::default();
        n.actors.insert(1, "Harold".into());
        n.variables.insert(12, "Door opened".into());
        n.items.insert(3, "Potion".into());
        n.weapons.insert(2, "Short Sword".into());
        n
    }

    #[test]
    fn mv_paths() {
        let n = names();
        let h = |p: &str| humanize_path(p, Some(&n));
        assert_eq!(
            h("actors._data.@a[1]._level"),
            "Actor \"Harold\" (#1) › Level"
        );
        assert_eq!(h("actors._data.@a[2]._hp"), "Actor (#2) › HP");
        assert_eq!(
            h("actors._data.@a[1]._paramPlus.@a[2]"),
            "Actor \"Harold\" (#1) › Attack bonus"
        );
        assert_eq!(
            h("actors._data.@a[1]._exp.1"),
            "Actor \"Harold\" (#1) › EXP"
        );
        assert_eq!(
            h("variables._data.@a[12]"),
            "Variable \"Door opened\" (#12)"
        );
        assert_eq!(h("switches._data.@a[4]"), "Switch (#4)");
        assert_eq!(h("party._items.3"), "Item \"Potion\" (#3)");
        assert_eq!(h("party._weapons.2"), "Weapon \"Short Sword\" (#2)");
        assert_eq!(h("party._gold"), "Gold");
        assert_eq!(h("system._saveCount"), "system.saveCount");
    }

    #[test]
    fn vx_ace_marshal_paths() {
        let n = names();
        let p = r#"__value.{"__id":662,"__value":"actors","__type":7}.__value.@data.__value[1].__value.@param_plus[2]"#;
        assert_eq!(
            humanize_path(p, Some(&n)),
            "Actor \"Harold\" (#1) › Attack bonus"
        );
        let p = r#"__value.{"__id":3,"__value":"party","__type":7}.__value.@gold"#;
        assert_eq!(humanize_path(p, None), "Gold");
    }

    #[test]
    fn plain_paths_pass_through() {
        assert_eq!(humanize_path("gold", None), "Gold");
        assert_eq!(humanize_path("stats.speed", None), "stats.speed");
        assert_eq!(humanize_path("list[3].name", None), "list[3].name");
    }

    #[test]
    fn values() {
        assert_eq!(short_value(Some(&json!(5)), 10), "5");
        assert_eq!(short_value(Some(&json!("a")), 10), "\"a\"");
        assert_eq!(short_value(None, 10), "(none)");
        assert_eq!(
            short_value(Some(&json!({"k": "long value"})), 8),
            "{\"k\":\"l…"
        );
        let tree = json!({"party": [{"equipment": [{"item_id": 2, "data_class": "weapon"}]}]});
        let n = names();
        let ptr = "/party/0/equipment/0/item_id";
        assert_eq!(
            change_value(&tree, ptr, Some(&json!(2)), Some(&n)),
            "Short Sword"
        );
        assert_eq!(change_value(&tree, ptr, Some(&json!(0)), Some(&n)), "None");
        assert_eq!(
            change_value(&tree, "/switches/0/value", Some(&json!(true)), None),
            "ON"
        );
    }
}
