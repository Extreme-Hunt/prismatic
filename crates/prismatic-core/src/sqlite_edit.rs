//! Row-level reading and editing of SQLite save databases.

use crate::backup::BackupManager;
use crate::engines::sqlite::{open_existing, quote_ident};
use crate::error::{CoreError, Result};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{params, params_from_iter, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableRow {
    pub values: Vec<serde_json::Value>,
}

/// A page of rows. `columns[0]` is always `rowid`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<TableRow>,
    pub total_rows: i64,
}

/// A new value for one cell, addressed by table, rowid and column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellChange {
    pub table: String,
    pub rowid: i64,
    pub column: String,
    pub value: serde_json::Value,
}

fn sqlite_value_to_json(value: ValueRef<'_>) -> serde_json::Value {
    let bytes = |b: &[u8]| serde_json::Value::String(format!("[blob: {} bytes]", b.len()));
    match value {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(v) => v.into(),
        ValueRef::Real(v) => serde_json::json!(v),
        // Text in another encoding can't be edited without damaging it.
        ValueRef::Text(t) => std::str::from_utf8(t).map_or_else(|_| bytes(t), |t| t.into()),
        ValueRef::Blob(b) => bytes(b),
    }
}

/// How to address the rows of a table.
struct Layout {
    /// The name that means SQLite's own row number here.
    rowid: &'static str,
    /// The columns that can be written; computed ones are left out.
    columns: Vec<String>,
}

/// The layout of `table`, after checking it is a table in `sqlite_master`.
fn layout(conn: &Connection, table: &str) -> Result<Layout> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(CoreError::UnknownTable(table.to_string()));
    }
    // Not `table_info`, which hides computed columns.
    let mut stmt = conn.prepare(&format!("PRAGMA table_xinfo({})", quote_ident(table)))?;
    let all = stmt
        .query_map([], |row| Ok((row.get(1)?, row.get(6)?)))?
        .collect::<rusqlite::Result<Vec<(String, i64)>>>()?;
    let without_rowid: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list
         WHERE schema = 'main' AND name = ?1 AND wr = 1)",
        [table],
        |row| row.get(0),
    )?;
    // A column of the table with one of these names hides the row number.
    let rowid = ["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|name| !all.iter().any(|(c, _)| c.eq_ignore_ascii_case(name)))
        .filter(|_| !without_rowid)
        .ok_or("this table has no row numbers, so Prismatic can't show or edit its rows")?;
    let columns = all
        .into_iter()
        .filter(|(_, hidden)| *hidden == 0)
        .map(|(name, _)| name)
        .collect();
    Ok(Layout { rowid, columns })
}

/// Check that every change names an existing table and column. Returns the
/// name of the row number in each table.
fn check_changes<'a>(
    conn: &Connection,
    changes: &'a [CellChange],
) -> Result<HashMap<&'a str, &'static str>> {
    let mut known: HashMap<&str, Layout> = HashMap::new();
    for change in changes {
        if !known.contains_key(change.table.as_str()) {
            known.insert(&change.table, layout(conn, &change.table)?);
        }
        if !known[change.table.as_str()]
            .columns
            .contains(&change.column)
        {
            return Err(CoreError::UnknownColumn {
                table: change.table.clone(),
                column: change.column.clone(),
            });
        }
    }
    Ok(known.into_iter().map(|(t, l)| (t, l.rowid)).collect())
}

/// Read `limit` rows of `table` starting at `offset`.
pub fn query_table(
    db: &Path,
    table: &str,
    offset: usize,
    limit: usize,
) -> Result<TableQueryResult> {
    let conn = open_existing(db)?;
    let Layout { rowid, columns } = layout(&conn, table)?;
    let quoted = quote_ident(table);

    let total_rows: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {quoted}"), [], |row| {
        row.get(0)
    })?;

    // By name: `*` would add the computed columns and shift the others.
    let names: String = columns
        .iter()
        .map(|c| format!(", {}", quote_ident(c)))
        .collect();
    let mut stmt = conn.prepare(&format!(
        "SELECT {rowid}{names} FROM {quoted} LIMIT ?1 OFFSET ?2"
    ))?;
    let rows = stmt
        .query_map(params![limit as i64, offset as i64], |row| {
            let values = (0..=columns.len())
                .map(|i| row.get_ref(i).map(sqlite_value_to_json))
                .collect::<rusqlite::Result<_>>()?;
            Ok(TableRow { values })
        })?
        .collect::<rusqlite::Result<Vec<TableRow>>>()?;

    let mut all_columns = vec!["rowid".to_string()];
    all_columns.extend(columns);
    Ok(TableQueryResult {
        columns: all_columns,
        rows,
        total_rows,
    })
}

/// A new cell value, as SQLite stores it.
fn json_to_sqlite(value: &serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Integer(i64::from(*b)),
        serde_json::Value::String(s) => Value::Text(s.clone()),
        serde_json::Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => Value::Integer(i),
            (None, Some(f)) => Value::Real(f),
            (None, None) => Value::Text(n.to_string()),
        },
        other => Value::Text(other.to_string()),
    }
}

/// Apply cell changes in one transaction, after backing up the database.
/// Every table and column is checked before anything is written, and if a
/// row isn't there any more nothing is. Returns the number of cells changed.
pub fn update_rows(db: &Path, changes: &[CellChange]) -> Result<usize> {
    let mut conn = open_existing(db)?;
    let rowids = check_changes(&conn, changes)?;
    // One statement per row: changing a primary key gives the row another
    // number, so a second statement wouldn't find it.
    let mut rows: BTreeMap<(&str, i64), Vec<&CellChange>> = BTreeMap::new();
    for change in changes {
        rows.entry((&change.table, change.rowid))
            .or_default()
            .push(change);
    }
    // Locked before the backup, so no write by the game falls in between.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    BackupManager::create_database_backup(db)?;
    for ((table, rowid), cells) in rows {
        let set: Vec<String> = cells
            .iter()
            .map(|c| format!("{} = ?", quote_ident(&c.column)))
            .collect();
        let sql = format!(
            "UPDATE {} SET {} WHERE {} = {rowid}",
            quote_ident(table),
            set.join(", "),
            rowids[table],
        );
        let changed = tx.execute(
            &sql,
            params_from_iter(cells.iter().map(|c| json_to_sqlite(&c.value))),
        )?;
        if changed != 1 {
            return Err(format!("row {rowid} of {table} isn't in the database any more").into());
        }
    }
    tx.commit()?;
    Ok(changes.len())
}

/// Insert a row of default values into `table`, after backing up the
/// database, and return its rowid.
pub fn insert_row(db: &Path, table: &str) -> Result<i64> {
    let mut conn = open_existing(db)?;
    layout(&conn, table)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    BackupManager::create_database_backup(db)?;
    tx.execute(
        &format!("INSERT INTO {} DEFAULT VALUES", quote_ident(table)),
        [],
    )?;
    let rowid = tx.last_insert_rowid();
    tx.commit()?;
    Ok(rowid)
}

/// Delete rows by rowid in one transaction, after backing up the database.
/// Returns the number of rows deleted.
pub fn delete_rows(db: &Path, table: &str, rowids: &[i64]) -> Result<usize> {
    let mut conn = open_existing(db)?;
    let Layout { rowid, .. } = layout(&conn, table)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    BackupManager::create_database_backup(db)?;
    let sql = format!("DELETE FROM {} WHERE {rowid} = ?1", quote_ident(table));
    let mut deleted = 0usize;
    for rowid in rowids {
        deleted += tx.execute(&sql, params![rowid])?;
    }
    tx.commit()?;
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    /// Names that break naive `"{}"` interpolation.
    const TRICKY_TABLE: &str = r#"inv"en tory; DROP TABLE x"#;
    const TRICKY_COLUMN: &str = r#"qty"" ]`"#;

    fn sample_db(name: &str) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("prismatic_sqlite_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("sample.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE x (id INTEGER);
             CREATE TABLE {t} (name TEXT DEFAULT 'Potion', {c} INTEGER DEFAULT 1);
             INSERT INTO {t} (name, {c}) VALUES ('Hero', 3), ('Ether', 5);",
            t = quote_ident(TRICKY_TABLE),
            c = quote_ident(TRICKY_COLUMN),
        ))
        .unwrap();
        (dir, db)
    }

    fn table_exists(db: &Path, table: &str) -> bool {
        Connection::open(db)
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = ?1)",
                [table],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn quote_ident_doubles_quotes() {
        assert_eq!(quote_ident("plain"), r#""plain""#);
        assert_eq!(quote_ident(r#"a"b"#), r#""a""b""#);
    }

    #[test]
    fn tricky_names_query_update_insert_delete() {
        let (dir, db) = sample_db("tricky");

        let page = query_table(&db, TRICKY_TABLE, 0, 10).unwrap();
        assert_eq!(page.columns, ["rowid", "name", TRICKY_COLUMN]);
        assert_eq!(page.total_rows, 2);
        assert_eq!(page.rows[0].values[1], json!("Hero"));

        let changed = update_rows(
            &db,
            &[CellChange {
                table: TRICKY_TABLE.into(),
                rowid: 1,
                column: TRICKY_COLUMN.into(),
                value: json!(99),
            }],
        )
        .unwrap();
        assert_eq!(changed, 1);
        let page = query_table(&db, TRICKY_TABLE, 0, 1).unwrap();
        assert_eq!(page.rows.len(), 1, "limit is applied");
        assert_eq!(page.rows[0].values[2], json!(99));

        let rowid = insert_row(&db, TRICKY_TABLE).unwrap();
        assert_eq!(query_table(&db, TRICKY_TABLE, 0, 10).unwrap().total_rows, 3);
        assert_eq!(delete_rows(&db, TRICKY_TABLE, &[rowid]).unwrap(), 1);
        assert_eq!(query_table(&db, TRICKY_TABLE, 0, 10).unwrap().total_rows, 2);

        // The engine's table overview handles the same names.
        use crate::engines::EnginePlugin;
        let overview = crate::engines::sqlite::SqlitePlugin
            .parse_save(&db, &dir)
            .unwrap();
        let tricky = overview
            .raw
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == TRICKY_TABLE)
            .expect("tricky table listed");
        assert_eq!(tricky["row_count"], json!(2));

        assert!(
            table_exists(&db, "x"),
            "injection must not drop other tables"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unknown_table_and_column_are_rejected() {
        let (dir, db) = sample_db("unknown");
        let injected = r#"x" ; DROP TABLE x; --"#;
        assert!(matches!(
            query_table(&db, injected, 0, 10),
            Err(CoreError::UnknownTable(_))
        ));
        assert!(matches!(
            insert_row(&db, "sqlite_master"),
            Err(CoreError::UnknownTable(_))
        ));
        assert!(matches!(
            delete_rows(&db, injected, &[1]),
            Err(CoreError::UnknownTable(_))
        ));
        let bad_column = update_rows(
            &db,
            &[CellChange {
                table: TRICKY_TABLE.into(),
                rowid: 1,
                column: r#"name" = 'x', "qty"#.into(),
                value: json!(1),
            }],
        );
        assert!(matches!(bad_column, Err(CoreError::UnknownColumn { .. })));
        assert!(table_exists(&db, "x"));
        // Rejected edits take no backup.
        assert!(!dir.join("save_backups").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn every_write_takes_a_backup_first() {
        let (dir, db) = sample_db("backups");
        let backups = || BackupManager::list_backups(&db).unwrap().len();
        assert_eq!(backups(), 0);

        let before = std::fs::read(&db).unwrap();
        insert_row(&db, "x").unwrap();
        let after_insert = BackupManager::list_backups(&db).unwrap();
        assert_eq!(after_insert.len(), 1, "insert takes a backup");
        assert_eq!(std::fs::read(&after_insert[0].path).unwrap(), before);

        delete_rows(&db, "x", &[1]).unwrap();
        update_rows(
            &db,
            &[CellChange {
                table: TRICKY_TABLE.into(),
                rowid: 1,
                column: "name".into(),
                value: json!("Player"),
            }],
        )
        .unwrap();
        assert_eq!(backups(), 3, "delete and update take backups too");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn db_with(name: &str, sql: &str) -> (PathBuf, PathBuf) {
        let (dir, _) = sample_db(name);
        let db = dir.join("other.db");
        Connection::open(&db).unwrap().execute_batch(sql).unwrap();
        (dir, db)
    }

    fn change(rowid: i64, column: &str, value: serde_json::Value) -> CellChange {
        CellChange {
            table: "t".into(),
            rowid,
            column: column.into(),
            value,
        }
    }

    fn rows(db: &Path) -> Vec<Vec<serde_json::Value>> {
        let page = query_table(db, "t", 0, 10).unwrap();
        page.rows.into_iter().map(|r| r.values).collect()
    }

    #[test]
    fn a_new_primary_key_takes_the_rows_other_edits_along() {
        let (dir, db) = db_with(
            "new_key",
            "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'Hero');",
        );
        let changes = [
            change(1, "id", json!(100)),
            change(1, "name", json!("Mage")),
        ];
        assert_eq!(update_rows(&db, &changes).unwrap(), 2);
        assert_eq!(rows(&db), [[json!(100), json!(100), json!("Mage")]]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_edit_of_a_deleted_row_saves_nothing() {
        let (dir, db) = db_with(
            "deleted_row",
            "CREATE TABLE t (name TEXT); INSERT INTO t VALUES ('Hero');",
        );
        let changes = [
            change(1, "name", json!("Mage")),
            change(7, "name", json!("x")),
        ];
        let error = update_rows(&db, &changes).unwrap_err().to_string();
        assert!(error.contains("row 7 of t"), "{error}");
        assert_eq!(rows(&db), [[json!(1), json!("Hero")]]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn computed_columns_do_not_shift_the_others() {
        let (dir, db) = db_with(
            "computed",
            "CREATE TABLE t (hp INT, twice INT AS (hp * 2), gold INT);
             INSERT INTO t (hp, gold) VALUES (10, 999);",
        );
        let page = query_table(&db, "t", 0, 10).unwrap();
        assert_eq!(page.columns, ["rowid", "hp", "gold"]);
        assert_eq!(rows(&db), [[json!(1), json!(10), json!(999)]]);
        update_rows(&db, &[change(1, "gold", json!(5))]).unwrap();
        assert_eq!(rows(&db), [[json!(1), json!(10), json!(5)]]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_column_called_rowid_is_not_the_row_number() {
        let (dir, db) = db_with(
            "rowid_column",
            "CREATE TABLE t (RowId INTEGER, name TEXT);
             INSERT INTO t VALUES (7, 'a'), (7, 'b'), (8, 'c');",
        );
        assert_eq!(rows(&db)[1], [json!(2), json!(7), json!("b")]);
        update_rows(&db, &[change(2, "name", json!("B"))]).unwrap();
        assert_eq!(delete_rows(&db, "t", &[1]).unwrap(), 1);
        assert_eq!(
            rows(&db),
            [
                [json!(2), json!(7), json!("B")],
                [json!(3), json!(8), json!("c")]
            ]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_table_without_row_numbers_says_so() {
        let (dir, db) = db_with(
            "without_rowid",
            "CREATE TABLE t (k TEXT PRIMARY KEY, v) WITHOUT ROWID; INSERT INTO t VALUES ('a', 1);",
        );
        for error in [
            query_table(&db, "t", 0, 10).unwrap_err(),
            delete_rows(&db, "t", &[1]).unwrap_err(),
        ] {
            assert!(error.to_string().contains("no row numbers"), "{error}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_database_is_not_created() {
        let (dir, _) = sample_db("missing_db");
        let gone = dir.join("gone.db");
        assert!(query_table(&gone, "t", 0, 10).is_err());
        use crate::engines::EnginePlugin;
        assert!(crate::engines::sqlite::SqlitePlugin
            .parse_save(&gone, &dir)
            .is_err());
        assert!(!gone.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn text_in_another_encoding_shows_as_binary() {
        let (dir, db) = db_with(
            "encoding",
            "CREATE TABLE t (name TEXT); INSERT INTO t VALUES (CAST(x'83658358' AS TEXT));",
        );
        assert_eq!(rows(&db), [[json!(1), json!("[blob: 4 bytes]")]]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
