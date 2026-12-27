//! The bar next to a section's heading while entries are selected: how many
//! (and how many of those the search hides), an action with its value, an
//! Apply button that names what it will change, and Clear selection.

use crate::theme::palette;
use crate::widgets::PrimaryButton;
use egui::{Align, Id, Key, Layout, Margin, RichText, Ui};
use std::collections::HashSet;

/// One action in the bar's list.
pub struct BatchAction {
    pub label: &'static str,
    /// The value field's hint, for actions that take a value.
    pub value: Option<&'static str>,
}

impl BatchAction {
    pub const fn plain(label: &'static str) -> Self {
        Self { label, value: None }
    }

    pub const fn with_value(label: &'static str, hint: &'static str) -> Self {
        Self {
            label,
            value: Some(hint),
        }
    }
}

#[derive(Default)]
pub struct BarState {
    action: usize,
    value: String,
    error: Option<String>,
}

impl BarState {
    /// Show why the value couldn't be used.
    pub fn set_error(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
    }
}

#[derive(Default)]
pub struct BarOutput {
    pub clear: bool,
    /// The chosen action's index and the value typed for it.
    pub apply: Option<(usize, String)>,
}

/// How many entries are selected, and how many of those the filters hide.
#[derive(Debug, Clone, Copy)]
pub struct Counts {
    pub selected: usize,
    pub hidden: usize,
}

/// What Ctrl+B does: select every entry shown, or clear the selection.
pub fn toggle_all(selected: &mut HashSet<u32>, shown: impl IntoIterator<Item = u32>) {
    if selected.is_empty() {
        selected.extend(shown);
    } else {
        selected.clear();
    }
}

/// How many of the entries shown are selected. Long lists ask every frame,
/// so nothing selected answers at once.
pub fn selected_among(selected: &HashSet<u32>, shown: impl Iterator<Item = u32>) -> usize {
    if selected.is_empty() {
        return 0;
    }
    shown.filter(|id| selected.contains(id)).count()
}

/// Whether every entry shown is selected.
pub fn all_selected(selected: &HashSet<u32>, mut shown: impl Iterator<Item = u32>) -> bool {
    !selected.is_empty() && shown.all(|id| selected.contains(&id))
}

/// About the most room the bar needs on one line.
const BAR_WIDTH: f32 = 700.0;

/// The bar; nothing while no entry is selected. `noun` is the entry word,
/// singular and plural ("item", "items").
pub fn bar(
    ui: &mut Ui,
    id_salt: &str,
    state: &mut BarState,
    counts: Counts,
    actions: &[BatchAction],
    noun: (&str, &str),
) -> BarOutput {
    let Counts { selected, hidden } = counts;
    let p = palette(ui.ctx());
    let mut out = BarOutput::default();
    if selected == 0 {
        state.error = None;
        return out;
    }
    state.action = state.action.min(actions.len().saturating_sub(1));
    // Next to the heading if it fits there, else on a line of its own.
    let narrow = ui.available_size_before_wrap().x < BAR_WIDTH;
    if narrow {
        ui.end_row();
    }
    let layout = Layout::left_to_right(Align::Center).with_main_wrap(narrow);
    egui::Frame::new()
        .fill(p.selection_tint)
        .corner_radius(crate::theme::RADIUS)
        .inner_margin(Margin {
            left: 12,
            right: 4,
            top: 3,
            bottom: 3,
        })
        .show(ui, |ui| {
            let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(line, layout, |ui| {
                let count = match (selected, hidden) {
                    (1, 0) => format!("1 {} selected", noun.0),
                    (n, 0) => format!("{n} {} selected", noun.1),
                    (n, h) => format!("{n} selected, {h} hidden by the search"),
                };
                ui.label(
                    RichText::new(count)
                        .text_style(crate::fonts::role::section())
                        .color(p.text),
                );
                let before = state.action;
                egui::ComboBox::from_id_salt(("batch_action", id_salt))
                    .selected_text(actions[state.action].label)
                    .width(124.0)
                    .show_ui(ui, |ui| {
                        for (i, a) in actions.iter().enumerate() {
                            ui.selectable_value(&mut state.action, i, a.label);
                        }
                    })
                    .response
                    .accessible_name("Batch action");
                if state.action != before {
                    state.value.clear();
                    state.error = None;
                }
                let action = &actions[state.action];
                let mut submit = false;
                if let Some(hint) = action.value {
                    let r = ui
                        .add(
                            egui::TextEdit::singleline(&mut state.value)
                                .id(Id::unique(("batch_value", id_salt)))
                                .hint_text(hint)
                                .align(egui::Align2::LEFT_CENTER)
                                .desired_width(64.0),
                        )
                        .accessible_name(format!("{} value", action.label));
                    if r.changed() {
                        state.error = None;
                    }
                    submit = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
                let ready = action.value.is_none() || !state.value.trim().is_empty();
                let what = if selected == 1 { noun.0 } else { noun.1 };
                let apply = ui
                    .add_enabled(
                        ready,
                        PrimaryButton::new(format!("Apply to {selected} {what}")),
                    )
                    .on_disabled_hover_text("Enter a value first");
                if (apply.clicked() || submit) && ready {
                    out.apply = Some((state.action, state.value.trim().to_string()));
                }
                if ui
                    .add(egui::Button::new("Clear selection").frame_when_inactive(false))
                    .clicked()
                {
                    out.clear = true;
                }
            });
            if let Some(e) = &state.error {
                ui.label(RichText::new(e).color(p.danger));
            }
        });
    out
}
