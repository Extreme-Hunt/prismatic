//! The keyboard shortcuts overlay (F1 or Ctrl+/): every shortcut as it is
//! bound now, read from the live keymap, plus the fixed ones. "Change
//! shortcuts…" opens Settings on the Shortcuts page.

use super::settings::{fixed_shortcuts, Page};
use super::{Dialog, DialogResult};
use crate::actions::AppAction;
use crate::app::Cx;
use crate::keymap::Command;
use crate::theme::palette;
use crate::widgets;
use egui::{Align, Layout, RichText, Sense, Ui};
use egui_phosphor::regular as icon;

#[derive(Default)]
pub struct ShortcutsOverlay;

/// The rows of the overlay by group. A row with two commands is an action
/// with a second shortcut; both are shown side by side.
const GROUPS: [(&str, &[&[Command]]); 3] = [
    (
        "Editing",
        &[
            &[Command::Save],
            &[Command::Undo],
            &[Command::Redo, Command::RedoAlt],
            &[Command::Reload],
        ],
    ),
    (
        "Finding things",
        &[
            &[Command::FocusSearch],
            &[Command::ToggleBatch],
            &[Command::OpenFolder],
        ],
    ),
    (
        "App",
        &[
            &[Command::OpenSettings],
            &[Command::ShowShortcuts, Command::ShowShortcutsAlt],
        ],
    ),
];

impl Dialog for ShortcutsOverlay {
    fn width(&self) -> f32 {
        700.0
    }

    /// Fixed, so the dialog doesn't shift while its columns are measured.
    fn height(&self) -> Option<f32> {
        Some(480.0)
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, first_frame: bool) -> DialogResult {
        let p = palette(ui.ctx());
        let mut result = DialogResult::Open;
        let mut change = None;
        ui.horizontal(|ui| {
            ui.label(widgets::subtitle(&p, "Keyboard shortcuts"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let close = widgets::icon_button(ui, icon::X, "Close keyboard shortcuts");
                if close.clicked() {
                    result = DialogResult::Close;
                }
            });
        });
        ui.add_space(12.0);
        let max_h = (ui.available_height() - 52.0).max(120.0);
        egui::ScrollArea::vertical()
            .max_height(max_h)
            .min_scrolled_height(max_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Clear of the scroll bar.
                ui.set_width(ui.available_width() - 14.0);
                ui.spacing_mut().item_spacing.x = 40.0;
                ui.columns(2, |cols| {
                    for col in cols.iter_mut() {
                        col.spacing_mut().item_spacing.x = 8.0;
                    }
                    let (left, right) = cols.split_at_mut(1);
                    let left = &mut left[0];
                    let right = &mut right[0];
                    for (i, (title, commands)) in GROUPS.iter().enumerate() {
                        // Editing and Finding things left; App and the fixed
                        // shortcuts right, so the columns come out even.
                        let ui = if i < 2 { &mut *left } else { &mut *right };
                        ui.label(widgets::label(&p, *title));
                        ui.add_space(4.0);
                        for &commands in *commands {
                            let keys: Vec<String> = commands
                                .iter()
                                .map(|&c| cx.keymap.text(c))
                                .filter(|k| !k.is_empty())
                                .collect();
                            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                            row(ui, &p, commands[0].label(), &keys);
                        }
                        ui.add_space(14.0);
                    }
                    right.label(widgets::label(&p, "Always"));
                    right.add_space(4.0);
                    for (keys, what) in fixed_shortcuts() {
                        row(right, &p, what, &[keys]);
                    }
                });
            });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let r = ui.button("Change shortcuts…");
            if first_frame {
                r.request_focus();
            }
            if r.clicked() {
                change = Some(r.id);
            }
            ui.label(widgets::meta(&p, "Opens Settings › Shortcuts."));
        });
        if change.is_some() {
            cx.actions.push(AppAction::OpenSettings {
                page: Some(Page::Shortcuts),
                opener: None,
            });
            result = DialogResult::Close;
        }
        result
    }
}

/// One action and its key chips (right-aligned), or "None" when unbound.
/// The leftmost chip carries the spoken name, "Save: Ctrl+S".
fn row(ui: &mut Ui, p: &crate::theme::Palette, what: &str, keys: &[&str]) {
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(RichText::new(what).color(p.text)).truncate());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Right to left, so the first shortcut ends up leftmost.
            let leftmost = if keys.is_empty() {
                ui.add(egui::Label::new(
                    RichText::new("None").color(p.text_secondary),
                ))
            } else {
                let mut last = None;
                for keys in keys.iter().rev() {
                    last = Some(key_chip(ui, p, keys));
                }
                last.expect("keys isn't empty")
            };
            let spoken = if keys.is_empty() {
                "None".to_string()
            } else {
                keys.join(" or ")
            };
            leftmost.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{what}: {spoken}"))
            });
        });
    });
}

fn key_chip(ui: &mut Ui, p: &crate::theme::Palette, keys: &str) -> egui::Response {
    let galley =
        ui.painter()
            .layout_no_wrap(keys.to_string(), egui::FontId::monospace(13.0), p.text);
    let size = galley.size() + egui::vec2(14.0, 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, crate::theme::RADIUS, p.canvas);
    ui.painter().rect_stroke(
        rect,
        crate::theme::RADIUS,
        egui::Stroke::new(1.0, p.divider),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.text);
    response
}
