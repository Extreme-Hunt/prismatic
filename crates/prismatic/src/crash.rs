//! A trace of crashes. Release builds on Windows have no console, so a
//! panic would otherwise leave nothing behind. Each one is added to
//! `crash.log` in the app's config folder: when, the version, the thread,
//! the message and where in the source. It stays on this computer.

use std::io::Write;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "crash.log";
/// A log this long is started over.
const MAX_BYTES: u64 = 64 * 1024;
/// Longer messages are cut.
const MAX_MESSAGE_CHARS: usize = 1000;

/// Log every panic to `dir`, then do what would have happened anyway.
pub fn install_hook(dir: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("no message");
        let place = info.location().map(ToString::to_string);
        // Nothing more can be done if the log can't be written.
        let _ = append(&dir, message, place.as_deref().unwrap_or("unknown place"));
        default(info);
    }));
}

fn append(dir: &Path, message: &str, place: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(FILE_NAME);
    let full = std::fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_BYTES);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!full)
        .truncate(full)
        .open(path)?;
    let when = prismatic_core::engines::utils::format_modified_time(std::time::SystemTime::now());
    let thread = std::thread::current();
    let message = crate::editor::humanize::truncate(message, MAX_MESSAGE_CHARS);
    // In one write, so two threads' entries don't mix.
    let entry = format!(
        "{when} Prismatic {} thread {}\n  {place}\n  {message}\n",
        env!("CARGO_PKG_VERSION"),
        thread.name().unwrap_or("unnamed"),
    );
    file.write_all(entry.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_add_up_and_the_log_stays_small() {
        let dir = std::env::temp_dir().join(format!("prismatic_crash_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        append(&dir, "first", "a.rs:1:1").unwrap();
        append(&dir, &"long ".repeat(1000), "b.rs:2:2").unwrap();
        let path = dir.join(FILE_NAME);
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.contains("first") && log.contains("a.rs:1:1"));
        assert!(log.contains(env!("CARGO_PKG_VERSION")));
        assert!(log.len() < 2000, "a long message is cut");
        for _ in 0..200 {
            append(&dir, &"x".repeat(2000), "c.rs:3:3").unwrap();
        }
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size < MAX_BYTES + 2000, "{size} bytes");
        std::fs::remove_dir_all(&dir).ok();
    }
}
