//! The application: state, frame layout, and how actions are applied.
//!
//! Each frame:
//! 1. input bookkeeping (focus-ring mode, zoom, global shortcuts);
//! 2. the top bar with the spectral line, the status line, then the current
//!    [`Screen`] in the remaining space;
//! 3. the dialog stack, toasts and the focus ring on top;
//! 4. the [`AppAction`]s collected while drawing are applied, asking first
//!    when one would throw away unsaved edits (see [`App::guard`]);
//! 5. preferences are written if anything in them changed.

use crate::actions::{AppAction, EditorAction};
use crate::dialogs::confirm::{ButtonKind, Confirm, ConfirmButton};
use crate::dialogs::folder_browser::FolderBrowser;
use crate::dialogs::{Dialog, DialogStack};
use crate::engine_meta;
use crate::keymap::{Command, Keymap};
use crate::notify::{FlashKind, Notifications};
use crate::prefs::{Prefs, PrefsStore};
use crate::screens::editor::{self, EditorScreen};
use crate::screens::start::{self, Notice, StartScreen, StartView};
use crate::tasks::{self, Task};
use crate::theme::{self, Palette};
use crate::updater::flow::UpdateFlow;
use crate::widgets::{self, FocusRing};
use egui::{Align, Id, Layout, Margin, RichText, Ui};
use egui_phosphor::regular as icon;
use prismatic_core::engines::types::EngineInfo;
use prismatic_core::engines::{validate_folder, EngineRegistry};
use prismatic_core::{CoreError, Session};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

pub const TOP_BAR_HEIGHT: f32 = 44.0;
pub const STATUS_HEIGHT: f32 = 26.0;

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
    updates: UpdateFlow,
    setup_done: bool,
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
            updates: UpdateFlow::default(),
            setup_done: false,
        }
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

    /// Install fonts, theme and image loaders. Returns false if it was
    /// already done.
    fn setup(&mut self, ctx: &egui::Context) -> bool {
        if self.setup_done {
            return false;
        }
        self.setup_done = true;
        egui_extras::install_image_loaders(ctx);
        ctx.set_fonts(crate::fonts::definitions());
        ctx.set_zoom_factor(self.prefs.zoom);
        ctx.options_mut(|o| o.zoom_with_keyboard = true);
        self.palette.install(ctx);
        true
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
        // Fonts and styles take effect from the next pass, so redo this one.
        if self.setup(&ctx) || self.sync_theme(&ctx) {
            ctx.request_discard("fonts or theme changed");
            return;
        }
        self.focus_ring.track_input(&ctx);
        let p = Arc::clone(&self.palette);

        // egui handles Ctrl+= / Ctrl+- / Ctrl+0; keep the result.
        let zoom = ctx.zoom_factor();
        if (zoom - self.prefs.zoom).abs() > 0.001 {
            self.prefs.set_zoom(zoom);
        }

        let keymap = Keymap::from_prefs(&self.prefs.keybindings);
        if keymap != self.keymap {
            self.keymap = keymap;
        }

        let mut actions = Vec::new();
        // Closing the window with unsaved edits asks first.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.unsaved() > 0
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            actions.push(AppAction::Quit);
        }
        if self.dialogs.is_empty() {
            self.shortcuts(&ctx, &mut actions);
        }
        self.poll_detect(&ctx, &mut actions);
        self.updates.poll(&ctx, &mut self.notify);

        self.top_bar(ui, &p, &mut actions);
        self.status_line(ui, &p);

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

        let duration = f64::from(self.prefs.notification_duration);
        self.notify
            .show_toasts(&ctx, &p, duration, STATUS_HEIGHT, &mut actions);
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

    fn top_bar(&mut self, ui: &mut Ui, p: &Palette, actions: &mut Vec<AppAction>) {
        let panel = egui::Panel::top("top_bar")
            .exact_size(TOP_BAR_HEIGHT)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(14, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add(
                        egui::Image::new(crate::assets::app_mark(p.mode))
                            .fit_to_exact_size(egui::vec2(24.0, 24.0)),
                    );
                    let crumbs = self.breadcrumb();
                    if crumbs.is_empty() {
                        ui.label(widgets::section(p, "Prismatic"));
                        return;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Screen::Editor(editor) = &self.screen {
                            editor.toolbar(ui, &self.keymap, actions);
                        }
                        ui.add_space(12.0);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let home = ui
                                .add(
                                    egui::Button::new(widgets::section(p, "Prismatic"))
                                        .frame_when_inactive(false),
                                )
                                .on_hover_text("Close the game and go back to the start screen");
                            if home.clicked() {
                                actions.push(AppAction::GoToStart);
                            }
                            let mut job = egui::text::LayoutJob::default();
                            for (i, crumb) in crumbs.iter().enumerate() {
                                let sep = egui::TextFormat {
                                    font_id: egui::FontId::proportional(14.0),
                                    color: p.text_secondary,
                                    ..Default::default()
                                };
                                job.append("›", if i == 0 { 0.0 } else { 6.0 }, sep);
                                let format = egui::TextFormat {
                                    font_id: egui::FontId::proportional(14.0),
                                    color: if i + 1 == crumbs.len() {
                                        p.text
                                    } else {
                                        p.text_secondary
                                    },
                                    ..Default::default()
                                };
                                job.append(crumb, 6.0, format);
                            }
                            ui.add(egui::Label::new(job).truncate())
                                .accessible_name(crumbs.join(" › "))
                                .on_hover_text(crumbs.join(" › "));
                        });
                    });
                });
            });
        // The spectral line: under the top bar, above the panes' fills.
        let r = panel.response.rect;
        let line = egui::Rect::from_min_max(
            egui::pos2(r.left(), r.bottom() - 1.0),
            egui::pos2(r.right(), r.bottom()),
        );
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            Id::unique("spectral_line"),
        ));
        painter.rect_filled(line, 0, p.divider);
        theme::paint_spectral_line(&painter, line, p.mode);
    }

    fn breadcrumb(&self) -> Vec<String> {
        match &self.screen {
            Screen::Start => Vec::new(),
            Screen::Editor(editor) => {
                let mut crumbs = vec![
                    editor.engine.name.clone(),
                    editor::game_label(&editor.game_dir),
                ];
                if let Some(save) = editor.selected_save_name() {
                    crumbs.push(save.to_string());
                }
                crumbs
            }
        }
    }

    fn status_line(&mut self, ui: &mut Ui, p: &Palette) {
        let now = ui.input(|i| i.time);
        let flash_secs = f64::from(self.prefs.status_flash_duration);
        let state = match &self.screen {
            Screen::Start => "No game open".to_string(),
            Screen::Editor(editor) => {
                let save = editor.selected_save_name().unwrap_or("No save selected");
                let unsaved = match editor.unsaved_count() {
                    0 => "No unsaved changes".to_string(),
                    1 => "1 unsaved change".to_string(),
                    n => format!("{n} unsaved changes"),
                };
                let saved = editor
                    .last_saved()
                    .map(|t| format!(" · Last saved {t}"))
                    .unwrap_or_default();
                format!("{} · {save} · {unsaved}{saved}", editor.engine.name)
            }
        };
        let flash = self
            .notify
            .current_flash(now, flash_secs)
            .map(|f| (f.text.clone(), f.kind));
        if flash.is_some() {
            ui.ctx().request_repaint_after_secs(1.0);
        }
        egui::Panel::bottom("status_line")
            .exact_size(STATUS_HEIGHT)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(14, 0)),
            )
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(r.left() - 14.0, r.top()),
                        egui::pos2(r.right() + 14.0, r.top() + 1.0),
                    ),
                    0,
                    p.divider,
                );
                ui.horizontal_centered(|ui| {
                    ui.label(widgets::meta(p, state));
                    if let Some((text, kind)) = flash {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let color = match kind {
                                FlashKind::Success => p.success,
                                FlashKind::Info => p.text_secondary,
                            };
                            let glyph = match kind {
                                FlashKind::Success => icon::CHECK_CIRCLE,
                                FlashKind::Info => icon::INFO,
                            };
                            // A long message is cut to the space left,
                            // keeping room for the icon.
                            let room = (ui.available_width() - 32.0).max(0.0);
                            ui.scope(|ui| {
                                ui.set_max_width(room);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(text)
                                            .text_style(crate::fonts::role::meta())
                                            .color(color),
                                    )
                                    .truncate(),
                                );
                            });
                            widgets::icon(ui, glyph, color, 13.0);
                        });
                    }
                });
            });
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
                self.screen = Screen::Start;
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
        self.dialogs.push(ctx, Box::new(dialog), None);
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
            AppAction::CheckForUpdates => self.updates.check_now(ctx, &mut self.notify),
            AppAction::InstallUpdate => {
                // Installing quits the app, so never with edits unsaved.
                let unsaved = match &self.screen {
                    Screen::Editor(editor) => editor.unsaved_count(),
                    Screen::Start => 0,
                };
                if unsaved > 0 {
                    self.notify.info_with_action(
                        "Save or discard your changes, then update",
                        "Update",
                        AppAction::InstallUpdate,
                    );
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
        self.screen = Screen::Editor(Box::new(EditorScreen::new(ctx, engine, game_dir)));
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

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }
}
