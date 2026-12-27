//! Small shared widgets: the primary button, icon buttons with accessible
//! names, clickable rows and cards, engine logos, text helpers, and the
//! keyboard focus ring.

use crate::fonts::{self, role};
use crate::theme::{mix, palette, Palette, RADIUS};
use egui::{
    Color32, FontId, Id, InnerResponse, Margin, Response, RichText, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, Widget, WidgetInfo,
};
use std::sync::Arc;

/// Text in the secondary colour at the meta size (sizes, dates, paths).
pub fn meta(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .text_style(role::meta())
        .color(p.text_secondary)
}

/// A column heading or group name: 13 / 600, secondary colour.
pub fn label(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .text_style(role::label())
        .color(p.text_secondary)
}

pub fn section(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .text_style(role::section())
        .color(p.text)
}

pub fn subtitle(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .text_style(role::subtitle())
        .color(p.text)
}

pub fn title(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text).text_style(role::title()).color(p.text)
}

/// The name of something that opens when clicked.
pub fn link(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .text_style(role::section())
        .color(p.focus)
        .underline()
}

pub fn mono_meta(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .font(FontId::monospace(13.0))
        .color(p.text_secondary)
}

/// The accent-filled button for the main action of a screen or dialog.
pub struct PrimaryButton {
    text: String,
    icon: Option<&'static str>,
    danger: bool,
    min_height: f32,
}

impl PrimaryButton {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            icon: None,
            danger: false,
            min_height: 32.0,
        }
    }

    pub fn min_height(mut self, height: f32) -> Self {
        self.min_height = height;
        self
    }

    /// Red instead of the accent: the button destroys something.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }
}

impl Widget for PrimaryButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = palette(ui.ctx());
        let enabled = ui.is_enabled();
        let (base, ink) = if !enabled {
            (Color32::TRANSPARENT, p.text)
        } else if self.danger {
            (p.danger_fill, Color32::WHITE)
        } else {
            (p.accent, p.on_accent)
        };
        let mut job = egui::text::LayoutJob::default();
        let format = |font: FontId| egui::TextFormat {
            font_id: font,
            color: ink,
            valign: egui::Align::Center,
            ..Default::default()
        };
        if let Some(icon) = self.icon {
            job.append(icon, 0.0, format(FontId::new(16.0, fonts::icons())));
            job.append(
                &self.text,
                8.0,
                format(FontId::new(14.0, fonts::semibold())),
            );
        } else {
            job.append(
                &self.text,
                0.0,
                format(FontId::new(14.0, fonts::semibold())),
            );
        }
        let galley = ui.painter().layout_job(job);
        let pad = egui::vec2(18.0, 4.0);
        let size = egui::vec2(
            galley.size().x + 2.0 * pad.x,
            (galley.size().y + 2.0 * pad.y).max(self.min_height),
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &self.text));
        if ui.is_rect_visible(rect) {
            // Hover and press move away from the text colour, so the text
            // never loses contrast.
            let away = if ink == Color32::WHITE {
                Color32::BLACK
            } else {
                Color32::WHITE
            };
            let fill = if !enabled {
                base
            } else if response.is_pointer_button_down_on() {
                mix(away, base, 0.22)
            } else if response.hovered() {
                mix(away, base, 0.12)
            } else {
                base
            };
            ui.painter().rect_filled(rect, RADIUS, fill);
            if !enabled {
                ui.painter().rect_stroke(
                    rect,
                    RADIUS,
                    Stroke::new(1.0, p.control_outline),
                    StrokeKind::Inside,
                );
            }
            let pos = rect.center() - galley.size() / 2.0;
            ui.painter().galley(pos, galley, ink);
        }
        response
    }
}

/// A square button showing only an icon. `name` is its accessible name and
/// tooltip, so it should say what it does ("Remove … from recent games").
pub fn icon_button(ui: &mut Ui, icon: &str, name: &str) -> Response {
    icon_button_sized(ui, icon, name, 28.0)
}

/// An icon button whose tooltip says more than its accessible name, e.g.
/// "Settings" with the tooltip "Settings (Ctrl+,)".
pub fn icon_button_tip(ui: &mut Ui, icon: &str, name: &str, tip: &str) -> Response {
    let ink = palette(ui.ctx()).text;
    icon_button_inner(ui, icon, name, 34.0, ink).on_hover_text(tip)
}

pub fn icon_button_sized(ui: &mut Ui, icon: &str, name: &str, side: f32) -> Response {
    let ink = palette(ui.ctx()).text;
    icon_button_inner(ui, icon, name, side, ink).on_hover_text(name)
}

/// An icon button on a coloured surface.
pub fn icon_button_color(ui: &mut Ui, icon: &str, name: &str, side: f32, ink: Color32) -> Response {
    icon_button_inner(ui, icon, name, side, ink).on_hover_text(name)
}

fn icon_button_inner(ui: &mut Ui, icon: &str, name: &str, side: f32, ink: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    if ui.is_rect_visible(rect) {
        let hot = enabled && (response.hovered() || response.has_focus());
        if hot {
            let fill = ink.gamma_multiply(0.14);
            ui.painter().rect_filled(rect, RADIUS, fill);
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            icon,
            FontId::new(16.0, fonts::icons()),
            ink,
        );
    }
    response
}

/// A full-width clickable region (a row or card) whose contents can hold
/// other widgets. Hover shows a fill; `selected` shows the
/// selection tint. `name` is the accessible
/// name of the whole region.
pub fn clickable<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    name: &str,
    selected: bool,
    margin: Margin,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    let p = palette(ui.ctx());
    let bg = ui.painter().add(Shape::Noop);
    let InnerResponse { inner, response } = ui.scope_builder(
        UiBuilder::new()
            .id_salt(id_salt)
            .sense(Sense::click())
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            egui::Frame::new()
                .inner_margin(margin)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add_contents(ui)
                })
                .inner
        },
    );
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, name));
    let rect = response.rect;
    let fill = if selected {
        p.selection_tint
    } else if response.hovered() && enabled {
        p.panel
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().set(bg, Shape::rect_filled(rect, 0, fill));
    InnerResponse { inner, response }
}

/// An engine's logo, centred in a box `width` wide and `size` high; square
/// logos are `size` × `size`, banner logos use the full width. Falls back to
/// the engine's initial if there is no logo.
pub fn engine_logo_in(ui: &mut Ui, engine_id: &str, size: f32, width: f32) -> Response {
    let box_size = egui::vec2(width.max(size), size);
    match crate::assets::engine_logo(engine_id) {
        Some(source) => {
            let p = palette(ui.ctx());
            let (rect, response) = ui.allocate_exact_size(box_size, Sense::hover());
            if ui.is_rect_visible(rect) {
                let max = if crate::assets::is_banner_logo(engine_id) {
                    box_size
                } else {
                    egui::vec2(size, size)
                };
                let mut image = egui::Image::new(source)
                    .max_size(max)
                    .maintain_aspect_ratio(true)
                    .show_loading_spinner(false);
                if crate::assets::is_white_logo(engine_id)
                    && p.mode == crate::prefs::ThemeMode::Light
                {
                    image = image.tint(p.text);
                }
                ui.put(rect, image);
            }
            response
        }
        None => {
            let p = palette(ui.ctx());
            let (rect, response) = ui.allocate_exact_size(box_size, Sense::hover());
            let rect = egui::Rect::from_center_size(rect.center(), egui::vec2(size, size));
            ui.painter().rect_filled(rect, RADIUS, p.raised);
            let initial: String = engine_id.chars().take(1).collect::<String>().to_uppercase();
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                initial,
                FontId::new(size * 0.45, fonts::semibold()),
                p.text_secondary,
            );
            response
        }
    }
}

/// An engine's logo in a `size` × `size` box (twice as wide for banners).
pub fn engine_logo(ui: &mut Ui, engine_id: &str, size: f32) -> Response {
    let width = if crate::assets::is_banner_logo(engine_id) {
        size * 2.0
    } else {
        size
    };
    engine_logo_in(ui, engine_id, size, width)
}

/// A horizontal divider line in the divider colour.
pub fn divider(ui: &mut Ui) {
    let p = palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, p.divider);
}

/// A spinner with a short text, for work running in the background.
pub fn busy(ui: &mut Ui, text: &str) {
    let p = palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(14.0).color(p.text_secondary));
        ui.label(RichText::new(text).color(p.text_secondary));
    });
}

/// Draws the 2 px focus ring around the focused widget, but only while the
/// keyboard is in use (like CSS `:focus-visible`), so mouse users don't get
/// rings on everything they click.
#[derive(Debug, Default)]
pub struct FocusRing {
    keyboard: bool,
}

impl FocusRing {
    /// Update from this frame's input: Tab or arrow keys turn the ring on,
    /// pointer presses turn it off.
    pub fn track_input(&mut self, ctx: &egui::Context) {
        ctx.input(|i| {
            for event in &i.events {
                match event {
                    egui::Event::Key {
                        key:
                            egui::Key::Tab
                            | egui::Key::ArrowUp
                            | egui::Key::ArrowDown
                            | egui::Key::ArrowLeft
                            | egui::Key::ArrowRight,
                        pressed: true,
                        ..
                    } => self.keyboard = true,
                    egui::Event::PointerButton { pressed: true, .. } => self.keyboard = false,
                    _ => {}
                }
            }
        });
    }

    pub fn set_keyboard(&mut self, on: bool) {
        self.keyboard = on;
    }

    pub fn paint(&self, ctx: &egui::Context, p: &Arc<Palette>) {
        if !self.keyboard {
            return;
        }
        let Some(id) = ctx.memory(|m| m.focused()) else {
            return;
        };
        if ctx.data(|d| d.get_temp::<Id>(own_ring_id())) == Some(id) {
            return;
        }
        let Some(response) = ctx.read_response(id) else {
            return;
        };
        let painter = ctx
            .layer_painter(response.layer_id)
            .with_clip_rect(response.interact_rect.expand(4.0));
        painter.rect_stroke(
            response.rect.expand(1.0),
            RADIUS + 1,
            Stroke::new(2.0, p.focus),
            StrokeKind::Outside,
        );
    }
}

fn own_ring_id() -> Id {
    Id::unique("prismatic_own_focus_ring")
}

/// Say that the widget `id` draws its own focus mark (table cells), so the
/// ring isn't drawn around it as well.
pub fn draws_own_ring(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.insert_temp(own_ring_id(), id));
}

/// A checkbox: an outlined box, filled with the accent and a tick when on.
/// `text` may be empty; give it an accessible name then.
pub fn checkbox(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let p = palette(ui.ctx());
    let side = ui.spacing().icon_width;
    let gap = if text.is_empty() {
        0.0
    } else {
        ui.spacing().icon_spacing
    };
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        egui::TextStyle::Body.resolve(ui.style()),
        p.text,
    );
    let height = galley.size().y.max(side + 8.0);
    let size = egui::vec2(side + gap + galley.size().x, height);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let (enabled, checked) = (ui.is_enabled(), *on);
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, checked, text));
    if ui.is_rect_visible(rect) {
        let square = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.center().y - side / 2.0),
            Vec2::splat(side),
        );
        paint_check(ui, &p, square, checked, response.hovered() && enabled);
        ui.painter().galley(
            egui::pos2(
                square.right() + gap,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            p.text,
        );
    }
    response
}

fn paint_check(ui: &Ui, p: &Palette, square: egui::Rect, on: bool, hovered: bool) {
    let painter = ui.painter();
    if on {
        painter.rect_filled(square, 2, p.accent);
        painter.rect_stroke(square, 2, Stroke::new(1.0, p.focus), StrokeKind::Inside);
        painter.text(
            square.center(),
            egui::Align2::CENTER_CENTER,
            egui_phosphor::regular::CHECK,
            FontId::new(square.height() - 3.0, fonts::icons()),
            p.on_accent,
        );
    } else {
        let outline = if hovered { p.text } else { p.control_outline };
        painter.rect(
            square,
            2,
            p.canvas,
            Stroke::new(1.0, outline),
            StrokeKind::Inside,
        );
    }
}

/// Joined buttons of which one is chosen. Each option has its text and its
/// accessible name. Returns the option clicked.
pub fn segmented(ui: &mut Ui, options: &[(&str, &str)], current: usize) -> Option<usize> {
    let p = palette(ui.ctx());
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, (text, name)) in options.iter().enumerate() {
            let on = i == current;
            let font = if on {
                FontId::new(14.0, fonts::semibold())
            } else {
                FontId::proportional(14.0)
            };
            // The chosen option is inverted, so it stands out without colour.
            let ink = if on { p.canvas } else { p.text };
            let galley = ui.painter().layout_no_wrap(text.to_string(), font, ink);
            let height = ui.spacing().interact_size.y;
            let size = egui::vec2(galley.size().x + 28.0, height);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let enabled = ui.is_enabled();
            response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, *name));
            let end = |first: bool| if first { RADIUS } else { 0 };
            let (left, right) = (end(i == 0), end(i + 1 == options.len()));
            let radius = egui::CornerRadius {
                nw: left,
                sw: left,
                ne: right,
                se: right,
            };
            let fill = if on {
                p.text
            } else if response.hovered() {
                p.hover
            } else {
                p.canvas
            };
            // Neighbours share one line.
            let mut outline = rect;
            if i > 0 {
                outline.min.x -= 1.0;
            }
            ui.painter().rect(
                outline,
                radius,
                fill,
                Stroke::new(1.0, p.control_outline),
                StrokeKind::Inside,
            );
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, ink);
            if response.clicked() && !on {
                chosen = Some(i);
            }
        }
    });
    chosen
}

/// One line of a side rail: a name and, at the right, how much it holds.
/// `name` is the accessible name ("Inventory, 10").
pub fn rail_item(
    ui: &mut Ui,
    id: Id,
    text: &str,
    count: Option<&str>,
    active: bool,
    name: &str,
) -> Response {
    let p = palette(ui.ctx());
    let size = egui::vec2(ui.available_width(), RAIL_ROW);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, active, name));
    if ui.is_rect_visible(rect) {
        let fill = if active {
            p.hover
        } else if response.hovered() && enabled {
            p.raised
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 0, fill);
        let mut right = rect.right() - 16.0;
        if let Some(count) = count {
            let r = ui.painter().text(
                egui::pos2(right, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                count,
                FontId::monospace(13.0),
                if active { p.text } else { p.text_secondary },
            );
            right = r.left() - 8.0;
        }
        let font = if active {
            FontId::new(14.0, fonts::semibold())
        } else {
            FontId::proportional(14.0)
        };
        let left = rect.left() + 16.0;
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, p.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(
            egui::pos2(left, rect.center().y - galley.size().y / 2.0),
            galley,
            p.text,
        );
    }
    response
}

/// Split a row into columns of these widths, left to right.
pub fn columns<const N: usize>(rect: egui::Rect, widths: [f32; N]) -> [egui::Rect; N] {
    let mut x = rect.left();
    widths.map(|w| {
        let column =
            egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, rect.height()));
        x += w;
        column
    })
}

/// Lay out `add` inside `rect`, centred vertically, from the left.
pub fn put<R>(ui: &mut Ui, rect: egui::Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        add,
    )
    .inner
}

pub const RAIL_WIDTH: f32 = 176.0;
pub const RAIL_ROW: f32 = 36.0;

/// The header of a full-window page: the mark, a title and, at the right,
/// `controls` (drawn right to left).
pub fn page_header<R>(
    ui: &mut Ui,
    title: &str,
    height: f32,
    controls: impl FnOnce(&mut Ui) -> R,
) -> R {
    let p = palette(ui.ctx());
    egui::Panel::top("page_header")
        .exact_size(height)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(p.panel)
                .inner_margin(Margin::symmetric(32, 0)),
        )
        .show(ui, |ui| {
            edge(ui, &p, true);
            ui.horizontal_centered(|ui| {
                ui.add(
                    egui::Image::new(crate::assets::app_mark(p.mode))
                        .fit_to_exact_size(Vec2::splat(32.0))
                        .show_loading_spinner(false),
                );
                ui.add_space(4.0);
                ui.label(self::title(&p, title));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), controls)
                    .inner
            })
            .inner
        })
        .inner
}

/// The hairline at the bottom (or top) edge of a bar.
pub fn edge(ui: &Ui, p: &Palette, bottom: bool) {
    let r = ui.max_rect();
    let y = if bottom {
        r.bottom() - 0.5
    } else {
        r.top() + 0.5
    };
    let screen = ui.ctx().content_rect();
    ui.painter().hline(
        r.left().min(screen.left())..=r.right().max(screen.right()),
        y,
        Stroke::new(1.0, p.divider),
    );
}

/// A stable id for a widget keyed by a string, under a prefix.
pub fn keyed_id(prefix: &str, key: &str) -> Id {
    Id::unique((prefix, key))
}

/// A button with an icon before its text.
pub fn icon_text_button(icon: &str, text: &str) -> egui::Button<'static> {
    egui::Button::new((
        RichText::new(icon.to_string())
            .family(fonts::icons())
            .size(15.0),
        text.to_string(),
    ))
}

/// A decorative icon glyph. It is painted, not added as text, so screen
/// readers don't announce the private-use character; the words next to it
/// carry the meaning.
pub fn icon(ui: &mut Ui, glyph: &str, color: Color32, size: f32) -> Response {
    let font = FontId::new(size, fonts::icons());
    let galley = ui.painter().layout_no_wrap(glyph.to_string(), font, color);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().galley(rect.min, galley, color);
    }
    response
}
