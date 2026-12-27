//! Inventory: Items, Weapons and Armors side by side, each an ID / Name /
//! Quantity table with an editable quantity. Lists the save leaves empty
//! give their room to the others.

use super::batch_bar::{self, BarState, BatchAction};
use super::cells::{self, CellStyle};
use super::sheet::{self, Edit, Input};
use super::Out;
use crate::editor::batch;
use crate::editor::model::{Address, Document, InventoryKind};
use crate::theme::palette;
use crate::widgets;
use egui::{Align, Id, Layout, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use prismatic_core::engines::types::InventoryItem;
use std::collections::{HashMap, HashSet};

/// Below this width the lists don't all fit side by side.
const NARROW: f32 = 760.0;
const GAP: f32 = 28.0;
/// Below this width a list drops its ID column to keep names readable.
const ID_MIN_W: f32 = 250.0;

#[derive(Default)]
pub struct State {
    /// Selected item ids, per list.
    selected: HashMap<InventoryKind, HashSet<u32>>,
    bar: BarState,
}

const ACTIONS: [BatchAction; 2] = [
    BatchAction::with_value("Set quantity", "Quantity"),
    BatchAction::plain("Remove selected"),
];

pub fn ui(
    ui: &mut Ui,
    doc: &Document,
    state: &mut State,
    query: &str,
    toggle: bool,
    out: &mut Out,
) {
    let p = palette(ui.ctx());
    let Some(inv) = doc.data().inventory.as_ref() else {
        return;
    };
    let editable = doc.scope().sections;
    let q = query.trim().to_lowercase();
    let lists: Vec<(InventoryKind, usize, Vec<&InventoryItem>)> = InventoryKind::ALL
        .into_iter()
        .map(|kind| {
            let list = match kind {
                InventoryKind::Items => &inv.items,
                InventoryKind::Weapons => &inv.weapons,
                InventoryKind::Armors => &inv.armors,
            };
            let shown = list
                .iter()
                .filter(|i| {
                    q.is_empty() || i.name.to_lowercase().contains(&q) || i.id.to_string() == q
                })
                .collect();
            (kind, list.len(), shown)
        })
        .filter(|(_, total, _)| *total > 0)
        .collect();

    // Counts over the three lists.
    let total_shown: usize = lists.iter().map(|(_, _, s)| s.len()).sum();
    let selected: usize = state.selected.values().map(HashSet::len).sum();
    let visible: usize = lists
        .iter()
        .map(|(kind, _, shown)| {
            let ids = state.selected.get(kind);
            shown
                .iter()
                .filter(|i| ids.is_some_and(|s| s.contains(&i.id)))
                .count()
        })
        .sum();
    if toggle && editable {
        if selected > 0 {
            state.selected.clear();
        } else {
            for (kind, _, shown) in &lists {
                state
                    .selected
                    .insert(*kind, shown.iter().map(|i| i.id).collect());
            }
        }
    }

    let bar = sheet::heading(ui, "Inventory", |ui| {
        batch_bar::bar(
            ui,
            "inventory",
            &mut state.bar,
            batch_bar::Counts {
                selected,
                hidden: selected - visible,
            },
            &ACTIONS,
            ("item", "items"),
        )
    });
    if bar.clear {
        state.selected.clear();
    }
    if let Some((action, value)) = bar.apply {
        let quantity = match action {
            0 => cells::parse_int(&value, 0, i64::from(u32::MAX))
                .map(|v| v.as_u64().unwrap_or(0) as u32),
            _ => Ok(0),
        };
        let picked: Vec<(InventoryKind, Vec<u32>)> = InventoryKind::ALL
            .into_iter()
            .filter_map(|kind| {
                let mut ids: Vec<u32> = state.selected.get(&kind)?.iter().copied().collect();
                ids.sort_unstable();
                Some((kind, ids))
            })
            .collect();
        match quantity {
            Err(e) => state.bar.set_error(e),
            Ok(q) => match batch::set_quantity(doc, &picked, q) {
                Some(step) => out.groups.push(step),
                None => out.flash.push(
                    "Nothing to change: the selected items already have that quantity.".into(),
                ),
            },
        }
    }
    if !editable {
        cells::note(
            ui,
            "This engine doesn't save inventory edits, so it's shown read-only.",
        );
    }

    if lists.is_empty() {
        ui.label(RichText::new("The inventory is empty in this save.").color(p.text_secondary));
        return;
    }
    if total_shown == 0 {
        out.clear_search = cells::no_matches(ui, "items", query.trim());
        return;
    }

    // Lists side by side. In a narrow window the items stay on the left and
    // the others share the right, so names aren't cut.
    let split = if ui.available_width() < NARROW {
        1
    } else {
        lists.len()
    };
    let mut columns: Vec<_> = lists.chunks(1).take(split).collect();
    if split < lists.len() {
        columns.push(&lists[split..]);
    }
    let avail = ui.available_size();
    let n = columns.len() as f32;
    // Items hold the most, so they get a little more room.
    let weight = |i: usize| if i == 0 && split > 1 { 1.25 } else { 1.0 };
    let weights: f32 = (0..columns.len()).map(weight).sum();
    let room = (avail.x - GAP * (n - 1.0)).min(480.0 * n);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for (i, column) in columns.into_iter().enumerate() {
            let width = (room * weight(i) / weights).floor();
            ui.allocate_ui_with_layout(
                egui::vec2(width, avail.y),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width);
                    for (nth, (kind, total, shown)) in column.iter().enumerate() {
                        let selected = state.selected.entry(*kind).or_default();
                        let height = ui.available_height() / (column.len() - nth) as f32;
                        ui.allocate_ui(egui::vec2(width, height), |ui| {
                            list(ui, doc, *kind, *total, shown, selected, editable, out);
                        });
                        ui.add_space(12.0);
                    }
                },
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn list(
    ui: &mut Ui,
    doc: &Document,
    kind: InventoryKind,
    total: usize,
    shown: &[&InventoryItem],
    selected: &mut HashSet<u32>,
    editable: bool,
    out: &mut Out,
) {
    let p = palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(widgets::subtitle(&p, kind.title()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            cells::count_label(ui, shown.len(), total);
        });
    });
    if shown.is_empty() {
        ui.label(widgets::meta(&p, "No match in this list."));
        return;
    }
    let width = ui.available_width();
    let with_id = width >= ID_MIN_W;
    sheet::table(ui, width, |ui| {
        let mut table = TableBuilder::new(ui)
            .id_salt(("inventory", kind))
            .striped(false)
            .cell_layout(Layout::left_to_right(Align::Center));
        // Checkboxes only where there is something to change.
        if editable {
            table = table.column(Column::exact(34.0));
        }
        if with_id {
            table = table.column(Column::exact(44.0));
        }
        table
            .column(Column::remainder().at_least(60.0).clip(true))
            .column(Column::exact((width * 0.36).clamp(84.0, 170.0)))
            .header(sheet::HEAD_H, |mut h| {
                if editable {
                    h.col(|ui| {
                        let all = shown.iter().all(|i| selected.contains(&i.id));
                        let name = format!("Select all {}", kind.title().to_lowercase());
                        if sheet::check_cell(ui, &p, all, &name) {
                            for i in shown {
                                if all {
                                    selected.remove(&i.id);
                                } else {
                                    selected.insert(i.id);
                                }
                            }
                        }
                    });
                }
                if with_id {
                    h.col(|ui| sheet::head(ui, &p, "ID", true));
                }
                h.col(|ui| sheet::head(ui, &p, "Name", false));
                h.col(|ui| sheet::head(ui, &p, "Quantity", true));
            })
            .body(|body| {
                body.rows(sheet::ROW_H, shown.len(), |mut row| {
                    let item = shown[row.index()];
                    let on = selected.contains(&item.id);
                    row.set_selected(on);
                    if editable {
                        row.col(|ui| {
                            if sheet::check_cell(ui, &p, on, &format!("Select {}", item.name)) {
                                if on {
                                    selected.remove(&item.id);
                                } else {
                                    selected.insert(item.id);
                                }
                            }
                        });
                    }
                    if with_id {
                        row.col(|ui| sheet::id_cell(ui, &p, item.id));
                    }
                    row.col(|ui| {
                        let r = sheet::name_cell(ui, &p, Some(&item.name));
                        if let Some(d) = item.description.as_deref().filter(|d| !d.is_empty()) {
                            r.on_hover_text(d);
                        }
                    });
                    row.col(|ui| {
                        let rect = ui.max_rect();
                        sheet::bottom_line(ui, &p, rect);
                        sheet::left_line(ui, &p, rect);
                        let Some(ptr) = doc
                            .pointer_for(Address::Item(kind, item.id))
                            .map(|ptr| format!("{ptr}/quantity"))
                        else {
                            return;
                        };
                        let label = format!("{} quantity", item.name);
                        let edit = Edit {
                            id: Id::unique(("qty", kind, item.id)),
                            pointer: &ptr,
                            display: &cells::group(i64::from(item.quantity)),
                            name: &label,
                            label: &label,
                            style: CellStyle::number(0.0),
                            input: Input::Whole {
                                min: 0,
                                max: i64::from(u32::MAX),
                            },
                        };
                        if editable {
                            out.edits
                                .extend(sheet::edit_cell(ui, rect, doc, &edit).committed);
                        } else {
                            sheet::read_only_cell(ui, rect, &edit);
                        }
                    });
                });
            });
    });
}
