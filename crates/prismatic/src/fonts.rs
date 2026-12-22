//! Bundled fonts and the type roles from the design record.
//!
//! - Inter Regular and SemiBold for the interface.
//! - JetBrains Mono Regular for paths, raw values and the raw tree.
//! - "Inter Tabular": Inter's digits with the OpenType `tnum` substitution
//!   baked into the character map. egui's text layout can't switch OpenType
//!   features on, so numeric columns use this small font (digits and numeric
//!   punctuation only, made by `assets/fonts/freeze_tnum.py`) with Inter as
//!   the fallback for everything else.
//!
//! All three are under the SIL Open Font License; the licence texts sit next
//! to the font files.

use egui::{FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use std::collections::BTreeMap;
use std::sync::Arc;

const INTER: &str = "inter";
const INTER_SEMIBOLD: &str = "inter-semibold";
const INTER_TABULAR: &str = "inter-tabular";
const JETBRAINS_MONO: &str = "jetbrains-mono";
/// The name `egui_phosphor::add_to_fonts` registers the icon font under.
const PHOSPHOR: &str = "phosphor";

/// Font family for SemiBold (600) text.
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Font family for Phosphor icons (registered by `egui_phosphor`).
pub fn icons() -> FontFamily {
    FontFamily::Name(PHOSPHOR.into())
}

/// Font family for numbers in columns (tabular figures).
pub fn tabular() -> FontFamily {
    FontFamily::Name("tabular".into())
}

/// The bundled fonts, with egui's defaults and Phosphor icons as fallbacks.
pub fn definitions() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        defs.font_data
            .insert(name.to_string(), Arc::new(FontData::from_static(bytes)));
    };
    add(INTER, include_bytes!("../assets/fonts/Inter-Regular.ttf"));
    add(
        INTER_SEMIBOLD,
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    );
    add(
        INTER_TABULAR,
        include_bytes!("../assets/fonts/InterTabular-Regular.ttf"),
    );
    add(
        JETBRAINS_MONO,
        include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    );

    // Icons first, so they also become a fallback of the proportional family.
    egui_phosphor::add_to_fonts(&mut defs, egui_phosphor::Variant::Regular);

    // Inter has glyphs of its own in the Private Use Area where Phosphor's
    // icons live, so icons are drawn with the `icons()` family, never as
    // part of ordinary text.
    let fallbacks: Vec<String> = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let with_fallbacks = |first: &[&str]| -> Vec<String> {
        let mut list: Vec<String> = first.iter().map(|s| s.to_string()).collect();
        list.extend(fallbacks.iter().cloned());
        list
    };
    defs.families
        .insert(FontFamily::Proportional, with_fallbacks(&[INTER]));
    defs.families
        .insert(semibold(), with_fallbacks(&[INTER_SEMIBOLD]));
    defs.families
        .insert(tabular(), with_fallbacks(&[INTER_TABULAR, INTER]));
    let mono = defs.families.entry(FontFamily::Monospace).or_default();
    mono.insert(0, JETBRAINS_MONO.to_string());
    mono.push(INTER.to_string());
    defs
}

/// Named type roles (see design.md, Typography).
pub mod role {
    use egui::TextStyle;

    /// 18 / 600: save name in the editor header, dialog titles.
    pub fn title() -> TextStyle {
        TextStyle::Name("title".into())
    }
    /// 14 / 600: pane headings, character names.
    pub fn section() -> TextStyle {
        TextStyle::Name("section".into())
    }
    /// 12.5 / 600, secondary colour: field labels, column headers.
    pub fn label() -> TextStyle {
        TextStyle::Name("label".into())
    }
    /// 12.5 / 400, secondary colour: sizes, dates, paths.
    pub fn meta() -> TextStyle {
        TextStyle::Name("meta".into())
    }
    /// 14 / 400 with tabular figures: numbers in columns.
    pub fn numeric() -> TextStyle {
        TextStyle::Name("numeric".into())
    }
    /// 12.5 / 400 with tabular figures: small counts.
    pub fn numeric_meta() -> TextStyle {
        TextStyle::Name("numeric_meta".into())
    }
}

/// The size and family of every text style.
pub fn text_styles() -> BTreeMap<TextStyle, FontId> {
    let prop = |size| FontId::new(size, FontFamily::Proportional);
    let semi = |size| FontId::new(size, semibold());
    [
        (TextStyle::Heading, semi(18.0)),
        (TextStyle::Body, prop(14.0)),
        (TextStyle::Button, prop(14.0)),
        (TextStyle::Small, prop(12.5)),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
        (role::title(), semi(18.0)),
        (role::section(), semi(14.0)),
        (role::label(), semi(12.5)),
        (role::meta(), prop(12.5)),
        (role::numeric(), FontId::new(14.0, tabular())),
        (role::numeric_meta(), FontId::new(12.5, tabular())),
    ]
    .into_iter()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_family_resolves_to_loaded_fonts() {
        let defs = definitions();
        for (family, fonts) in &defs.families {
            assert!(!fonts.is_empty(), "{family:?} is empty");
            for font in fonts {
                assert!(
                    defs.font_data.contains_key(font),
                    "{family:?} uses missing {font}"
                );
            }
        }
        for font_id in text_styles().values() {
            assert!(
                defs.families.contains_key(&font_id.family),
                "{:?}",
                font_id.family
            );
        }
    }

    #[test]
    fn tabular_digits_share_one_advance_width() {
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions());
        let mut output = ctx.run_ui(Default::default(), |_| {});
        output.textures_delta.clear();
        let id = FontId::new(14.0, tabular());
        let widths: Vec<f32> = ctx.fonts_mut(|f| {
            "0123456789"
                .chars()
                .map(|c| f.glyph_width(&id, c))
                .collect()
        });
        assert!(
            widths.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01),
            "{widths:?}"
        );
        let prop = FontId::new(14.0, FontFamily::Proportional);
        let (one, zero) = ctx.fonts_mut(|f| (f.glyph_width(&prop, '1'), f.glyph_width(&prop, '0')));
        assert!(
            (one - zero).abs() > 0.1,
            "Inter's default digits are proportional"
        );
    }

    #[test]
    fn icons_resolve_to_phosphor() {
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions());
        let mut output = ctx.run_ui(Default::default(), |_| {});
        output.textures_delta.clear();
        let glyph = egui_phosphor::regular::FOLDER_OPEN.chars().next().unwrap();
        let (icon_family, text_family) = ctx.fonts_mut(|f| {
            (
                f.characters(&icons())
                    .get(&glyph)
                    .cloned()
                    .unwrap_or_default(),
                f.characters(&FontFamily::Proportional)
                    .get(&glyph)
                    .cloned()
                    .unwrap_or_default(),
            )
        });
        assert_eq!(
            icon_family.first().map(String::as_str),
            Some(PHOSPHOR),
            "{icon_family:?}"
        );
        // Inter claims this code point too, which is why icons need their family.
        assert_eq!(
            text_family.first().map(String::as_str),
            Some(INTER),
            "{text_family:?}"
        );
    }
}
