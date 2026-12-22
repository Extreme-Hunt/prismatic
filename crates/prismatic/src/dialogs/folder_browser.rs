//! The folder browser (replaces 1.x's SaveFolderPicker).
//!
//! It lists the subfolders of the current folder with how many matching
//! save files each holds, plus the matching files themselves. Listing and
//! checking a folder run in the background; so does the optional deep scan,
//! which counts saves in all subfolders and reports progress.
//!
//! "Select this folder" is enabled only when `validate_folder` accepts the
//! folder for the engine (game folder or save folder, depending on the
//! engine); otherwise the reason and a hint are shown in its place.

use super::{Dialog, DialogResult};
use crate::actions::AppAction;
use crate::app::Cx;
use crate::engine_meta;
use crate::fonts::role;
use crate::tasks::{self, Task};
use crate::theme::{palette, Palette};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Key, Layout, Margin, Modifiers, RichText, Ui};
use egui_phosphor::regular as icon;
use prismatic_core::browse::{self, SaveDirEntry, ScanCache, ScanProgress};
use prismatic_core::engines::types::{EngineInfo, FolderKind};
use prismatic_core::engines::{validate_folder, EnginePlugin};
use prismatic_core::CoreError;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ROW_HEIGHT: f32 = 30.0;

/// Whether the folder suits the engine: `Ok`, or the reason and a hint.
type Check = Result<(), (String, String)>;

struct Listing {
    entries: Result<Vec<SaveDirEntry>, String>,
    check: Check,
}

enum State {
    Loading(Task<Listing>),
    Ready(Listing),
}

struct Scan {
    task: Task<Result<(), String>, ScanProgress>,
    done: usize,
    total: usize,
    finished: bool,
}

pub struct FolderBrowser {
    engine: Arc<dyn EnginePlugin>,
    info: EngineInfo,
    scan_cache: Arc<ScanCache>,
    dir: PathBuf,
    path_input: String,
    state: State,
    deep_scan: bool,
    scan: Option<Scan>,
    system_picker: Option<Task<Option<PathBuf>>>,
    /// Select the folder as soon as it checks out (after the system picker).
    accept_when_valid: bool,
    focus_first_row: bool,
}

impl FolderBrowser {
    pub fn new(
        ctx: &egui::Context,
        engine: Arc<dyn EnginePlugin>,
        start_dir: PathBuf,
        deep_scan: bool,
        scan_cache: Arc<ScanCache>,
    ) -> Self {
        let info = engine.info();
        let state = State::Loading(list(ctx, &engine, &start_dir));
        Self {
            engine,
            info,
            scan_cache,
            path_input: start_dir.to_string_lossy().into_owned(),
            dir: start_dir,
            state,
            deep_scan,
            scan: None,
            system_picker: None,
            accept_when_valid: false,
            focus_first_row: true,
        }
    }

    pub fn engine_id(&self) -> &str {
        &self.info.id
    }

    /// The folder being shown.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn navigate(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.scan = None;
        self.path_input = dir.to_string_lossy().into_owned();
        self.state = State::Loading(list(ctx, &self.engine, &dir));
        self.dir = dir;
        self.focus_first_row = true;
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        let dir = self.dir.clone();
        let extensions = self.info.save_extensions.clone();
        let cache = Arc::clone(&self.scan_cache);
        let task = tasks::spawn(ctx, "deep-scan", move |cx| {
            browse::deep_scan(&dir, &extensions, &cache, |p| cx.progress(p))
                .map_err(|e| e.to_string())
        });
        self.scan = Some(Scan {
            task,
            done: 0,
            total: 0,
            finished: false,
        });
    }

    /// Collect finished background work.
    fn poll(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) -> Option<DialogResult> {
        if let State::Loading(task) = &mut self.state {
            if let Some(listing) = task.poll().result {
                let ok = listing.check.is_ok();
                let listed = listing.entries.is_ok();
                self.state = State::Ready(listing);
                if self.accept_when_valid {
                    self.accept_when_valid = false;
                    if ok {
                        return Some(self.select(cx));
                    }
                }
                if self.deep_scan && listed {
                    self.start_scan(ctx);
                }
            }
        }
        if let (Some(scan), State::Ready(listing)) = (&mut self.scan, &mut self.state) {
            let polled = scan.task.poll();
            for progress in polled.progress {
                scan.done = progress.folders_done;
                scan.total = progress.folders_total;
                if let Ok(entries) = &mut listing.entries {
                    if let Some(e) = entries
                        .iter_mut()
                        .find(|e| e.is_dir && e.path == progress.path)
                    {
                        e.file_count = progress.file_count;
                    }
                }
            }
            if polled.result.is_some() || scan.task.is_finished() {
                scan.finished = true;
            }
        }
        if let Some(picker) = &mut self.system_picker {
            if let Some(choice) = picker.poll().result {
                self.system_picker = None;
                if let Some(dir) = choice {
                    self.accept_when_valid = true;
                    self.navigate(ctx, dir);
                }
            } else if picker.is_finished() {
                self.system_picker = None;
            }
        }
        None
    }

    fn select(&mut self, cx: &mut Cx<'_>) -> DialogResult {
        cx.actions.push(AppAction::OpenGame {
            engine_id: self.info.id.clone(),
            game_dir: self.dir.clone(),
        });
        DialogResult::Close
    }

    fn open_system_picker(&mut self, ctx: &egui::Context) {
        let title = engine_meta::browser_title(&self.info);
        let dir = self.dir.clone();
        self.system_picker = Some(tasks::spawn(ctx, "folder-dialog", move |_| {
            rfd::FileDialog::new()
                .set_title(title)
                .set_directory(dir)
                .pick_folder()
        }));
    }

    fn path_bar(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let mut go = None;
        ui.horizontal(|ui| {
            let parent = self.dir.parent().map(Path::to_path_buf);
            let up = ui
                .add_enabled_ui(parent.is_some(), |ui| {
                    widgets::icon_button_sized(ui, icon::ARROW_UP, "Up one folder", 30.0)
                })
                .inner;
            if up.clicked() {
                go = parent;
            }
            let go_width = 48.0;
            let field_width = ui.available_width() - go_width - ui.spacing().item_spacing.x;
            // While not editing, show the end of a long path (the part that
            // tells folders apart); editing shows all of it, selected.
            let id = ui.make_persistent_id("folder_path");
            let editing = ui.memory(|m| m.has_focus(id));
            let mut text = if editing {
                std::mem::take(&mut self.path_input)
            } else {
                let font = egui::FontId::monospace(13.0);
                let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0')).max(1.0);
                let fits = ((field_width - 2.0 * ui.spacing().button_padding.x) / char_w) as usize;
                truncate_start(&self.path_input, fits)
            };
            let field = egui::TextEdit::singleline(&mut text)
                .id(id)
                .font(egui::TextStyle::Monospace)
                .desired_width(field_width)
                .hint_text("Folder path");
            let field = ui
                .add(field)
                .on_hover_text("Type a folder path and press Enter");
            if editing {
                self.path_input = text;
            }
            if field.gained_focus() {
                select_all(ui.ctx(), id, self.path_input.chars().count());
            }
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui
                .add_sized([go_width, 30.0], egui::Button::new("Go"))
                .clicked()
                || entered
            {
                let typed = self.path_input.trim();
                if !typed.is_empty() {
                    go = Some(PathBuf::from(typed));
                }
            }
        });
        go
    }

    fn list_ui(&mut self, ui: &mut Ui, p: &Palette, height: f32) -> Option<PathBuf> {
        let mut go = None;
        egui::Frame::new()
            .fill(p.panel)
            .stroke(egui::Stroke::new(1.0, p.divider))
            .corner_radius(6)
            .inner_margin(4)
            .show(ui, |ui| {
                ui.set_height(height);
                ui.set_width(ui.available_width());
                let listing = match &self.state {
                    State::Loading(_) => {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            widgets::busy(ui, "Reading folder…");
                        });
                        return;
                    }
                    State::Ready(listing) => listing,
                };
                let entries = match &listing.entries {
                    Ok(entries) => entries,
                    Err(e) => {
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.add_space(8.0);
                            widgets::icon(ui, icon::WARNING_CIRCLE, p.danger, 14.0);
                            ui.label(
                                RichText::new(format!("Couldn't open this folder: {e}"))
                                    .color(p.danger),
                            );
                        });
                        return;
                    }
                };
                if entries.is_empty() {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("No subfolders or save files here.")
                                .color(p.text_secondary),
                        );
                    });
                    return;
                }
                let focus_first = std::mem::take(&mut self.focus_first_row);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW_HEIGHT, entries.len(), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, entry) in entries
                            .iter()
                            .enumerate()
                            .skip(range.start)
                            .take(range.len())
                        {
                            if let Some(dir) = row(ui, p, entry, focus_first && i == 0) {
                                go = Some(dir);
                            }
                        }
                    });
            });
        go
    }

    fn check_ui(&self, ui: &mut Ui, p: &Palette) {
        let listing = match &self.state {
            State::Ready(listing) if listing.entries.is_ok() => listing,
            State::Ready(_) => return,
            State::Loading(_) => {
                widgets::busy(ui, "Checking this folder…");
                return;
            }
        };
        match &listing.check {
            Ok(()) => {
                let text = match self.info.folder_kind {
                    FolderKind::GameRoot => format!("This is a {} game folder.", self.info.name),
                    FolderKind::SaveFolder => {
                        let n = listing
                            .entries
                            .as_ref()
                            .map(|e| e.iter().filter(|e| !e.is_dir).count())
                            .unwrap_or(0);
                        let files = if n == 1 { "save file" } else { "save files" };
                        format!("{n} {} {files} in this folder.", self.info.name)
                    }
                };
                ui.horizontal(|ui| {
                    widgets::icon(ui, icon::CHECK_CIRCLE, p.success, 16.0);
                    ui.label(RichText::new(text).color(p.text));
                });
            }
            Err((reason, hint)) => {
                ui.horizontal_top(|ui| {
                    widgets::icon(ui, icon::INFO, p.text_secondary, 16.0);
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(RichText::new(reason).color(p.text)).wrap());
                        if !hint.is_empty() {
                            ui.add(egui::Label::new(widgets::meta(p, hint.as_str())).wrap());
                        }
                    });
                });
            }
        }
    }
}

/// One row of the list. Returns the folder to open when a folder row is
/// activated.
fn row(ui: &mut Ui, p: &Palette, entry: &SaveDirEntry, focus: bool) -> Option<PathBuf> {
    let count = if entry.is_dir && entry.file_count > 0 {
        Some(if entry.file_count == 1 {
            "1 save".to_string()
        } else {
            format!("{} saves", entry.file_count)
        })
    } else {
        None
    };
    let draw = |ui: &mut Ui| {
        ui.set_height(ROW_HEIGHT - 8.0);
        ui.horizontal_centered(|ui| {
            let (glyph, color) = if entry.is_dir {
                (icon::FOLDER, p.text_secondary)
            } else {
                (icon::FILE, p.text_secondary)
            };
            widgets::icon(ui, glyph, color, 16.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(count) = &count {
                    ui.label(
                        RichText::new(count)
                            .text_style(role::numeric_meta())
                            .color(p.focus),
                    );
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&entry.name).color(p.text)).truncate());
                });
            });
        });
    };
    if entry.is_dir {
        let name = match &count {
            Some(c) => format!("{}, {c}", entry.name),
            None => entry.name.clone(),
        };
        let response = widgets::clickable(
            ui,
            &entry.path,
            &name,
            false,
            Margin::symmetric(8, 4),
            4,
            draw,
        )
        .response;
        if focus {
            response.request_focus();
        }
        if response.clicked() {
            return Some(PathBuf::from(&entry.path));
        }
    } else {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                draw(ui)
            });
    }
    None
}

/// `text` cut from the start to at most `max` characters, with "…" in front.
fn truncate_start(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max || max < 2 {
        return text.to_string();
    }
    let tail: String = text.chars().skip(count - (max - 1)).collect();
    format!("…{tail}")
}

fn select_all(ctx: &egui::Context, id: egui::Id, len: usize) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let range = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(len),
        );
        state.cursor.set_char_range(Some(range));
        state.store(ctx, id);
    }
}

/// List `dir` and check it for the engine, in the background.
fn list(ctx: &egui::Context, engine: &Arc<dyn EnginePlugin>, dir: &Path) -> Task<Listing> {
    let engine = Arc::clone(engine);
    let dir = dir.to_path_buf();
    tasks::spawn(ctx, "list-folder", move |_| {
        let extensions = engine.info().save_extensions;
        let entries = browse::browse_dir(&dir, &extensions).map_err(|e| e.to_string());
        let check = match validate_folder(engine.as_ref(), &dir) {
            Ok(()) => Ok(()),
            Err(CoreError::InvalidFolder { reason, hint }) => Err((reason, hint)),
            Err(e) => Err((e.to_string(), String::new())),
        };
        Listing { entries, check }
    })
}

impl Dialog for FolderBrowser {
    fn width(&self) -> f32 {
        640.0
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, _first_frame: bool) -> DialogResult {
        let ctx = ui.ctx().clone();
        let p = palette(&ctx);
        if let Some(result) = self.poll(&ctx, cx) {
            return result;
        }

        ui.label(widgets::title(&p, engine_meta::browser_title(&self.info)));
        if let Some(hint) = &self.info.save_dir_hint {
            ui.add(egui::Label::new(RichText::new(hint).color(p.text_secondary)).wrap());
        }
        ui.add_space(10.0);

        let mut go = self.path_bar(ui);
        if ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowUp)) {
            go = go.or_else(|| self.dir.parent().map(Path::to_path_buf));
        }

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let mut deep = self.deep_scan;
            let toggle = ui.checkbox(&mut deep, "Count saves in all subfolders");
            if toggle.changed() {
                self.deep_scan = deep;
                cx.prefs.deep_scan_default = deep;
                if deep && matches!(&self.state, State::Ready(l) if l.entries.is_ok()) {
                    self.start_scan(&ctx);
                } else {
                    self.scan = None;
                }
            }
            if let Some(scan) = &self.scan {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if scan.finished {
                        let n = scan.total;
                        let folders = if n == 1 { "folder" } else { "folders" };
                        ui.label(widgets::meta(&p, format!("Counted saves in {n} {folders}")));
                    } else {
                        ui.label(widgets::meta(
                            &p,
                            format!("Scanning {}/{} folders…", scan.done, scan.total),
                        ));
                        ui.add(egui::Spinner::new().size(12.0).color(p.text_secondary));
                    }
                });
            }
        });
        ui.add_space(4.0);

        let screen_h = ctx.content_rect().height();
        let list_height = (screen_h - 400.0).clamp(140.0, 380.0);
        if let Some(dir) = self.list_ui(ui, &p, list_height) {
            go = Some(dir);
        }
        ui.add_space(8.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), 40.0), |ui| {
            ui.set_min_height(40.0);
            self.check_ui(ui, &p);
        });
        ui.add_space(8.0);
        widgets::divider(ui);
        ui.add_space(12.0);

        let mut result = DialogResult::Open;
        ui.horizontal(|ui| {
            let picking = self.system_picker.is_some();
            let system = ui.add_enabled(
                !picking,
                egui::Button::new(if picking {
                    "Waiting for the system folder picker…"
                } else {
                    "Use system folder picker…"
                })
                .frame_when_inactive(false),
            );
            if system.clicked() {
                self.open_system_picker(&ctx);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let valid = matches!(&self.state, State::Ready(l) if l.check.is_ok());
                let select = ui.add_enabled(valid, PrimaryButton::new("Select this folder"));
                if select.clicked() {
                    result = self.select(cx);
                }
                if ui.button("Cancel").clicked() {
                    result = DialogResult::Close;
                }
            });
        });

        if let Some(dir) = go {
            self.navigate(&ctx, dir);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn truncate_start_keeps_the_end() {
        assert_eq!(super::truncate_start("abcdef", 10), "abcdef");
        assert_eq!(super::truncate_start("abcdef", 4), "…def");
        assert_eq!(super::truncate_start("ab", 1), "ab");
    }
}
