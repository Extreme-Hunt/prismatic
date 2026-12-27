//! How this copy was installed, worked out from where it runs. Every package
//! holds the same binary; the updater needs to know which file to download
//! and how to install it.
//!
//! - MSI: the installer records its folder in the registry, under HKLM when
//!   it installed for everyone and under HKCU otherwise.
//! - AppImage: its runtime sets `$APPIMAGE` and `$APPDIR`.
//! - deb, rpm, tar.gz and Flatpak: `share/prismatic/package-type` next to the
//!   `bin` folder names the package (written by `packaging/linux/package.sh`
//!   and the Flatpak manifest).
//! - macOS: the binary runs from inside an `.app` bundle.

use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    Msi {
        /// Installed for everyone, not for one user.
        per_machine: bool,
    },
    /// The standalone exe, or the same one from the portable zip (Windows, no
    /// installer).
    Portable,
    AppImage,
    Deb,
    Rpm,
    /// Unpacked from the tar.gz.
    Tarball,
    Flatpak,
    /// Copied from the DMG.
    MacApp,
}

impl InstallKind {
    /// This process's install kind. `None` for a copy that no package
    /// installed (a Linux build from source, other systems). Looked up once:
    /// an update replaces the files it is read from.
    pub fn current() -> Option<Self> {
        static CURRENT: OnceLock<Option<InstallKind>> = OnceLock::new();
        *CURRENT.get_or_init(|| detect(&std::env::current_exe().ok()?))
    }

    /// Whether the updater can install over this copy. For the others it only
    /// tells about a new version and links to it: an unpacked tar.gz has no
    /// one folder to replace, a Flatpak can't change itself, and macOS asks the
    /// user to allow each new copy of an app without a Developer ID.
    pub fn updates_itself(self) -> bool {
        !matches!(self, Self::Tarball | Self::Flatpak | Self::MacApp)
    }

    /// In words, for Settings › About and `--version`.
    pub fn label(kind: Option<Self>) -> &'static str {
        match kind {
            Some(Self::Msi { per_machine: false }) => "installed with the MSI for one user",
            Some(Self::Msi { per_machine: true }) => "installed with the MSI for everyone",
            Some(Self::Portable) => "standalone exe",
            Some(Self::AppImage) => "AppImage",
            Some(Self::Deb) => "Debian package",
            Some(Self::Rpm) => "RPM package",
            Some(Self::Tarball) => "tar.gz archive",
            Some(Self::Flatpak) => "Flatpak",
            Some(Self::MacApp) => "macOS app",
            None => "not packaged (built from source)",
        }
    }
}

#[cfg(windows)]
fn detect(exe: &Path) -> Option<InstallKind> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    Some(windows_kind(
        exe,
        msi_folder(HKEY_LOCAL_MACHINE).as_deref(),
        msi_folder(HKEY_CURRENT_USER).as_deref(),
    ))
}

#[cfg(target_os = "linux")]
fn detect(exe: &Path) -> Option<InstallKind> {
    // $APPDIR too: a program started from another AppImage inherits $APPIMAGE.
    let app_dir = std::env::var_os("APPIMAGE").and_then(|_| std::env::var_os("APPDIR"));
    linux_kind(exe, app_dir.as_deref().map(Path::new))
}

#[cfg(target_os = "macos")]
fn detect(exe: &Path) -> Option<InstallKind> {
    mac_kind(exe)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn detect(_exe: &Path) -> Option<InstallKind> {
    None
}

/// The MSI's folders for everyone and for this user, if it recorded them. An
/// exe outside them is a portable one, also beside an installed copy.
#[cfg(any(windows, test))]
fn windows_kind(exe: &Path, machine: Option<&Path>, user: Option<&Path>) -> InstallKind {
    let is_in = |folder: Option<&Path>| folder.is_some_and(|f| same_folder(exe.parent(), f));
    if is_in(machine) {
        InstallKind::Msi { per_machine: true }
    } else if is_in(user) {
        InstallKind::Msi { per_machine: false }
    } else {
        InstallKind::Portable
    }
}

#[cfg(any(windows, test))]
fn same_folder(a: Option<&Path>, b: &Path) -> bool {
    // Canonical paths: letter case, short names and trailing separators differ.
    match (a.map(Path::canonicalize), b.canonicalize()) {
        (Some(Ok(a)), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_kind(exe: &Path, app_dir: Option<&Path>) -> Option<InstallKind> {
    let in_app_dir = |dir: &Path| exe.starts_with(dir.canonicalize().as_deref().unwrap_or(dir));
    if app_dir.is_some_and(in_app_dir) {
        return Some(InstallKind::AppImage);
    }
    let file = exe.parent()?.parent()?.join("share/prismatic/package-type");
    match std::fs::read_to_string(file).ok()?.trim() {
        "deb" => Some(InstallKind::Deb),
        "rpm" => Some(InstallKind::Rpm),
        "tar.gz" => Some(InstallKind::Tarball),
        "flatpak" => Some(InstallKind::Flatpak),
        _ => None,
    }
}

/// `Prismatic.app/Contents/MacOS/Prismatic`.
#[cfg(any(target_os = "macos", test))]
fn mac_kind(exe: &Path) -> Option<InstallKind> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?.extension()?;
    (macos.ends_with("MacOS") && contents.ends_with("Contents") && bundle == "app")
        .then_some(InstallKind::MacApp)
}

/// `Software\Prismatic\InstallDir` under `hive` (`packaging/windows/prismatic.wxs`).
#[cfg(windows)]
fn msi_folder(hive: windows_sys::Win32::System::Registry::HKEY) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (wide(r"Software\Prismatic"), wide("InstallDir"));
    // Longer than any path that Windows accepts.
    let mut buffer = vec![0u16; 32 * 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: the strings are NUL-terminated, `bytes` is the buffer's size, and
    // all of them outlive the call.
    let status = unsafe {
        RegGetValueW(
            hive,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0)?;
    (end > 0).then(|| std::ffi::OsString::from_wide(&buffer[..end]).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("prismatic-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir.canonicalize().unwrap())
        }
        fn folder(&self, name: &str) -> PathBuf {
            let dir = self.0.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn the_msi_is_recognised_by_its_folder() {
        let dir = Dir::new("msi-kind");
        let (user, machine) = (dir.folder("user"), dir.folder("machine"));
        let kind = |folder: &Path| {
            windows_kind(&folder.join("prismatic.exe"), Some(&machine), Some(&user))
        };
        assert_eq!(kind(&machine), InstallKind::Msi { per_machine: true });
        assert_eq!(kind(&user), InstallKind::Msi { per_machine: false });
        // A portable copy on a computer that has an installed copy too.
        assert_eq!(kind(&dir.folder("downloads")), InstallKind::Portable);
        let exe = user.join("prismatic.exe");
        assert_eq!(windows_kind(&exe, None, None), InstallKind::Portable);
        // The MSI records the folder with a trailing separator.
        let recorded = user.join("");
        assert_eq!(
            windows_kind(&exe, None, Some(&recorded)),
            InstallKind::Msi { per_machine: false }
        );
        // A folder left in the registry that no longer exists.
        assert_eq!(
            windows_kind(&exe, Some(&dir.0.join("gone")), None),
            InstallKind::Portable
        );
    }

    #[test]
    fn linux_packages_are_recognised() {
        let dir = Dir::new("linux-kind");
        let exe = dir.folder("usr/bin").join("prismatic");
        assert_eq!(linux_kind(&exe, None), None, "built from source");
        assert_eq!(linux_kind(&exe, Some(&dir.0)), Some(InstallKind::AppImage));
        // Started from another AppImage.
        assert_eq!(linux_kind(&exe, Some(&dir.folder("other"))), None);
        let package_type = dir.folder("usr/share/prismatic").join("package-type");
        for (text, kind) in [
            ("deb\n", Some(InstallKind::Deb)),
            ("rpm\n", Some(InstallKind::Rpm)),
            ("tar.gz\n", Some(InstallKind::Tarball)),
            ("flatpak\n", Some(InstallKind::Flatpak)),
            ("else\n", None),
        ] {
            std::fs::write(&package_type, text).unwrap();
            assert_eq!(linux_kind(&exe, None), kind, "{text}");
        }
    }

    #[test]
    fn the_macos_app_is_recognised_by_its_bundle() {
        let kind = |exe: &str| mac_kind(Path::new(exe));
        assert_eq!(
            kind("/Applications/Prismatic.app/Contents/MacOS/Prismatic"),
            Some(InstallKind::MacApp)
        );
        assert_eq!(kind("/src/prismatic/target/release/prismatic"), None);
        assert_eq!(kind("/prismatic"), None);
    }

    #[test]
    fn a_test_run_is_not_an_installed_copy() {
        let expected = cfg!(windows).then_some(InstallKind::Portable);
        assert_eq!(InstallKind::current(), expected);
    }
}
