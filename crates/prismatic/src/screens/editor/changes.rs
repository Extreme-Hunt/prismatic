//! The changes pane: every value that differs from the loaded save, as
//! `label: old → new`, each with its own undo, then Save and Discard all.
//! Below 1100 px it opens as an overlay from the top bar.

use super::cells;
use crate::actions::{AppAction, EditorAction};
use crate::editor::humanize::change_value;
use crate::editor::model::Document;
use crate::keymap::{Command, Keymap};
use crate::theme::{palette, Palette};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Layout, RichText, Ui};
use egui_phosphor::regular as icon;

const EMPTY: &str = "No unsaved changes. Edits you make appear here before you save.";

/// The pane's contents.
pub fn pane(
    ui: &mut Ui,
    doc: Option<&Document>,
    saving: bool,
    keymap: &Keymap,
    actions: &mut Vec<AppAction>,
) {
    let p = palette(ui.ctx());
    let pending = doc.map(Document::pending).unwrap_or_default();
    ui.label(widgets::section(
        &p,
        format!("Unsaved changes ({})", pending.len()),
    ));
    ui.add_space(10.0);

    let footer = 44.0;
    egui::ScrollArea::vertical()
        .id_salt("changes_list")
        .max_height((ui.available_height() - footer).max(60.0))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if pending.is_empty() {
                ui.add(egui::Label::new(RichText::new(EMPTY).color(p.text_secondary)).wrap());
                return;
            }
            let Some(doc) = doc else {
                return;
            };
            ui.spacing_mut().item_spacing.y = 2.0;
            for change in &pending {
                let old = change_value(
                    doc.original_tree(),
                    &change.pointer,
                    change.original.as_ref(),
                    doc.names(),
                );
                let new = change_value(
                    doc.tree(),
                    &change.pointer,
                    change.current.as_ref(),
                    doc.names(),
                );
                if row(ui, &p, &change.label, &old, &new) {
                    actions.push(AppAction::Editor(EditorAction::UndoOne(
                        change.pointer.clone(),
                    )));
                }
            }
        });

    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        ui.horizontal(|ui| {
            let n = pending.len();
            let text = if saving { "Saving…" } else { "Save" };
            let keys = keymap.text(Command::Save);
            let save = ui
                .add_enabled(
                    n > 0 && !saving,
                    PrimaryButton::new(text).icon(icon::FLOPPY_DISK),
                )
                .on_hover_text(format!("Save, keeping a backup ({keys})"));
            if save.clicked() {
                actions.push(AppAction::Editor(EditorAction::Save));
            }
            let discard = ui.add_enabled(
                n > 0 && !saving,
                egui::Button::new(RichText::new("Discard all").color(if n > 0 {
                    p.danger
                } else {
                    p.text_secondary
                })),
            );
            if discard.clicked() {
                actions.push(AppAction::Editor(EditorAction::DiscardAll));
            }
            if saving {
                ui.add(egui::Spinner::new().size(14.0).color(p.text_secondary));
            }
        });
    });
}

/// One change. Returns true when its undo button was pressed.
fn row(ui: &mut Ui, p: &Palette, label: &str, old: &str, new: &str) -> bool {
    let mut undo = false;
    let frame = egui::Frame::new().inner_margin(egui::Margin {
        left: 10,
        right: 2,
        top: 6,
        bottom: 6,
    });
    let r = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let b = widgets::icon_button(
                    ui,
                    icon::ARROW_COUNTER_CLOCKWISE,
                    &format!("Undo change to {label}"),
                );
                undo = b.clicked();
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(RichText::new(label).color(p.text)).wrap());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let mono = |t: &str| {
                            RichText::new(t)
                                .text_style(egui::TextStyle::Monospace)
                                .color(p.text_secondary)
                        };
                        ui.label(mono(old));
                        ui.label(RichText::new("→").color(p.text_secondary));
                        ui.label(mono(new).color(p.text));
                    });
                });
            });
        });
    });
    cells::modified_bar(ui, r.response.rect);
    undo
}

/// The pane as an overlay under the top bar (narrow windows). Returns
/// true when it should close (Esc or a click outside it).
pub fn overlay(
    ctx: &egui::Context,
    doc: Option<&Document>,
    saving: bool,
    keymap: &Keymap,
    actions: &mut Vec<AppAction>,
) -> bool {
    let p = palette(ctx);
    let screen = ctx.content_rect();
    let width = 340.0_f32.min(screen.width() - 32.0);
    let top = crate::app::TOP_BAR_HEIGHT + 6.0;
    let height = (screen.height() - top - crate::app::STATUS_HEIGHT - 12.0).min(520.0);
    let area = egui::Area::new(egui::Id::unique("changes_overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(screen.right() - width - 12.0, top))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.raised)
                .stroke(egui::Stroke::new(1.0, p.divider))
                .corner_radius(10)
                .inner_margin(16)
                .shadow(ctx.global_style().visuals.popup_shadow)
                .show(ui, |ui| {
                    ui.set_width(width - 32.0);
                    ui.set_height(height - 32.0);
                    pane(ui, doc, saving, keymap, actions);
                });
        });
    let rect = area.response.rect;
    let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let clicked_outside = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|pos| !rect.contains(pos) && pos.y > crate::app::TOP_BAR_HEIGHT)
    });
    escape || clicked_outside
}
