//! The start screen: "Open a game folder…" (auto-detect) in the header, the
//! recent games, then every engine for choosing by hand. Reorder mode
//! changes the engines' order by drag and drop or with Move up / Move down.

use crate::actions::AppAction;
use crate::app::Cx;
use crate::engine_meta;
use crate::keymap::Command;
use crate::prefs::{apply_engine_order, move_item, RecentGame};
use crate::screens::editor::{sheet, truncate_start};
use crate::theme::{palette, Palette};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Id, Layout, Margin, Rect, Response, RichText, Role, Sense, Ui, WidgetInfo};
use egui_phosphor::regular as icon;
use prismatic_core::engines::types::EngineInfo;
use std::path::{Path, PathBuf};

const CONTENT_MAX_WIDTH: f32 = 1176.0;
/// Space kept at both sides of the content.
const MIN_SIDE: f32 = 32.0;
const HEADER_HEIGHT: f32 = 76.0;
const RECENT_ROW: f32 = 38.0;
const ENGINE_ROW: f32 = 35.0;

/// A message shown above the lists after auto-detect.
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
        widgets::page_header(ui, "Prismatic", HEADER_HEIGHT, |ui| {
            self.open_controls(ui, cx, &p, view)
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.canvas))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let avail = ui.available_width();
                        let width = (avail - 2.0 * MIN_SIDE).min(CONTENT_MAX_WIDTH);
                        let side = ((avail - width) / 2.0).max(0.0);
                        ui.add_space(24.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(side);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                self.notice(ui, &p);
                                recent_section(ui, cx, &p, view.engines);
                                self.engines_section(ui, cx, &p, view.engines);
                                ui.add_space(24.0);
                            });
                        });
                    });
            });
    }

    /// The header's controls, right to left.
    fn open_controls(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, view: &StartView<'_>) {
        let settings = widgets::icon_button_tip(
            ui,
            icon::SLIDERS_HORIZONTAL,
            "Settings",
            &cx.keymap.tip("Settings", Command::OpenSettings),
        );
        if settings.clicked() {
            cx.actions.push(AppAction::OpenSettings {
                page: None,
                opener: Some(settings.id),
            });
        }
        ui.add_space(4.0);
        let text = if view.detecting {
            "Waiting for a folder…"
        } else {
            "Open a game folder…"
        };
        let open = ui
            .add_enabled(!view.detecting, PrimaryButton::new(text).min_height(36.0))
            .on_hover_text(cx.keymap.tip(
                "Pick a folder; Prismatic detects the engine",
                Command::OpenFolder,
            ));
        if open.clicked() {
            self.notice = None;
            cx.actions.push(AppAction::OpenGameFolder);
        }
        ui.add_space(8.0);
        let hint = "Prismatic works out the engine from the files in the folder.";
        ui.add(egui::Label::new(RichText::new(hint).color(p.text_secondary)).truncate());
    }

    /// What came of the last folder, when no engine was found in it.
    fn notice(&self, ui: &mut Ui, p: &Palette) {
        let Some(Notice::NotDetected(dir)) = &self.notice else {
            return;
        };
        egui::Frame::new()
            .fill(p.raised)
            .stroke(egui::Stroke::new(1.0, p.control_outline))
            .corner_radius(crate::theme::RADIUS)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = "No supported engine found in this folder. Choose the engine below to pick its folder yourself.";
                ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                ui.label(widgets::mono_meta(p, dir.to_string_lossy()));
            });
        ui.add_space(20.0);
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
            ui.label(widgets::subtitle(p, "Or choose the engine yourself"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.reorder {
                    if ui.add(PrimaryButton::new("Done")).clicked() {
                        self.reorder = false;
                    }
                    if ui.button("Reset to default").clicked() {
                        cx.actions.push(AppAction::ResetEngineOrder);
                    }
                } else if ui.button("Reorder").clicked() {
                    self.reorder = true;
                }
            });
        });
        if self.reorder {
            ui.label(
                RichText::new("Drag a row, or use its arrow buttons, to change the order. The order is saved as you go.")
                    .color(p.text_secondary),
            );
        }
        ui.add_space(4.0);
        let mut new_order: Option<Vec<String>> = None;
        let reorder = self.reorder;
        sheet::table(ui, f32::INFINITY, |ui| {
            if reorder {
                for (index, info) in ordered.iter().enumerate() {
                    reorder_row(ui, p, info, index, &order, &mut new_order);
                }
                return;
            }
            let titles = [
                "Engine",
                "Save files",
                "You choose the",
                "Keys that debug mode adds to the game",
            ];
            let head = row_rect(ui, sheet::HEAD_H);
            for (rect, title) in engine_columns(head).into_iter().zip(titles) {
                widgets::put(ui, rect, |ui| {
                    sheet::text_cell(ui, widgets::label(p, title), false)
                });
            }
            sheet::bottom_line(ui, p, head);
            for info in ordered {
                engine_row(ui, cx, p, info);
            }
        });
        if let Some(order) = new_order {
            cx.actions.push(AppAction::SetEngineOrder(order));
        }
    }
}

fn row_rect(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover())
        .0
}

/// A row that is one big button under its contents.
fn click_row(ui: &mut Ui, p: &Palette, id: Id, height: f32, name: &str) -> (Rect, Response) {
    let rect = row_rect(ui, height);
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    if response.hovered() {
        ui.painter().rect_filled(rect, 0, p.panel);
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    sheet::bottom_line(ui, p, rect);
    (rect, response)
}

fn engine_columns(rect: Rect) -> [Rect; 4] {
    let w = rect.width();
    let (name, formats) = (w * 0.25, w * 0.25);
    let folder = 124.0;
    widgets::columns(rect, [name, formats, folder, w - name - formats - folder])
}

/// A logo and a name that opens something.
fn logo_name(ui: &mut Ui, p: &Palette, rect: Rect, engine_id: &str, name: &str) {
    widgets::put(ui, rect, |ui| {
        ui.add_space(sheet::PAD);
        // One logo column, so the names line up.
        widgets::engine_logo_in(ui, engine_id, 20.0, 34.0);
        ui.add_space(8.0);
        ui.add(egui::Label::new(widgets::link(p, name)).truncate());
    });
}

fn engine_row(ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, info: &EngineInfo) {
    let noun = engine_meta::folder_noun(info.folder_kind);
    let formats = engine_meta::formats(info);
    let name = format!("{}, {formats}, opens the {noun}", info.name);
    let id = Id::unique(("engine_row", &info.id));
    let (rect, response) = click_row(ui, p, id, ENGINE_ROW, &name);
    let [a, b, c, d] = engine_columns(rect);
    logo_name(ui, p, a, &info.id, &info.name);
    widgets::put(ui, b, |ui| {
        sheet::text_cell(ui, widgets::mono_meta(p, formats), false)
    });
    let mut noun = noun.to_string();
    noun[..1].make_ascii_uppercase();
    widgets::put(ui, c, |ui| {
        sheet::text_cell(ui, RichText::new(noun).color(p.text), false)
    });
    let keys = engine_meta::debug_info(&info.id).map(|debug| {
        let keys: Vec<String> = debug
            .keys
            .iter()
            .map(|(key, what)| format!("{key} {what}"))
            .collect();
        keys.join(", ")
    });
    let keys = match keys {
        Some(keys) => RichText::new(keys).color(p.text_secondary),
        None => RichText::new("No debug mode").color(p.faint),
    };
    widgets::put(ui, d, |ui| sheet::text_cell(ui, keys, false));
    if response.clicked() {
        cx.actions.push(AppAction::BrowseForEngine {
            engine_id: info.id.clone(),
            start_dir: None,
            opener: Some(response.id),
        });
    }
}

/// An engine in reorder mode: drag handle, logo, name and move buttons.
fn reorder_row(
    ui: &mut Ui,
    p: &Palette,
    info: &EngineInfo,
    index: usize,
    order: &[String],
    new_order: &mut Option<Vec<String>>,
) {
    let drag_id = Id::unique(("engine_drag", &info.id));
    let mut moved = |from: usize, to: usize| {
        let mut next = order.to_vec();
        if move_item(&mut next, from, to) {
            *new_order = Some(next);
        }
    };
    let response = ui
        .dnd_drag_source(drag_id, info.id.clone(), |ui| {
            let rect = row_rect(ui, ENGINE_ROW);
            sheet::bottom_line(ui, p, rect);
            widgets::put(ui, rect, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(sheet::PAD);
                widgets::icon(ui, icon::DOTS_SIX_VERTICAL, p.text_secondary, 18.0)
                    .on_hover_text("Drag to move");
                widgets::engine_logo_in(ui, &info.id, 20.0, 34.0);
                ui.label(widgets::section(p, info.name.as_str()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(sheet::PAD);
                    let last = index + 1 == order.len();
                    for (glyph, way, on) in [
                        (icon::ARROW_DOWN, "down", !last),
                        (icon::ARROW_UP, "up", index > 0),
                    ] {
                        let name = format!("Move {} {way}", info.name);
                        let r = ui
                            .add_enabled_ui(on, |ui| widgets::icon_button(ui, glyph, &name))
                            .inner;
                        if r.clicked() {
                            moved(index, if way == "up" { index - 1 } else { index + 1 });
                        }
                    }
                });
            });
        })
        .response;
    if let Some(dragged) = response.dnd_hover_payload::<String>() {
        if *dragged != info.id {
            ui.painter().rect_stroke(
                response.rect,
                0,
                egui::Stroke::new(2.0, p.focus),
                egui::StrokeKind::Inside,
            );
        }
    }
    if let Some(dragged) = response.dnd_release_payload::<String>() {
        if let Some(from) = order.iter().position(|id| *id == *dragged) {
            moved(from, index);
        }
    }
}

fn recent_columns(rect: Rect) -> [Rect; 5] {
    let w = rect.width();
    let (name, engine, opened, remove) = (w * 0.25, w * 0.17, 120.0, 44.0);
    let folder = w - name - engine - opened - remove;
    widgets::columns(rect, [name, engine, folder, opened, remove])
}

fn recent_section(ui: &mut Ui, cx: &mut Cx<'_>, p: &Palette, engines: &[EngineInfo]) {
    let recent: Vec<RecentGame> = cx.prefs.recent_games.clone();
    if recent.is_empty() {
        return;
    }
    ui.label(widgets::subtitle(p, "Recent games"));
    ui.add_space(4.0);
    let now = now_secs();
    sheet::table(ui, f32::INFINITY, |ui| {
        let head = row_rect(ui, sheet::HEAD_H);
        let titles = ["Game", "Engine", "Folder", "Opened"];
        for (rect, title) in recent_columns(head).into_iter().zip(titles) {
            widgets::put(ui, rect, |ui| {
                sheet::text_cell(ui, widgets::label(p, title), false)
            });
        }
        sheet::bottom_line(ui, p, head);
        for game in &recent {
            recent_row(ui, cx, p, engines, game, now);
        }
    });
    ui.add_space(32.0);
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
    let id = Id::unique(("recent", &game.engine_id, &game.game_dir));
    let label = format!("{name}, {engine_name}, opened {when}");
    let (rect, response) = click_row(ui, p, id, RECENT_ROW, &label);
    let [a, b, c, d, e] = recent_columns(rect);
    logo_name(ui, p, a, &game.engine_id, &name);
    widgets::put(ui, b, |ui| {
        sheet::text_cell(ui, RichText::new(engine_name).color(p.text), false)
    });
    widgets::put(ui, c, |ui| {
        ui.add_space(sheet::PAD);
        let font = egui::FontId::monospace(13.0);
        let room = ui.available_width() - sheet::PAD;
        let shown = truncate_start(ui, &game.game_dir, &font, room);
        ui.label(widgets::mono_meta(p, shown));
    });
    widgets::put(ui, d, |ui| {
        sheet::text_cell(ui, RichText::new(&when).color(p.text_secondary), false)
    });
    let remove = widgets::put(ui, e, |ui| {
        ui.add_space(6.0);
        let label = format!("Remove {name} from recent games");
        widgets::icon_button_color(ui, icon::X, &label, 30.0, p.text_secondary)
    });
    let game_dir = PathBuf::from(&game.game_dir);
    let engine_id = game.engine_id.clone();
    if remove.clicked() {
        cx.actions.push(AppAction::RemoveRecent {
            engine_id,
            game_dir,
        });
    } else if response.clicked() {
        cx.actions.push(AppAction::OpenRecent {
            engine_id,
            game_dir,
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
