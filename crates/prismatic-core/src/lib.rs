//! Prismatic core: save-file engines, backups, diffing, folder scanning and
//! SQLite editing. This crate has no UI dependencies.

pub mod backup;
pub mod browse;
pub mod diff;
pub mod engines;
pub mod error;
pub mod file;
pub mod platform;
pub mod session;
pub mod sqlite_edit;

pub use error::{CoreError, Result};
pub use session::Session;
