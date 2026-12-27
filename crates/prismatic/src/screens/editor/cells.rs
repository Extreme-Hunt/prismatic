//! Editable values and the small pieces every section uses: the text field
//! that keeps what was typed until it can be used, value parsers and the
//! search-result empty state. [`super::sheet`] puts these fields in tables.

use crate::editor::model::Document;
use crate::fonts::role;
use crate::theme::palette;
use crate::widgets;
use egui::{Color32, Id, Margin, Response, RichText, Stroke, TextEdit, Ui};
use serde_json::Value;

/// Space between a field's edge and its text.
pub const PAD: f32 = 10.0;

/// How a cell looks and what it accepts.
#[derive(Clone, Copy)]
pub struct CellStyle {
    /// Right-aligned with tabular figures.
    pub numeric: bool,
    /// IBM Plex Mono (raw values, JSON).
    pub mono: bool,
    /// Drawn as a field with an outline; otherwise the table cell around it
    /// is the frame.
    pub framed: bool,
    /// SemiBold: names, and values that have changed.
    pub strong: bool,
    /// The text's colour, when it isn't the ordinary one.
    pub color: Option<Color32>,
    pub width: f32,
}

impl CellStyle {
    pub fn number(width: f32) -> Self {
        Self {
            numeric: true,
            mono: false,
            framed: false,
            strong: false,
            color: None,
            width,
        }
    }

    pub fn json(width: f32) -> Self {
        Self {
            numeric: false,
            mono: true,
            framed: false,
            strong: false,
            color: None,
            width,
        }
    }

    pub fn text(width: f32) -> Self {
        Self {
            numeric: false,
            mono: false,
            framed: false,
            strong: false,
            color: None,
            width,
        }
    }

    pub fn framed(mut self) -> Self {
        self.framed = true;
        self
    }

    pub fn strong(mut self) -> Self {
        self.strong = true;
        self
    }
}

/// Text being typed into a cell, kept until it is committed or reverted.
#[derive(Clone, Default)]
struct Draft {
    text: String,
    error: Option<String>,
}

pub struct CellOutput {
    /// A valid new value, once the field was left (Enter, Tab or a click
    /// elsewhere). Esc reverts instead.
    pub committed: Option<Value>,
    /// Why the typed text can't be used; the text stays in the field.
    pub error: Option<String>,
    pub response: Response,
}

/// An editable value. `display` is the value as text; `parse` turns typed
/// text into a value or explains why it can't. `name` is the accessible
/// name ("Gold", "Potion quantity").
pub fn cell(
    ui: &mut Ui,
    id: Id,
    display: &str,
    style: CellStyle,
    name: &str,
    parse: &dyn Fn(&str) -> Result<Value, String>,
) -> CellOutput {
    let p = palette(ui.ctx());
    let draft_id = id.with("draft");
    let mut draft: Option<Draft> = ui.data(|d| d.get_temp(draft_id));
    let mut text = draft
        .as_ref()
        .map(|d| d.text.clone())
        .unwrap_or_else(|| display.to_string());
    let error = draft.as_ref().and_then(|d| d.error.clone());

    let previous = ui.ctx().read_response(id);
    let focused = ui.memory(|m| m.has_focus(id));
    let hovered = previous.as_ref().is_some_and(|r| r.hovered());
    let enabled = ui.is_enabled();

    let stroke = if error.is_some() {
        Stroke::new(1.0, p.danger)
    } else if focused {
        Stroke::new(1.0, p.focus)
    } else if hovered && enabled {
        Stroke::new(1.0, p.text_secondary)
    } else {
        Stroke::new(1.0, p.control_outline)
    };
    let frame = if style.framed {
        egui::Frame::new()
            .fill(p.canvas)
            .stroke(stroke)
            .corner_radius(crate::theme::RADIUS)
    } else {
        egui::Frame::new()
    }
    .inner_margin(Margin::symmetric(PAD as i8, 0));

    let font = match (style.numeric || style.mono, style.strong) {
        (true, false) => role::numeric(),
        (true, true) => role::numeric_strong(),
        (false, true) => role::section(),
        (false, false) => egui::TextStyle::Body,
    };
    let height = if style.framed {
        ui.spacing().interact_size.y
    } else {
        ui.available_height().min(40.0)
    };
    let mut edit = TextEdit::singleline(&mut text)
        .id(id)
        .frame(frame)
        .font(font)
        .text_color(style.color.unwrap_or(p.text))
        .desired_width(style.width.max(8.0))
        .clip_text(true)
        // The whole cell takes the click.
        .min_size(egui::vec2(0.0, height))
        .align(egui::Align2::LEFT_CENTER);
    if style.numeric {
        edit = edit.align(egui::Align2::RIGHT_CENTER);
    }
    // A field is at least as high as a button, which rows needn't be.
    let button_height = std::mem::replace(&mut ui.spacing_mut().interact_size.y, height);
    let output = edit.show(ui);
    ui.spacing_mut().interact_size.y = button_height;
    let response = output.response.response.clone();
    let accessible = match &error {
        Some(e) => format!("{name}, {e}"),
        None => name.to_string(),
    };
    let response = response.accessible_name(accessible);

    let mut committed = None;
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if response.changed() {
        draft = Some(Draft {
            text: text.clone(),
            error: None,
        });
    }
    if response.lost_focus() {
        if escape {
            draft = None;
        } else if let Some(d) = &draft {
            match parse(d.text.trim()) {
                Ok(v) => {
                    committed = Some(v);
                    draft = None;
                }
                Err(e) => {
                    draft = Some(Draft {
                        text: d.text.clone(),
                        error: Some(e),
                    });
                }
            }
        }
    }
    let error = draft.as_ref().and_then(|d| d.error.clone());
    ui.data_mut(|d| match &draft {
        Some(draft) => {
            d.insert_temp(draft_id, draft.clone());
        }
        None => d.remove::<Draft>(draft_id),
    });
    let response = match &error {
        Some(e) => response.on_hover_text(RichText::new(e).color(p.danger)),
        None => response,
    };
    CellOutput {
        committed,
        error,
        response,
    }
}

/// Throw away a cell's typed text (after undo, reload or discard).
pub fn clear_drafts(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_by_type::<Draft>());
}

/// Whether the text typed into cell `id` was refused.
pub fn has_error(ctx: &egui::Context, id: Id) -> bool {
    ctx.data(|d| {
        d.get_temp::<Draft>(id.with("draft"))
            .is_some_and(|d| d.error.is_some())
    })
}

/// What the value at `pointer` was, if it has changed: numbers with
/// thousands separators, text as it is.
pub fn old_text(doc: &Document, pointer: &str) -> Option<String> {
    doc.differs(pointer).then(|| match doc.original(pointer) {
        None | Some(Value::Null) => "none".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.as_f64().map_or_else(|| v.to_string(), grouped),
    })
}

/// A number for display with thousands separators: 5320 → "5,320".
pub fn grouped(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        group(x as i64)
    } else {
        number_text(x)
    }
}

/// A JSON value as cell text.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        v => v.to_string(),
    }
}

/// A number for display: whole numbers without ".0".
pub fn number_text(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

fn digits(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, ',' | '_' | ' ' | '\u{a0}'))
        .collect()
}

/// A whole number from `min` to `max`, written as JSON.
pub fn parse_int(text: &str, min: i64, max: i64) -> Result<Value, String> {
    match digits(text).parse::<i64>() {
        Ok(n) if (min..=max).contains(&n) => Ok(Value::from(n)),
        _ => Err(format!(
            "Enter a whole number from {} to {}.",
            group(min),
            group(max)
        )),
    }
}

/// Any number, kept as a JSON float so it compares equal to the loaded
/// value (stats are stored as floats in `SaveData`).
pub fn parse_float(text: &str) -> Result<Value, String> {
    match digits(text).parse::<f64>() {
        Ok(x) if x.is_finite() => Ok(serde_json::json!(x)),
        _ => Err("Enter a number.".into()),
    }
}

/// A variable value, typed as JSON (`12`, `true`, `"text"`, `[1, 2]`).
/// Text that isn't JSON is stored as a string when the variable already
/// holds a string, as 1.x did; for a number, switch or list it is refused
/// so a typo can't silently change the variable's type.
pub fn parse_variable(text: &str, current: &Value) -> Result<Value, String> {
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return Ok(v);
    }
    if current.is_string() {
        return Ok(Value::String(text.to_string()));
    }
    Err(format!(
        "Not a value. Use a number, true or false, or text in \"quotes\". The save still has {}.",
        crate::editor::humanize::truncate(&value_text(current), 40)
    ))
}

/// 1234567 → "1,234,567".
pub fn group(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// "No items match "xyz"." with a Clear search button. Returns true when
/// the button was pressed.
pub fn no_matches(ui: &mut Ui, what: &str, query: &str) -> bool {
    let p = palette(ui.ctx());
    ui.add_space(16.0);
    ui.label(RichText::new(format!("No {what} match \u{201c}{query}\u{201d}.")).color(p.text));
    ui.add_space(4.0);
    ui.button("Clear search").clicked()
}

/// A short muted explanation under a section heading.
pub fn note(ui: &mut Ui, text: &str) {
    let p = palette(ui.ctx());
    ui.add(egui::Label::new(widgets::meta(&p, text)).wrap());
}

/// The count in a section header: "12 of 340".
pub fn count_label(ui: &mut Ui, shown: usize, total: usize) {
    let p = palette(ui.ctx());
    let text = if shown == total {
        group(total as i64)
    } else {
        format!("{} of {}", group(shown as i64), group(total as i64))
    };
    ui.label(
        RichText::new(text)
            .text_style(role::numeric_meta())
            .color(p.text_secondary),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_parse_with_separators() {
        assert_eq!(parse_int("1,200", 0, 10_000), Ok(json!(1200)));
        assert!(parse_int("-1", 0, 10).is_err());
        assert!(parse_int("ten", 0, 10).is_err());
        assert_eq!(parse_float("12.5"), Ok(json!(12.5)));
        assert_eq!(parse_float("100"), Ok(json!(100.0)));
        assert_eq!(group(-1234567), "-1,234,567");
        assert_eq!(number_text(100.0), "100");
        assert_eq!(number_text(2.5), "2.5");
    }

    #[test]
    fn variable_values_keep_their_type() {
        assert_eq!(parse_variable("5", &json!(1)), Ok(json!(5)));
        assert_eq!(parse_variable("\"hi\"", &json!(1)), Ok(json!("hi")));
        assert_eq!(parse_variable("hello", &json!("x")), Ok(json!("hello")));
        assert!(parse_variable("hello", &json!(3)).is_err());
        assert_eq!(parse_variable("[1,2]", &json!(null)), Ok(json!([1, 2])));
    }
}
