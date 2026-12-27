//! What the editor does when something is asked or edited while a save,
//! restore or reload still runs. The engine here waits for the test before
//! it reads or writes, so every order of events can be tried.

use super::*;
use crate::keymap::Keymap;
use crate::notify::Notifications;
use crate::prefs::Prefs;
use crate::updater::flow::UpdateStatus;
use prismatic_core::backup::BackupManager;
use prismatic_core::engines::sqlite::SqlitePlugin;
use prismatic_core::engines::types::NameMap;
use prismatic_core::engines::unity::UnityPlugin;
use prismatic_core::{Result, Session};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Reads and writes JSON saves, but only while the test doesn't hold the lock.
struct Waiting(Arc<Mutex<()>>);

impl EnginePlugin for Waiting {
    fn info(&self) -> EngineInfo {
        UnityPlugin.info()
    }
    fn detect(&self, _: &Path) -> bool {
        false
    }
    fn list_saves(&self, dir: &Path) -> Result<Vec<SaveFile>> {
        UnityPlugin.list_saves(dir)
    }
    fn parse_save(&self, path: &Path, dir: &Path) -> Result<SaveData> {
        let _turn = self.0.lock().unwrap();
        UnityPlugin.parse_save(path, dir)
    }
    fn write_save(&self, path: &Path, data: &SaveData) -> Result<()> {
        let _turn = self.0.lock().unwrap();
        UnityPlugin.write_save(path, data)
    }
    fn resolve_names(&self, _: &Path) -> Result<NameMap> {
        Ok(NameMap::default())
    }
}

struct Editor {
    screen: EditorScreen,
    ctx: egui::Context,
    prefs: Prefs,
    keymap: Keymap,
    session: Session,
    notify: Notifications,
    /// Actions that aren't for the editor.
    app_actions: Vec<AppAction>,
    dialogs: usize,
}

impl Editor {
    fn new(plugin: Arc<dyn EnginePlugin>, dir: &Path) -> Self {
        let ctx = egui::Context::default();
        let prefs = Prefs::default();
        let mut editor = Self {
            screen: EditorScreen::new(&ctx, plugin, dir.into(), false),
            keymap: Keymap::from_prefs(&prefs.keybindings),
            ctx,
            prefs,
            session: Session::default(),
            notify: Notifications::default(),
            app_actions: Vec::new(),
            dialogs: 0,
        };
        editor.until(|e| matches!(e.saves, Saves::Ready(_)));
        editor
    }

    /// Run `f` with a frame's context, then the actions it asked for.
    fn with(&mut self, f: impl FnOnce(&mut EditorScreen, &egui::Context, &mut Cx<'_>)) {
        let (mut actions, mut dialogs) = (Vec::new(), Vec::new());
        let mut cx = Cx {
            prefs: &mut self.prefs,
            session: &self.session,
            notify: &mut self.notify,
            actions: &mut actions,
            keymap: &self.keymap,
            dialogs: &mut dialogs,
            clear_drafts: false,
            update_status: UpdateStatus::Idle,
        };
        f(&mut self.screen, &self.ctx, &mut cx);
        self.dialogs += dialogs.len();
        for action in actions {
            match action {
                AppAction::Editor(action) => self.ask(action),
                other => self.app_actions.push(other),
            }
        }
    }

    fn ask(&mut self, action: EditorAction) {
        self.with(|e, ctx, cx| e.handle(ctx, action, cx));
    }

    fn until(&mut self, done: impl Fn(&EditorScreen) -> bool) {
        let start = Instant::now();
        loop {
            self.with(|e, ctx, cx| e.poll(ctx, cx));
            if done(&self.screen) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn idle(&mut self) {
        self.until(|e| {
            !e.is_writing()
                && e.queued.is_none()
                && e.reloading.is_none()
                && e.refresh.is_none()
                && e.document().is_some()
        });
    }

    fn position(&self, name: &str) -> usize {
        let Saves::Ready(saves) = &self.screen.saves else {
            panic!("no list");
        };
        saves.iter().position(|s| s.name == name).unwrap()
    }

    fn open(&mut self, name: &str) {
        let i = self.position(name);
        self.ask(EditorAction::SelectSave(i));
        self.idle();
    }

    fn set_gold(&mut self, gold: i64) {
        let doc = self.screen.document_mut().unwrap();
        let edit = doc.command("/raw/gold", json!(gold), "Gold").unwrap();
        doc.apply(edit).unwrap();
    }

    fn raw(&self) -> &Value {
        &self.screen.document().unwrap().data().raw
    }
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("prismatic_bg_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a.json"),
        json!({"who": "a", "gold": 1}).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("b.json"),
        json!({"who": "b", "gold": 2}).to_string(),
    )
    .unwrap();
    dir
}

fn on_disk(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// An editor with save "a" open, and the lock that holds reads and writes up.
fn with_a_open(name: &str) -> (Editor, PathBuf, Arc<Mutex<()>>) {
    let dir = folder(name);
    let lock = Arc::new(Mutex::new(()));
    let mut editor = Editor::new(Arc::new(Waiting(Arc::clone(&lock))), &dir);
    editor.open("a");
    (editor, dir, lock)
}

#[test]
fn choosing_a_save_during_a_restore_opens_that_save() {
    let (mut editor, dir, lock) = with_a_open("restore");
    let backup = BackupManager::create_backup(&dir.join("a.json")).unwrap();
    let hold = lock.lock().unwrap();
    editor.ask(EditorAction::RestoreBackup {
        path: backup,
        when: "now".into(),
    });
    let b = editor.position("b");
    editor.ask(EditorAction::SelectSave(b));
    drop(hold);
    editor.idle();
    assert_eq!(editor.screen.selected_save_name(), Some("b"));
    assert_eq!(editor.raw()["who"], "b");
    editor.set_gold(50);
    editor.ask(EditorAction::Save);
    editor.idle();
    assert_eq!(
        on_disk(&dir.join("b.json")),
        json!({"who": "b", "gold": 50})
    );
    assert_eq!(on_disk(&dir.join("a.json")), json!({"who": "a", "gold": 1}));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn choosing_a_save_during_a_save_keeps_them_apart() {
    let (mut editor, dir, lock) = with_a_open("save");
    editor.set_gold(777);
    let hold = lock.lock().unwrap();
    editor.ask(EditorAction::Save);
    let b = editor.position("b");
    editor.ask(EditorAction::SelectSave(b));
    drop(hold);
    editor.idle();
    assert_eq!(editor.raw()["who"], "b");
    editor.set_gold(3);
    let doc = editor.screen.document().unwrap();
    assert_eq!(doc.pending()[0].original, Some(json!(2)));
    editor.ask(EditorAction::DiscardAll);
    assert_eq!(*editor.raw(), json!({"who": "b", "gold": 2}));
    assert_eq!(on_disk(&dir.join("a.json"))["gold"], 777);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn save_and_leave_during_a_save_writes_the_later_edits_too() {
    let (mut editor, dir, lock) = with_a_open("save_then");
    editor.set_gold(5);
    let hold = lock.lock().unwrap();
    editor.ask(EditorAction::Save);
    editor.set_gold(6);
    editor.ask(EditorAction::SaveThen(Box::new(AppAction::GoToStart)));
    assert!(editor.app_actions.is_empty(), "not before it is saved");
    drop(hold);
    editor.idle();
    assert_eq!(editor.app_actions, [AppAction::GoToStart]);
    assert_eq!(on_disk(&dir.join("a.json"))["gold"], 6);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_edit_made_during_a_reload_is_kept() {
    let (mut editor, dir, lock) = with_a_open("reload");
    let hold = lock.lock().unwrap();
    editor.ask(EditorAction::Reload);
    editor.set_gold(9);
    drop(hold);
    editor.idle();
    assert_eq!(editor.raw()["gold"], 9);
    assert_eq!(editor.screen.unsaved_count(), 1);
    // Without an edit it is read again as usual.
    editor.ask(EditorAction::DiscardAll);
    std::fs::write(dir.join("a.json"), r#"{"who": "a", "gold": 30}"#).unwrap();
    editor.ask(EditorAction::Reload);
    editor.idle();
    assert_eq!(editor.raw()["gold"], 30);
    assert_eq!(editor.dialogs, 1, "what changed on disk");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_save_the_game_changed_is_asked_about() {
    let (mut editor, dir, _lock) = with_a_open("changed");
    let path = dir.join("a.json");
    let progress = json!({"who": "a", "gold": 1, "chapter": 2});
    std::fs::write(&path, progress.to_string()).unwrap();
    editor.set_gold(9);
    let leave = || Box::new(AppAction::GoToStart);
    editor.ask(EditorAction::SaveThen(leave()));
    editor.idle();
    assert_eq!(editor.dialogs, 1);
    assert_eq!(
        on_disk(&path),
        progress,
        "nothing written before the answer"
    );
    assert_eq!(editor.screen.unsaved_count(), 1);
    assert!(editor.app_actions.is_empty());

    editor.ask(EditorAction::Overwrite(Some(leave())));
    editor.idle();
    assert_eq!(on_disk(&path), json!({"who": "a", "gold": 9}));
    assert_eq!(editor.app_actions, [AppAction::GoToStart]);
    let backups = BackupManager::list_backups(&path).unwrap();
    assert_eq!(on_disk(Path::new(&backups[0].path)), progress);

    // The file is known again: the next save doesn't ask.
    editor.set_gold(10);
    editor.ask(EditorAction::Save);
    editor.idle();
    assert_eq!(editor.dialogs, 1);
    assert_eq!(on_disk(&path)["gold"], 10);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn restoring_a_database_discards_the_edited_cells() {
    let dir = folder("database");
    let db = dir.join("save.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE t (name TEXT); INSERT INTO t VALUES ('one');")
        .unwrap();
    let backup = BackupManager::create_backup(&db).unwrap();
    let mut editor = Editor::new(Arc::new(SqlitePlugin), &dir);
    editor.open("save");
    editor
        .screen
        .tables
        .set_cell("t", 1, "name", &json!("one"), json!("edited"));
    assert_eq!(editor.screen.unsaved_count(), 1);
    editor.ask(EditorAction::RestoreBackup {
        path: backup,
        when: "now".into(),
    });
    editor.idle();
    assert_eq!(editor.screen.unsaved_count(), 0);
    std::fs::remove_dir_all(&dir).ok();
}
