//! Replacing a file without ever leaving a half-written one.

use crate::error::{CoreError, Result};
use std::fs;
use std::hash::Hasher;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Write `bytes` to `path`, creating it if needed. A crash or a full disk
/// leaves either the old content or the new one, never a mix: the bytes go to
/// a temporary file in the same folder, which then takes the place of `path`.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    // A link stays a link: the file it points to is replaced.
    let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let temp = temp_path(&target);
    let result = write_and_rename(&temp, &target, bytes);
    if result.is_err() {
        fs::remove_file(&temp).ok();
    }
    result.map_err(|e| CoreError::io("Failed to write", path, e))
}

/// A number that changes when the file's contents do, to see whether something
/// else wrote to it. Only comparable within one run of the app.
pub fn fingerprint(path: &Path) -> Result<u64> {
    let read = || -> io::Result<u64> {
        let mut file = fs::File::open(path)?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => return Ok(hasher.finish()),
                Ok(n) => hasher.write(&buffer[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    };
    read().map_err(|e| CoreError::io("Failed to read", path, e))
}

/// An error if `path` is write-protected. Renaming over such a file works on
/// Unix, but whoever protected it didn't want it changed.
pub fn check_writable(path: &Path) -> Result<()> {
    match fs::metadata(path) {
        Ok(meta) if meta.permissions().readonly() => {
            Err(CoreError::io("Failed to write", path, read_only()))
        }
        _ => Ok(()),
    }
}

fn read_only() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "the file is read-only")
}

/// `.<name>.<process id>.<n>.tmp`: no engine takes it for a save, and two
/// writes at the same time don't share one.
fn temp_path(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()))
}

fn write_and_rename(temp: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let permissions = match fs::metadata(target) {
        Ok(meta) => Some(meta.permissions()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if permissions.as_ref().is_some_and(|p| p.readonly()) {
        return Err(read_only());
    }
    let mut file = fs::File::create(temp)?;
    file.write_all(bytes)?;
    // On disk before the rename, or a power cut could leave an empty file.
    file.sync_all()?;
    drop(file);
    if let Some(permissions) = permissions {
        fs::set_permissions(temp, permissions)?;
    }
    rename(temp, target)
}

#[cfg(not(windows))]
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Virus scanners and sync clients open a file for a moment after it changes,
/// and Windows refuses to replace it meanwhile, so try for half a second.
#[cfg(windows)]
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..10 {
        match fs::rename(from, to) {
            Err(e) if e.raw_os_error().is_some_and(is_in_use) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}

/// ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
#[cfg(windows)]
fn is_in_use(code: i32) -> bool {
    matches!(code, 5 | 32 | 33)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("replace_{name}_{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        /// The names in the folder, to see that no temporary file stays.
        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn creates_and_replaces() {
        let dir = Dir::new("basic");
        let path = dir.0.join("file1.rpgsave");
        replace(&path, b"a longer first version").unwrap();
        replace(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(dir.names(), ["file1.rpgsave"]);
    }

    #[test]
    fn a_failed_write_keeps_the_old_file() {
        let dir = Dir::new("failed");
        let path = dir.0.join("save.dat");
        fs::write(&path, b"old").unwrap();
        // Something in the way of the temporary file.
        let target = path.canonicalize().unwrap();
        let temp = temp_path(&target);
        fs::create_dir(&temp).unwrap();
        assert!(write_and_rename(&temp, &target, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn writes_at_the_same_time_leave_one_whole_version() {
        let dir = Dir::new("parallel");
        let path = dir.0.join("save.dat");
        let versions: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; 200_000]).collect();
        std::thread::scope(|s| {
            for v in &versions {
                s.spawn(|| replace(&path, v));
            }
        });
        assert!(versions.contains(&fs::read(&path).unwrap()));
        assert_eq!(dir.names(), ["save.dat"]);
    }

    #[test]
    fn a_fingerprint_follows_the_contents() {
        let dir = Dir::new("fingerprint");
        let path = dir.0.join("save.dat");
        fs::write(&path, b"one").unwrap();
        let one = fingerprint(&path).unwrap();
        fs::write(&path, b"two").unwrap();
        assert_ne!(fingerprint(&path).unwrap(), one);
        fs::write(&path, b"one").unwrap();
        assert_eq!(fingerprint(&path).unwrap(), one);
        assert!(fingerprint(&dir.0.join("missing")).is_err());
    }

    #[test]
    fn a_failed_rename_leaves_no_temporary_file() {
        let dir = Dir::new("rename");
        let path = dir.0.join("save.dat");
        fs::create_dir_all(path.join("not empty")).unwrap();
        let error = replace(&path, b"new").unwrap_err().to_string();
        assert!(error.contains("save.dat"), "{error}");
        assert_eq!(dir.names(), ["save.dat"]);
    }

    #[test]
    fn a_read_only_file_is_refused() {
        let dir = Dir::new("read_only");
        let path = dir.0.join("save.dat");
        fs::write(&path, b"old").unwrap();
        let writable = fs::metadata(&path).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        let error = replace(&path, b"new").unwrap_err().to_string();
        fs::set_permissions(&path, writable).unwrap();
        assert!(error.contains("read-only"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(dir.names(), ["save.dat"]);
    }

    #[cfg(unix)]
    #[test]
    fn links_and_permissions_are_kept() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = Dir::new("unix");
        let (path, link) = (dir.0.join("save.dat"), dir.0.join("link.dat"));
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&path, &link).unwrap();
        replace(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_kept_and_a_short_lock_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = Dir::new("locked");
        let path = dir.0.join("save.dat");
        fs::write(&path, b"old").unwrap();
        let lock = || fs::File::options().read(true).share_mode(1).open(&path);

        let held = lock().unwrap();
        assert!(replace(&path, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(dir.names(), ["save.dat"]);
        drop(held);

        let held = lock().unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                drop(held);
            });
            replace(&path, b"new").unwrap();
        });
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }
}
