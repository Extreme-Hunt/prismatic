//! The ruled sheet every section is drawn on: a strong rule above the
//! column headings, a hairline under each row, no gaps between cells, and
//! editable cells that fill their whole box. A changed cell turns amber
//! and shows what it was ("was 14") next to the new value.

use super::cells::{self, CellOutput};
pub use super::cells::{Edit, Input};
use crate::editor::model::Document;
use crate::fonts::role;
use crate::theme::{palette, Palette};
use crate::widgets;
use egui::{Align, Align2, Id, Layout, Rect, RichText, Stroke, Ui};

/// Height of a row and of the column headings.
pub const ROW_H: f32 = 32.0;
pub const HEAD_H: f32 = 30.0;
pub use super::cells::PAD;

/// The heading of a section. Controls follow on the same line.
pub fn heading<R>(ui: &mut Ui, title: &str, controls: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    let r = ui
        .horizontal_wrapped(|ui| {
            ui.set_min_height(34.0);
            ui.label(widgets::title(&p, title));
            ui.add_space(10.0);
            controls(ui)
        })
        .inner;
    ui.add_space(8.0);
    r
}

/// The strong rule that starts a table, `width` points wide.
pub fn top_rule(ui: &mut Ui, width: f32) {
    let p = palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0, p.text_secondary);
}

/// Lay out a table at most `max_width` wide: the top rule, then rules only,
/// no gaps.
pub fn table(ui: &mut Ui, max_width: f32, add: impl FnOnce(&mut Ui)) {
    let avail = ui.available_size();
    let width = avail.x.min(max_width);
    ui.allocate_ui_with_layout(
        egui::vec2(width, avail.y),
        Layout::top_down(Align::Min),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            top_rule(ui, width);
            add(ui);
        },
    );
}

/// The hairline under the cell or row at `rect`.
pub fn bottom_line(ui: &Ui, p: &Palette, rect: Rect) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.divider),
    );
}

/// The hairline between two columns, at the left edge of `rect`.
pub fn left_line(ui: &Ui, p: &Palette, rect: Rect) {
    ui.painter().vline(
        rect.left() + 0.5,
        rect.y_range(),
        Stroke::new(1.0, p.divider),
    );
}

/// A column heading filling its cell.
pub fn head(ui: &mut Ui, p: &Palette, text: &str, right: bool) {
    bottom_line(ui, p, ui.max_rect());
    text_cell(ui, widgets::label(p, text), right);
}

/// Text in a cell, padded, cut with an ellipsis when it doesn't fit.
pub fn text_cell(ui: &mut Ui, text: RichText, right: bool) -> egui::Response {
    let layout = if right {
        Layout::right_to_left(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    ui.with_layout(layout, |ui| {
        ui.add_space(PAD);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

/// The ID column: right-aligned, secondary.
pub fn id_cell(ui: &mut Ui, p: &Palette, id: u32) {
    bottom_line(ui, p, ui.max_rect());
    text_cell(
        ui,
        RichText::new(id.to_string())
            .text_style(role::numeric_meta())
            .color(p.text_secondary),
        true,
    );
}

/// The name column; a missing name reads "No name".
pub fn name_cell(ui: &mut Ui, p: &Palette, name: Option<&str>) -> egui::Response {
    bottom_line(ui, p, ui.max_rect());
    let text = match name.filter(|n| !n.is_empty()) {
        Some(n) => RichText::new(n).color(p.text),
        None => RichText::new("No name").color(p.faint),
    };
    text_cell(ui, text, false)
}

/// A selection checkbox centred in its cell. Returns true when toggled.
pub fn check_cell(ui: &mut Ui, p: &Palette, on: bool, name: &str) -> bool {
    bottom_line(ui, p, ui.max_rect());
    let side = ui.spacing().icon_width;
    ui.add_space(((ui.available_width() - side) / 2.0).max(0.0));
    let mut value = on;
    widgets::checkbox(ui, &mut value, "")
        .accessible_name(name.to_string())
        .changed()
}

/// A value that can't be edited, filling `rect`. It takes keyboard focus,
/// so the list can still be walked through (and scrolled) with Tab.
pub fn read_only_cell(ui: &mut Ui, rect: Rect, edit: &Edit<'_>) {
    let p = palette(ui.ctx());
    let response = ui.interact(rect, edit.id, egui::Sense::focusable_noninteractive());
    response.widget_info(|| {
        let name = format!("{}: {}", edit.name, edit.display);
        egui::WidgetInfo::labeled(egui::Role::Label, true, name)
    });
    let font = if edit.style.numeric || edit.style.mono {
        role::numeric()
    } else {
        egui::TextStyle::Body
    };
    widgets::put(ui, rect, |ui| {
        let text = RichText::new(edit.display).text_style(font).color(p.text);
        text_cell(ui, text, edit.style.numeric);
    });
    if response.gained_focus() {
        ui.scroll_to_rect(rect, None);
    }
}

/// An editable cell filling `rect`. A changed one shows what it was.
pub fn edit_cell(ui: &mut Ui, rect: Rect, doc: &Document, edit: &Edit<'_>) -> CellOutput {
    let p = palette(ui.ctx());
    let old = cells::old_text(doc, edit.pointer);
    let error = cells::has_error(ui, edit.id);
    let hovered = ui.is_enabled()
        && ui
            .ctx()
            .read_response(edit.id)
            .is_some_and(|r| r.hovered() || r.has_focus());
    let fill = if error {
        Some(p.danger_tint)
    } else if old.is_some() {
        Some(p.modified_tint)
    } else {
        hovered.then_some(p.panel)
    };
    // Leave the hairlines visible.
    let inside = Rect::from_min_max(
        rect.min + egui::vec2(1.0, 0.0),
        rect.max - egui::vec2(0.0, 1.0),
    );
    if let Some(fill) = fill {
        ui.painter().rect_filled(inside, 0, fill);
    }
    let mut field = inside;
    let mut style = edit.style;
    // A cell with room for it says under the text why it was refused.
    let explain = error && inside.height() > ROW_H + 8.0;
    if explain {
        field.max.y = field.min.y + ROW_H;
    }
    if let Some(old) = old.filter(|_| !error) {
        style.color = Some(p.modified_ink);
        style.strong = true;
        let used = was(ui, &p, inside, &old);
        field.min.x += used;
    } else if edit.display == "0" {
        style.color = Some(p.faint);
    }
    style.width = field.width();
    let out = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(field)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| cells::cell(ui, doc, edit, style),
        )
        .inner;
    if let Some(e) = &out.error {
        if explain {
            let mut note = inside.shrink2(egui::vec2(PAD, 0.0));
            note.min.y = field.max.y - 2.0;
            ui.scope_builder(egui::UiBuilder::new().max_rect(note), |ui| {
                ui.add(egui::Label::new(widgets::meta(&p, e).color(p.danger)).wrap());
            });
        } else if ui.is_rect_visible(rect) {
            floating_error(ui, &p, edit.id, rect, e);
        }
    }
    if out.response.gained_focus() {
        ui.scroll_to_rect(rect, None);
    }
    if out.response.has_focus() {
        widgets::draws_own_ring(ui.ctx(), edit.id);
        ui.painter().rect_stroke(
            inside,
            0,
            Stroke::new(2.0, p.focus),
            egui::StrokeKind::Inside,
        );
    }
    out
}

/// Why a narrow cell's text was refused, just under the cell.
fn floating_error(ui: &Ui, p: &Palette, id: Id, rect: Rect, text: &str) {
    egui::Area::new(id.with("error"))
        .order(egui::Order::Middle)
        .pivot(Align2::RIGHT_TOP)
        .fixed_pos(rect.right_bottom())
        .constrain(true)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(p.danger_tint)
                .stroke(Stroke::new(1.0, p.danger))
                .inner_margin(egui::Margin::symmetric(PAD as i8, 6))
                .show(ui, |ui| {
                    ui.set_max_width(260.0);
                    ui.add(egui::Label::new(widgets::meta(p, text).color(p.danger)).wrap());
                });
        });
}

/// "was 14" at the left of a changed cell. Returns the width it takes; a
/// long old value is cut so the new one keeps at least half the cell.
pub fn was(ui: &Ui, p: &Palette, rect: Rect, old: &str) -> f32 {
    let max = rect.width() * 0.55 - PAD;
    let mut job = egui::text::LayoutJob::simple_singleline(
        format!("was {old}"),
        egui::FontId::monospace(13.0),
        p.modified,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max.max(0.0));
    let galley = ui.painter().layout_job(job);
    let pos = Align2::LEFT_CENTER
        .align_size_within_rect(galley.size(), rect.shrink2(egui::vec2(PAD, 0.0)));
    let width = galley.size().x;
    ui.painter().galley(pos.min, galley, p.modified);
    PAD + width
}
