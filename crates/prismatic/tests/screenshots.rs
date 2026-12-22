//! Renders the main screens to PNG files for visual review. Needs wgpu (a
//! GPU or a software adapter), so it only builds with the `screenshots`
//! feature and is not part of CI:
//!
//! ```text
//! PRISMATIC_SHOTS_DIR=/some/folder cargo test -p prismatic --features screenshots --test screenshots
//! ```
#![cfg(feature = "screenshots")]

use egui::{Key, Role};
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
                "Unity, .json, .xml, .es3, opens the save folder",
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
