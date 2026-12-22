//! Files compiled into the binary: the app icon and the engine logos.

use egui::ImageSource;

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// The app mark without the icon's dark tile, for the top bar. On the
/// dark theme the floppy is drawn lighter and outlined, so it doesn't sink;
/// at top-bar size both variants draw the beams thicker so they stay visible.
pub fn app_mark(mode: crate::prefs::ThemeMode) -> ImageSource<'static> {
    match mode {
        crate::prefs::ThemeMode::Light => ImageSource::Bytes {
            uri: "bytes://prismatic/logo-light.svg".into(),
            bytes: include_bytes!("../assets/logo-light.svg").as_slice().into(),
        },
        crate::prefs::ThemeMode::Dark => ImageSource::Bytes {
            uri: "bytes://prismatic/logo-dark.svg".into(),
            bytes: include_bytes!("../assets/logo-dark.svg").as_slice().into(),
        },
    }
}

/// The app mark redrawn on a 24 px grid (one beam in, the floppy, three
/// beams out, edges on whole pixels), for the top bar. The full mark turns
/// to mush at that size. egui rasterizes it at the exact pixel size, so it
/// stays crisp at any zoom.
pub fn app_mark_small(mode: crate::prefs::ThemeMode) -> ImageSource<'static> {
    match mode {
        crate::prefs::ThemeMode::Light => ImageSource::Bytes {
            uri: "bytes://prismatic/logo-small-light.svg".into(),
            bytes: include_bytes!("../assets/logo-small-light.svg")
                .as_slice()
                .into(),
        },
        crate::prefs::ThemeMode::Dark => ImageSource::Bytes {
            uri: "bytes://prismatic/logo-small-dark.svg".into(),
            bytes: include_bytes!("../assets/logo-small-dark.svg")
                .as_slice()
                .into(),
        },
    }
}

macro_rules! logos {
    ($($id:literal),* $(,)?) => {
        /// The logo of an engine by id, as an SVG for egui_extras' loader.
        pub fn engine_logo(engine_id: &str) -> Option<ImageSource<'static>> {
            match engine_id {
                $($id => Some(ImageSource::Bytes {
                    uri: concat!("bytes://engines/", $id, ".svg").into(),
                    bytes: include_bytes!(concat!("../assets/engines/", $id, ".svg")).as_slice().into(),
                }),)*
                _ => None,
            }
        }
    };
}

logos!(
    "flash",
    "pixel-game-maker-mv",
    "renpy",
    "rpg-maker-mv",
    "rpg-maker-vx-ace",
    "sqlite",
    "sugarcube",
    "unity",
    "unreal-engine",
    "wolf-rpg-editor",
);

/// White-only logos, drawn in the text colour on the light theme.
pub fn is_white_logo(engine_id: &str) -> bool {
    engine_id == "unreal-engine"
}

/// Logos that are wide banners rather than square marks.
pub fn is_banner_logo(engine_id: &str) -> bool {
    matches!(engine_id, "wolf-rpg-editor" | "pixel-game-maker-mv")
}
