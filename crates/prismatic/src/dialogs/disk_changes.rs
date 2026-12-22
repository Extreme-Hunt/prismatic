//! After a reload: what changed in the file on disk compared with the copy
//! that was open, with readable paths.

use super::{Dialog, DialogResult};
use crate::app::Cx;
use crate::editor::humanize::{humanize_path, short_value};
use crate::fonts::role;
use crate::theme::palette;
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Layout, RichText, Ui};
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

impl Dialog for DiskChanges {
    fn width(&self) -> f32 {
        620.0
    }

    fn ui(&mut self, ui: &mut Ui, _cx: &mut Cx<'_>, first_frame: bool) -> DialogResult {
        let p = palette(ui.ctx());
        ui.label(widgets::title(&p, "Changed on disk"));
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
        egui::ScrollArea::vertical()
            .max_height(max_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                for (path, old, new) in &self.rows {
                    ui.add(egui::Label::new(RichText::new(path).color(p.text)).wrap());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let mono = |t: &str| {
                            RichText::new(t)
                                .text_style(egui::TextStyle::Monospace)
                                .color(p.text_secondary)
                        };
                        ui.label(mono(old));
                        ui.label(
                            RichText::new("→")
                                .text_style(role::meta())
                                .color(p.text_secondary),
                        );
                        ui.label(mono(new).color(p.text));
                    });
                }
            });
        ui.add_space(14.0);
        let mut result = DialogResult::Open;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let close = ui.add(PrimaryButton::new("Close"));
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
