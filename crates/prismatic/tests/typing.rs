//! Text typed into a field is never lost without asking: whether its cell
//! is scrolled out of view, the window is closed or the text can't be used.
//! Also how long, read-only and changed-on-disk lists behave. Synthetic
//! saves in temp folders.

mod common;

use egui::{Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use prismatic::app::Screen;
use prismatic::prefs::Prefs;
use prismatic::App;
use serde_json::{json, Value};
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

/// Open the recent game at `dir`, then its save `save`.
fn open_recent(engine: &str, dir: &Path, name: &str, save: &str) -> H {
    let mut prefs = Prefs::default();
    prefs.add_recent(engine, &dir.to_string_lossy(), 1);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs));
    h.run_steps(3);
    h.get_by_label_contains(name).click();
    step_until(&mut h, "the save list", |h| {
        h.query_by_label_contains(save).is_some()
    });
    h.get_by_label_contains(save).click();
    step_until(&mut h, "the save to open", |h| {
        h.state().editor().is_some_and(|e| e.document().is_some())
    });
    h.run_steps(3);
    h
}

/// The synthetic RPG Maker MV game, with its first save holding `raw`.
fn open(test: &str, raw: Value) -> (H, PathBuf, PathBuf) {
    let root = common::temp_dir(test);
    let game = common::mv_game(&root);
    let save = game.join("www").join("save").join("file1.rpgsave");
    common::write_save(&save, raw);
    let name = format!("{}, RPG Maker MV", common::GAME_NAME);
    let h = open_recent("rpg-maker-mv", &game, &name, "file1,");
    (h, root, save)
}

/// A save with variables 1 to `n`, each holding its number plus `add`.
fn with_variables(n: usize, add: usize) -> Value {
    let mut raw = common::save_raw(1500);
    raw["variables"]["_data"]["@a"] = (0..=n).map(|i| json!(i + add)).collect();
    raw
}

/// Type without leaving the field.
fn type_only(h: &mut H, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    h.run_steps(2);
}

fn wheel(h: &mut H, lines: f32) {
    h.hover_at(egui::pos2(500.0, 450.0));
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, lines),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(20);
}

/// The first field of the open list whose name starts with `prefix`.
fn first_field(h: &H, prefix: &str) -> String {
    h.query_all_by(|n| {
        n.role() == Role::TextInput && n.label().is_some_and(|l| l.starts_with(prefix))
    })
    .next()
    .and_then(|n| n.accesskit_node().label())
    .expect("a field")
}

/// Press the window's close button. Returns whether the app refused.
fn close_window(h: &mut H) -> bool {
    let root = egui::ViewportId::ROOT;
    let viewport = |h: &mut H, events| {
        h.input_mut().viewports.entry(root).or_default().events = events;
    };
    viewport(h, vec![egui::ViewportEvent::Close]);
    h.step();
    viewport(h, Vec::new());
    let refused = h.output().viewport_output.get(&root).is_some_and(|v| {
        v.commands
            .iter()
            .any(|c| matches!(c, egui::ViewportCommand::CancelClose))
    });
    h.run_steps(3);
    refused
}

fn save_and_wait(h: &mut H) {
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(3);
    step_until(h, "the save to finish", |h| {
        !h.state().editor().unwrap().is_saving()
    });
    h.run_steps(2);
}

#[test]
fn closing_the_window_while_typing_asks_once() {
    let (mut h, root, _save) = open("typing_close", common::save_raw(1500));
    type_only(&mut h, "Gold", "99999");
    assert!(close_window(&mut h), "the window stays open");
    assert_eq!(unsaved(&h), 1, "the typed value is in the save");
    h.get_by_label("Save changes to file1?");
    assert_eq!(h.state().dialog_count(), 1);
    // Closing again doesn't stack another question.
    assert!(close_window(&mut h));
    assert_eq!(h.state().dialog_count(), 1);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);
    assert!(close_window(&mut h));
    assert_eq!(h.state().dialog_count(), 1, "asked again after Cancel");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn text_in_a_cell_scrolled_out_of_view_is_kept_and_saved() {
    let (mut h, root, save) = open("typing_scroll", with_variables(1000, 0));
    h.get_by_label_contains("Variables,").click();
    h.run_steps(3);
    let field = first_field(&h, "Variable 2");
    type_only(&mut h, &field, "98765");
    wheel(&mut h, -100.0);
    assert!(h.query_by_label(&field).is_none(), "scrolled away");
    assert_eq!(unsaved(&h), 1);
    save_and_wait(&mut h);
    assert_eq!(unsaved(&h), 0);
    assert_eq!(common::backups(&save).len(), 1);
    let doc = h.state().editor().unwrap().document().unwrap();
    let vars = doc.data().variables.as_ref().unwrap();
    assert_eq!(vars.iter().find(|v| v.id == 2).unwrap().value, json!(98765));
    std::fs::remove_dir_all(&root).ok();
}

/// Change Gold on the Party page, then take that back with Ctrl+Z.
fn type_into_gold_and_undo(h: &mut H) {
    h.get_by_label_contains("Party,").click();
    h.run_steps(3);
    type_only(h, "Gold", "5");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(unsaved(h), 2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
}

#[test]
fn text_that_cannot_be_used_is_never_dropped_silently() {
    let (mut h, root, save) = open("typing_refused", with_variables(1000, 0));
    h.get_by_label_contains("Variables,").click();
    h.run_steps(3);
    let field = first_field(&h, "Variable 2");
    type_only(&mut h, &field, "oops");
    wheel(&mut h, -100.0);
    // Counted, and explained where it can be seen.
    assert_eq!(unsaved(&h), 1);
    h.get_by_label("1 unsaved change");
    let chip = format!("{field}: \u{201c}oops\u{201d} can't be used.");
    h.get_by_label_contains(&chip);

    // Save says why there's nothing written.
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(5);
    assert!(common::backups(&save).is_empty());
    assert!(h.query_by_label("Nothing to save.").is_none());
    h.get_by_label_contains(&format!("{field} isn't changed: Not a value."));

    // Saving on the way out doesn't leave it behind.
    h.get_by_role_and_label(Role::Button, "Close the game")
        .click();
    h.run_steps(3);
    h.get_by_label("Save changes to file1?");
    h.query_all_by(|n| n.role() == Role::Button && n.label().as_deref() == Some("Save"))
        .last()
        .expect("the dialog's Save")
        .click();
    h.run_steps(5);
    assert!(matches!(h.state().screen(), Screen::Editor(_)));
    assert_eq!(unsaved(&h), 1);

    // Undo keeps it too, as it isn't a step; its own button drops it.
    type_into_gold_and_undo(&mut h);
    assert_eq!(unsaved(&h), 1);
    h.get_by_role_and_label(Role::Button, &format!("Undo change to {field}"))
        .click();
    h.run_steps(3);
    assert_eq!(unsaved(&h), 0);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_raw_value_scrolled_out_of_view_is_kept() {
    let mut raw = common::save_raw(1500);
    for i in 0..200 {
        raw[format!("extra{i:03}")] = json!(i);
    }
    let (mut h, root, _save) = open("typing_raw", raw);
    h.get_by_role_and_label(Role::Button, "Raw").click();
    h.run_steps(3);
    h.get_by_label("extra003: 3").click();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    type_only(&mut h, "Edit extra003", "777");
    wheel(&mut h, -100.0);
    assert!(h.query_by_label("Edit extra003").is_none());
    assert_eq!(unsaved(&h), 1);
    let doc = h.state().editor().unwrap().document().unwrap();
    assert_eq!(doc.get("/raw/extra003"), Some(&json!(777)));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn closing_the_window_while_typing_in_a_database_asks() {
    let root = common::temp_dir("typing_sqlite");
    let db = common::sqlite_save(&root, 60);
    let dir = db.parent().unwrap();
    let name = format!("{}, SQLite", common::DB_FOLDER);
    let mut h = open_recent("sqlite", dir, &name, "progress,");
    step_until(&mut h, "the tables", |h| {
        h.query_by_label("items, 60 rows").is_some()
    });
    h.get_by_label("items, 60 rows").click();
    step_until(&mut h, "the items", |h| {
        h.query_by_label("qty of row 1: 12").is_some()
    });
    let edit = |h: &mut H, cell: &str, field: &str, text: &str| {
        h.get_by_label(cell).click();
        step_until(h, "the edit field", |h| h.query_by_label(field).is_some());
        h.run_steps(1);
        type_only(h, field, text);
    };
    edit(&mut h, "qty of row 1: 12", "Edit qty of row 1", "99");
    wheel(&mut h, -100.0);
    assert!(h.query_by_label("Edit qty of row 1").is_none());
    assert_eq!(unsaved(&h), 1, "scrolled out of view");
    wheel(&mut h, 100.0);
    h.get_by_label("qty of row 1: 99, changed");

    edit(&mut h, "qty of row 2: 19", "Edit qty of row 2", "98");
    assert!(close_window(&mut h));
    assert_eq!(unsaved(&h), 2);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_read_only_list_scrolls_and_offers_nothing_to_change() {
    let root = common::temp_dir("typing_read_only");
    let vars: serde_json::Map<String, Value> =
        (0..300).map(|i| (format!("v{i:03}"), json!(i))).collect();
    // SugarCube saves are edited in the raw tree only.
    let raw = json!({"id": "test", "state": {"index": 0, "delta": [{"variables": vars}]}});
    // The file has the same form as an MV save.
    common::write_save(&root.join("story.save"), raw);
    let mut h = open_recent("sugarcube", &root, ", SugarCube", "story,");
    h.get_by_label_contains("so they're shown read-only");
    h.get_by_label("Variable 1 v001: 1");
    assert!(h.query_by_label_contains("Select Variable").is_none());
    wheel(&mut h, -1000.0);
    h.get_by_label("Variable 299 v299: 299");
    assert!(h.query_by_label("Variable 1 v001: 1").is_none());
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn focus_follows_the_raw_tree_cursor() {
    let (mut h, root, _save) = open("typing_tree", common::save_raw(1500));
    h.get_by_role_and_label(Role::Button, "Raw").click();
    h.run_steps(3);
    h.get_by_label("Raw tree").focus();
    h.run_steps(2);
    let focused = |h: &H| {
        h.query_all_by(|n| n.is_focused())
            .next()
            .and_then(|n| n.accesskit_node().label())
    };
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(focused(&h).as_deref(), Some("system, 2 keys, collapsed"));
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(focused(&h).as_deref(), Some("party, 5 keys, collapsed"));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_very_long_text_is_cut_in_the_raw_tree() {
    let mut raw = common::save_raw(1500);
    raw["blob"] = json!("\u{e9}".repeat(50_000));
    let (mut h, root, _save) = open("typing_long", raw);
    h.get_by_role_and_label(Role::Button, "Raw").click();
    h.run_steps(3);
    let label = h
        .get_by_label_contains("blob: ")
        .accesskit_node()
        .label()
        .unwrap();
    assert!(label.chars().count() < 300, "{}", label.chars().count());
    assert!(label.ends_with("… (50,000 characters)"), "{label}");
    // Editing still has all of it.
    h.get_by_label_contains("blob: ").click();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    let value = h.get_by_label("Edit blob").value().unwrap();
    assert_eq!(value.chars().count(), 50_000);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_reload_that_changes_everything_draws_only_the_rows_in_view() {
    let (mut h, root, save) = open("typing_disk", with_variables(3000, 0));
    common::write_save(&save, with_variables(3000, 7));
    h.key_press_modifiers(Modifiers::COMMAND, Key::R);
    step_until(&mut h, "the reload", |h| {
        h.query_by_label("Changed on disk").is_some()
    });
    h.run_steps(2);
    h.get_by_label_contains("values differ");
    let rows = h.query_all_by_label("→").count();
    assert!((1..40).contains(&rows), "{rows} rows drawn");
    std::fs::remove_dir_all(&root).ok();
}

/// Needs Japanese, Chinese and Korean fonts, so it isn't run in CI:
/// `cargo test --test typing -- --ignored --nocapture system_fonts`.
/// eframe adds the provider; the harness used by other tests doesn't, so
/// they draw the same everywhere.
#[test]
#[ignore = "needs CJK fonts installed"]
fn system_fonts_fill_in_scripts_the_bundled_ones_lack() {
    let ctx = egui::Context::default();
    prismatic::fonts::install(&ctx, "plex", "plex-mono");
    let start = std::time::Instant::now();
    ctx.add_font_provider(std::sync::Arc::new(
        egui_system_font_provider::SystemFontProvider::new(),
    ));
    println!("adding the provider: {:?}", start.elapsed());
    let families = [
        egui::FontFamily::Proportional,
        prismatic::fonts::semibold(),
        egui::FontFamily::Monospace,
        prismatic::fonts::mono_semibold(),
    ];
    for text in ["勇者のポーション", "金币", "골드"] {
        for family in &families {
            let font = egui::FontId::new(14.0, family.clone());
            let start = std::time::Instant::now();
            let mut has = false;
            // A font found while drawing is used from the next pass on.
            for _ in 0..3 {
                let mut output = ctx.run_ui(Default::default(), |ui| {
                    ui.label(egui::RichText::new(text).font(font.clone()));
                    has = ui.fonts_mut(|f| f.has_glyphs(&font, text));
                });
                output.textures_delta.clear();
            }
            println!("{text} in {family:?}: {has}, {:?}", start.elapsed());
            assert!(has, "{text} in {family:?}");
        }
    }
}

#[test]
fn a_renpy_save_is_edited_and_says_what_the_game_will_ask() {
    let root = common::temp_dir("typing_renpy");
    let saves = root.join("game").join("saves");
    std::fs::create_dir_all(root.join("renpy")).unwrap();
    std::fs::create_dir_all(&saves).unwrap();
    let path = saves.join("1-1-LT1.save");
    let log = include_bytes!("../../prismatic-core/src/engines/renpy/test_log_5.pickle");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    zip.start_file::<_, ()>("log", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut zip, log).unwrap();
    zip.finish().unwrap();

    let mut h = open_recent("renpy", &root, ", Ren'Py", "1-1-LT1,");
    h.get_by_label_contains("the game may ask whether you trust the save");
    type_only(&mut h, "Variable 0 gold", "4321");
    save_and_wait(&mut h);
    assert_eq!(common::backups(&path).len(), 1);
    let engines = prismatic_core::engines::EngineRegistry::with_builtin_engines();
    let written = engines.get_engine("renpy").unwrap();
    let written = written.parse_save(&path, &root).unwrap();
    assert_eq!(written.variables.unwrap()[0].value, json!(4321));
    std::fs::remove_dir_all(&root).ok();
}
