//! Interaction tests through the accessibility tree (egui_kittest). They run
//! headless: no window and no GPU.

use egui::{Key, Role};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use prismatic::app::Screen;
use prismatic::prefs::Prefs;
use prismatic::App;
use std::path::PathBuf;
use std::time::Duration;

const MV_CARD: &str = "RPG Maker MV/MZ, .rpgsave, .rmmzsave, opens the game folder";
const UNITY_CARD: &str =
    "Unity, .json, .xml, .es3, .dat, .save, .sav, .bin, .gd, opens the save folder";

fn harness(prefs: Prefs) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs))
}

/// Step until `done` holds; background tasks finish on their own threads.
fn step_until(
    h: &mut Harness<'static, App>,
    what: &str,
    done: impl Fn(&Harness<'static, App>) -> bool,
) {
    for _ in 0..300 {
        h.step();
        if done(h) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}; tree: {:#?}", h.root());
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("prismatic_ui_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn start_screen_shows_open_button_and_engine_grid() {
    let mut h = harness(Prefs::default());
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Open a game folder…");
    h.get_by_label("Or choose the engine yourself");
    h.get_by_role_and_label(Role::Button, MV_CARD);
    h.get_by_role_and_label(Role::Button, UNITY_CARD);
    let cards = h.query_all_by(|n| {
        n.role() == Role::Button && n.label().is_some_and(|l| l.contains(", opens the "))
    });
    assert_eq!(cards.count(), 10, "one card per engine");
    // No recent games yet, so that section is absent.
    assert!(h.query_by_label("Recent games").is_none());
}

#[test]
fn keyboard_reorder_moves_an_engine_and_saves_the_order() {
    let mut h = harness(Prefs::default());
    h.run_steps(3);
    h.get_by_label_contains("Reorder").click();
    h.run_steps(3);

    // The second engine by default is Pixel Game Maker MV.
    let up = h.get_by_role_and_label(Role::Button, "Move Pixel Game Maker MV up");
    up.focus();
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(3);

    let order = &h.state().prefs().engine_order;
    assert_eq!(order[0], "pixel-game-maker-mv");
    assert_eq!(order[1], "rpg-maker-mv");
    // Now first, it can't move up any further.
    assert!(h
        .get_by_role_and_label(Role::Button, "Move Pixel Game Maker MV up")
        .accesskit_node()
        .is_disabled());

    h.get_by_label("Reset to default").click();
    h.run_steps(3);
    assert!(h.state().prefs().engine_order.is_empty());
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert!(h.query_by_label("Reset to default").is_none());
}

#[test]
fn folder_browser_opens_from_a_card_and_closes_with_escape() {
    let dir = temp_dir("esc");
    let mut prefs = Prefs::default();
    prefs
        .last_dir_per_engine
        .insert("unity".into(), dir.to_string_lossy().into_owned());
    let mut h = harness(prefs);
    h.run_steps(3);

    let card = h.get_by_role_and_label(Role::Button, UNITY_CARD);
    card.focus();
    h.step();
    h.key_press(Key::Enter);
    step_until(&mut h, "the dialog", |h| h.state().dialog_count() == 1);
    h.run_steps(2);
    h.get_by_label("Choose the Unity save folder");

    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);
    assert!(h.query_by_label("Choose the Unity save folder").is_none());
    assert!(
        h.get_by_role_and_label(Role::Button, UNITY_CARD)
            .is_focused(),
        "focus returns to the card that opened the dialog"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn select_is_disabled_until_the_folder_suits_the_engine() {
    let empty = temp_dir("invalid");
    let mut prefs = Prefs::default();
    prefs
        .last_dir_per_engine
        .insert("unity".into(), empty.to_string_lossy().into_owned());
    let mut h = harness(prefs);
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, UNITY_CARD).focus();
    h.step();
    h.key_press(Key::Enter);
    step_until(&mut h, "the folder check", |h| {
        h.query_by_label_contains("No Unity save files").is_some()
    });
    assert!(h
        .get_by_role_and_label(Role::Button, "Select this folder")
        .accesskit_node()
        .is_disabled());

    // A folder with a save in it can be selected and opens the editor.
    let valid = temp_dir("valid");
    std::fs::write(valid.join("slot1.json"), r#"{"gold": 1}"#).unwrap();
    let path = h.get_by_role(Role::TextInput);
    path.focus();
    h.step();
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    h.get_by_role(Role::TextInput)
        .type_text(&valid.to_string_lossy());
    h.step();
    h.key_press(Key::Enter);
    step_until(&mut h, "the folder to check out", |h| {
        h.query_by_label_contains("1 Unity save file in this folder")
            .is_some()
    });
    let select = h.get_by_role_and_label(Role::Button, "Select this folder");
    assert!(!select.accesskit_node().is_disabled());
    select.click();
    step_until(&mut h, "the editor", |h| {
        matches!(h.state().screen(), Screen::Editor(_))
    });
    assert_eq!(h.state().dialog_count(), 0);
    let recent = &h.state().prefs().recent_games;
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].engine_id, "unity");

    // The save list loads in the background.
    step_until(&mut h, "the save list", |h| {
        h.query_by_label_contains("slot1,").is_some()
    });
    std::fs::remove_dir_all(&empty).ok();
    std::fs::remove_dir_all(&valid).ok();
}
