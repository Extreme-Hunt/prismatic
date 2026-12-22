//! Colour roles from the design record (`.flawless-ui-ux/design.md`), for the
//! dark and light themes, and how they map onto egui's `Style`.
//!
//! UI code reads the active [`Palette`] with [`palette`]; it is stored in the
//! egui context whenever the theme or accent changes.

use crate::fonts;
use crate::prefs::{ThemeMode, DEFAULT_ACCENT};
use egui::{
    epaint::{Mesh, Shadow, Vertex, WHITE_UV},
    Color32, CornerRadius, Id, Painter, Rect, Stroke, Style, Visuals,
};
use std::sync::Arc;

/// The accent presets carried over from 1.x.
pub const ACCENT_PRESETS: [(&str, &str); 8] = [
    ("Purple", "#6c5ce7"),
    ("Blue", "#3b82f6"),
    ("Teal", "#14b8a6"),
    ("Green", "#10b981"),
    ("Orange", "#f59e0b"),
    ("Pink", "#ec4899"),
    ("Red", "#ef4444"),
    ("Indigo", "#6366f1"),
];

/// Text on an accent fill when white would be too faint.
pub const NEAR_BLACK: Color32 = Color32::from_rgb(0x10, 0x10, 0x18);
/// The minimum contrast for text (WCAG AA, normal size).
pub const TEXT_CONTRAST: f32 = 4.5;

/// The colour roles. See the table in design.md for where each is used.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub mode: ThemeMode,
    pub canvas: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub divider: Color32,
    pub control_outline: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    /// Fill of the primary button and of selected rows.
    pub accent: Color32,
    /// Text on an `accent` fill: white, or near-black for light accents.
    pub on_accent: Color32,
    /// Links, the focus ring and the active tab underline: the accent
    /// adjusted until it is readable on every surface.
    pub focus: Color32,
    /// Background of selected text and of the drop target while dragging.
    pub selection_tint: Color32,
    pub modified: Color32,
    pub modified_tint: Color32,
    pub danger: Color32,
    pub success: Color32,
    /// Raw tree values by type (strings, numbers); the text itself says
    /// the type too (quotes, digits), so colour is a help, not the meaning.
    pub json_string: Color32,
    pub json_number: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

impl Palette {
    pub fn new(mode: ThemeMode, accent_hex: &str) -> Self {
        let mut p = match mode {
            ThemeMode::Dark => Self {
                mode,
                canvas: hex(0x08080f),
                panel: hex(0x0e0e16),
                raised: hex(0x131320),
                hover: hex(0x1a1a28),
                divider: hex(0x2c2c40),
                control_outline: hex(0x62627e),
                text: hex(0xd0d0e0),
                // design.md lists #808098, which is 4.47:1 on the hover fill; this is
                // the nearest grey that stays above 4.5:1 on every dark surface.
                text_secondary: hex(0x84849c),
                accent: hex(0x6c5ce7),
                on_accent: Color32::WHITE,
                focus: hex(0x9d8ff5),
                selection_tint: Color32::TRANSPARENT,
                modified: hex(0xf59e0b),
                modified_tint: hex(0x2a2110),
                danger: hex(0xf87171),
                success: hex(0x10b981),
                json_string: hex(0xd7a8e0),
                json_number: hex(0x6cc6f0),
            },
            ThemeMode::Light => Self {
                mode,
                canvas: hex(0xf6f6fa),
                panel: hex(0xffffff),
                raised: hex(0xeeeef5),
                hover: hex(0xe6e6f0),
                divider: hex(0xd6d6e2),
                control_outline: hex(0x85859e),
                text: hex(0x1b1b2a),
                text_secondary: hex(0x55556e),
                accent: hex(0x5b4bd6),
                on_accent: Color32::WHITE,
                focus: hex(0x5b4bd6),
                selection_tint: Color32::TRANSPARENT,
                modified: hex(0xb45309),
                modified_tint: hex(0xfdf1e0),
                danger: hex(0xc62828),
                // design.md lists #047857 (4.42:1 on the hover fill).
                success: hex(0x046c4e),
                json_string: hex(0x8a2a9e),
                json_number: hex(0x0b5f8f),
            },
        };
        let custom =
            parse_hex(accent_hex).filter(|_| !accent_hex.eq_ignore_ascii_case(DEFAULT_ACCENT));
        if let Some(accent) = custom {
            p.accent = accent;
        }
        (p.accent, p.on_accent) = accent_with_text(p.accent);
        p.selection_tint = match mode {
            ThemeMode::Dark => mix(p.accent, p.panel, 0.28),
            ThemeMode::Light => mix(p.accent, p.panel, 0.16),
        };
        if custom.is_some() {
            let surfaces = [p.canvas, p.panel, p.raised, p.hover, p.selection_tint];
            p.focus = readable_on(p.accent, &surfaces, mode);
        }
        p
    }

    /// The egui style for this palette, built on `base`.
    pub fn style(&self, base: &Style) -> Style {
        let mut style = base.clone();
        style.text_styles = fonts::text_styles();
        let dark = self.mode == ThemeMode::Dark;
        let mut v = if dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };

        v.override_text_color = None;
        v.weak_text_color = Some(self.text_secondary);
        v.panel_fill = self.panel;
        v.window_fill = self.raised;
        v.window_stroke = Stroke::new(1.0, self.divider);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 110 } else { 40 }),
        };
        v.popup_shadow = Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 90 } else { 30 }),
        };
        v.faint_bg_color = self.raised;
        v.extreme_bg_color = self.canvas;
        v.text_edit_bg_color = Some(if dark { self.canvas } else { self.panel });
        v.hyperlink_color = self.focus;
        v.warn_fg_color = self.modified;
        v.error_fg_color = self.danger;
        // Selected text is drawn in `selection.stroke`'s colour on the tint;
        // the same stroke outlines a focused text field.
        v.selection.bg_fill = self.selection_tint;
        v.selection.stroke = Stroke::new(1.0, self.focus);
        v.disabled_alpha = 0.45;

        let radius = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = self.panel;
        w.noninteractive.weak_bg_fill = self.panel;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.divider);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        w.noninteractive.corner_radius = radius;

        w.inactive.bg_fill = v.text_edit_bg_color.unwrap_or(self.canvas);
        w.inactive.weak_bg_fill = self.raised;
        w.inactive.bg_stroke = Stroke::new(1.0, self.control_outline);
        w.inactive.fg_stroke = Stroke::new(1.0, self.text);
        w.inactive.corner_radius = radius;

        for state in [&mut w.hovered, &mut w.active, &mut w.open] {
            state.bg_fill = self.hover;
            state.weak_bg_fill = self.hover;
            state.bg_stroke = Stroke::new(1.0, self.text_secondary);
            state.fg_stroke = Stroke::new(1.0, self.text);
            state.corner_radius = radius;
            state.expansion = 0.0;
        }
        style.visuals = v;

        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(8.0, 6.0);
        s.button_padding = egui::vec2(12.0, 5.0);
        s.interact_size = egui::vec2(40.0, 30.0);
        s.icon_width = 16.0;
        s.icon_width_inner = 9.0;
        s.icon_spacing = 6.0;
        s.window_margin = egui::Margin::same(20);
        s.menu_margin = egui::Margin::same(6);
        s.scroll.bar_width = 8.0;
        s.scroll.floating = true;
        style.interaction.tooltip_delay = 0.4;
        // Text inside clickable rows and cards must not swallow the click.
        style.interaction.selectable_labels = false;
        style
    }

    /// Make this palette the active one: store it and apply its style to
    /// both of egui's theme slots, so the system theme can't override it.
    pub fn install(self: &Arc<Self>, ctx: &egui::Context) {
        let style = self.style(&ctx.global_style());
        ctx.set_style_of(egui::Theme::Dark, style.clone());
        ctx.set_style_of(egui::Theme::Light, style);
        ctx.set_theme(match self.mode {
            ThemeMode::Dark => egui::Theme::Dark,
            ThemeMode::Light => egui::Theme::Light,
        });
        ctx.data_mut(|d| d.insert_temp(palette_id(), Arc::clone(self)));
    }
}

fn palette_id() -> Id {
    Id::unique("prismatic_palette")
}

/// The active palette (dark with the default accent if none is installed).
pub fn palette(ctx: &egui::Context) -> Arc<Palette> {
    ctx.data(|d| d.get_temp::<Arc<Palette>>(palette_id()))
        .unwrap_or_else(|| Arc::new(Palette::new(ThemeMode::Dark, DEFAULT_ACCENT)))
}

/// Parse `#rgb` or `#rrggbb`.
pub fn parse_hex(s: &str) -> Option<Color32> {
    let h = s.strip_prefix('#')?;
    let digit = |i: usize, len: usize| u8::from_str_radix(h.get(i..i + len)?, 16).ok();
    match h.len() {
        3 => {
            let (r, g, b) = (digit(0, 1)?, digit(1, 1)?, digit(2, 1)?);
            Some(Color32::from_rgb(r * 17, g * 17, b * 17))
        }
        6 => Some(Color32::from_rgb(digit(0, 2)?, digit(2, 2)?, digit(4, 2)?)),
        _ => None,
    }
}

/// WCAG relative luminance of an opaque colour.
pub fn luminance(c: Color32) -> f32 {
    let channel = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG contrast ratio between two opaque colours (1 to 21).
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// White text on `fill` if it reaches 4.5:1, otherwise whichever of white
/// and near-black reads better.
pub fn text_on(fill: Color32) -> Color32 {
    let white = contrast_ratio(Color32::WHITE, fill);
    if white >= TEXT_CONTRAST || white >= contrast_ratio(NEAR_BLACK, fill) {
        Color32::WHITE
    } else {
        NEAR_BLACK
    }
}

/// The accent fill and its text colour. Text is white, or near-black when
/// that reads better; if neither reaches 4.5:1 (mid-tone accents such as
/// the Indigo preset) the fill is darkened just enough for white text.
pub fn accent_with_text(accent: Color32) -> (Color32, Color32) {
    let text = text_on(accent);
    if contrast_ratio(text, accent) >= TEXT_CONTRAST {
        return (accent, text);
    }
    let fill = (1..=20)
        .map(|step| mix(Color32::BLACK, accent, step as f32 / 40.0))
        .find(|&c| contrast_ratio(Color32::WHITE, c) >= TEXT_CONTRAST)
        .unwrap_or(NEAR_BLACK);
    (fill, Color32::WHITE)
}

/// How the contrast rule changed a chosen accent, for the note under the
/// custom colour field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentFit {
    /// White text reads well on it as it is.
    AsIs,
    /// Light colour: button text switches to near-black.
    DarkText,
    /// Mid-tone colour: the fill is darkened slightly for white text.
    Darkened,
}

pub fn accent_fit(accent: Color32) -> AccentFit {
    let (fill, text) = accent_with_text(accent);
    if fill != accent {
        AccentFit::Darkened
    } else if text == NEAR_BLACK {
        AccentFit::DarkText
    } else {
        AccentFit::AsIs
    }
}

/// `a` blended over `b`; `t` is the share of `a` (0 to 1).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let lerp = |x: u8, y: u8| (f32::from(x) * t + f32::from(y) * (1.0 - t)).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// `color`, lightened (dark theme) or darkened (light theme) just enough to
/// reach 4.5:1 against every surface in `backgrounds`.
pub fn readable_on(color: Color32, backgrounds: &[Color32], mode: ThemeMode) -> Color32 {
    let target = match mode {
        ThemeMode::Dark => Color32::WHITE,
        ThemeMode::Light => Color32::BLACK,
    };
    let ok = |c: Color32| {
        backgrounds
            .iter()
            .all(|&bg| contrast_ratio(c, bg) >= TEXT_CONTRAST)
    };
    (0..=20)
        .map(|step| mix(target, color, step as f32 / 20.0))
        .find(|&c| ok(c))
        .unwrap_or(target)
}

/// The 1 px spectral line under the top bar: transparent, violet, blue,
/// transparent (the 1.x gradient), drawn as a mesh with vertex colours.
pub fn paint_spectral_line(painter: &Painter, rect: Rect, mode: ThemeMode) {
    let alpha = match mode {
        ThemeMode::Dark => 0.9,
        ThemeMode::Light => 0.8,
    };
    let violet = Color32::from_rgba_unmultiplied(168, 85, 247, (255.0 * alpha) as u8);
    let blue = Color32::from_rgba_unmultiplied(59, 130, 246, (255.0 * alpha) as u8);
    let stops = [
        (0.0, Color32::TRANSPARENT),
        (1.0 / 3.0, violet),
        (2.0 / 3.0, blue),
        (1.0, Color32::TRANSPARENT),
    ];
    let mut mesh = Mesh::default();
    for (i, &(t, color)) in stops.iter().enumerate() {
        let x = egui::lerp(rect.left()..=rect.right(), t);
        for y in [rect.top(), rect.bottom()] {
            mesh.vertices.push(Vertex {
                pos: egui::pos2(x, y),
                uv: WHITE_UV,
                color,
            });
        }
        if i > 0 {
            let base = (i as u32 - 1) * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 2, base + 3);
        }
    }
    painter.add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_least(a: Color32, b: Color32, min: f32) {
        let r = contrast_ratio(a, b);
        assert!(r >= min, "{a:?} on {b:?} is {r:.2}:1, needs {min}:1");
    }

    #[test]
    fn contrast_ratio_matches_known_values() {
        assert!((contrast_ratio(Color32::WHITE, Color32::BLACK) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 0.001);
        // #767676 on white is the classic 4.54:1 grey.
        assert!((contrast_ratio(hex(0x767676), Color32::WHITE) - 4.54).abs() < 0.02);
    }

    #[test]
    fn design_table_contrasts_hold() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = Palette::new(mode, DEFAULT_ACCENT);
            for bg in [p.canvas, p.panel, p.raised, p.hover] {
                at_least(p.text, bg, 7.0);
                at_least(p.text_secondary, bg, TEXT_CONTRAST);
                at_least(p.focus, bg, TEXT_CONTRAST);
                at_least(p.danger, bg, TEXT_CONTRAST);
                at_least(p.success, bg, TEXT_CONTRAST);
                at_least(p.json_string, bg, TEXT_CONTRAST);
                at_least(p.json_number, bg, TEXT_CONTRAST);
            }
            // Fields sit on these; on hover the outline changes colour.
            for bg in [p.canvas, p.panel, p.raised] {
                at_least(p.control_outline, bg, 3.0);
            }
            at_least(p.on_accent, p.accent, TEXT_CONTRAST);
            at_least(p.modified, p.modified_tint, TEXT_CONTRAST);
            // The amber is a marker (bars, signs) on these, never body text.
            for bg in [p.canvas, p.panel, p.raised] {
                at_least(p.modified, bg, 3.0);
            }
            at_least(p.focus, p.selection_tint, TEXT_CONTRAST);
        }
    }

    #[test]
    fn default_accent_uses_the_design_values() {
        let dark = Palette::new(ThemeMode::Dark, DEFAULT_ACCENT);
        assert_eq!(dark.accent, hex(0x6c5ce7));
        assert_eq!(dark.focus, hex(0x9d8ff5));
        let light = Palette::new(ThemeMode::Light, DEFAULT_ACCENT);
        assert_eq!(light.accent, hex(0x5b4bd6));
        assert_eq!(light.on_accent, Color32::WHITE);
    }

    #[test]
    fn every_preset_is_readable_in_both_themes() {
        for (name, preset) in ACCENT_PRESETS {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let p = Palette::new(mode, preset);
                for bg in [p.canvas, p.panel, p.raised, p.hover, p.selection_tint] {
                    let r = contrast_ratio(p.focus, bg);
                    assert!(r >= TEXT_CONTRAST, "{name} {mode:?}: focus {r:.2}:1");
                }
                at_least(p.on_accent, p.accent, TEXT_CONTRAST);
            }
        }
    }

    #[test]
    fn light_custom_accent_gets_dark_button_text() {
        let p = Palette::new(ThemeMode::Dark, "#f59e0b");
        assert_eq!(p.on_accent, NEAR_BLACK);
        let p = Palette::new(ThemeMode::Dark, "#3b3b98");
        assert_eq!(p.on_accent, Color32::WHITE);
        // A pale custom accent still yields a readable focus colour.
        let p = Palette::new(ThemeMode::Light, "#ffe0f0");
        at_least(p.focus, p.panel, TEXT_CONTRAST);
    }

    #[test]
    fn accent_fit_names_what_the_contrast_rule_did() {
        assert_eq!(accent_fit(hex(0x6c5ce7)), AccentFit::AsIs);
        assert_eq!(accent_fit(hex(0xf59e0b)), AccentFit::DarkText);
        assert_eq!(accent_fit(hex(0xffffff)), AccentFit::DarkText);
        // Indigo: neither white nor near-black reaches 4.5:1 as it is.
        assert_eq!(accent_fit(hex(0x6366f1)), AccentFit::Darkened);
        let (fill, text) = accent_with_text(hex(0x6366f1));
        assert!(contrast_ratio(text, fill) >= TEXT_CONTRAST);
    }

    #[test]
    fn parse_hex_handles_short_and_long_forms() {
        assert_eq!(parse_hex("#fff"), Some(Color32::WHITE));
        assert_eq!(parse_hex("#6c5ce7"), Some(hex(0x6c5ce7)));
        assert_eq!(parse_hex("6c5ce7"), None);
        assert_eq!(parse_hex("#6c5ce"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
    }
}
