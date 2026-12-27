//! Switches: search, an All / ON / OFF filter, and toggles that say ON or
//! OFF in words.

use super::batch_bar::{self, BarState, BatchAction};
use super::cells::{self, Cached, CellStyle};
use super::sheet::{self, Edit, Input};
use super::Out;
use crate::editor::batch::{self, SwitchAction};
use crate::editor::model::{Address, Document};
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

const MAX_WIDTH: f32 = 640.0;

#[derive(Default)]
pub struct State {
    filter: Filter,
    /// Batch selection by switch id.
    selected: HashSet<u32>,
    bar: BarState,
    /// Positions of the switches shown, by document revision, filter and
    /// query (trimmed, in lower case).
    shown: Cached<(u64, Filter, String), Vec<usize>>,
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

/// `query` is trimmed and in lower case.
pub fn matches(s: &Switch, filter: Filter, query: &str) -> bool {
    let state_ok = match filter {
        Filter::All => true,
        Filter::On => s.value,
        Filter::Off => !s.value,
    };
    state_ok
        && (query.is_empty()
            || s.id.to_string().contains(query)
            || s.name
                .as_deref()
                .is_some_and(|n| n.to_lowercase().contains(query)))
}

pub fn ui(
    ui: &mut Ui,
    doc: &Document,
    state: &mut State,
    query: &str,
    toggle: bool,
    out: &mut Out,
) {
    let p = palette(ui.ctx());
    let Some(switches) = doc.data().switches.as_ref() else {
        return;
    };
    let editable = doc.scope().sections;
    let key = (doc.revision(), state.filter, query.trim().to_lowercase());
    let shown = state.shown.get(key, |(_, filter, q)| {
        (0..switches.len())
            .filter(|&i| matches(&switches[i], *filter, q))
            .collect()
    });
    let shown: Vec<&Switch> = shown.iter().map(|&i| &switches[i]).collect();
    let on = switches.iter().filter(|s| s.value).count();
    if toggle && editable {
        batch_bar::toggle_all(&mut state.selected, shown.iter().map(|s| s.id));
    }

    let bar = sheet::heading(ui, "Switches", |ui| {
        let options = [
            (Filter::All, "All", switches.len()),
            (Filter::On, "ON", on),
            (Filter::Off, "OFF", switches.len() - on),
        ];
        let texts = options.map(|(_, label, n)| {
            let n = cells::group(n as i64);
            (format!("{label} {n}"), format!("Show {label}, {n}"))
        });
        let texts: Vec<(&str, &str)> = texts
            .iter()
            .map(|(text, name)| (text.as_str(), name.as_str()))
            .collect();
        let current = options
            .iter()
            .position(|(f, _, _)| *f == state.filter)
            .unwrap_or(0);
        if let Some(i) = widgets::segmented(ui, &texts, current) {
            state.filter = options[i].0;
        }
        if !query.trim().is_empty() {
            ui.add_space(8.0);
            cells::count_label(ui, shown.len(), switches.len());
        }
        ui.add_space(8.0);
        let visible = batch_bar::selected_among(&state.selected, shown.iter().map(|s| s.id));
        batch_bar::bar(
            ui,
            "switches",
            &mut state.bar,
            batch_bar::Counts {
                selected: state.selected.len(),
                hidden: state.selected.len() - visible,
            },
            &ACTIONS,
            ("switch", "switches"),
        )
    });
    if bar.clear {
        state.selected.clear();
    }
    if let Some((action, _)) = bar.apply {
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
    if !editable {
        cells::note(
            ui,
            "This engine doesn't save switch edits, so they're shown read-only.",
        );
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
    sheet::table(ui, MAX_WIDTH, |ui| {
        let mut table = TableBuilder::new(ui)
            .id_salt("switches")
            .striped(false)
            .auto_shrink([false, true])
            .cell_layout(Layout::left_to_right(Align::Center));
        // Checkboxes only where there is something to change.
        if editable {
            table = table.column(Column::exact(44.0));
        }
        table
            .column(Column::exact(72.0))
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(160.0))
            .header(sheet::HEAD_H, |mut h| {
                if editable {
                    h.col(|ui| {
                        let all = batch_bar::all_selected(selected, shown.iter().map(|s| s.id));
                        if sheet::check_cell(ui, &p, all, "Select all switches shown") {
                            for s in &shown {
                                if all {
                                    selected.remove(&s.id);
                                } else {
                                    selected.insert(s.id);
                                }
                            }
                        }
                    });
                }
                h.col(|ui| sheet::head(ui, &p, "ID", true));
                h.col(|ui| sheet::head(ui, &p, "Name", false));
                h.col(|ui| sheet::head(ui, &p, "State", false));
            })
            .body(|body| {
                body.rows(sheet::ROW_H, shown.len(), |mut row| {
                    let s = shown[row.index()];
                    let picked = selected.contains(&s.id);
                    row.set_selected(picked);
                    let label = display_name(s);
                    if editable {
                        row.col(|ui| {
                            if sheet::check_cell(ui, &p, picked, &format!("Select {label}"))
                                && !selected.remove(&s.id)
                            {
                                selected.insert(s.id);
                            }
                        });
                    }
                    row.col(|ui| sheet::id_cell(ui, &p, s.id));
                    row.col(|ui| {
                        sheet::name_cell(ui, &p, s.name.as_deref());
                    });
                    row.col(|ui| {
                        let rect = ui.max_rect();
                        let Some(ptr) = doc
                            .pointer_for(Address::Switch(s.id))
                            .map(|ptr| format!("{ptr}/value"))
                        else {
                            return;
                        };
                        let changed = doc.differs(&ptr);
                        if changed {
                            ui.painter().rect_filled(rect, 0, p.modified_tint);
                        }
                        sheet::bottom_line(ui, &p, rect);
                        sheet::left_line(ui, &p, rect);
                        if !editable {
                            let edit = Edit {
                                id: egui::Id::unique(("switch", s.id)),
                                pointer: &ptr,
                                display: if s.value { "ON" } else { "OFF" },
                                name: &label,
                                label: &label,
                                style: CellStyle::text(0.0),
                                input: Input::Variable,
                            };
                            sheet::read_only_cell(ui, rect, &edit);
                            return;
                        }
                        ui.add_space(12.0);
                        if on_off(ui, &p, s.value, &label).clicked() {
                            edits.extend(doc.command(&ptr, Value::Bool(!s.value), &label));
                        }
                        if changed {
                            let was = if s.value { "was OFF" } else { "was ON" };
                            ui.label(RichText::new(was).monospace().color(p.modified));
                        }
                    });
                });
            });
    });
}

/// A switch track with the word ON or OFF next to it. Exposed as a
/// checkbox named after the switch.
pub fn on_off(ui: &mut Ui, p: &Palette, on: bool, name: &str) -> Response {
    let size = egui::vec2(74.0, 26.0);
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
            egui::FontId::new(14.0, crate::fonts::semibold()),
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
