//! Variables: search, a group filter, "Show unnamed", an "x of y" count,
//! and values edited as JSON (see [`cells::parse_variable`]).

use super::cells::{self, CellStyle};
use crate::editor::model::{Address, Document, EditCommand};
use crate::fonts::role;
use crate::theme::palette;
use crate::widgets;
use egui::{Align, Id, Layout, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use prismatic_core::engines::types::Variable;

pub struct State {
    group: Option<String>,
    show_unnamed: bool,
    /// The last invalid value typed, shown above the table.
    error: Option<(String, String)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            group: None,
            show_unnamed: true,
            error: None,
        }
    }
}

/// The name a variable goes by in labels.
pub fn display_name(v: &Variable) -> String {
    match v.name.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => format!("Variable {} {n}", v.id),
        None => format!("Variable {}", v.id),
    }
}

/// The 1.x filter: unnamed toggle, group, then a search over id, name
/// and the value's JSON text.
pub fn matches(v: &Variable, show_unnamed: bool, group: Option<&str>, query: &str) -> bool {
    if !show_unnamed && v.name.as_deref().is_none_or(str::is_empty) {
        return false;
    }
    if let Some(g) = group {
        if v.group.as_deref() != Some(g) {
            return false;
        }
    }
    let q = query.trim().to_lowercase();
    q.is_empty()
        || v.id.to_string().contains(&q)
        || v.name
            .as_deref()
            .is_some_and(|n| n.to_lowercase().contains(&q))
        || v.value.to_string().to_lowercase().contains(&q)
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
    let Some(vars) = doc.data().variables.as_ref() else {
        return;
    };
    let editable = doc.scope().sections;
    let mut groups: Vec<&str> = vars.iter().filter_map(|v| v.group.as_deref()).collect();
    groups.sort_unstable();
    groups.dedup();
    if state.group.as_deref().is_some_and(|g| !groups.contains(&g)) {
        state.group = None;
    }
    let shown: Vec<&Variable> = vars
        .iter()
        .filter(|v| matches(v, state.show_unnamed, state.group.as_deref(), query))
        .collect();

    ui.horizontal(|ui| {
        if groups.len() > 1 || (groups.len() == 1 && vars.iter().any(|v| v.group.is_none())) {
            let current = state.group.clone().unwrap_or_else(|| "All groups".into());
            egui::ComboBox::from_id_salt("variable_group")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.group, None, "All groups");
                    for g in &groups {
                        ui.selectable_value(&mut state.group, Some(g.to_string()), *g);
                    }
                });
        }
        ui.checkbox(&mut state.show_unnamed, "Show unnamed");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            cells::count_label(ui, shown.len(), vars.len());
        });
    });
    if !editable {
        cells::note(
            ui,
            "This engine doesn't save edits to these variables, so they're shown read-only.",
        );
    } else if let Some((who, e)) = &state.error {
        ui.label(RichText::new(format!("{who}: {e}")).color(p.danger));
    } else {
        cells::note(ui, "Values are JSON: 12, true, \"text\" or [1, 2]. Plain words are kept as text when the value is already text.");
    }
    ui.add_space(8.0);

    if vars.is_empty() {
        ui.label(RichText::new("No variables in this save.").color(p.text_secondary));
        return;
    }
    if shown.is_empty() {
        if query.trim().is_empty() {
            ui.label(RichText::new("No variables match these filters.").color(p.text_secondary));
        } else {
            *clear_search = cells::no_matches(ui, "variables", query.trim());
        }
        return;
    }

    let mut error = None;
    ui.add_enabled_ui(editable, |ui| {
        let value_w = (ui.available_width() * 0.42).clamp(160.0, 420.0);
        TableBuilder::new(ui)
            .id_salt("variables")
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(64.0))
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(value_w))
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
                    ui.add_space(6.0);
                    ui.label(widgets::label(&p, "Value"));
                });
            })
            .body(|body| {
                body.rows(34.0, shown.len(), |mut row| {
                    let v = shown[row.index()];
                    let pointer = doc
                        .pointer_for(Address::Variable(v.id))
                        .map(|ptr| format!("{ptr}/value"));
                    let modified = pointer.as_deref().is_some_and(|ptr| doc.differs(ptr));
                    row.col(|ui| {
                        if modified {
                            cells::modified_bar(ui, ui.max_rect());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(v.id.to_string())
                                    .text_style(role::numeric())
                                    .color(p.text_secondary),
                            );
                        });
                    });
                    row.col(|ui| {
                        ui.add_space(8.0);
                        match v.name.as_deref().filter(|n| !n.is_empty()) {
                            Some(n) => {
                                ui.add(egui::Label::new(RichText::new(n).color(p.text)).truncate());
                            }
                            None => {
                                ui.label(RichText::new("No name").color(p.text_secondary));
                            }
                        }
                    });
                    row.col(|ui| {
                        let Some(ptr) = &pointer else {
                            return;
                        };
                        let label = display_name(v);
                        let current = v.value.clone();
                        let out = cells::cell(
                            ui,
                            Id::unique(("var", v.id)),
                            &cells::value_text(&v.value),
                            CellStyle::json(value_w - 8.0),
                            &label,
                            &|t| cells::parse_variable(t, &current),
                        );
                        if let Some(e) = out.error {
                            error = Some((label.clone(), e));
                        }
                        if let Some(new) = out.committed {
                            if let Some(c) = doc.command(ptr, new, &label) {
                                edits.push(c);
                            }
                        }
                    });
                });
            });
    });
    state.error = error;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn var(id: u32, name: Option<&str>, value: serde_json::Value, group: Option<&str>) -> Variable {
        Variable {
            id,
            name: name.map(String::from),
            value,
            group: group.map(String::from),
        }
    }

    #[test]
    fn filters_combine_like_1x() {
        let a = var(1, Some("Door opened"), json!(0), Some("Global"));
        let b = var(12, None, json!("hello"), None);
        assert!(matches(&a, true, None, ""));
        assert!(!matches(&b, false, None, ""), "unnamed hidden");
        assert!(matches(&a, true, Some("Global"), ""));
        assert!(!matches(&b, true, Some("Global"), ""));
        assert!(matches(&a, true, None, "door"));
        assert!(matches(&b, true, None, "12"));
        assert!(matches(&b, true, None, "hello"), "searches the value");
        assert_eq!(display_name(&a), "Variable 1 Door opened");
        assert_eq!(display_name(&b), "Variable 12");
    }
}
