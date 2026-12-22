//! The editor workspace. Phase 2 draws the three-pane skeleton so the flow
//! from the start screen works end to end: the left pane holds the game card
//! and the save list (listed in the background), the centre shows the
//! selected save, and the right pane is the (still empty) changes panel.
//!
//! Phase 3 fills this in: section tabs and tables in the centre, the undo
//! stack behind the changes pane, Save/Reload/Compare/Backups in the top
//! bar. [`EditorScreen`] is where that state lives.

use crate::actions::AppAction;
use crate::app::Cx;
use crate::fonts::role;
use crate::tasks::{self, Task};
use crate::theme::{palette, Palette};
use crate::widgets;
use egui::{Align, Layout, Margin, RichText, Ui};
use egui_phosphor::regular as icon;
use prismatic_core::engines::types::{EngineInfo, SaveData, SaveFile};
use prismatic_core::engines::EnginePlugin;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Below this window width the changes pane collapses (design.md).
pub const CHANGES_PANE_MIN_WINDOW: f32 = 1100.0;

enum Saves {
    Loading(Task<Result<Vec<SaveFile>, String>>),
    Ready(Vec<SaveFile>),
    Failed(String),
}

/// What Phase 2 shows about a parsed save: which sections the engine filled.
#[derive(Debug, Clone)]
pub struct SaveSummary {
    pub sections: Vec<(String, Option<usize>)>,
}

impl SaveSummary {
    fn from_data(data: &SaveData) -> Self {
        let mut sections = Vec::new();
        if let Some(party) = &data.party {
            sections.push(("Party".to_string(), Some(party.len())));
        }
        if let Some(inv) = &data.inventory {
            let n = inv.items.len() + inv.weapons.len() + inv.armors.len();
            sections.push(("Inventory".to_string(), Some(n)));
        }
        if let Some(vars) = &data.variables {
            sections.push(("Variables".to_string(), Some(vars.len())));
        }
        if let Some(switches) = &data.switches {
            sections.push(("Switches".to_string(), Some(switches.len())));
        }
        for custom in &data.custom_sections {
            sections.push((custom.label.clone(), None));
        }
        sections.push(("Raw".to_string(), None));
        Self { sections }
    }
}

enum Opened {
    Parsing(Task<Result<SaveSummary, String>>),
    Ready(SaveSummary),
    Failed(String),
}

pub struct EditorScreen {
    pub engine: EngineInfo,
    plugin: Arc<dyn EnginePlugin>,
    pub game_dir: PathBuf,
    saves: Saves,
    selected: Option<usize>,
    opened: Option<Opened>,
}

impl EditorScreen {
    /// Start listing the saves of `game_dir` in the background.
    pub fn new(ctx: &egui::Context, plugin: Arc<dyn EnginePlugin>, game_dir: PathBuf) -> Self {
        let engine = plugin.info();
        let task = {
            let plugin = Arc::clone(&plugin);
            let dir = game_dir.clone();
            tasks::spawn(ctx, "list-saves", move |_| {
                plugin.list_saves(&dir).map_err(|e| e.to_string())
            })
        };
        Self {
            engine,
            plugin,
            game_dir,
            saves: Saves::Loading(task),
            selected: None,
            opened: None,
        }
    }

    /// The selected save's file name, for the breadcrumb and status line.
    pub fn selected_save_name(&self) -> Option<&str> {
        match (&self.saves, self.selected) {
            (Saves::Ready(saves), Some(i)) => saves.get(i).map(|s| s.name.as_str()),
            _ => None,
        }
    }

    /// Unsaved edits. Phase 3 counts the undo stack.
    pub fn unsaved_count(&self) -> usize {
        0
    }

    fn poll(&mut self) {
        if let Saves::Loading(task) = &mut self.saves {
            let polled = task.poll();
            match polled.result {
                Some(Ok(saves)) => self.saves = Saves::Ready(saves),
                Some(Err(e)) => self.saves = Saves::Failed(e),
                None if task.is_finished() => {
                    self.saves = Saves::Failed("listing stopped unexpectedly".into())
                }
                None => {}
            }
        }
        if let Some(Opened::Parsing(task)) = &mut self.opened {
            match task.poll().result {
                Some(Ok(summary)) => self.opened = Some(Opened::Ready(summary)),
                Some(Err(e)) => self.opened = Some(Opened::Failed(e)),
                None if task.is_finished() => {
                    self.opened = Some(Opened::Failed("reading stopped unexpectedly".into()))
                }
                None => {}
            }
        }
    }

    fn select(&mut self, ctx: &egui::Context, index: usize) {
        let Saves::Ready(saves) = &self.saves else {
            return;
        };
        let Some(save) = saves.get(index) else {
            return;
        };
        self.selected = Some(index);
        let plugin = Arc::clone(&self.plugin);
        let path = PathBuf::from(&save.path);
        let dir = self.game_dir.clone();
        self.opened = Some(Opened::Parsing(tasks::spawn(
            ctx,
            "parse-save",
            move |_| {
                plugin
                    .parse_save(&path, &dir)
                    .map(|data| SaveSummary::from_data(&data))
                    .map_err(|e| e.to_string())
            },
        )));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        self.poll();
        let p = palette(ui.ctx());
        let window_w = ui.ctx().content_rect().width();
        let narrow = window_w < 1000.0;

        egui::Panel::left("navigator")
            .resizable(true)
            .default_size(if narrow { 200.0 } else { 240.0 })
            .size_range(200.0..=360.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::same(12)),
            )
            .show(ui, |ui| self.navigator(ui, cx, &p));

        if window_w >= CHANGES_PANE_MIN_WINDOW {
            egui::Panel::right("changes")
                .resizable(true)
                .default_size(300.0)
                .size_range(240.0..=420.0)
                .frame(
                    egui::Frame::new()
                        .fill(p.panel)
                        .inner_margin(Margin::same(16)),
                )
                .show(ui, |ui| changes_pane(ui, &p, self.unsaved_count()));
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.canvas)
                    .inner_margin(Margin::same(24)),
            )
            .show(ui, |ui| self.centre(ui, &p));
    }

    fn navigator(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette) {
        // Game card.
        ui.horizontal(|ui| {
            widgets::engine_logo(ui, &self.engine.id, 24.0);
            ui.label(widgets::section(p, self.engine.name.as_str()));
        });
        ui.add_space(6.0);
        let folder = crate::screens::start::folder_name(&self.game_dir);
        ui.add(egui::Label::new(RichText::new(&folder).color(p.text)).truncate());
        ui.add(egui::Label::new(widgets::mono_meta(p, self.game_dir.to_string_lossy())).truncate())
            .on_hover_text(self.game_dir.to_string_lossy());
        ui.add_space(6.0);
        let change = ui.add(widgets::icon_text_button(
            icon::FOLDER_OPEN,
            "Change folder",
        ));
        if change.clicked() {
            cx.actions.push(AppAction::BrowseForEngine {
                engine_id: self.engine.id.clone(),
                start_dir: Some(self.game_dir.clone()),
                opener: Some(change.id),
            });
        }
        ui.add_space(12.0);
        widgets::divider(ui);
        ui.add_space(10.0);

        // Save list.
        let ctx = ui.ctx().clone();
        let mut choose = None;
        match &self.saves {
            Saves::Loading(_) => {
                ui.label(widgets::label(p, "Saves"));
                ui.add_space(4.0);
                widgets::busy(ui, "Loading saves…");
            }
            Saves::Failed(e) => {
                ui.label(widgets::label(p, "Saves"));
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Couldn't list the saves: {e}")).color(p.danger),
                    )
                    .wrap(),
                );
            }
            Saves::Ready(saves) if saves.is_empty() => {
                ui.label(widgets::label(p, "Saves"));
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(RichText::new("No saves found in this folder.").color(p.text))
                        .wrap(),
                );
                if let Some(hint) = &self.engine.save_dir_hint {
                    ui.add(egui::Label::new(widgets::meta(p, hint.as_str())).wrap());
                }
            }
            Saves::Ready(saves) => {
                ui.horizontal(|ui| {
                    ui.label(widgets::label(p, "Saves"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(saves.len().to_string())
                                .text_style(role::numeric_meta())
                                .color(p.text_secondary),
                        );
                    });
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (i, save) in saves.iter().enumerate() {
                            if save_row(ui, p, save, self.selected == Some(i)).clicked() {
                                choose = Some(i);
                            }
                        }
                    });
            }
        }
        if let Some(i) = choose {
            self.select(&ctx, i);
        }
    }

    fn centre(&self, ui: &mut Ui, p: &Palette) {
        let Some(name) = self.selected_save_name() else {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 40.0).max(0.0));
                ui.label(widgets::section(p, "Select a save"));
                ui.label(
                    RichText::new("Choose a save on the left to see what it contains.")
                        .color(p.text_secondary),
                );
            });
            return;
        };
        ui.label(widgets::title(p, name));
        ui.add_space(12.0);
        match &self.opened {
            Some(Opened::Parsing(_)) | None => widgets::busy(ui, "Reading the save…"),
            Some(Opened::Failed(e)) => {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Couldn't read this save: {e}")).color(p.danger),
                    )
                    .wrap(),
                );
            }
            Some(Opened::Ready(summary)) => {
                ui.label(widgets::label(p, "Sections in this save"));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (name, count) in &summary.sections {
                        egui::Frame::new()
                            .fill(p.raised)
                            .corner_radius(6)
                            .inner_margin(Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(name).color(p.text));
                                    if let Some(n) = count {
                                        ui.label(
                                            RichText::new(n.to_string())
                                                .text_style(role::numeric_meta())
                                                .color(p.text_secondary),
                                        );
                                    }
                                });
                            });
                    }
                });
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Editing these sections comes in the next development build.")
                        .color(p.text_secondary),
                );
            }
        }
    }
}

fn save_row(ui: &mut Ui, p: &Palette, save: &SaveFile, selected: bool) -> egui::Response {
    let size = format_size(save.size);
    let modified = short_time(&save.modified);
    widgets::clickable(
        ui,
        ("save", &save.path),
        &format!("{}, {size}, modified {modified}", save.name),
        selected,
        Margin::symmetric(10, 6),
        6,
        |ui| {
            let numeric = |text: String| {
                RichText::new(text)
                    .text_style(role::numeric_meta())
                    .color(p.text_secondary)
            };
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(numeric(size.clone()));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&save.name).color(p.text)).truncate(),
                        );
                    });
                });
            });
            ui.add(egui::Label::new(numeric(modified.clone())).truncate());
        },
    )
    .response
}

fn changes_pane(ui: &mut Ui, p: &Palette, count: usize) {
    ui.label(widgets::section(p, format!("Unsaved changes ({count})")));
    ui.add_space(8.0);
    ui.add(
        egui::Label::new(
            RichText::new("No unsaved changes. Edits you make appear here before you save.")
                .color(p.text_secondary),
        )
        .wrap(),
    );
}

/// "512 B", "12.4 KB", "3.1 MB".
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.1} MB", b / (KB * KB))
    }
}

/// "2026-12-22 09:00" from an RFC 3339 time such as
/// "2026-12-22T09:00:25.72+01:00"; anything else is shown as it is.
pub fn short_time(rfc3339: &str) -> String {
    let b = rfc3339.as_bytes();
    let looks_right =
        b.len() >= 16 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':';
    if looks_right {
        format!("{} {}", &rfc3339[..10], &rfc3339[11..16])
    } else {
        rfc3339.to_string()
    }
}

/// The game folder's name, for the breadcrumb.
pub fn game_label(dir: &Path) -> String {
    crate::screens::start::folder_name(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_times() {
        assert_eq!(
            short_time("2026-12-22T09:00:25.726609+01:00"),
            "2026-12-22 09:00"
        );
        assert_eq!(short_time("yesterday"), "yesterday");
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024 + 100_000), "3.1 MB");
    }
}
