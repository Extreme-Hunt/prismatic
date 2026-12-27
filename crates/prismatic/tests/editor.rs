//! Editor flows through the accessibility tree (egui_kittest, headless):
//! edit, see the change, save with a backup, undo, reload, and the changes
//! pane at narrow widths. Uses a synthetic RPG Maker MV game.

mod common;

use egui::{Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use prismatic::app::Screen;
use prismatic::prefs::Prefs;
use prismatic::App;
use prismatic_core::engines::rpg_maker_mv::RpgMakerMvPlugin;
use prismatic_core::engines::EnginePlugin;
use std::path::{Path, PathBuf};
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

/// Open the synthetic game from Recent games and the first save in it.
fn open(name: &str, size: (f32, f32)) -> (H, PathBuf, PathBuf) {
    let root = common::temp_dir(name);
    let game = common::mv_game(&root);
    let mut prefs = Prefs::default();
    prefs.add_recent("rpg-maker-mv", &game.to_string_lossy(), 1);
    let mut h = Harness::builder()
        .with_size(egui::vec2(size.0, size.1))
        .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs));
    h.run_steps(3);
    h.get_by_label_contains(&format!("{}, RPG Maker MV", common::GAME_NAME))
        .click();
    step_until(&mut h, "the editor", |h| {
        matches!(h.state().screen(), Screen::Editor(_))
    });
    step_until(&mut h, "the save list", |h| {
        h.query_by_label_contains("file1,").is_some()
    });
    h.get_by_label_contains("file1,").click();
    step_until(&mut h, "the save to open", |h| {
        h.state().editor().is_some_and(|e| e.document().is_some())
    });
    h.run_steps(3);
    let save = game.join("www").join("save").join("file1.rpgsave");
    (h, root, save)
}

fn type_into(h: &mut H, role: Role, label: &str, text: &str) {
    h.get_by_role_and_label(role, label).focus();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_role_and_label(role, label).type_text(text);
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(3);
}

fn gold_on_disk(save: &Path) -> i64 {
    let dir = save.ancestors().nth(3).unwrap();
    let data = RpgMakerMvPlugin.parse_save(save, dir).unwrap();
    data.currency.unwrap().amount
}

#[test]
fn edit_gold_shows_in_changes_and_save_writes_a_backup() {
    let (mut h, root, save) = open("save_flow", (1280.0, 800.0));
    assert!(common::backups(&save).is_empty());
    h.get_by_label("No unsaved changes");
    assert!(h
        .get_by_role_and_label(Role::Button, "Save")
        .accesskit_node()
        .is_disabled());

    type_into(&mut h, Role::TextInput, "Gold", "99999");
    assert_eq!(unsaved(&h), 1);
    h.get_by_label("1 unsaved change");
    h.get_by_label("Gold: 1,500 → 99,999");
    h.get_by_role_and_label(Role::Button, "Undo change to Gold");
    h.get_by_role_and_label(Role::Button, "Save").click();
    step_until(&mut h, "the save to finish", |h| {
        h.state().editor().is_some_and(|e| !e.is_saving()) && unsaved(h) == 0
    });
    assert_eq!(gold_on_disk(&save), 99999);
    assert_eq!(common::backups(&save).len(), 1, "a backup was kept");
    h.run_steps(2);
    h.get_by_label("No unsaved changes");
    h.get_by_label_contains("Backup kept in save_backups.");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn ctrl_z_undoes_and_ctrl_shift_z_redoes() {
    let (mut h, root, _save) = open("undo", (1280.0, 800.0));
    type_into(&mut h, Role::TextInput, "Gold", "42");
    assert_eq!(unsaved(&h), 1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert_eq!(unsaved(&h), 0);
    let doc = h.state().editor().unwrap().document().unwrap();
    assert_eq!(doc.data().currency.as_ref().unwrap().amount, 1500);
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(3);
    assert_eq!(unsaved(&h), 1);
    // The per-change undo button does the same for one change.
    h.get_by_role_and_label(Role::Button, "Undo change to Gold")
        .click();
    h.run_steps(3);
    assert_eq!(unsaved(&h), 0);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn reload_with_unsaved_changes_asks_first() {
    let (mut h, root, save) = open("reload", (1280.0, 800.0));
    type_into(&mut h, Role::TextInput, "Gold", "7");
    h.key_press_modifiers(Modifiers::COMMAND, Key::R);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 1);
    h.get_by_label("Reload and discard 1 unsaved change?");
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);
    assert_eq!(unsaved(&h), 1, "Cancel keeps the edit");

    // Meanwhile the file changes on disk.
    common::write_save(&save, common::save_raw(321));
    h.key_press_modifiers(Modifiers::COMMAND, Key::R);
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Reload and discard")
        .click();
    step_until(&mut h, "the reload", |h| {
        h.query_by_label("Changed on disk").is_some()
    });
    assert_eq!(unsaved(&h), 0);
    // The dialog lists the gold change with its old value.
    h.get_by_label("1500");
    let doc = h.state().editor().unwrap().document().unwrap();
    assert_eq!(doc.data().currency.as_ref().unwrap().amount, 321);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn saving_over_a_file_the_game_changed_asks_first() {
    let (mut h, root, save) = open("changed_on_disk", (1280.0, 800.0));
    common::write_save(&save, common::save_raw(321));
    type_into(&mut h, Role::TextInput, "Gold", "7");
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    step_until(&mut h, "the question", |h| {
        h.query_by_label("file1 changed on disk").is_some()
    });
    assert_eq!(gold_on_disk(&save), 321, "nothing is written yet");
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert_eq!(unsaved(&h), 1);

    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    step_until(&mut h, "the question", |h| {
        h.query_by_label("file1 changed on disk").is_some()
    });
    h.get_by_role_and_label(Role::Button, "Reload and discard")
        .click();
    step_until(&mut h, "the reload", |h| {
        h.query_by_label("Changed on disk").is_some()
    });
    assert_eq!(unsaved(&h), 0);
    let doc = h.state().editor().unwrap().document().unwrap();
    assert_eq!(doc.data().currency.as_ref().unwrap().amount, 321);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn switching_saves_with_unsaved_changes_offers_to_save() {
    let (mut h, root, save) = open("switch", (1280.0, 800.0));
    type_into(&mut h, Role::TextInput, "Gold", "555");
    h.get_by_label_contains("Save: file1,").click();
    h.run_steps(3);
    h.get_by_label_contains("file2,").click();
    h.run_steps(3);
    h.get_by_label("Save changes to file1?");
    h.get_by_role_and_label(Role::Button, "Discard changes");
    // Save, then switch.
    let save_button = h
        .query_all_by(|n| n.role() == Role::Button && n.label().as_deref() == Some("Save"))
        .last()
        .expect("the dialog's Save");
    save_button.click();
    step_until(&mut h, "file2 to open", |h| {
        h.state()
            .editor()
            .is_some_and(|e| e.selected_save_name() == Some("file2") && e.document().is_some())
    });
    assert_eq!(gold_on_disk(&save), 555);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn changes_that_do_not_fit_the_bar_are_listed_behind_a_button() {
    let (mut h, root, _save) = open("narrow", (900.0, 600.0));
    type_into(&mut h, Role::TextInput, "Gold", "10");
    assert!(h.query_by_label_contains("list every").is_none());
    for (field, value) in [
        ("Arden, Level", "20"),
        ("Mira, Level", "21"),
        ("Tobin, Level", "22"),
    ] {
        type_into(&mut h, Role::TextInput, field, value);
    }
    h.get_by_label("4 unsaved changes");
    // Save and Discard all keep their place.
    h.get_by_role_and_label(Role::Button, "Save");
    h.get_by_role_and_label(Role::Button, "Discard all");
    h.get_by_label_contains("list every unsaved change").click();
    h.run_steps(3);
    // The last one isn't in the bar, only in the list.
    let undo = h
        .query_all_by_label_contains("Undo change to")
        .last()
        .expect("the list's undo buttons");
    undo.click();
    h.run_steps(3);
    assert_eq!(unsaved(&h), 3);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(unsaved(&h), 3, "Esc only closes the list");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn inventory_quantity_edits_the_item_found_by_search() {
    let (mut h, root, _save) = open("inventory", (1280.0, 800.0));
    h.get_by_label_contains("Inventory").click();
    h.run_steps(3);
    // Search narrows the list to Ether; editing it must not touch Potion.
    type_into(&mut h, Role::TextInput, "Search by name or ID", "ether");
    h.get_by_role_and_label(Role::TextInput, "Ether quantity");
    assert!(h.query_by_label("Potion quantity").is_none());
    type_into(&mut h, Role::TextInput, "Ether quantity", "9");
    let doc = h.state().editor().unwrap().document().unwrap();
    let items = &doc.data().inventory.as_ref().unwrap().items;
    let qty = |name: &str| items.iter().find(|i| i.name == name).unwrap().quantity;
    assert_eq!(qty("Ether"), 9);
    assert_eq!(qty("Potion"), 12);
    // The raw tree has it too.
    assert_eq!(doc.get("/raw/party/_items/3"), Some(&serde_json::json!(9)));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn raw_edit_shows_in_the_changes_bar_and_saves() {
    let (mut h, root, save) = open("raw_edit", (1280.0, 800.0));
    h.get_by_role_and_label(Role::Button, "Raw").click();
    h.run_steps(3);
    h.get_by_label("party, 5 keys, collapsed").click();
    h.run_steps(2);
    // The tree has focus: Right opens "party", Down moves to "_gold".
    h.key_press(Key::ArrowRight);
    h.run_steps(2);
    h.get_by_label("_gold: 1500");
    h.key_press(Key::ArrowDown);
    h.run_steps(1);
    h.key_press(Key::Enter);
    h.run_steps(2);
    type_into(&mut h, Role::TextInput, "Edit party._gold", "777");
    assert_eq!(unsaved(&h), 1);
    h.get_by_label("1 unsaved change");
    // Labelled in words, like a section edit; the section follows.
    h.get_by_role_and_label(Role::Button, "Undo change to Gold");
    h.get_by_label("_gold: 777");
    let doc = h.state().editor().unwrap().document().unwrap();
    assert_eq!(doc.data().currency.as_ref().unwrap().amount, 777);

    let save_button = h
        .query_all_by(|n| n.role() == Role::Button && n.label().as_deref() == Some("Save"))
        .next()
        .unwrap();
    save_button.click();
    step_until(&mut h, "the save to finish", |h| unsaved(h) == 0);
    assert_eq!(gold_on_disk(&save), 777);
    assert_eq!(common::backups(&save).len(), 1);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn raw_search_finds_and_expands_matches() {
    let (mut h, root, _save) = open("raw_search", (1280.0, 800.0));
    h.get_by_role_and_label(Role::Button, "Raw").click();
    h.run_steps(3);
    assert!(h.query_by_label_contains("Tobin").is_none(), "collapsed");
    h.get_by_role_and_label(Role::TextInput, "Search keys and values")
        .focus();
    h.step();
    h.get_by_role_and_label(Role::TextInput, "Search keys and values")
        .type_text("tobin");
    step_until(&mut h, "the search", |h| {
        h.state()
            .editor()
            .is_some_and(|e| e.raw_state().matches() > 0 && !e.raw_state().is_searching())
    });
    h.run_steps(2);
    h.get_by_label("1 match");
    // The match is listed with its ancestors opened; other actors are not.
    h.get_by_label("_name: \"Tobin\"");
    h.get_by_label("actors, 1 key, expanded");
    assert!(h.query_by_label_contains("Arden").is_none());
    // Clearing the search shows the whole tree again, still expanded.
    h.get_by_role_and_label(Role::TextInput, "Search keys and values")
        .focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.key_press(Key::Backspace);
    h.run_steps(3);
    h.get_by_label("_name: \"Tobin\"");
    h.get_by_label("1, 11 keys, collapsed");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn batch_set_quantity_is_one_undo_step() {
    let (mut h, root, _save) = open("batch", (1280.0, 800.0));
    h.get_by_label_contains("Inventory").click();
    h.run_steps(3);
    // Ctrl+B selects everything shown, and again nothing.
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    h.run_steps(3);
    h.get_by_label("10 items selected");
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    h.run_steps(3);
    assert!(h.query_by_label_contains(" selected").is_none());
    h.get_by_label("Select Potion").click();
    h.run_steps(2);
    // The selection survives a search that hides it.
    type_into(&mut h, Role::TextInput, "Search by name or ID", "ether");
    h.get_by_label("Select Ether").click();
    h.run_steps(2);
    h.get_by_label("2 selected, 1 hidden by the search");
    type_into(&mut h, Role::TextInput, "Set quantity value", "99");
    h.get_by_role_and_label(Role::Button, "Apply to 2 items")
        .click();
    h.run_steps(3);
    assert_eq!(unsaved(&h), 2);
    let doc = h.state().editor().unwrap().document().unwrap();
    assert_eq!(doc.undo_len(), 1);
    assert_eq!(doc.undo_label(), Some("Set quantity to 99 for 2 items"));
    let items = &doc.data().inventory.as_ref().unwrap().items;
    let qty = |name: &str| items.iter().find(|i| i.name == name).unwrap().quantity;
    assert_eq!((qty("Potion"), qty("Ether"), qty("Hi-Potion")), (99, 99, 4));
    // One Ctrl+Z undoes both.
    h.key_press(Key::Escape);
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert_eq!(unsaved(&h), 0);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn debug_mode_turns_on_and_asks_before_turning_off() {
    let (mut h, root, _save) = open("debug", (1280.0, 800.0));
    let plugins = root.join(common::GAME_NAME).join("www").join("js");
    let plugin = plugins.join("plugins").join("SaveEditorDebug.js");
    step_until(&mut h, "the debug status", |h| {
        h.state().editor().is_some_and(|e| e.debug_on().is_some())
    });
    assert_eq!(h.state().editor().unwrap().debug_on(), Some(false));
    h.get_by_role_and_label(Role::CheckBox, "Debug mode")
        .click();
    step_until(&mut h, "debug mode on", |h| {
        h.state().editor().unwrap().debug_on() == Some(true)
    });
    assert!(plugin.exists());
    let list = std::fs::read_to_string(plugins.join("plugins.js")).unwrap();
    assert!(list.contains("SaveEditorDebug"));
    h.run_steps(2);
    h.get_by_label_contains("Debug mode is on: added www/js/plugins/SaveEditorDebug.js");
    h.get_by_label("F9");

    // Off asks first; Cancel leaves it on.
    h.get_by_role_and_label(Role::CheckBox, "Debug mode")
        .click();
    step_until(&mut h, "the confirmation", |h| {
        h.query_by_label("Turn off debug mode?").is_some()
    });
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert!(plugin.exists());
    h.get_by_role_and_label(Role::CheckBox, "Debug mode")
        .click();
    step_until(&mut h, "the confirmation", |h| {
        h.query_by_label("Turn off debug mode").is_some()
    });
    h.get_by_role_and_label(Role::Button, "Turn off debug mode")
        .click();
    step_until(&mut h, "debug mode off", |h| {
        h.state().editor().unwrap().debug_on() == Some(false)
    });
    assert!(!plugin.exists());
    let list = std::fs::read_to_string(plugins.join("plugins.js")).unwrap();
    assert!(!list.contains("SaveEditorDebug"));
    std::fs::remove_dir_all(&root).ok();
}

/// Gold 777 saved over 1500, so the save has one backup holding 1500.
fn saved_once(name: &str) -> (H, PathBuf, PathBuf) {
    let (mut h, root, save) = open(name, (1280.0, 800.0));
    type_into(&mut h, Role::TextInput, "Gold", "777");
    h.key_press(Key::Enter);
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    step_until(&mut h, "the save to finish", |h| {
        unsaved(h) == 0 && !h.state().editor().unwrap().is_saving()
    });
    assert_eq!(gold_on_disk(&save), 777);
    assert_eq!(common::backups(&save).len(), 1);
    (h, root, save)
}

fn open_backups(h: &mut H) {
    step_until(h, "the backup count", |h| {
        h.query_by_label("Backups, 1").is_some()
    });
    h.get_by_label("Backups, 1").click();
    step_until(h, "the backups", |h| {
        h.query_by_label_contains("Compare with the backup from")
            .is_some()
    });
}

#[test]
fn compare_against_a_backup_shows_the_changed_value() {
    let (mut h, root, _save) = saved_once("compare");
    open_backups(&mut h);
    h.get_by_label_contains("Compare with the backup from")
        .click();
    step_until(&mut h, "the comparison", |h| {
        h.query_by_label("Gold: 777 in the open save, 1500 in the other file, differs")
            .is_some()
    });
    assert_eq!(h.state().dialog_count(), 0, "a page, not a dialog");
    // The raw diff names the same change, with signs.
    h.get_by_role_and_label(Role::Button, "Raw lines").click();
    h.run_steps(2);
    h.get_by_label("removed: \"_gold\": 777,");
    h.get_by_label("added: \"_gold\": 1500,");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn restore_asks_first_and_reloads() {
    let (mut h, root, save) = saved_once("restore");
    open_backups(&mut h);
    h.get_by_label_contains("Restore the backup from").click();
    step_until(&mut h, "the confirmation", |h| {
        h.query_by_label("The current file is backed up first.")
            .is_some()
    });
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert_eq!(gold_on_disk(&save), 777, "Cancel leaves the file alone");

    h.get_by_label_contains("Restore the backup from").click();
    step_until(&mut h, "the confirmation", |h| {
        h.query_by_label("Restore backup").is_some()
    });
    h.get_by_role_and_label(Role::Button, "Restore backup")
        .click();
    step_until(&mut h, "the restored save", |h| {
        let doc = h.state().editor().unwrap().document().unwrap();
        doc.data().currency.as_ref().unwrap().amount == 1500
    });
    assert_eq!(gold_on_disk(&save), 1500);
    assert_eq!(
        common::backups(&save).len(),
        2,
        "the 777 file was backed up"
    );
    // The Backups page lists both.
    step_until(&mut h, "the new backup in the list", |h| {
        h.query_all_by_label_contains("Compare with the backup from")
            .count()
            == 2
    });
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn an_xml_save_opens_read_only() {
    let root = common::temp_dir("xml_read_only");
    let saves = root.join("Sample Saves");
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::write(saves.join("slot1.xml"), "<save><gold>5</gold></save>").unwrap();
    let mut prefs = Prefs::default();
    prefs.add_recent("unity", &saves.to_string_lossy(), 1);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs));
    h.run_steps(3);
    h.get_by_label_contains("Sample Saves, Unity").click();
    step_until(&mut h, "the save list", |h| {
        h.query_by_label_contains("slot1,").is_some()
    });
    h.get_by_label_contains("slot1,").click();
    step_until(&mut h, "the save to open", |h| {
        h.state().editor().is_some_and(|e| e.document().is_some())
    });
    let doc = h.state().editor().unwrap().document().unwrap();
    assert!(!doc.is_editable("/raw/save/gold"));
    assert!(!doc.is_editable("/variables/0/value"));
    std::fs::remove_dir_all(&root).ok();
}
