//! A question with a few answers ("Reload and discard 3 unsaved changes?").
//! Each button may push an [`AppAction`]; every button closes the dialog,
//! and Esc closes it without an answer.

use super::{Dialog, DialogResult};
use crate::actions::AppAction;
use crate::app::Cx;
use crate::theme::palette;
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Layout, RichText, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The accent button: the answer most people want.
    Primary,
    /// A destructive answer, in the danger colour.
    Danger,
    Plain,
}

pub struct ConfirmButton {
    pub label: String,
    pub kind: ButtonKind,
    pub action: Option<AppAction>,
}

impl ConfirmButton {
    pub fn new(label: impl Into<String>, kind: ButtonKind, action: Option<AppAction>) -> Self {
        Self {
            label: label.into(),
            kind,
            action,
        }
    }

    pub fn cancel() -> Self {
        Self::new("Cancel", ButtonKind::Plain, None)
    }
}

pub struct Confirm {
    title: String,
    body: String,
    /// Left to right; drawn right-aligned.
    buttons: Vec<ConfirmButton>,
    /// The button that gets focus first.
    focus: usize,
}

impl Confirm {
    pub fn new(
        title: impl Into<String>,
        body: impl Into<String>,
        buttons: Vec<ConfirmButton>,
        focus: usize,
    ) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            buttons,
            focus,
        }
    }
}

impl Dialog for Confirm {
    fn width(&self) -> f32 {
        440.0
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, first_frame: bool) -> DialogResult {
        let p = palette(ui.ctx());
        ui.label(widgets::title(&p, self.title.as_str()));
        if !self.body.is_empty() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(&self.body).color(p.text)).wrap());
        }
        ui.add_space(18.0);
        let mut result = DialogResult::Open;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (i, button) in self.buttons.iter().enumerate().rev() {
                let response = match button.kind {
                    ButtonKind::Primary => ui.add(PrimaryButton::new(button.label.as_str())),
                    ButtonKind::Danger => ui.add(egui::Button::new(
                        RichText::new(button.label.as_str()).color(p.danger),
                    )),
                    ButtonKind::Plain => ui.button(button.label.as_str()),
                };
                if first_frame && i == self.focus {
                    response.request_focus();
                }
                if response.clicked() {
                    if let Some(action) = &button.action {
                        cx.actions.push(action.clone());
                    }
                    result = DialogResult::Close;
                }
            }
        });
        result
    }
}
