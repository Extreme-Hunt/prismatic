//! The application: state, frame layout, and how actions are applied.
//!
//! Each frame:
//! 1. input bookkeeping (focus-ring mode, zoom, global shortcuts);
//! 2. the current [`Screen`], which draws its own bars;
//! 3. the dialog stack, toasts and the focus ring on top;
//! 4. the [`AppAction`]s collected while drawing are applied, asking first
//!    when one would throw away unsaved edits (see [`App::guard`]);
//! 5. preferences are written if anything in them changed.

use crate::actions::{AppAction, EditorAction};
use crate::dialogs::confirm::{ButtonKind, Confirm, ConfirmButton};
use crate::dialogs::folder_browser::FolderBrowser;
use crate::dialogs::settings::Settings;
use crate::dialogs::shortcuts::ShortcutsOverlay;
use crate::dialogs::{Dialog, DialogStack};
use crate::engine_meta;
use crate::keymap::{Command, Keymap};
use crate::notify::{FlashKind, Notifications};
use crate::prefs::{Prefs, PrefsStore};
use crate::screens::editor::{self, EditorScreen};
use crate::screens::start::{self, Notice, StartScreen, StartView};
use crate::tasks::{self, Task};
use crate::theme::Palette;
use crate::updater::flow::{CheckFn, UpdateFlow, UpdateStatus};
use crate::widgets::FocusRing;
use egui::{Id, Ui};
use prismatic_core::engines::types::EngineInfo;
use prismatic_core::engines::{validate_folder, EngineRegistry};
use prismatic_core::{CoreError, Session};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

/// Which main view is showing.
pub enum Screen {
    Start,
    Editor(Box<EditorScreen>),
}

/// What screens and dialogs may use while drawing (and the editor while
/// handling an action).
pub struct Cx<'a> {
    pub prefs: &'a mut Prefs,
    pub session: &'a Session,
    pub notify: &'a mut Notifications,
    pub actions: &'a mut Vec<AppAction>,
    pub keymap: &'a Keymap,
    /// Dialogs to open once the frame is drawn.
    pub dialogs: &'a mut Vec<(Box<dyn Dialog>, Option<Id>)>,
    /// Set when the save shown changed under the text fields (undo,
    /// reload, discard), so their unfinished drafts are dropped.
    pub clear_drafts: bool,
    /// The updater's state, for Settings › General.
    pub update_status: UpdateStatus,
}

impl Cx<'_> {
    /// Open `dialog` after this frame; `opener` gets focus back on close.
    pub fn open_dialog(&mut self, dialog: Box<dyn Dialog>, opener: Option<Id>) {
        self.dialogs.push((dialog, opener));
    }
}

/// Result of "Open a game folder…": the folder dialog plus detection.
enum Detected {
    Cancelled,
    Unknown(PathBuf),
    Engine {
        engine_id: String,
        dir: PathBuf,
        valid: bool,
    },
}

pub struct App {
    prefs: Prefs,
    saved_prefs: Prefs,
    store: PrefsStore,
    palette: Arc<Palette>,
    session: Session,
    engines: Vec<EngineInfo>,
    screen: Screen,
    start: StartScreen,
    dialogs: DialogStack,
    notify: Notifications,
    detect: Option<Task<Detected>>,
    focus_ring: FocusRing,
    keymap: Keymap,
    /// Set by [`AppAction::Quit`]: the next close request goes through.
    allow_close: bool,
    /// The dialog asking about unsaved edits before quitting.
    quit_prompt: Option<u64>,
    updates: UpdateFlow,
    setup_done: bool,
    /// The font choices the installed fonts were built for.
    fonts_for: (String, String),
    /// The zoom last applied to the context, to tell a change made in
    /// Settings from one made with Ctrl+= / Ctrl+-.
    applied_zoom: f32,
}

impl App {
    /// The app with preferences from the platform config folder.
    pub fn new(ctx: &egui::Context) -> Self {
        let mut app = Self::with_store(PrefsStore::platform());
        app.setup(ctx);
        // Only the real app checks for updates; tests build it without.
        app.updates = UpdateFlow::startup(ctx, app.prefs.update_mode);
        app
    }

    /// The app reading and writing preferences through `store`. Fonts,
    /// theme and image loaders are installed on the first frame.
    pub fn with_store(store: PrefsStore) -> Self {
        let loaded = store.load();
        let mut notify = Notifications::default();
        if let Some(problem) = loaded.problem {
            notify.error(problem);
        }
        let session = Session::default();
        let engines = session.registry().list_engines();
        let palette = Arc::new(Palette::new(loaded.prefs.theme, &loaded.prefs.accent_color));
        let loaded_keys = loaded.prefs.keybindings.clone();
        Self {
            saved_prefs: loaded.prefs.clone(),
            prefs: loaded.prefs,
            store,
            palette,
            session,
            engines,
            screen: Screen::Start,
            start: StartScreen::default(),
            dialogs: DialogStack::default(),
            notify,
            detect: None,
            focus_ring: FocusRing::default(),
            keymap: Keymap::from_prefs(&loaded_keys),
            allow_close: false,
            quit_prompt: None,
            updates: UpdateFlow::default(),
            setup_done: false,
            fonts_for: (String::new(), String::new()),
            applied_zoom: 1.0,
        }
    }

    /// Use `checker` instead of the update server (tests).
    pub fn set_update_checker(&mut self, checker: CheckFn) {
        self.updates = UpdateFlow::with_checker(checker);
        self.updates.set_mode(self.prefs.update_mode);
    }

    /// In-memory preferences, for tests.
    pub fn with_prefs(prefs: Prefs) -> Self {
        let mut app = Self::with_store(PrefsStore::in_memory());
        app.palette = Arc::new(Palette::new(prefs.theme, &prefs.accent_color));
        app.saved_prefs = prefs.clone();
        app.keymap = Keymap::from_prefs(&prefs.keybindings);
        app.prefs = prefs;
        app
    }

    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    pub fn prefs_mut(&mut self) -> &mut Prefs {
        &mut self.prefs
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    pub fn dialog_count(&self) -> usize {
        self.dialogs.len()
    }

    /// The editor screen, if a game is open.
    pub fn editor(&self) -> Option<&EditorScreen> {
        match &self.screen {
            Screen::Editor(editor) => Some(editor),
            Screen::Start => None,
        }
    }

    fn editor_mut(&mut self) -> Option<&mut EditorScreen> {
        match &mut self.screen {
            Screen::Editor(editor) => Some(editor),
            Screen::Start => None,
        }
    }

    fn unsaved(&self) -> usize {
        self.editor().map_or(0, EditorScreen::unsaved_count)
    }

    /// Put text still being typed into the open save.
    fn commit_typing(&mut self, ctx: &egui::Context) {
        if let Screen::Editor(editor) = &mut self.screen {
            editor.commit_typing(ctx, &mut self.notify);
        }
    }

    /// Install fonts, theme and image loaders. Returns false if it was
    /// already done.
    fn setup(&mut self, ctx: &egui::Context) -> bool {
        if self.setup_done {
            return false;
        }
        self.setup_done = true;
        egui_extras::install_image_loaders(ctx);
        self.sync_fonts(ctx);
        ctx.set_zoom_factor(self.prefs.zoom);
        self.applied_zoom = self.prefs.zoom;
        ctx.options_mut(|o| o.zoom_with_keyboard = true);
        self.palette.install(ctx);
        true
    }

    /// Rebuild the fonts when a font preference changed.
    fn sync_fonts(&mut self, ctx: &egui::Context) -> bool {
        let wanted = (self.prefs.app_font.clone(), self.prefs.mono_font.clone());
        if self.fonts_for == wanted {
            return false;
        }
        crate::fonts::install(ctx, &wanted.0, &wanted.1);
        self.fonts_for = wanted;
        true
    }

    /// Keep the context's zoom and the preference in step: Settings
    /// changes the preference, Ctrl+= / Ctrl+- / Ctrl+0 change the context.
    fn sync_zoom(&mut self, ctx: &egui::Context) {
        let pref = self.prefs.zoom;
        if (pref - self.applied_zoom).abs() > 0.001 {
            ctx.set_zoom_factor(pref);
            self.applied_zoom = pref;
            return;
        }
        let zoom = ctx.zoom_factor();
        if (zoom - self.applied_zoom).abs() > 0.001 {
            self.prefs.set_zoom(zoom);
            if (self.prefs.zoom - zoom).abs() > 0.001 {
                // Outside the preference's range: hold it at the limit.
                ctx.set_zoom_factor(self.prefs.zoom);
            }
            self.applied_zoom = self.prefs.zoom;
        }
    }

    /// Re-apply the theme when the theme or accent preference changed.
    fn sync_theme(&mut self, ctx: &egui::Context) -> bool {
        let wanted = Palette::new(self.prefs.theme, &self.prefs.accent_color);
        if *self.palette == wanted {
            return false;
        }
        self.palette = Arc::new(wanted);
        self.palette.install(ctx);
        true
    }

    /// Draw one frame. eframe calls this through [`eframe::App::ui`]; tests
    /// call it from an `egui_kittest` harness.
    pub fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        // Fonts and styles take effect from the next pass. On the first
        // frame nothing is drawn (the icon font isn't there yet); later the
        // pass is drawn anyway and discarded, so the focused widget is still
        // seen and keeps focus (Settings changes these while you type).
        if self.setup(&ctx) {
            ctx.request_discard("fonts and theme installed");
            return;
        }
        if self.sync_fonts(&ctx) | self.sync_theme(&ctx) {
            ctx.request_discard("fonts or theme changed");
        }
        self.focus_ring.track_input(&ctx);
        let p = Arc::clone(&self.palette);

        self.sync_zoom(&ctx);
        self.updates.set_mode(self.prefs.update_mode);

        let keymap = Keymap::from_prefs(&self.prefs.keybindings);
        if keymap != self.keymap {
            self.keymap = keymap;
        }

        let mut actions = Vec::new();
        // Closing the window asks about unsaved edits, so quitting does that.
        // The app menu, whose Quit wouldn't, is off (main.rs), so its other
        // window shortcuts are handled here too.
        #[cfg(target_os = "macos")]
        {
            let (close, minimize) = ctx.input_mut(|i| {
                let mut pressed = |key| i.consume_key(egui::Modifiers::COMMAND, key);
                (
                    pressed(egui::Key::Q) | pressed(egui::Key::W),
                    pressed(egui::Key::M),
                )
            });
            if close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if minimize {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
        // Closing the window with unsaved edits asks first, once.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            self.commit_typing(&ctx);
            if self.unsaved() > 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                let asking = self.quit_prompt.is_some_and(|d| self.dialogs.is_open(d));
                if !asking {
                    actions.push(AppAction::Quit);
                }
            }
        }
        if self.dialogs.is_empty() {
            self.shortcuts(&ctx, &mut actions);
        }
        self.poll_detect(&ctx, &mut actions);
        actions.extend(self.updates.poll(&ctx, &mut self.notify));

        let mut requests = Vec::new();
        let mut clear_drafts = false;
        {
            let mut cx = Cx {
                prefs: &mut self.prefs,
                session: &self.session,
                notify: &mut self.notify,
                actions: &mut actions,
                keymap: &self.keymap,
                dialogs: &mut requests,
                clear_drafts: false,
                update_status: self.updates.status(),
            };
            match &mut self.screen {
                Screen::Start => {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().fill(p.canvas))
                        .show(ui, |ui| {
                            let view = StartView {
                                engines: &self.engines,
                                detecting: self.detect.is_some(),
                            };
                            self.start.ui(ui, &mut cx, &view);
                        });
                }
                Screen::Editor(editor) => editor.ui(ui, &mut cx),
            }
            self.dialogs.show(&ctx, &mut cx);
            clear_drafts |= cx.clear_drafts;
        }

        // Pages and the editor have a bar at the bottom to stay clear of.
        let bar = match (&self.screen, self.dialogs.is_empty()) {
            (Screen::Start, true) => 0.0,
            _ => editor::changes::HEIGHT,
        };
        if matches!(self.screen, Screen::Start) || self.dialogs.shows_page() {
            let secs = f64::from(self.prefs.status_flash_duration);
            self.notify.show_flash(&ctx, &p, secs, bar);
        }
        let duration = f64::from(self.prefs.notification_duration);
        self.notify
            .show_toasts(&ctx, &p, duration, bar, &mut actions);
        self.focus_ring.paint(&ctx, &p);

        for (dialog, opener) in requests {
            self.dialogs.push(&ctx, dialog, opener);
        }
        let mut queue: VecDeque<AppAction> = actions.into();
        while let Some(action) = queue.pop_front() {
            let (more, clear) = self.apply(&ctx, action);
            clear_drafts |= clear;
            queue.extend(more);
        }
        if clear_drafts {
            crate::screens::editor::cells::clear_drafts(&ctx);
        }
        self.save_prefs_if_changed();
    }

    /// Keyboard shortcuts from the keymap. Undo/redo yield to a focused
    /// text field; Save and Reload wait one frame for it to commit.
    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        let text_focused = ctx.egui_wants_keyboard_input();
        for command in self.keymap.consume(ctx, text_focused) {
            let editor_action = match command {
                Command::OpenFolder => {
                    actions.push(AppAction::OpenGameFolder);
                    continue;
                }
                Command::OpenSettings => {
                    actions.push(AppAction::OpenSettings {
                        page: None,
                        opener: None,
                    });
                    continue;
                }
                Command::ShowShortcuts | Command::ShowShortcutsAlt => {
                    actions.push(AppAction::ShowShortcuts { opener: None });
                    continue;
                }
                Command::Save => EditorAction::Save,
                Command::Undo => EditorAction::Undo,
                Command::Redo | Command::RedoAlt => EditorAction::Redo,
                Command::Reload => EditorAction::Reload,
                Command::FocusSearch => EditorAction::FocusSearch,
                Command::ToggleBatch => EditorAction::ToggleBatch,
            };
            let Some(editor) = self.editor_mut() else {
                continue;
            };
            let commits_first = matches!(editor_action, EditorAction::Save | EditorAction::Reload);
            if text_focused && commits_first {
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
                editor.defer(editor_action);
            } else {
                actions.push(AppAction::Editor(editor_action));
            }
        }
    }

    fn poll_detect(&mut self, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        let Some(task) = &mut self.detect else {
            return;
        };
        let polled = task.poll();
        let finished = task.is_finished();
        match polled.result {
            Some(Detected::Cancelled) => {}
            Some(Detected::Unknown(dir)) => {
                // The open game stays open; leaving it is the user's choice
                // and asks about unsaved edits.
                if self.editor().is_some() {
                    self.notify.error_with_action(
                        format!("No supported engine found in {}.", dir.display()),
                        "Choose the engine",
                        AppAction::GoToStart,
                    );
                }
                self.start.notice = Some(Notice::NotDetected(dir));
            }
            Some(Detected::Engine {
                engine_id,
                dir,
                valid: true,
            }) => actions.push(AppAction::OpenGame {
                engine_id,
                game_dir: dir,
            }),
            Some(Detected::Engine { engine_id, dir, .. }) => {
                actions.push(AppAction::BrowseForEngine {
                    engine_id,
                    start_dir: Some(dir),
                    opener: None,
                })
            }
            None if !finished => return,
            None => {}
        }
        self.detect = None;
        ctx.request_repaint();
    }

    /// Apply one action. Returns follow-up actions and whether text-field
    /// drafts should be dropped.
    fn apply(&mut self, ctx: &egui::Context, action: AppAction) -> (Vec<AppAction>, bool) {
        if leaves_or_writes(&action) {
            self.commit_typing(ctx);
        }
        if self.guard(ctx, &action) {
            return (Vec::new(), false);
        }
        self.apply_now(ctx, action)
    }

    /// If `action` would throw away unsaved edits, ask first and return
    /// true. The dialog's buttons send the action again wrapped in
    /// [`AppAction::Proceed`], or save first with `SaveThen`.
    fn guard(&mut self, ctx: &egui::Context, action: &AppAction) -> bool {
        let Some(editor) = self.editor() else {
            return false;
        };
        let n = editor.unsaved_count();
        if n == 0 {
            return false;
        }
        let changes = if n == 1 {
            "1 unsaved change".to_string()
        } else {
            format!("{n} unsaved changes")
        };
        let save = editor
            .selected_save_name()
            .unwrap_or("this save")
            .to_string();
        let leaving = match action {
            AppAction::GoToStart
            | AppAction::OpenGame { .. }
            | AppAction::OpenRecent { .. }
            | AppAction::Quit => true,
            AppAction::Editor(EditorAction::SelectSave(i)) => editor.selected_index() != Some(*i),
            _ => false,
        };
        let dialog = if leaving {
            Confirm::new(
                format!("Save changes to {save}?"),
                format!("You have {changes}. They are lost if you don't save them."),
                vec![
                    ConfirmButton::new(
                        "Discard changes",
                        ButtonKind::Danger,
                        Some(AppAction::Proceed(Box::new(action.clone()))),
                    ),
                    ConfirmButton::cancel(),
                    ConfirmButton::new(
                        "Save",
                        ButtonKind::Primary,
                        Some(AppAction::Editor(EditorAction::SaveThen(Box::new(
                            AppAction::Proceed(Box::new(action.clone())),
                        )))),
                    ),
                ],
                2,
            )
        } else {
            match action {
                AppAction::Editor(EditorAction::Reload) => Confirm::new(
                    format!("Reload and discard {changes}?"),
                    format!("{save} is read from disk again. Edits you haven't saved are lost."),
                    vec![
                        ConfirmButton::cancel(),
                        ConfirmButton::new(
                            "Reload and discard",
                            ButtonKind::Danger,
                            Some(AppAction::Proceed(Box::new(action.clone()))),
                        ),
                    ],
                    0,
                ),
                AppAction::Editor(EditorAction::DiscardAll) => Confirm::new(
                    format!("Discard {changes}?"),
                    format!(
                        "{save} goes back to how it was when you opened it. This can't be undone."
                    ),
                    vec![
                        ConfirmButton::cancel(),
                        ConfirmButton::new(
                            "Discard all",
                            ButtonKind::Danger,
                            Some(AppAction::Proceed(Box::new(action.clone()))),
                        ),
                    ],
                    0,
                ),
                _ => return false,
            }
        };
        let serial = self.dialogs.push(ctx, Box::new(dialog), None);
        if *action == AppAction::Quit {
            self.quit_prompt = Some(serial);
        }
        true
    }

    fn apply_now(&mut self, ctx: &egui::Context, action: AppAction) -> (Vec<AppAction>, bool) {
        let mut more = Vec::new();
        match action {
            AppAction::Proceed(inner) => return self.apply_now(ctx, *inner),
            AppAction::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            AppAction::Editor(editor_action) => {
                let mut requests = Vec::new();
                let mut cx = Cx {
                    prefs: &mut self.prefs,
                    session: &self.session,
                    notify: &mut self.notify,
                    actions: &mut more,
                    keymap: &self.keymap,
                    dialogs: &mut requests,
                    clear_drafts: false,
                    update_status: self.updates.status(),
                };
                if let Screen::Editor(editor) = &mut self.screen {
                    editor.handle(ctx, editor_action, &mut cx);
                }
                let clear = cx.clear_drafts;
                for (dialog, opener) in requests {
                    self.dialogs.push(ctx, dialog, opener);
                }
                return (more, clear);
            }
            AppAction::OpenGameFolder => {
                if self.detect.is_none() {
                    self.detect = Some(tasks::spawn(ctx, "detect-engine", |_| {
                        let Some(dir) = rfd::FileDialog::new()
                            .set_title("Open a game folder")
                            .pick_folder()
                        else {
                            return Detected::Cancelled;
                        };
                        let registry = EngineRegistry::with_builtin_engines();
                        match registry.detect_engine(&dir) {
                            Some(engine) => Detected::Engine {
                                engine_id: engine.info().id,
                                valid: validate_folder(engine.as_ref(), &dir).is_ok(),
                                dir,
                            },
                            None => Detected::Unknown(dir),
                        }
                    }));
                }
            }
            AppAction::BrowseForEngine {
                engine_id,
                start_dir,
                opener,
            } => {
                let Some(engine) = self.session.registry().get_engine(&engine_id) else {
                    return (more, false);
                };
                let last = self.prefs.last_dir_per_engine.get(&engine_id).cloned();
                let dir = start_dir
                    .filter(|d| d.is_dir())
                    .unwrap_or_else(|| engine_meta::start_dir(&engine_id, last.as_deref()));
                let browser = FolderBrowser::new(
                    ctx,
                    engine,
                    dir,
                    self.prefs.deep_scan_default,
                    self.session.scan_cache(),
                );
                self.dialogs.push(ctx, Box::new(browser), opener);
            }
            AppAction::OpenGame {
                engine_id,
                game_dir,
            } => self.open_game(ctx, &engine_id, game_dir),
            AppAction::OpenRecent {
                engine_id,
                game_dir,
            } => {
                if game_dir.is_dir() {
                    self.open_game(ctx, &engine_id, game_dir);
                } else {
                    self.notify.error_with_action(
                        format!("This folder no longer exists: {}", game_dir.display()),
                        "Remove from recent games",
                        AppAction::RemoveRecent {
                            engine_id,
                            game_dir,
                        },
                    );
                }
            }
            AppAction::RemoveRecent {
                engine_id,
                game_dir,
            } => {
                self.prefs
                    .remove_recent(&engine_id, &game_dir.to_string_lossy());
                self.notify.flash(
                    format!(
                        "Removed {} from recent games",
                        start::folder_name(&game_dir)
                    ),
                    FlashKind::Info,
                );
            }
            AppAction::GoToStart => self.screen = Screen::Start,
            AppAction::SetEngineOrder(order) => self.prefs.engine_order = order,
            AppAction::ResetEngineOrder => self.prefs.engine_order.clear(),
            AppAction::CheckForUpdates => self.updates.check_now(ctx),
            AppAction::OpenSettings { page, opener } => {
                let settings = Settings::new(ctx, page, &self.prefs);
                self.dialogs.push(ctx, Box::new(settings), opener);
            }
            AppAction::ShowShortcuts { opener } => {
                self.dialogs.push(ctx, Box::new(ShortcutsOverlay), opener);
            }
            AppAction::InstallUpdate => {
                if let Some(page) = self.updates.download_page() {
                    ctx.open_url(egui::OpenUrl::new_tab(page));
                    return (more, false);
                }
                // Installing quits the app, so never with edits unsaved.
                let unsaved = match &self.screen {
                    Screen::Editor(editor) => editor.unsaved_count(),
                    Screen::Start => 0,
                };
                if unsaved > 0 {
                    let (message, label) = match self.updates.status() {
                        UpdateStatus::Ready(_) => (
                            "Save or discard your changes, then restart to update",
                            "Restart to update",
                        ),
                        _ => ("Save or discard your changes, then update", "Update"),
                    };
                    self.notify
                        .info_with_action(message, label, AppAction::InstallUpdate);
                } else {
                    self.updates.install_now(ctx, &mut self.notify);
                }
            }
        }
        (more, false)
    }

    fn open_game(&mut self, ctx: &egui::Context, engine_id: &str, game_dir: PathBuf) {
        let result = self
            .session
            .set_game(engine_id, &game_dir)
            .and_then(|()| self.session.engine().cloned().ok_or(CoreError::NoEngine));
        let engine = match result {
            Ok(engine) => engine,
            Err(e) => {
                self.notify.error(format!("Couldn't open this game: {e}"));
                return;
            }
        };
        let dir_text = game_dir.to_string_lossy().into_owned();
        self.prefs
            .add_recent(engine_id, &dir_text, start::now_secs());
        self.prefs
            .last_dir_per_engine
            .insert(engine_id.to_string(), dir_text);
        let name = engine.info().name;
        self.notify.flash(
            format!("Opened {} ({name})", start::folder_name(&game_dir)),
            FlashKind::Success,
        );
        self.start.notice = None;
        self.start.reorder = false;
        self.screen = Screen::Editor(Box::new(EditorScreen::new(
            ctx,
            engine,
            game_dir,
            self.prefs.show_unchanged_default,
        )));
    }

    fn save_prefs_if_changed(&mut self) {
        if self.prefs == self.saved_prefs {
            return;
        }
        match self.store.save(&self.prefs) {
            Ok(()) => self.saved_prefs = self.prefs.clone(),
            Err(e) => {
                // Don't retry every frame; the next change tries again.
                self.saved_prefs = self.prefs.clone();
                self.notify
                    .error(format!("Couldn't save your preferences: {e}"));
            }
        }
    }
}

/// Whether `action` writes the open save or may leave it, so text still
/// being typed has to be put into it first.
fn leaves_or_writes(action: &AppAction) -> bool {
    match action {
        AppAction::GoToStart
        | AppAction::OpenGame { .. }
        | AppAction::OpenRecent { .. }
        | AppAction::Quit
        | AppAction::InstallUpdate => true,
        AppAction::Editor(action) => matches!(
            action,
            EditorAction::SelectSave(_)
                | EditorAction::Save
                | EditorAction::Overwrite(_)
                | EditorAction::SaveThen(_)
                | EditorAction::Reload
        ),
        _ => false,
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::ToastKind;

    #[test]
    fn a_folder_without_an_engine_leaves_the_open_game_alone() {
        let dir = std::env::temp_dir().join(format!("prismatic_unknown_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut h = egui_kittest::Harness::builder().build_ui_state(
            |ui, app: &mut App| app.frame(ui),
            App::with_prefs(Prefs::default()),
        );
        h.run_steps(2);
        let ctx = h.ctx.clone();
        // The native folder dialog can't run here, only what follows it.
        let detected = |h: &mut egui_kittest::Harness<'_, App>| {
            let folder = PathBuf::from("holiday photos");
            let task = tasks::spawn(&ctx, "test-detect", |_| Detected::Unknown(folder));
            h.state_mut().detect = Some(task);
            for _ in 0..200 {
                h.step();
                if h.state().detect.is_none() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("the folder check never finished");
        };
        detected(&mut h);
        assert!(h.state().start.notice.is_some(), "the start screen says so");
        assert!(h.state().notify.toasts().is_empty());

        h.state_mut().open_game(&ctx, "rpg-maker-mv", dir.clone());
        detected(&mut h);
        assert!(h.state().editor().is_some(), "the game is still open");
        let toast = &h.state().notify.toasts()[0];
        assert_eq!(toast.kind, ToastKind::Error);
        assert!(toast.message.contains("holiday photos"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
