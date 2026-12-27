use std::path::PathBuf;

/// The user's configuration folder, for `%APPDATA%` and native saves:
/// `~/.config`, on macOS `~/Library/Application Support`.
fn config_dir() -> Option<PathBuf> {
    sandboxed("HOST_XDG_CONFIG_HOME", ".config").or_else(dirs::config_dir)
}

/// The user's data folder, for `%LOCALAPPDATA%`: `~/.local/share`, on macOS
/// `~/Library/Application Support`.
fn data_local_dir() -> Option<PathBuf> {
    sandboxed("HOST_XDG_DATA_HOME", ".local/share").or_else(dirs::data_local_dir)
}

/// In a Flatpak the XDG folders are the app's own; games use the system's.
/// `None` outside a Flatpak.
fn sandboxed(host_variable: &str, in_home: &str) -> Option<PathBuf> {
    std::env::var_os("FLATPAK_ID")?;
    match std::env::var_os(host_variable) {
        Some(dir) if !dir.is_empty() => Some(dir.into()),
        _ => Some(dirs::home_dir()?.join(in_home)),
    }
}

/// Where Ren'Py keeps saves besides the game's own folder: `~/.renpy`, on
/// macOS `~/Library/RenPy`. `None` on Windows (`%APPDATA%\RenPy`).
pub fn renpy_saves_dir() -> Option<PathBuf> {
    let folder = if cfg!(target_os = "windows") {
        return None;
    } else if cfg!(target_os = "macos") {
        "Library/RenPy"
    } else {
        ".renpy"
    };
    Some(dirs::home_dir()?.join(folder))
}

/// Expand Windows-style `%VAR%` placeholders in a path string.
///
/// On Windows: resolves APPDATA, LOCALAPPDATA, USERPROFILE from the environment.
/// Elsewhere: maps Windows variable names to the system's own folders:
///   - `%APPDATA%`      -> `config_dir()`
///   - `%LOCALAPPDATA%` -> `data_local_dir()`
///   - `%USERPROFILE%`  -> the home folder
///
/// Unknown `%VAR%` placeholders are left as-is.
/// Normalizes path separators after expansion.
pub fn expand_env(path: &str) -> String {
    let mut result = path.to_string();

    if cfg!(target_os = "windows") {
        // On Windows, resolve from actual environment variables
        if let Ok(appdata) = std::env::var("APPDATA") {
            result = result.replace("%APPDATA%", &appdata);
        }
        if let Ok(localappdata) = std::env::var("LOCALAPPDATA") {
            result = result.replace("%LOCALAPPDATA%", &localappdata);
        }
        if let Ok(userprofile) = std::env::var("USERPROFILE") {
            result = result.replace("%USERPROFILE%", &userprofile);
        }
    } else {
        // Elsewhere, map Windows env var names to the equivalents
        if let Some(dir) = config_dir() {
            result = result.replace("%APPDATA%", &dir.to_string_lossy());
        }
        if let Some(dir) = data_local_dir() {
            result = result.replace("%LOCALAPPDATA%", &dir.to_string_lossy());
        }
        if let Some(dir) = dirs::home_dir() {
            result = result.replace("%USERPROFILE%", &dir.to_string_lossy());
        }
    }

    // Normalize to native path separators
    PathBuf::from(result).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_env_unknown_var_left_as_is() {
        let input = "%UNKNOWN_VAR%/something";
        let result = expand_env(input);
        assert!(result.contains("%UNKNOWN_VAR%"));
    }

    #[test]
    fn expand_env_empty_string() {
        assert_eq!(expand_env(""), "");
    }

    #[test]
    fn expand_env_no_placeholders() {
        let input = "/some/normal/path";
        let result = expand_env(input);
        assert!(result.contains("some"));
    }

    #[test]
    fn expand_env_userprofile_resolves() {
        let result = expand_env("%USERPROFILE%/test");
        if dirs::home_dir().is_some() {
            assert!(!result.contains("%USERPROFILE%"));
            assert!(result.contains("test"));
        }
    }

    #[test]
    fn expand_env_appdata_resolves() {
        let result = expand_env("%APPDATA%/test");
        if cfg!(target_os = "windows") {
            if std::env::var("APPDATA").is_ok() {
                assert!(!result.contains("%APPDATA%"));
            }
        } else if dirs::config_dir().is_some() {
            assert!(!result.contains("%APPDATA%"));
        }
    }
}
