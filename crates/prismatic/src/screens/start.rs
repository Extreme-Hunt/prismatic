//! The start screen: "Open a game folder…" (auto-detect) and Recent games
//! lead; the engine grid sits underneath for choosing by hand. Reorder mode
//! changes the grid's order by drag and drop or with Move up / Move down.

use crate::actions::AppAction;
use crate::app::Cx;
use crate::engine_meta;
use crate::fonts::role;
use crate::prefs::{apply_engine_order, move_item, RecentGame};
use crate::theme::{palette, Palette};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Layout, Margin, RichText, Ui};
use egui_phosphor::regular as icon;
use prismatic_core::engines::types::EngineInfo;
use std::path::{Path, PathBuf};

const CONTENT_MAX_WIDTH: f32 = 1080.0;
const CARD_MIN_WIDTH: f32 = 260.0;
/// Reorder cards carry move buttons, so they need more room for the name.
const REORDER_CARD_MIN_WIDTH: f32 = 320.0;
const GAP: f32 = 12.0;

/// A message shown under the Open button after auto-detect.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// No engine recognised the chosen folder.
    NotDetected(PathBuf),
}

#[derive(Debug, Default)]
pub struct StartScreen {
    pub reorder: bool,
    pub notice: Option<Notice>,
}

/// What the start screen needs from the app besides [`Cx`].
pub struct StartView<'a> {
    pub engines: &'a [EngineInfo],
    /// The native folder dialog or detection is running.
    pub detecting: bool,
}

impl StartScreen {
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, view: &StartView<'_>) {
        let p = palette(ui.ctx());
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail = ui.available_width();
                let width = (avail - 64.0).min(CONTENT_MAX_WIDTH);
                let side = ((avail - width) / 2.0).max(0.0);
                ui.add_space(28.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        self.open_section(ui, cx, &p, view);
                        ui.add_space(28.0);
                        recent_section(ui, cx, &p, view.engines);
                        self.engines_section(ui, cx, &p, view.engines);
                        ui.add_space(20.0);
                    });
                });
            });
    }

    fn open_section(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, view: &StartView<'_>) {
        ui.horizontal(|ui| {
            let text = if view.detecting {
                "Waiting for a folder…"
            } else {
                "Open a game folder…"
            };
            let open = ui
                .add_enabled(
                    !view.detecting,
                    PrimaryButton::new(text).icon(icon::FOLDER_OPEN),
                )
                .on_hover_text(cx.keymap.tip(
                    "Pick a folder; Prismatic detects the engine",
                    crate::keymap::Command::OpenFolder,
                ));
            if open.clicked() {
                self.notice = None;
                cx.actions.push(AppAction::OpenGameFolder);
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new("Prismatic works out the engine from the files in the folder.")
                    .color(p.text_secondary),
            );
        });
        if let Some(Notice::NotDetected(dir)) = &self.notice {
            ui.add_space(10.0);
            ui.horizontal_top(|ui| {
                widgets::icon(ui, icon::INFO, p.text_secondary, 16.0);
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new("No supported engine found in this folder. Choose the engine below to pick its folder yourself.")
                                .color(p.text),
                        )
                        .wrap(),
                    );
                    ui.label(widgets::mono_meta(p, dir.to_string_lossy()));
                });
            });
        }
    }

    fn engines_section(
        &mut self,
        ui: &mut Ui,
        cx: &mut Cx<'_>,
        p: &Palette,
        engines: &[EngineInfo],
    ) {
        let ids: Vec<String> = engines.iter().map(|e| e.id.clone()).collect();
        let order = apply_engine_order(&ids, &cx.prefs.engine_order);
        let ordered: Vec<&EngineInfo> = order
            .iter()
            .filter_map(|id| engines.iter().find(|e| &e.id == id))
            .collect();

        ui.horizontal(|ui| {
            ui.label(widgets::section(p, "Or choose the engine yourself"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.reorder {
                    if ui.add(PrimaryButton::new("Done")).clicked() {
                        self.reorder = false;
                    }
                    if ui.button("Reset to default").clicked() {
                        cx.actions.push(AppAction::ResetEngineOrder);
                    }
                } else if ui
                    .add(widgets::icon_text_button(icon::ARROWS_DOWN_UP, "Reorder"))
                    .accessible_name("Reorder")
                    .clicked()
                {
                    self.reorder = true;
                }
            });
        });
        if self.reorder {
            ui.label(
                RichText::new("Drag a card, or use its arrow buttons, to change the order. The order is saved as you go.")
                    .color(p.text_secondary),
            );
        }
        ui.add_space(8.0);

        let avail = ui.available_width();
        let min_w = if self.reorder {
            REORDER_CARD_MIN_WIDTH
        } else {
            CARD_MIN_WIDTH
        };
        let cols = (((avail + GAP) / (min_w + GAP)).floor() as usize).clamp(1, 4);
        let card_w = (avail - GAP * (cols as f32 - 1.0)) / cols as f32;
        let mut new_order: Option<Vec<String>> = None;
        for (row_index, row) in ordered.chunks(cols).enumerate() {
            let height_id = ui
                .scope_id()
                .with(("card_row_height", row_index, self.reorder));
            let min_h: f32 = ui.ctx().data(|d| d.get_temp(height_id)).unwrap_or(0.0);
            let mut row_h: f32 = 0.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (col, info) in row.iter().enumerate() {
                    let index = row_index * cols + col;
                    let h = if self.reorder {
                        reorder_card(ui, p, info, index, &order, card_w, min_h, &mut new_order)
                    } else {
                        engine_card(ui, cx, p, info, card_w, min_h)
                    };
                    row_h = row_h.max(h);
                }
            });
            if (row_h - min_h).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(height_id, row_h));
                ui.ctx().request_repaint();
            }
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        if let Some(order) = new_order {
            cx.actions.push(AppAction::SetEngineOrder(order));
        }
    }
}

fn card_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.panel)
        .stroke(egui::Stroke::new(1.0, p.divider))
        .corner_radius(8)
}

/// A clickable engine card; returns its height.
fn engine_card(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    p: &Palette,
    info: &EngineInfo,
    width: f32,
    min_height: f32,
) -> f32 {
    let inner = ui.allocate_ui(egui::vec2(width, min_height.max(10.0)), |ui| {
        ui.set_width(width);
        card_frame(p).show(ui, |ui| {
            let noun = engine_meta::folder_noun(info.folder_kind);
            let name = format!(
                "{}, {}, opens the {noun}",
                info.name,
                engine_meta::formats(info)
            );
            widgets::clickable(
                ui,
                ("engine_card", &info.id),
                &name,
                false,
                Margin::same(14),
                8,
                |ui| {
                    ui.set_min_height((min_height - 30.0).max(0.0));
                    card_body(ui, p, info);
                },
            )
            .response
        })
    });
    let response = inner.inner.inner;
    if response.clicked() {
        cx.actions.push(AppAction::BrowseForEngine {
            engine_id: info.id.clone(),
            start_dir: None,
            opener: Some(response.id),
        });
    }
    inner.response.rect.height()
}

fn card_body(ui: &mut Ui, p: &Palette, info: &EngineInfo) {
    ui.horizontal_top(|ui| {
        // One logo column for every card, so the names line up; banner
        // logos use its full width.
        widgets::engine_logo_in(ui, &info.id, 40.0, 64.0);
        ui.add_space(2.0);
        ui.vertical(|ui| {
            ui.label(widgets::section(p, info.name.as_str()));
            ui.add(egui::Label::new(widgets::mono_meta(p, engine_meta::formats(info))).wrap());
            let noun = engine_meta::folder_noun(info.folder_kind);
            ui.label(widgets::meta(p, format!("Needs the {noun}")));
        });
    });
    if let Some(debug) = engine_meta::debug_info(&info.id) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(widgets::label(p, "Debug mode"));
            for (i, (key, what)) in debug.keys.iter().enumerate() {
                let sep = if i + 1 < debug.keys.len() { "," } else { "" };
                ui.label(
                    RichText::new(*key)
                        .text_style(role::meta())
                        .color(p.text)
                        .font(egui::FontId::monospace(12.0)),
                );
                ui.label(widgets::meta(p, format!("{what}{sep}")));
            }
        });
    }
}

/// A card in reorder mode: drag handle, logo, name and move buttons.
#[allow(clippy::too_many_arguments)]
fn reorder_card(
    ui: &mut Ui,
    p: &Palette,
    info: &EngineInfo,
    index: usize,
    order: &[String],
    width: f32,
    min_height: f32,
    new_order: &mut Option<Vec<String>>,
) -> f32 {
    let drag_id = egui::Id::unique(("engine_drag", &info.id));
    let mut moved = |from: usize, to: usize| {
        let mut next = order.to_vec();
        if move_item(&mut next, from, to) {
            *new_order = Some(next);
        }
    };
    let inner = ui.allocate_ui(egui::vec2(width, min_height.max(10.0)), |ui| {
        ui.set_width(width);
        ui.dnd_drag_source(drag_id, info.id.clone(), |ui| {
            card_frame(p)
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        widgets::icon(ui, icon::DOTS_SIX_VERTICAL, p.text_secondary, 18.0)
                            .on_hover_text("Drag to move");
                        widgets::engine_logo_in(ui, &info.id, 24.0, 40.0);
                        let buttons = 2.0 * 28.0 + 2.0 * ui.spacing().item_spacing.x;
                        let name_width = (ui.available_width() - buttons).max(20.0);
                        let name = ui
                            .allocate_ui_with_layout(
                                egui::vec2(name_width, 28.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(widgets::section(p, info.name.as_str()))
                                            .wrap(),
                                    );
                                },
                            )
                            .response;
                        // Keep the move buttons in the same place on every card.
                        ui.add_space((name_width - name.rect.width()).max(0.0));
                        let up = ui
                            .add_enabled_ui(index > 0, |ui| {
                                widgets::icon_button(
                                    ui,
                                    icon::ARROW_UP,
                                    &format!("Move {} up", info.name),
                                )
                            })
                            .inner;
                        let down = ui
                            .add_enabled_ui(index + 1 < order.len(), |ui| {
                                widgets::icon_button(
                                    ui,
                                    icon::ARROW_DOWN,
                                    &format!("Move {} down", info.name),
                                )
                            })
                            .inner;
                        if up.clicked() {
                            moved(index, index - 1);
                        }
                        if down.clicked() {
                            moved(index, index + 1);
                        }
                    });
                });
        })
    });
    let response = inner.inner.response;
    if let Some(dragged) = response.dnd_hover_payload::<String>() {
        if *dragged != info.id {
            ui.painter().rect_stroke(
                response.rect.expand(1.0),
                9,
                egui::Stroke::new(2.0, p.focus),
                egui::StrokeKind::Outside,
            );
        }
    }
    if let Some(dragged) = response.dnd_release_payload::<String>() {
        if let Some(from) = order.iter().position(|id| *id == *dragged) {
            moved(from, index);
        }
    }
    inner.response.rect.height()
}

fn recent_section(ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, engines: &[EngineInfo]) {
    let recent: Vec<RecentGame> = cx.prefs.recent_games.clone();
    if recent.is_empty() {
        return;
    }
    ui.label(widgets::section(p, "Recent games"));
    ui.add_space(6.0);
    let now = now_secs();
    card_frame(p).inner_margin(4).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, game) in recent.iter().enumerate() {
            if i > 0 {
                ui.add_space(2.0);
            }
            recent_row(ui, cx, p, engines, game, now);
        }
    });
    ui.add_space(28.0);
}

fn recent_row(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    p: &Palette,
    engines: &[EngineInfo],
    game: &RecentGame,
    now: u64,
) {
    let engine_name = engines
        .iter()
        .find(|e| e.id == game.engine_id)
        .map(|e| e.name.as_str())
        .unwrap_or(game.engine_id.as_str());
    let name = folder_name(Path::new(&game.game_dir));
    let when = relative_time(now, game.last_opened);
    let mut remove = false;
    let row = widgets::clickable(
        ui,
        ("recent", &game.engine_id, &game.game_dir),
        &format!("{name}, {engine_name}, opened {when}"),
        false,
        Margin::symmetric(10, 8),
        6,
        |ui| {
            ui.horizontal(|ui| {
                widgets::engine_logo(ui, &game.engine_id, 24.0);
                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = format!("Remove {name} from recent games");
                    if widgets::icon_button(ui, icon::X, &label).clicked() {
                        remove = true;
                    }
                    ui.add_space(4.0);
                    ui.label(widgets::meta(p, when.as_str()));
                    ui.add_space(12.0);
                    ui.label(widgets::meta(p, engine_name));
                    ui.add_space(12.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(&name).color(p.text));
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(widgets::mono_meta(p, game.game_dir.as_str()))
                                .truncate(),
                        );
                    });
                });
            });
        },
    );
    if remove {
        cx.actions.push(AppAction::RemoveRecent {
            engine_id: game.engine_id.clone(),
            game_dir: PathBuf::from(&game.game_dir),
        });
    } else if row.response.clicked() {
        cx.actions.push(AppAction::OpenRecent {
            engine_id: game.engine_id.clone(),
            game_dir: PathBuf::from(&game.game_dir),
        });
    }
}

/// The last part of a path, or the whole path if it has none.
pub fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "Just now", "5 minutes ago", "Yesterday", "3 days ago", …
pub fn relative_time(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    let plural = |n: u64, unit: &str| {
        if n == 1 {
            format!("1 {unit} ago")
        } else {
            format!("{n} {unit}s ago")
        }
    };
    match secs {
        0..=59 => "Just now".to_string(),
        60..=3599 => plural(secs / 60, "minute"),
        3600..=86_399 => plural(secs / 3600, "hour"),
        86_400..=172_799 => "Yesterday".to_string(),
        172_800..=2_591_999 => plural(secs / 86_400, "day"),
        2_592_000..=31_535_999 => plural(secs / 2_592_000, "month"),
        _ => plural(secs / 31_536_000, "year"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        assert_eq!(relative_time(100, 100), "Just now");
        assert_eq!(relative_time(100, 200), "Just now");
        assert_eq!(relative_time(3600, 3540), "1 minute ago");
        assert_eq!(relative_time(7200, 0), "2 hours ago");
        assert_eq!(relative_time(100_000, 0), "Yesterday");
        assert_eq!(relative_time(5 * 86_400, 0), "5 days ago");
        assert_eq!(relative_time(400 * 86_400, 0), "1 year ago");
    }

    #[test]
    fn folder_names() {
        assert_eq!(folder_name(Path::new("/games/Some Game")), "Some Game");
        assert_eq!(folder_name(Path::new("/")), "/");
    }
}
