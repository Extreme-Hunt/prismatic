//! Switches: search, an All / ON / OFF filter, and toggles that say ON or
//! OFF in words.

use super::batch_bar::{self, BarState, BatchAction};
use super::cells;
use super::Out;
use crate::editor::batch::{self, SwitchAction};
use crate::editor::model::{Address, Document};
use crate::fonts::role;
use crate::theme::{palette, Palette};
use crate::widgets;
use egui::{Align, Layout, Response, RichText, Sense, Ui, WidgetInfo};
use egui_extras::{Column, TableBuilder};
use prismatic_core::engines::types::Switch;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    On,
    Off,
}

#[derive(Default)]
pub struct State {
    filter: Filter,
    /// Batch selection by switch id.
    selected: HashSet<u32>,
    bar: BarState,
}

const ACTIONS: [BatchAction; 3] = [
    BatchAction::plain("Turn all ON"),
    BatchAction::plain("Turn all OFF"),
    BatchAction::plain("Toggle selected"),
];

pub fn display_name(s: &Switch) -> String {
    match s.name.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => format!("Switch {} {n}", s.id),
        None => format!("Switch {}", s.id),
    }
}

pub fn matches(s: &Switch, filter: Filter, query: &str) -> bool {
    let state_ok = match filter {
        Filter::All => true,
        Filter::On => s.value,
        Filter::Off => !s.value,
    };
    let q = query.trim().to_lowercase();
    state_ok
        && (q.is_empty()
            || s.id.to_string().contains(&q)
            || s.name
                .as_deref()
                .is_some_and(|n| n.to_lowercase().contains(&q)))
}

pub fn ui(ui: &mut Ui, doc: &Document, state: &mut State, query: &str, batch: bool, out: &mut Out) {
    let p = palette(ui.ctx());
    let Some(switches) = doc.data().switches.as_ref() else {
        return;
    };
    let editable = doc.scope().sections;
    let shown: Vec<&Switch> = switches
        .iter()
        .filter(|s| matches(s, state.filter, query))
        .collect();
    let on = switches.iter().filter(|s| s.value).count();

    ui.horizontal(|ui| {
        for (f, label, n) in [
            (Filter::All, "All", switches.len()),
            (Filter::On, "ON", on),
            (Filter::Off, "OFF", switches.len() - on),
        ] {
            let r = ui.add(egui::Button::selectable(
                state.filter == f,
                (
                    RichText::new(label).color(if state.filter == f {
                        p.text
                    } else {
                        p.text_secondary
                    }),
                    RichText::new(cells::group(n as i64))
                        .text_style(role::numeric_meta())
                        .color(p.text_secondary),
                ),
            ));
            if r.accessible_name(format!("Show {label}, {n}")).clicked() {
                state.filter = f;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            cells::count_label(ui, shown.len(), switches.len());
        });
    });
    if !editable {
        cells::note(
            ui,
            "This engine doesn't save switch edits, so they're shown read-only.",
        );
    }
    ui.add_space(8.0);

    let batch = batch && editable && !switches.is_empty();
    if batch {
        let shown_ids: HashSet<u32> = shown.iter().map(|s| s.id).collect();
        let hidden = state
            .selected
            .iter()
            .filter(|id| !shown_ids.contains(id))
            .count();
        let r = batch_bar::bar(
            ui,
            "switches",
            &mut state.bar,
            batch_bar::Counts {
                selected: state.selected.len(),
                hidden,
                shown: shown.len(),
            },
            &ACTIONS,
            ("switch", "switches"),
        );
        if r.select_shown {
            state.selected.extend(shown_ids.iter().copied());
        }
        if r.clear {
            state.selected.clear();
        }
        if let Some((action, _)) = r.apply {
            let mut ids: Vec<u32> = state.selected.iter().copied().collect();
            ids.sort_unstable();
            let action = match action {
                0 => SwitchAction::On,
                1 => SwitchAction::Off,
                _ => SwitchAction::Toggle,
            };
            match batch::switches(doc, &ids, action) {
                Some(step) => out.groups.push(step),
                None => out
                    .flash
                    .push("Nothing to change: the selected switches are already set.".into()),
            }
        }
    }

    if switches.is_empty() {
        ui.label(RichText::new("No switches in this save.").color(p.text_secondary));
        return;
    }
    if shown.is_empty() {
        if query.trim().is_empty() {
            ui.label(RichText::new("No switches match this filter.").color(p.text_secondary));
        } else {
            out.clear_search = cells::no_matches(ui, "switches", query.trim());
        }
        return;
    }

    let selected = &mut state.selected;
    let edits = &mut out.edits;
    ui.add_enabled_ui(editable, |ui| {
        let mut table = TableBuilder::new(ui)
            .id_salt("switches")
            .cell_layout(Layout::left_to_right(Align::Center));
        if batch {
            table = table.column(Column::exact(32.0));
        }
        table
            .column(Column::exact(64.0))
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(110.0))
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
                    ui.add_space(8.0);
                    ui.label(widgets::label(&p, "State"));
                });
            })
            .body(|body| {
                body.rows(34.0, shown.len(), |mut row| {
                    let s = shown[row.index()];
                    let pointer = doc
                        .pointer_for(Address::Switch(s.id))
                        .map(|ptr| format!("{ptr}/value"));
                    let modified = pointer.as_deref().is_some_and(|ptr| doc.differs(ptr));
                    if batch {
                        row.col(|ui| {
                            if modified {
                                cells::modified_bar(ui, ui.max_rect());
                            }
                            ui.add_space(8.0);
                            if batch_bar::checkbox(ui, selected.contains(&s.id), &display_name(s))
                                && !selected.remove(&s.id)
                            {
                                selected.insert(s.id);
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
                                RichText::new(s.id.to_string())
                                    .text_style(role::numeric())
                                    .color(p.text_secondary),
                            );
                        });
                    });
                    row.col(|ui| {
                        ui.add_space(8.0);
                        match s.name.as_deref().filter(|n| !n.is_empty()) {
                            Some(n) => {
                                ui.add(egui::Label::new(RichText::new(n).color(p.text)).truncate());
                            }
                            None => {
                                ui.label(RichText::new("No name").color(p.text_secondary));
                            }
                        }
                    });
                    row.col(|ui| {
                        ui.add_space(8.0);
                        let label = display_name(s);
                        if on_off(ui, &p, s.value, &label).clicked() {
                            if let Some(c) = pointer
                                .as_deref()
                                .and_then(|ptr| doc.command(ptr, Value::Bool(!s.value), &label))
                            {
                                edits.push(c);
                            }
                        }
                    });
                });
            });
    });
}

/// A switch track with the word ON or OFF next to it. Exposed as a
/// checkbox named after the switch.
pub fn on_off(ui: &mut Ui, p: &Palette, on: bool, name: &str) -> Response {
    let size = egui::vec2(78.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, enabled, on, name));
    if ui.is_rect_visible(rect) {
        let track = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.center().y - 9.0),
            egui::vec2(32.0, 18.0),
        );
        let hovered = response.hovered() && enabled;
        let (fill, knob, stroke) = if on {
            (p.accent, p.on_accent, egui::Stroke::NONE)
        } else {
            (
                if hovered {
                    p.hover
                } else {
                    egui::Color32::TRANSPARENT
                },
                p.text_secondary,
                egui::Stroke::new(
                    1.0,
                    if hovered {
                        p.text_secondary
                    } else {
                        p.control_outline
                    },
                ),
            )
        };
        ui.painter()
            .rect(track, 9, fill, stroke, egui::StrokeKind::Inside);
        let x = if on {
            track.right() - 9.0
        } else {
            track.left() + 9.0
        };
        ui.painter()
            .circle_filled(egui::pos2(x, track.center().y), 6.0, knob);
        ui.painter().text(
            egui::pos2(track.right() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            if on { "ON" } else { "OFF" },
            egui::FontId::new(13.0, crate::fonts::semibold()),
            if on { p.text } else { p.text_secondary },
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_and_search() {
        let a = Switch {
            id: 3,
            name: Some("Bridge lowered".into()),
            value: true,
        };
        let b = Switch {
            id: 4,
            name: None,
            value: false,
        };
        assert!(matches(&a, Filter::On, ""));
        assert!(!matches(&b, Filter::On, ""));
        assert!(matches(&b, Filter::Off, "4"));
        assert!(matches(&a, Filter::All, "bridge"));
        assert_eq!(display_name(&a), "Switch 3 Bridge lowered");
    }
}
