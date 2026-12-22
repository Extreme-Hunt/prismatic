//! Party: gold at the top, then a card per character with name, level,
//! EXP, stats, equipment (a list of names from the game's data when it has
//! them, else the item number) and a collapsible list of skills.

use super::batch_bar::{self, BarState, BatchAction};
use super::cells::{self, CellStyle};
use super::Out;
use crate::editor::batch::{self, PartyAction};
use crate::editor::model::{Address, Document, EditCommand};
use crate::fonts::role;
use crate::theme::palette;
use crate::widgets;
use egui::{Id, Margin, RichText, Ui};
use prismatic_core::engines::types::{Character, NameMap};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const CARD_MIN: f32 = 340.0;
const GAP: f32 = 16.0;

#[derive(Default)]
pub struct State {
    /// Batch selection by character id.
    selected: HashSet<u32>,
    bar: BarState,
}

const ACTIONS: [BatchAction; 4] = [
    BatchAction::with_value("Set all stats", "Value"),
    BatchAction::plain("Max all stats"),
    BatchAction::with_value("Set level", "Level"),
    BatchAction::with_value("Set EXP", "EXP"),
];

pub fn ui(ui: &mut Ui, doc: &Document, state: &mut State, query: &str, batch: bool, out: &mut Out) {
    let p = palette(ui.ctx());
    let data = doc.data();
    let editable = doc.scope().sections;
    let empty_names = NameMap::default();
    let names = doc.names().unwrap_or(&empty_names);

    egui::ScrollArea::vertical()
        .id_salt("party_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                if !editable {
                    cells::note(
                        ui,
                        "This engine doesn't save party edits, so they're shown read-only.",
                    );
                    ui.add_space(8.0);
                }
                if let (Some(currency), Some(ptr)) =
                    (&data.currency, doc.pointer_for(Address::Gold))
                {
                    let label = if currency.label.is_empty() {
                        "Gold"
                    } else {
                        currency.label.as_str()
                    };
                    let r = egui::Frame::new()
                        .inner_margin(Margin {
                            left: 10,
                            right: 0,
                            top: 2,
                            bottom: 2,
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(widgets::section(&p, label));
                                ui.add_space(8.0);
                                let cell = cells::cell(
                                    ui,
                                    Id::unique("gold"),
                                    &currency.amount.to_string(),
                                    CellStyle::number(150.0).framed(),
                                    label,
                                    &|t| cells::parse_int(t, 0, 999_999_999_999),
                                );
                                if let Some(e) = &cell.error {
                                    ui.label(RichText::new(e).color(p.danger));
                                }
                                if let Some(v) = cell.committed {
                                    out.edits.extend(doc.command(&ptr, v, label));
                                }
                            });
                        });
                    if doc.differs(&ptr) {
                        cells::modified_bar(ui, r.response.rect);
                    }
                    ui.add_space(16.0);
                }

                let Some(party) = &data.party else {
                    return;
                };
                let q = query.trim().to_lowercase();
                let shown: Vec<&Character> = party
                    .iter()
                    .filter(|c| {
                        q.is_empty()
                            || c.name.to_lowercase().contains(&q)
                            || c.class_name
                                .as_deref()
                                .is_some_and(|n| n.to_lowercase().contains(&q))
                    })
                    .collect();
                ui.horizontal(|ui| {
                    ui.label(widgets::label(&p, "Characters"));
                    cells::count_label(ui, shown.len(), party.len());
                });
                ui.add_space(6.0);
                if shown.is_empty() {
                    out.clear_search = cells::no_matches(ui, "characters", query.trim());
                    return;
                }
                let batch = batch && editable;
                if batch {
                    let shown_ids: HashSet<u32> = shown.iter().map(|c| c.id).collect();
                    let hidden = state
                        .selected
                        .iter()
                        .filter(|id| !shown_ids.contains(id))
                        .count();
                    let r = batch_bar::bar(
                        ui,
                        "party",
                        &mut state.bar,
                        batch_bar::Counts {
                            selected: state.selected.len(),
                            hidden,
                            shown: shown.len(),
                        },
                        &ACTIONS,
                        ("character", "characters"),
                    );
                    if r.select_shown {
                        state.selected.extend(shown_ids.iter().copied());
                    }
                    if r.clear {
                        state.selected.clear();
                    }
                    if let Some((action, value)) = r.apply {
                        let mut ids: Vec<u32> = state.selected.iter().copied().collect();
                        ids.sort_unstable();
                        let number = |min: i64, max: i64| {
                            cells::parse_int(&value, min, max).map(|v| v.as_i64().unwrap_or(0))
                        };
                        let action = match action {
                            0 => cells::parse_float(&value)
                                .map(|v| PartyAction::SetStats(v.as_f64().unwrap_or(0.0))),
                            1 => Ok(PartyAction::MaxStats),
                            2 => number(1, 9999).map(|n| PartyAction::SetLevel(n as u32)),
                            _ => number(0, 999_999_999_999).map(|n| PartyAction::SetExp(n as u64)),
                        };
                        match action {
                            Err(e) => state.bar.set_error(e),
                            Ok(a) => match batch::party(doc, &ids, a) {
                                Some(step) => out.groups.push(step),
                                None => out.flash.push(
                                    "Nothing to change: the selected characters already have that value."
                                        .into(),
                                ),
                            },
                        }
                    }
                }
                let avail = ui.available_width();
                let cols = (((avail + GAP) / (CARD_MIN + GAP)).floor() as usize).max(1);
                let card_w = ((avail - GAP * (cols - 1) as f32) / cols as f32).floor();
                for chunk in shown.chunks(cols) {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        for c in chunk {
                            let pick = batch.then_some(&mut state.selected);
                            card(ui, doc, names, c, card_w, pick, &mut out.edits);
                        }
                    });
                    ui.add_space(GAP);
                }
            });
        });
}

fn card(
    ui: &mut Ui,
    doc: &Document,
    names: &NameMap,
    c: &Character,
    width: f32,
    selected: Option<&mut HashSet<u32>>,
    edits: &mut Vec<EditCommand>,
) {
    let p = &*palette(ui.ctx());
    let Some(base) = doc.pointer_for(Address::Character(c.id)) else {
        return;
    };
    let who = c.name.clone();
    // Modified fields get the amber bar in the card's left margin.
    let bar_x = std::cell::Cell::new(0.0_f32);
    let bar = |ui: &Ui, r: egui::Rect| {
        let x = bar_x.get();
        cells::modified_bar(
            ui,
            egui::Rect::from_min_max(egui::pos2(x, r.top()), egui::pos2(x + 3.0, r.bottom())),
        );
    };
    let field = |ui: &mut Ui,
                 edits: &mut Vec<EditCommand>,
                 key: &str,
                 label: &str,
                 display: String,
                 style: CellStyle,
                 parse: &dyn Fn(&str) -> Result<Value, String>| {
        let ptr = format!("{base}/{key}");
        let name = format!("{who}, {label}");
        let modified = doc.differs(&ptr);
        let out = cells::cell(
            ui,
            Id::unique(("char", c.id, key)),
            &display,
            style,
            &name,
            parse,
        );
        if modified {
            bar(ui, out.response.rect);
        }
        if let Some(v) = out.committed {
            edits.extend(doc.command(&ptr, v, &name));
        }
        out.error
    };

    egui::Frame::new()
        .fill(p.raised)
        .corner_radius(8)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(width - 28.0);
            bar_x.set(ui.max_rect().left() - 10.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let mut errors: Vec<String> = Vec::new();

                // Name, then class and id.
                ui.horizontal(|ui| {
                    if let Some(selected) = selected {
                        if batch_bar::checkbox(ui, selected.contains(&c.id), &who)
                            && !selected.remove(&c.id)
                        {
                            selected.insert(c.id);
                        }
                    }
                    let name_w = (ui.available_width() - 110.0).clamp(120.0, 260.0);
                    errors.extend(field(
                        ui,
                        edits,
                        "name",
                        "Name",
                        c.name.clone(),
                        CellStyle::text(name_w).framed(),
                        &|t| {
                            if t.is_empty() {
                                Err("Enter a name.".into())
                            } else {
                                Ok(Value::String(t.to_string()))
                            }
                        },
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("#{}", c.id))
                                .text_style(role::numeric_meta())
                                .color(p.text_secondary),
                        );
                        if let Some(class) = &c.class_name {
                            ui.add(egui::Label::new(widgets::meta(p, class.as_str())).truncate());
                        }
                    });
                });

                ui.horizontal(|ui| {
                    ui.label(widgets::label(p, "Level"));
                    errors.extend(field(
                        ui,
                        edits,
                        "level",
                        "Level",
                        c.level.to_string(),
                        CellStyle::number(64.0).framed(),
                        &|t| cells::parse_int(t, 1, 9999),
                    ));
                    ui.add_space(12.0);
                    ui.label(widgets::label(p, "EXP"));
                    errors.extend(field(
                        ui,
                        edits,
                        "exp",
                        "EXP",
                        c.exp.to_string(),
                        CellStyle::number(110.0).framed(),
                        &|t| cells::parse_int(t, 0, 999_999_999_999),
                    ));
                });

                // Stats: label and value pairs in columns.
                if !c.stats.is_empty() {
                    ui.add_space(2.0);
                    ui.label(widgets::label(p, "Stats"));
                    let (label_w, field_w, gap) = (56.0, 72.0, 14.0);
                    // Label, field and the gap, each followed by item spacing.
                    let spacing = ui.spacing().item_spacing.x;
                    let pair = label_w + field_w + gap + 3.0 * spacing;
                    let per_row = ((ui.available_width() + gap + spacing) / pair)
                        .floor()
                        .clamp(1.0, 4.0) as usize;
                    for (row_i, row) in c.stats.chunks(per_row).enumerate() {
                        ui.horizontal(|ui| {
                            for (j, stat) in row.iter().enumerate() {
                                let i = row_i * per_row + j;
                                if j > 0 {
                                    ui.add_space(gap);
                                }
                                ui.allocate_ui_with_layout(
                                    egui::vec2(label_w, 26.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_min_width(label_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&stat.label).color(p.text_secondary),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                                let key = format!("stats/{i}/current");
                                errors.extend(field(
                                    ui,
                                    edits,
                                    &key,
                                    &stat.label,
                                    cells::number_text(stat.current),
                                    CellStyle::number(field_w).framed(),
                                    &cells::parse_float,
                                ));
                            }
                        });
                    }
                }

                // Equipment.
                if !c.equipment.is_empty() {
                    ui.add_space(2.0);
                    ui.label(widgets::label(p, "Equipment"));
                    egui::Grid::new(("equip", c.id))
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            for (i, slot) in c.equipment.iter().enumerate() {
                                ui.label(RichText::new(&slot.slot_name).color(p.text_secondary));
                                let ptr = format!("{base}/equipment/{i}/item_id");
                                let label = format!("{who}, {}", slot.slot_name);
                                let list = match slot.data_class.as_str() {
                                    "weapon" => &names.weapons,
                                    _ => &names.armors,
                                };
                                let modified = doc.differs(&ptr);
                                let r = if list.is_empty() {
                                    let out = cells::cell(
                                        ui,
                                        Id::unique(("equip", c.id, i)),
                                        &slot.item_id.unwrap_or(0).to_string(),
                                        CellStyle::number(80.0).framed(),
                                        &format!("{label} item number, 0 for none"),
                                        &|t| cells::parse_int(t, 0, 99_999),
                                    );
                                    if let Some(v) = out.committed {
                                        let v = if v == 0 { Value::Null } else { v };
                                        edits.extend(doc.command(&ptr, v, &label));
                                    }
                                    out.response
                                } else {
                                    equipment_combo(
                                        ui,
                                        (c.id, i),
                                        list,
                                        slot.item_id,
                                        &label,
                                        |new| {
                                            let v = new.map(Value::from).unwrap_or(Value::Null);
                                            edits.extend(doc.command(&ptr, v, &label));
                                        },
                                    )
                                };
                                if modified {
                                    bar(ui, r.rect);
                                }
                                ui.end_row();
                            }
                        });
                }

                if !c.skills.is_empty() {
                    egui::CollapsingHeader::new(
                        RichText::new(format!("Skills ({})", c.skills.len())).color(p.text),
                    )
                    .id_salt(("skills", c.id))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for skill in &c.skills {
                            ui.label(RichText::new(&skill.name).color(p.text));
                        }
                    });
                }

                for e in errors {
                    ui.label(RichText::new(e).color(p.danger));
                }
            });
        });
}

fn equipment_combo(
    ui: &mut Ui,
    salt: (u32, usize),
    list: &HashMap<u32, String>,
    current: Option<u32>,
    label: &str,
    mut on_change: impl FnMut(Option<u32>),
) -> egui::Response {
    let mut entries: Vec<(&u32, &String)> = list.iter().collect();
    entries.sort_by_key(|(id, _)| **id);
    let selected = match current {
        None => "None".to_string(),
        Some(id) => list.get(&id).cloned().unwrap_or_else(|| format!("#{id}")),
    };
    let mut choice = current;
    let r = egui::ComboBox::from_id_salt(("equip_combo", salt))
        .selected_text(selected)
        .width(190.0)
        .height(320.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut choice, None, "None");
            for (id, name) in entries {
                ui.selectable_value(&mut choice, Some(*id), name.as_str());
            }
        });
    if choice != current {
        on_change(choice);
    }
    r.response.accessible_name(label.to_string())
}
