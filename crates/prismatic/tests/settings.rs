//! Settings, shortcut rebinding and the shortcuts overlay through the
//! accessibility tree (egui_kittest, headless). The updater is replaced by
//! a stub, so nothing here touches the network.

mod common;

use egui::{Key, Modifiers, Role};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use prismatic::app::Screen;
use prismatic::prefs::{Prefs, PrefsStore, ThemeMode};
use prismatic::updater::UpdateError;
use prismatic::App;
use std::sync::Arc;
use std::time::Duration;

type H = Harness<'static, App>;

fn harness(app: App) -> H {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(|ui, app: &mut App| app.frame(ui), app);
    h.run_steps(3);
    h
}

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

fn open_settings(h: &mut H) {
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 1, "Ctrl+, opens Settings");
}

fn go_to(h: &mut H, page: &str) {
    h.get_by_role_and_label(Role::Button, page).click();
    h.run_steps(3);
}

fn unsaved(h: &H) -> usize {
    h.state().editor().map_or(0, |e| e.unsaved_count())
}

/// A text with shortcuts as this system shows them.
fn shown(text: &str) -> String {
    use prismatic::keymap::{ALT, CTRL};
    text.replace("Ctrl", CTRL).replace("Alt", ALT)
}

#[test]
fn ctrl_comma_opens_settings_and_escape_returns_focus() {
    let mut h = harness(App::with_prefs(Prefs::default()));
    let open = h.get_by_role_and_label(Role::Button, "Open a game folder…");
    open.focus();
    h.run_steps(2);
    open_settings(&mut h);
    h.get_by_role_and_label(Role::Button, "Close settings");
    // Focus starts on the current category.
    assert!(h
        .get_by_role_and_label(Role::Button, "General")
        .is_focused());
    for page in ["Appearance", "Editor", "Shortcuts", "About", "General"] {
        go_to(&mut h, page);
    }

    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);
    assert!(
        h.get_by_role_and_label(Role::Button, "Open a game folder…")
            .is_focused(),
        "focus returns to where it was"
    );

    // The gear button opens it too, and gets focus back.
    h.get_by_role_and_label(Role::Button, "Settings").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 1);
    h.get_by_role_and_label(Role::Button, "Close settings")
        .click();
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);
    assert!(h
        .get_by_role_and_label(Role::Button, "Settings")
        .is_focused());
}

#[test]
fn theme_change_applies_at_once_and_persists() {
    let dir = common::temp_dir("settings_theme");
    let store = PrefsStore::in_dir(&dir);
    let mut h = harness(App::with_store(store.clone()));
    assert_eq!(prismatic::theme::palette(&h.ctx).mode, ThemeMode::Dark);
    open_settings(&mut h);
    go_to(&mut h, "Appearance");
    h.get_by_role_and_label(Role::Button, "Light").click();
    h.run_steps(3);
    assert_eq!(h.state().prefs().theme, ThemeMode::Light);
    assert_eq!(
        prismatic::theme::palette(&h.ctx).mode,
        ThemeMode::Light,
        "applied without closing Settings"
    );
    assert_eq!(h.state().dialog_count(), 1);
    // Written to disk straight away.
    assert_eq!(store.load().prefs.theme, ThemeMode::Light);

    // An accent preset applies the same way.
    h.get_by_role_and_label(Role::RadioButton, "Teal accent")
        .click();
    h.run_steps(3);
    assert_eq!(store.load().prefs.accent_color, "#14b8a6");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn custom_accent_applies_when_valid_and_explains_when_not() {
    let mut h = harness(App::with_prefs(Prefs::default()));
    open_settings(&mut h);
    go_to(&mut h, "Appearance");
    let field = h.get_by_role_and_label(Role::TextInput, "Custom colour");
    field.focus();
    h.run_steps(1);
    h.get_by_role_and_label(Role::TextInput, "Custom colour")
        .type_text("#f59e0b");
    h.run_steps(3);
    assert_eq!(h.state().prefs().accent_color, "#f59e0b");
    h.get_by_label_contains("button text on it is dark");

    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_role_and_label(Role::TextInput, "Custom colour")
        .type_text("#zzzzzz");
    h.run_steps(3);
    assert_eq!(
        h.state().prefs().accent_color,
        "#f59e0b",
        "kept the last valid"
    );
    h.get_by_label_contains("Enter a colour as #");
}

fn open_game(name: &str) -> (H, std::path::PathBuf) {
    let root = common::temp_dir(name);
    let game = common::mv_game(&root);
    let mut prefs = Prefs::default();
    prefs.add_recent("rpg-maker-mv", &game.to_string_lossy(), 1);
    let mut h = harness(App::with_prefs(prefs));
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
    (h, root)
}

fn edit_gold(h: &mut H, value: &str) {
    h.get_by_role_and_label(Role::TextInput, "Gold").focus();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_role_and_label(Role::TextInput, "Gold")
        .type_text(value);
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(3);
}

fn start_change(h: &mut H, action: &str) {
    h.get_by_role_and_label(Role::Button, &format!("Change the shortcut for {action}"))
        .click();
    h.run_steps(3);
    h.get_by_label_contains(&format!("New shortcut for {action}"));
}

#[test]
fn rebound_save_saves_with_the_new_combo_only() {
    let (mut h, root) = open_game("settings_rebind");
    open_settings(&mut h);
    go_to(&mut h, "Shortcuts");
    start_change(&mut h, "Save");
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::S);
    h.run_steps(3);
    assert_eq!(h.state().prefs().keybindings["save"], "Ctrl+Alt+S");
    assert!(
        h.query_by_label_contains("New shortcut for Save").is_none(),
        "capture ended"
    );
    assert!(h
        .get_by_role_and_label(Role::Button, "Change the shortcut for Save")
        .is_focused());
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);

    // The toolbar tooltip text follows the new binding.
    assert_eq!(
        prismatic::keymap::Keymap::from_prefs(&h.state().prefs().keybindings)
            .tip("Save", prismatic::keymap::Command::Save),
        shown("Save (Ctrl+Alt+S)")
    );

    edit_gold(&mut h, "4321");
    assert_eq!(unsaved(&h), 1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(10);
    assert_eq!(unsaved(&h), 1, "the old combo no longer saves");
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::S);
    step_until(&mut h, "the save", |h| {
        unsaved(h) == 0 && !h.state().editor().unwrap().is_saving()
    });
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn conflicting_combo_offers_swap_and_blocked_combo_says_why() {
    let mut h = harness(App::with_prefs(Prefs::default()));
    open_settings(&mut h);
    go_to(&mut h, "Shortcuts");

    // Blocked: stays in capture with the reason; Esc cancels only the capture.
    start_change(&mut h, "Save");
    h.key_press_modifiers(Modifiers::COMMAND, Key::C);
    h.run_steps(3);
    h.get_by_label_contains(&shown("Ctrl+C can't be a shortcut: text fields use it"));
    assert_eq!(h.state().prefs().keybindings["save"], "Ctrl+S");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(
        h.state().dialog_count(),
        1,
        "Esc cancelled the capture, not Settings"
    );
    assert!(h.query_by_label_contains("New shortcut for Save").is_none());

    // Conflict: names the other action; Swap trades the combos.
    start_change(&mut h, "Save");
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    h.run_steps(3);
    h.get_by_label(&shown(
        "Ctrl+B is already the shortcut for Select all or none.",
    ));
    assert_eq!(
        h.state().prefs().keybindings["save"],
        "Ctrl+S",
        "nothing changed yet"
    );
    h.get_by_label_contains(&shown("Swap: Save gets Ctrl+B"))
        .click();
    h.run_steps(3);
    let keys = &h.state().prefs().keybindings;
    assert_eq!(keys["save"], "Ctrl+B");
    assert_eq!(keys["toggle_batch"], "Ctrl+S");

    // Replace leaves the other action without a shortcut.
    start_change(&mut h, "Reload the save");
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    h.run_steps(3);
    h.get_by_label(&shown("Ctrl+B is already the shortcut for Save."));
    h.get_by_role_and_label(Role::Button, "Replace").click();
    h.run_steps(3);
    let keys = &h.state().prefs().keybindings;
    assert_eq!(keys["reload"], "Ctrl+B");
    assert_eq!(keys["save"], "");

    // Reset all puts everything back.
    // Below the fold: reach it with the keyboard.
    h.get_by_role_and_label(Role::Button, "Reset all shortcuts")
        .focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(
        h.state().prefs().keybindings,
        prismatic::prefs::default_keybindings()
    );
}

#[test]
fn shortcuts_overlay_lists_the_current_bindings() {
    let mut prefs = Prefs::default();
    prefs.keybindings.insert("save".into(), "Ctrl+Alt+S".into());
    let mut h = harness(App::with_prefs(prefs));
    h.key_press(Key::F1);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 1);
    h.get_by_label(&shown("Save: Ctrl+Alt+S"));
    h.get_by_label(&shown("Settings: Ctrl+,"));
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().dialog_count(), 0);

    h.key_press_modifiers(Modifiers::COMMAND, Key::Slash);
    h.run_steps(3);
    assert!(
        h.get_by_role_and_label(Role::Button, "Change shortcuts…")
            .is_focused(),
        "focus starts on the overlay's button"
    );
    h.get_by_role_and_label(Role::Button, "Change shortcuts…")
        .click();
    h.run_steps(4);
    assert_eq!(
        h.state().dialog_count(),
        1,
        "the overlay made way for Settings"
    );
    h.get_by_role_and_label(Role::Button, "Change the shortcut for Save");
}

#[test]
fn check_for_updates_shows_the_error_with_retry() {
    let mut app = App::with_prefs(Prefs::default());
    app.set_update_checker(Arc::new(|| {
        Err(UpdateError::Network("no connection (test stub)".into()))
    }));
    let mut h = harness(app);
    open_settings(&mut h);
    go_to(&mut h, "General");
    h.get_by_role_and_label(Role::Button, "Check for updates")
        .click();
    step_until(&mut h, "the check to fail", |h| {
        h.query_by_label_contains("Couldn't check for updates")
            .is_some()
    });
    h.get_by_label_contains("no connection (test stub)");
    h.get_by_role_and_label(Role::Button, "Retry");
    assert!(
        h.query_by_label_contains("latest version").is_none(),
        "an error is never reported as up to date"
    );
}

#[test]
fn check_for_updates_reports_up_to_date() {
    let mut app = App::with_prefs(Prefs::default());
    app.set_update_checker(Arc::new(|| Ok(None)));
    let mut h = harness(app);
    open_settings(&mut h);
    go_to(&mut h, "General");
    h.get_by_role_and_label(Role::Button, "Check for updates")
        .click();
    step_until(&mut h, "the check", |h| {
        h.query_by_label_contains("You're on the latest version")
            .is_some()
    });
    h.get_by_label(&format!(
        "You're on the latest version ({}).",
        prismatic::updater::CURRENT_VERSION
    ));
}
