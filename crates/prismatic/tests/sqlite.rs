//! The SQLite grid through the accessibility tree (egui_kittest, headless):
//! edit a cell, save with a backup; delete rows only after confirming.
//! Uses a synthetic database in a temp folder.

mod common;

use egui::{Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use prismatic::prefs::Prefs;
use prismatic::App;
use rusqlite::types::Value;
use std::path::PathBuf;
use std::time::Duration;

type H = Harness<'static, App>;

fn step_until(h: &mut H, what: &str, done: impl Fn(&H) -> bool) {
    for _ in 0..400 {
        h.step();
        if done(h) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}; tree: {:#?}", h.root());
}

fn unsaved(h: &H) -> usize {
    h.state().editor().map_or(0, |e| e.unsaved_count())
}

/// The app with the test database open on its items table.
fn open(name: &str) -> (H, PathBuf, PathBuf) {
    let root = common::temp_dir(name);
    let db = common::sqlite_save(&root, 3);
    let mut prefs = Prefs::default();
    let dir = db.parent().unwrap().to_string_lossy().to_string();
    prefs.add_recent("sqlite", &dir, 1);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs));
    h.run_steps(3);
    h.get_by_label_contains(&format!("{}, SQLite", common::DB_FOLDER))
        .click();
    step_until(&mut h, "the save list", |h| {
        h.query_by_label_contains("progress,").is_some()
    });
    h.get_by_label_contains("progress,").click();
    step_until(&mut h, "the first table", |h| {
        h.query_by_label("name of row 1: Arden").is_some()
    });
    h.get_by_label("items, 3 rows").click();
    step_until(&mut h, "the items", |h| {
        h.query_by_label("qty of row 1: 12").is_some()
    });
    (h, root, db)
}

#[test]
fn edit_a_cell_then_save_writes_it_with_a_backup() {
    let (mut h, root, db) = open("sqlite_edit");
    h.get_by_label("qty of row 1: 12").click();
    step_until(&mut h, "the edit field", |h| {
        h.query_by_label("Edit qty of row 1").is_some()
    });
    h.run_steps(1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_label("Edit qty of row 1").type_text("99");
    h.key_press(Key::Enter);
    h.run_steps(3);
    h.get_by_label("qty of row 1: 99, changed");
    h.get_by_label("1 unsaved change");
    h.get_by_label("items, 3 rows, 1 unsaved change");
    assert_eq!(unsaved(&h), 1);
    assert_eq!(
        common::db_value(&db, "SELECT qty FROM items WHERE rowid = 1"),
        Value::Integer(12)
    );

    // Esc cancels an edit.
    h.get_by_label("name of row 2: Ether").click();
    step_until(&mut h, "the edit field", |h| {
        h.query_by_label("Edit name of row 2").is_some()
    });
    h.run_steps(1);
    h.get_by_label("Edit name of row 2").type_text("zzz");
    h.key_press(Key::Escape);
    h.run_steps(3);
    h.get_by_label("name of row 2: Ether");
    assert_eq!(unsaved(&h), 1);

    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    step_until(&mut h, "the save to finish", |h| {
        unsaved(h) == 0 && !h.state().editor().unwrap().is_saving()
    });
    assert_eq!(
        common::db_value(&db, "SELECT qty FROM items WHERE rowid = 1"),
        Value::Integer(99)
    );
    assert_eq!(common::backups(&db).len(), 1);
    step_until(&mut h, "the page read again", |h| {
        h.query_by_label("qty of row 1: 99").is_some()
    });
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn deleting_rows_asks_first() {
    let (mut h, root, db) = open("sqlite_delete");
    let count = || common::db_value(&db, "SELECT COUNT(*) FROM items");
    h.get_by_label("Select row 2").click();
    h.get_by_label("Select row 3").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Delete 2 rows…")
        .click();
    step_until(&mut h, "the confirmation", |h| {
        h.query_by_label("Delete 2 rows from items?").is_some()
    });
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert_eq!(count(), Value::Integer(3), "Cancel deletes nothing");
    assert!(common::backups(&db).is_empty());

    h.get_by_role_and_label(Role::Button, "Delete 2 rows…")
        .click();
    step_until(&mut h, "the confirmation", |h| {
        h.query_by_label("Delete 2 rows from items?").is_some()
    });
    h.get_by_role_and_label(Role::Button, "Delete 2 rows")
        .click();
    step_until(&mut h, "the rows to go", |h| {
        h.query_by_label("items, 1 row").is_some()
    });
    assert_eq!(count(), Value::Integer(1));
    assert_eq!(common::backups(&db).len(), 1);
    h.get_by_label_contains("Deleted 2 rows from items.");

    // Add row writes at once, after another backup.
    h.get_by_role_and_label(Role::Button, "Add row").click();
    step_until(&mut h, "the new row", |h| {
        h.query_by_label("items, 2 rows").is_some()
    });
    assert_eq!(count(), Value::Integer(2));
    assert_eq!(common::backups(&db).len(), 2);
    std::fs::remove_dir_all(&root).ok();
}

fn focused_label(h: &H) -> Option<String> {
    h.query_all_by(|n| n.is_focused())
        .next()
        .and_then(|n| n.accesskit_node().label())
}

#[test]
fn keyboard_moves_the_cell_cursor_and_edits() {
    let (mut h, root, _db) = open("sqlite_keys");
    h.get_by_label("name of row 1: Potion").focus();
    h.run_steps(2);

    h.key_press(Key::ArrowRight);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("qty of row 1: 12"));
    h.key_press(Key::ArrowDown);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("qty of row 2: 19"));
    h.key_press(Key::ArrowLeft);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("name of row 2: Ether"));
    h.key_press(Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("name of row 1: Potion"));

    // Tab goes along the row, then wraps to the next one.
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("qty of row 1: 12"));
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("name of row 2: Ether"));
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("qty of row 1: 12"));

    // Enter edits; Esc cancels and the cursor stays on the cell.
    h.key_press(Key::Enter);
    step_until(&mut h, "the edit field", |h| {
        h.query_by_label("Edit qty of row 1").is_some()
    });
    h.run_steps(1);
    h.get_by_label("Edit qty of row 1").type_text("5");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(focused_label(&h).as_deref(), Some("qty of row 1: 12"));
    assert_eq!(unsaved(&h), 0);

    // Tab while editing keeps the value and moves on.
    h.key_press(Key::Enter);
    step_until(&mut h, "the edit field", |h| {
        h.query_by_label("Edit qty of row 1").is_some()
    });
    h.run_steps(1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_label("Edit qty of row 1").type_text("40");
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert_eq!(unsaved(&h), 1);
    assert_eq!(focused_label(&h).as_deref(), Some("name of row 2: Ether"));
    std::fs::remove_dir_all(&root).ok();
}
