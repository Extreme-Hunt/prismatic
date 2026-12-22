//! Structural diff between two save trees.

/// One difference between two JSON trees.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DiffEntry {
    pub path: String,
    pub old_value: Option<serde_json::Value>,
    pub new_value: Option<serde_json::Value>,
}

/// Compare two JSON trees and list every leaf that was added, removed or
/// changed. Paths use `.` for object keys and `[i]` for array indexes,
/// prefixed by `path` (pass `""` for the root).
pub fn compute_diff(
    old: &serde_json::Value,
    new: &serde_json::Value,
    path: &str,
) -> Vec<DiffEntry> {
    fn child_path(parent: &str, key: &str) -> String {
        if parent.is_empty() {
            key.to_string()
        } else {
            format!("{parent}.{key}")
        }
    }

    let mut diffs = Vec::new();

    match (old, new) {
        (serde_json::Value::Object(o), serde_json::Value::Object(n)) => {
            for (key, old_val) in o {
                let cp = child_path(path, key);
                if let Some(new_val) = n.get(key) {
                    diffs.extend(compute_diff(old_val, new_val, &cp));
                } else {
                    diffs.push(DiffEntry {
                        path: cp,
                        old_value: Some(old_val.clone()),
                        new_value: None,
                    });
                }
            }
            for (key, new_val) in n {
                if !o.contains_key(key) {
                    diffs.push(DiffEntry {
                        path: child_path(path, key),
                        old_value: None,
                        new_value: Some(new_val.clone()),
                    });
                }
            }
        }
        (serde_json::Value::Array(o), serde_json::Value::Array(n)) => {
            let max_len = o.len().max(n.len());
            for i in 0..max_len {
                let child_path = format!("{path}[{i}]");
                match (o.get(i), n.get(i)) {
                    (Some(ov), Some(nv)) => diffs.extend(compute_diff(ov, nv, &child_path)),
                    (Some(ov), None) => diffs.push(DiffEntry {
                        path: child_path,
                        old_value: Some(ov.clone()),
                        new_value: None,
                    }),
                    (None, Some(nv)) => diffs.push(DiffEntry {
                        path: child_path,
                        old_value: None,
                        new_value: Some(nv.clone()),
                    }),
                    (None, None) => {}
                }
            }
        }
        _ => {
            if old != new {
                diffs.push(DiffEntry {
                    path: path.to_string(),
                    old_value: Some(old.clone()),
                    new_value: Some(new.clone()),
                });
            }
        }
    }

    diffs
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // 1. Identical values — no diffs produced
    #[test]
    fn identical_values_produce_no_diffs() {
        let v = json!({"x": 1, "y": "hello"});
        let diffs = compute_diff(&v, &v, "");
        assert!(diffs.is_empty(), "expected no diffs, got: {diffs:?}");
    }

    // 2. Simple scalar change — string "a" → "b" produces one DiffEntry
    #[test]
    fn simple_scalar_change() {
        let old = json!("a");
        let new = json!("b");
        let diffs = compute_diff(&old, &new, "field");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "field");
        assert_eq!(diffs[0].old_value, Some(json!("a")));
        assert_eq!(diffs[0].new_value, Some(json!("b")));
    }

    // 3. Object key added — new key in second object
    #[test]
    fn object_key_added() {
        let old = json!({"a": 1});
        let new = json!({"a": 1, "b": 2});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "b");
        assert_eq!(diffs[0].old_value, None);
        assert_eq!(diffs[0].new_value, Some(json!(2)));
    }

    // 4. Object key removed — key missing in second object
    #[test]
    fn object_key_removed() {
        let old = json!({"a": 1, "b": 2});
        let new = json!({"a": 1});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "b");
        assert_eq!(diffs[0].old_value, Some(json!(2)));
        assert_eq!(diffs[0].new_value, None);
    }

    // 5. Object key changed — same key, different value
    #[test]
    fn object_key_changed() {
        let old = json!({"score": 10});
        let new = json!({"score": 99});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "score");
        assert_eq!(diffs[0].old_value, Some(json!(10)));
        assert_eq!(diffs[0].new_value, Some(json!(99)));
    }

    // 6. Nested object change — path should be "parent.child"
    #[test]
    fn nested_object_change() {
        let old = json!({"parent": {"child": "before"}});
        let new = json!({"parent": {"child": "after"}});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "parent.child");
        assert_eq!(diffs[0].old_value, Some(json!("before")));
        assert_eq!(diffs[0].new_value, Some(json!("after")));
    }

    // 7. Array element changed — path should be "arr[0]"
    #[test]
    fn array_element_changed() {
        let old = json!({"arr": [1, 2, 3]});
        let new = json!({"arr": [9, 2, 3]});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "arr[0]");
        assert_eq!(diffs[0].old_value, Some(json!(1)));
        assert_eq!(diffs[0].new_value, Some(json!(9)));
    }

    // 8. Array length increased — new elements show as additions
    #[test]
    fn array_length_increased() {
        let old = json!([1, 2]);
        let new = json!([1, 2, 3]);
        let diffs = compute_diff(&old, &new, "arr");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "arr[2]");
        assert_eq!(diffs[0].old_value, None);
        assert_eq!(diffs[0].new_value, Some(json!(3)));
    }

    // 9. Array length decreased — removed elements show as removals
    #[test]
    fn array_length_decreased() {
        let old = json!([1, 2, 3]);
        let new = json!([1, 2]);
        let diffs = compute_diff(&old, &new, "arr");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "arr[2]");
        assert_eq!(diffs[0].old_value, Some(json!(3)));
        assert_eq!(diffs[0].new_value, None);
    }

    // 10. Mixed types — object vs array should show as single change
    #[test]
    fn mixed_types_object_vs_array() {
        let old = json!({"data": {"key": 1}});
        let new = json!({"data": [1, 2, 3]});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "data");
        assert_eq!(diffs[0].old_value, Some(json!({"key": 1})));
        assert_eq!(diffs[0].new_value, Some(json!([1, 2, 3])));
    }

    // 11. Empty path — top-level keys have no prefix (keys directly, no dot prefix)
    #[test]
    fn empty_path_top_level_keys() {
        let old = json!({"hp": 100});
        let new = json!({"hp": 50});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        // Path should be just "hp", not ".hp"
        assert_eq!(diffs[0].path, "hp");
    }

    // 12. Deeply nested — path like "a.b.c[0].d"
    #[test]
    fn deeply_nested_path() {
        let old = json!({"a": {"b": {"c": [{"d": "old"}]}}});
        let new = json!({"a": {"b": {"c": [{"d": "new"}]}}});
        let diffs = compute_diff(&old, &new, "");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "a.b.c[0].d");
        assert_eq!(diffs[0].old_value, Some(json!("old")));
        assert_eq!(diffs[0].new_value, Some(json!("new")));
    }

    // Bonus: identical scalars produce no diffs (guard against false positives)
    #[test]
    fn identical_scalars_no_diff() {
        let v = json!(42);
        let diffs = compute_diff(&v, &v, "num");
        assert!(diffs.is_empty());
    }

    // Bonus: identical arrays produce no diffs
    #[test]
    fn identical_arrays_no_diff() {
        let v = json!([1, 2, 3]);
        let diffs = compute_diff(&v, &v, "list");
        assert!(diffs.is_empty());
    }
}
