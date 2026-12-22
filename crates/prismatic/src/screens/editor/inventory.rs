//! Inventory: Items, Weapons and Armors, each an ID / Name / Quantity table
//! with an editable quantity.

use super::cells::{self, CellStyle};
use crate::editor::model::{Address, Document, EditCommand, InventoryKind};
use crate::fonts::role;
use crate::theme::palette;
use crate::widgets;
use egui::{Align, Id, Layout, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use prismatic_core::engines::types::InventoryItem;

#[derive(Default)]
pub struct State {
    kind: Option<InventoryKind>,
}

pub fn ui(
    ui: &mut Ui,
    doc: &Document,
    state: &mut State,
    query: &str,
    edits: &mut Vec<EditCommand>,
    clear_search: &mut bool,
) {
    let p = palette(ui.ctx());
    let Some(inv) = doc.data().inventory.as_ref() else {
        return;
    };
    let list = |kind: InventoryKind| -> &Vec<InventoryItem> {
        match kind {
            InventoryKind::Items => &inv.items,
            InventoryKind::Weapons => &inv.weapons,
            InventoryKind::Armors => &inv.armors,
        }
    };
    let kind = state.kind.unwrap_or(InventoryKind::Items);
    let editable = doc.scope().sections;

    let q = query.trim().to_lowercase();
    let items = list(kind);
    let shown: Vec<&InventoryItem> = items
        .iter()
        .filter(|i| q.is_empty() || i.name.to_lowercase().contains(&q) || i.id.to_string() == q)
        .collect();

    ui.horizontal(|ui| {
        for k in InventoryKind::ALL {
            let n = list(k).len();
            let r = ui.add(egui::Button::selectable(
                k == kind,
                (
                    RichText::new(k.title()).color(if k == kind {
                        p.text
                    } else {
                        p.text_secondary
                    }),
                    RichText::new(cells::group(n as i64))
                        .text_style(role::numeric_meta())
                        .color(p.text_secondary),
                ),
            ));
            let r = r.accessible_name(format!("{}, {n}", k.title()));
            if r.clicked() {
                state.kind = Some(k);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            cells::count_label(ui, shown.len(), items.len());
        });
    });
    if !editable {
        cells::note(
            ui,
            "This engine doesn't save inventory edits, so it's shown read-only.",
        );
    }
    ui.add_space(8.0);

    if items.is_empty() {
        ui.label(
            RichText::new(format!("No {} in this save.", kind.title().to_lowercase()))
                .color(p.text_secondary),
        );
        return;
    }
    if shown.is_empty() {
        *clear_search = cells::no_matches(ui, &kind.title().to_lowercase(), query.trim());
        return;
    }

    ui.add_enabled_ui(editable, |ui| {
        TableBuilder::new(ui)
            .id_salt(("inventory", kind))
            .striped(false)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(64.0))
            .column(Column::remainder().at_least(140.0).clip(true))
            .column(Column::exact(128.0))
            .header(28.0, |mut h| {
                h.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(widgets::label(&p, "ID"));
                    });
                });
                h.col(|ui| {
                    ui.add_space(8.0);
                    ui.label(widgets::label(&p, "Name"));
                });
                h.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(widgets::label(&p, "Quantity"));
                    });
                });
            })
            .body(|body| {
                body.rows(34.0, shown.len(), |mut row| {
                    let item = shown[row.index()];
                    let pointer = doc
                        .pointer_for(Address::Item(kind, item.id))
                        .map(|ptr| format!("{ptr}/quantity"));
                    let modified = pointer.as_deref().is_some_and(|ptr| doc.differs(ptr));
                    row.col(|ui| {
                        if modified {
                            cells::modified_bar(ui, ui.max_rect());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(item.id.to_string())
                                    .text_style(role::numeric())
                                    .color(p.text_secondary),
                            );
                        });
                    });
                    row.col(|ui| {
                        ui.add_space(8.0);
                        let r = ui.add(
                            egui::Label::new(RichText::new(&item.name).color(p.text)).truncate(),
                        );
                        if let Some(d) = item.description.as_deref().filter(|d| !d.is_empty()) {
                            r.on_hover_text(d);
                        }
                    });
                    row.col(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let Some(ptr) = &pointer else {
                                return;
                            };
                            let label = format!("{} quantity", item.name);
                            let out = cells::cell(
                                ui,
                                Id::unique(("qty", kind, item.id)),
                                &item.quantity.to_string(),
                                CellStyle::number(96.0),
                                &label,
                                &|t| cells::parse_int(t, 0, i64::from(u32::MAX)),
                            );
                            if let Some(v) = out.committed {
                                if let Some(c) = doc.command(ptr, v, &label) {
                                    edits.push(c);
                                }
                            }
                        });
                    });
                });
            });
    });
}
