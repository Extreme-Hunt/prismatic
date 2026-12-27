//! The Compare page: the open save next to another file of the same engine
//! (a backup, another save, or any file from disk). The other file is read
//! and compared on a background task, again whenever the open save changes.
//! One table lists every value that differs, with both values side by side;
//! "Raw lines" shows the raw data as a line diff.

use super::{cells, sheet};
use crate::actions::{AppAction, EditorAction};
use crate::editor::compare::{compare, Comparison, Row, Section};
use crate::editor::humanize::truncate;
use crate::editor::linediff::{LineKind, NO_DIFFERENCES};
use crate::editor::model::Document;
use crate::tasks::{self, Task};
use crate::theme::{mix, palette, Palette};
use crate::widgets;
use egui::{Align2, Rect, RichText, Sense, Ui};
use prismatic_core::engines::EnginePlugin;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ROW_H: f32 = 36.0;
const RAW_ROW_H: f32 = 20.0;
const MAX_WIDTH: f32 = 980.0;

/// A file to compare with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    /// How the list names it ("Backup from 27 Dec 14:02").
    pub label: String,
    /// Its column heading ("Backup", or the file name).
    pub column: String,
}

pub struct ComparePage {
    target: Option<Target>,
    /// What the running task or the result is for.
    key: Option<(PathBuf, u64)>,
    task: Option<Task<Result<Comparison, String>>>,
    result: Option<Result<Box<Comparison>, String>>,
    raw: bool,
    show_unchanged: bool,
}

impl ComparePage {
    pub fn new(show_unchanged: bool) -> Self {
        Self {
            target: None,
            key: None,
            task: None,
            result: None,
            raw: false,
            show_unchanged,
        }
    }

    pub fn has_target(&self) -> bool {
        self.target.is_some()
    }

    pub fn set_target(&mut self, target: Target) {
        if self.target.as_ref() != Some(&target) {
            self.target = Some(target);
            self.result = None;
        }
    }

    /// Read and compare when the file or the open save changed.
    fn update(
        &mut self,
        ctx: &egui::Context,
        plugin: &Arc<dyn EnginePlugin>,
        game_dir: &Path,
        doc: &Document,
    ) {
        if let Some(task) = &mut self.task {
            let result = match task.poll().result {
                None if task.is_finished() => {
                    Some(Err("the comparison stopped unexpectedly".into()))
                }
                r => r,
            };
            if let Some(r) = result {
                self.task = None;
                self.result = Some(r.map(Box::new));
            }
        }
        let Some(target) = &self.target else {
            return;
        };
        let key = (target.path.clone(), doc.revision());
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let (plugin, dir, path) = (Arc::clone(plugin), game_dir.to_path_buf(), key.0.clone());
        let open = doc.data().clone();
        self.key = Some(key);
        self.task = Some(tasks::spawn(ctx, "compare", move |_| {
            let theirs = plugin
                .parse_save(&path, &dir)
                .map_err(|e| format!("this file can't be read as a save of this game ({e})"))?;
            Ok(compare(&open, &theirs))
        }));
    }

    /// The page. `targets` are the files offered in the list: backups, then
    /// the game's other saves.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        doc: &Document,
        plugin: &Arc<dyn EnginePlugin>,
        game_dir: &Path,
        targets: &[Target],
        query: &str,
        actions: &mut Vec<AppAction>,
    ) {
        let p = palette(ui.ctx());
        self.update(ui.ctx(), plugin, game_dir, doc);
        let values = match &self.result {
            Some(Ok(c)) => Some(c.sections.iter().map(|(s, _)| c.differences(*s)).sum()),
            _ => None,
        };
        let has_sections = matches!(&self.result, Some(Ok(c)) if !c.sections.is_empty());
        sheet::heading(ui, "Compare", |ui| {
            ui.label(RichText::new("the open save with").color(p.text_secondary));
            self.picker(ui, targets, actions);
            if has_sections {
                ui.add_space(8.0);
                let n: usize = values.unwrap_or(0);
                let text = format!("Values {}", cells::group(n as i64));
                let name = format!("Values, {n} different");
                let options = [(text.as_str(), name.as_str()), ("Raw lines", "Raw lines")];
                if let Some(i) = widgets::segmented(ui, &options, usize::from(self.raw)) {
                    self.raw = i == 1;
                }
                if !self.raw {
                    ui.add_space(8.0);
                    widgets::checkbox(ui, &mut self.show_unchanged, "Show unchanged");
                }
            }
            if self.task.is_some() && self.result.is_some() {
                ui.add(egui::Spinner::new().size(14.0).color(p.text_secondary));
            }
        });
        let Some(target) = &self.target else {
            let text = "There is no backup or other save to compare with yet. Choose \u{201c}Another file…\u{201d} in the list above.";
            ui.add(egui::Label::new(RichText::new(text).color(p.text_secondary)).wrap());
            return;
        };
        match &self.result {
            None => widgets::busy(ui, "Reading the other save…"),
            Some(Err(e)) => {
                let text = format!("Couldn't compare: {e}.");
                ui.add(egui::Label::new(RichText::new(text).color(p.danger)).wrap());
            }
            Some(Ok(c)) if self.raw || c.sections.is_empty() => raw_diff(ui, &p, c),
            Some(Ok(c)) => {
                if table(ui, &p, c, self.show_unchanged, &target.column, query) {
                    self.show_unchanged = true;
                }
            }
        }
    }

    fn picker(&self, ui: &mut Ui, targets: &[Target], actions: &mut Vec<AppAction>) {
        let current = self.target.as_ref().map_or("Choose a file", |t| &t.label);
        egui::ComboBox::from_id_salt("compare_target")
            .selected_text(current)
            .width(230.0)
            .height(360.0)
            .truncate()
            .show_ui(ui, |ui| {
                for t in targets {
                    let on = self.target.as_ref().is_some_and(|c| c.path == t.path);
                    if ui.selectable_label(on, &t.label).clicked() && !on {
                        actions.push(AppAction::Editor(EditorAction::CompareWith {
                            path: t.path.clone(),
                            label: t.label.clone(),
                            column: t.column.clone(),
                        }));
                    }
                }
                if !targets.is_empty() {
                    ui.separator();
                }
                if ui.selectable_label(false, "Another file…").clicked() {
                    actions.push(AppAction::Editor(EditorAction::CompareFile));
                }
            })
            .response
            .accessible_name(format!("Compare with: {current}"));
    }
}

/// "Arden, Level", or "Potion".
fn row_label(section: Section, row: &Row) -> String {
    match (&row.group, section) {
        (Some(g), Section::Party) => format!("{g}, {}", row.label),
        _ => row.label.clone(),
    }
}

/// 1200 → "1,200"; anything that isn't a whole number stays as it is.
fn shown_value(v: &str) -> String {
    v.parse::<i64>()
        .map_or_else(|_| truncate(v, 60), cells::group)
}

/// "Variables and switches are the same in both."
fn same_note(c: &Comparison) -> Option<String> {
    let same: Vec<&str> = c
        .sections
        .iter()
        .filter(|(s, _)| c.differences(*s) == 0)
        .map(|(s, _)| s.title())
        .collect();
    let list = match same.as_slice() {
        [] => return None,
        [one] => one.to_string(),
        [first, middle @ .., last] => {
            let mut list = first.to_string();
            for name in middle {
                list.push_str(", ");
                list.push_str(&name.to_lowercase());
            }
            format!("{list} and {}", last.to_lowercase())
        }
    };
    let verb = match same.as_slice() {
        ["Party" | "Inventory"] => "is",
        _ => "are",
    };
    Some(format!("{list} {verb} the same in both."))
}

/// The values side by side. Returns true when "Show every value" was
/// pressed.
fn table(
    ui: &mut Ui,
    p: &Palette,
    c: &Comparison,
    show_unchanged: bool,
    column: &str,
    query: &str,
) -> bool {
    let q = query.trim().to_lowercase();
    let lines: Vec<(Section, &Row)> = c
        .sections
        .iter()
        .flat_map(|(s, rows)| rows.iter().map(|r| (*s, r)))
        .filter(|(_, r)| show_unchanged || r.differs())
        .filter(|(s, r)| q.is_empty() || row_label(*s, r).to_lowercase().contains(&q))
        .collect();
    if lines.is_empty() {
        if !q.is_empty() {
            let text = format!("No differences match \u{201c}{}\u{201d}.", query.trim());
            ui.label(RichText::new(text).color(p.text));
            return false;
        }
        ui.label(RichText::new("Every value is the same in both saves.").color(p.text));
        ui.add_space(4.0);
        return ui.button("Show every value").clicked();
    }
    let note = same_note(c).filter(|_| !show_unchanged && q.is_empty());
    sheet::table(ui, MAX_WIDTH, |ui| {
        let w = ui.available_width();
        let section_w = (w * 0.18).clamp(96.0, 176.0);
        let value_w = (w * 0.24).clamp(130.0, 235.0);
        let label_w = w - section_w - 2.0 * value_w;
        let columns = |rect| widgets::columns(rect, [section_w, label_w, value_w, value_w]);
        let put = |ui: &mut Ui, rect: Rect, text: RichText, right: bool| {
            widgets::put(ui, rect, |ui| sheet::text_cell(ui, text, right));
        };
        let size = egui::vec2(w, sheet::HEAD_H);
        let (head, _) = ui.allocate_exact_size(size, Sense::hover());
        sheet::bottom_line(ui, p, head);
        let other = truncate(column, 28);
        let titles = ["Section", "Value", "Open save", other.as_str()];
        for (i, (rect, text)) in columns(head).into_iter().zip(titles).enumerate() {
            put(ui, rect, widgets::label(p, text), i >= 2);
        }
        let footer = if note.is_some() { 40.0 } else { 0.0 };
        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height((ui.available_height() - footer).max(ROW_H))
            .show_rows(ui, ROW_H, lines.len(), |ui, range| {
                for (section, row) in &lines[range] {
                    let size = egui::vec2(w, ROW_H);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
                    line(ui, p, *section, row, columns(rect));
                    sheet::bottom_line(ui, p, rect);
                    let name = format!(
                        "{}: {} in the open save, {} in the other file, {}",
                        row_label(*section, row),
                        row.a.as_deref().unwrap_or("missing"),
                        row.b.as_deref().unwrap_or("missing"),
                        if row.differs() { "differs" } else { "same" },
                    );
                    response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
                    let long = |v: &Option<String>| v.as_ref().is_some_and(|v| v.len() > 24);
                    if long(&row.a) || long(&row.b) {
                        response.on_hover_ui(|ui| {
                            ui.set_max_width(420.0);
                            ui.label(format!(
                                "Open save: {}\n{column}: {}",
                                row.a.as_deref().unwrap_or("missing"),
                                row.b.as_deref().unwrap_or("missing")
                            ));
                        });
                    }
                }
            });
        if let Some(note) = note {
            ui.add_space(12.0);
            ui.label(RichText::new(note).color(p.text_secondary));
        }
    });
    false
}

fn line(ui: &Ui, p: &Palette, section: Section, row: &Row, columns: [Rect; 4]) {
    let sans = egui::FontId::proportional(14.0);
    let mono = egui::FontId::monospace(14.0);
    let text = |rect: Rect, text: String, font: &egui::FontId, color, right: bool| {
        let mut job = egui::text::LayoutJob::simple_singleline(text, font.clone(), color);
        let inside = rect.shrink2(egui::vec2(sheet::PAD, 0.0));
        job.wrap = egui::text::TextWrapping::truncate_at_width(inside.width().max(0.0));
        let galley = ui.painter().layout_job(job);
        let align = if right {
            Align2::RIGHT_CENTER
        } else {
            Align2::LEFT_CENTER
        };
        let at = align.align_size_within_rect(galley.size(), inside);
        ui.painter().galley(at.min, galley, color);
    };
    let [a, b, open, other] = columns;
    let title = section.title().to_string();
    text(a, title, &sans, p.text_secondary, false);
    text(b, row_label(section, row), &sans, p.text, false);
    for (rect, value, color) in [(open, &row.a, p.text), (other, &row.b, p.text_secondary)] {
        sheet::left_line(ui, p, rect);
        match value {
            Some(v) => text(rect, shown_value(v), &mono, color, true),
            None => text(rect, "Not in this save".into(), &sans, p.faint, true),
        }
    }
}

fn raw_diff(ui: &mut Ui, p: &Palette, c: &Comparison) {
    if c.raw.len() == 1 && c.raw[0].line == NO_DIFFERENCES {
        ui.label(RichText::new("The raw data is the same in both files.").color(p.text));
        return;
    }
    ui.label(widgets::meta(
        p,
        "− only in the open save, + only in the other file",
    ));
    ui.add_space(4.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    let w = ui.available_width();
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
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
                    painter.rect_filled(pad, 3, p.canvas);
                    painter.galley(pad.center() - galley.size() / 2.0, galley, p.text_secondary);
                    response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
                    continue;
                }
                if let Some(c) = color {
                    painter.rect_filled(rect, 0, mix(c, p.canvas, 0.12));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row(a: &str, b: &str) -> Row {
        Row {
            group: Some("Arden".into()),
            label: "Level".into(),
            a: Some(a.into()),
            b: Some(b.into()),
        }
    }

    #[test]
    fn notes_name_the_sections_without_differences() {
        let c = Comparison {
            sections: vec![
                (Section::Party, vec![row("1", "2")]),
                (Section::Variables, vec![]),
                (Section::Switches, vec![row("1", "1")]),
            ],
            raw: vec![],
        };
        assert_eq!(
            same_note(&c).as_deref(),
            Some("Variables and switches are the same in both.")
        );
        assert_eq!(row_label(Section::Party, &row("1", "2")), "Arden, Level");
        assert_eq!(shown_value("99999"), "99,999");
        assert_eq!(shown_value("ON"), "ON");
    }
}
