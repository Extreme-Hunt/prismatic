//! Renders the main screens to PNG files for visual review. Needs wgpu (a
//! GPU or a software adapter), so it only builds with the `screenshots`
//! feature and is not part of CI:
//!
//! ```text
//! PRISMATIC_SHOTS_DIR=/some/folder cargo test -p prismatic --features screenshots --test screenshots
//! ```
#![cfg(feature = "screenshots")]

mod common;

use egui::{Key, Modifiers, Role};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use prismatic::app::Screen;
use prismatic::prefs::{Prefs, ThemeMode};
use prismatic::App;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("PRISMATIC_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("prismatic_shots"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A synthetic game tree: a Unity-style save folder with two saves and a
/// few subfolders, some holding saves.
fn fixture() -> PathBuf {
    let root = std::env::temp_dir().join(format!("prismatic_shots_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let saves = root.join("Example Studio").join("Sample Quest");
    std::fs::create_dir_all(saves.join("Backups")).unwrap();
    std::fs::create_dir_all(saves.join("Screenshots")).unwrap();
    std::fs::create_dir_all(saves.join("Profiles").join("Player 2")).unwrap();
    std::fs::write(saves.join("slot1.json"), r#"{"gold": 120, "level": 4}"#).unwrap();
    std::fs::write(saves.join("slot2.json"), r#"{"gold": 5400, "level": 18}"#).unwrap();
    std::fs::write(saves.join("Backups").join("slot1-old.json"), "{}").unwrap();
    std::fs::write(
        saves.join("Profiles").join("Player 2").join("slot1.json"),
        "{}",
    )
    .unwrap();
    std::fs::write(saves.join("Profiles").join("settings.json"), "{}").unwrap();
    saves
}

fn prefs(theme: ThemeMode, save_dir: &Path) -> Prefs {
    let mut p = Prefs {
        theme,
        ..Prefs::default()
    };
    let now = prismatic::screens::start::now_secs();
    p.add_recent("rpg-maker-mv", "D:/Games/Sample Tactics", now - 6 * 86_400);
    p.add_recent("renpy", "D:/Games/Example Story", now - 26 * 3600);
    p.add_recent("unity", &save_dir.to_string_lossy(), now - 300);
    p.last_dir_per_engine
        .insert("unity".into(), save_dir.to_string_lossy().into_owned());
    p
}

fn harness(prefs: Prefs, size: (f32, f32)) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(size.0, size.1))
        .with_render_cursor(false)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs))
}

fn settle(h: &mut Harness<'static, App>, ms: u64) {
    for _ in 0..(ms / 20).max(1) {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    h.run_steps(4);
}

fn save(h: &mut Harness<'static, App>, name: &str) {
    let image = h.render().expect("render");
    let path = out_dir().join(format!("{name}.png"));
    image.save(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
fn render_screens() {
    let saves = fixture();
    for (theme, theme_name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        for size in [(900.0, 600.0), (1600.0, 900.0)] {
            let tag = format!("{theme_name}-{}x{}", size.0, size.1);

            let mut h = harness(prefs(theme, &saves), size);
            settle(&mut h, 300);
            save(&mut h, &format!("start-{tag}"));

            h.get_by_label_contains("Reorder").click();
            settle(&mut h, 100);
            save(&mut h, &format!("start-reorder-{tag}"));
            h.get_by_label("Done").click();
            settle(&mut h, 60);

            let card = h.get_by_role_and_label(
                Role::Button,
                "Unity, .json, .xml, .es3, .dat, .save, .sav, .bin, .gd, opens the save folder",
            );
            card.focus();
            h.step();
            h.key_press(Key::Enter);
            settle(&mut h, 400);
            save(&mut h, &format!("folder-{tag}"));
            // Keyboard focus: Tab moves on from the first row and shows the ring.
            h.key_press(Key::Tab);
            settle(&mut h, 60);
            save(&mut h, &format!("folder-focus-{tag}"));

            h.get_by_role_and_label(Role::Button, "Select this folder")
                .click();
            settle(&mut h, 300);
            assert!(matches!(h.state().screen(), Screen::Editor(_)));
            save(&mut h, &format!("editor-empty-{tag}"));

            h.get_by_label_contains("slot2,").click();
            settle(&mut h, 300);
            save(&mut h, &format!("editor-{tag}"));
        }
    }
    std::fs::remove_dir_all(saves.ancestors().nth(2).unwrap()).ok();
}

/// The toast shown when the preferences file is unreadable.
#[test]
fn render_error_toast() {
    let dir = std::env::temp_dir().join(format!("prismatic_shots_prefs_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(prismatic::prefs::FILE_NAME), "{ broken").unwrap();
    for (theme, name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        let mut app = App::with_store(prismatic::prefs::PrefsStore::in_dir(&dir));
        app.prefs_mut().theme = theme;
        let mut h = Harness::builder()
            .with_size(egui::vec2(900.0, 600.0))
            .with_render_cursor(false)
            .wgpu()
            .build_ui_state(|ui, app: &mut App| app.frame(ui), app);
        settle(&mut h, 200);
        save(&mut h, &format!("toast-{name}-900x600"));
        // Put the broken file back for the next theme.
        std::fs::write(dir.join(prismatic::prefs::FILE_NAME), "{ broken").unwrap();
    }
    std::fs::remove_dir_all(&dir).ok();
}

fn type_into(h: &mut Harness<'static, App>, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(3);
}

fn wait_for(h: &mut Harness<'static, App>, done: impl Fn(&Harness<'static, App>) -> bool) {
    for _ in 0..300 {
        h.step();
        if done(h) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out");
}

/// The editor with a synthetic RPG Maker MV save: every section, a few
/// pending edits, the list of changes and the dialogs.
#[test]
fn render_editor() {
    let root = common::temp_dir("shots_editor");
    let game = common::mv_game(&root);
    let save_path = game.join("www").join("save").join("file1.rpgsave");
    for (theme, theme_name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        for size in [(900.0, 600.0), (1280.0, 800.0), (1600.0, 900.0)] {
            let tag = format!("{theme_name}-{}x{}", size.0, size.1);
            // A fresh copy of the save each round.
            common::write_save(&save_path, common::save_raw(1500));
            let mut p = Prefs {
                theme,
                ..Prefs::default()
            };
            p.add_recent("renpy", "D:/Games/Example Story", 1);
            p.add_recent("rpg-maker-mv", &game.to_string_lossy(), 2);
            let mut h = harness(p, size);
            settle(&mut h, 200);
            h.get_by_label_contains(&format!("{}, RPG Maker MV", common::GAME_NAME))
                .click();
            wait_for(&mut h, |h| h.query_by_label_contains("file1,").is_some());
            settle(&mut h, 100);
            save(&mut h, &format!("editor-noselection-{tag}"));
            h.get_by_label_contains("file1,").click();
            wait_for(&mut h, |h| {
                h.state().editor().is_some_and(|e| e.document().is_some())
            });
            settle(&mut h, 200);
            save(&mut h, &format!("editor-party-clean-{tag}"));
            for (list, name) in [("Game: ", "games"), ("Save: ", "saves")] {
                h.get_by_label_contains(list).click();
                settle(&mut h, 60);
                save(&mut h, &format!("editor-{name}-{tag}"));
                h.key_press(Key::Escape);
                settle(&mut h, 60);
            }

            type_into(&mut h, "Gold", "99999");
            type_into(&mut h, "Arden, Level", "15");
            settle(&mut h, 100);
            save(&mut h, &format!("editor-party-{tag}"));

            h.get_by_label_contains("Inventory").click();
            settle(&mut h, 100);
            type_into(&mut h, "Ether quantity", "9");
            settle(&mut h, 100);
            save(&mut h, &format!("editor-inventory-{tag}"));

            h.get_by_label_contains("Variables").click();
            settle(&mut h, 100);
            type_into(&mut h, "Variable 2 Gate keys", "oops");
            settle(&mut h, 100);
            save(&mut h, &format!("editor-variables-error-{tag}"));
            type_into(&mut h, "Variable 2 Gate keys, Not a value. Use a number, true or false, or text in \"quotes\". The save still has 12.", "13");
            settle(&mut h, 100);
            save(&mut h, &format!("editor-variables-{tag}"));

            h.get_by_label_contains("Switches").click();
            settle(&mut h, 100);
            h.get_by_label("Switch 3 Met the smith").click();
            settle(&mut h, 100);
            save(&mut h, &format!("editor-switches-{tag}"));

            if h.query_by_label_contains("list every").is_some() {
                h.get_by_label_contains("list every").click();
                settle(&mut h, 100);
                save(&mut h, &format!("editor-more-changes-{tag}"));
                h.key_press(Key::Escape);
                settle(&mut h, 60);
            }

            h.key_press_modifiers(Modifiers::COMMAND, Key::R);
            settle(&mut h, 100);
            save(&mut h, &format!("dialog-reload-{tag}"));
            common::write_save(&save_path, common::save_raw(321));
            h.get_by_role_and_label(Role::Button, "Reload and discard")
                .click();
            wait_for(&mut h, |h| h.query_by_label("Changed on disk").is_some());
            settle(&mut h, 100);
            save(&mut h, &format!("dialog-disk-changes-{tag}"));
        }
    }
    std::fs::remove_dir_all(&root).ok();
}

/// Open the synthetic MV game and its first save in a rendering harness.
fn open_mv(theme: ThemeMode, size: (f32, f32), game: &Path) -> Harness<'static, App> {
    let mut p = Prefs {
        theme,
        ..Prefs::default()
    };
    p.search_debounce = 100;
    p.add_recent("rpg-maker-mv", &game.to_string_lossy(), 1);
    let mut h = harness(p, size);
    settle(&mut h, 200);
    h.get_by_label_contains(&format!("{}, RPG Maker MV", common::GAME_NAME))
        .click();
    wait_for(&mut h, |h| h.query_by_label_contains("file1,").is_some());
    h.get_by_label_contains("file1,").click();
    wait_for(&mut h, |h| {
        h.state().editor().is_some_and(|e| e.document().is_some())
    });
    settle(&mut h, 150);
    h
}

fn sizes_and_themes() -> Vec<(ThemeMode, (f32, f32), String)> {
    let mut out = Vec::new();
    for (theme, name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        for size in [(900.0, 600.0), (1600.0, 900.0)] {
            out.push((theme, size, format!("{name}-{}x{}", size.0, size.1)));
        }
    }
    out
}

/// The Raw section, collapsed, opened and searching.
#[test]
fn render_raw() {
    let root = common::temp_dir("shots_raw");
    let game = common::mv_game(&root);
    for (theme, size, tag) in sizes_and_themes() {
        let mut h = open_mv(theme, size, &game);
        h.get_by_role_and_label(Role::Button, "Raw").click();
        settle(&mut h, 100);
        save(&mut h, &format!("raw-collapsed-{tag}"));

        h.get_by_label("party, 5 keys, collapsed").click();
        h.run_steps(2);
        key(&mut h, Key::ArrowRight);
        key(&mut h, Key::ArrowDown);
        key(&mut h, Key::Enter);
        settle(&mut h, 60);
        // The field already has focus.
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.get_by_role_and_label(Role::TextInput, "Edit party._gold")
            .type_text("4200");
        key(&mut h, Key::Enter);
        h.get_by_label("party, 5 keys, expanded").click();
        h.run_steps(2);
        key(&mut h, Key::ArrowDown);
        key(&mut h, Key::ArrowDown);
        key(&mut h, Key::ArrowDown);
        key(&mut h, Key::ArrowRight);
        settle(&mut h, 60);
        save(&mut h, &format!("raw-edited-{tag}"));

        h.get_by_role_and_label(Role::TextInput, "Search keys and values")
            .focus();
        h.step();
        h.get_by_role_and_label(Role::TextInput, "Search keys and values")
            .type_text("_level");
        wait_for(&mut h, |h| {
            h.state()
                .editor()
                .is_some_and(|e| e.raw_state().matches() > 0 && !e.raw_state().is_searching())
        });
        settle(&mut h, 100);
        save(&mut h, &format!("raw-search-{tag}"));
    }
    std::fs::remove_dir_all(&root).ok();
}

fn key(h: &mut Harness<'static, App>, key: Key) {
    h.key_press(key);
    h.run_steps(2);
}

/// Click the first node whose label contains `text`.
fn click_first(h: &mut Harness<'static, App>, text: &str) {
    h.query_all_by_label_contains(text)
        .next()
        .unwrap_or_else(|| panic!("no node labelled like {text:?}"))
        .click();
}

/// Batch changes, debug mode, backups (empty and with items) and the
/// comparison with a backup (structured and raw).
#[test]
fn render_batch_debug_backups_compare() {
    for (theme, name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        for size in [(900.0, 600.0), (1280.0, 800.0), (1600.0, 900.0)] {
            let tag = format!("{name}-{}x{}", size.0, size.1);
            let all = size.0 != 1280.0;
            let root = common::temp_dir(&format!("shots_3b_{tag}"));
            let game = common::mv_game(&root);
            let mut h = open_mv(theme, size, &game);

            if all {
                h.get_by_label_contains("Backups, ").click();
                wait_for(&mut h, |h| {
                    h.query_by_label("No backups yet. Prismatic makes one every time you save.")
                        .is_some()
                });
                settle(&mut h, 150);
                save(&mut h, &format!("backups-empty-{tag}"));

                h.get_by_role_and_label(Role::CheckBox, "Debug mode")
                    .click();
                wait_for(&mut h, |h| {
                    h.state()
                        .editor()
                        .is_some_and(|e| e.debug_on() == Some(true))
                });
                settle(&mut h, 100);
                save(&mut h, &format!("debug-on-{tag}"));

                h.get_by_label_contains("Inventory").click();
                settle(&mut h, 60);
                for item in ["Potion", "Ether", "Elixir"] {
                    h.get_by_label(&format!("Select {item}")).click();
                    h.run_steps(2);
                }
                h.get_by_role_and_label(Role::TextInput, "Set quantity value")
                    .focus();
                h.step();
                h.get_by_role_and_label(Role::TextInput, "Set quantity value")
                    .type_text("99");
                settle(&mut h, 100);
                save(&mut h, &format!("batch-{tag}"));
                h.get_by_role_and_label(Role::Button, "Apply to 3 items")
                    .click();
                settle(&mut h, 60);
                h.get_by_label_contains("Party").click();
                settle(&mut h, 60);
            }

            // Two saves, so there are two backups to list.
            for gold in ["4200", "5000"] {
                type_into(&mut h, "Gold", gold);
                h.key_press_modifiers(Modifiers::COMMAND, Key::S);
                wait_for(&mut h, |h| {
                    h.state()
                        .editor()
                        .is_some_and(|e| e.unsaved_count() == 0 && !e.is_saving())
                });
                settle(&mut h, 1100);
            }
            h.get_by_label_contains("Backups, ").click();
            wait_for(&mut h, |h| {
                h.query_all_by_label_contains("Compare with the backup from")
                    .count()
                    == 2
            });
            settle(&mut h, 150);
            if all {
                save(&mut h, &format!("backups-{tag}"));
            }
            click_first(&mut h, "Compare with the backup from");
            wait_for(&mut h, |h| h.query_by_label("Raw lines").is_some());
            settle(&mut h, 150);
            save(&mut h, &format!("compare-{tag}"));
            click_first(&mut h, "Raw lines");
            settle(&mut h, 150);
            save(&mut h, &format!("compare-raw-{tag}"));
            drop(h);
            std::fs::remove_dir_all(&root).ok();
        }
    }
}

/// The SQLite grid with pending edits and a selection.
#[test]
fn render_sqlite() {
    for (theme, size, tag) in sizes_and_themes() {
        let root = common::temp_dir(&format!("shots_sqlite_{tag}"));
        let db = common::sqlite_save(&root, 120);
        let mut p = Prefs {
            theme,
            ..Prefs::default()
        };
        p.add_recent("sqlite", &db.parent().unwrap().to_string_lossy(), 1);
        let mut h = harness(p, size);
        settle(&mut h, 200);
        h.get_by_label_contains(&format!("{}, SQLite", common::DB_FOLDER))
            .click();
        wait_for(&mut h, |h| h.query_by_label_contains("progress,").is_some());
        h.get_by_label_contains("progress,").click();
        wait_for(&mut h, |h| {
            h.query_by_label("name of row 1: Arden").is_some()
        });
        h.get_by_label("items, 120 rows").click();
        wait_for(&mut h, |h| h.query_by_label("qty of row 1: 12").is_some());
        for (cell, field, value) in [
            ("qty of row 1: 12", "Edit qty of row 1", "99"),
            ("name of row 3: Elixir", "Edit name of row 3", "Mega Elixir"),
        ] {
            h.get_by_label(cell).click();
            wait_for(&mut h, |h| h.query_by_label(field).is_some());
            h.run_steps(1);
            h.key_press_modifiers(Modifiers::COMMAND, Key::A);
            h.get_by_label(field).type_text(value);
            h.key_press(Key::Enter);
            h.run_steps(3);
        }
        h.get_by_label("Select row 4").click();
        h.get_by_label("Select row 5").click();
        settle(&mut h, 150);
        save(&mut h, &format!("sqlite-{tag}"));
        drop(h);
        std::fs::remove_dir_all(&root).ok();
    }
}

fn settings_harness(
    theme: ThemeMode,
    size: (f32, f32),
    checker: prismatic::updater::flow::CheckFn,
) -> Harness<'static, App> {
    let prefs = Prefs {
        theme,
        ..Prefs::default()
    };
    let mut app = App::with_prefs(prefs);
    app.set_update_checker(checker);
    let mut h = Harness::builder()
        .with_size(egui::vec2(size.0, size.1))
        .with_render_cursor(false)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.frame(ui), app);
    settle(&mut h, 100);
    h
}

fn open_page(h: &mut Harness<'static, App>, page: &str) {
    if h.state().dialog_count() == 0 {
        h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
        settle(h, 60);
    }
    h.get_by_role_and_label(Role::Button, page).click();
    settle(h, 80);
}

fn update_available() -> prismatic::updater::UpdateInfo {
    prismatic::updater::UpdateInfo {
        version: "2.1.0".parse().unwrap(),
        notes: String::new(),
        pub_date: None,
        url: "https://example.invalid/update".into(),
        signature: String::new(),
        kind: prismatic::updater::InstallKind::Portable,
    }
}

/// Phase 4: every Settings page, the shortcut capture, a blocked combo, a
/// conflict, the update states and the shortcuts overlay.
#[test]
fn render_settings() {
    use prismatic::updater::UpdateError;
    use std::sync::Arc;
    for (theme, size, tag) in sizes_and_themes() {
        let failing: prismatic::updater::flow::CheckFn = Arc::new(|| {
            Err(UpdateError::Network(
                "connection refused (os error 10061)".into(),
            ))
        });
        let mut h = settings_harness(theme, size, failing);
        save(&mut h, &format!("logo-start-{tag}"));
        for page in ["General", "Appearance", "Editor", "Shortcuts", "About"] {
            open_page(&mut h, page);
            save(&mut h, &format!("settings-{}-{tag}", page.to_lowercase()));
        }

        // About with the Rust licences opened.
        h.get_by_label_contains("MIT License ·").click();
        settle(&mut h, 80);
        save(&mut h, &format!("settings-about-licences-{tag}"));

        open_page(&mut h, "Shortcuts");
        h.get_by_role_and_label(Role::Button, "Change the shortcut for Save")
            .click();
        settle(&mut h, 60);
        save(&mut h, &format!("settings-capture-{tag}"));
        h.key_press_modifiers(Modifiers::COMMAND, Key::V);
        settle(&mut h, 60);
        save(&mut h, &format!("settings-blocked-{tag}"));
        h.key_press_modifiers(Modifiers::COMMAND, Key::B);
        settle(&mut h, 60);
        save(&mut h, &format!("settings-conflict-{tag}"));
        h.key_press(Key::Escape);
        settle(&mut h, 40);

        // Update states.
        open_page(&mut h, "General");
        h.get_by_role_and_label(Role::Button, "Check for updates")
            .click();
        wait_for(&mut h, |h| {
            h.query_by_label_contains("Couldn't check").is_some()
        });
        settle(&mut h, 40);
        save(&mut h, &format!("update-failed-{tag}"));
        h.key_press(Key::Escape);
        settle(&mut h, 40);

        h.state_mut().set_update_checker(Arc::new(|| {
            std::thread::sleep(Duration::from_secs(30));
            Ok(None)
        }));
        open_page(&mut h, "General");
        h.get_by_role_and_label(Role::Button, "Check for updates")
            .click();
        settle(&mut h, 60);
        save(&mut h, &format!("update-checking-{tag}"));
        h.key_press(Key::Escape);
        settle(&mut h, 40);

        h.state_mut().set_update_checker(Arc::new(|| Ok(None)));
        open_page(&mut h, "General");
        h.get_by_role_and_label(Role::Button, "Check for updates")
            .click();
        wait_for(&mut h, |h| {
            h.query_by_label_contains("latest version").is_some()
        });
        settle(&mut h, 40);
        save(&mut h, &format!("update-latest-{tag}"));
        h.key_press(Key::Escape);
        settle(&mut h, 40);

        h.state_mut()
            .set_update_checker(Arc::new(|| Ok(Some(update_available()))));
        open_page(&mut h, "General");
        h.get_by_role_and_label(Role::Button, "Check for updates")
            .click();
        wait_for(&mut h, |h| {
            h.query_by_label_contains("is available").is_some()
        });
        settle(&mut h, 40);
        save(&mut h, &format!("update-available-{tag}"));
        h.key_press(Key::Escape);
        settle(&mut h, 40);

        h.key_press(Key::F1);
        settle(&mut h, 80);
        save(&mut h, &format!("shortcuts-overlay-{tag}"));
    }
}

/// The top-bar mark at 1× and 2× (crispness), and Settings at 150% zoom.
#[test]
fn render_logo_and_zoom() {
    for (theme, name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        let prefs = Prefs {
            theme,
            ..Prefs::default()
        };
        let mut h = Harness::builder()
            .with_size(egui::vec2(900.0, 600.0))
            .with_pixels_per_point(2.0)
            .with_render_cursor(false)
            .wgpu()
            .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs));
        settle(&mut h, 100);
        save(&mut h, &format!("logo-2x-{name}"));

        let prefs = Prefs {
            theme,
            zoom: 1.5,
            ..Prefs::default()
        };
        let mut h = harness(prefs, (1600.0, 900.0));
        settle(&mut h, 100);
        h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
        settle(&mut h, 80);
        h.get_by_role_and_label(Role::Button, "Appearance").click();
        settle(&mut h, 80);
        save(&mut h, &format!("settings-appearance-zoom150-{name}"));
    }
}

/// The README screenshot (`.github/assets/screenshot.png`): the synthetic
/// game with a few pending edits:
///
/// ```text
/// PRISMATIC_SHOTS_DIR=out cargo test -p prismatic --features screenshots --test screenshots render_readme
/// ```
#[test]
fn render_readme() {
    let root = common::temp_dir("shots_readme");
    let game = common::mv_game(&root);
    let save_path = game.join("www").join("save").join("file1.rpgsave");
    common::write_save(&save_path, common::save_raw(1500));
    let mut h = open_mv(ThemeMode::Dark, (1280.0, 800.0), &game);
    type_into(&mut h, "Gold", "99999");
    type_into(&mut h, "Arden, Level", "15");
    h.get_by_label_contains("Inventory").click();
    settle(&mut h, 100);
    type_into(&mut h, "Ether quantity", "9");
    settle(&mut h, 150);
    h.get_by_label_contains("Party").click();
    settle(&mut h, 150);
    save(&mut h, "readme");
    std::fs::remove_dir_all(&root).ok();
}
