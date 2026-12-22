//! Small shared widgets: the primary button, icon buttons with accessible
//! names, clickable rows and cards, engine logos, text helpers, and the
//! keyboard focus ring.

use crate::fonts::{self, role};
use crate::theme::{mix, palette, Palette};
use egui::{
    Color32, CornerRadius, FontId, Id, InnerResponse, Margin, Response, RichText, Role, Sense,
    Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, Widget, WidgetInfo,
};
use std::sync::Arc;

/// Text in the secondary colour at the meta size (sizes, dates, paths).
pub fn meta(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .text_style(role::meta())
        .color(p.text_secondary)
}

/// A field label or column header: 12.5 / 600, secondary colour.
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

pub fn title(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text).text_style(role::title()).color(p.text)
}

pub fn mono_meta(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .font(FontId::monospace(12.5))
        .color(p.text_secondary)
}

/// The accent-filled button for the main action of a screen or dialog.
pub struct PrimaryButton {
    text: String,
    icon: Option<&'static str>,
}

impl PrimaryButton {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            icon: None,
        }
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }
}

impl Widget for PrimaryButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = palette(ui.ctx());
        let mut job = egui::text::LayoutJob::default();
        let format = |font: FontId| egui::TextFormat {
            font_id: font,
            color: p.on_accent,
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
        let pad = ui.spacing().button_padding + egui::vec2(4.0, 0.0);
        let size = egui::vec2(
            galley.size().x + 2.0 * pad.x,
            (galley.size().y + 2.0 * pad.y).max(ui.spacing().interact_size.y + 2.0),
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &self.text));
        if ui.is_rect_visible(rect) {
            // Hover and press move away from the text colour, so the text
            // never loses contrast.
            let away = if p.on_accent == Color32::WHITE {
                Color32::BLACK
            } else {
                Color32::WHITE
            };
            let fill = if !enabled {
                p.accent
            } else if response.is_pointer_button_down_on() {
                mix(away, p.accent, 0.22)
            } else if response.hovered() {
                mix(away, p.accent, 0.12)
            } else {
                p.accent
            };
            ui.painter().rect_filled(rect, 6, fill);
            let pos = rect.center() - galley.size() / 2.0;
            ui.painter().galley(pos, galley, p.on_accent);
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
    icon_button_inner(ui, icon, name, 28.0).on_hover_text(tip)
}

pub fn icon_button_sized(ui: &mut Ui, icon: &str, name: &str, side: f32) -> Response {
    icon_button_inner(ui, icon, name, side).on_hover_text(name)
}

fn icon_button_inner(ui: &mut Ui, icon: &str, name: &str, side: f32) -> Response {
    let p = palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    if ui.is_rect_visible(rect) {
        let hot = enabled && (response.hovered() || response.has_focus());
        if hot {
            ui.painter().rect_filled(rect, 6, p.hover);
        }
        let color = if hot { p.text } else { p.text_secondary };
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            icon,
            FontId::new(16.0, fonts::icons()),
            color,
        );
    }
    response
}

/// A full-width clickable region (a row or card) whose contents can hold
/// other widgets. Hover shows the hover fill; `selected` shows the
/// selection tint with an accent bar on the left. `name` is the accessible
/// name of the whole region.
pub fn clickable<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    name: &str,
    selected: bool,
    margin: Margin,
    radius: u8,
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
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    let mut shapes = vec![Shape::rect_filled(rect, radius, fill)];
    if selected {
        let bar = egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height()));
        shapes.push(Shape::rect_filled(
            bar,
            CornerRadius {
                nw: radius,
                sw: radius,
                ne: 0,
                se: 0,
            },
            p.accent,
        ));
    }
    ui.painter().set(bg, Shape::Vec(shapes));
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
            ui.painter().rect_filled(rect, 6, p.raised);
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
        let Some(response) = ctx.read_response(id) else {
            return;
        };
        let painter = ctx
            .layer_painter(response.layer_id)
            .with_clip_rect(response.interact_rect.expand(4.0));
        painter.rect_stroke(
            response.rect.expand(1.0),
            7,
            Stroke::new(2.0, p.focus),
            StrokeKind::Outside,
        );
    }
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
