//! Debug mode for engines whose game takes command-line options: a file next
//! to the game that starts it with them.

use crate::engines::types::PatchInfo;
use crate::error::{format_err, CoreError, Result};
use crate::file;
use std::fs;
use std::path::{Path, PathBuf};

/// Says that the file is ours, so that a file of the same name from the game
/// or the player is never replaced or deleted.
const MARKER: &str = "Made by Prismatic: debug mode";
const WINDOWS_FILE: &str = "Debug Mode.cmd";
const UNIX_FILE: &str = "debug-mode.sh";
/// What earlier versions made on Windows.
const SHORTCUT_FILE: &str = "Debug Mode.lnk";

pub struct Launcher {
    pub engine: &'static str,
    /// The game's possible executables; the first that exists is started.
    pub executables: &'static [&'static str],
    pub arguments: &'static str,
    /// The description earlier versions gave the shortcut.
    pub shortcut_description: &'static str,
}

impl Launcher {
    pub fn create(&self, game_dir: &Path) -> Result<PatchInfo> {
        let exists = |name: &&&str| game_dir.join(name).is_file();
        let Some(executable) = self.executables.iter().find(exists) else {
            return Err(format_err!(
                "There is no {} in the game folder, so debug mode has nothing to start",
                self.executables.join(" or ")
            ));
        };
        let (name, script) = if cfg!(windows) {
            (WINDOWS_FILE, self.windows_script(executable))
        } else {
            (UNIX_FILE, self.unix_script(executable, true))
        };
        let path = game_dir.join(name);
        if path.exists() && !self.is_ours(&path) {
            return Err(format_err!(
                "The game folder already has a {name} that Prismatic didn't make. \
                 Move or rename it, then turn on debug mode again"
            ));
        }
        file::replace(&path, script.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                .map_err(|e| CoreError::io("Failed to make executable", &path, e))?;
        }
        self.status(game_dir)
            .ok_or_else(|| format_err!("Failed to create {name}"))
    }

    pub fn status(&self, game_dir: &Path) -> Option<PatchInfo> {
        PatchInfo::from_created_files(self.engine, game_dir, &self.files(game_dir))
    }

    pub fn remove(&self, game_dir: &Path) -> Result<()> {
        for path in self.files(game_dir) {
            fs::remove_file(&path).map_err(|e| CoreError::io("Failed to remove", &path, e))?;
        }
        Ok(())
    }

    /// The launchers in the folder that Prismatic made. Any of them counts,
    /// whichever platform created it.
    fn files(&self, game_dir: &Path) -> Vec<PathBuf> {
        [WINDOWS_FILE, SHORTCUT_FILE, UNIX_FILE]
            .iter()
            .map(|name| game_dir.join(name))
            .filter(|path| self.is_ours(path))
            .collect()
    }

    fn is_ours(&self, path: &Path) -> bool {
        /// Far above what a launcher needs.
        const MAX_SIZE: u64 = 64 * 1024;
        if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_SIZE) {
            return false;
        }
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let contains = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
        if path.ends_with(SHORTCUT_FILE) {
            // Shortcuts hold their description as UTF-16 text.
            let utf16 = self.shortcut_description.encode_utf16();
            return contains(&utf16.flat_map(u16::to_le_bytes).collect::<Vec<_>>());
        }
        // Earlier versions wrote the shell script without the marker.
        let unmarked = |exe: &&str| bytes == self.unix_script(exe, false).as_bytes();
        contains(MARKER.as_bytes()) || self.executables.iter().any(unmarked)
    }

    /// The script finds its own folder, so the folder's name, which can hold
    /// any character, is never part of a command.
    fn windows_script(&self, executable: &str) -> String {
        format!(
            "@echo off\r\n\
             rem {MARKER}\r\n\
             pushd \"%~dp0\" || exit /b 1\r\n\
             start \"\" \".\\{executable}\" {}\r\n",
            self.arguments
        )
    }

    fn unix_script(&self, executable: &str, marked: bool) -> String {
        let marker = if marked {
            format!("# {MARKER}\n")
        } else {
            String::new()
        };
        format!(
            "#!/bin/bash\n\
             {marker}\
             cd \"$(dirname \"$0\")\"\n\
             if ! command -v wine &>/dev/null; then\n\
                 echo \"Error: wine not found. Install Wine or adjust PATH.\" >&2\n\
                 exit 1\n\
             fi\n\
             wine {executable} {}\n",
            self.arguments
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAUNCHER: Launcher = Launcher {
        engine: "test",
        executables: &["Game.exe", "GamePro.exe"],
        arguments: "test console",
        shortcut_description: "Launch with debug mode",
    };

    fn game(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_launcher_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("GamePro.exe"), "").unwrap();
        dir
    }

    #[test]
    fn the_folder_name_never_reaches_the_script() {
        // Characters with a meaning in shells, and letters outside ASCII.
        let dir = game("it\u{2019}s & 100% $(x) '\u{30c6}\u{30b9}\u{30c8}'");
        let patch = LAUNCHER.create(&dir).unwrap();
        assert_eq!(patch.patches.len(), 1);
        let script = fs::read_to_string(&patch.patches[0].file_path).unwrap();
        assert!(script.contains("GamePro.exe"), "{script}");
        assert!(script.contains("test console"), "{script}");
        assert!(script.is_ascii(), "{script}");
        LAUNCHER.remove(&dir).unwrap();
        assert!(LAUNCHER.status(&dir).is_none());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn other_files_with_the_same_name_are_left_alone() {
        let dir = game("foreign");
        for name in [WINDOWS_FILE, SHORTCUT_FILE, UNIX_FILE] {
            fs::write(dir.join(name), "from the game").unwrap();
        }
        assert!(LAUNCHER.status(&dir).is_none());
        let error = LAUNCHER.create(&dir).unwrap_err().to_string();
        assert!(error.contains("didn't make"), "{error}");
        LAUNCHER.remove(&dir).unwrap();
        for name in [WINDOWS_FILE, SHORTCUT_FILE, UNIX_FILE] {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), "from the game");
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn launchers_of_earlier_versions_are_removed() {
        let dir = game("earlier");
        let description = LAUNCHER.shortcut_description.encode_utf16();
        let mut shortcut = b"L\0\0\0".to_vec();
        shortcut.extend(description.flat_map(u16::to_le_bytes));
        fs::write(dir.join(SHORTCUT_FILE), shortcut).unwrap();
        fs::write(dir.join(UNIX_FILE), LAUNCHER.unix_script("Game.exe", false)).unwrap();
        assert_eq!(LAUNCHER.status(&dir).unwrap().patches.len(), 2);
        LAUNCHER.remove(&dir).unwrap();
        assert!(LAUNCHER.status(&dir).is_none());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_folder_without_the_game_is_an_error() {
        let dir = game("no_exe");
        fs::remove_file(dir.join("GamePro.exe")).unwrap();
        let error = LAUNCHER.create(&dir).unwrap_err().to_string();
        assert!(error.contains("Game.exe or GamePro.exe"), "{error}");
        fs::remove_dir_all(&dir).ok();
    }
}
