//! Party: gold next to the heading, then one sheet with a row per value
//! and a column per character, so characters can be compared. Permanent
//! bonuses and equipment have their own groups of rows. The characters'
//! names and the row labels stay in place while the sheet scrolls.

use super::batch_bar::{self, BarState, BatchAction};
use super::cells::{self, CellStyle};
use super::sheet::{self, Edit, Input};
use super::Out;
use crate::editor::batch::{self, PartyAction};
use crate::editor::model::{Address, Document, EditCommand};
use crate::fonts::role;
use crate::theme::{palette, Palette};
use crate::widgets;
use egui::{Align, Align2, Id, Layout, Rect, RichText, Stroke, Ui, UiBuilder};
use prismatic_core::engines::types::{Character, EquipSlot, NameMap};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const ROW_H: f32 = 26.0;
const GROUP_H: f32 = 31.0;
const HEAD_H: f32 = 42.0;
/// A character's column; they share the width left when they all fit.
const COLUMN_MIN: f32 = 200.0;
const COLUMN_MAX: f32 = 320.0;
/// How stats that are bonuses end ("Attack bonus").
const BONUS: &str = " bonus";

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

/// One row of the sheet.
enum Line {
    Group(&'static str),
    Level,
    Exp,
    /// A stat, by key.
    Stat {
        key: String,
        label: String,
    },
    /// The nth equipment slot of this name (two hands may both be "Weapon").
    Slot {
        name: String,
        nth: usize,
    },
    Skills,
}

impl Line {
    fn height(&self) -> f32 {
        match self {
            Line::Group(_) => GROUP_H,
            _ => ROW_H,
        }
    }

    fn label(&self) -> &str {
        match self {
            Line::Group(title) => title,
            Line::Level => "Level",
            Line::Exp => "EXP",
            Line::Stat { label, .. } => label.strip_suffix(BONUS).unwrap_or(label),
            Line::Slot { name, .. } => name,
            Line::Skills => "Skills",
        }
    }
}

fn nth_slot<'a>(slots: &'a [EquipSlot], name: &str, nth: usize) -> Option<(usize, &'a EquipSlot)> {
    slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.slot_name == name)
        .nth(nth)
}

/// The rows any of these characters needs, in the order the save has them.
fn lines(party: &[&Character]) -> Vec<Line> {
    let mut stats: Vec<(&str, &str)> = Vec::new();
    let mut slots: Vec<(&str, usize)> = Vec::new();
    for c in party {
        for s in &c.stats {
            if !stats.iter().any(|(k, _)| *k == s.key) {
                stats.push((&s.key, &s.label));
            }
        }
        for (i, s) in c.equipment.iter().enumerate() {
            let nth = c.equipment[..i]
                .iter()
                .filter(|e| e.slot_name == s.slot_name)
                .count();
            if !slots.contains(&(s.slot_name.as_str(), nth)) {
                slots.push((&s.slot_name, nth));
            }
        }
    }
    let stat = |(key, label): &(&str, &str)| Line::Stat {
        key: key.to_string(),
        label: label.to_string(),
    };
    let (bonuses, own): (Vec<_>, Vec<_>) = stats.iter().partition(|(_, l)| l.ends_with(BONUS));
    let mut out = vec![Line::Level, Line::Exp];
    out.extend(own.iter().map(stat));
    if !bonuses.is_empty() {
        out.push(Line::Group("Permanent bonuses, added to the class stats"));
        out.extend(bonuses.iter().map(stat));
    }
    let skills = party.iter().any(|c| !c.skills.is_empty());
    match (slots.is_empty(), skills) {
        (true, false) => {}
        (true, true) => out.push(Line::Group("Skills")),
        (false, false) => out.push(Line::Group("Equipment")),
        (false, true) => out.push(Line::Group("Equipment and skills")),
    }
    out.extend(slots.into_iter().map(|(name, nth)| Line::Slot {
        name: name.to_string(),
        nth,
    }));
    if skills {
        out.push(Line::Skills);
    }
    out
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
    let data = doc.data();
    let editable = doc.scope().sections;
    let empty = Vec::new();
    let party = data.party.as_ref().unwrap_or(&empty);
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
    if toggle && editable {
        batch_bar::toggle_all(&mut state.selected, shown.iter().map(|c| c.id));
    }

    let bar = sheet::heading(ui, "Party", |ui| {
        gold(ui, &p, doc, editable, &mut out.edits);
        ui.add_space(8.0);
        let visible = shown
            .iter()
            .filter(|c| state.selected.contains(&c.id))
            .count();
        batch_bar::bar(
            ui,
            "party",
            &mut state.bar,
            batch_bar::Counts {
                selected: state.selected.len(),
                hidden: state.selected.len() - visible,
            },
            &ACTIONS,
            ("character", "characters"),
        )
    });
    if bar.clear {
        state.selected.clear();
    }
    if let Some((action, value)) = bar.apply {
        apply_batch(doc, state, action, &value, out);
    }
    if !editable {
        cells::note(
            ui,
            "This engine doesn't save party edits, so they're shown read-only.",
        );
    }
    if party.is_empty() {
        if data.party.is_some() {
            ui.label(RichText::new("No characters in this save.").color(p.text_secondary));
        }
        return;
    }
    if shown.is_empty() {
        out.clear_search = cells::no_matches(ui, "characters", query.trim());
        return;
    }
    let empty_names = NameMap::default();
    let names = doc.names().unwrap_or(&empty_names);
    Grid {
        p: &p,
        doc,
        names,
        editable,
        total: party.len(),
        shown: &shown,
        lines: lines(&shown),
    }
    .ui(ui, &mut state.selected, &mut out.edits);
}

fn apply_batch(doc: &Document, state: &mut State, action: usize, value: &str, out: &mut Out) {
    let mut ids: Vec<u32> = state.selected.iter().copied().collect();
    ids.sort_unstable();
    let number =
        |min: i64, max: i64| cells::parse_int(value, min, max).map(|v| v.as_i64().unwrap_or(0));
    let action = match action {
        0 => cells::parse_float(value).map(|v| PartyAction::SetStats(v.as_f64().unwrap_or(0.0))),
        1 => Ok(PartyAction::MaxStats),
        2 => number(1, 9999).map(|n| PartyAction::SetLevel(n as u32)),
        _ => number(0, 999_999_999_999).map(|n| PartyAction::SetExp(n as u64)),
    };
    match action {
        Err(e) => state.bar.set_error(e),
        Ok(a) => match batch::party(doc, &ids, a) {
            Some(step) => out.groups.push(step),
            None => out
                .flash
                .push("Nothing to change: the selected characters already have that value.".into()),
        },
    }
}

/// The money field next to the heading.
fn gold(ui: &mut Ui, p: &Palette, doc: &Document, editable: bool, edits: &mut Vec<EditCommand>) {
    let (Some(currency), Some(ptr)) = (&doc.data().currency, doc.pointer_for(Address::Gold)) else {
        return;
    };
    let label = if currency.label.is_empty() {
        "Gold"
    } else {
        currency.label.as_str()
    };
    ui.label(RichText::new(label).color(p.text));
    let changed = doc.differs(&ptr);
    let size = egui::vec2(if changed { 196.0 } else { 118.0 }, 32.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let edit = Edit {
        id: Id::unique("gold"),
        pointer: &ptr,
        display: &cells::group(currency.amount),
        name: label,
        label,
        style: CellStyle::number(0.0),
        input: Input::Whole {
            min: 0,
            max: 999_999_999_999,
        },
    };
    if !editable {
        sheet::read_only_cell(ui, rect, &edit);
        return;
    }
    let cell = sheet::edit_cell(ui, rect, doc, &edit);
    if changed {
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 1.0,
            Stroke::new(2.0, p.modified),
        );
    } else if !cell.response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            crate::theme::RADIUS,
            Stroke::new(1.0, p.control_outline),
            egui::StrokeKind::Inside,
        );
    }
    edits.extend(cell.committed);
}

struct Grid<'a> {
    p: &'a Palette,
    doc: &'a Document,
    names: &'a NameMap,
    editable: bool,
    total: usize,
    shown: &'a [&'a Character],
    lines: Vec<Line>,
}

impl Grid<'_> {
    fn ui(&self, ui: &mut Ui, selected: &mut HashSet<u32>, edits: &mut Vec<EditCommand>) {
        let avail = ui.available_size();
        let n = self.shown.len() as f32;
        let label_w = (avail.x * 0.25).clamp(140.0, 264.0);
        let column = ((avail.x - label_w) / n)
            .floor()
            .clamp(COLUMN_MIN, COLUMN_MAX);
        let width = label_w + column * n;
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        sheet::top_rule(ui, width.min(avail.x));
        let height = HEAD_H + self.lines.iter().map(Line::height).sum::<f32>();
        egui::ScrollArea::both()
            .id_salt("party_scroll")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, view| {
                ui.set_width(width);
                ui.set_height(height);
                let origin = ui.min_rect().min;
                let seen = ui.clip_rect();
                // The pinned corner: labels keep to the left edge, names to
                // the top, wherever the sheet is scrolled.
                let left = origin.x + view.min.x.max(0.0);
                let top = origin.y + view.min.y.max(0.0);
                let mut body = seen;
                body.min = body.min.max(egui::pos2(left + label_w, top + HEAD_H));
                self.cells(ui, origin, label_w, column, body, edits);
                self.labels(ui, origin.y, left, label_w, width, top);
                self.heads(
                    ui,
                    origin.x + label_w,
                    left,
                    label_w,
                    top,
                    column,
                    selected,
                    edits,
                );
            });
    }

    /// Every value, one row at a time so Tab goes along a row.
    fn cells(
        &self,
        ui: &mut Ui,
        origin: egui::Pos2,
        label_w: f32,
        column: f32,
        clip: Rect,
        edits: &mut Vec<EditCommand>,
    ) {
        ui.scope_builder(UiBuilder::new().max_rect(ui.max_rect()), |ui| {
            ui.set_clip_rect(clip);
            // One cell beyond the edge, so Tab can go there and scroll.
            let near = clip.expand2(egui::vec2(column, GROUP_H + ROW_H));
            let mut y = origin.y + HEAD_H;
            for line in &self.lines {
                let h = line.height();
                let top = y;
                y += h;
                if matches!(line, Line::Group(_)) {
                    continue;
                }
                for (i, c) in self.shown.iter().enumerate() {
                    let rect = Rect::from_min_size(
                        egui::pos2(origin.x + label_w + i as f32 * column, top),
                        egui::vec2(column, h),
                    );
                    if near.intersects(rect) {
                        self.cell(ui, line, c, rect, edits);
                        sheet::bottom_line(ui, self.p, rect);
                        sheet::left_line(ui, self.p, rect);
                    }
                }
            }
        });
    }

    fn cell(
        &self,
        ui: &mut Ui,
        line: &Line,
        c: &Character,
        rect: Rect,
        edits: &mut Vec<EditCommand>,
    ) {
        match line {
            Line::Group(_) => {}
            Line::Level => self.value(
                ui,
                c,
                rect,
                ("level", "Level"),
                &cells::group(i64::from(c.level)),
                Input::Whole { min: 1, max: 9999 },
                edits,
            ),
            Line::Exp => self.value(
                ui,
                c,
                rect,
                ("exp", "EXP"),
                &cells::grouped(c.exp as f64),
                Input::Whole {
                    min: 0,
                    max: 999_999_999_999,
                },
                edits,
            ),
            Line::Stat { key, .. } => {
                if let Some((i, stat)) = c.stats.iter().enumerate().find(|(_, s)| s.key == *key) {
                    self.value(
                        ui,
                        c,
                        rect,
                        (&format!("stats/{i}/current"), &stat.label),
                        &cells::grouped(stat.current),
                        Input::Number,
                        edits,
                    );
                }
            }
            Line::Slot { name, nth } => {
                if let Some((i, slot)) = nth_slot(&c.equipment, name, *nth) {
                    self.equipment(ui, c, rect, i, slot, edits);
                }
            }
            Line::Skills => skills(ui, self.p, c, rect),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn value(
        &self,
        ui: &mut Ui,
        c: &Character,
        rect: Rect,
        (key, label): (&str, &str),
        display: &str,
        input: Input,
        edits: &mut Vec<EditCommand>,
    ) {
        let Some(base) = self.doc.pointer_for(Address::Character(c.id)) else {
            return;
        };
        let ptr = format!("{base}/{key}");
        let name = format!("{}, {label}", c.name);
        let edit = Edit {
            id: Id::unique(("char", c.id, key)),
            pointer: &ptr,
            display,
            name: &name,
            label: &name,
            style: CellStyle::number(0.0),
            input,
        };
        self.edit(ui, rect, &edit, edits);
    }

    /// The value's field, or the value alone if it can't be saved.
    fn edit(&self, ui: &mut Ui, rect: Rect, edit: &Edit<'_>, edits: &mut Vec<EditCommand>) {
        if self.editable {
            edits.extend(sheet::edit_cell(ui, rect, self.doc, edit).committed);
        } else {
            sheet::read_only_cell(ui, rect, edit);
        }
    }

    fn equipment(
        &self,
        ui: &mut Ui,
        c: &Character,
        rect: Rect,
        i: usize,
        slot: &EquipSlot,
        edits: &mut Vec<EditCommand>,
    ) {
        let Some(base) = self.doc.pointer_for(Address::Character(c.id)) else {
            return;
        };
        let ptr = format!("{base}/equipment/{i}/item_id");
        let label = format!("{}, {}", c.name, slot.slot_name);
        let list = match slot.data_class.as_str() {
            "weapon" => &self.names.weapons,
            _ => &self.names.armors,
        };
        if list.is_empty() {
            let edit = Edit {
                id: Id::unique(("equip", c.id, i)),
                pointer: &ptr,
                display: &slot.item_id.unwrap_or(0).to_string(),
                name: &format!("{label} item number, 0 for none"),
                label: &label,
                style: CellStyle::number(0.0),
                input: Input::ItemOrNone { max: 99_999 },
            };
            self.edit(ui, rect, &edit, edits);
            return;
        }
        let item = |id: Option<u32>| match id {
            None => "None".to_string(),
            Some(id) => list.get(&id).cloned().unwrap_or_else(|| format!("#{id}")),
        };
        if !self.editable {
            let edit = Edit {
                id: Id::unique(("equip", c.id, i)),
                pointer: &ptr,
                display: &item(slot.item_id),
                name: &label,
                label: &label,
                style: CellStyle::text(0.0),
                input: Input::ItemOrNone { max: 99_999 },
            };
            sheet::read_only_cell(ui, rect, &edit);
            return;
        }
        let mut left = rect.left();
        let changed = self.doc.differs(&ptr);
        if changed {
            let inside = Rect::from_min_max(
                rect.min + egui::vec2(1.0, 0.0),
                rect.max - egui::vec2(0.0, 1.0),
            );
            ui.painter().rect_filled(inside, 0, self.p.modified_tint);
            let old = self
                .doc
                .original(&ptr)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            left += sheet::was(ui, self.p, inside, &item(old));
        }
        let field = Rect::from_min_max(egui::pos2(left, rect.top()), rect.max);
        let color = match (changed, slot.item_id) {
            (true, _) => self.p.modified_ink,
            (false, None) => self.p.faint,
            (false, Some(_)) => self.p.text,
        };
        let text = RichText::new(item(slot.item_id)).color(color);
        let picked = equipment_combo(ui, (c.id, i), field, list, slot.item_id, text, &label);
        if let Some(new) = picked {
            let v = new.map(Value::from).unwrap_or(Value::Null);
            edits.extend(self.doc.command(&ptr, v, &label));
        }
    }

    /// The pinned column of row labels and group headings.
    fn labels(&self, ui: &mut Ui, origin_y: f32, left: f32, width: f32, full: f32, top: f32) {
        let p = self.p;
        let seen = ui.clip_rect();
        let mut clip = seen;
        clip.min.y = clip.min.y.max(top + HEAD_H);
        let painter = ui.painter().with_clip_rect(clip);
        painter.rect_filled(
            Rect::from_min_max(
                egui::pos2(left, clip.top()),
                egui::pos2(left + width, clip.bottom()),
            ),
            0,
            p.canvas,
        );
        let mut y = origin_y + HEAD_H;
        for line in &self.lines {
            let rect = Rect::from_min_size(egui::pos2(left, y), egui::vec2(width, line.height()));
            y += line.height();
            if !clip.intersects(rect) {
                continue;
            }
            let (x, font, color) = match line {
                Line::Group(_) => (0.0, role::label(), p.text_secondary),
                _ => (2.0, egui::TextStyle::Body, p.text),
            };
            painter.text(
                egui::pos2(rect.left() + x, rect.center().y),
                Align2::LEFT_CENTER,
                line.label(),
                font.resolve(ui.style()),
                color,
            );
            let end = match line {
                Line::Group(_) => left + full.min(seen.width()),
                _ => rect.right(),
            };
            painter.hline(
                rect.left()..=end,
                rect.bottom() - 0.5,
                Stroke::new(1.0, p.divider),
            );
        }
    }

    /// The pinned band with the characters' names and classes.
    #[allow(clippy::too_many_arguments)]
    fn heads(
        &self,
        ui: &mut Ui,
        first: f32,
        left: f32,
        label_w: f32,
        top: f32,
        column: f32,
        selected: &mut HashSet<u32>,
        edits: &mut Vec<EditCommand>,
    ) {
        let p = self.p;
        let seen = ui.clip_rect();
        let corner = Rect::from_min_size(egui::pos2(left, top), egui::vec2(label_w, HEAD_H));
        ui.painter().rect_filled(corner, 0, p.canvas);
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(corner)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let all = batch_bar::all_selected(selected, self.shown.iter().map(|c| c.id));
                let mut on = all;
                let count = match (self.shown.len(), self.total) {
                    (1, 1) => "1 character".to_string(),
                    (n, total) if n == total => format!("{n} characters"),
                    (n, total) => format!("{n} of {total} characters"),
                };
                ui.add_space(2.0);
                if !self.editable {
                    ui.label(RichText::new(count).color(p.text));
                    return;
                }
                if widgets::checkbox(ui, &mut on, &count)
                    .accessible_name(format!("Select {count}"))
                    .changed()
                {
                    for c in self.shown {
                        if all {
                            selected.remove(&c.id);
                        } else {
                            selected.insert(c.id);
                        }
                    }
                }
            },
        );
        ui.scope_builder(UiBuilder::new().max_rect(ui.max_rect()), |ui| {
            let mut clip = seen;
            clip.min.x = clip.min.x.max(left + label_w);
            ui.set_clip_rect(clip);
            for (i, c) in self.shown.iter().enumerate() {
                let rect = Rect::from_min_size(
                    egui::pos2(first + i as f32 * column, top),
                    egui::vec2(column, HEAD_H),
                );
                if clip.intersects(rect) {
                    self.head(ui, rect, c, selected, edits);
                }
            }
        });
    }

    fn head(
        &self,
        ui: &mut Ui,
        rect: Rect,
        c: &Character,
        selected: &mut HashSet<u32>,
        edits: &mut Vec<EditCommand>,
    ) {
        let p = self.p;
        let on = selected.contains(&c.id);
        let fill = if on { p.selection_tint } else { p.hover };
        ui.painter().rect_filled(rect, 0, fill);
        sheet::left_line(ui, p, rect);
        let mut inner = rect;
        inner.min.x += 10.0;
        inner.max.x -= sheet::PAD;
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let mut now = on;
                if self.editable
                    && widgets::checkbox(ui, &mut now, "")
                        .accessible_name(format!("Select {}", c.name))
                        .changed()
                    && !selected.remove(&c.id)
                {
                    selected.insert(c.id);
                }
                let class = c.class_name.as_deref().unwrap_or_default();
                let class_w = if class.is_empty() {
                    0.0
                } else {
                    let font = role::meta().resolve(ui.style());
                    let galley = ui.painter().layout_no_wrap(class.into(), font, p.text);
                    let w = galley.size().x.min(ui.available_width() * 0.45);
                    let at = egui::pos2(inner.right() - w, rect.center().y);
                    ui.painter()
                        .with_clip_rect(ui.clip_rect().intersect(inner))
                        .galley(at - egui::vec2(0.0, galley.size().y / 2.0), galley, p.text);
                    w + 4.0
                };
                let name = Rect::from_min_max(
                    egui::pos2(ui.cursor().left() + 2.0, rect.top() + 5.0),
                    egui::pos2(inner.right() - class_w, rect.bottom() - 5.0),
                );
                let Some(ptr) = self
                    .doc
                    .pointer_for(Address::Character(c.id))
                    .map(|base| format!("{base}/name"))
                else {
                    return;
                };
                let label = format!("{}, Name", c.name);
                let edit = Edit {
                    id: Id::unique(("char", c.id, "name")),
                    pointer: &ptr,
                    display: &c.name,
                    name: &label,
                    label: &label,
                    style: CellStyle::text(0.0).strong(),
                    input: Input::Name,
                };
                self.edit(ui, name, &edit, edits);
            },
        );
    }
}

/// The skills on one line; a click lists them all.
fn skills(ui: &mut Ui, p: &Palette, c: &Character, rect: Rect) {
    if c.skills.is_empty() {
        ui.painter().text(
            egui::pos2(rect.left() + sheet::PAD + 2.0, rect.center().y),
            Align2::LEFT_CENTER,
            "None",
            egui::FontId::proportional(14.0),
            p.faint,
        );
        return;
    }
    let all: Vec<&str> = c.skills.iter().map(|s| s.name.as_str()).collect();
    let text = all.join(", ");
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            flat(ui, rect.height());
            let button = egui::Button::new(RichText::new(&text).color(p.text))
                .truncate()
                // Pushes the text to the left.
                .right_text("")
                .min_size(rect.size());
            let (response, _) =
                egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for name in &all {
                                ui.label(RichText::new(*name).color(p.text));
                            }
                        });
                });
            response.accessible_name(format!("{}, Skills: {text}", c.name));
        },
    );
}

/// Controls that fill a cell: no outline or fill of their own.
fn flat(ui: &mut Ui, height: f32) {
    let v = ui.visuals_mut();
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.bg_stroke = Stroke::NONE;
        w.corner_radius = egui::CornerRadius::ZERO;
        w.expansion = 0.0;
    }
    v.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    let s = ui.spacing_mut();
    s.interact_size.y = height;
    s.button_padding = egui::vec2(sheet::PAD + 2.0, 0.0);
}

/// Returns the item chosen, when it isn't the current one.
fn equipment_combo(
    ui: &mut Ui,
    salt: (u32, usize),
    rect: Rect,
    list: &HashMap<u32, String>,
    current: Option<u32>,
    text: RichText,
    label: &str,
) -> Option<Option<u32>> {
    let mut entries: Vec<(&u32, &String)> = list.iter().collect();
    entries.sort_by_key(|(id, _)| **id);
    let mut choice = current;
    let open = ui.style().clone();
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            flat(ui, rect.height());
            egui::ComboBox::from_id_salt(("equip_combo", salt))
                .selected_text(text)
                .width(rect.width())
                .height(320.0)
                .truncate()
                .show_ui(ui, |ui| {
                    // The list itself looks like any other.
                    ui.set_style(open);
                    ui.selectable_value(&mut choice, None, "None");
                    for (id, name) in entries {
                        ui.selectable_value(&mut choice, Some(*id), name.as_str());
                    }
                })
                .response
                .accessible_name(label.to_string());
        },
    );
    (choice != current).then_some(choice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismatic_core::engines::types::Stat;

    fn character(id: u32, stats: &[&str], slots: &[&str]) -> Character {
        Character {
            id,
            name: format!("C{id}"),
            class_name: None,
            level: 1,
            exp: 0,
            stats: stats
                .iter()
                .map(|l| Stat {
                    key: l.to_lowercase(),
                    label: l.to_string(),
                    current: 1.0,
                    max: None,
                })
                .collect(),
            equipment: slots
                .iter()
                .map(|s| EquipSlot {
                    slot_name: s.to_string(),
                    item_id: None,
                    item_name: None,
                    data_class: "weapon".into(),
                })
                .collect(),
            skills: vec![],
            states: vec![],
        }
    }

    #[test]
    fn rows_cover_every_character_once() {
        let a = character(1, &["HP", "Attack bonus"], &["Weapon", "Weapon"]);
        let b = character(2, &["HP", "MP", "Luck bonus"], &["Weapon", "Shield"]);
        let labels: Vec<String> = lines(&[&a, &b])
            .iter()
            .map(|l| l.label().to_string())
            .collect();
        assert_eq!(
            labels,
            [
                "Level",
                "EXP",
                "HP",
                "MP",
                "Permanent bonuses, added to the class stats",
                "Attack",
                "Luck",
                "Equipment",
                "Weapon",
                "Weapon",
                "Shield",
            ]
        );
        assert_eq!(nth_slot(&a.equipment, "Weapon", 1).unwrap().0, 1);
        assert!(nth_slot(&b.equipment, "Weapon", 1).is_none());
    }
}
