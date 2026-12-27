//! The in-app updater (no UI; [`flow`] connects it to the app).
//!
//! It reads the same `latest.json` as the 1.0.0 updater:
//!
//! 1. [`check`] fetches [`MANIFEST_URL`] and compares its version with the
//!    running one. The platform entry is chosen from how this copy was
//!    installed ([`InstallKind`]) and its architecture:
//!    `{os}-{arch}-{installer}`, then `linux-x86_64` for the AppImage, as
//!    1.0.0 did. Copies that can't update themselves
//!    ([`InstallKind::updates_itself`]) get a link to the release instead.
//! 2. [`download_and_verify`] downloads the file and checks its minisign
//!    signature against the key in `packaging/updater.pub` (key ID
//!    7E925295FA6C13FA, the one built into 1.0.0), and that it was signed as
//!    the offered version's file for this installation.
//! 3. [`install`] replaces the AppImage or the portable exe in place, or runs
//!    `pkexec dpkg -i` / `pkexec rpm -U`.
//! 4. [`Restart::run`] starts the new copy, or for an MSI
//!    `msiexec /i <msi> /passive` in the scope of this copy (for one user, or
//!    `ALLUSERS=1`), which starts the app again. Then the app exits.

pub mod flow;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;
#[cfg(any(windows, target_os = "linux", test))]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

/// Where every release publishes its manifest.
pub const MANIFEST_URL: &str =
    "https://github.com/Extreme-Hunt/prismatic/releases/latest/download/latest.json";

/// Where people download a new version themselves.
pub const RELEASE_PAGE: &str = "https://github.com/Extreme-Hunt/prismatic/releases/latest";

/// This build's architecture in latest.json keys, as Tauri names them.
const ARCH: &str = if cfg!(target_arch = "x86") {
    "i686"
} else {
    std::env::consts::ARCH
};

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
    #[error("the update is installed, but couldn't be started: {0}")]
    Restart(String),
    #[error("couldn't install the update: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, UpdateError>;

pub use crate::install::InstallKind;

impl InstallKind {
    /// The latest.json keys to try, in order; none for a copy that doesn't
    /// update itself. The generic `linux-{arch}` is the AppImage, so only an
    /// AppImage may use it.
    pub fn manifest_keys(self) -> Vec<String> {
        match self {
            Self::Msi { .. } => vec![format!("windows-{ARCH}-msi")],
            Self::Portable => vec![format!("windows-{ARCH}-portable")],
            Self::AppImage => vec![format!("linux-{ARCH}-appimage"), format!("linux-{ARCH}")],
            Self::Deb => vec![format!("linux-{ARCH}-deb")],
            Self::Rpm => vec![format!("linux-{ARCH}-rpm")],
            Self::Tarball | Self::Flatpak | Self::MacApp => Vec::new(),
        }
    }

    /// The name that `version`'s file for this copy has in a release, as the
    /// scripts in `packaging/` name it; none for a copy that doesn't update
    /// itself.
    fn file_name(self, version: &semver::Version) -> Option<String> {
        let windows_arch = match ARCH {
            "x86_64" => "x64",
            "i686" => "x86",
            "aarch64" => "arm64",
            other => other,
        };
        let ending = match self {
            Self::Msi { .. } => format!("windows-{windows_arch}.msi"),
            Self::Portable => format!("windows-{windows_arch}-standalone.exe"),
            Self::AppImage => format!("linux-{ARCH}.AppImage"),
            Self::Deb => format!("linux-{ARCH}.deb"),
            Self::Rpm => format!("linux-{ARCH}.rpm"),
            Self::Tarball | Self::Flatpak | Self::MacApp => return None,
        };
        Some(format!("prismatic-{version}-{ending}"))
    }
}

/// An available update, from [`check`].
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateInfo {
    pub version: semver::Version,
    pub notes: String,
    pub pub_date: Option<String>,
    /// The file, or [`RELEASE_PAGE`] for a copy that doesn't update itself.
    pub url: String,
    /// base64 of the minisign signature text (empty with [`RELEASE_PAGE`]).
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
    if !kind.updates_itself() {
        return Ok(Some(UpdateInfo {
            version,
            notes: manifest.notes.unwrap_or_default(),
            pub_date: manifest.pub_date,
            url: RELEASE_PAGE.into(),
            signature: String::new(),
            kind,
        }));
    }
    let keys = kind.manifest_keys();
    let Some(entry) = keys.iter().find_map(|k| manifest.platforms.get(k)) else {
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
        // A download may take long, but not stand still.
        .timeout_per_read(Some(Duration::from_secs(30)))
        .user_agent(format!("Prismatic/{CURRENT_VERSION}"))
        .build()
        .into()
}

/// Is a newer version available for this installation?
pub fn check() -> Result<Option<UpdateInfo>> {
    let kind = InstallKind::current()
        .ok_or_else(|| UpdateError::Unsupported(InstallKind::label(None).into()))?;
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
    progress: impl FnMut(u64, Option<u64>),
) -> Result<VerifiedUpdate> {
    let bytes = download(&agent(None), &info.url, progress)?;
    verify_download(info.clone(), bytes, PUBLIC_KEY)
}

fn download(
    agent: &ureq::Agent,
    url: &str,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>> {
    let response = agent
        .get(url)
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
    Ok(bytes)
}

/// Check `bytes` against the update's signature and `public_key`, the way
/// tauri-plugin-updater 2.10.0 does, and that they were signed as the offered
/// file: latest.json isn't signed, so its version alone proves nothing.
fn verify_download(info: UpdateInfo, bytes: Vec<u8>, public_key: &str) -> Result<VerifiedUpdate> {
    let comment = verify_signature(&bytes, &info.signature, public_key)?;
    // `timestamp:<seconds>\tfile:<name>`, from .github/scripts/sign.sh.
    let signed = comment.split('\t').find_map(|f| f.strip_prefix("file:"));
    let wanted = info.kind.file_name(&info.version);
    if signed.is_none() || signed != wanted.as_deref() {
        return Err(UpdateError::Signature(format!(
            "it was signed as {}, not as {}",
            signed.unwrap_or("an unnamed file"),
            wanted.as_deref().unwrap_or("a file for this installation"),
        )));
    }
    Ok(VerifiedUpdate { info, bytes })
}

/// Returns the signature's trusted comment, which the signature covers too.
fn verify_signature(data: &[u8], signature_b64: &str, public_key_b64: &str) -> Result<String> {
    let bad = |e: String| UpdateError::Signature(e);
    let pk_text = decode_text(public_key_b64).map_err(|e| bad(format!("public key: {e}")))?;
    let public_key = minisign_verify::PublicKey::decode(&pk_text)
        .map_err(|e| bad(format!("public key: {e}")))?;
    let sig_text = decode_text(signature_b64).map_err(|e| bad(format!("signature: {e}")))?;
    let signature = minisign_verify::Signature::decode(&sig_text)
        .map_err(|e| bad(format!("signature: {e}")))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| bad(e.to_string()))?;
    Ok(signature.trusted_comment().to_string())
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

/// Do the part of the install that the running app survives, and return what
/// restarts it. Call it off the UI thread: the Linux package managers wait
/// for a password. The app exits only in [`Restart::run`], so its caller can
/// first ask about edits made in the meantime.
pub fn install(update: VerifiedUpdate) -> Result<Restart> {
    let ty = file_type(&update.bytes);
    let expected = match update.info.kind {
        InstallKind::Msi { .. } => ty == FileType::Msi,
        InstallKind::Portable => ty == FileType::Exe,
        InstallKind::AppImage => ty == FileType::AppImage,
        InstallKind::Deb => ty == FileType::Deb,
        InstallKind::Rpm => ty == FileType::Rpm,
        InstallKind::Tarball | InstallKind::Flatpak | InstallKind::MacApp => {
            return Err(UpdateError::Unsupported(
                InstallKind::label(Some(update.info.kind)).into(),
            ))
        }
    };
    if !expected {
        return Err(UpdateError::Install(format!(
            "the download is a {ty:?} file, not what a {:?} installation needs",
            update.info.kind
        )));
    }
    platform::install(update)
}

/// The last step of an update, from [`install`].
#[derive(Debug)]
pub enum Restart {
    /// The new version is in place; start this file.
    Program(PathBuf),
    /// The MSI replaces the files itself, so the app has to be closed for it.
    /// It is written to disk only when it runs: until then nobody can change it.
    #[cfg(windows)]
    Msi(Box<VerifiedUpdate>),
}

impl Restart {
    /// Start the new version or the installer. The caller exits the app when
    /// this succeeds.
    pub fn run(&self) -> Result<()> {
        match self {
            Self::Program(exe) => std::process::Command::new(exe)
                .spawn()
                .map(drop)
                .map_err(|e| {
                    UpdateError::Restart(format!("{e}. Close Prismatic and open it again"))
                }),
            #[cfg(windows)]
            Self::Msi(update) => platform::run_msi(update),
        }
    }
}

/// A fresh folder in the temp directory for the downloaded installer.
#[cfg(any(windows, target_os = "linux"))]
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

/// Replace `target` with `bytes`. The new file is first written in full beside
/// it, so a full disk leaves the old one in place.
#[cfg(any(windows, target_os = "linux", test))]
fn replace_file(target: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let temp = beside(target, "update")?;
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let permissions = std::fs::metadata(target)?.permissions();
        std::fs::set_permissions(&temp, permissions)?;
        swap_in(&temp, target)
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

/// `.{name}.{what}-{pid}` in the folder of `target`.
#[cfg(any(windows, target_os = "linux", test))]
fn beside(target: &Path, what: &str) -> Result<PathBuf> {
    let dir = target
        .parent()
        .ok_or_else(|| UpdateError::Install(format!("{} has no folder", target.display())))?;
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    Ok(dir.join(format!(".{name}.{what}-{}", std::process::id())))
}

#[cfg(all(unix, any(target_os = "linux", test)))]
fn swap_in(new: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::rename(new, target)
}

/// Windows can't overwrite or delete a running exe, but it can rename it. The
/// old one is put back if the new one can't take its place; otherwise
/// [`clean_up`] removes it when the new version starts.
#[cfg(windows)]
fn swap_in(new: &Path, target: &Path) -> std::io::Result<()> {
    let old = beside(target, "old").map_err(|e| std::io::Error::other(e.to_string()))?;
    std::fs::rename(target, &old)?;
    std::fs::rename(new, target).map_err(|e| match std::fs::rename(&old, target) {
        Ok(()) => e,
        Err(undo) => std::io::Error::other(format!(
            "{e}; the old version is now {} ({undo})",
            old.display()
        )),
    })
}

/// Remove what earlier updates left behind, in the background: the old
/// standalone exe, and the MSI, which its installer needed after the app had
/// closed. Linux updates leave nothing.
pub fn clean_up() {
    #[cfg(windows)]
    std::thread::spawn(|| {
        if let Ok(exe) = std::env::current_exe() {
            // The version that started this one may still be closing.
            for _ in 0..20 {
                if remove_old_exes(&exe) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        // Old enough that no installer still reads it.
        let day = Duration::from_secs(24 * 60 * 60);
        remove_installers(&std::env::temp_dir(), day);
    });
}

/// Whether none is left of the files that [`swap_in`] renamed.
#[cfg(windows)]
fn remove_old_exes(exe: &Path) -> bool {
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return true;
    };
    let prefix = format!(".{}.old-", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    let mut none_left = true;
    for entry in entries.flatten() {
        let file = entry.file_name();
        let pid = file.to_str().and_then(|n| n.strip_prefix(&prefix));
        if pid.is_some_and(|p| p.parse::<u32>().is_ok()) {
            none_left &= std::fs::remove_file(entry.path()).is_ok();
        }
    }
    none_left
}

/// Remove the folders of [`temp_dir_for`] in `temp` that are older than `age`.
#[cfg(windows)]
fn remove_installers(temp: &Path, age: Duration) {
    for entry in std::fs::read_dir(temp).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours = name
            .to_str()
            .is_some_and(|n| n.starts_with("Prismatic-") && n.contains("-updater-"));
        let old = entry
            .metadata()
            .ok()
            .filter(|m| m.is_dir())
            .and_then(|m| m.modified().ok()?.elapsed().ok())
            .is_some_and(|elapsed| elapsed >= age);
        if ours && old {
            std::fs::remove_dir_all(entry.path()).ok();
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    pub(super) fn install(update: VerifiedUpdate) -> Result<Restart> {
        if matches!(update.info.kind, InstallKind::Msi { .. }) {
            return Ok(Restart::Msi(Box::new(update)));
        }
        let exe = std::env::current_exe()?;
        // Through a link, the file it points to.
        replace_file(&exe.canonicalize()?, &update.bytes)?;
        Ok(Restart::Program(exe))
    }

    pub(super) fn run_msi(update: &VerifiedUpdate) -> Result<()> {
        let info = &update.info;
        let per_machine = info.kind == InstallKind::Msi { per_machine: true };
        let dir = temp_dir_for(&info.version)?;
        let path = dir.join(format!("Prismatic-{}-installer.msi", info.version));
        let (file, params) = msiexec_command(&path, per_machine);
        let result = std::fs::write(&path, &update.bytes)
            .map_err(UpdateError::from)
            .and_then(|()| shell_execute(&file, &params));
        if result.is_err() {
            std::fs::remove_dir_all(&dir).ok();
        }
        result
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
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::process::Command;

    pub(super) fn install(update: VerifiedUpdate) -> Result<Restart> {
        // Resolve before replacing: afterwards /proc/self/exe reads "(deleted)".
        let exe = std::env::current_exe()?;
        match update.info.kind {
            InstallKind::AppImage => {
                let appimage = std::env::var_os("APPIMAGE")
                    .map(PathBuf::from)
                    .ok_or_else(|| UpdateError::Unsupported("AppImage without $APPIMAGE".into()))?;
                replace_file(&appimage, &update.bytes)?;
                Ok(Restart::Program(appimage))
            }
            InstallKind::Deb => {
                package_install(&update, "prismatic.deb", "dpkg", "-i")?;
                Ok(Restart::Program(exe))
            }
            InstallKind::Rpm => {
                package_install(&update, "prismatic.rpm", "rpm", "-U")?;
                Ok(Restart::Program(exe))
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
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;
    pub(super) fn install(_update: VerifiedUpdate) -> Result<Restart> {
        Err(UpdateError::Unsupported(std::env::consts::OS.into()))
    }
}

#[cfg(test)]
mod tests;
