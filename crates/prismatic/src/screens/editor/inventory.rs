//! Inventory: Items, Weapons and Armors, each an ID / Name / Quantity table
//! with an editable quantity.

use super::batch_bar::{self, BarState, BatchAction};
use super::cells::{self, CellStyle};
use super::Out;
use crate::editor::batch;
use crate::editor::model::{Address, Document, InventoryKind};
use crate::fonts::role;
use crate::theme::palette;
use crate::widgets;
use egui::{Align, Id, Layout, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use prismatic_core::engines::types::InventoryItem;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct State {
    kind: Option<InventoryKind>,
    /// Batch selection by item id, per list.
    selected: HashMap<InventoryKind, HashSet<u32>>,
    bar: BarState,
}

const ACTIONS: [BatchAction; 2] = [
    BatchAction::with_value("Set quantity", "Quantity"),
    BatchAction::plain("Remove selected"),
];

pub fn ui(ui: &mut Ui, doc: &Document, state: &mut State, query: &str, batch: bool, out: &mut Out) {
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

    if batch && editable && !items.is_empty() {
        let selected = state.selected.entry(kind).or_default();
        let shown_ids: HashSet<u32> = shown.iter().map(|i| i.id).collect();
        let hidden = selected.iter().filter(|id| !shown_ids.contains(id)).count();
        let (one, many) = match kind {
            InventoryKind::Items => ("item", "items"),
            InventoryKind::Weapons => ("weapon", "weapons"),
            InventoryKind::Armors => ("armor", "armors"),
        };
        let r = batch_bar::bar(
            ui,
            "inventory",
            &mut state.bar,
            batch_bar::Counts {
                selected: selected.len(),
                hidden,
                shown: shown.len(),
            },
            &ACTIONS,
            (one, many),
        );
        if r.select_shown {
            selected.extend(shown_ids.iter().copied());
        }
        if r.clear {
            selected.clear();
        }
        if let Some((action, value)) = r.apply {
            let mut ids: Vec<u32> = selected.iter().copied().collect();
            ids.sort_unstable();
            let quantity = match action {
                0 => cells::parse_int(&value, 0, i64::from(u32::MAX))
                    .map(|v| v.as_u64().unwrap_or(0) as u32),
                _ => Ok(0),
            };
            match quantity {
                Err(e) => state.bar.set_error(e),
                Ok(q) => match batch::set_quantity(doc, kind, &ids, q) {
                    Some(step) => out.groups.push(step),
                    None => out.flash.push(format!(
                        "Nothing to change: the selected {many} already have that quantity."
                    )),
                },
            }
        }
    }

    if items.is_empty() {
        ui.label(
            RichText::new(format!("No {} in this save.", kind.title().to_lowercase()))
                .color(p.text_secondary),
        );
        return;
    }
    if shown.is_empty() {
        out.clear_search = cells::no_matches(ui, &kind.title().to_lowercase(), query.trim());
        return;
    }

    let batch = batch && editable;
    let selected = state.selected.entry(kind).or_default();
    let edits = &mut out.edits;
    ui.add_enabled_ui(editable, |ui| {
        let mut table = TableBuilder::new(ui)
            .id_salt(("inventory", kind))
            .striped(false)
            .cell_layout(Layout::left_to_right(Align::Center));
        if batch {
            table = table.column(Column::exact(32.0));
        }
        table
            .column(Column::exact(64.0))
            .column(Column::remainder().at_least(140.0).clip(true))
            .column(Column::exact(128.0))
            .header(28.0, |mut h| {
                if batch {
                    h.col(|_| {});
                }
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
                    if batch {
                        row.col(|ui| {
                            if modified {
                                cells::modified_bar(ui, ui.max_rect());
                            }
                            ui.add_space(8.0);
                            if batch_bar::checkbox(ui, selected.contains(&item.id), &item.name)
                                && !selected.remove(&item.id)
                            {
                                selected.insert(item.id);
                            }
                        });
                    }
                    row.col(|ui| {
                        if modified && !batch {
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
