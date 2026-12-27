//! The Raw tab: the save's raw value as a tree.
//!
//! - Rows come from [`rawtree::flatten`] (only expanded nodes are walked)
//!   and are drawn with `ScrollArea::show_rows`, so only the rows on screen
//!   are laid out, however large the save.
//! - Search uses the editor's search field. After the search-debounce
//!   preference it runs on a background thread over a snapshot of the raw
//!   value; the result expands the ancestors of every match and the tree
//!   then lists only matches and their ancestors. The header shows the
//!   count with Previous / Next (also F3 / Shift+F3).
//! - The tree is one keyboard stop with a cursor row: Up/Down move,
//!   Right expands (or goes to the first child), Left collapses (or goes to
//!   the parent), Home/End/Page Up/Page Down jump, Enter edits a value or
//!   opens a node, Esc cancels an edit, Ctrl+C copies the value and
//!   Ctrl+Shift+C its path. The same commands are in each row's context
//!   menu.
//! - An edit is read as JSON, else kept as text (1.x's JsonNode), and goes
//!   through `Document::apply`, so it is listed in the bottom bar.

use super::cells;
use crate::editor::humanize::humanize_path;
use crate::editor::model::{Document, EditCommand};
use crate::editor::rawtree::{self, Filters, Kind, Row, SearchResult};
use crate::fonts::role;
use crate::keymap::CTRL;
use crate::tasks::{self, Task};
use crate::theme::{palette, Palette};
use crate::widgets;
use egui::{
    Align2, Color32, EventFilter, FontId, Id, Key, Modifiers, Rect, RichText, Sense, Ui, WidgetInfo,
};
use egui_phosphor::regular as icon;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

const BASE: &str = "/raw";
const ROW_H: f32 = 29.0;
const INDENT: f32 = 24.0;
const MAX_WIDTH: f32 = 900.0;
/// Expand all opens levels while the tree stays at or under this many rows.
pub const EXPAND_ALL_MAX_ROWS: usize = 100_000;

/// What the tab hands back to the editor.
#[derive(Default)]
pub struct Output {
    pub edits: Vec<EditCommand>,
    pub flash: Option<String>,
}

struct Running {
    query: String,
    key: (u64, Filters),
    task: Task<SearchResult>,
}

pub struct State {
    expanded: HashSet<String>,
    cursor: Option<String>,
    /// The node being edited and its text.
    editing: Option<(String, String)>,
    focus_edit: bool,
    focus_tree: bool,
    filters: Filters,
    /// The search text as typed, and when it last changed.
    typed: String,
    typed_at: f64,
    running: Option<Running>,
    result: Option<(SearchResult, (u64, Filters))>,
    /// Bumped whenever the visible rows may change for a reason other than
    /// the document revision.
    generation: u64,
    rows: Vec<Row>,
    rows_key: Option<(u64, u64)>,
    changed: HashSet<String>,
    changed_rev: Option<u64>,
    snapshot: Option<(u64, Arc<Value>)>,
    scroll_to: Option<ScrollTo>,
    offset: f32,
    view_h: f32,
}

#[derive(Clone, Copy)]
enum ScrollTo {
    /// Just enough to show the cursor.
    Reveal,
    /// Put the cursor in the middle (a search match).
    Center,
}

impl State {
    /// `renpy` turns the Ren'Py filters on, as 1.x did.
    pub fn new(renpy: bool) -> Self {
        Self {
            expanded: HashSet::new(),
            cursor: None,
            editing: None,
            focus_edit: false,
            focus_tree: false,
            filters: Filters {
                hide_renpy_dialogs: renpy,
                hide_renpy_vars: renpy,
            },
            typed: String::new(),
            typed_at: 0.0,
            running: None,
            result: None,
            generation: 0,
            rows: Vec::new(),
            rows_key: None,
            changed: HashSet::new(),
            changed_rev: None,
            snapshot: None,
            scroll_to: None,
            offset: 0.0,
            view_h: 400.0,
        }
    }

    /// The rows as last drawn (for tests and measurements).
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn matches(&self) -> usize {
        self.result.as_ref().map_or(0, |(r, _)| r.matches.len())
    }

    pub fn is_searching(&self) -> bool {
        self.running.is_some()
    }

    fn touch(&mut self) {
        self.generation += 1;
    }

    fn raw_snapshot(&mut self, doc: &Document) -> Arc<Value> {
        let rev = doc.revision();
        match &self.snapshot {
            Some((r, v)) if *r == rev => Arc::clone(v),
            _ => {
                let v = Arc::new(doc.get(BASE).cloned().unwrap_or(Value::Null));
                self.snapshot = Some((rev, Arc::clone(&v)));
                v
            }
        }
    }

    fn active_result(&self) -> Option<&SearchResult> {
        self.result
            .as_ref()
            .map(|(r, _)| r)
            .filter(|r| !r.query.is_empty() && r.query == self.typed)
    }

    /// Start, finish or drop the background search.
    fn update_search(&mut self, ui: &Ui, doc: &Document, query: &str, debounce: f64) {
        let now = ui.input(|i| i.time);
        let q = query.trim();
        if q != self.typed {
            self.typed = q.to_string();
            self.typed_at = now;
            self.touch();
        }
        if let Some(running) = &mut self.running {
            if let Some(result) = running.task.poll().result {
                let key = running.key;
                self.running = None;
                let first = result.matches.first().cloned();
                self.expanded.extend(result.ancestors().cloned());
                self.result = Some((result, key));
                if self.cursor.is_none() || first.is_some() {
                    self.cursor = first;
                    self.scroll_to = Some(ScrollTo::Center);
                }
                self.touch();
            } else if running.task.is_finished() {
                self.running = None;
            }
        }
        if self.typed.is_empty() {
            if self.result.take().is_some() || self.running.take().is_some() {
                self.touch();
            }
            return;
        }
        let key = (doc.revision(), self.filters);
        let have = |q: &str, k: (u64, Filters)| q == self.typed && k == key;
        let current = self
            .running
            .as_ref()
            .map(|r| have(&r.query, r.key))
            .or_else(|| self.result.as_ref().map(|(r, k)| have(&r.query, *k)))
            .unwrap_or(false);
        if current {
            return;
        }
        // A new query waits for the debounce; a changed document or filter
        // with the same query searches again at once.
        let same_query = self
            .result
            .as_ref()
            .is_some_and(|(r, _)| r.query == self.typed);
        let wait = debounce - (now - self.typed_at);
        if !same_query && wait > 0.0 {
            ui.ctx().request_repaint_after_secs(wait as f32);
            return;
        }
        let snapshot = self.raw_snapshot(doc);
        let q = self.typed.clone();
        let filters = self.filters;
        let task = tasks::spawn(ui.ctx(), "raw-search", move |tcx| {
            rawtree::search(&snapshot, BASE, &q, &filters, &|| tcx.is_cancelled())
        });
        self.running = Some(Running {
            query: self.typed.clone(),
            key,
            task,
        });
    }

    fn refresh(&mut self, doc: &Document) {
        let key = (doc.revision(), self.generation);
        if self.rows_key != Some(key) {
            let root = doc.get(BASE).unwrap_or(&Value::Null);
            let result = self.active_result().cloned();
            self.rows =
                rawtree::flatten(root, BASE, &self.expanded, result.as_ref(), &self.filters);
            self.rows_key = Some(key);
        }
        if self.changed_rev != Some(doc.revision()) {
            self.changed = if doc.pending_count() == 0 {
                HashSet::new()
            } else {
                rawtree::changed_pointers(doc.original(BASE), doc.get(BASE), BASE)
            };
            self.changed_rev = Some(doc.revision());
        }
    }

    fn cursor_index(&self) -> Option<usize> {
        let c = self.cursor.as_deref()?;
        self.rows.iter().position(|r| r.pointer == c)
    }

    fn set_cursor(&mut self, i: usize) {
        if let Some(r) = self.rows.get(i) {
            self.cursor = Some(r.pointer.clone());
            self.scroll_to = Some(ScrollTo::Reveal);
        }
    }

    fn toggle(&mut self, pointer: &str) {
        if !self.expanded.remove(pointer) {
            self.expanded.insert(pointer.to_string());
        }
        self.touch();
    }

    /// Expand every ancestor of `pointer` so its row is listed.
    fn reveal(&mut self, pointer: &str) {
        let mut p = pointer;
        while let Some((parent, _)) = p.rsplit_once('/') {
            if parent.len() <= BASE.len() {
                break;
            }
            self.expanded.insert(parent.to_string());
            p = parent;
        }
        self.touch();
    }

    fn go_to_match(&mut self, forward: bool) {
        let Some(result) = self.active_result() else {
            return;
        };
        let Some(i) = rawtree::next_match(&result.matches, self.cursor.as_deref(), forward) else {
            return;
        };
        let target = result.matches[i].clone();
        self.reveal(&target);
        self.cursor = Some(target);
        self.scroll_to = Some(ScrollTo::Center);
    }

    fn start_edit(&mut self, doc: &Document, pointer: &str) {
        if let Some(v) = doc.get(pointer).filter(|v| !Kind::of(v).is_container()) {
            self.editing = Some((pointer.to_string(), rawtree::edit_text(v)));
            self.focus_edit = true;
            self.scroll_to = Some(ScrollTo::Reveal);
        }
    }

    /// Stop editing and return the edit, as leaving the field would.
    pub fn take_edit(&mut self, doc: &Document) -> Option<EditCommand> {
        let (ptr, text) = self.editing.take()?;
        let new = rawtree::edited(doc.get(&ptr).unwrap_or(&Value::Null), &text);
        doc.command(&ptr, new, &edit_label(doc, &ptr))
    }
}

/// The most characters of a value a row shows; about twice what fits.
const ROW_CHARS: usize = 200;
/// The most a tooltip shows.
const TIP_CHARS: usize = 2000;

/// Words for a node, for its row and accessible name. A long string (some
/// saves embed whole files) is cut before anything is laid out.
fn value_text(value: &Value, max: usize) -> String {
    match value {
        Value::String(s) => {
            let quoted = |s: &str| serde_json::to_string(s).unwrap_or_default();
            match s.char_indices().nth(max) {
                None => quoted(s),
                Some((end, _)) => format!(
                    "{}… ({} characters)",
                    quoted(&s[..end]).trim_end_matches('"'),
                    cells::group(s.chars().count() as i64)
                ),
            }
        }
        Value::Null => "null".into(),
        v => v.to_string(),
    }
}

fn container_text(kind: Kind, n: usize) -> String {
    match (kind, n) {
        (Kind::Array, 1) => "1 item".into(),
        (Kind::Array, n) => format!("{} items", cells::group(n as i64)),
        (_, 1) => "1 key".into(),
        (_, n) => format!("{} keys", cells::group(n as i64)),
    }
}

fn value_color(p: &Palette, value: &Value) -> Color32 {
    match value {
        Value::String(_) => p.json_string,
        Value::Number(_) => p.json_number,
        Value::Bool(true) => p.success,
        Value::Bool(false) => p.danger,
        Value::Null => p.text_secondary,
        _ => p.text,
    }
}

/// The label a raw edit gets in the bottom bar and the undo tooltip.
pub fn edit_label(doc: &Document, pointer: &str) -> String {
    let root = doc.get(BASE).unwrap_or(&Value::Null);
    let dotted = rawtree::dotted_path(root, BASE, pointer);
    let human = humanize_path(&dotted, doc.names());
    if human.is_empty() {
        format!("Raw {dotted}")
    } else {
        human
    }
}

pub fn ui(
    ui: &mut Ui,
    doc: &Document,
    state: &mut State,
    query: &str,
    debounce_secs: f64,
    renpy: bool,
    out: &mut Output,
) {
    let p = palette(ui.ctx());
    state.update_search(ui, doc, query, debounce_secs);
    state.refresh(doc);
    let editable = doc.is_editable(BASE);
    let tree_id = Id::unique("raw_tree");

    super::sheet::heading(ui, "Raw", |ui| {
        if ui
            .button("Expand all")
            .on_hover_text(format!(
                "Open every level, up to {} rows",
                cells::group(EXPAND_ALL_MAX_ROWS as i64)
            ))
            .clicked()
        {
            let root = doc.get(BASE).unwrap_or(&Value::Null);
            let all = rawtree::expand_all(root, BASE, &state.filters, EXPAND_ALL_MAX_ROWS);
            if all.levels < all.depth {
                out.flash = Some(format!(
                    "Opened {} of {} levels ({} rows). Search to reach deeper values.",
                    all.levels + 1,
                    all.depth + 1,
                    cells::group(all.rows as i64)
                ));
            }
            state.expanded = all.expanded;
            state.touch();
        }
        if ui.button("Collapse all").clicked() {
            state.expanded.clear();
            state.touch();
        }
        if ui
            .button("Copy raw")
            .on_hover_text("Copy the whole raw save as JSON")
            .clicked()
        {
            let root = doc.get(BASE).unwrap_or(&Value::Null);
            let text = serde_json::to_string_pretty(root).unwrap_or_default();
            let size = super::format_size(text.len() as u64);
            ui.ctx().copy_text(text);
            out.flash = Some(format!("Copied the raw save ({size}) as JSON."));
        }
        ui.add_space(8.0);
        if state.running.is_some() {
            widgets::busy(ui, "Searching…");
        } else if let Some(result) = state.active_result() {
            let n = result.matches.len();
            let at = state
                .cursor
                .as_deref()
                .and_then(|c| result.matches.iter().position(|m| m == c));
            let text = match (n, at) {
                (0, _) => format!("No matches for \u{201c}{}\u{201d}", result.query),
                (1, _) => "1 match".to_string(),
                (n, Some(i)) => format!("{} of {} matches", i + 1, cells::group(n as i64)),
                (n, None) => format!("{} matches", cells::group(n as i64)),
            };
            ui.label(
                RichText::new(text)
                    .text_style(role::numeric_meta())
                    .color(if n == 0 { p.text } else { p.text_secondary }),
            );
            ui.add_enabled_ui(n > 0, |ui| {
                if widgets::icon_button(ui, icon::ARROW_UP, "Previous match (Shift+F3)").clicked() {
                    state.go_to_match(false);
                }
                if widgets::icon_button(ui, icon::ARROW_DOWN, "Next match (F3)").clicked() {
                    state.go_to_match(true);
                }
            });
        }
    });
    if renpy {
        ui.horizontal(|ui| {
            let before = state.filters;
            widgets::checkbox(
                ui,
                &mut state.filters.hide_renpy_dialogs,
                "Hide Ren'Py dialogs",
            )
            .on_hover_text("Hide story objects: events, quests, gallery entries and dialogs");
            widgets::checkbox(
                ui,
                &mut state.filters.hide_renpy_vars,
                "Hide Ren'Py variables",
            )
            .on_hover_text("Hide Ren'Py's own state: _ keys, renpy.* and the rollback log");
            if state.filters != before {
                state.touch();
            }
        });
    }
    if editable {
        cells::note(
            ui,
            "Double-click a value, or press Enter on it, to edit. Input is read as JSON; anything else is kept as text.",
        );
    } else {
        cells::note(
            ui,
            "This engine doesn't save edits to the raw data, so it's shown read-only.",
        );
    }
    ui.add_space(6.0);
    state.refresh(doc);

    // Keyboard, while the tree has focus.
    let tree_focused = ui.memory(|m| m.has_focus(tree_id));
    if tree_focused {
        // The current row is marked instead.
        widgets::draws_own_ring(ui.ctx(), tree_id);
    }
    if tree_focused && state.editing.is_none() {
        keyboard(ui, doc, state, editable, tree_id, out);
        state.refresh(doc);
    }
    // F3 also works from the search field.
    if state.active_result().is_some() {
        let (next, prev) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::F3),
                i.consume_key(Modifiers::SHIFT, Key::F3),
            )
        });
        if next || prev {
            state.go_to_match(next);
            state.refresh(doc);
        }
    }

    if state.rows.is_empty() {
        let text = if state.active_result().is_some() {
            "Nothing matches. Clear the search to see the whole tree."
        } else {
            "The raw save is empty."
        };
        ui.label(RichText::new(text).color(p.text_secondary));
        return;
    }

    let table_w = ui.available_width().min(MAX_WIDTH);
    let key_w = (table_w / 2.0).floor();
    ui.spacing_mut().item_spacing.y = 0.0;
    super::sheet::top_rule(ui, table_w);
    let (head, _) =
        ui.allocate_exact_size(egui::vec2(table_w, super::sheet::HEAD_H), Sense::hover());
    super::sheet::bottom_line(ui, &p, head);
    for (x, text) in [(0.0, "Key"), (key_w, "Value")] {
        ui.painter().text(
            egui::pos2(head.left() + x + cells::PAD, head.center().y),
            Align2::LEFT_CENTER,
            text,
            role::label().resolve(ui.style()),
            p.text_secondary,
        );
    }

    // Scroll so the cursor is visible.
    let row_h = ROW_H;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("raw_scroll")
        .auto_shrink([false, false]);
    if let (Some(how), Some(i)) = (state.scroll_to.take(), state.cursor_index()) {
        let top = i as f32 * row_h;
        let off = match how {
            ScrollTo::Center => (top - state.view_h / 2.0 + row_h).max(0.0),
            ScrollTo::Reveal if top < state.offset => top,
            ScrollTo::Reveal if top + row_h > state.offset + state.view_h => {
                top + row_h - state.view_h
            }
            ScrollTo::Reveal => state.offset,
        };
        scroll = scroll.vertical_scroll_offset(off);
    }

    let mut toggle: Option<String> = None;
    let mut select: Option<String> = None;
    let mut edit: Option<String> = None;
    let mut copy: Option<(String, bool)> = None;
    let cursor = state.cursor.clone();
    let mut commit = false;
    let mut cancel = false;
    // The cursor's row and the edit field, if they were drawn.
    let mut cursor_row: Option<Id> = None;
    let was_editing = state.editing.is_some();
    let mut field_drawn = false;
    let root = doc.get(BASE).unwrap_or(&Value::Null);

    let output = scroll.show_rows(ui, row_h, state.rows.len(), |ui, range| {
        let width = table_w;
        for i in range {
            let row = &state.rows[i];
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::hover());
            let id = Id::unique(("raw_row", &row.pointer));
            let response = ui.interact(rect, id, Sense::CLICK);
            let value = doc.get(&row.pointer).unwrap_or(&Value::Null);
            let is_cursor = cursor.as_deref() == Some(row.pointer.as_str());
            if is_cursor {
                cursor_row = Some(id);
            }
            let editing_here = state
                .editing
                .as_ref()
                .is_some_and(|(ptr, _)| ptr == &row.pointer);

            // Background: cursor, match, hover.
            let painter = ui.painter_at(rect);
            let value_rect =
                Rect::from_min_max(egui::pos2(rect.left() + key_w, rect.top()), rect.max);
            let changed = state.changed.contains(&row.pointer);
            if is_cursor {
                painter.rect_filled(rect, 0, p.selection_tint);
            } else if response.hovered() {
                painter.rect_filled(rect, 0, p.panel);
            }
            if changed && !row.kind.is_container() {
                painter.rect_filled(value_rect, 0, p.modified_tint);
            }
            super::sheet::bottom_line(ui, &p, rect);
            super::sheet::left_line(ui, &p, value_rect);
            if is_cursor && tree_focused {
                painter.rect_stroke(
                    rect,
                    0,
                    egui::Stroke::new(2.0, p.focus),
                    egui::StrokeKind::Inside,
                );
            }
            // A search match gets a find-style highlight behind its text,
            // filled in once the text is laid out.
            let highlight = painter.add(egui::Shape::Noop);
            let keys = painter.with_clip_rect(Rect::from_min_max(
                rect.min,
                egui::pos2(value_rect.left() - 4.0, rect.bottom()),
            ));
            let mono = FontId::monospace(13.0);
            let x0 = rect.left() + 10.0 + row.depth as f32 * INDENT;
            let cy = rect.center().y;
            // Disclosure triangle.
            let caret_rect =
                Rect::from_center_size(egui::pos2(x0 + 7.0, cy), egui::vec2(16.0, 16.0));
            if row.kind.is_container() {
                painter.text(
                    caret_rect.center(),
                    Align2::CENTER_CENTER,
                    if row.expanded {
                        icon::CARET_DOWN
                    } else {
                        icon::CARET_RIGHT
                    },
                    FontId::new(13.0, crate::fonts::icons()),
                    p.text,
                );
            }
            let key_rect = keys.text(
                egui::pos2(x0 + 28.0, cy),
                Align2::LEFT_CENTER,
                &row.key,
                mono.clone(),
                p.text,
            );
            let summary = if row.kind.is_container() {
                container_text(row.kind, row.children)
            } else {
                value_text(value, ROW_CHARS)
            };
            let vx = value_rect.left() + 12.0;
            if editing_here {
                if let Some((_, text)) = state.editing.as_mut() {
                    field_drawn = true;
                    let field = value_rect.shrink2(egui::vec2(1.0, 1.0));
                    let label = format!("Edit {}", rawtree::dotted_path(root, BASE, &row.pointer));
                    let r = ui
                        .scope_builder(egui::UiBuilder::new().max_rect(field), |ui| {
                            ui.spacing_mut().interact_size.y = field.height();
                            ui.add_sized(
                                field.size(),
                                egui::TextEdit::singleline(text)
                                    .id(Id::unique("raw_edit"))
                                    .font(egui::TextStyle::Monospace)
                                    .margin(egui::Margin::symmetric(11, 0))
                                    .align(Align2::LEFT_CENTER),
                            )
                        })
                        .inner
                        .accessible_name(label);
                    if state.focus_edit {
                        r.request_focus();
                        state.focus_edit = false;
                    } else if r.lost_focus() {
                        if ui.input(|i| i.key_pressed(Key::Escape)) {
                            cancel = true;
                        } else {
                            commit = true;
                        }
                    }
                }
            } else if row.kind.is_container() {
                // A closed node with changes inside says so.
                let color = if changed && !row.expanded {
                    p.modified
                } else {
                    p.text_secondary
                };
                let text = if changed && !row.expanded {
                    format!("{summary}, changed inside")
                } else {
                    summary.clone()
                };
                painter.text(
                    egui::pos2(vx, cy),
                    Align2::LEFT_CENTER,
                    text,
                    mono.clone(),
                    color,
                );
            } else {
                let r = painter.text(
                    egui::pos2(vx, cy),
                    Align2::LEFT_CENTER,
                    &summary,
                    if changed {
                        FontId::new(13.0, crate::fonts::mono_semibold())
                    } else {
                        mono.clone()
                    },
                    if changed {
                        p.modified_ink
                    } else {
                        value_color(&p, value)
                    },
                );
                if changed {
                    let was = match doc.original(&row.pointer) {
                        Some(v) if !Kind::of(v).is_container() => value_text(v, ROW_CHARS),
                        Some(_) => "a list".into(),
                        None => "not set".into(),
                    };
                    painter.text(
                        egui::pos2(r.right() + 8.0, cy),
                        Align2::LEFT_CENTER,
                        format!("was {was}"),
                        mono.clone(),
                        p.modified,
                    );
                }
            }

            if row.is_match {
                // The match may be in the key or the value of a leaf.
                let end = if row.kind.is_container() {
                    key_rect.right().min(value_rect.left() - 6.0)
                } else {
                    let galley = painter.layout_no_wrap(summary.clone(), mono.clone(), p.text);
                    (vx + galley.size().x).min(rect.right() - 6.0)
                };
                let r = Rect::from_min_max(
                    egui::pos2(key_rect.left() - 4.0, rect.top() + 4.0),
                    egui::pos2(end + 4.0, rect.bottom() - 4.0),
                );
                painter.set(highlight, egui::Shape::rect_filled(r, 2, p.match_tint));
            }

            // Accessible name: "_gold: 1500" or "party, 5 keys, collapsed".
            let name = if row.kind.is_container() {
                format!(
                    "{}, {}, {}",
                    row.key,
                    summary,
                    if row.expanded {
                        "expanded"
                    } else {
                        "collapsed"
                    }
                )
            } else {
                format!("{}: {}", row.key, summary)
            };
            response.widget_info(|| {
                WidgetInfo::selected(egui::Role::TreeItem, true, is_cursor, name.as_str())
            });

            let caret_hit = row.kind.is_container()
                && response
                    .interact_pointer_pos()
                    .is_some_and(|pos| pos.x < caret_rect.right() + 2.0);
            if response.clicked() {
                select = Some(row.pointer.clone());
                if caret_hit {
                    toggle = Some(row.pointer.clone());
                }
            }
            if response.double_clicked() && !caret_hit {
                if row.kind.is_container() {
                    toggle = Some(row.pointer.clone());
                } else if editable {
                    edit = Some(row.pointer.clone());
                }
            }
            let long = summary.chars().count() > 60;
            let response = if long && !editing_here {
                response.on_hover_ui(|ui| {
                    ui.label(RichText::new(value_text(value, TIP_CHARS)).monospace());
                })
            } else {
                response
            };
            response.context_menu(|ui| {
                select = Some(row.pointer.clone());
                if !row.kind.is_container() && editable && ui.button("Edit value").clicked() {
                    edit = Some(row.pointer.clone());
                    ui.close();
                }
                if row.kind.is_container()
                    && ui
                        .button(if row.expanded { "Collapse" } else { "Expand" })
                        .clicked()
                {
                    toggle = Some(row.pointer.clone());
                    ui.close();
                }
                if ui.button(format!("Copy value ({CTRL}+C)")).clicked() {
                    copy = Some((row.pointer.clone(), false));
                    ui.close();
                }
                if ui.button(format!("Copy path ({CTRL}+Shift+C)")).clicked() {
                    copy = Some((row.pointer.clone(), true));
                    ui.close();
                }
            });
        }
    });
    state.offset = output.state.clamped_offset().y;
    state.view_h = output.inner_rect.height();

    // The tree's single keyboard stop.
    let tree = ui.interact(
        output.inner_rect,
        tree_id,
        Sense::focusable_noninteractive(),
    );
    tree.widget_info(|| WidgetInfo::labeled(egui::Role::Tree, true, "Raw tree"));
    if tree.has_focus() {
        // Focus stays on the tree while a cursor moves over its rows; this
        // makes screen readers follow the cursor.
        if let Some(row) = cursor_row {
            ui.ctx().accesskit_node_builder(tree_id, |node| {
                node.set_active_descendant(row.accesskit_id());
            });
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                tree_id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
    }

    if let Some(ptr) = select {
        state.cursor = Some(ptr);
        state.focus_tree = state.editing.is_none();
    }
    if let Some(ptr) = toggle {
        state.toggle(&ptr);
    }
    if let Some(ptr) = edit {
        state.start_edit(doc, &ptr);
    }
    if let Some((ptr, path)) = copy {
        copy_node(ui, doc, &ptr, path, out);
    }
    if cancel {
        state.editing = None;
        state.focus_tree = true;
    }
    if commit {
        state.focus_tree = true;
        out.edits.extend(state.take_edit(doc));
    } else if was_editing && !field_drawn {
        // Scrolled out of view: nothing will say that it lost focus.
        out.edits.extend(state.take_edit(doc));
    }
    if state.focus_tree {
        state.focus_tree = false;
        ui.memory_mut(|m| m.request_focus(tree_id));
    }
}

fn copy_node(ui: &Ui, doc: &Document, pointer: &str, path: bool, out: &mut Output) {
    let root = doc.get(BASE).unwrap_or(&Value::Null);
    let text = if path {
        rawtree::dotted_path(root, BASE, pointer)
    } else {
        match doc.get(pointer) {
            Some(Value::String(s)) => s.clone(),
            Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
            None => return,
        }
    };
    let what = if path { "path" } else { "value" };
    out.flash = Some(format!(
        "Copied the {what} of {}.",
        rawtree::dotted_path(root, BASE, pointer)
    ));
    ui.ctx().copy_text(text);
}

fn keyboard(
    ui: &mut Ui,
    doc: &Document,
    state: &mut State,
    editable: bool,
    tree_id: Id,
    out: &mut Output,
) {
    let _ = tree_id;
    let n = state.rows.len();
    if n == 0 {
        return;
    }
    let page = ((state.view_h / ROW_H) as usize).saturating_sub(1).max(1);
    let (down, up, right, left, enter, home, end, pgdn, pgup, copy_path, copy_value) = ui
        .input_mut(|i| {
            let path = i.consume_shortcut(&egui::KeyboardShortcut::new(
                Modifiers::COMMAND | Modifiers::SHIFT,
                Key::C,
            ));
            let mut value =
                i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::C));
            // The platform may send Ctrl+C as a copy event instead.
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Copy));
            if i.events.len() != before && !path {
                value = true;
            }
            (
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Home),
                i.consume_key(Modifiers::NONE, Key::End),
                i.consume_key(Modifiers::NONE, Key::PageDown),
                i.consume_key(Modifiers::NONE, Key::PageUp),
                path,
                value,
            )
        });
    let Some(i) = state.cursor_index() else {
        if down || up || home || end || pgdn || pgup || right || left || enter {
            state.set_cursor(0);
        }
        return;
    };
    let row = state.rows[i].clone();
    if down {
        state.set_cursor((i + 1).min(n - 1));
    } else if up {
        state.set_cursor(i.saturating_sub(1));
    } else if pgdn {
        state.set_cursor((i + page).min(n - 1));
    } else if pgup {
        state.set_cursor(i.saturating_sub(page));
    } else if home {
        state.set_cursor(0);
    } else if end {
        state.set_cursor(n - 1);
    } else if right && row.kind.is_container() {
        if row.expanded {
            if row.children > 0 && i + 1 < n {
                state.set_cursor(i + 1);
            }
        } else {
            state.toggle(&row.pointer);
        }
    } else if left {
        if row.kind.is_container() && row.expanded {
            state.toggle(&row.pointer);
        } else if row.depth > 0 {
            if let Some(parent) = state.rows[..i].iter().rposition(|r| r.depth < row.depth) {
                state.set_cursor(parent);
            }
        }
    } else if enter {
        if row.kind.is_container() {
            state.toggle(&row.pointer);
        } else if editable {
            state.start_edit(doc, &row.pointer);
        }
    } else if copy_path || copy_value {
        copy_node(ui, doc, &row.pointer, copy_path, out);
    }
}
