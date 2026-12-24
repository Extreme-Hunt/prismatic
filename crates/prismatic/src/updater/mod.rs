//! The in-app updater (no UI; [`flow`] connects it to the app).
//!
//! It reads the same `latest.json` as the 1.0.0 updater:
//!
//! 1. [`check`] fetches [`MANIFEST_URL`] and compares its version with the
//!    running one. The platform entry is chosen from how this copy was
//!    installed ([`crate::bundle::bundle_type`]): `{os}-x86_64-{installer}`,
//!    then `{os}-x86_64` where that is the same kind of file, and
//!    `windows-x86_64-portable` for the standalone exe.
//! 2. [`download_and_verify`] downloads the file and checks its minisign
//!    signature against the key in `packaging/updater.pub` (key ID
//!    7E925295FA6C13FA, the one built into 1.0.0).
//! 3. [`install`] hands over: `msiexec /i <msi> /passive` in the scope of
//!    this copy (for one user, or `ALLUSERS=1`), the
//!    AppImage or the portable exe replaced in place, or `pkexec dpkg -i` /
//!    `pkexec rpm -U`. On success the process exits (the installer or the
//!    new copy starts the app again).

pub mod flow;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where every release publishes its manifest.
pub const MANIFEST_URL: &str =
    "https://github.com/Extreme-Hunt/prismatic/releases/latest/download/latest.json";

/// The updater public key (base64 of the minisign public-key file).
pub const PUBLIC_KEY: &str = include_str!("../../../../packaging/updater.pub");

/// The running version.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Larger downloads are refused (the installers are a few MB).
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("couldn't reach the update server: {0}")]
    Network(String),
    #[error("the update information is invalid: {0}")]
    Manifest(String),
    #[error("updates aren't available for this kind of installation ({0})")]
    Unsupported(String),
    #[error("version {version} has no download for this installation ({tried})")]
    NoDownload { version: String, tried: String },
    #[error("the download failed its signature check: {0}")]
    Signature(String),
    #[error("couldn't install the update: {0}")]
    Install(String),
    #[error("couldn't install the update: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, UpdateError>;

/// How this copy was installed, which decides the download and the install
/// step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    Msi,
    /// The standalone exe (Windows, no installer).
    Portable,
    AppImage,
    Deb,
    Rpm,
}

impl InstallKind {
    /// From the install-type marker (`MSI`, `APP`, `DEB`, `RPM`, `UNK`)
    /// and the OS. `None` where this build can't update itself (an
    /// unpackaged Linux binary, other systems).
    pub fn from_marker(marker: &str, os: &str) -> Option<Self> {
        match (os, marker) {
            ("windows", "MSI") => Some(Self::Msi),
            ("windows", "UNK") => Some(Self::Portable),
            ("linux", "APP") => Some(Self::AppImage),
            ("linux", "DEB") => Some(Self::Deb),
            ("linux", "RPM") => Some(Self::Rpm),
            _ => None,
        }
    }

    /// This process's install kind.
    pub fn current() -> Option<Self> {
        Self::from_marker(crate::bundle::bundle_type(), std::env::consts::OS)
    }

    /// The latest.json keys to try, in order. The generic `linux-x86_64`
    /// is the AppImage, so only an AppImage may use it.
    pub fn manifest_keys(self) -> Vec<&'static str> {
        match self {
            Self::Msi => vec!["windows-x86_64-msi"],
            Self::Portable => vec!["windows-x86_64-portable"],
            Self::AppImage => vec!["linux-x86_64-appimage", "linux-x86_64"],
            Self::Deb => vec!["linux-x86_64-deb"],
            Self::Rpm => vec!["linux-x86_64-rpm"],
        }
    }
}

/// An available update, from [`check`].
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateInfo {
    pub version: semver::Version,
    pub notes: String,
    pub pub_date: Option<String>,
    pub url: String,
    /// base64 of the minisign signature text.
    pub signature: String,
    pub kind: InstallKind,
}

/// A downloaded update whose signature checked out; only
/// [`download_and_verify`] makes one.
#[derive(Debug)]
pub struct VerifiedUpdate {
    info: UpdateInfo,
    bytes: Vec<u8>,
}

impl VerifiedUpdate {
    pub fn info(&self) -> &UpdateInfo {
        &self.info
    }
}

// ---- latest.json ---------------------------------------------------------

#[derive(Debug, Deserialize)]
struct Manifest {
    #[serde(alias = "name")]
    version: String,
    notes: Option<String>,
    pub_date: Option<String>,
    #[serde(default)]
    platforms: HashMap<String, PlatformEntry>,
}

#[derive(Debug, Deserialize)]
struct PlatformEntry {
    url: String,
    signature: String,
}

/// Parse `latest.json` and pick the entry for `kind`. `Ok(None)` when the
/// manifest's version is not newer than `current`.
pub fn select_update(
    manifest_json: &str,
    current: &semver::Version,
    kind: InstallKind,
) -> Result<Option<UpdateInfo>> {
    let manifest: Manifest =
        serde_json::from_str(manifest_json).map_err(|e| UpdateError::Manifest(e.to_string()))?;
    let version = semver::Version::parse(manifest.version.trim_start_matches('v'))
        .map_err(|e| UpdateError::Manifest(format!("version {:?}: {e}", manifest.version)))?;
    if version <= *current {
        return Ok(None);
    }
    let keys = kind.manifest_keys();
    let Some(entry) = keys.iter().find_map(|k| manifest.platforms.get(*k)) else {
        return Err(UpdateError::NoDownload {
            version: version.to_string(),
            tried: keys.join(", "),
        });
    };
    if !entry.url.starts_with("https://") {
        return Err(UpdateError::Manifest(format!(
            "not an https URL: {}",
            entry.url
        )));
    }
    Ok(Some(UpdateInfo {
        version,
        notes: manifest.notes.unwrap_or_default(),
        pub_date: manifest.pub_date,
        url: entry.url.clone(),
        signature: entry.signature.clone(),
        kind,
    }))
}

// ---- network -------------------------------------------------------------

fn agent(global_timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(global_timeout)
        .user_agent(format!("Prismatic/{CURRENT_VERSION}"))
        .build()
        .into()
}

/// Is a newer version available for this installation?
pub fn check() -> Result<Option<UpdateInfo>> {
    let kind = InstallKind::current().ok_or_else(|| {
        UpdateError::Unsupported(format!(
            "{} build, install type {}",
            std::env::consts::OS,
            crate::bundle::bundle_type()
        ))
    })?;
    let current = semver::Version::parse(CURRENT_VERSION)
        .map_err(|e| UpdateError::Manifest(format!("running version: {e}")))?;
    let text = agent(Some(Duration::from_secs(30)))
        .get(MANIFEST_URL)
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?
        .body_mut()
        .read_to_string()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    select_update(&text, &current, kind)
}

/// Download the update and check its signature. `progress(done, total)` is
/// called as bytes arrive (`total` when the server sends a length).
pub fn download_and_verify(
    info: &UpdateInfo,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<VerifiedUpdate> {
    let response = agent(None)
        .get(&info.url)
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    let total = response.body().content_length();
    if total.is_some_and(|t| t > MAX_DOWNLOAD) {
        return Err(UpdateError::Network(
            "the download is unexpectedly large".into(),
        ));
    }
    let mut reader = response.into_body().into_reader();
    let mut bytes = Vec::with_capacity(total.unwrap_or(0) as usize);
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if bytes.len() as u64 > MAX_DOWNLOAD {
            return Err(UpdateError::Network(
                "the download is unexpectedly large".into(),
            ));
        }
        progress(bytes.len() as u64, total);
    }
    verify_download(info.clone(), bytes, PUBLIC_KEY)
}

/// Check `bytes` against the update's signature and `public_key`, the way
/// tauri-plugin-updater 2.10.0 does.
fn verify_download(info: UpdateInfo, bytes: Vec<u8>, public_key: &str) -> Result<VerifiedUpdate> {
    verify_signature(&bytes, &info.signature, public_key)?;
    Ok(VerifiedUpdate { info, bytes })
}

pub fn verify_signature(data: &[u8], signature_b64: &str, public_key_b64: &str) -> Result<()> {
    let bad = |e: String| UpdateError::Signature(e);
    let pk_text = decode_text(public_key_b64).map_err(|e| bad(format!("public key: {e}")))?;
    let public_key = minisign_verify::PublicKey::decode(&pk_text)
        .map_err(|e| bad(format!("public key: {e}")))?;
    let sig_text = decode_text(signature_b64).map_err(|e| bad(format!("signature: {e}")))?;
    let signature = minisign_verify::Signature::decode(&sig_text)
        .map_err(|e| bad(format!("signature: {e}")))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| bad(e.to_string()))
}

fn decode_text(b64: &str) -> std::result::Result<String, String> {
    let bytes = B64.decode(b64.trim()).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

// ---- install -------------------------------------------------------------

/// What a downloaded file is, from its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileType {
    Exe,
    Msi,
    AppImage,
    Deb,
    Rpm,
    Unknown,
}

fn file_type(bytes: &[u8]) -> FileType {
    const MSI: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    if bytes.starts_with(b"MZ") {
        FileType::Exe
    } else if bytes.starts_with(MSI) {
        FileType::Msi
    } else if bytes.starts_with(b"\x7fELF") && bytes.get(8..11) == Some(b"AI\x02") {
        FileType::AppImage
    } else if bytes.starts_with(b"!<arch>\ndebian-binary") {
        FileType::Deb
    } else if bytes.starts_with(&[0xED, 0xAB, 0xEE, 0xDB]) {
        FileType::Rpm
    } else {
        FileType::Unknown
    }
}

/// Install a verified update. On success this does not return: it starts
/// the installer (which restarts the app) or the replaced copy, and exits.
/// Call it off the UI thread: the Linux package managers wait for a
/// password.
pub fn install(update: VerifiedUpdate) -> Result<()> {
    let ty = file_type(&update.bytes);
    let expected = match update.info.kind {
        InstallKind::Msi => ty == FileType::Msi,
        InstallKind::Portable => ty == FileType::Exe,
        InstallKind::AppImage => ty == FileType::AppImage,
        InstallKind::Deb => ty == FileType::Deb,
        InstallKind::Rpm => ty == FileType::Rpm,
    };
    if !expected {
        return Err(UpdateError::Install(format!(
            "the download is a {ty:?} file, not what a {:?} installation needs",
            update.info.kind
        )));
    }
    platform::install(update)
}

/// A fresh folder in the temp directory for the downloaded installer.
fn temp_dir_for(version: &semver::Version) -> Result<PathBuf> {
    let base = std::env::temp_dir();
    for attempt in 0..100u32 {
        let dir = base.join(format!(
            "Prismatic-{version}-updater-{}-{attempt}",
            std::process::id()
        ));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(UpdateError::Install(
        "couldn't create a temporary folder".into(),
    ))
}

/// Replace `target` with `bytes` atomically: write a temp file in the same
/// folder, copy the permissions, then rename it over the original.
#[cfg_attr(not(unix), allow(dead_code))]
fn replace_file(target: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = target
        .parent()
        .ok_or_else(|| UpdateError::Install(format!("{} has no folder", target.display())))?;
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let temp = dir.join(format!(".{name}.update-{}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let permissions = std::fs::metadata(target)?.permissions();
        std::fs::set_permissions(&temp, permissions)?;
        std::fs::rename(&temp, target)
    })();
    if let Err(e) = result {
        std::fs::remove_file(&temp).ok();
        return Err(UpdateError::Install(format!(
            "couldn't replace {}: {e}",
            target.display()
        )));
    }
    Ok(())
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    pub(super) fn install(update: VerifiedUpdate) -> Result<()> {
        let info = &update.info;
        if info.kind == InstallKind::Portable {
            return replace_portable(&update);
        }
        let dir = temp_dir_for(&info.version)?;
        let path = dir.join(format!("Prismatic-{}-installer.msi", info.version));
        std::fs::write(&path, &update.bytes)?;
        let (file, params) = msiexec_command(&path, installed_per_machine());
        shell_execute(&file, &params)?;
        std::process::exit(0);
    }

    /// `msiexec` and its parameters. The MSI installs for one user unless told
    /// otherwise, and refuses a second copy in the other scope, so an update
    /// has to name the scope of this copy. AUTOLAUNCHAPP starts the app again.
    pub(super) fn msiexec_command(msi: &Path, per_machine: bool) -> (String, String) {
        let msiexec = std::env::var("SYSTEMROOT").map_or_else(
            |_| "msiexec.exe".to_string(),
            |root| format!("{root}\\System32\\msiexec.exe"),
        );
        let scope = if per_machine {
            "ALLUSERS=1"
        } else {
            "ALLUSERS=2 MSIINSTALLPERUSER=1"
        };
        let params = format!(
            "/i \"{}\" /passive /promptrestart {scope} AUTOLAUNCHAPP=1",
            msi.display()
        );
        (msiexec, params)
    }

    /// Whether the MSI installed this copy for everyone: it records its
    /// folder under HKLM then, and under HKCU otherwise.
    fn installed_per_machine() -> bool {
        use windows_sys::Win32::System::Registry::{
            RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
        };
        let (key, name) = (wide(r"Software\Prismatic"), wide("InstallDir"));
        // SAFETY: the strings are NUL-terminated and outlive the call; no data
        // is requested, only whether the value exists.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        status == 0
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// ShellExecute (not CreateProcess) so a per-machine install can ask for
    /// elevation.
    fn shell_execute(file: &str, params: &str) -> Result<()> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW;
        let (verb, file_w, params_w) = (wide("open"), wide(file), wide(params));
        // SAFETY: all strings are NUL-terminated UTF-16 that outlive the call.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file_w.as_ptr(),
                params_w.as_ptr(),
                std::ptr::null(),
                SW_SHOW,
            )
        };
        // Values above 32 mean success.
        if result as isize <= 32 {
            return Err(UpdateError::Install(format!(
                "Windows couldn't start the installer (code {})",
                result as isize
            )));
        }
        Ok(())
    }

    fn replace_portable(update: &VerifiedUpdate) -> Result<()> {
        let exe = std::env::current_exe()?;
        let dir = temp_dir_for(&update.info.version)?;
        let new_exe = dir.join("prismatic.exe");
        std::fs::write(&new_exe, &update.bytes)?;
        self_replace::self_replace(&new_exe).map_err(|e| {
            UpdateError::Install(format!("couldn't replace {}: {e}", exe.display()))
        })?;
        std::fs::remove_dir_all(&dir).ok();
        std::process::Command::new(&exe).spawn()?;
        std::process::exit(0);
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::process::Command;

    pub(super) fn install(update: VerifiedUpdate) -> Result<()> {
        // Resolve before replacing: afterwards /proc/self/exe reads "(deleted)".
        let exe = std::env::current_exe()?;
        match update.info.kind {
            InstallKind::AppImage => {
                let appimage = std::env::var_os("APPIMAGE")
                    .map(PathBuf::from)
                    .ok_or_else(|| UpdateError::Unsupported("AppImage without $APPIMAGE".into()))?;
                replace_file(&appimage, &update.bytes)?;
                relaunch(&appimage)
            }
            InstallKind::Deb => {
                package_install(&update, "prismatic.deb", "dpkg", "-i")?;
                relaunch(&exe)
            }
            InstallKind::Rpm => {
                package_install(&update, "prismatic.rpm", "rpm", "-U")?;
                relaunch(&exe)
            }
            other => Err(UpdateError::Unsupported(format!("{other:?} on Linux"))),
        }
    }

    /// `pkexec <tool> <arg> <file>`. Without pkexec, or if it fails, the
    /// package stays in the temp folder and the error says how to install
    /// it by hand.
    fn package_install(update: &VerifiedUpdate, name: &str, tool: &str, arg: &str) -> Result<()> {
        let dir = temp_dir_for(&update.info.version)?;
        let path = dir.join(name);
        std::fs::write(&path, &update.bytes)?;
        let manual = format!("sudo {tool} {arg} {}", path.display());
        match Command::new("pkexec")
            .arg(tool)
            .arg(arg)
            .arg(&path)
            .status()
        {
            Ok(status) if status.success() => {
                std::fs::remove_dir_all(&dir).ok();
                Ok(())
            }
            Ok(status) => Err(UpdateError::Install(format!(
                "{tool} didn't finish ({status}). To install it yourself, run: {manual}"
            ))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(UpdateError::Install(format!(
                "pkexec isn't available to ask for permission. To install the update, run: {manual}"
            )))
            }
            Err(e) => Err(UpdateError::Install(format!(
                "{e}. To install it yourself, run: {manual}"
            ))),
        }
    }

    fn relaunch(exe: &Path) -> Result<()> {
        Command::new(exe).spawn()?;
        std::process::exit(0);
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;
    pub(super) fn install(_update: VerifiedUpdate, _ty: FileType) -> Result<()> {
        Err(UpdateError::Unsupported(std::env::consts::OS.into()))
    }
}

#[cfg(test)]
mod tests;
