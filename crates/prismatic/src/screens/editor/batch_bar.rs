//! The batch bar shown above a section in batch mode (Ctrl+B): how many
//! entries are selected (and how many of those the search hides), Select
//! all shown / Clear selection, then an action with its value and an
//! Apply button that names what it will change.

use crate::theme::palette;
use crate::widgets::PrimaryButton;
use egui::{Id, Key, Margin, RichText, Ui};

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
    pub select_shown: bool,
    pub clear: bool,
    /// The chosen action's index and the value typed for it.
    pub apply: Option<(usize, String)>,
}

/// How many entries are selected, how many of those the filters hide, and
/// how many are shown.
#[derive(Debug, Clone, Copy)]
pub struct Counts {
    pub selected: usize,
    pub hidden: usize,
    pub shown: usize,
}

/// The bar. `noun` is the entry word, singular and plural ("item",
/// "items").
pub fn bar(
    ui: &mut Ui,
    id_salt: &str,
    state: &mut BarState,
    counts: Counts,
    actions: &[BatchAction],
    noun: (&str, &str),
) -> BarOutput {
    let Counts {
        selected,
        hidden,
        shown,
    } = counts;
    let p = palette(ui.ctx());
    let mut out = BarOutput::default();
    state.action = state.action.min(actions.len().saturating_sub(1));
    egui::Frame::new()
        .fill(p.raised)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let count = match (selected, hidden) {
                    (0, _) => format!("No {} selected", noun.1),
                    (1, 0) => format!("1 {} selected", noun.0),
                    (n, 0) => format!("{n} {} selected", noun.1),
                    (n, h) => format!("{n} selected, {h} hidden by the search"),
                };
                ui.label(RichText::new(count).color(p.text));
                ui.add_space(4.0);
                if ui
                    .add_enabled(shown > 0, egui::Button::new("Select all shown"))
                    .clicked()
                {
                    out.select_shown = true;
                }
                if ui
                    .add_enabled(selected > 0, egui::Button::new("Clear selection"))
                    .clicked()
                {
                    out.clear = true;
                }
                ui.add_space(12.0);
                let before = state.action;
                egui::ComboBox::from_id_salt(("batch_action", id_salt))
                    .selected_text(actions[state.action].label)
                    .width(170.0)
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
                                .desired_width(96.0),
                        )
                        .accessible_name(format!("{} value", action.label));
                    if r.changed() {
                        state.error = None;
                    }
                    submit = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
                let ready =
                    selected > 0 && (action.value.is_none() || !state.value.trim().is_empty());
                let what = if selected == 1 { noun.0 } else { noun.1 };
                let apply = ui
                    .add_enabled(
                        ready,
                        PrimaryButton::new(format!("Apply to {selected} {what}")),
                    )
                    .on_disabled_hover_text(if selected == 0 {
                        format!("Select {} first", noun.1)
                    } else {
                        "Enter a value first".to_string()
                    });
                if (apply.clicked() || submit) && ready {
                    out.apply = Some((state.action, state.value.trim().to_string()));
                }
            });
            if let Some(e) = &state.error {
                ui.label(RichText::new(e).color(p.danger));
            }
        });
    ui.add_space(8.0);
    out
}

/// A row's selection checkbox, named after the entry.
pub fn checkbox(ui: &mut Ui, selected: bool, name: &str) -> bool {
    let mut on = selected;
    let r = ui
        .checkbox(&mut on, "")
        .accessible_name(format!("Select {name}"));
    r.changed() && on != selected
}
