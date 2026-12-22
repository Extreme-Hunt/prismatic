//! The editing model, independent of the UI: the [`model::Document`] with
//! its undo history and pending changes, and the words used for paths and
//! values ([`humanize`]). The editor screen is in `screens::editor`.

pub mod humanize;
pub mod model;
