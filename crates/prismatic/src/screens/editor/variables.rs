//! Variables: a group filter, "Show unnamed" and one table of values edited
//! as JSON (see [`cells::parse_variable`]). Text that isn't a value stays in
//! its cell with the reason under it.

use super::batch_bar::{self, BarState, BatchAction};
use super::cells::{self, Cached, CellStyle};
use super::sheet::{self, Edit, Input};
use super::Out;
use crate::editor::batch;
use crate::editor::model::{Address, Document};
use crate::theme::palette;
use crate::widgets;
use egui::{Align, Id, Layout, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use prismatic_core::engines::types::Variable;
use std::collections::HashSet;

const MAX_WIDTH: f32 = 760.0;
/// A row that explains why its value was refused.
const ERROR_ROW_H: f32 = 76.0;

pub struct State {
    group: Option<String>,
    show_unnamed: bool,
    /// Variables holding text that isn't a value; their rows are taller, to
    /// say why.
    errors: HashSet<u32>,
    /// Batch selection by variable id.
    selected: HashSet<u32>,
    bar: BarState,
    /// The group names, by document revision.
    groups: Cached<u64, Vec<String>>,
    /// Positions of the variables that pass the filters.
    shown: Cached<Filters, Vec<usize>>,
}

/// What decides which variables are listed.
#[derive(PartialEq)]
struct Filters {
    revision: u64,
    show_unnamed: bool,
    group: Option<String>,
    /// Trimmed and in lower case.
    query: String,
}

impl Default for State {
    fn default() -> Self {
        Self {
            group: None,
            show_unnamed: true,
            errors: HashSet::new(),
            selected: HashSet::new(),
            bar: BarState::default(),
            groups: Cached::default(),
            shown: Cached::default(),
        }
    }
}

const ACTIONS: [BatchAction; 2] = [
    BatchAction::with_value("Set value", "Value"),
    BatchAction::plain("Reset to 0"),
];

/// The name a variable goes by in labels.
pub fn display_name(v: &Variable) -> String {
    match v.name.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => format!("Variable {} {n}", v.id),
        None => format!("Variable {}", v.id),
    }
}

/// The 1.x filter: unnamed toggle, group, then a search over id, name
/// and the value's JSON text. `query` is trimmed and in lower case.
pub fn matches(v: &Variable, show_unnamed: bool, group: Option<&str>, query: &str) -> bool {
    if !show_unnamed && v.name.as_deref().is_none_or(str::is_empty) {
        return false;
    }
    if let Some(g) = group {
        if v.group.as_deref() != Some(g) {
            return false;
        }
    }
    query.is_empty()
        || v.id.to_string().contains(query)
        || v.name
            .as_deref()
            .is_some_and(|n| n.to_lowercase().contains(query))
        || v.value.to_string().to_lowercase().contains(query)
}

pub fn ui(
    ui: &mut Ui,
    doc: &Document,
    state: &mut State,
    query: &str,
    toggle: bool,
    note: Option<&str>,
    out: &mut Out,
) {
    let p = palette(ui.ctx());
    let Some(vars) = doc.data().variables.as_ref() else {
        return;
    };
    let editable = doc.scope().sections;
    let groups = state.groups.get(doc.revision(), |_| {
        let mut names: Vec<&str> = vars.iter().filter_map(|v| v.group.as_deref()).collect();
        names.sort_unstable();
        names.dedup();
        names.into_iter().map(str::to_string).collect()
    });
    if state.group.as_ref().is_some_and(|g| !groups.contains(g)) {
        state.group = None;
    }
    let filters = Filters {
        revision: doc.revision(),
        show_unnamed: state.show_unnamed,
        group: state.group.clone(),
        query: query.trim().to_lowercase(),
    };
    let shown = state.shown.get(filters, |f| {
        (0..vars.len())
            .filter(|&i| matches(&vars[i], f.show_unnamed, f.group.as_deref(), &f.query))
            .collect()
    });
    let shown: Vec<&Variable> = shown.iter().map(|&i| &vars[i]).collect();
    if toggle && editable {
        batch_bar::toggle_all(&mut state.selected, shown.iter().map(|v| v.id));
    }

    let bar = sheet::heading(ui, "Variables", |ui| {
        if groups.len() > 1 || (groups.len() == 1 && vars.iter().any(|v| v.group.is_none())) {
            let current = state.group.clone().unwrap_or_else(|| "All groups".into());
            egui::ComboBox::from_id_salt("variable_group")
                .selected_text(current)
                .width(150.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.group, None, "All groups");
                    for g in groups.iter() {
                        ui.selectable_value(&mut state.group, Some(g.clone()), g);
                    }
                })
                .response
                .accessible_name("Group");
            ui.add_space(8.0);
        }
        widgets::checkbox(ui, &mut state.show_unnamed, "Show unnamed");
        if shown.len() < vars.len() {
            ui.add_space(8.0);
            cells::count_label(ui, shown.len(), vars.len());
        }
        ui.add_space(8.0);
        let visible = batch_bar::selected_among(&state.selected, shown.iter().map(|v| v.id));
        batch_bar::bar(
            ui,
            "variables",
            &mut state.bar,
            batch_bar::Counts {
                selected: state.selected.len(),
                hidden: state.selected.len() - visible,
            },
            &ACTIONS,
            ("variable", "variables"),
        )
    });
    if bar.clear {
        state.selected.clear();
    }
    if let Some((action, value)) = bar.apply {
        let mut ids: Vec<u32> = state.selected.iter().copied().collect();
        ids.sort_unstable();
        // Like 1.x: a number if it reads as one, else JSON, else text.
        let value = match action {
            0 => crate::editor::rawtree::parse_edit(&value),
            _ => serde_json::json!(0),
        };
        match batch::set_variables(doc, &ids, value) {
            Some(step) => out.groups.push(step),
            None => out
                .flash
                .push("Nothing to change: the selected variables already have that value.".into()),
        }
    }
    if !editable {
        cells::note(
            ui,
            "Prismatic can't write edits to these variables, so they're shown read-only.",
        );
    } else if let Some(note) = note {
        cells::note(ui, note);
    }

    if vars.is_empty() {
        ui.label(RichText::new("No variables in this save.").color(p.text_secondary));
        return;
    }
    if shown.is_empty() {
        if query.trim().is_empty() {
            ui.label(RichText::new("No variables match these filters.").color(p.text_secondary));
        } else {
            out.clear_search = cells::no_matches(ui, "variables", query.trim());
        }
        return;
    }

    let ctx = ui.ctx().clone();
    state
        .errors
        .retain(|id| cells::has_error(&ctx, cell_id(*id)));
    let errors = &mut state.errors;
    let selected = &mut state.selected;
    let edits = &mut out.edits;
    sheet::table(ui, MAX_WIDTH, |ui| {
        let value_w = (ui.available_width() * 0.42).max(160.0);
        let mut table = TableBuilder::new(ui)
            .id_salt("variables")
            .striped(false)
            .auto_shrink([false, true])
            .cell_layout(Layout::left_to_right(Align::Center));
        // Checkboxes only where there is something to change.
        if editable {
            table = table.column(Column::exact(46.0));
        }
        table
            .column(Column::exact(70.0))
            .column(Column::remainder().at_least(100.0).clip(true))
            .column(Column::exact(value_w))
            .header(sheet::HEAD_H, |mut h| {
                if editable {
                    h.col(|ui| {
                        let all = batch_bar::all_selected(selected, shown.iter().map(|v| v.id));
                        if sheet::check_cell(ui, &p, all, "Select all variables shown") {
                            for v in &shown {
                                if all {
                                    selected.remove(&v.id);
                                } else {
                                    selected.insert(v.id);
                                }
                            }
                        }
                    });
                }
                h.col(|ui| sheet::head(ui, &p, "ID", true));
                h.col(|ui| sheet::head(ui, &p, "Name", false));
                h.col(|ui| sheet::head(ui, &p, "Value", false));
            })
            .body(|body| {
                let tall: Vec<bool> = if errors.is_empty() {
                    Vec::new()
                } else {
                    shown.iter().map(|v| errors.contains(&v.id)).collect()
                };
                let mut add_row = |mut row: egui_extras::TableRow<'_, '_>| {
                    let v = shown[row.index()];
                    let on = selected.contains(&v.id);
                    row.set_selected(on);
                    let label = display_name(v);
                    if editable {
                        row.col(|ui| {
                            if sheet::check_cell(ui, &p, on, &format!("Select {label}"))
                                && !selected.remove(&v.id)
                            {
                                selected.insert(v.id);
                            }
                        });
                    }
                    row.col(|ui| sheet::id_cell(ui, &p, v.id));
                    row.col(|ui| {
                        sheet::name_cell(ui, &p, v.name.as_deref());
                    });
                    row.col(|ui| {
                        let rect = ui.max_rect();
                        sheet::bottom_line(ui, &p, rect);
                        sheet::left_line(ui, &p, rect);
                        let Some(ptr) = doc
                            .pointer_for(Address::Variable(v.id))
                            .map(|ptr| format!("{ptr}/value"))
                        else {
                            return;
                        };
                        let edit = Edit {
                            id: cell_id(v.id),
                            pointer: &ptr,
                            display: &cells::value_text(&v.value),
                            name: &label,
                            label: &label,
                            style: CellStyle::json(0.0),
                            input: Input::Variable,
                        };
                        if !editable {
                            sheet::read_only_cell(ui, rect, &edit);
                            return;
                        }
                        let cell = sheet::edit_cell(ui, rect, doc, &edit);
                        if cell.error.is_some() && errors.insert(v.id) {
                            ui.ctx().request_repaint();
                        }
                        edits.extend(cell.committed);
                    });
                };
                // Rows are one height unless some explain an error.
                if tall.is_empty() {
                    body.rows(sheet::ROW_H, shown.len(), &mut add_row);
                } else {
                    let heights = tall
                        .into_iter()
                        .map(|t| if t { ERROR_ROW_H } else { sheet::ROW_H });
                    body.heterogeneous_rows(heights, &mut add_row);
                }
            });
    });
}

fn cell_id(id: u32) -> Id {
    Id::unique(("var", id))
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
