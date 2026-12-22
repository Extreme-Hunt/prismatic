//! Modal dialogs, kept on a stack.
//!
//! - Only the top dialog takes input; egui's `Modal` blocks the rest and
//!   keeps Tab inside it.
//! - Esc closes the top dialog (unless a popup inside it is open), and
//!   focus goes back to the control that opened it.
//! - A dialog puts focus on its first useful control itself, using the
//!   `first_frame` flag.
//!
//! Phase 3 and 4 add dialogs (Settings, Backups, Compare, confirmations) by
//! implementing [`Dialog`] and calling [`DialogStack::push`].

pub mod backups;
pub mod compare;
pub mod confirm;
pub mod disk_changes;
pub mod folder_browser;

use crate::app::Cx;
use crate::prefs::ThemeMode;
use crate::theme::palette;
use egui::{Id, Key, Modifiers, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogResult {
    Open,
    Close,
}

pub trait Dialog {
    /// Content width in points; the dialog shrinks on small windows.
    fn width(&self) -> f32 {
        560.0
    }

    /// Draw the dialog's contents. `first_frame` is true the first time, so
    /// the dialog can put focus on its first useful control.
    fn ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, first_frame: bool) -> DialogResult;
}

struct Entry {
    dialog: Box<dyn Dialog>,
    opener: Option<Id>,
    shown: bool,
    serial: u64,
}

#[derive(Default)]
pub struct DialogStack {
    entries: Vec<Entry>,
    serial: u64,
}

impl DialogStack {
    /// Open a dialog on top. `opener` gets keyboard focus back on close;
    /// if `None`, the widget focused now is used.
    pub fn push(&mut self, ctx: &egui::Context, dialog: Box<dyn Dialog>, opener: Option<Id>) {
        let opener = opener.or_else(|| ctx.memory(|m| m.focused()));
        self.serial += 1;
        self.entries.push(Entry {
            dialog,
            opener,
            shown: false,
            serial: self.serial,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Close the top dialog and give focus back to its opener.
    pub fn close_top(&mut self, ctx: &egui::Context) {
        if let Some(entry) = self.entries.pop() {
            restore_focus(ctx, entry.opener);
        }
    }

    /// Handle Esc and draw every open dialog, bottom to top.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        if self.entries.is_empty() {
            return;
        }
        let esc = !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if esc {
            self.close_top(ctx);
        }

        let p = palette(ctx);
        let backdrop = match p.mode {
            ThemeMode::Dark => egui::Color32::from_black_alpha(150),
            ThemeMode::Light => egui::Color32::from_black_alpha(90),
        };
        let screen = ctx.content_rect();
        let mut closed = Vec::new();
        for entry in &mut self.entries {
            let width = entry.dialog.width().min(screen.width() - 80.0).max(280.0);
            let frame = egui::Frame::new()
                .fill(p.raised)
                .stroke(egui::Stroke::new(1.0, p.divider))
                .corner_radius(10)
                .inner_margin(20)
                .shadow(ctx.global_style().visuals.window_shadow);
            let first_frame = !entry.shown;
            entry.shown = true;
            let modal = egui::Modal::new(Id::unique(("prismatic_dialog", entry.serial)))
                .frame(frame)
                .backdrop_color(backdrop);
            let response = modal.show(ctx, |ui| {
                ui.set_width(width);
                entry.dialog.ui(ui, cx, first_frame)
            });
            if response.inner == DialogResult::Close {
                closed.push(entry.serial);
            }
        }
        for serial in closed {
            if let Some(pos) = self.entries.iter().position(|e| e.serial == serial) {
                let entry = self.entries.remove(pos);
                restore_focus(ctx, entry.opener);
            }
        }
    }
}

fn restore_focus(ctx: &egui::Context, opener: Option<Id>) {
    if let Some(id) = opener {
        ctx.memory_mut(|m| m.request_focus(id));
    }
}
