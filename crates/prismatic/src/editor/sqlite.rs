//! Pending cell edits for a SQLite database, kept until Save writes them
//! with `sqlite_edit::update_rows` (which backs the file up first).
//!
//! SQLite saves don't go through [`Document`](crate::editor::model): adding
//! and deleting rows write to disk at once (each after a backup), so they
//! can't be undo steps, and the grid pages through tables far larger than
//! a document should hold. Cell edits wait here instead, across tables and
//! pages, and count as unsaved changes like any other edit.

use prismatic_core::sqlite_edit::CellChange;
use serde_json::Value;
use std::collections::BTreeMap;

/// Table, rowid, column.
pub type CellKey = (String, i64, String);

#[derive(Debug, Default, Clone)]
pub struct Pending {
    /// The value read from disk and the new one, per cell.
    cells: BTreeMap<CellKey, (Value, Value)>,
}

impl Pending {
    /// Set a cell; setting it back to the value on disk drops the edit.
    pub fn set(&mut self, table: &str, rowid: i64, column: &str, original: &Value, new: Value) {
        let key = (table.to_string(), rowid, column.to_string());
        let original = match self.cells.get(&key) {
            Some((o, _)) => o.clone(),
            None => original.clone(),
        };
        if new == original {
            self.cells.remove(&key);
        } else {
            self.cells.insert(key, (original, new));
        }
    }

    /// The pending value of a cell, if it has one.
    pub fn get(&self, table: &str, rowid: i64, column: &str) -> Option<&Value> {
        self.cells
            .get(&(table.to_string(), rowid, column.to_string()))
            .map(|(_, new)| new)
    }

    /// Every edit: table, row, column, the value in the database and the new
    /// one.
    pub fn cells(&self) -> impl Iterator<Item = (&str, i64, &str, &Value, &Value)> {
        self.cells
            .iter()
            .map(|((table, rowid, column), (original, new))| {
                (table.as_str(), *rowid, column.as_str(), original, new)
            })
    }

    /// Take back one edit.
    pub fn remove(&mut self, table: &str, rowid: i64, column: &str) {
        self.cells
            .remove(&(table.to_string(), rowid, column.to_string()));
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
    }

    /// How many pending edits are in `table`.
    pub fn count_in(&self, table: &str) -> usize {
        self.cells.keys().filter(|(t, _, _)| t == table).count()
    }

    /// `written` is in the database now. Edits made meanwhile stay, compared
    /// with what was written.
    pub fn mark_saved(&mut self, written: &[CellChange]) {
        for c in written {
            let key = (c.table.clone(), c.rowid, c.column.clone());
            if let Some((original, new)) = self.cells.get_mut(&key) {
                *original = c.value.clone();
                if new == original {
                    self.cells.remove(&key);
                }
            }
        }
    }

    /// Drop the edits of rows that were deleted.
    pub fn forget_rows(&mut self, table: &str, rowids: &[i64]) {
        self.cells
            .retain(|(t, r, _), _| !(t == table && rowids.contains(r)));
    }

    /// The edits as `update_rows` takes them.
    pub fn changes(&self) -> Vec<CellChange> {
        self.cells
            .iter()
            .map(|((table, rowid, column), (_, new))| CellChange {
                table: table.clone(),
                rowid: *rowid,
                column: column.clone(),
                value: new.clone(),
            })
            .collect()
    }
}

/// A cell as text: `NULL` for null, strings without quotes.
pub fn cell_text(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// The text a cell's edit field starts with (empty for NULL).
pub fn edit_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        v => cell_text(v),
    }
}

/// Read typed text the way SQLite stores it: whole numbers as integers,
/// other numbers as reals, `NULL` (or nothing, for a cell that was NULL)
/// as null, anything else as text. Text that wasn't changed gives back the
/// original, so leaving a cell never edits it.
pub fn parse_cell(text: &str, original: &Value) -> Value {
    if text == edit_text(original) {
        return original.clone();
    }
    let t = text.trim();
    if t.eq_ignore_ascii_case("null") || (t.is_empty() && original.is_null()) {
        return Value::Null;
    }
    // A text cell keeps what was typed, spaces included, unless it reads
    // as a number and the cell held a number.
    let numeric = !matches!(original, Value::String(_));
    if numeric {
        if let Ok(i) = t.parse::<i64>() {
            return Value::from(i);
        }
        if let Ok(f) = t.parse::<f64>() {
            if f.is_finite() {
                return Value::from(f);
            }
        }
    }
    Value::String(text.to_string())
}

/// Binary data shows as "[blob: N bytes]" and can't be edited.
pub fn is_blob(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.strip_prefix("[blob: ")
            .and_then(|r| r.strip_suffix(" bytes]"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// "rows 51–100 of 230" for page `page` (from 0) of `size` rows.
pub fn page_label(page: usize, size: usize, shown: usize, total: i64) -> String {
    let total = total.max(0) as usize;
    if total == 0 || shown == 0 {
        return format!("No rows of {total}");
    }
    let start = page * size + 1;
    let end = page * size + shown;
    let group = |n: usize| crate::screens::editor::cells::group(n as i64);
    format!("rows {}–{} of {}", group(start), group(end), group(total))
}

/// The number of pages for `total` rows.
pub fn page_count(size: usize, total: i64) -> usize {
    (total.max(0) as usize).div_ceil(size.max(1)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pending_edits_and_resets() {
        let mut p = Pending::default();
        p.set("items", 3, "qty", &json!(5), json!(9));
        p.set("items", 4, "qty", &json!(1), json!(2));
        p.set("hero", 1, "name", &json!("A"), json!("B"));
        assert_eq!(p.len(), 3);
        assert_eq!(p.count_in("items"), 2);
        assert_eq!(p.get("items", 3, "qty"), Some(&json!(9)));
        // Editing again keeps the value from disk as the original, so
        // typing it back drops the edit.
        p.set("items", 3, "qty", &json!(9), json!(7));
        p.set("items", 3, "qty", &json!(7), json!(5));
        assert_eq!(p.get("items", 3, "qty"), None);
        assert_eq!(p.len(), 2);

        p.forget_rows("items", &[4]);
        let changes = p.changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].table, "hero");
        assert_eq!(changes[0].value, json!("B"));
        p.clear();
        assert!(p.is_empty());
    }

    #[test]
    fn edits_made_during_a_save_stay() {
        let mut p = Pending::default();
        p.set("items", 1, "qty", &json!(1), json!(2));
        p.set("items", 2, "qty", &json!(1), json!(2));
        let written = p.changes();
        p.set("items", 2, "qty", &json!(1), json!(1)); // taken back
        p.set("items", 1, "qty", &json!(1), json!(5));
        p.set("items", 3, "qty", &json!(1), json!(9));
        p.mark_saved(&written);
        assert_eq!(p.get("items", 1, "qty"), Some(&json!(5)));
        assert_eq!(p.get("items", 3, "qty"), Some(&json!(9)));
        // What was written is the value to compare with from now on.
        p.set("items", 1, "qty", &json!(1), json!(2));
        assert_eq!(p.len(), 1);
    }

    #[test]
    fn typed_text_follows_the_cell() {
        assert_eq!(parse_cell("42", &json!(1)), json!(42));
        assert_eq!(parse_cell("2.5", &json!(1)), json!(2.5));
        assert_eq!(
            parse_cell("42", &json!("x")),
            json!("42"),
            "text stays text"
        );
        assert_eq!(parse_cell("abc", &json!(1)), json!("abc"));
        assert_eq!(parse_cell("NULL", &json!(1)), Value::Null);
        assert_eq!(parse_cell("", &Value::Null), Value::Null);
        assert_eq!(parse_cell("", &json!("x")), json!(""));
        assert_eq!(parse_cell("7", &Value::Null), json!(7));
        assert_eq!(parse_cell("null", &json!("null")), json!("null"));
        assert_eq!(cell_text(&Value::Null), "NULL");
        assert_eq!(edit_text(&Value::Null), "");
        assert_eq!(cell_text(&json!("hi")), "hi");
        assert!(is_blob(&json!("[blob: 12 bytes]")));
        assert!(!is_blob(&json!("[blob: x bytes]")));
    }

    #[test]
    fn paging() {
        assert_eq!(page_label(0, 50, 50, 230), "rows 1–50 of 230");
        assert_eq!(page_label(4, 50, 30, 230), "rows 201–230 of 230");
        assert_eq!(page_label(0, 50, 0, 0), "No rows of 0");
        assert_eq!(page_label(20, 50, 50, 1_500), "rows 1,001–1,050 of 1,500");
        assert_eq!(page_count(50, 230), 5);
        assert_eq!(page_count(50, 0), 1);
        assert_eq!(page_count(50, 50), 1);
    }
}
