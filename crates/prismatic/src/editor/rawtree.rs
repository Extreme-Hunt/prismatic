//! The raw tree as rows: which nodes are visible, search, Expand all and
//! the Ren'Py filters. No UI code; `screens::editor::raw` draws the rows.
//!
//! The tree is never laid out as nested widgets. [`flatten`] walks only
//! into expanded nodes and returns one [`Row`] per visible node, so a save
//! with tens of thousands of values costs as much as the rows on screen
//! plus the expanded part. Search ([`search`]) walks the whole tree once
//! (on a background thread in the app) and returns the matching nodes and
//! their ancestors; the ancestors are then expanded and, while the search
//! is active, only matches and their ancestors are listed (plus the
//! contents of a container whose own key matched), as 1.x did.
//!
//! Nodes are addressed by JSON pointer into the document (`/raw/...`), the
//! same pointer space as [`crate::editor::model::Document`].

use crate::editor::model::escape_token;
use serde_json::Value;
use std::collections::HashSet;

/// What a node holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

impl Kind {
    pub fn of(value: &Value) -> Self {
        match value {
            Value::Object(_) => Kind::Object,
            Value::Array(_) => Kind::Array,
            Value::String(_) => Kind::String,
            Value::Number(_) => Kind::Number,
            Value::Bool(_) => Kind::Bool,
            Value::Null => Kind::Null,
        }
    }

    pub fn is_container(self) -> bool {
        matches!(self, Kind::Object | Kind::Array)
    }
}

/// One visible node.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub pointer: String,
    pub depth: u16,
    /// The object key or array index.
    pub key: String,
    pub kind: Kind,
    /// Children shown when expanded (after filters).
    pub children: usize,
    pub expanded: bool,
    /// The node itself matches the search.
    pub is_match: bool,
}

/// The Ren'Py raw filters (1.x's "Hide Ren'Py Dialogs" and "Hide Ren'Py
/// variables"). Both default to on for Ren'Py saves and do nothing for
/// other engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Filters {
    pub hide_renpy_dialogs: bool,
    pub hide_renpy_vars: bool,
}

impl Filters {
    pub const NONE: Filters = Filters {
        hide_renpy_dialogs: false,
        hide_renpy_vars: false,
    };

    /// Whether the child `key` holding `value` is listed.
    pub fn keep(&self, key: &str, value: &Value) -> bool {
        !(self.hide_renpy_dialogs && is_renpy_dialog(value)
            || self.hide_renpy_vars && is_renpy_internal(key, value))
    }
}

fn class_name(value: &Value) -> Option<&str> {
    value.as_object()?.get("__class__")?.as_str()
}

/// Game event trees, quest nodes, gallery entries, dialog objects: any
/// object whose `__class__` is a `store.*`, `renpy.display.*` or
/// `renpy.execution.*` class.
pub fn is_renpy_dialog(value: &Value) -> bool {
    class_name(value).is_some_and(|c| {
        c.starts_with("store.")
            || c.starts_with("renpy.display.")
            || c.starts_with("renpy.execution.")
    })
}

/// Ren'Py's own state: `_` keys (but not `_save*` or `_metadata*`),
/// `store._*`, `renpy.*`, dunder keys, and objects of a `renpy.*` class
/// (such as the rollback log).
pub fn is_renpy_internal(key: &str, value: &Value) -> bool {
    (key.starts_with('_') && !key.starts_with("_save") && !key.starts_with("_metadata"))
        || key.starts_with("store._")
        || key.starts_with("renpy.")
        || (key.len() > 4 && key.starts_with("__") && key.ends_with("__"))
        || class_name(value).is_some_and(|c| c.starts_with("renpy."))
}

/// The listed children of a container as `(key, pointer, value)`.
fn children<'a>(
    value: &'a Value,
    pointer: &'a str,
    filters: &'a Filters,
) -> Box<dyn Iterator<Item = (String, String, &'a Value)> + 'a> {
    match value {
        Value::Object(map) => Box::new(
            map.iter()
                .filter(move |(k, v)| filters.keep(k, v))
                .map(move |(k, v)| (k.clone(), format!("{pointer}/{}", escape_token(k)), v)),
        ),
        Value::Array(list) => Box::new(list.iter().enumerate().filter_map(move |(i, v)| {
            let k = i.to_string();
            filters
                .keep(&k, v)
                .then(|| (k.clone(), format!("{pointer}/{k}"), v))
        })),
        _ => Box::new(std::iter::empty()),
    }
}

fn child_count(value: &Value, filters: &Filters) -> usize {
    match value {
        Value::Object(map) => map.iter().filter(|(k, v)| filters.keep(k, v)).count(),
        Value::Array(list) => {
            if *filters == Filters::NONE {
                list.len()
            } else {
                list.iter()
                    .enumerate()
                    .filter(|(i, v)| filters.keep(&i.to_string(), v))
                    .count()
            }
        }
        _ => 0,
    }
}

/// A search over keys and scalar values, case-insensitive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchResult {
    pub query: String,
    /// Matching nodes in tree order.
    pub matches: Vec<String>,
    /// The same, for lookups.
    pub match_set: HashSet<String>,
    /// Matches and all their ancestors.
    pub relevant: HashSet<String>,
}

impl SearchResult {
    /// The ancestors of every match (the containers to expand).
    pub fn ancestors(&self) -> impl Iterator<Item = &String> {
        self.relevant
            .iter()
            .filter(|p| !self.match_set.contains(*p))
    }
}

/// The text a scalar is searched by: strings as they are, other values as
/// JSON (`12`, `true`, `null`).
pub fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Object(_) | Value::Array(_) => None,
        v => Some(v.to_string()),
    }
}

/// Every node under `root` (at `base`) whose key or scalar value contains
/// `query`. `cancelled` is checked now and then so a newer search can stop
/// an older one.
pub fn search(
    root: &Value,
    base: &str,
    query: &str,
    filters: &Filters,
    cancelled: &dyn Fn() -> bool,
) -> SearchResult {
    let q = query.trim().to_lowercase();
    let mut result = SearchResult {
        query: query.trim().to_string(),
        ..Default::default()
    };
    if q.is_empty() {
        return result;
    }
    let mut visited = 0usize;
    // Returns whether anything at or under this node matched.
    #[allow(clippy::too_many_arguments)] // a recursive walk's context
    fn walk(
        value: &Value,
        pointer: &str,
        key: Option<&str>,
        q: &str,
        filters: &Filters,
        out: &mut SearchResult,
        visited: &mut usize,
        cancelled: &dyn Fn() -> bool,
    ) -> bool {
        *visited += 1;
        if (*visited).is_multiple_of(4096) && cancelled() {
            return false;
        }
        let me = key.is_some_and(|k| k.to_lowercase().contains(q))
            || scalar_text(value).is_some_and(|t| t.to_lowercase().contains(q));
        if me {
            out.matches.push(pointer.to_string());
            out.match_set.insert(pointer.to_string());
        }
        let mut below = false;
        for (k, p, v) in children(value, pointer, filters) {
            below |= walk(v, &p, Some(&k), q, filters, out, visited, cancelled);
        }
        if me || below {
            out.relevant.insert(pointer.to_string());
        }
        me || below
    }
    for (k, p, v) in children(root, base, filters) {
        walk(
            v,
            &p,
            Some(&k),
            &q,
            filters,
            &mut result,
            &mut visited,
            cancelled,
        );
    }
    result
}

/// The visible rows: the root's children, and the children of every
/// expanded node. With a search, only its matches, their ancestors and
/// the contents of matching containers are listed.
pub fn flatten(
    root: &Value,
    base: &str,
    expanded: &HashSet<String>,
    search: Option<&SearchResult>,
    filters: &Filters,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let search = search.filter(|s| !s.query.is_empty());
    #[allow(clippy::too_many_arguments)] // a recursive walk's context
    fn walk(
        value: &Value,
        pointer: &str,
        depth: u16,
        parent_matched: bool,
        expanded: &HashSet<String>,
        search: Option<&SearchResult>,
        filters: &Filters,
        rows: &mut Vec<Row>,
    ) {
        for (key, p, v) in children(value, pointer, filters) {
            let is_match = search.is_some_and(|s| s.match_set.contains(&p));
            if let Some(s) = search {
                if !parent_matched && !s.relevant.contains(&p) {
                    continue;
                }
            }
            let kind = Kind::of(v);
            let open = kind.is_container() && expanded.contains(&p);
            rows.push(Row {
                pointer: p.clone(),
                depth,
                key,
                kind,
                children: child_count(v, filters),
                expanded: open,
                is_match,
            });
            if open {
                walk(v, &p, depth + 1, is_match, expanded, search, filters, rows);
            }
        }
    }
    if Kind::of(root).is_container() {
        walk(root, base, 0, false, expanded, search, filters, &mut rows);
    } else {
        rows.push(Row {
            pointer: base.to_string(),
            depth: 0,
            key: "value".into(),
            kind: Kind::of(root),
            children: 0,
            expanded: false,
            is_match: false,
        });
    }
    rows
}

/// Nodes in the whole tree (after filters), not counting the root.
pub fn count_nodes(root: &Value, filters: &Filters) -> usize {
    fn walk(v: &Value, filters: &Filters) -> usize {
        match v {
            Value::Object(map) => map
                .iter()
                .filter(|(k, v)| filters.keep(k, v))
                .map(|(_, v)| 1 + walk(v, filters))
                .sum(),
            Value::Array(list) => list
                .iter()
                .enumerate()
                .filter(|(i, v)| filters.keep(&i.to_string(), v))
                .map(|(_, v)| 1 + walk(v, filters))
                .sum(),
            _ => 0,
        }
    }
    walk(root, filters)
}

/// What Expand all did.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpandAll {
    pub expanded: HashSet<String>,
    /// Levels opened and the tree's depth; equal when everything is open.
    pub levels: usize,
    pub depth: usize,
    /// Rows that are now visible.
    pub rows: usize,
}

/// Open containers level by level while the visible rows stay at or
/// under `max_rows`, so Expand all can't produce a list too long to use.
pub fn expand_all(root: &Value, base: &str, filters: &Filters, max_rows: usize) -> ExpandAll {
    // Nodes per depth (depth 0 = the root's children).
    let mut per_depth: Vec<usize> = Vec::new();
    fn count(v: &Value, p: &str, d: usize, filters: &Filters, per: &mut Vec<usize>) {
        for (_, cp, cv) in children(v, p, filters) {
            if per.len() <= d {
                per.push(0);
            }
            per[d] += 1;
            count(cv, &cp, d + 1, filters, per);
        }
    }
    count(root, base, 0, filters, &mut per_depth);
    let depth = per_depth.len();
    // With `levels` opened, depths 0..=levels are visible.
    let mut levels = 0;
    let mut rows = per_depth.first().copied().unwrap_or(0);
    while levels + 1 < depth && rows + per_depth[levels + 1] <= max_rows {
        levels += 1;
        rows += per_depth[levels];
    }
    let open_levels = if levels + 1 >= depth { depth } else { levels };
    let mut expanded = HashSet::new();
    fn collect(
        v: &Value,
        p: &str,
        d: usize,
        open_levels: usize,
        filters: &Filters,
        out: &mut HashSet<String>,
    ) {
        if d >= open_levels {
            return;
        }
        for (_, cp, cv) in children(v, p, filters) {
            if Kind::of(cv).is_container() {
                out.insert(cp.clone());
                collect(cv, &cp, d + 1, open_levels, filters, out);
            }
        }
    }
    collect(root, base, 0, open_levels, filters, &mut expanded);
    let levels = if open_levels == depth {
        depth.saturating_sub(1)
    } else {
        levels
    };
    ExpandAll {
        expanded,
        levels,
        depth: depth.saturating_sub(1),
        rows,
    }
}

/// Every pointer under `base` whose value differs between `old` and `new`,
/// with all its ancestors, for the modified bar.
pub fn changed_pointers(old: Option<&Value>, new: Option<&Value>, base: &str) -> HashSet<String> {
    fn walk(a: Option<&Value>, b: Option<&Value>, p: &str, out: &mut HashSet<String>) -> bool {
        // Most of a save is the same; only build pointers where it isn't.
        if a == b {
            return false;
        }
        let differs = match (a, b) {
            (Some(Value::Object(x)), Some(Value::Object(y))) => {
                let mut any = false;
                for (k, xv) in x {
                    any |= walk(Some(xv), y.get(k), &format!("{p}/{}", escape_token(k)), out);
                }
                for (k, yv) in y {
                    if !x.contains_key(k) {
                        out.insert(format!("{p}/{}", escape_token(k)));
                        any = true;
                    }
                    let _ = yv;
                }
                any
            }
            (Some(Value::Array(x)), Some(Value::Array(y))) => {
                let mut any = false;
                for i in 0..x.len().max(y.len()) {
                    any |= walk(x.get(i), y.get(i), &format!("{p}/{i}"), out);
                }
                any
            }
            (a, b) => a != b,
        };
        if differs {
            out.insert(p.to_string());
        }
        differs
    }
    let mut out = HashSet::new();
    walk(old, new, base, &mut out);
    out
}

/// A pointer as a dotted path for people: `/raw/party/_items/1` →
/// `party._items[1]` when `1` indexes an array, `party._items.1` when it
/// is an object key.
pub fn dotted_path(root: &Value, base: &str, pointer: &str) -> String {
    let rel = pointer.strip_prefix(base).unwrap_or(pointer);
    let mut out = String::new();
    let mut node = Some(root);
    for token in crate::editor::model::tokens(rel) {
        match node {
            Some(Value::Array(list)) => {
                out.push_str(&format!("[{token}]"));
                node = token.parse::<usize>().ok().and_then(|i| list.get(i));
            }
            other => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&token);
                node = other.and_then(|v| v.get(&token));
            }
        }
    }
    out
}

/// The text to edit a scalar with: strings without quotes, others as JSON.
pub fn edit_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// An edited value, as 1.x's JsonNode read it: JSON if it parses, else the
/// text as a string.
pub fn parse_edit(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
}

/// The value of a field that held `original` and now reads `text`. Text stays
/// text, also when it looks like a number: a game that stored `"100"` expects
/// to read text back.
pub fn edited(original: &Value, text: &str) -> Value {
    if text == edit_text(original) {
        original.clone()
    } else if original.is_string() {
        Value::String(text.to_string())
    } else {
        parse_edit(text)
    }
}

/// The matching row after (or before) the cursor, wrapping around.
pub fn next_match(matches: &[String], current: Option<&str>, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let n = matches.len();
    let pos = current.and_then(|c| matches.iter().position(|m| m == c));
    Some(match (pos, forward) {
        (Some(i), true) => (i + 1) % n,
        (Some(i), false) => (i + n - 1) % n,
        (None, true) => 0,
        (None, false) => n - 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tree() -> Value {
        json!({
            "party": {"_gold": 100, "_items": {"1": 5, "2": 3}},
            "actors": [null, {"name": "Hero", "level": 7}, {"name": "Mage", "level": 3}],
            "flag": true
        })
    }

    fn keys(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| format!("{}{}", " ".repeat(r.depth as usize), r.key))
            .collect()
    }

    #[test]
    fn collapsed_tree_lists_only_the_top_level() {
        let rows = flatten(&tree(), "/raw", &HashSet::new(), None, &Filters::NONE);
        assert_eq!(keys(&rows), ["party", "actors", "flag"]);
        assert_eq!(rows[0].kind, Kind::Object);
        assert_eq!(rows[0].children, 2);
        assert_eq!(rows[1].children, 3);
        assert_eq!(rows[1].pointer, "/raw/actors");
        assert!(!rows[0].expanded);
    }

    #[test]
    fn expanding_lists_children_in_order() {
        let expanded: HashSet<String> = ["/raw/actors".to_string(), "/raw/actors/1".to_string()]
            .into_iter()
            .collect();
        let rows = flatten(&tree(), "/raw", &expanded, None, &Filters::NONE);
        assert_eq!(
            keys(&rows),
            ["party", "actors", " 0", " 1", "  name", "  level", " 2", "flag"]
        );
        assert_eq!(rows[4].pointer, "/raw/actors/1/name");
        assert_eq!(rows[4].kind, Kind::String);
    }

    #[test]
    fn keys_are_escaped_in_pointers() {
        let v = json!({"a/b": {"c~d": 1}});
        let expanded: HashSet<String> = ["/raw/a~1b".to_string()].into_iter().collect();
        let rows = flatten(&v, "/raw", &expanded, None, &Filters::NONE);
        assert_eq!(rows[1].pointer, "/raw/a~1b/c~0d");
        assert_eq!(rows[1].key, "c~d");
    }

    #[test]
    fn search_finds_keys_and_values_and_lists_their_ancestors() {
        let t = tree();
        let s = search(&t, "/raw", "MAGE", &Filters::NONE, &|| false);
        assert_eq!(s.matches, ["/raw/actors/2/name"]);
        let mut anc: Vec<&String> = s.ancestors().collect();
        anc.sort();
        assert_eq!(anc, ["/raw/actors", "/raw/actors/2"]);

        // Expanding the ancestors shows the match; the search hides the rest.
        let expanded: HashSet<String> = s.ancestors().cloned().collect();
        let rows = flatten(&t, "/raw", &expanded, Some(&s), &Filters::NONE);
        assert_eq!(keys(&rows), ["actors", " 2", "  name"]);
        assert!(rows[2].is_match);
        assert!(!rows[0].is_match);

        // Keys match too, and numbers by their text.
        let s = search(&t, "/raw", "gold", &Filters::NONE, &|| false);
        assert_eq!(s.matches, ["/raw/party/_gold"]);
        let s = search(&t, "/raw", "7", &Filters::NONE, &|| false);
        assert_eq!(s.matches, ["/raw/actors/1/level"]);
        assert!(search(&t, "/raw", "  ", &Filters::NONE, &|| false)
            .matches
            .is_empty());
    }

    #[test]
    fn a_matching_container_shows_all_its_children() {
        let t = tree();
        let s = search(&t, "/raw", "_items", &Filters::NONE, &|| false);
        let expanded: HashSet<String> = ["/raw/party".into(), "/raw/party/_items".into()]
            .into_iter()
            .collect();
        let rows = flatten(&t, "/raw", &expanded, Some(&s), &Filters::NONE);
        assert_eq!(keys(&rows), ["party", " _items", "  1", "  2"]);
    }

    #[test]
    fn next_and_previous_match_wrap() {
        let m: Vec<String> = ["/a", "/b", "/c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(next_match(&m, None, true), Some(0));
        assert_eq!(next_match(&m, None, false), Some(2));
        assert_eq!(next_match(&m, Some("/c"), true), Some(0));
        assert_eq!(next_match(&m, Some("/a"), false), Some(2));
        assert_eq!(next_match(&[], None, true), None);
    }

    #[test]
    fn expand_all_opens_everything_within_the_limit() {
        let t = tree();
        let all = expand_all(&t, "/raw", &Filters::NONE, 1000);
        assert_eq!(all.levels, all.depth);
        let rows = flatten(&t, "/raw", &all.expanded, None, &Filters::NONE);
        assert_eq!(rows.len(), count_nodes(&t, &Filters::NONE));
        assert_eq!(rows.len(), all.rows);
        assert!(rows
            .iter()
            .filter(|r| r.kind.is_container())
            .all(|r| r.expanded));
    }

    #[test]
    fn expand_all_stops_at_a_level_on_huge_trees() {
        // 3 top-level lists of 1,000 objects with 3 fields each.
        let list: Vec<Value> = (0..1000).map(|i| json!({"a": i, "b": i, "c": i})).collect();
        let t = json!({"x": list, "y": list, "z": list});
        assert_eq!(count_nodes(&t, &Filters::NONE), 3 + 3000 + 9000);
        let some = expand_all(&t, "/raw", &Filters::NONE, 5000);
        assert_eq!((some.levels, some.depth), (1, 2));
        assert_eq!(some.rows, 3003);
        let rows = flatten(&t, "/raw", &some.expanded, None, &Filters::NONE);
        assert_eq!(rows.len(), 3003);
    }

    #[test]
    fn renpy_filters_hide_engine_state() {
        let v = json!({
            "_rollback": [1],
            "_save_name": "slot",
            "store.money": 10,
            "store._internal": 1,
            "quest": {"__class__": "store.Quest", "step": 2},
            "log": {"__class__": "renpy.rollback.RollbackLog"},
            "plain": {"__class__": "MyClass", "__version__": 1, "x": 1}
        });
        let f = Filters {
            hide_renpy_dialogs: true,
            hide_renpy_vars: true,
        };
        let expanded: HashSet<String> = ["/raw/plain".into()].into_iter().collect();
        let rows = flatten(&v, "/raw", &expanded, None, &f);
        assert_eq!(
            keys(&rows),
            ["_save_name", "store.money", "plain", " x"],
            "dunder keys inside objects are hidden too"
        );
        let only_dialogs = Filters {
            hide_renpy_dialogs: true,
            hide_renpy_vars: false,
        };
        let rows = flatten(&v, "/raw", &HashSet::new(), None, &only_dialogs);
        assert!(!keys(&rows).contains(&"quest".to_string()));
        assert!(keys(&rows).contains(&"_rollback".to_string()));
        // Search skips hidden nodes.
        assert!(search(&v, "/raw", "step", &f, &|| false).matches.is_empty());
    }

    #[test]
    fn changed_pointers_mark_ancestors() {
        let a = tree();
        let mut b = tree();
        b["party"]["_items"]["2"] = json!(9);
        b["new"] = json!(1);
        let c = changed_pointers(Some(&a), Some(&b), "/raw");
        for p in [
            "/raw",
            "/raw/party",
            "/raw/party/_items",
            "/raw/party/_items/2",
            "/raw/new",
        ] {
            assert!(c.contains(p), "{p}");
        }
        assert!(!c.contains("/raw/party/_gold"));
        assert!(!c.contains("/raw/actors"));
        assert!(changed_pointers(Some(&a), Some(&a), "/raw").is_empty());
    }

    #[test]
    fn edits_parse_like_jsonnode() {
        assert_eq!(parse_edit("12"), json!(12));
        assert_eq!(parse_edit("true"), json!(true));
        assert_eq!(parse_edit("\"quoted\""), json!("quoted"));
        assert_eq!(parse_edit("plain words"), json!("plain words"));
        // Text that looks like something else keeps its type.
        assert_eq!(edited(&json!("100"), "100"), json!("100"));
        assert_eq!(edited(&json!("100"), "200"), json!("200"));
        assert_eq!(edited(&json!("true"), "false"), json!("false"));
        assert_eq!(edited(&json!(1), "2"), json!(2));
        assert_eq!(edited(&json!(null), "2"), json!(2));
        assert_eq!(edit_text(&json!("text")), "text");
        assert_eq!(edit_text(&json!(1.5)), "1.5");
        assert_eq!(edit_text(&Value::Null), "null");
    }

    #[test]
    fn dotted_paths() {
        let t = tree();
        assert_eq!(
            dotted_path(&t, "/raw", "/raw/actors/1/name"),
            "actors[1].name"
        );
        assert_eq!(
            dotted_path(&t, "/raw", "/raw/party/_items/1"),
            "party._items.1"
        );
    }
}
