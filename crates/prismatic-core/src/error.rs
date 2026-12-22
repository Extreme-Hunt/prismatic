//! The single error type returned by every fallible function in the core.

use std::path::PathBuf;

/// `Result` with [`CoreError`] as the default error type.
pub type Result<T, E = CoreError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// A filesystem operation failed.
    #[error("{action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A SQLite operation failed.
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// JSON could not be serialised or parsed.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// No engine has been chosen in the session.
    #[error("No engine selected")]
    NoEngine,

    /// No game folder has been chosen in the session.
    #[error("No game folder selected")]
    NoGameDir,

    /// An operation needs a loaded save and none is loaded.
    #[error("No save file loaded")]
    NoSaveLoaded,

    /// The engine id is not registered.
    #[error("Unknown engine: {0}")]
    UnknownEngine(String),

    /// The engine has no debug patch.
    #[error("Debug patching is not supported for this engine")]
    DebugPatchUnsupported,

    /// The chosen folder is not what the engine expects.
    #[error("{reason}")]
    InvalidFolder { reason: String, hint: String },

    /// A SQLite table name that is not a table in the database.
    #[error("Table not found: {0}")]
    UnknownTable(String),

    /// A SQLite column name that is not a column of the table.
    #[error("Column {column} not found in table {table}")]
    UnknownColumn { table: String, column: String },

    /// The save data is malformed or uses an unsupported format. Engine
    /// decoders report their specific problem in the message.
    #[error("{0}")]
    Format(String),
}

impl CoreError {
    /// Wrap an I/O error with what was being done and to which path.
    pub fn io(action: &'static str, path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        CoreError::Io {
            action,
            path: path.into(),
            source,
        }
    }
}

impl From<String> for CoreError {
    fn from(message: String) -> Self {
        CoreError::Format(message)
    }
}

impl From<&str> for CoreError {
    fn from(message: &str) -> Self {
        CoreError::Format(message.to_string())
    }
}

/// Build a [`CoreError::Format`] from a format string.
macro_rules! format_err {
    ($($arg:tt)*) => {
        $crate::error::CoreError::Format(format!($($arg)*))
    };
}
pub(crate) use format_err;
