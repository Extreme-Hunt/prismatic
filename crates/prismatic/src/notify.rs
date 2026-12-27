//! Confirmations and toasts.
//!
//! Following the design record: confirmations ("Opened …") go to the bottom
//! bar for a few seconds ([`Notifications::flash`]); only errors the user
//! has to act on become toasts ([`Notifications::error`]). A toast with an
//! action stays until dismissed; others go after the preference's duration.
//! The one non-error toast is an offer the user may take up later, such as
//! an available update ([`Notifications::info_with_action`]).

use crate::actions::AppAction;
use crate::theme::Palette;
use crate::widgets;
use egui::{Align, Align2, Layout, RichText, Ui};
use egui_phosphor::regular as icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashKind {
    Info,
    Success,
}

#[derive(Debug, Clone)]
pub struct Flash {
    pub text: String,
    pub kind: FlashKind,
    shown_at: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Error,
    Info,
}

#[derive(Debug, Clone)]
pub struct Toast {
    id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub action: Option<(String, AppAction)>,
    shown_at: Option<f64>,
}

#[derive(Debug, Default)]
pub struct Notifications {
    toasts: Vec<Toast>,
    flash: Option<Flash>,
    next_id: u64,
}

impl Notifications {
    /// A short confirmation in the bottom bar.
    pub fn flash(&mut self, text: impl Into<String>, kind: FlashKind) {
        self.flash = Some(Flash {
            text: text.into(),
            kind,
            shown_at: None,
        });
    }

    /// An error toast that disappears after a while.
    pub fn error(&mut self, message: impl Into<String>) {
        self.push(ToastKind::Error, message.into(), None);
    }

    /// An error toast with a button; it stays until dismissed or used.
    pub fn error_with_action(
        &mut self,
        message: impl Into<String>,
        label: impl Into<String>,
        action: AppAction,
    ) {
        self.push(
            ToastKind::Error,
            message.into(),
            Some((label.into(), action)),
        );
    }

    /// A non-error toast with a button (an update is available); it stays
    /// until dismissed or used.
    pub fn info_with_action(
        &mut self,
        message: impl Into<String>,
        label: impl Into<String>,
        action: AppAction,
    ) {
        self.push(
            ToastKind::Info,
            message.into(),
            Some((label.into(), action)),
        );
    }

    fn push(&mut self, kind: ToastKind, message: String, action: Option<(String, AppAction)>) {
        // The same message twice in a row would only stack noise.
        self.toasts.retain(|t| t.message != message);
        self.next_id += 1;
        self.toasts.push(Toast {
            id: self.next_id,
            kind,
            message,
            action,
            shown_at: None,
        });
    }

    pub fn toasts(&self) -> &[Toast] {
        &self.toasts
    }

    /// The current confirmation, if it hasn't expired.
    pub fn current_flash(&mut self, now: f64, duration_secs: f64) -> Option<&Flash> {
        let flash = self.flash.as_mut()?;
        let shown = *flash.shown_at.get_or_insert(now);
        if now - shown > duration_secs {
            self.flash = None;
            return None;
        }
        self.flash.as_ref()
    }

    /// Draw the confirmation in the bottom-left corner, for screens without
    /// a bar that shows it.
    pub fn show_flash(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        duration_secs: f64,
        bottom_offset: f32,
    ) {
        let now = ctx.input(|i| i.time);
        let Some(flash) = self.current_flash(now, duration_secs) else {
            return;
        };
        ctx.request_repaint_after_secs(0.5);
        egui::Area::new(egui::Id::unique("flash"))
            .anchor(Align2::LEFT_BOTTOM, egui::vec2(16.0, -bottom_offset - 16.0))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.raised)
                    .stroke(egui::Stroke::new(1.0, p.control_outline))
                    .corner_radius(crate::theme::RADIUS)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(&flash.text).color(p.text));
                    });
            });
    }

    /// Draw the toasts in the bottom-right corner, above the bottom bar.
    pub fn show_toasts(
        &mut self,
        ctx: &egui::Context,
        palette: &Palette,
        duration_secs: f64,
        bottom_offset: f32,
        actions: &mut Vec<AppAction>,
    ) {
        let now = ctx.input(|i| i.time);
        self.toasts.retain_mut(|t| {
            let shown = *t.shown_at.get_or_insert(now);
            t.action.is_some() || now - shown <= duration_secs
        });
        if self.toasts.is_empty() {
            return;
        }
        if self.toasts.iter().any(|t| t.action.is_none()) {
            ctx.request_repaint_after_secs(0.5);
        }
        let mut dismissed = Vec::new();
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(
                Align2::RIGHT_BOTTOM,
                egui::vec2(-16.0, -bottom_offset - 12.0),
            )
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                for toast in &self.toasts {
                    if let Some(used) = toast_ui(ui, palette, toast) {
                        dismissed.push(toast.id);
                        if let Some(action) = used {
                            actions.push(action);
                        }
                    }
                }
            });
        self.toasts.retain(|t| !dismissed.contains(&t.id));
    }
}

/// One toast. Returns `Some(action)` when dismissed (`Some(None)` for the
/// close button, `Some(Some(a))` when its action was used).
fn toast_ui(ui: &mut Ui, p: &Palette, toast: &Toast) -> Option<Option<AppAction>> {
    let mut outcome = None;
    egui::Frame::new()
        .fill(p.raised)
        .stroke(egui::Stroke::new(1.0, p.control_outline))
        .corner_radius(crate::theme::RADIUS)
        .inner_margin(egui::Margin {
            left: 14,
            right: 8,
            top: 10,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(360.0);
            let (edge, glyph) = match toast.kind {
                ToastKind::Error => (p.danger, icon::WARNING_CIRCLE),
                ToastKind::Info => (p.focus, icon::INFO),
            };
            ui.horizontal_top(|ui| {
                widgets::icon(ui, glyph, edge, 16.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let close = widgets::icon_button(ui, icon::X, "Dismiss");
                    if close.clicked() {
                        outcome = Some(None);
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let text = ui.add(
                            egui::Label::new(RichText::new(&toast.message).color(p.text)).wrap(),
                        );
                        // Read out when it appears; focus isn't moved to it.
                        ui.ctx().accesskit_node_builder(text.id, |node| {
                            node.set_live(egui::accesskit::Live::Polite);
                        });
                        if let Some((label, action)) = &toast.action {
                            if ui.button(label).clicked() {
                                outcome = Some(Some(action.clone()));
                            }
                        }
                    });
                });
            });
        });
    ui.add_space(8.0);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_expires_after_its_duration() {
        let mut n = Notifications::default();
        n.flash("Opened", FlashKind::Success);
        assert!(n.current_flash(10.0, 5.0).is_some());
        assert!(n.current_flash(14.9, 5.0).is_some());
        assert!(n.current_flash(15.1, 5.0).is_none());
        assert!(n.current_flash(15.2, 5.0).is_none());
    }

    #[test]
    fn identical_errors_do_not_stack() {
        let mut n = Notifications::default();
        n.error("Couldn't read");
        n.error("Couldn't read");
        n.error_with_action("Folder missing", "Remove", AppAction::GoToStart);
        assert_eq!(n.toasts().len(), 2);
    }
}
