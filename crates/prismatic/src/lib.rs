//! Prismatic, the egui desktop app.
//!
//! # Architecture
//!
//! - [`App`] (in `app`) owns everything: preferences, the core
//!   [`prismatic_core::Session`], the current [`app::Screen`] (`Start` or
//!   `Editor`), the [`dialogs::DialogStack`], [`notify::Notifications`]
//!   (confirmations and toasts) and background tasks.
//! - Drawing code never mutates the app directly. Screens and dialogs get a
//!   [`app::Cx`] (preferences, session, notifications, an action list) and
//!   push [`actions::AppAction`]s, which the app applies after the frame.
//!   New features add an action variant and handle it in `App::apply`.
//! - File work runs off the UI thread through [`tasks::spawn`]; the owner
//!   polls its [`tasks::Task`] each frame and the thread wakes the UI when
//!   it has something.
//! - Dialogs implement [`dialogs::Dialog`]. Esc closes the top one (unless
//!   it handles Esc itself, like the shortcut capture) and focus returns to
//!   the control that opened it on the next frame.
//! - Settings ([`dialogs::settings`]) edits `prefs` in place; the app
//!   notices the change, applies theme, fonts and zoom, and saves.
//!   Shortcuts come from [`keymap::Keymap`], rebuilt from the prefs every
//!   frame, so tooltips and the overlay ([`dialogs::shortcuts`]) are always
//!   current.
//! - Look: [`theme::Palette`] holds the colour roles from the design record
//!   and builds egui's `Style`; [`fonts`] defines the bundled fonts and the
//!   named type roles; [`widgets`] has the shared widgets and the focus ring.
//!
//! - Updates: [`updater`] is the UI-free core (check, download and verify,
//!   install); [`updater::flow::UpdateFlow`] runs it in the background from
//!   `App` and reports through the notifications.

pub mod actions;
pub mod app;
pub mod assets;
pub mod crash;
pub mod dialogs;
pub mod editor;
pub mod engine_meta;
pub mod fonts;
pub mod install;
pub mod keymap;
pub mod notify;
pub mod prefs;
pub mod screens;
pub mod tasks;
pub mod theme;
pub mod updater;
pub mod widgets;

pub use app::App;
