//! The editing model, independent of the UI: the [`model::Document`] with
//! its undo history and pending changes, the words used for paths and
//! values ([`humanize`]), the raw tree's rows ([`rawtree`]), batch edits
//! ([`batch`]), save comparison ([`compare`], [`linediff`]) and SQLite
//! cell edits ([`sqlite`]). The editor screen is in `screens::editor`.

pub mod batch;
pub mod compare;
pub mod humanize;
pub mod linediff;
pub mod model;
pub mod rawtree;
pub mod sqlite;
