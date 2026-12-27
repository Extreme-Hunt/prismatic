//! The bottom bar: how many unsaved changes there are, each as a chip
//! ("Gold 1,500 → 99,999") with its own undo, then Discard all and Save.
//! Chips that don't fit are in the list behind "N more". The rest of the
//! bar says what happened last ("Saved 14:20 …"). Typed text that was
//! refused has a chip too, on red, so it isn't mistaken for saved.

use super::cells::{self, Refused};
use crate::actions::{AppAction, EditorAction};
use crate::editor::humanize::{change_value, truncate};
use crate::editor::model::{Document, PendingChange};
use crate::keymap::{Command, Keymap};
use crate::theme::{palette, Palette, RADIUS};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, FontId, Layout, Margin, RichText, Ui};
use egui_phosphor::regular as icon;

pub const HEIGHT: f32 = 56.0;
const CHIP_H: f32 = 32.0;
const CHIP_GAP: f32 = 8.0;
/// Room kept for "12 more" when not every chip fits.
const MORE_W: f32 = 84.0;

/// One unsaved change, in words.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub label: String,
    pub old: String,
    pub new: String,
    /// Why `new` can't be used, when it is typed text that was refused.
    pub problem: Option<String>,
    /// What takes it back.
    pub undo: EditorAction,
}

impl Change {
    pub fn of(doc: &Document, change: &PendingChange) -> Self {
        let text = |tree, value: Option<&serde_json::Value>| {
            let whole = value.and_then(serde_json::Value::as_f64);
            // Item numbers read as names, so ask for words first.
            let words = change_value(tree, &change.pointer, value, doc.names());
            match whole {
                Some(n) if words == cells::number_text(n) || words.parse::<f64>().is_ok() => {
                    cells::grouped(n)
                }
                _ => words,
            }
        };
        Self {
            label: change.label.clone(),
            old: text(doc.original_sections(), change.original.as_ref()),
            new: text(doc.sections(), change.current.as_ref()),
            problem: None,
            undo: EditorAction::UndoOne(change.pointer.clone()),
        }
    }

    /// Typed text that isn't in the save because it can't be used.
    pub fn refused(r: &Refused) -> Self {
        Self {
            label: r.label.clone(),
            old: String::new(),
            new: r.text.clone(),
            problem: Some(r.error.clone()),
            undo: EditorAction::UndoOne(r.pointer.clone()),
        }
    }

    fn full(&self) -> String {
        match &self.problem {
            Some(e) => format!(
                "{}: \u{201c}{}\u{201d} can't be used. {e}",
                self.label, self.new
            ),
            None => format!("{}: {} → {}", self.label, self.old, self.new),
        }
    }
}

/// What the bar shows besides the changes.
pub struct Status<'a> {
    pub saving: bool,
    /// The last thing that happened.
    pub text: Option<&'a str>,
    pub keymap: &'a Keymap,
}

/// The bar's contents. `change` gives the nth of `count` changes.
pub fn bar(
    ui: &mut Ui,
    count: usize,
    change: &dyn Fn(usize) -> Change,
    status: &Status<'_>,
    actions: &mut Vec<AppAction>,
) {
    let p = palette(ui.ctx());
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let title = match count {
            0 => "No unsaved changes".to_string(),
            1 => "1 unsaved change".to_string(),
            n => format!("{} unsaved changes", cells::group(n as i64)),
        };
        ui.label(widgets::section(&p, title));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = if status.saving { "Saving…" } else { "Save" };
            let save = ui
                .add_enabled(
                    count > 0 && !status.saving,
                    PrimaryButton::new(text).min_height(36.0),
                )
                .on_hover_text(status.keymap.tip("Save, keeping a backup", Command::Save))
                .on_disabled_hover_text(if status.saving {
                    "Saving…"
                } else {
                    "Nothing to save yet"
                });
            if save.clicked() {
                actions.push(AppAction::Editor(EditorAction::Save));
            }
            if count > 0 {
                let discard = ui.add_enabled(
                    !status.saving,
                    egui::Button::new(RichText::new("Discard all").color(p.danger))
                        .frame_when_inactive(false),
                );
                if discard.clicked() {
                    actions.push(AppAction::Editor(EditorAction::DiscardAll));
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let room = ui.available_width();
                let mut left = room;
                if let Some(text) = status.text.filter(|_| count > 0) {
                    // Next to the chips, on the right.
                    let max = room * 0.4;
                    let galley = ui.painter().layout_no_wrap(
                        text.to_string(),
                        FontId::proportional(14.0),
                        p.text_secondary,
                    );
                    left -= galley.size().x.min(max) + 16.0;
                }
                if count > 0 {
                    chips(ui, &p, count, change, left, actions);
                }
                if let Some(text) = status.text {
                    ui.add(
                        egui::Label::new(RichText::new(text).color(p.text_secondary)).truncate(),
                    )
                    .on_hover_text(text);
                }
            });
        });
    });
}

fn chips(
    ui: &mut Ui,
    p: &Palette,
    count: usize,
    change: &dyn Fn(usize) -> Change,
    room: f32,
    actions: &mut Vec<AppAction>,
) {
    ui.spacing_mut().item_spacing.x = CHIP_GAP;
    let mut used = 0.0;
    let mut shown = 0;
    while shown < count {
        let c = change(shown);
        let job = chip_text(p, &c);
        let galley = ui.painter().layout_job(job);
        let width = galley.size().x + 10.0 + 4.0 + CHIP_H - 4.0;
        let reserve = if shown + 1 < count {
            MORE_W + CHIP_GAP
        } else {
            0.0
        };
        if used + width + reserve > room {
            break;
        }
        used += width + CHIP_GAP;
        if chip(ui, p, &c, galley, width) {
            actions.push(AppAction::Editor(c.undo));
        }
        shown += 1;
    }
    if shown == count {
        return;
    }
    let text = if shown == 0 {
        "Show them".to_string()
    } else {
        format!("{} more", cells::group((count - shown) as i64))
    };
    let more = ui
        .button(text.as_str())
        .accessible_name(format!("{text}, list every unsaved change"));
    egui::Popup::from_toggle_button_response(&more)
        .align(egui::RectAlign::TOP_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| list(ui, p, count, change, actions));
}

/// Every change, for the ones that don't fit in the bar.
fn list(
    ui: &mut Ui,
    p: &Palette,
    count: usize,
    change: &dyn Fn(usize) -> Change,
    actions: &mut Vec<AppAction>,
) {
    const ROW: f32 = 34.0;
    ui.set_width(460.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt("all_changes")
        .max_height(320.0)
        .show_rows(ui, ROW, count, |ui, range| {
            for i in range {
                let c = change(i);
                let width = ui.available_width();
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, ROW), egui::Sense::hover());
                super::sheet::bottom_line(ui, p, rect);
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        if undo(ui, &c, p.text).clicked() {
                            actions.push(AppAction::Editor(c.undo.clone()));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let mut job = chip_text(p, &c);
                            for s in &mut job.sections {
                                // On the plain list, not on amber.
                                if s.format.color == p.modified_ink {
                                    s.format.color = p.text;
                                }
                            }
                            ui.add(egui::Label::new(job).truncate())
                                .on_hover_text(c.full());
                        });
                    },
                );
            }
        });
}

/// "Gold  1,500 → 99,999", long parts cut.
fn chip_text(p: &Palette, c: &Change) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let format = |font: FontId, color| egui::TextFormat {
        font_id: font,
        color,
        valign: Align::Center,
        ..Default::default()
    };
    let one_line = |s: &str, n| truncate(&s.replace('\n', " "), n);
    let sans = FontId::proportional(14.0);
    let mono = FontId::monospace(13.0);
    let strong = FontId::new(13.0, crate::fonts::mono_semibold());
    if c.problem.is_some() {
        job.append(&one_line(&c.label, 32), 0.0, format(sans.clone(), p.text));
        job.append(&one_line(&c.new, 18), 8.0, format(strong, p.danger));
        job.append("can't be used", 8.0, format(sans, p.text));
        return job;
    }
    job.append(&one_line(&c.label, 32), 0.0, format(sans, p.modified_ink));
    job.append(&one_line(&c.old, 18), 8.0, format(mono.clone(), p.modified));
    job.append("→", 6.0, format(mono, p.modified_ink));
    job.append(&one_line(&c.new, 18), 6.0, format(strong, p.modified_ink));
    job
}

/// One change on amber. Returns true when its undo button was pressed.
fn chip(
    ui: &mut Ui,
    p: &Palette,
    c: &Change,
    galley: std::sync::Arc<egui::Galley>,
    width: f32,
) -> bool {
    let size = egui::vec2(width, CHIP_H);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, c.full()));
    response.on_hover_text(c.full());
    let (fill, ink) = match c.problem {
        Some(_) => (p.danger_tint, p.text),
        None => (p.modified_tint, p.modified_ink),
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    let at = egui::pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, ink);
    let button = egui::Rect::from_min_max(egui::pos2(rect.right() - CHIP_H, rect.top()), rect.max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(button), |ui| {
        undo(ui, c, ink).clicked()
    })
    .inner
}

fn undo(ui: &mut Ui, c: &Change, color: egui::Color32) -> egui::Response {
    let name = format!("Undo change to {}", c.label);
    widgets::icon_button_color(ui, icon::ARROW_COUNTER_CLOCKWISE, &name, CHIP_H, color)
}

/// The bar's frame, for the panel that holds it.
pub fn frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.raised)
        .inner_margin(Margin::symmetric(16, 0))
}
