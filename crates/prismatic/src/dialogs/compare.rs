//! Compare the open save with another file of the same engine (a backup or
//! any save picked from disk). The other file is read and compared on a
//! background task; the result has a tab per section with both values side
//! by side, and the raw data as a line diff.
//!
//! Every row carries a sign as well as a colour: `≠` differs, `+` only in
//! the other file, `−` only in the open save, `=` the same.

use super::{Dialog, DialogResult};
use crate::app::Cx;
use crate::editor::compare::{compare, Comparison, Row, Section};
use crate::editor::linediff::{LineKind, NO_DIFFERENCES};
use crate::tasks::{self, Task};
use crate::theme::{mix, palette, Palette};
use crate::widgets::{self, PrimaryButton};
use egui::{Align, Color32, Layout, Rect, RichText, Sense, Ui};
use prismatic_core::engines::types::SaveData;
use prismatic_core::engines::EnginePlugin;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ROW_H: f32 = 26.0;
const RAW_ROW_H: f32 = 20.0;

enum State {
    Loading(Task<Result<Comparison, String>>),
    Ready(Box<Comparison>),
    Failed(String),
}

pub struct CompareDialog {
    /// The open save's name ("file1").
    this: String,
    /// The other file, as shown in headings ("the backup from 2026-12-22 09:41").
    other: String,
    /// Its column heading ("Backup", or the file name).
    column: String,
    unsaved: usize,
    state: State,
    section: Option<Section>,
    show_unchanged: bool,
}

impl CompareDialog {
    /// Read `path` with `plugin` and compare it with `open` (the open save's
    /// data, with any unsaved edits).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ctx: &egui::Context,
        plugin: Arc<dyn EnginePlugin>,
        game_dir: &Path,
        path: PathBuf,
        open: SaveData,
        this: impl Into<String>,
        other: impl Into<String>,
        column: impl Into<String>,
        unsaved: usize,
        show_unchanged: bool,
    ) -> Self {
        let dir = game_dir.to_path_buf();
        let task = tasks::spawn(ctx, "compare", move |_| {
            let theirs = plugin
                .parse_save(&path, &dir)
                .map_err(|e| format!("this file can't be read as a save of this game ({e})"))?;
            Ok(compare(&open, &theirs))
        });
        Self {
            this: this.into(),
            other: other.into(),
            column: column.into(),
            unsaved,
            state: State::Loading(task),
            section: None,
            show_unchanged,
        }
    }

    fn poll(&mut self) {
        if let State::Loading(task) = &mut self.state {
            match task.poll().result {
                Some(Ok(c)) => self.state = State::Ready(Box::new(c)),
                Some(Err(e)) => self.state = State::Failed(e),
                None if task.is_finished() => {
                    self.state = State::Failed("the comparison stopped unexpectedly".into())
                }
                None => {}
            }
        }
    }
}

/// A row's sign, its colour and what it means (the accessible name).
fn sign(p: &Palette, row: &Row) -> (&'static str, Color32, &'static str) {
    match (&row.a, &row.b) {
        (Some(_), None) => ("−", p.danger, "only in the open save"),
        (None, Some(_)) => ("+", p.success, "only in the other file"),
        _ if row.differs() => ("≠", p.modified, "differs"),
        _ => ("=", p.text_secondary, "same"),
    }
}

impl Dialog for CompareDialog {
    fn width(&self) -> f32 {
        1040.0
    }

    fn ui(&mut self, ui: &mut Ui, _cx: &mut Cx<'_>, first_frame: bool) -> DialogResult {
        self.poll();
        let p = palette(ui.ctx());
        ui.label(widgets::title(&p, format!("Compare with {}", self.other)));
        ui.add_space(2.0);
        let this = if self.unsaved > 0 {
            let s = if self.unsaved == 1 { "" } else { "s" };
            format!(
                "{} (open, with {} unsaved change{s})",
                self.this, self.unsaved
            )
        } else {
            format!("{} (open)", self.this)
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("−").color(p.danger).strong());
            ui.label(widgets::meta(&p, this));
            ui.add_space(8.0);
            ui.label(RichText::new("+").color(p.success).strong());
            ui.label(widgets::meta(&p, &self.other));
        });
        ui.add_space(12.0);

        let max_h = (ui.ctx().content_rect().height() * 0.62).max(180.0);
        match &self.state {
            State::Loading(_) => {
                ui.allocate_ui(egui::vec2(ui.available_width(), 120.0), |ui| {
                    widgets::busy(ui, &format!("Reading {}…", self.other));
                });
            }
            State::Failed(e) => {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Couldn't compare: {e}.")).color(p.danger),
                    )
                    .wrap(),
                );
            }
            State::Ready(c) => {
                let mut sections: Vec<Section> = c.sections.iter().map(|(s, _)| *s).collect();
                sections.push(Section::Raw);
                let section = *self.section.get_or_insert_with(|| {
                    // Open on the first section with a difference.
                    sections
                        .iter()
                        .copied()
                        .find(|s| c.differences(*s) > 0)
                        .unwrap_or(sections[0])
                });
                ui.horizontal(|ui| {
                    for s in &sections {
                        let n = c.differences(*s);
                        let text = if n == 0 {
                            s.title().to_string()
                        } else {
                            format!("{}  {n}", s.title())
                        };
                        let what = match n {
                            0 => "no differences".to_string(),
                            1 => "1 difference".to_string(),
                            n => format!("{n} differences"),
                        };
                        let r = ui
                            .selectable_label(section == *s, text)
                            .accessible_name(format!("{}, {what}", s.title()));
                        if r.clicked() {
                            self.section = Some(*s);
                        }
                    }
                    if section != Section::Raw {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.checkbox(&mut self.show_unchanged, "Show unchanged");
                        });
                    }
                });
                widgets::divider(ui);
                ui.add_space(6.0);
                if section == Section::Raw {
                    raw_diff(ui, &p, c, max_h);
                } else {
                    table(
                        ui,
                        &p,
                        c.rows(section),
                        self.show_unchanged,
                        max_h,
                        &self.column,
                    );
                }
            }
        }

        ui.add_space(14.0);
        let mut result = DialogResult::Open;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let close = ui.add(PrimaryButton::new("Close"));
            if first_frame {
                close.request_focus();
            }
            if close.clicked() {
                result = DialogResult::Close;
            }
        });
        result
    }
}

enum Line<'a> {
    Group(&'a str),
    Row(&'a Row),
}

fn table(ui: &mut Ui, p: &Palette, rows: &[Row], show_unchanged: bool, max_h: f32, other: &str) {
    let shown: Vec<&Row> = rows
        .iter()
        .filter(|r| show_unchanged || r.differs())
        .collect();
    if shown.is_empty() {
        ui.allocate_ui(egui::vec2(ui.available_width(), 90.0), |ui| {
            ui.add_space(16.0);
            ui.label(RichText::new("No differences here.").color(p.text));
            if !rows.is_empty() {
                ui.label(widgets::meta(
                    p,
                    "Turn on Show unchanged to see every value.",
                ));
            }
        });
        return;
    }
    let mut lines = Vec::new();
    let mut group: Option<&str> = None;
    for r in shown {
        if r.group.as_deref() != group {
            group = r.group.as_deref();
            if let Some(g) = group {
                lines.push(Line::Group(g));
            }
        }
        lines.push(Line::Row(r));
    }

    let w = ui.available_width();
    let sign_w = 28.0;
    let value_w = ((w - sign_w) * 0.3).clamp(120.0, 300.0);
    let label_w = w - sign_w - 2.0 * value_w;
    // Header.
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 24.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let font = crate::fonts::role::label().resolve(ui.style());
    let body = egui::TextStyle::Body.resolve(ui.style());
    let section_font = crate::fonts::role::section().resolve(ui.style());
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let header = |x: f32, text: &str| {
        painter.text(
            egui::pos2(rect.left() + x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            text.to_uppercase(),
            font.clone(),
            p.text_secondary,
        );
    };
    header(sign_w, "Entry");
    header(sign_w + label_w, "Open save");
    let other_short = crate::editor::humanize::truncate(other, 28);
    header(sign_w + label_w + value_w, &other_short);

    egui::ScrollArea::vertical()
        .max_height(max_h)
        .auto_shrink([false, true])
        .show_rows(ui, ROW_H, lines.len(), |ui, range| {
            for line in &lines[range] {
                let (rect, response) = ui.allocate_exact_size(egui::vec2(w, ROW_H), Sense::hover());
                let painter = ui.painter_at(rect);
                let y = rect.center().y;
                match line {
                    Line::Group(g) => {
                        painter.text(
                            egui::pos2(rect.left() + sign_w, y + 2.0),
                            egui::Align2::LEFT_CENTER,
                            *g,
                            section_font.clone(),
                            p.text,
                        );
                        response
                            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, *g));
                    }
                    Line::Row(row) => {
                        let (glyph, color, meaning) = sign(p, row);
                        if row.differs() {
                            painter.rect_filled(rect, 3, mix(color, p.raised, 0.10));
                        }
                        painter.text(
                            egui::pos2(rect.left() + sign_w / 2.0, y),
                            egui::Align2::CENTER_CENTER,
                            glyph,
                            body.clone(),
                            color,
                        );
                        let clip = |x: f32, width: f32| {
                            painter.with_clip_rect(Rect::from_min_max(
                                egui::pos2(rect.left() + x, rect.top()),
                                egui::pos2(rect.left() + x + width - 8.0, rect.bottom()),
                            ))
                        };
                        clip(sign_w, label_w).text(
                            egui::pos2(rect.left() + sign_w, y),
                            egui::Align2::LEFT_CENTER,
                            &row.label,
                            body.clone(),
                            p.text,
                        );
                        let value = |x: f32, v: &Option<String>, strong: bool| {
                            let (text, color) = match v {
                                Some(v) => (
                                    crate::editor::humanize::truncate(v, 40),
                                    if strong { p.text } else { p.text_secondary },
                                ),
                                None => ("Not in this save".to_string(), p.text_secondary),
                            };
                            clip(x, value_w).text(
                                egui::pos2(rect.left() + x, y),
                                egui::Align2::LEFT_CENTER,
                                text,
                                mono.clone(),
                                color,
                            );
                        };
                        let differs = row.differs();
                        value(sign_w + label_w, &row.a, differs);
                        value(sign_w + label_w + value_w, &row.b, differs);
                        let name = format!(
                            "{}: {} in the open save, {} in the other file, {meaning}",
                            row.label,
                            row.a.as_deref().unwrap_or("missing"),
                            row.b.as_deref().unwrap_or("missing"),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Label, true, &name)
                        });
                        let full = row.a.as_ref().is_some_and(|v| v.chars().count() > 40)
                            || row.b.as_ref().is_some_and(|v| v.chars().count() > 40);
                        if full {
                            response.on_hover_ui(|ui| {
                                ui.set_max_width(420.0);
                                ui.label(format!(
                                    "Open save: {}\nOther: {}",
                                    row.a.as_deref().unwrap_or("missing"),
                                    row.b.as_deref().unwrap_or("missing")
                                ));
                            });
                        }
                    }
                }
            }
        });
}

fn raw_diff(ui: &mut Ui, p: &Palette, c: &Comparison, max_h: f32) {
    if c.raw.len() == 1 && c.raw[0].line == NO_DIFFERENCES {
        ui.allocate_ui(egui::vec2(ui.available_width(), 90.0), |ui| {
            ui.add_space(16.0);
            ui.label(RichText::new("The raw data is the same in both files.").color(p.text));
        });
        return;
    }
    let w = ui.available_width();
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    egui::ScrollArea::vertical()
        .max_height(max_h)
        .auto_shrink([false, true])
        .show_rows(ui, RAW_ROW_H, c.raw.len(), |ui, range| {
            for line in &c.raw[range] {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(w, RAW_ROW_H), Sense::hover());
                let painter = ui.painter_at(rect);
                let y = rect.center().y;
                let (glyph, color, what) = match line.kind {
                    LineKind::Added => ("+", Some(p.success), "added"),
                    LineKind::Removed => ("−", Some(p.danger), "removed"),
                    LineKind::Context => (" ", None, "same"),
                    LineKind::Hunk => ("", None, "folded"),
                };
                if line.kind == LineKind::Hunk {
                    let text = line
                        .line
                        .trim_start_matches("@@ ")
                        .trim_end_matches(" @@")
                        .to_string();
                    painter.hline(rect.x_range(), y, egui::Stroke::new(1.0, p.divider));
                    let galley =
                        painter.layout_no_wrap(text.clone(), mono.clone(), p.text_secondary);
                    let pad = Rect::from_center_size(
                        egui::pos2(rect.left() + 28.0 + galley.size().x / 2.0 + 6.0, y),
                        galley.size() + egui::vec2(12.0, 2.0),
                    );
                    painter.rect_filled(pad, 3, p.raised);
                    painter.galley(pad.center() - galley.size() / 2.0, galley, p.text_secondary);
                    response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
                    continue;
                }
                if let Some(c) = color {
                    painter.rect_filled(rect, 0, mix(c, p.raised, 0.12));
                }
                painter.text(
                    egui::pos2(rect.left() + 12.0, y),
                    egui::Align2::CENTER_CENTER,
                    glyph,
                    mono.clone(),
                    color.unwrap_or(p.text_secondary),
                );
                painter.text(
                    egui::pos2(rect.left() + 28.0, y),
                    egui::Align2::LEFT_CENTER,
                    &line.line,
                    mono.clone(),
                    if color.is_some() {
                        p.text
                    } else {
                        p.text_secondary
                    },
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Label,
                        true,
                        format!("{what}: {}", line.line.trim()),
                    )
                });
            }
        });
}
