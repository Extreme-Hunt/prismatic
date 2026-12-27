//! Bundled fonts and the type roles from the design record.
//!
//! - IBM Plex Sans Regular and SemiBold for the interface.
//! - IBM Plex Mono Regular and SemiBold for numbers, raw values and paths.
//!
//! Both are under the SIL Open Font License; the licence text sits next to
//! the font files.
//!
//! Settings can swap either for the system's font ("System"): [`system`]
//! finds it, and if it can't be loaded the bundled font stays in use and
//! [`FontStatus`] says so.

use crate::prefs;
use egui::{FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use std::collections::BTreeMap;
use std::sync::Arc;

const PLEX_SANS: &str = "plex-sans";
const PLEX_SANS_SEMIBOLD: &str = "plex-sans-semibold";
const PLEX_MONO: &str = "plex-mono";
const PLEX_MONO_SEMIBOLD: &str = "plex-mono-semibold";
const SYSTEM_UI: &str = "system-ui";
const SYSTEM_UI_SEMIBOLD: &str = "system-ui-semibold";
const SYSTEM_MONO: &str = "system-mono";
const SYSTEM_MONO_SEMIBOLD: &str = "system-mono-semibold";
/// The name `egui_phosphor::add_to_fonts` registers the icon font under.
const PHOSPHOR: &str = "phosphor";

/// Font family for SemiBold (600) text.
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Font family for SemiBold numbers and values (what changed).
pub fn mono_semibold() -> FontFamily {
    FontFamily::Name("mono-semibold".into())
}

/// Font family for Phosphor icons (registered by `egui_phosphor`).
pub fn icons() -> FontFamily {
    FontFamily::Name(PHOSPHOR.into())
}

/// The bundled fonts, with egui's defaults and Phosphor icons as fallbacks.
pub fn definitions() -> FontDefinitions {
    definitions_for(prefs::APP_FONTS[0], prefs::MONO_FONTS[0]).0
}

/// Whether a "System" font choice could be honoured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontStatus {
    /// "System" was chosen for the interface but couldn't be loaded, so
    /// IBM Plex Sans is in use.
    pub app_fallback: bool,
    /// The same for the monospace font (IBM Plex Mono is in use).
    pub mono_fallback: bool,
}

/// The fonts for the interface choice `app` and monospace choice `mono`
/// (values of `Prefs::app_font` / `Prefs::mono_font`). A "system" choice
/// that can't be loaded falls back to the bundled font and says so in the
/// status.
pub fn definitions_for(app: &str, mono: &str) -> (FontDefinitions, FontStatus) {
    let mut defs = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        defs.font_data
            .insert(name.to_string(), Arc::new(FontData::from_static(bytes)));
    };
    add(
        PLEX_SANS,
        include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    );
    add(
        PLEX_SANS_SEMIBOLD,
        include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
    );
    add(
        PLEX_MONO,
        include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
    );
    add(
        PLEX_MONO_SEMIBOLD,
        include_bytes!("../assets/fonts/IBMPlexMono-SemiBold.ttf"),
    );

    let mut status = FontStatus::default();
    let wants_system = |choice: &str| choice == "system";
    let system_ui = if wants_system(app) {
        let found = system::fonts().ui.clone();
        status.app_fallback = found.is_none();
        found
    } else {
        None
    };
    let system_mono = if wants_system(mono) {
        let found = system::fonts().mono.clone();
        status.mono_fallback = found.is_none();
        found
    } else {
        None
    };
    if let Some(ui) = &system_ui {
        defs.font_data
            .insert(SYSTEM_UI.into(), Arc::new(ui.regular.clone()));
        defs.font_data
            .insert(SYSTEM_UI_SEMIBOLD.into(), Arc::new(ui.semibold.clone()));
    }
    if let Some(mono) = &system_mono {
        defs.font_data
            .insert(SYSTEM_MONO.into(), Arc::new(mono.regular.clone()));
        defs.font_data
            .insert(SYSTEM_MONO_SEMIBOLD.into(), Arc::new(mono.semibold.clone()));
    }

    // Icons first, so they also become a fallback of the proportional family.
    egui_phosphor::add_to_fonts(&mut defs, egui_phosphor::Variant::Regular);

    // IBM Plex has glyphs of its own in the Private Use Area where
    // Phosphor's icons live, so icons are drawn with the `icons()` family,
    // never as part of ordinary text.
    let fallbacks = |family: &FontFamily| defs.families.get(family).cloned().unwrap_or_default();
    // The bundled font stays behind a system font, for any glyph the system
    // font lacks.
    let chain = |first: &[&str], rest: &[String]| -> Vec<String> {
        let mut list: Vec<String> = first.iter().map(|s| s.to_string()).collect();
        for extra in rest {
            if !list.contains(extra) {
                list.push(extra.clone());
            }
        }
        list
    };
    let sans_rest = fallbacks(&FontFamily::Proportional);
    let mut mono_rest = fallbacks(&FontFamily::Monospace);
    mono_rest.push(PLEX_SANS.to_string());
    let (regular, semi): (&[&str], &[&str]) = if system_ui.is_some() {
        (
            &[SYSTEM_UI, PLEX_SANS],
            &[SYSTEM_UI_SEMIBOLD, PLEX_SANS_SEMIBOLD],
        )
    } else {
        (&[PLEX_SANS], &[PLEX_SANS_SEMIBOLD, PLEX_SANS])
    };
    let (mono, mono_semi): (&[&str], &[&str]) = if system_mono.is_some() {
        (
            &[SYSTEM_MONO, PLEX_MONO],
            &[SYSTEM_MONO_SEMIBOLD, PLEX_MONO_SEMIBOLD],
        )
    } else {
        (&[PLEX_MONO], &[PLEX_MONO_SEMIBOLD, PLEX_MONO])
    };
    let families = [
        (FontFamily::Proportional, chain(regular, &sans_rest)),
        (semibold(), chain(semi, &sans_rest)),
        (FontFamily::Monospace, chain(mono, &mono_rest)),
        (mono_semibold(), chain(mono_semi, &mono_rest)),
    ];
    defs.families.extend(families);
    (defs, status)
}

/// The fonts installed in the egui context, with the choices they were
/// built for, so they're rebuilt only when a choice changes.
pub fn install(ctx: &egui::Context, app: &str, mono: &str) -> FontStatus {
    let (defs, status) = definitions_for(app, mono);
    ctx.set_fonts(defs);
    ctx.data_mut(|d| d.insert_temp(status_id(), status));
    status
}

fn status_id() -> egui::Id {
    egui::Id::unique("prismatic_font_status")
}

/// The status of the fonts installed last (for Settings).
pub fn status(ctx: &egui::Context) -> FontStatus {
    ctx.data(|d| d.get_temp(status_id())).unwrap_or_default()
}

/// The system's interface and monospace fonts, found with fontique
/// (DirectWrite on Windows, fontconfig on Linux, loaded at run time so the
/// binary has no link-time dependency on it). Looked up once, on first use.
pub mod system {
    use egui::FontData;
    use fontique::{
        Collection, CollectionOptions, FontStyle, FontWeight, FontWidth, GenericFamily,
    };
    use std::sync::{Arc, OnceLock};

    #[derive(Clone)]
    pub struct SystemFont {
        /// The family name, e.g. "Segoe UI".
        pub name: String,
        pub regular: FontData,
        /// SemiBold, or the regular face at weight 600 for variable fonts,
        /// or the regular face when the family has neither.
        pub semibold: FontData,
    }

    #[derive(Clone, Default)]
    pub struct SystemFonts {
        pub ui: Option<SystemFont>,
        pub mono: Option<SystemFont>,
    }

    pub fn fonts() -> &'static SystemFonts {
        static FONTS: OnceLock<SystemFonts> = OnceLock::new();
        FONTS.get_or_init(|| {
            // fontique can panic on unusual font setups; a failure only
            // means the bundled fonts stay in use.
            std::panic::catch_unwind(find).unwrap_or_default()
        })
    }

    fn find() -> SystemFonts {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: true,
        });
        SystemFonts {
            ui: first_loadable(
                &mut collection,
                &[GenericFamily::SystemUi, GenericFamily::SansSerif],
            ),
            mono: first_loadable(
                &mut collection,
                &[GenericFamily::UiMonospace, GenericFamily::Monospace],
            ),
        }
    }

    fn first_loadable(
        collection: &mut Collection,
        generics: &[GenericFamily],
    ) -> Option<SystemFont> {
        for &generic in generics {
            let ids: Vec<_> = collection.generic_families(generic).collect();
            for id in ids {
                let Some(family) = collection.family(id) else {
                    continue;
                };
                if let Some(font) = load_family(&family) {
                    return Some(font);
                }
            }
        }
        None
    }

    fn load_family(family: &fontique::FamilyInfo) -> Option<SystemFont> {
        let face = |weight: FontWeight| {
            family.match_font(FontWidth::NORMAL, FontStyle::Normal, weight, false)
        };
        let regular_info = face(FontWeight::NORMAL)?;
        let regular = to_font_data(regular_info)?;
        let semibold = match face(FontWeight::SEMI_BOLD) {
            Some(info) if info.weight().value() >= 550.0 => to_font_data(info),
            Some(info) if info.has_weight_axis() => to_font_data(info).map(|mut data| {
                data.tweak.coords.push("wght", 600.0);
                data
            }),
            _ => None,
        }
        .unwrap_or_else(|| regular.clone());
        Some(SystemFont {
            name: family.name().to_string(),
            regular,
            semibold,
        })
    }

    fn to_font_data(info: &fontique::FontInfo) -> Option<FontData> {
        let blob = info.load(None)?;
        let bytes: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(blob.data().to_vec());
        Some(FontData::from_blob(bytes, info.index()))
    }
}

/// Named type roles (see design.md, Typography).
pub mod role {
    use egui::TextStyle;

    /// 20 / 600: the heading of a section or page.
    pub fn title() -> TextStyle {
        TextStyle::Name("title".into())
    }
    /// 16 / 600: dialog titles, table titles, character names.
    pub fn subtitle() -> TextStyle {
        TextStyle::Name("subtitle".into())
    }
    /// 14 / 600: the active section, setting names, counts of changes.
    pub fn section() -> TextStyle {
        TextStyle::Name("section".into())
    }
    /// 13 / 600, secondary colour: column headings, group names.
    pub fn label() -> TextStyle {
        TextStyle::Name("label".into())
    }
    /// 13 / 400, secondary colour: hints, sizes, dates.
    pub fn meta() -> TextStyle {
        TextStyle::Name("meta".into())
    }
    /// 14 / 400 mono: values in tables.
    pub fn numeric() -> TextStyle {
        TextStyle::Name("numeric".into())
    }
    /// 14 / 600 mono: a value that has changed.
    pub fn numeric_strong() -> TextStyle {
        TextStyle::Name("numeric_strong".into())
    }
    /// 13 / 400 mono: IDs, counts, paths.
    pub fn numeric_meta() -> TextStyle {
        TextStyle::Name("numeric_meta".into())
    }
}

/// The size and family of every text style.
pub fn text_styles() -> BTreeMap<TextStyle, FontId> {
    let prop = |size| FontId::new(size, FontFamily::Proportional);
    let semi = |size| FontId::new(size, semibold());
    let mono = |size| FontId::new(size, FontFamily::Monospace);
    [
        (TextStyle::Heading, semi(20.0)),
        (TextStyle::Body, prop(14.0)),
        (TextStyle::Button, prop(14.0)),
        (TextStyle::Small, prop(13.0)),
        (TextStyle::Monospace, mono(13.0)),
        (role::title(), semi(20.0)),
        (role::subtitle(), semi(16.0)),
        (role::section(), semi(14.0)),
        (role::label(), semi(13.0)),
        (role::meta(), prop(13.0)),
        (role::numeric(), mono(14.0)),
        (role::numeric_strong(), FontId::new(14.0, mono_semibold())),
        (role::numeric_meta(), mono(13.0)),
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
    fn digits_share_one_advance_width() {
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions());
        let mut output = ctx.run_ui(Default::default(), |_| {});
        output.textures_delta.clear();
        for family in [
            FontFamily::Proportional,
            semibold(),
            FontFamily::Monospace,
            mono_semibold(),
        ] {
            let id = FontId::new(14.0, family);
            let widths: Vec<f32> = ctx.fonts_mut(|f| {
                "0123456789"
                    .chars()
                    .map(|c| f.glyph_width(&id, c))
                    .collect()
            });
            assert!(
                widths.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01),
                "{id:?}: {widths:?}"
            );
        }
    }

    #[test]
    fn icons_resolve_to_phosphor() {
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions());
        let mut output = ctx.run_ui(Default::default(), |_| {});
        output.textures_delta.clear();
        let glyph = egui_phosphor::regular::FOLDER_OPEN.chars().next().unwrap();
        let icon_family = ctx.fonts_mut(|f| {
            f.characters(&icons())
                .get(&glyph)
                .cloned()
                .unwrap_or_default()
        });
        assert_eq!(
            icon_family.first().map(String::as_str),
            Some(PHOSPHOR),
            "{icon_family:?}"
        );
    }
}
