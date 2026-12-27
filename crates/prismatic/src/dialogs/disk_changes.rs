//! After a reload: what changed in the file on disk compared with the copy
//! that was open, with readable paths.

use super::{footer, Dialog, DialogResult};
use crate::app::Cx;
use crate::editor::humanize::{humanize_path, short_value};
use crate::theme::palette;
use crate::widgets::{self, PrimaryButton};
use egui::{RichText, Ui};
use prismatic_core::diff::DiffEntry;
use prismatic_core::engines::types::NameMap;

pub struct DiskChanges {
    save: String,
    rows: Vec<(String, String, String)>,
}

impl DiskChanges {
    pub fn new(save: impl Into<String>, entries: &[DiffEntry], names: Option<&NameMap>) -> Self {
        let rows = entries
            .iter()
            .map(|e| {
                (
                    humanize_path(&e.path, names),
                    short_value(e.old_value.as_ref(), 48),
                    short_value(e.new_value.as_ref(), 48),
                )
            })
            .collect();
        Self {
            save: save.into(),
            rows,
        }
    }
}

/// A changed value: its path, then old → new.
const ROW_H: f32 = 52.0;

impl Dialog for DiskChanges {
    fn width(&self) -> f32 {
        620.0
    }

    fn ui(&mut self, ui: &mut Ui, _cx: &mut Cx<'_>, first_frame: bool) -> DialogResult {
        let p = palette(ui.ctx());
        ui.label(widgets::subtitle(&p, "Changed on disk"));
        ui.add_space(4.0);
        let n = self.rows.len();
        let what = if n == 1 {
            "1 value differs".to_string()
        } else {
            format!("{n} values differ")
        };
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "{what} in {} from the copy that was open. The editor now shows the file as it is on disk.",
                    self.save
                ))
                .color(p.text),
            )
            .wrap(),
        );
        ui.add_space(12.0);
        let max_h = (ui.ctx().content_rect().height() * 0.55).max(160.0);
        let width = ui.available_width();
        egui::ScrollArea::vertical()
            .max_height(max_h)
            .auto_shrink([false, true])
            // A reload can change every value, so only what shows is drawn.
            .show_rows(ui, ROW_H, n, |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (path, old, new) in &self.rows[range] {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(width, ROW_H), egui::Sense::hover());
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        widgets::divider(ui);
                        ui.add_space(5.0);
                        ui.add(egui::Label::new(RichText::new(path).color(p.text)).truncate())
                            .on_hover_text(path);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.spacing_mut().interact_size.y = 20.0;
                            let mono = |t: &str| {
                                RichText::new(t)
                                    .text_style(egui::TextStyle::Monospace)
                                    .color(p.text_secondary)
                            };
                            // The old value leaves room for the new one.
                            ui.scope(|ui| {
                                ui.set_max_width(width * 0.45);
                                ui.add(egui::Label::new(mono(old)).truncate());
                            });
                            ui.label(mono("→"));
                            ui.add(egui::Label::new(mono(new).color(p.text)).truncate());
                        });
                    });
                }
            });
        let mut result = DialogResult::Open;
        footer(ui, |ui| {
            let close = ui.add(PrimaryButton::new("Close").min_height(36.0));
            if first_frame {
                close.request_focus();
            }
            if close.clicked() {
                result = DialogResult::Close;
            }
        });
        result
    }
}
