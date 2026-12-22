//! Row-level reading and editing of SQLite save databases.

use crate::backup::BackupManager;
use crate::engines::sqlite::quote_ident;
use crate::error::{CoreError, Result};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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

fn sqlite_value_to_json(row: &rusqlite::Row, idx: usize) -> serde_json::Value {
    if let Ok(v) = row.get::<_, i64>(idx) {
        serde_json::Value::Number(v.into())
    } else if let Ok(v) = row.get::<_, f64>(idx) {
        serde_json::json!(v)
    } else if let Ok(v) = row.get::<_, String>(idx) {
        serde_json::Value::String(v)
    } else if let Ok(v) = row.get::<_, Vec<u8>>(idx) {
        serde_json::Value::String(format!("[blob: {} bytes]", v.len()))
    } else {
        serde_json::Value::Null
    }
}

/// Columns of `table`, after checking it is a table in `sqlite_master`.
fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(CoreError::UnknownTable(table.to_string()));
    }
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", quote_ident(table)))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(columns)
}

/// Check that every change names an existing table and column.
fn check_changes(conn: &Connection, changes: &[CellChange]) -> Result<()> {
    let mut known: HashMap<&str, Vec<String>> = HashMap::new();
    for change in changes {
        if !known.contains_key(change.table.as_str()) {
            known.insert(&change.table, table_columns(conn, &change.table)?);
        }
        if !known[change.table.as_str()].contains(&change.column) {
            return Err(CoreError::UnknownColumn {
                table: change.table.clone(),
                column: change.column.clone(),
            });
        }
    }
    Ok(())
}

/// Read `limit` rows of `table` starting at `offset`.
pub fn query_table(
    db: &Path,
    table: &str,
    offset: usize,
    limit: usize,
) -> Result<TableQueryResult> {
    let conn = Connection::open(db)?;
    let columns = table_columns(&conn, table)?;
    let quoted = quote_ident(table);

    let total_rows: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {quoted}"), [], |row| {
        row.get(0)
    })?;

    let mut stmt = conn.prepare(&format!("SELECT rowid, * FROM {quoted} LIMIT ?1 OFFSET ?2"))?;
    let col_count = columns.len();
    let rows: Vec<TableRow> = stmt
        .query_map(params![limit as i64, offset as i64], |row| {
            let values = (0..=col_count)
                .map(|i| sqlite_value_to_json(row, i))
                .collect();
            Ok(TableRow { values })
        })?
        .filter_map(|r| r.ok())
        .collect();

    let mut all_columns = vec!["rowid".to_string()];
    all_columns.extend(columns);
    Ok(TableQueryResult {
        columns: all_columns,
        rows,
        total_rows,
    })
}

/// Apply cell changes in one transaction, after backing up the database.
/// Every table and column is checked before anything is written. Returns
/// the number of rows changed.
pub fn update_rows(db: &Path, changes: &[CellChange]) -> Result<usize> {
    let mut conn = Connection::open(db)?;
    check_changes(&conn, changes)?;
    BackupManager::create_backup(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let mut affected = 0usize;
    for change in changes {
        let sql = format!(
            "UPDATE {} SET {} = ?1 WHERE rowid = ?2",
            quote_ident(&change.table),
            quote_ident(&change.column)
        );
        let rows = match &change.value {
            serde_json::Value::Null => {
                tx.execute(&sql, params![rusqlite::types::Null, change.rowid])
            }
            serde_json::Value::Bool(b) => tx.execute(&sql, params![*b as i64, change.rowid]),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    tx.execute(&sql, params![i, change.rowid])
                } else if let Some(f) = n.as_f64() {
                    tx.execute(&sql, params![f, change.rowid])
                } else {
                    tx.execute(&sql, params![n.to_string(), change.rowid])
                }
            }
            serde_json::Value::String(s) => tx.execute(&sql, params![s, change.rowid]),
            other => tx.execute(&sql, params![other.to_string(), change.rowid]),
        }?;
        affected += rows;
    }
    tx.commit()?;
    Ok(affected)
}

/// Insert a row of default values into `table`, after backing up the
/// database, and return its rowid.
pub fn insert_row(db: &Path, table: &str) -> Result<i64> {
    let conn = Connection::open(db)?;
    table_columns(&conn, table)?;
    BackupManager::create_backup(db)?;
    conn.execute(
        &format!("INSERT INTO {} DEFAULT VALUES", quote_ident(table)),
        [],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Delete rows by rowid in one transaction, after backing up the database.
/// Returns the number of rows deleted.
pub fn delete_rows(db: &Path, table: &str, rowids: &[i64]) -> Result<usize> {
    let mut conn = Connection::open(db)?;
    table_columns(&conn, table)?;
    BackupManager::create_backup(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sql = format!("DELETE FROM {} WHERE rowid = ?1", quote_ident(table));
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
}
