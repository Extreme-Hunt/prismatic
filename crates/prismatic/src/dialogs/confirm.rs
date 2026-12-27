//! A question with a few answers ("Reload and discard 3 unsaved changes?").
//! Each button may push an [`AppAction`]; every button closes the dialog,
//! and Esc closes it without an answer.

use super::{footer, Dialog, DialogResult};
use crate::actions::AppAction;
use crate::app::Cx;
use crate::theme::palette;
use crate::widgets::{self, PrimaryButton};
use egui::{RichText, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The accent button: the answer most people want.
    Primary,
    /// A destructive answer: filled red.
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
        416.0
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, first_frame: bool) -> DialogResult {
        let p = palette(ui.ctx());
        ui.label(widgets::subtitle(&p, self.title.as_str()));
        if !self.body.is_empty() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(&self.body).color(p.text_secondary)).wrap());
        }
        let mut result = DialogResult::Open;
        footer(ui, |ui| {
            for (i, button) in self.buttons.iter().enumerate().rev() {
                let response = match button.kind {
                    ButtonKind::Primary => {
                        ui.add(PrimaryButton::new(button.label.as_str()).min_height(36.0))
                    }
                    ButtonKind::Danger => ui.add(
                        PrimaryButton::new(button.label.as_str())
                            .danger()
                            .min_height(36.0),
                    ),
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
