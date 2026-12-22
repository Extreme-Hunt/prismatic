//! Row-level reading and editing of SQLite save databases.

use crate::backup::BackupManager;
use crate::error::Result;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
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

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{}\")", table))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(columns)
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
    if columns.is_empty() {
        return Err(format!("Table '{table}' not found or has no columns").into());
    }

    let total_rows: i64 =
        conn.query_row(&format!("SELECT COUNT(*) FROM \"{}\"", table), [], |row| {
            row.get(0)
        })?;

    let sql = format!(
        "SELECT rowid, * FROM \"{}\" LIMIT {} OFFSET {}",
        table, limit, offset
    );
    let mut stmt = conn.prepare(&sql)?;
    let col_count = columns.len();
    let rows: Vec<TableRow> = stmt
        .query_map([], |row| {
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
/// Returns the number of rows changed.
pub fn update_rows(db: &Path, changes: &[CellChange]) -> Result<usize> {
    BackupManager::create_backup(db)?;
    let mut conn = Connection::open(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let mut affected = 0usize;
    for change in changes {
        let sql = format!(
            "UPDATE \"{}\" SET \"{}\" = ?1 WHERE rowid = ?2",
            change.table, change.column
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

/// Insert a row of default values into `table` and return its rowid.
pub fn insert_row(db: &Path, table: &str) -> Result<i64> {
    let conn = Connection::open(db)?;
    conn.execute(&format!("INSERT INTO \"{}\" DEFAULT VALUES", table), [])?;
    Ok(conn.last_insert_rowid())
}

/// Delete rows by rowid in one transaction, after backing up the database.
/// Returns the number of rows deleted.
pub fn delete_rows(db: &Path, table: &str, rowids: &[i64]) -> Result<usize> {
    BackupManager::create_backup(db)?;
    let mut conn = Connection::open(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut deleted = 0usize;
    for rowid in rowids {
        deleted += tx.execute(
            &format!("DELETE FROM \"{}\" WHERE rowid = ?1", table),
            params![rowid],
        )?;
    }
    tx.commit()?;
    Ok(deleted)
}
